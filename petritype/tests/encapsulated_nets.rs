//! Integration tests for encapsulated nets (DESIGN §6.9): every net takes tokens
//! from outside it only at its ports, unless it declares itself exposed, and
//! an encapsulated net shields the nets inside it from the program. A
//! transition function writes into the net of a token it takes through the
//! loan, which has no knobs; a function held to its arc's reach is in
//! `tests/reaches.rs`.
//!
//! One test, or a few, per line of the rule: who is outside (a function by
//! each arc kind that takes a token's net, the program by each method,
//! `nested_scope`, `subnet_scope`, an erased `Command`), a net two levels
//! down, an exposed net, a net with no port, a window of a net a function
//! holds, the nets inside an encapsulated net, and each thing that stays
//! allowed (reading, stepping, the whole-state acts, the program's knobs
//! and firing by name, a net's own control, its seeds and its own firings),
//! and a token a firing uses up, which is held by nothing when it drops.
//! The Python cases Rust cannot express are those of a net reached outside
//! the scopes: a net put into a place's list directly, one held in flight
//! by a function, one whose outer net is gone, a subnet swapped for
//! another, and a copy made by `deepcopy` or `pickle`. The runner's
//! `inject` is tested in `petritype-runner`.

use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};

use petritype::control::{Control, Pressed, Value};
use petritype::drivers::{self, Limits, Mode};
use petritype::{
    CarriedNet, Command, CommandError, Does, EncapsulatedRefusal, Event, FailureKind, Filter,
    FiringFailed, FiringId, InhibitorArc, InputToken, Lent, Nested, Net, NetBuilder, NetError,
    NetId, PassOn, PathStep, PlaceRef, PlacedToken, PlacementFunction, Reach, ReadArc, ResetArc,
    Stepping, TakeArc, TieBreak, TransitionId, Waited,
};

use crate::support;
use support::gate::{Gate, Returns};
use support::{Waiting, timeless};

// ----- the nets ----------------------------------------------------------------

/// A parameter of a unit, for the knobs.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Speed(u32);

/// A unit, a net a token carries: `Orders In`, a port unless `port` is
/// false, and `Notes` and `Bay` (a place of nets, for a stepping rule),
/// which are not; a `Speed` parameter, a transition `Fire` that takes an
/// order, and a control `noop`. Declared exposed when `exposed` is.
fn unit_with(port: bool, exposed: bool) -> Net {
    unit_seeded(port, exposed, 0)
}

/// [`unit_with`], started with `seeded` orders in `Orders In`, which are
/// inside: a unit that marks no port can still fire by name.
fn unit_seeded(port: bool, exposed: bool, seeded: usize) -> Net {
    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders In");
    b.place::<String>("Notes");
    b.place_nested::<Net>("Bay");
    if port {
        b.port(orders);
    }
    if exposed {
        b.exposed();
    }
    b.seed(orders, (0..seeded).map(|n| format!("Order {n}")));
    b.param("speed", Speed(1));
    b.transition(
        "Fire",
        (TakeArc::new(orders).named("orders"),),
        (),
        |_: Lent<String>| {},
    );
    b.control(Control::button("noop", "No-op", |_, _| Ok(None)));
    b.build().expect("a unit")
}

/// An encapsulated unit: it marks `Orders In` a port.
fn unit() -> Net {
    unit_with(true, false)
}

fn place(net: &Net, name: &str) -> PlaceRef<String> {
    net.place_ref::<String>(name).expect("a place of strings")
}

fn strings(net: &Net, name: &str) -> Vec<String> {
    let id = net.place_named(name).expect("a place");
    net.tokens(id)
        .filter_map(|(token, _)| net.token::<String>(id, token).cloned())
        .collect()
}

/// An order through the port: lands on an encapsulated net.
fn order(unit: &mut Net) {
    let orders = place(unit, "Orders In");
    unit.put(orders, "Advance".to_owned());
}

/// [`order`] into a net a transition function took: the write lands with
/// the firing, and a refusal fails the firing whatever the function makes
/// of it.
fn order_carried(unit: &CarriedNet<'_>) {
    let _ = unit.put(place(unit, "Orders In"), "Advance".to_owned());
}

/// [`order_carried`], then a note in `Notes`, which is not a port: the
/// second is refused on an encapsulated net, and fails the firing.
fn order_then_note_carried(unit: &CarriedNet<'_>) {
    order_carried(unit);
    let _ = unit.put(place(unit, "Notes"), "Forged".to_owned());
}

/// A net around a unit: `Field`, a place of nets keyed by `name` (every
/// unit is `"unit"`), holding `unit`; `declare` adds its transitions.
fn field_of(unit: Net, declare: impl FnOnce(&mut NetBuilder, PlaceRef<Net>)) -> Net {
    let mut b = NetBuilder::new();
    let field = b.place_nested::<Net>("Field");
    b.key(field, "name", |_: &Net| "unit");
    b.seed(field, [unit]);
    declare(&mut b, field);
    b.build().expect("a field")
}

/// The filter of the keyed arcs below: the unit called `"unit"`.
fn the_unit() -> Filter {
    Filter::equal("name", "unit")
}

/// The firing failure a fire ended with.
fn failed_with(error: NetError) -> FiringFailed {
    match error {
        NetError::FiringFailed(failed) => failed,
        other => panic!("a failed firing, not {other:?}"),
    }
}

/// The error a failed firing failed with, as a [`NetError`].
fn refusal(failed: &FiringFailed) -> &NetError {
    failed
        .error
        .downcast_ref::<NetError>()
        .unwrap_or_else(|| panic!("a NetError, not {:?}", failed.error))
}

/// The front unit of `Field`, to read.
fn front(net: &Net) -> &Net {
    let field = net.place_named("Field").expect("a field");
    let (token, _) = net.tokens(field).next().expect("a unit in the field");
    net.token::<Net>(field, token).expect("a net")
}

/// Calls `f` on the front unit of `Field` as the program, through
/// `nested_scope`.
fn with_front<R>(net: &mut Net, f: impl FnOnce(&mut Net) -> R) -> R {
    let field = net.place_named("Field").expect("a field");
    let (token, _) = net.tokens(field).next().expect("a unit in the field");
    net.nested_scope(field, token, |nets| f(nets[0].1))
        .expect("a nested place")
}

// ----- which nets are encapsulated -------------------------------------------------

#[test]
fn every_net_is_encapsulated_unless_it_declares_itself_exposed() {
    let encapsulated = unit();
    assert!(encapsulated.is_encapsulated());
    assert!(!encapsulated.is_exposed(), "it declares nothing");

    let plain = unit_with(false, false);
    assert!(
        plain.is_encapsulated(),
        "no port, and encapsulated all the same"
    );
    assert!(!plain.is_exposed(), "it declares nothing");

    let declared = unit_with(true, true);
    assert!(declared.is_exposed(), "the declaration");
    assert!(!declared.is_encapsulated(), "and the rule's answer");

    let both = unit_with(false, true);
    assert!(both.is_exposed() && !both.is_encapsulated());
}

// ----- the program, by each method -------------------------------------------

#[test]
fn the_program_writes_at_a_port_of_an_encapsulated_net() {
    let mut net = unit();
    let orders = place(&net, "Orders In");
    let first = net.put(orders, "Advance".to_owned());
    net.extend(orders, ["Hold".to_owned()]);
    net.try_put(orders, "Wait".to_owned()).expect("a port");
    net.try_extend(orders, ["Turn".to_owned()]).expect("a port");
    net.replace(orders, first, "Charge".to_owned())
        .expect("a port");
    let (second, _) = net.tokens(orders.id()).nth(1).expect("Hold");
    net.remove(orders.id(), second).expect("a port");
    assert_eq!(strings(&net, "Orders In"), ["Charge", "Wait", "Turn"]);
    net.try_set_tokens(orders, ["Rest".to_owned()])
        .expect("a port");
    net.set_tokens(orders, Vec::<String>::new());
    assert_eq!(net.count(orders.id()), 0);
}

#[test]
fn every_fallible_method_refuses_a_place_that_is_not_a_port_and_changes_nothing() {
    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders In");
    let notes = b.place::<String>("Notes");
    b.port(orders);
    b.seed(notes, ["Seeded".to_owned()]);
    let mut net = b.build().expect("an encapsulated net");
    net.record_events(true);
    let (seeded, _) = net.tokens(notes.id()).next().expect("the seed is inside");

    let encapsulated = |error: &NetError, act: &str| {
        assert!(
            matches!(error, NetError::EncapsulatedNet { place, act: said, .. }
                if place.as_deref() == Some("Notes") && *said == act),
            "{error:?}"
        );
    };
    encapsulated(
        &net.try_put(notes, "x".to_owned()).unwrap_err(),
        "put a token into",
    );
    encapsulated(
        &net.try_extend(notes, ["x".to_owned()]).unwrap_err(),
        "add tokens to",
    );
    encapsulated(
        &net.try_set_tokens(notes, Vec::<String>::new()).unwrap_err(),
        "set the tokens of",
    );
    encapsulated(
        &net.remove(notes.id(), seeded).unwrap_err(),
        "remove a token from",
    );
    encapsulated(
        &net.replace(notes, seeded, "x".to_owned()).unwrap_err(),
        "replace a token in",
    );
    assert_eq!(strings(&net, "Notes"), ["Seeded"], "untouched");
    assert_eq!(net.drain_events().count(), 0, "and silent");
    assert_eq!(net.state_counter(), 0);
}

#[test]
fn the_methods_with_no_result_panic_with_the_refusal_s_message() {
    let mut net = unit();
    let notes = place(&net, "Notes");
    for (what, write) in [
        (
            "put",
            Box::new(|net: &mut Net| {
                net.put(notes, "x".to_owned());
            }) as Box<dyn Fn(&mut Net)>,
        ),
        (
            "extend",
            Box::new(|net: &mut Net| {
                net.extend(notes, ["x".to_owned()]);
            }),
        ),
        (
            "set_tokens",
            Box::new(|net: &mut Net| {
                net.set_tokens(notes, ["x".to_owned()]);
            }),
        ),
    ] {
        let payload = catch_unwind(AssertUnwindSafe(|| write(&mut net))).expect_err(what);
        let message = payload
            .downcast_ref::<String>()
            .unwrap_or_else(|| panic!("{what}: a message"));
        assert!(
            message.contains("\"Notes\"") && message.contains("declare the net exposed"),
            "{what}: {message}"
        );
    }
    assert_eq!(net.count(notes.id()), 0, "nothing landed, nothing cleared");
}

#[test]
fn the_refusal_names_the_net_the_place_and_the_act_and_says_how_to_put_it_right() {
    let mut net = unit();
    let notes = place(&net, "Notes");
    let error = net.try_put(notes, "x".to_owned()).unwrap_err();
    let id = format!("{:?}", net.id());
    assert_eq!(
        error.to_string(),
        format!(
            "cannot put a token into \"Notes\" from outside net {id:?}, which is encapsulated: \
             from outside it, tokens are written only at its ports, and \"Notes\" is not one. \
             Mark the place as a port, start the net with the token in its definition, or \
             declare the net exposed"
        )
    );
}

#[test]
fn an_erased_command_is_refused_at_a_place_that_is_not_a_port() {
    let mut net = unit();
    let orders = place(&net, "Orders In");
    let notes = place(&net, "Notes");
    net.apply(Command::put(orders, "Advance".to_owned()))
        .expect("a port");
    let refused = [
        net.apply(Command::put(notes, "x".to_owned())),
        net.apply(Command::set_tokens(notes, Vec::<String>::new())),
    ];
    for result in refused {
        assert!(
            matches!(
                result,
                Err(CommandError::Net(NetError::EncapsulatedNet { .. }))
            ),
            "{result:?}"
        );
    }
    // A knob through a command is the program's.
    let fire = net.transition_named("Fire").expect("Fire");
    net.apply(Command::switch_off(fire)).expect("a knob");
    net.apply(Command::set_param("speed", Speed(3)))
        .expect("a knob");
    assert_eq!(net.param::<Speed>("speed"), Some(&Speed(3)));
    assert_eq!(net.count(notes.id()), 0);
}

#[test]
fn an_erased_command_s_place_and_type_are_checked_before_the_rule() {
    // As the runner answers them: `unknown_place`, `invalid_token`, then
    // `encapsulated_net`.
    let mut net = unit();
    let notes = place(&net, "Notes").id();
    let tokens: Vec<Box<dyn std::any::Any + Send + Sync>> = vec![Box::new(7_u32)];
    let mistyped = net.apply(Command::Extend {
        place: notes,
        tokens,
        net: None,
    });
    assert!(
        matches!(
            mistyped,
            Err(CommandError::Net(NetError::TypeMismatch { .. }))
        ),
        "{mistyped:?}"
    );
    let (token, _) = {
        let orders = place(&net, "Orders In");
        net.put(orders, "Advance".to_owned());
        net.tokens(orders.id()).next().unwrap()
    };
    let mistyped = net.apply(Command::Replace {
        place: notes,
        token,
        value: Box::new(7_u32),
        net: None,
    });
    assert!(
        matches!(
            mistyped,
            Err(CommandError::Net(NetError::TypeMismatch { .. }))
        ),
        "{mistyped:?}"
    );
    let typed = net.apply(Command::put(place(&net, "Notes"), "x".to_owned()));
    assert!(
        matches!(
            typed,
            Err(CommandError::Net(NetError::EncapsulatedNet { .. }))
        ),
        "{typed:?}"
    );
}

#[cfg(feature = "serde")]
#[test]
fn a_json_command_is_refused_at_a_place_that_is_not_a_port() {
    use petritype::JsonCommand;
    use petritype::serde_json::json;

    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders In");
    let notes = b.place::<String>("Notes");
    b.serializable(orders);
    b.serializable(notes);
    b.port(orders);
    let mut net = b.build().expect("an encapsulated net");
    let extend = |place: &str| JsonCommand::Extend {
        place: place.to_owned(),
        tokens: vec![json!("x")],
    };
    net.apply_json(extend("Orders In")).expect("a port");
    let refused = net.apply_json(extend("Notes")).unwrap_err();
    assert!(matches!(
        refused,
        CommandError::Net(NetError::EncapsulatedNet { .. })
    ));
    assert_eq!(net.count(notes.id()), 0);
}

#[test]
fn a_net_that_marks_no_port_takes_no_token_from_outside_at_any_place() {
    let mut net = unit_with(false, false);
    net.record_events(true);
    let orders = place(&net, "Orders In");
    let notes = place(&net, "Notes");
    let bay = net.place_ref::<Net>("Bay").expect("a place of nets");
    let encapsulated = |error: NetError, at: &str| {
        assert!(
            matches!(&error, NetError::EncapsulatedNet { place, .. } if place.as_deref() == Some(at)),
            "{at}: {error:?}"
        );
    };
    encapsulated(
        net.try_put(orders, "x".to_owned()).unwrap_err(),
        "Orders In",
    );
    encapsulated(net.try_put(notes, "x".to_owned()).unwrap_err(), "Notes");
    encapsulated(net.try_put(bay, unit()).unwrap_err(), "Bay");
    for (name, command) in [
        ("Orders In", Command::put(orders, "x".to_owned())),
        ("Notes", Command::put(notes, "x".to_owned())),
        ("Bay", Command::put(bay, unit())),
    ] {
        match net.apply(command) {
            Err(CommandError::Net(error)) => encapsulated(error, name),
            other => panic!("{name}: {other:?}"),
        }
    }
    let payload = catch_unwind(AssertUnwindSafe(|| net.put(orders, "x".to_owned())))
        .expect_err("put has no Result, so it panics");
    let message = payload.downcast_ref::<String>().expect("a message");
    assert!(message.contains("\"Orders In\""), "{message}");
    for (place, _) in net.places() {
        assert_eq!(net.count(place), 0, "nothing landed");
    }
    assert_eq!(net.drain_events().count(), 0, "and nothing was said");
}

#[test]
fn an_exposed_net_takes_tokens_anywhere_with_or_without_ports() {
    for mut net in [unit_with(false, true), unit_with(true, true)] {
        let bay = net.place_ref::<Net>("Bay").expect("a place of nets");
        net.try_put(bay, unit()).expect("exposed");
        let orders = place(&net, "Orders In");
        net.try_put(orders, "x".to_owned()).expect("exposed");
        let notes = place(&net, "Notes");
        let token = net.put(notes, "a".to_owned());
        net.extend(notes, ["b".to_owned()]);
        net.replace(notes, token, "c".to_owned()).expect("exposed");
        net.apply(Command::put(notes, "d".to_owned()))
            .expect("exposed");
        assert_eq!(strings(&net, "Notes"), ["c", "b", "d"]);
        net.set_tokens(notes, Vec::<String>::new());
        assert_eq!(net.count(notes.id()), 0);
    }
}

// ----- inside: seeds, its own firings, its own controls ----------------------

#[test]
fn an_encapsulated_net_s_seeds_and_its_own_firings_are_inside() {
    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders In");
    let notes = b.place::<String>("Notes");
    b.port(orders);
    b.seed(notes, ["Seeded".to_owned()]);
    b.transition(
        "File",
        (TakeArc::new(orders).named("orders"),),
        (notes.named("notes").passing_on("orders"),),
        |order: Lent<String>| (order.pass_on(),),
    );
    let mut net = b.build().expect("an encapsulated net");
    net.put(orders, "Advance".to_owned());
    net.step_one().expect("its own firing").expect("File");
    assert_eq!(strings(&net, "Notes"), ["Seeded", "Advance"]);
}

/// A control's command is inside its net while it is applied, and only
/// then: outside again once it is applied, and once what it ran panicked.
/// A function that panics does so before anything is applied.
#[test]
fn an_encapsulated_net_s_own_control_writes_where_it_likes_and_only_while_it_runs() {
    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders In");
    let notes = b.place::<String>("Notes");
    b.port(orders);
    b.control(Control::inject("note", "+ Note", notes, |_, _| {
        "Pressed".to_owned()
    }));
    b.control(Control::button("break", "Break", |_, _| {
        panic!("the function broke")
    }));
    b.control(Control::button("jot", "Jot", move |_, _| {
        Ok(Some(Command::put(notes, "Jotted".to_owned())))
    }));
    let mut net = b.build().expect("an encapsulated net");

    assert!(matches!(
        net.press("note", Value::None),
        Ok(Pressed::Applied)
    ));
    assert_eq!(strings(&net, "Notes"), ["Pressed"]);
    assert!(
        net.try_put(notes, "x".to_owned()).is_err(),
        "outside again once the command is applied"
    );

    let broke = catch_unwind(AssertUnwindSafe(|| drop(net.press("break", Value::None))));
    assert!(broke.is_err(), "the function's panic is its own");
    assert_eq!(
        strings(&net, "Notes"),
        ["Pressed"],
        "before anything was applied"
    );

    // An observer that stops on its failure panics once the write is whole.
    net.observe_with(
        |event: &Event, _: &[PathStep], _: &Net| {
            if matches!(event, Event::Added { .. }) {
                panic!("the observer broke");
            }
        },
        petritype::Observing {
            inside: petritype::Inside::Yes,
            stop_on_failure: true,
        },
    );
    let broke = catch_unwind(AssertUnwindSafe(|| drop(net.press("jot", Value::None))));
    assert!(broke.is_err(), "the observer's panic goes on");
    assert_eq!(strings(&net, "Notes"), ["Pressed", "Jotted"]);
    assert!(
        net.try_put(notes, "x".to_owned()).is_err(),
        "outside again once what the command ran has panicked"
    );
}

// ----- the program keeps its knobs, firing by name, reading and stepping -----

#[test]
fn the_program_keeps_every_knob_and_firing_by_name_on_an_encapsulated_net() {
    let mut net = unit();
    let fire = net.transition_named("Fire").expect("Fire");
    let bay = net.place_named("Bay").expect("Bay");
    net.set_param("speed", Speed(2)).expect("a parameter");
    net.switch_off(fire).expect("a switch");
    net.switch_on(fire).expect("a switch");
    assert_eq!(net.tie_break(), TieBreak::FirstDeclared, "read, as built");
    net.set_stepping(bay, Stepping::Passive)
        .expect("a stepping rule");
    order(&mut net);
    assert_eq!(
        net.press("noop", Value::None).expect("a press"),
        Pressed::Nothing("noop has nothing to do".into())
    );
    net.fire_and_wait(fire).expect("firing by name");
    order(&mut net);
    let firing = net.fire(fire).expect("launching by name").expect("named");
    assert!(net.wait(&[firing]).expect("and landing")[0].landed());
    assert_eq!(net.fire(None).expect("its choice"), None, "nothing left");
    assert_eq!(net.step().expect("a step"), [], "nothing left");
    assert_eq!(net.counts().landed, 2);
}

#[test]
fn reading_and_stepping_an_encapsulated_net_are_allowed() {
    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders In");
    let notes = b.place::<String>("Notes");
    b.port(orders);
    b.seed(notes, ["Private".to_owned()]);
    b.transition(
        "File",
        (TakeArc::new(orders).named("orders"),),
        (notes.named("notes").passing_on("orders"),),
        |order: Lent<String>| (order.pass_on(),),
    )
    // An inhibitor arc on a private place: the net reads it, as it may.
    .inhibitor(InhibitorArc::new(notes).count(3).named("room"));
    let mut net = b.build().expect("an encapsulated net");
    let (token, _) = net.tokens(notes.id()).next().expect("a note");
    assert_eq!(net.label(notes.id(), token).as_deref(), Some("\"Private\""));
    assert_eq!(net.count(notes.id()), 1);
    net.put(orders, "a".to_owned());
    assert_eq!(
        net.fire_choice_and_wait()
            .expect("a step")
            .map(|s| s.transition()),
        net.transition_named("File")
    );
    assert_eq!(net.count(notes.id()), 2);
}

#[cfg(feature = "serde")]
#[test]
fn the_whole_state_acts_stay_allowed_for_the_program() {
    use petritype::serde_json::{self, json};
    use petritype::{Marking, Params, Templates};

    // A post that marks its inbox a port, and one that marks no port.
    for (template, port) in [("Post", true), ("Sealed Post", false)] {
        let mut templates = Templates::new();
        templates.register(template, move |_: &Params| {
            let mut b = NetBuilder::new();
            let inbox = b.place::<String>("Inbox");
            let ledger = b.place::<String>("Ledger");
            b.serializable(inbox);
            b.serializable(ledger);
            if port {
                b.port(inbox);
            }
            b.build()
        });
        let mut post = templates.build(template, &Params::new()).expect("a post");
        assert!(post.is_encapsulated());

        let marking: Marking =
            serde_json::from_value(json!({"Inbox": ["Dear Ada"], "Ledger": ["IOU"]})).unwrap();
        post.import_marking(&marking)
            .expect("an import replaces the whole state");
        assert_eq!(strings(&post, "Ledger"), ["IOU"]);

        let duplicate = post.duplicate().expect("a duplicate");
        assert_eq!(strings(&duplicate, "Ledger"), ["IOU"]);
        assert!(duplicate.is_encapsulated(), "the definition goes with it");

        let restored = templates
            .restore(post.to_json().expect("a save"))
            .expect("a restore");
        assert_eq!(strings(&restored, "Ledger"), ["IOU"]);
        assert_eq!(post.export_marking().expect("a save"), marking);
    }
}

#[cfg(feature = "serde")]
#[test]
fn a_duplicate_and_a_restored_net_keep_the_declaration_exposed() {
    use petritype::{Params, Templates};

    let mut templates = Templates::new();
    templates.register("Exposed Post", |_: &Params| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<String>("Inbox");
        b.serializable(inbox);
        b.port(inbox);
        b.exposed();
        b.build()
    });
    let post = templates
        .build("Exposed Post", &Params::new())
        .expect("a post");
    assert!(post.duplicate().expect("a duplicate").is_exposed());
    let restored = templates
        .restore(post.to_json().expect("a save"))
        .expect("a restore");
    assert!(restored.is_exposed());
    let saved = post.to_json().expect("a save");
    assert!(
        saved.get("exposed").is_none(),
        "not in the saved form: {saved}"
    );
}

// ----- nested_scope and subnet_scope -----------------------------------------

#[test]
fn nested_scope_lends_a_token_s_net_under_its_own_rule() {
    // The field is declared exposed: an encapsulated one would shield the unit.
    let mut net = field_of(unit(), |b, _| {
        b.exposed();
    });
    with_front(&mut net, order);
    let refused = with_front(&mut net, |unit| {
        let notes = place(unit, "Notes");
        unit.try_put(notes, "x".to_owned())
    });
    assert!(matches!(refused, Err(NetError::EncapsulatedNet { .. })));
    // The program's knobs, through the scope.
    with_front(&mut net, |unit| unit.set_param("speed", Speed(4))).expect("the program's");
    assert_eq!(strings(front(&net), "Orders In"), ["Advance"]);
    assert_eq!(front(&net).param::<Speed>("speed"), Some(&Speed(4)));
}

/// A level: `Lobby` its port and `Arena`, which is not, each of strings,
/// and a `Speed` parameter.
fn level() -> Net {
    let mut b = NetBuilder::new();
    let lobby = b.place::<String>("Lobby");
    b.place::<String>("Arena");
    b.port(lobby);
    b.param("speed", Speed(1));
    b.build().expect("a level")
}

#[test]
fn subnet_scope_lends_a_subnet_under_its_own_rule_and_keeps_the_program_s_knobs() {
    let mut b = NetBuilder::new();
    let level_place = b.subnet_place("Level", level());
    // Declared exposed: an encapsulated world would shield its level.
    b.exposed();
    let mut world = b.build().expect("a world");
    let arena = world.subnet_scope(level_place.id(), |level| {
        let lobby = place(level, "Lobby");
        level.put(lobby, "Ada".to_owned());
        level.set_param("speed", Speed(5)).expect("the program's");
        let arena = place(level, "Arena");
        level.try_put(arena, "Bram".to_owned())
    });
    assert!(matches!(arena, Ok(Err(NetError::EncapsulatedNet { .. }))));
    let level = world.subnet(level_place.id()).expect("the subnet");
    assert_eq!(strings(level, "Lobby"), ["Ada"]);
    assert_eq!(strings(level, "Arena"), Vec::<String>::new());
    assert_eq!(level.param::<Speed>("speed"), Some(&Speed(5)));
}

// ----- windows ---------------------------------------------------------------

#[test]
fn a_write_at_a_window_is_judged_by_the_holding_net_first() {
    // Exposed: the world declares itself exposed, and the level's lobby takes
    // the token.
    let mut b = NetBuilder::new();
    let level_place = b.subnet_place("Level", level());
    let door = b.port_of::<String>(level_place, "Lobby");
    b.exposed();
    let mut world = b.build().expect("an exposed world");
    world.put(door, "Ada".to_owned());
    assert_eq!(world.count(door.id()), 1);

    // Encapsulated, with no port of its own: the window refuses.
    let mut b = NetBuilder::new();
    let level_place = b.subnet_place("Level", level());
    let door = b.port_of::<String>(level_place, "Lobby");
    let mut world = b.build().expect("an encapsulated world");
    assert!(world.try_put(door, "Ada".to_owned()).is_err());
    assert_eq!(world.count(door.id()), 0);

    // Encapsulated, with a port of its own: its window, which can never be one,
    // refuses a write from outside. Its seed and its own firing's output at
    // the window are inside, and land.
    let mut b = NetBuilder::new();
    let gate = b.place::<String>("Gate");
    let level_place = b.subnet_place("Level", level());
    let door = b.port_of::<String>(level_place, "Lobby");
    b.port(gate);
    b.seed(door, ["Seeded".to_owned()]);
    b.transition(
        "Enter",
        (TakeArc::new(gate).named("gate"),),
        (door.named("door").passing_on("gate"),),
        |hero: Lent<String>| (hero.pass_on(),),
    );
    let mut world = b.build().expect("an encapsulated world");
    assert!(world.is_encapsulated());
    let refused = world.try_put(door, "Ada".to_owned()).unwrap_err();
    assert!(
        matches!(&refused, NetError::EncapsulatedNet { place, .. } if place.as_deref() == Some("Lobby")),
        "{refused:?}"
    );
    world.put(gate, "Bram".to_owned());
    world.step_one().expect("Enter").expect("fired");
    assert_eq!(
        strings(world.subnet(level_place.id()).unwrap(), "Lobby"),
        ["Seeded", "Bram"]
    );
}

// ----- a net two levels down -------------------------------------------------

#[test]
fn a_net_two_levels_down_is_under_its_own_rule_whoever_reaches_it() {
    // The field and the middle net are declared exposed, so that nothing
    // around shields the unit; the unit inside them is encapsulated.
    let mut middle = NetBuilder::new();
    let bay = middle.place_nested::<Net>("Bay");
    middle.seed(bay, [unit()]);
    middle.exposed();
    let middle = middle.build().expect("a middle net");
    let mut net = field_of(middle, |b, _| {
        b.exposed();
    });
    let refused = with_front(&mut net, |middle| {
        let bay = middle.place_named("Bay").expect("Bay");
        let (token, _) = middle.tokens(bay).next().expect("a unit");
        middle
            .nested_scope(bay, token, |nets| {
                order(nets[0].1);
                let notes = place(nets[0].1, "Notes");
                nets[0].1.try_put(notes, "x".to_owned())
            })
            .expect("a nested place")
    });
    assert!(matches!(refused, Err(NetError::EncapsulatedNet { .. })));
}

// ----- a transition function, by each arc kind that takes a token's net -----

/// Fires the field's own transition once and gives back how it went: the
/// unit inside has nothing to fire.
fn fire_once(net: &mut Net) -> Result<Option<TransitionId>, NetError> {
    net.step_one()
}

/// Asserts that a firing failed with a [`NetError::EncapsulatedNet`] at `Notes`.
fn failed_encapsulated(result: Result<Option<TransitionId>, NetError>) -> FiringFailed {
    let failed = failed_with(result.expect_err("refused"));
    assert!(
        matches!(refusal(&failed), NetError::EncapsulatedNet { place, .. } if place.as_deref() == Some("Notes")),
        "{failed}"
    );
    failed
}

#[test]
fn a_transition_function_through_a_take_arc_reaches_the_same_net_under_the_same_rule() {
    type Write = fn(&CarriedNet<'_>);
    for (write, lands) in [
        (order_carried as Write, true),
        (order_then_note_carried, false),
    ] {
        let mut net = field_of(unit(), |b, field| {
            b.transition(
                "Reach",
                (TakeArc::new(field).reaching(["Orders In"]).named("field"),),
                (field.named("field").passing_on("field"),),
                move |unit: Lent<Net>| {
                    write(&unit.net());
                    (unit.pass_on(),)
                },
            );
        });
        let result = fire_once(&mut net);
        let field = net.place_named("Field").expect("Field");
        if lands {
            result.expect("at a port");
            assert_eq!(strings(front(&net), "Orders In"), ["Advance"]);
        } else {
            failed_encapsulated(result);
            // The unit is back in its place after the failure, with its
            // net as it was: the order the transition function wrote first
            // did not land.
            assert_eq!(net.count(field), 1);
            assert_eq!(strings(front(&net), "Orders In"), Vec::<String>::new());
        }
    }
}

#[test]
fn the_transition_function_through_a_take_arc_with_a_filter_is_held_to_the_ports() {
    type Write = fn(&CarriedNet<'_>);
    for (write, lands) in [
        (order_carried as Write, true),
        (order_then_note_carried, false),
    ] {
        let mut net = field_of(unit(), |b, field| {
            b.transition(
                "Reach",
                (TakeArc::new(field)
                    .filter(the_unit())
                    .reaching(["Orders In"])
                    .named("field"),),
                (field.named("field").passing_on("field"),),
                move |unit: Lent<Net>| {
                    write(&unit.net());
                    (unit.pass_on(),)
                },
            );
        });
        let result = fire_once(&mut net);
        if lands {
            result.expect("at a port");
        } else {
            failed_encapsulated(result);
        }
    }
}

#[test]
fn the_transition_function_through_a_reset_arc_with_a_least_or_none_is_held_to_the_ports() {
    for no_least in [false, true] {
        type Write = fn(&CarriedNet<'_>);
        for (write, lands) in [
            (order_carried as Write, true),
            (order_then_note_carried, false),
        ] {
            let function = move |units: Vec<Lent<Net>>| {
                units.iter().for_each(|unit| write(&unit.net()));
                (units.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),)
            };
            let mut net = field_of(unit(), |b, field| {
                if no_least {
                    let arc = ResetArc::new(field).reaching(["Orders In"]).named("field");
                    b.transition(
                        "Reach",
                        (arc,),
                        (field.named("field").passing_on("field"),),
                        function,
                    );
                } else {
                    let arc = ResetArc::new(field)
                        .at_least(1)
                        .reaching(["Orders In"])
                        .named("field");
                    b.transition(
                        "Reach",
                        (arc,),
                        (field.named("field").passing_on("field"),),
                        function,
                    );
                }
            });
            let result = fire_once(&mut net);
            if lands {
                result.expect("at a port");
                assert_eq!(strings(front(&net), "Orders In"), ["Advance"]);
            } else {
                failed_encapsulated(result);
            }
        }
    }
}

#[test]
fn a_transition_function_through_a_read_arc_reads_an_encapsulated_net_s_private_places() {
    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders In");
    let notes = b.place::<String>("Notes");
    b.port(orders);
    b.seed(notes, ["Private".to_owned()]);
    let the_unit = b.build().expect("a unit");
    let mut b = NetBuilder::new();
    let field = b.place_nested::<Net>("Field");
    let read = b.place::<usize>("Read");
    b.seed(field, [the_unit]);
    // A read arc lends `&Net`: there is nothing it could write with.
    b.transition(
        "Look",
        (ReadArc::new(field).named("field"),),
        (read.named("read"),),
        |unit: &Net| (strings(unit, "Notes").len(),),
    )
    .inhibitor(InhibitorArc::new(read).named("unread"));
    let mut net = b.build().expect("a field");
    net.step_one().expect("reading is allowed").expect("Look");
    assert_eq!(net.count(read.id()), 1);
}

#[test]
fn a_transition_function_that_drops_the_refusal_fails_all_the_same() {
    let mut net = field_of(unit(), |b, field| {
        b.transition(
            "Reach",
            (TakeArc::new(field).reaching(["Orders In"]).named("field"),),
            (field.named("field").passing_on("field"),),
            |unit: Lent<Net>| {
                let carried = unit.net();
                let notes = place(&carried, "Notes");
                let _ = carried.put(notes, "x".to_owned());
                let _ = carried.remove(notes, token_id(0));
                (unit.pass_on(),)
            },
        );
    });
    let failed = failed_encapsulated(fire_once(&mut net));
    assert!(
        matches!(
            refusal(&failed),
            NetError::EncapsulatedNet {
                act: "put a token into",
                ..
            }
        ),
        "the first refusal: {failed}"
    );
}

/// A token id, for a removal that is refused before the token is looked
/// for. `TokenId` has no public constructor, so it is read off a net.
fn token_id(n: u64) -> petritype::TokenId {
    let mut b = NetBuilder::new();
    let place = b.place::<u64>("P");
    b.port(place);
    let mut net = b.build().expect("a net");
    (0..=n).map(|i| net.put(place, i)).last().expect("one")
}

#[test]
fn a_failed_firing_restores_what_any_failure_restores_and_logs_the_refusal() {
    let mut net = {
        let mut b = NetBuilder::new();
        let field = b.place_nested::<Net>("Field");
        let letters = b.place::<String>("Letters");
        b.seed(field, [unit()]);
        b.seed(letters, ["Dear Ada".to_owned()]);
        b.transition(
            "Forge",
            (
                TakeArc::new(letters).named("letters"),
                TakeArc::new(field).named("field"),
            ),
            (field.named("field").passing_on("field"),),
            |letter: Lent<String>, unit: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
                let carried = unit.net();
                carried.put(place(&carried, "Notes"), (*letter).clone())?;
                Ok((unit.pass_on(),))
            },
        );
        b.build().expect("a field")
    };
    net.record_events(true);
    let letters = net.place_named("Letters").expect("Letters");
    let (letter, _) = net.tokens(letters).next().expect("a letter");
    failed_encapsulated(net.step_one());
    assert_eq!(
        net.tokens(letters).map(|(id, _)| id).collect::<Vec<_>>(),
        [letter],
        "the letter is back, with its id"
    );
    let (kind, failure) = net
        .drain_events()
        .find_map(|event| match event {
            Event::Failed { kind, error, .. } => Some((kind, error)),
            _ => None,
        })
        .expect("a Failed event");
    assert!(failure.contains("\"Notes\""), "{failure}");
    assert_eq!(
        kind,
        FailureKind::TransitionFunction,
        "the function broke the rule, which is found when it returns: a failure of the function, not of its result"
    );
}

// ----- a refused write, and a failure after it ---------------------------------

/// What `File`'s function does after it puts a note into the unit's
/// `Notes`, or would have.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Then {
    /// Hands the unit back and returns receipt 7, which its placement
    /// function places along `receipt`.
    Files,
    /// Returns `Err`: the pen broke.
    Errs,
    /// Panics: the pen broke.
    Panics,
    /// Returns receipt 7, and its placement function panics.
    PlacementPanics,
    /// Returns receipt 7, which its placement function places along
    /// `stray`, an output arc of `Stray` and not of `File`.
    Strays,
    /// Passes the refusal on with `?`.
    PassesOn,
    /// Unwraps the refusal.
    Unwraps,
    /// Keeps the refusal, and passes it on, wrapped, once it has done what
    /// it does meanwhile.
    PassesOnLater,
}

/// How `File`'s function fails: the pen broke, or a write was refused.
#[derive(Debug)]
enum Filing {
    PenBroke,
    Refused(NetError),
}

impl fmt::Display for Filing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Filing::PenBroke => f.write_str("the pen broke"),
            Filing::Refused(refusal) => write!(f, "could not file: {refusal}"),
        }
    }
}

impl std::error::Error for Filing {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Filing::PenBroke => None,
            Filing::Refused(refusal) => Some(refusal),
        }
    }
}

impl From<NetError> for Filing {
    fn from(refusal: NetError) -> Filing {
        Filing::Refused(refusal)
    }
}

/// `Field` holding an encapsulated unit, `Receipts`, `Elsewhere` and an
/// empty `Pens`. `File` takes the unit, reaching its port `Orders In`, and,
/// where `writes`, puts a note into its `Notes`, which is no port, and goes
/// on; then does as `then` says, its placement function placing the unit
/// back along `field` and its receipt along `receipt`. `Stray` takes a pen
/// and puts it into `Elsewhere`, and never fires. `File` has `tries`, the
/// next at once, runs inline where `inline`, and counts its calls.
fn filing(
    writes: bool,
    then: Then,
    tries: u32,
    inline: bool,
) -> (Net, TransitionId, Arc<std::sync::atomic::AtomicU32>) {
    filing_with(writes, then, tries, inline, Meanwhile::default())
}

/// What `File` does after its write, before it ends as it is told, and
/// the clock and limits it runs on: nothing, on the net's own, unless set.
#[derive(Default)]
struct Meanwhile {
    clock: Option<petritype::Clock>,
    does: Option<Arc<dyn Fn() + Send + Sync>>,
    limits: Option<Declare>,
}

/// What declares more of `File`.
type Declare = Box<dyn FnOnce(&mut petritype::TransitionBuilder<'_>)>;

/// [`filing`], `File` doing `meanwhile` after its write.
fn filing_with(
    writes: bool,
    then: Then,
    tries: u32,
    inline: bool,
    meanwhile: Meanwhile,
) -> (Net, TransitionId, Arc<std::sync::atomic::AtomicU32>) {
    let calls = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let counted = Arc::clone(&calls);
    let mut file = None;
    let Meanwhile {
        clock,
        does,
        limits,
    } = meanwhile;
    let net = field_of(unit(), |b, field| {
        if let Some(clock) = clock {
            b.clock(clock);
        }
        let receipts = b.place::<u32>("Receipts");
        let elsewhere = b.place::<u32>("Elsewhere");
        let pens = b.place::<u32>("Pens");
        let (back, receipt, stray) = (
            field.named("field").passing_on("field"),
            receipts.named("receipt"),
            elsewhere.named("stray"),
        );
        let (to_field, to_receipts, astray) = (back.arc_ref(), receipt.arc_ref(), stray.arc_ref());
        b.transition(
            "Stray",
            (TakeArc::new(pens).named("pen"),),
            (stray,),
            |pen: Lent<u32>| (*pen,),
        );
        let mut declared = b.transition(
            "File",
            (TakeArc::new(field).reaching(["Orders In"]).named("field"),),
            (back, receipt),
            (move |unit: Lent<Net>| -> Result<(PassOn<Net>, u32), Filing> {
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut kept = None;
                if writes {
                    let carried = unit.net();
                    let put = carried.put(place(&carried, "Notes"), "Forged".to_owned());
                    match then {
                        Then::PassesOn => put?,
                        Then::Unwraps => put.unwrap(),
                        Then::PassesOnLater => kept = put.err(),
                        _ => drop(put),
                    }
                }
                if let Some(does) = &does {
                    does();
                }
                match (then, kept) {
                    (Then::Errs, _) => Err(Filing::PenBroke),
                    (Then::Panics, _) => panic!("the pen broke"),
                    (_, Some(refusal)) => Err(Filing::Refused(refusal)),
                    _ => Ok((unit.pass_on(), 7)),
                }
            })
            .placement_function("file", move |(unit, receipt): (PassOn<Net>, u32)| {
                let placed = petritype::Placement::new().along(&to_field, unit);
                match then {
                    Then::PlacementPanics => panic!("no tray for receipt {receipt}"),
                    Then::Strays => placed.along(&astray, receipt),
                    _ => placed.along(&to_receipts, receipt),
                }
            }),
        );
        if tries > 1 {
            declared
                .tries(tries)
                .wait_between_tries(petritype::Timing::after(std::time::Duration::ZERO));
        }
        if inline {
            declared.inline();
        }
        if let Some(limits) = limits {
            limits(&mut declared);
        }
        file = Some(declared.id());
    });
    (net, file.expect("File"), calls)
}

/// What `File` says it did when its placement function sends the receipt
/// along `stray`.
fn strays(net: &Net, file: TransitionId) -> String {
    let elsewhere = net.place_named("Elsewhere").expect("Elsewhere");
    format!(
        "transition \"File\" ({file:?}): pair 1 of its placement names \"stray\" into place \
         \"Elsewhere\" ({elsewhere:?}), which is not an output arc of the transition; its output \
         arcs are \"field\", \"receipt\"; also, output arc \"receipt\" of transition \"File\" carries exactly 1 token, and the \
             firing produced 0: declare the number it produces on the arc, a count, as_many_as, or \
             a range from at_least to at_most, at_most_any or at_most_as_many_as"
    )
}

/// What `File` failed with, fired by name and waited for, and what its
/// `Failed` said; the unit is back in `Field`, and nothing was placed.
fn file_once(net: &mut Net, file: TransitionId) -> (FiringFailed, String) {
    net.record_events(true);
    let failed = failed_with(net.fire_and_wait(file).expect_err("File fails"));
    let told = net
        .drain_events()
        .find_map(|event| match event {
            Event::Failed { error, .. } => Some(error),
            _ => None,
        })
        .expect("a Failed");
    assert_eq!(net.count(net.place_named("Field").expect("Field")), 1);
    for empty in ["Receipts", "Elsewhere"] {
        assert_eq!(net.count(net.place_named(empty).expect("a place")), 0);
    }
    (failed, told)
}

/// A transition function that goes on after a write refused to it fails
/// with the refusal, of its kind, whatever came after; what failed after
/// it, the function itself, its placement function or its result, is kept
/// beside it and told after it, on a thread and inline alike.
#[test]
fn a_failure_after_a_refused_write_is_told_after_the_refusal() {
    for inline in [false, true] {
        let stray = {
            let (net, file, _) = filing(true, Then::Strays, 1, inline);
            strays(&net, file)
        };
        for (then, kind, later) in [
            (
                Then::Errs,
                FailureKind::TransitionFunction,
                "its transition function failed: the pen broke".to_owned(),
            ),
            (
                Then::Panics,
                FailureKind::TransitionFunction,
                "its transition function failed: panicked: the pen broke".to_owned(),
            ),
            (
                Then::PlacementPanics,
                FailureKind::PlacementFunction,
                "its placement function failed: panicked: no tray for receipt 7".to_owned(),
            ),
            (
                Then::Strays,
                FailureKind::Unplaced,
                format!("its result could not be placed: {stray}"),
            ),
        ] {
            let case = format!("{then:?}, inline {inline}");
            let (mut net, file, _) = filing(true, then, 1, inline);
            let (failed, told) = file_once(&mut net, file);
            assert_eq!(
                failed.kind,
                FailureKind::TransitionFunction,
                "{case}: the refusal's"
            );
            assert!(
                matches!(refusal(&failed), NetError::EncapsulatedNet { place, .. } if place.as_deref() == Some("Notes")),
                "{case}: {failed}"
            );
            let after = failed.later.as_ref().expect("a later failure");
            assert_eq!(after.kind, kind, "{case}");
            assert_eq!(after.to_string(), later, "{case}");
            let both = format!("{}; then {later}", failed.error);
            assert_eq!(failed.error_text(), both, "{case}");
            assert_eq!(told, both, "{case}: the Failed says both, in order");
            assert!(
                failed.to_string().ends_with(&format!(" failed: {both}")),
                "{case}: {failed}"
            );
        }
    }
}

/// The text a caller names nets in gives both failures too, each in its
/// own words.
#[test]
fn a_failure_after_a_refused_write_is_told_after_it_in_the_caller_s_words() {
    let (mut net, file, _) = filing(true, Then::Errs, 1, false);
    net.record_events(true);
    let _ = net.fire_and_wait(file);
    let told = net
        .drain_events_naming(|_| "the unit".to_owned())
        .into_iter()
        .find_map(|event| match event {
            Event::Failed { error, .. } => Some(error),
            _ => None,
        })
        .expect("a Failed");
    assert!(
        told.starts_with("cannot put a token into \"Notes\" from outside the unit,"),
        "{told}"
    );
    assert!(
        told.ends_with("; then its transition function failed: the pen broke"),
        "{told}"
    );
}

/// A refused write alone fails the firing as before, with nothing after
/// it, also where the result could have been placed; and a failure with no
/// refused write before it is told alone, of its own kind.
#[test]
fn a_refused_write_alone_and_a_failure_alone_are_told_alone() {
    let (mut net, file, _) = filing(true, Then::Files, 1, false);
    let (failed, told) = file_once(&mut net, file);
    assert_eq!(failed.kind, FailureKind::TransitionFunction);
    assert!(failed.later.is_none(), "{failed}");
    assert_eq!(told, failed.error.to_string());
    assert!(matches!(refusal(&failed), NetError::EncapsulatedNet { .. }));

    for (then, kind) in [
        (Then::Errs, FailureKind::TransitionFunction),
        (Then::Panics, FailureKind::TransitionFunction),
        (Then::PlacementPanics, FailureKind::PlacementFunction),
        (Then::Strays, FailureKind::Unplaced),
    ] {
        let (mut net, file, _) = filing(false, then, 1, false);
        let (failed, told) = file_once(&mut net, file);
        assert_eq!(failed.kind, kind, "{then:?}");
        assert!(failed.later.is_none(), "{then:?}: {failed}");
        assert_eq!(told, failed.error.to_string(), "{then:?}");
        assert_eq!(failed.error_text(), told, "{then:?}");
    }

    let (mut net, file, _) = filing(false, Then::Files, 1, false);
    net.fire_and_wait(file).expect("nothing refused: it lands");
    assert_eq!(net.count(net.place_named("Receipts").expect("Receipts")), 1);
}

/// A function that passes the refusal on, with `?` or by unwrapping it,
/// failed once: the firing fails with the refusal alone.
#[test]
fn a_function_that_passes_the_refusal_on_fails_with_it_alone() {
    for then in [Then::PassesOn, Then::Unwraps] {
        let (mut net, file, _) = filing(true, then, 1, false);
        let (failed, told) = file_once(&mut net, file);
        assert_eq!(failed.kind, FailureKind::TransitionFunction, "{then:?}");
        assert!(
            matches!(refusal(&failed), NetError::EncapsulatedNet { .. }),
            "{then:?}"
        );
        assert!(failed.later.is_none(), "{then:?}: {failed}");
        assert_eq!(told, failed.error.to_string(), "{then:?}");
    }
}

/// A try that fails so is told with both, and so is the firing when its
/// last try fails the same way, each of the two failures alone being one a
/// try is tried again for; nothing either try produced is placed, and the
/// unit goes back to `Field`.
#[test]
fn a_try_that_fails_after_a_refused_write_tells_both() {
    for (then, after) in [
        (Then::Errs, "its transition function failed: the pen broke"),
        (
            Then::PlacementPanics,
            "its placement function failed: panicked: no tray for receipt 7",
        ),
    ] {
        let (mut net, file, calls) = filing(true, then, 2, false);
        net.record_events(true);
        let failed = failed_with(net.fire_and_wait(file).expect_err("File fails"));
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            2,
            "{then:?}: both tries ran"
        );
        let both = format!("{}; then {after}", failed.error);
        assert_eq!(failed.error_text(), both, "{then:?}");
        assert_eq!(failed.kind, FailureKind::TransitionFunction, "{then:?}");
        let told: Vec<(FailureKind, String)> = net
            .drain_events()
            .filter_map(|event| match event {
                Event::TryFailed { kind, error, .. } | Event::Failed { kind, error, .. } => {
                    Some((kind, error))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            told,
            [
                (FailureKind::TransitionFunction, both.clone()),
                (FailureKind::TransitionFunction, both)
            ],
            "{then:?}"
        );
        assert_eq!(net.count(net.place_named("Field").expect("Field")), 1);
        assert_eq!(net.count(net.place_named("Receipts").expect("Receipts")), 0);
    }
}

/// Alone, a result that cannot be placed ends the firing whatever tries
/// remain; told after a refused write, it does the same: one `Failed` at
/// the first try, no `TryFailed`, the kind and the text as with one try,
/// on a thread and inline.
#[test]
fn a_result_that_cannot_be_placed_after_a_refused_write_ends_the_firing_whatever_tries_remain() {
    for inline in [false, true] {
        let (mut net, file, _) = filing(true, Then::Strays, 1, inline);
        let (once, _) = file_once(&mut net, file);
        let (mut net, file, calls) = filing(true, Then::Strays, 2, inline);
        net.record_events(true);
        let failed = failed_with(net.fire_and_wait(file).expect_err("File fails"));
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "inline {inline}: one try"
        );
        let told: Vec<(&str, FailureKind, String)> = net
            .drain_events()
            .filter_map(|event| match event {
                Event::TryFailed { kind, error, .. } => Some(("TryFailed", kind, error)),
                Event::Failed { kind, error, .. } => Some(("Failed", kind, error)),
                _ => None,
            })
            .collect();
        assert_eq!(
            told,
            [(
                "Failed",
                FailureKind::TransitionFunction,
                failed.error_text()
            )],
            "inline {inline}"
        );
        assert_eq!(failed.kind, once.kind, "inline {inline}");
        let (later, alone) = (
            failed.later.as_ref().expect("the result follows"),
            once.later.as_ref().expect("the result follows"),
        );
        assert_eq!(later.kind, FailureKind::Unplaced, "inline {inline}");
        assert_eq!(later.to_string(), alone.to_string(), "inline {inline}");
        assert_eq!(
            failed.error_text(),
            format!("{}; then {later}", failed.error),
            "inline {inline}: as with one try"
        );
    }
}

/// A passed deadline and a cancel each end the firing alone, whatever
/// tries remain, and so they do with a refused write told after them.
#[test]
fn a_refused_write_after_a_deadline_or_a_cancel_ends_the_firing_whatever_tries_remain() {
    for deadline in [true, false] {
        let limit = if deadline {
            Limit::DeadlinePassed
        } else {
            Limit::TimedOut
        };
        let mut o = overrun(Runs::Thread, limit, Then::Files, 2);
        let firing = if deadline {
            o.ended_late(Runs::Thread)
        } else {
            let returns = Returns::of(&mut o.net);
            let firing = o.begun();
            o.net.cancel_in_flight();
            o.gate.open();
            returns.next();
            o.net.catch_up().unwrap();
            firing
        };
        let kind = if deadline {
            FailureKind::DeadlinePassed
        } else {
            FailureKind::Cancelled
        };
        let failed = firing
            .outcome()
            .and_then(petritype::Outcome::failure)
            .expect("failed")
            .clone();
        let told: Vec<(FailureKind, String)> = o
            .told()
            .into_iter()
            .map(|(kind, error, _)| (kind, error))
            .collect();
        assert_eq!(
            told,
            [(kind, refusal_after(&failed))],
            "deadline {deadline}"
        );
        assert!(!firing.is_between_tries(), "deadline {deadline}");
    }
}

/// A try fails after a refused write, and its wait between tries then
/// fails: the wait's error leads, then the try as its `TryFailed` would
/// have told it, both its failures in order; `later` is the try's first,
/// the refusal, and its own `later` the failure after it.
#[test]
fn a_try_that_failed_twice_is_told_whole_after_the_wait_that_then_failed() {
    let no_wait = || {
        petritype::Timing::wait_function(
            "no_wait",
            (),
            |_: std::time::SystemTime, _: u32| -> Option<std::time::SystemTime> {
                panic!("no wait for you")
            },
        )
    };
    for (then, after) in [
        (Then::Errs, "its transition function failed: the pen broke"),
        (
            Then::PlacementPanics,
            "its placement function failed: panicked: no tray for receipt 7",
        ),
    ] {
        let meanwhile = Meanwhile {
            limits: Some(Box::new(move |file| {
                file.wait_between_tries(no_wait());
            })),
            ..Meanwhile::default()
        };
        let (mut net, file, calls) = filing_with(true, then, 2, false, meanwhile);
        let (failed, told) = file_once(&mut net, file);
        assert_eq!(
            calls.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "{then:?}"
        );
        assert_eq!(failed.kind, FailureKind::NetFunction, "{then:?}");
        assert!(failed.error.is::<petritype::WaitFailed>(), "{then:?}");
        let tried = failed.later.as_ref().expect("the try follows the wait");
        assert_eq!(tried.kind, FailureKind::TransitionFunction, "{then:?}");
        assert!(
            matches!(tried.error.downcast_ref::<NetError>(), Some(NetError::EncapsulatedNet { place, .. }) if place.as_deref() == Some("Notes")),
            "{then:?}: {tried}"
        );
        let its_later = tried.later.as_ref().expect("the try's own later failure");
        assert_eq!(its_later.to_string(), after, "{then:?}");
        let both = format!(
            "the wait_between_tries of firing 1 of transition \"File\" panicked: no wait for you; \
             its try had failed: {}; then {after}",
            tried.error
        );
        assert_eq!(failed.error_text(), both, "{then:?}");
        assert_eq!(told, both, "{then:?}: the Failed, in the library's words");

        // A caller that names nets its own way reads the try in its words,
        // as its `TryFailed` would have told it: the refused write's net as
        // it names it, and the rest in the library's words.
        let meanwhile = Meanwhile {
            limits: Some(Box::new(move |file| {
                file.wait_between_tries(no_wait());
            })),
            ..Meanwhile::default()
        };
        let (mut net, file, _) = filing_with(true, then, 2, false, meanwhile);
        net.record_events(true);
        let unit = unit_id(&net);
        let failed = failed_with(net.fire_and_wait(file).expect_err("File fails"));
        let both = failed.error_text();
        assert!(both.contains("; its try had failed: "), "{then:?}: {both}");
        let named = net
            .drain_events_naming(|_| "the unit".to_owned())
            .into_iter()
            .find_map(|event| match event {
                Event::Failed { error, .. } => Some(error),
                _ => None,
            })
            .expect("a Failed");
        let library = format!("net \"{unit:?}\"");
        assert!(both.contains(&library), "{then:?}: {both}");
        assert_eq!(named, both.replace(&library, "the unit"), "{then:?}");
    }
}

/// A try fails after a refused write, and then a cancel, or its deadline,
/// ends the firing between tries: the cancel or the deadline leads, then
/// the try as its `TryFailed` told it, both its failures in order; `later`
/// is the try's first, the refusal, and its own `later` the failure after
/// it. A caller that names nets its own way reads the try in its words, as
/// its `TryFailed` was written.
#[test]
fn a_try_that_failed_twice_is_told_whole_after_a_cancel_or_a_deadline_between_tries() {
    let nine = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000);
    for deadline in [false, true] {
        for (then, after) in [
            (Then::Errs, "its transition function failed: the pen broke"),
            (
                Then::PlacementPanics,
                "its placement function failed: panicked: no tray for receipt 7",
            ),
        ] {
            let case = format!("{then:?}, deadline {deadline}");
            let meanwhile = Meanwhile {
                clock: Some(petritype::Clock::simulated(nine)),
                limits: Some(Box::new(|file| {
                    file.wait_between_tries(petritype::Timing::after(
                        std::time::Duration::from_secs(10),
                    ))
                    .net_time_deadline(petritype::Timing::after(std::time::Duration::from_secs(1)));
                })),
                ..Meanwhile::default()
            };
            let (mut net, file, calls) = filing_with(true, then, 2, false, meanwhile);
            net.record_events(true);
            let unit = unit_id(&net);
            let firing = net.fire(file).unwrap().expect("named");
            let waited = net.wait(std::slice::from_ref(&firing)).unwrap();
            assert!(matches!(waited[..], [Waited::BetweenTries(_)]), "{case}");
            if deadline {
                net.advance().unwrap();
                net.catch_up().unwrap();
            } else {
                net.cancel(firing.id()).unwrap();
            }
            let failed = firing
                .outcome()
                .and_then(petritype::Outcome::failure)
                .expect("failed")
                .clone();
            let kind = if deadline {
                FailureKind::DeadlinePassed
            } else {
                FailureKind::Cancelled
            };
            assert_eq!(failed.kind, kind, "{case}");
            let tried = failed.later.as_ref().expect("the try follows");
            assert_eq!(tried.kind, FailureKind::TransitionFunction, "{case}");
            assert!(
                matches!(tried.error.downcast_ref::<NetError>(), Some(NetError::EncapsulatedNet { place, .. }) if place.as_deref() == Some("Notes")),
                "{case}: {tried}"
            );
            let its_later = tried.later.as_ref().expect("the try's own later failure");
            assert_eq!(its_later.to_string(), after, "{case}");
            let its_try = format!("{}; then {after}", tried.error);
            let both = format!("{}; its try had failed: {its_try}", failed.error);
            assert_eq!(failed.error_text(), both, "{case}");
            assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1, "{case}");

            let library = format!("net \"{unit:?}\"");
            assert!(both.contains(&library), "{case}: {both}");
            let named: Vec<(&str, String)> = net
                .drain_events_naming(|_| "the unit".to_owned())
                .into_iter()
                .filter_map(|event| match event {
                    Event::TryFailed { error, .. } => Some(("TryFailed", error)),
                    Event::Failed { error, .. } => Some(("Failed", error)),
                    _ => None,
                })
                .collect();
            assert_eq!(
                named,
                [
                    ("TryFailed", its_try.replace(&library, "the unit")),
                    ("Failed", both.replace(&library, "the unit"))
                ],
                "{case}"
            );
        }
    }
}

/// The id of the unit in `Field`.
fn unit_id(net: &Net) -> petritype::NetId {
    let field = net.place_named("Field").expect("Field");
    let (token, _) = net.tokens(field).next().expect("the unit");
    net.nested(field, token).expect("its nets")[0].1.id()
}

/// A try that fails with a refused write tells it on its `TryFailed` in the
/// words of a caller that names nets its own way, as the firing's `Failed`
/// does, the net named as the hold recorded it.
#[test]
fn a_try_s_refused_write_is_told_in_the_caller_s_words() {
    let (mut net, file, _) = filing(true, Then::Files, 2, false);
    net.record_events(true);
    let unit = unit_id(&net);
    let _ = net.fire_and_wait(file);
    let named: Vec<(&str, String)> = net
        .drain_events_naming(|mention| {
            assert_eq!(mention.id, Some(unit), "{mention:?}");
            "the unit".to_owned()
        })
        .into_iter()
        .filter_map(|event| match event {
            Event::TryFailed { error, .. } => Some(("try_failed", error)),
            Event::Failed { error, .. } => Some(("failed", error)),
            _ => None,
        })
        .collect();
    assert_eq!(named.len(), 2, "{named:?}");
    for (what, error) in &named {
        assert!(
            error.starts_with("cannot put a token into \"Notes\" from outside the unit,"),
            "{what}: {error}"
        );
    }
}

/// An abandoned function that passes on, wrapped, the write refused to it
/// before it was abandoned tells it with its return, in the words of a
/// caller that names nets its own way, as the firing's `Failed` told the
/// refusal: after the limit and after a cancel.
#[test]
fn an_abandoned_function_s_refusal_passed_on_is_told_in_the_caller_s_words() {
    for cancel in [false, true] {
        let returned = |naming: bool| {
            let mut o = overrun(Runs::Thread, Limit::TimedOut, Then::PassesOnLater, 1);
            let unit = unit_id(&o.net);
            let returns = Returns::of(&mut o.net);
            o.begun();
            if cancel {
                o.net.cancel_in_flight();
            } else {
                o.hand.move_on(Limit::TimedOut.past());
                o.net.catch_up().unwrap();
            }
            o.gate.open();
            returns.next();
            o.net.catch_up().unwrap();
            let events: Vec<Event> = if naming {
                o.net
                    .drain_events_naming(|mention| {
                        assert_eq!(mention.id, Some(unit), "{mention:?}");
                        "the unit".to_owned()
                    })
                    .into_iter()
                    .collect()
            } else {
                o.net.drain_events().collect()
            };
            let mut told = events.into_iter().filter_map(|event| match event {
                Event::FunctionReturned { error, .. } => error,
                _ => None,
            });
            (told.next().expect("an error told with the return"), unit)
        };
        let (plain, unit) = returned(false);
        let library = format!("net \"{unit:?}\"");
        assert!(
            plain.starts_with("could not file: cannot put a token into \"Notes\" from outside"),
            "cancel {cancel}: {plain}"
        );
        assert!(plain.contains(&library), "cancel {cancel}: {plain}");
        let (named, _) = returned(true);
        assert_eq!(
            named,
            plain.replace(&library, "the unit"),
            "cancel {cancel}"
        );
    }
}

// ----- a refused write after the limit or a cancel -------------------------

/// Where `File` runs as it goes past its limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Runs {
    Thread,
    Inline,
}

/// What ends `File`'s firing: its real-time limit, five seconds on a
/// real-time clock, or its net-time deadline, five minutes on a simulated
/// clock that moves with real time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Limit {
    TimedOut,
    DeadlinePassed,
}

impl Limit {
    fn kind(self) -> FailureKind {
        match self {
            Limit::TimedOut => FailureKind::TimedOut,
            Limit::DeadlinePassed => FailureKind::DeadlinePassed,
        }
    }

    /// How far real time moves to take the firing past it.
    fn past(self) -> std::time::Duration {
        std::time::Duration::from_secs(match self {
            Limit::TimedOut => 6,
            Limit::DeadlinePassed => 360,
        })
    }
}

/// [`filing`] on a clock read from `hand`, moved by hand, `File` writing its
/// note, refused, and going on past `limit`. After the write its function,
/// on a thread, waits at `gate` while the test moves the time on; inline,
/// it moves the time on itself.
struct Overrun {
    net: Net,
    file: TransitionId,
    gate: Gate,
    hand: petritype::ManualTime,
    limit: Limit,
}

fn overrun(runs: Runs, limit: Limit, then: Then, tries: u32) -> Overrun {
    let start = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000);
    let (gate, hand) = (Gate::new(), petritype::ManualTime::new(start));
    let (held, moves) = (gate.clone(), hand.clone());
    let clock = match limit {
        Limit::TimedOut => petritype::Clock::real(),
        Limit::DeadlinePassed => petritype::Clock::simulated(start).rate(1.0),
    };
    let meanwhile = Meanwhile {
        clock: Some(clock.source(hand.clone())),
        does: Some(Arc::new(move || match runs {
            Runs::Thread => held.pass(),
            Runs::Inline => moves.move_on(limit.past()),
        })),
        limits: Some(Box::new(move |file| {
            match limit {
                Limit::TimedOut => file.real_time_limit(std::time::Duration::from_secs(5)),
                Limit::DeadlinePassed => file
                    .real_time_limit(std::time::Duration::from_secs(600))
                    .net_time_deadline(petritype::Timing::after(std::time::Duration::from_secs(
                        300,
                    ))),
            };
        })),
    };
    let (mut net, file, _) = filing_with(true, then, tries, runs == Runs::Inline, meanwhile);
    net.record_events(true);
    Overrun {
        net,
        file,
        gate,
        hand,
        limit,
    }
}

impl Overrun {
    /// `File` fired and, once its function has begun, held past its
    /// write.
    fn begun(&mut self) -> petritype::Firing {
        let firing = self.net.fire(self.file).unwrap().expect("named");
        self.gate.arrivals(1);
        firing
    }

    /// `File` fired and, once its function has ended past its limit, no
    /// call on the net having looked meanwhile, landed.
    fn ended_late(&mut self, runs: Runs) -> petritype::Firing {
        if runs == Runs::Inline {
            return self.net.fire(self.file).unwrap().expect("named");
        }
        let returns = Returns::of(&mut self.net);
        let firing = self.begun();
        self.hand.move_on(self.limit.past());
        self.gate.open();
        returns.next();
        self.net.catch_up().unwrap();
        firing
    }

    /// The `TryFailed` and `Failed` events told since, as (kind, error,
    /// abandoned).
    fn told(&mut self) -> Vec<(FailureKind, String, bool)> {
        self.net
            .drain_events()
            .filter_map(|event| match event {
                Event::TryFailed {
                    kind,
                    error,
                    abandoned,
                    ..
                }
                | Event::Failed {
                    kind,
                    error,
                    abandoned,
                    ..
                } => Some((kind, error, abandoned)),
                _ => None,
            })
            .collect()
    }

    /// The unit is back in `Field`, and nothing landed.
    fn as_before(&self) {
        assert_eq!(
            self.net
                .count(self.net.place_named("Field").expect("Field")),
            1
        );
        assert_eq!(
            self.net
                .count(self.net.place_named("Receipts").expect("Receipts")),
            0
        );
    }
}

/// What a firing ended by `failed`'s limit or cancel, its function having
/// gone on from a refused write, tells: what ended it, then the refused
/// write, its transition function's.
fn refusal_after(failed: &FiringFailed) -> String {
    let later = failed.later.as_ref().expect("the refused write follows");
    assert_eq!(later.kind, FailureKind::TransitionFunction);
    assert!(
        matches!(later.error.downcast_ref::<NetError>(), Some(NetError::EncapsulatedNet { place, .. }) if place.as_deref() == Some("Notes")),
        "{later}"
    );
    format!(
        "{}; then its transition function failed: {}",
        failed.error, later.error
    )
}

/// Ended past its limit, the firing is told by the limit, then the refused
/// write; a failure of the function's own after both is told by neither,
/// but the limit says it failed late, and keeps it as its source.
#[test]
fn a_refused_write_is_told_after_the_limit_its_function_then_ran_past() {
    for runs in [Runs::Thread, Runs::Inline] {
        for limit in [Limit::TimedOut, Limit::DeadlinePassed] {
            for (then, late) in [
                (Then::Files, ": it ended late, and its result is refused"),
                (Then::Errs, ": it failed late"),
            ] {
                let case = format!("{runs:?}, {limit:?}, {then:?}");
                let mut o = overrun(runs, limit, then, 1);
                let firing = o.ended_late(runs);
                let failed = firing
                    .outcome()
                    .and_then(petritype::Outcome::failure)
                    .expect("failed")
                    .clone();
                assert_eq!(failed.kind, limit.kind(), "{case}: the limit sets the kind");
                assert!(failed.error.to_string().ends_with(late), "{case}: {failed}");
                let own = std::error::Error::source(&*failed.error);
                if then == Then::Errs {
                    let own = own.expect("its own failure is the limit's source");
                    assert!(
                        matches!(own.downcast_ref::<Filing>(), Some(Filing::PenBroke)),
                        "{case}: {own}"
                    );
                } else {
                    assert!(own.is_none(), "{case}: it returned well");
                }
                let both = refusal_after(&failed);
                assert_eq!(failed.error_text(), both, "{case}");
                assert!(!both.contains("the pen broke"), "{case}: {both}");
                assert_eq!(o.told(), [(limit.kind(), both, false)], "{case}");
                o.as_before();
            }
        }
    }
}

/// A try past its limit after a refused write tells both on its
/// `TryFailed`, and the last on the firing's `Failed`.
#[test]
fn a_try_past_its_limit_after_a_refused_write_tells_both() {
    // The fire makes both tries, the second due as the first failed.
    let mut o = overrun(Runs::Inline, Limit::TimedOut, Then::Files, 2);
    let firing = o.net.fire(o.file).unwrap().expect("named");
    let failed = firing
        .outcome()
        .and_then(petritype::Outcome::failure)
        .expect("failed")
        .clone();
    let both = refusal_after(&failed);
    assert_eq!(
        o.told(),
        [
            (FailureKind::TimedOut, both.clone(), false),
            (FailureKind::TimedOut, both, false)
        ]
    );
    o.as_before();
}

/// A call that finds the firing past its limit, or a cancel, while its
/// function still runs after its refused write, abandons the function and
/// tells the refused write after the limit or the cancel. The function's
/// return tells nothing of it.
#[test]
fn a_refused_write_is_told_after_the_limit_or_cancel_that_abandons_its_function() {
    for ending in [Some(Limit::TimedOut), Some(Limit::DeadlinePassed), None] {
        let case = format!("{ending:?}");
        let limit = ending.unwrap_or(Limit::TimedOut);
        let mut o = overrun(Runs::Thread, limit, Then::Files, 1);
        let returns = Returns::of(&mut o.net);
        let firing = o.begun();
        let ended = match ending {
            Some(limit) => {
                o.hand.move_on(limit.past());
                o.net.catch_up().unwrap()
            }
            None => o.net.cancel_in_flight(),
        };
        assert_eq!(ended, std::slice::from_ref(&firing), "{case}");
        let failed = firing
            .outcome()
            .and_then(petritype::Outcome::failure)
            .expect("failed")
            .clone();
        let kind = ending.map_or(FailureKind::Cancelled, Limit::kind);
        assert_eq!(failed.kind, kind, "{case}");
        assert_eq!(o.net.abandoned().len(), 1, "{case}: its function runs on");
        let both = refusal_after(&failed);
        assert_eq!(o.told(), [(kind, both, true)], "{case}");

        o.gate.open();
        returns.next();
        o.net.catch_up().unwrap();
        let returned: Vec<Option<String>> = o
            .net
            .drain_events()
            .filter_map(|event| match event {
                Event::FunctionReturned { error, .. } => Some(error),
                _ => None,
            })
            .collect();
        assert_eq!(returned, [None], "{case}: a good return, told so");
        o.as_before();
    }
}

/// The text a caller names nets in gives the refused write after the
/// limit, its net known by its id, as the hold recorded it: landed late,
/// on a thread or inline, or found running and abandoned.
#[test]
fn a_refused_write_after_the_limit_is_told_in_the_caller_s_words() {
    for (runs, found_running) in [
        (Runs::Thread, false),
        (Runs::Inline, false),
        (Runs::Thread, true),
    ] {
        let mut o = overrun(runs, Limit::TimedOut, Then::Files, 1);
        let field = o.net.place_named("Field").expect("Field");
        let (token, _) = o.net.tokens(field).next().expect("the unit");
        let unit = o.net.nested(field, token).expect("its nets")[0].1.id();
        if found_running {
            o.begun();
            o.hand.move_on(Limit::TimedOut.past());
            o.net.catch_up().unwrap();
            o.gate.open();
        } else {
            o.ended_late(runs);
        }
        let told = o
            .net
            .drain_events_naming(|mention| {
                if mention.id == Some(unit) {
                    "the unit".to_owned()
                } else {
                    format!("{mention:?}")
                }
            })
            .into_iter()
            .find_map(|event| match event {
                Event::Failed { error, .. } => Some(error),
                _ => None,
            })
            .expect("a Failed");
        assert!(
            told.contains(
                "; then its transition function failed: cannot put a token into \"Notes\" from \
                 outside the unit,"
            ),
            "{runs:?}, found running {found_running}: {told}"
        );
    }
}

#[test]
fn a_transition_function_on_another_thread_is_held_to_the_ports() {
    let mut net = field_of(unit(), |b, field| {
        let arc = TakeArc::new(field).reaching(["Orders In"]).named("field");
        b.transition(
            "Reach",
            (arc,),
            (field.named("field").passing_on("field"),),
            |unit: Lent<Net>| {
                order_then_note_carried(&unit.net());
                (unit.pass_on(),)
            },
        );
    });
    let reach = net.transition_named("Reach").expect("Reach");
    let firing = net.fire(reach).expect("enabled").expect("named");
    let [outcome] = &net.wait(&[firing]).expect("its own")[..] else {
        panic!("one firing waited for");
    };
    let Some(failed) = outcome.failure() else {
        panic!("a failed firing: {outcome:?}");
    };
    assert!(matches!(refusal(failed), NetError::EncapsulatedNet { .. }));
}

// ----- the program's knobs and firing by name -----------------------------------

fn fire_of(net: &Net) -> TransitionId {
    net.transition_named("Fire").expect("Fire")
}

#[test]
fn the_program_keeps_every_knob_and_firing_by_name_on_a_net_that_marks_no_port() {
    for exposed in [false, true] {
        let mut net = unit_seeded(false, exposed, 2);
        let fire = net.transition_named("Fire").expect("Fire");
        let bay = net.place_named("Bay").expect("Bay");
        net.set_param("speed", Speed(2)).expect("a parameter");
        net.apply(Command::set_param("speed", Speed(3)))
            .expect("a parameter");
        net.switch_off(fire).expect("a switch");
        net.switch_on(fire).expect("a switch");
        assert_eq!(net.tie_break(), TieBreak::FirstDeclared, "read, as built");
        net.set_stepping(bay, Stepping::Passive)
            .expect("a stepping rule");
        assert_eq!(
            net.press("noop", Value::None).expect("a press"),
            Pressed::Nothing("noop has nothing to do".into())
        );
        net.fire_and_wait(fire).expect("firing by name");
        let firing = net.fire(fire).expect("launching by name").expect("named");
        assert!(net.wait(&[firing]).expect("and landing")[0].landed());
        assert_eq!(net.fire(None).expect("its choice"), None, "nothing left");
        assert_eq!(net.step().expect("a step"), [], "nothing left");
        assert_eq!(net.counts().landed, 2);
        assert_eq!(net.param::<Speed>("speed"), Some(&Speed(3)));
    }
}

#[test]
fn the_program_keeps_the_events_the_net_s_choice_and_its_step() {
    // On a net no transition function holds, at the top level and lent from
    // inside an encapsulated net, which shields it from writes and not from
    // these.
    for shielded in [false, true] {
        let mut ours = unit_seeded(true, false, 3);
        let mut field = field_of(unit_seeded(true, false, 3), |_, _| {});
        let keep = |unit: &mut Net| {
            unit.record_events(true);
            let fire = fire_of(unit);
            let chosen = unit.fire(None).expect("its choice").expect("Fire");
            assert_eq!(chosen.transition(), fire);
            assert!(unit.wait(&[chosen]).expect("landed")[0].landed());
            let stepped = unit.step().expect("a step");
            assert!(!stepped.is_empty(), "Fire, with orders left");
            assert!(stepped.iter().all(|firing| firing.transition() == fire));
            let outcomes = unit.wait(&stepped).expect("landed");
            assert!(outcomes.iter().all(Waited::landed), "{outcomes:?}");
            assert!(unit.drain_events().count() > 0);
        };
        if shielded {
            with_front(&mut field, keep);
        } else {
            keep(&mut ours);
        }
    }
}

// ----- a token its firing uses up is held by nothing -------------------------

/// What each [`Wreck`] found as it was dropped: whether the transition it
/// switched off on its net is on, read back, and how many events it drained
/// from it.
type Found = Arc<Mutex<Vec<(bool, usize)>>>;

/// A wreck, a token that carries a net, whose `Drop` works the net as the
/// program may: puts a letter at its port, steps it, switches its
/// transition off and drains its events; and keeps what it found.
#[derive(Debug)]
struct Wreck {
    net: Net,
    found: Found,
}

impl Nested for Wreck {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("net", &self.net)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("net", &mut self.net)]
    }
}

impl Drop for Wreck {
    fn drop(&mut self) {
        self.net.record_events(true);
        self.net.put(place(&self.net, "Inbox"), "Late".to_owned());
        let file = self.net.step_one().expect("File").expect("File");
        self.net.switch_off(file).expect("a switch");
        let drained = self.net.drain_events().count();
        let found = (self.net.is_switched_on(file), drained);
        self.found.lock().unwrap().push(found);
    }
}

/// A [`Wreck`] with no `Drop`: what a yard of wrecks is compared with.
#[derive(Debug)]
struct Hulk {
    net: Net,
}

impl Nested for Hulk {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("net", &self.net)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("net", &mut self.net)]
    }
}

/// What a wreck's `Drop` finds: the transition it switched off, off, and the
/// four events its own put, step and switch logged (an `Added`, a
/// `Launched`, a `Landed` and a `Switched`).
const DROPPED: (bool, usize) = (false, 4);

/// A wreck's net: a round that has filed its letter, so that nothing in it
/// is enabled.
fn wrecked() -> Net {
    let mut net = round(&["Letter"]);
    net.step_one().expect("File").expect("File");
    net
}

/// How a yard's `Take` ends for the wreck it takes.
#[derive(Debug, Clone, Copy)]
enum End {
    Crush,
    Fail,
    Tow,
}

/// The failure of [`End::Fail`].
#[derive(Debug)]
struct Seized;

impl fmt::Display for Seized {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the wreck is seized")
    }
}

impl std::error::Error for Seized {}

/// A yard of `T`: `Wrecks`, started with `wreck`, and `Take`, which takes
/// it to crush it into 900 kg in `Scrap`, fails, or tows it on to `Pound`,
/// as `end` says; `Sell` takes the scrap to `Sold`.
fn yard<T: Nested + fmt::Debug>(wreck: T, end: End) -> Net {
    let mut b = NetBuilder::new();
    let wrecks = b.place_nested::<T>("Wrecks");
    let pound = b.place_nested::<T>("Pound");
    let scrap = b.place::<u32>("Scrap");
    let sold = b.place::<u32>("Sold");
    b.seed(wrecks, [wreck]);
    let take = (TakeArc::new(wrecks).named("wreck"),);
    match end {
        End::Crush => {
            b.transition("Take", take, (scrap.named("scrap"),), |_: Lent<T>| {
                (900_u32,)
            });
        }
        End::Fail => {
            b.transition(
                "Take",
                take,
                (scrap.named("scrap"),),
                |_: Lent<T>| -> Result<(u32,), Seized> { Err(Seized) },
            );
        }
        End::Tow => {
            b.transition(
                "Take",
                take,
                (pound.named("pound").passing_on("wreck"),),
                |wreck: Lent<T>| (wreck.pass_on(),),
            );
        }
    }
    b.transition(
        "Sell",
        (TakeArc::new(scrap).named("scrap"),),
        (sold.named("sold").passing_on("scrap"),),
        |kg: Lent<u32>| (kg.pass_on(),),
    );
    let mut yard = b.build().expect("a yard");
    yard.record_events(true);
    yard
}

/// How a yard runs: one step, one deep step of a net that carries it in a
/// token, or the concurrent driver to the end.
#[derive(Debug, Clone, Copy)]
enum Run {
    Step,
    Deep,
    Driver,
}

/// `yard` run as `run` says: the yard, or the net that carries it.
fn ran(mut yard: Net, run: Run) -> Net {
    match run {
        Run::Step => {
            yard.step_one().expect("Take").expect("Take");
            yard
        }
        Run::Deep => {
            let mut b = NetBuilder::new();
            let yards = b.place_nested::<Net>("Yards");
            b.seed(yards, [yard]);
            let mut city = b.build().expect("a city");
            city.record_events(true);
            city.fire_choice_and_wait().expect("Take").expect("Take");
            city
        }
        Run::Driver => {
            drivers::run(&mut yard, Mode::Concurrent, Limits::default()).expect("the yard ran");
            yard
        }
    }
}

/// Each place's count, the enabled set, the firings and the state counter
/// of `net` and of every net its tokens carry, at any depth.
fn marking(net: &Net) -> Vec<(Vec<usize>, Vec<TransitionId>, u64, u64)> {
    let counts = net.places().map(|(place, _)| net.count(place)).collect();
    let mut seen = vec![(
        counts,
        net.enabled(),
        net.counts().landed,
        net.state_counter(),
    )];
    for (place, _) in net.places() {
        for (token, _) in net.tokens(place) {
            for (_, inner) in net.nested(place, token).into_iter().flatten() {
                seen.extend(marking(inner));
            }
        }
    }
    seen
}

/// The events of `net`, drained, each net id they name set to `id` and each
/// launch's time masked: the nets of two twins have ids of their own, and
/// launch at moments of their own.
fn events(net: &mut Net, id: NetId) -> Vec<Event> {
    fn rename(event: &mut Event, id: NetId) {
        if let Event::Nested {
            nested_id, event, ..
        } = event
        {
            *nested_id = id;
            rename(event, id);
        }
    }
    timeless(net.drain_events())
        .into_iter()
        .map(|mut event| {
            rename(&mut event, id);
            event
        })
        .collect()
}

#[test]
fn a_token_its_firing_uses_up_is_held_by_nothing_when_it_drops() {
    let id = NetBuilder::new().build().expect("an empty net").id();
    for run in [Run::Step, Run::Deep, Run::Driver] {
        let found = Found::default();
        let wreck = Wreck {
            net: wrecked(),
            found: Arc::clone(&found),
        };
        let mut wrecks = ran(yard(wreck, End::Crush), run);
        // Dropped in the landing, its `Drop` set the tie-break and drained
        // the events of its net, refused nothing and panicked at nothing.
        assert_eq!(*found.lock().unwrap(), [DROPPED], "{run:?}");
        // And the landing went on as for a token with no `Drop`.
        let mut hulks = ran(yard(Hulk { net: wrecked() }, End::Crush), run);
        assert_eq!(marking(&wrecks), marking(&hulks), "{run:?}");
        assert_eq!(events(&mut wrecks, id), events(&mut hulks, id), "{run:?}");
    }
}

#[test]
fn a_failed_firing_puts_its_token_back_held_by_nothing() {
    let id = NetBuilder::new().build().expect("an empty net").id();
    let found = Found::default();
    let wreck = Wreck {
        net: wrecked(),
        found: Arc::clone(&found),
    };
    let mut wrecks = yard(wreck, End::Fail);
    let mut hulks = yard(Hulk { net: wrecked() }, End::Fail);
    let failed = wrecks.step_one().expect_err("seized").to_string();
    assert_eq!(failed, hulks.step_one().expect_err("seized").to_string());
    assert!(failed.contains("the wreck is seized"), "{failed}");
    assert!(found.lock().unwrap().is_empty(), "back in its place");
    assert_eq!(marking(&wrecks), marking(&hulks));
    assert_eq!(events(&mut wrecks, id), events(&mut hulks, id));
    drop(wrecks);
    assert_eq!(*found.lock().unwrap(), [DROPPED]);
}

/// A yard whose `Take` crushes the wreck it takes, its transition function
/// held at `gate`.
fn held_yard<T: Nested + fmt::Debug>(wreck: T, gate: &Gate) -> Net {
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let wrecks = b.place_nested::<T>("Wrecks");
    let scrap = b.place::<u32>("Scrap");
    b.seed(wrecks, [wreck]);
    b.transition(
        "Take",
        (TakeArc::new(wrecks).named("wreck"),),
        (scrap.named("scrap"),),
        move |_: Lent<T>| {
            held.pass();
            (900_u32,)
        },
    );
    b.build().expect("a yard")
}

/// A firing that outlives its net holds the token it took, and when its
/// result is let go of, its hold on the token's net ends before the token
/// drops, so the token's `Drop` works its net as the program may: whether
/// the handle goes first and the transition function's return lets go of
/// the result, or the function returns first and the result waits with the
/// handle.
#[test]
fn a_firing_that_outlives_its_net_ends_its_hold_before_it_drops_the_token() {
    for handle_first in [false, true] {
        let found = Found::default();
        let wreck = Wreck {
            net: wrecked(),
            found: Arc::clone(&found),
        };
        let gate = Gate::new();
        let mut wrecks = held_yard(wreck, &gate);
        let returns = Returns::of(&mut wrecks);
        let take = wrecks.transition_named("Take").expect("Take");
        let firing = wrecks.fire(take).unwrap().expect("named");
        drop(wrecks);
        assert!(found.lock().unwrap().is_empty(), "the firing holds it");
        if handle_first {
            drop(firing);
            gate.open();
            returns.next();
        } else {
            gate.open();
            returns.next();
            assert!(
                found.lock().unwrap().is_empty(),
                "the result, waiting with the handle, holds it"
            );
            drop(firing);
        }
        assert_eq!(
            *found.lock().unwrap(),
            [DROPPED],
            "the handle first: {handle_first}"
        );
    }
}

#[test]
fn a_token_its_firing_passes_on_is_not_dropped() {
    let id = NetBuilder::new().build().expect("an empty net").id();
    let found = Found::default();
    let wreck = Wreck {
        net: wrecked(),
        found: Arc::clone(&found),
    };
    let mut wrecks = yard(wreck, End::Tow);
    let mut hulks = yard(Hulk { net: wrecked() }, End::Tow);
    let lot = wrecks.place_named("Wrecks").expect("Wrecks");
    let pound = wrecks.place_named("Pound").expect("Pound");
    let towed = |net: &Net, place| {
        let (token, _) = net.tokens(place).next().expect("a wreck");
        net.nested(place, token).expect("nested")[0].1.id()
    };
    let before = towed(&wrecks, lot);
    wrecks.step_one().expect("Take").expect("Take");
    hulks.step_one().expect("Take").expect("Take");
    assert!(found.lock().unwrap().is_empty(), "in the pound");
    assert_eq!(towed(&wrecks, pound), before, "with its own net");
    assert_eq!(marking(&wrecks), marking(&hulks));
    assert_eq!(events(&mut wrecks, id), events(&mut hulks, id));
    drop(wrecks);
    assert_eq!(*found.lock().unwrap(), [DROPPED]);
}

// ----- a carried net runs on its own turns -----------------------------------

/// A workshop: `Orders In`, its port, seeded with 1 to 6, `Cut` from there
/// to `Cut`, and `Sand` from there to `Done`, whose functions the
/// concurrent driver runs on threads.
fn workshop() -> Net {
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders In");
    let cut = b.place::<u32>("Cut");
    let done = b.place::<u32>("Done");
    b.port(orders);
    b.seed(orders, 1..=6);
    b.transition(
        "Cut",
        (TakeArc::new(orders).named("orders"),),
        (cut.named("cut"),),
        |n: Lent<u32>| (*n * 10,),
    );
    b.transition(
        "Sand",
        (TakeArc::new(cut).named("cut"),),
        (done.named("done"),),
        |n: Lent<u32>| (*n + 1,),
    );
    b.build().expect("a workshop")
}

/// What a workshop's `Done` holds, in order, once it has run in `mode`,
/// passed on by a take arc and run on its own turns in the field's run,
/// since a carried net fires on its own turn, never in a transition
/// function's.
fn driven(mode: Mode) -> Vec<u32> {
    let mut b = NetBuilder::new();
    let go = b.place::<u32>("Go");
    let field = b.place_nested::<Net>("Field");
    let parked = b.place_nested::<Net>("Parked");
    b.seed(go, [1]);
    b.seed(field, [workshop()]);
    // The field's own run leaves the workshop alone until a take passes it
    // on to `Parked`, where it runs on its own turns.
    b.stepping(field, Stepping::Passive);
    b.transition(
        "Drive",
        (
            TakeArc::new(go).named("go"),
            TakeArc::new(field).named("field"),
        ),
        (parked.named("parked").passing_on("field"),),
        |_: Lent<u32>, unit: Lent<Net>| (unit.pass_on(),),
    );
    let mut net = b.build().expect("a field");
    drivers::run(&mut net, mode, Limits::default()).expect("the workshop ran");
    let (token, _) = net.tokens(parked.id()).next().expect("the workshop");
    let workshop = net.token::<Net>(parked.id(), token).expect("a net");
    let done = workshop.place_named("Done").expect("Done");
    let mut done: Vec<u32> = workshop
        .tokens(done)
        .filter_map(|(token, _)| workshop.token::<u32>(done, token).copied())
        .collect();
    done.sort_unstable();
    done
}

#[test]
fn a_carried_net_runs_in_either_mode_with_the_same_marking() {
    let sequential = driven(Mode::Sequential);
    assert_eq!(sequential, [11, 21, 31, 41, 51, 61]);
    assert_eq!(driven(Mode::Concurrent), sequential);
}

// ----- a transition function puts out a token with a new net for one it took ---

#[test]
fn a_transition_function_that_puts_out_a_net_it_built_for_one_it_took_has_made_a_new_net() {
    let mut net = field_of(unit(), |b, field| {
        b.transition(
            "Reach",
            (TakeArc::new(field).named("field"),),
            (field.named("field"),),
            |_: Lent<Net>| {
                let mut fresh = unit();
                fresh
                    .set_param("speed", Speed(6))
                    .expect("a net the function built is its own");
                (fresh,)
            },
        );
    });
    let before = front(&net).id();
    net.step_one().expect("let through").expect("Reach");
    assert_eq!(front(&net).param::<Speed>("speed"), Some(&Speed(6)));
    assert_ne!(front(&net).id(), before, "a new net, with an id of its own");
}

/// A courier, a token that carries a net, its round.
#[derive(Debug)]
struct Courier {
    round: Net,
}

impl Nested for Courier {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("round", &self.round)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("round", &mut self.round)]
    }
}

/// A round: `Inbox`, its port, started with `inbox`, and `File`, the
/// round's own move, from there to `Ledger`.
fn round(inbox: &[&str]) -> Net {
    let mut b = NetBuilder::new();
    let inbox_place = b.place::<String>("Inbox");
    let ledger = b.place::<String>("Ledger");
    b.port(inbox_place);
    b.seed(inbox_place, inbox.iter().map(|letter| (*letter).to_owned()));
    b.transition(
        "File",
        (TakeArc::new(inbox_place).named("inbox_place"),),
        (ledger.named("ledger").passing_on("inbox_place"),),
        |letter: Lent<String>| (letter.pass_on(),),
    );
    b.build().expect("a round")
}

/// An encapsulated depot whose `Restart` takes the courier and puts out a
/// new one with a new round, with a parcel in its inbox: a game that resets
/// a character swaps its whole net.
fn depot() -> Net {
    let mut b = NetBuilder::new();
    let couriers = b.place_nested::<Courier>("Couriers");
    let orders = b.place::<String>("Orders");
    let done = b.place::<String>("Done");
    b.port(orders);
    b.seed(couriers, [Courier { round: round(&[]) }]);
    b.seed(orders, ["Restart".to_owned()]);
    b.transition(
        "Restart",
        (
            TakeArc::new(couriers).named("couriers"),
            TakeArc::new(orders).named("orders"),
        ),
        (
            done.named("done").passing_on("orders"),
            couriers.named("couriers"),
        ),
        |_: Lent<Courier>, order: Lent<String>| {
            let restarted = Courier {
                round: round(&["Parcel"]),
            };
            (order.pass_on(), restarted)
        },
    );
    b.build().expect("a depot")
}

/// The ids of the nets the depot's couriers carry.
fn rounds(depot: &Net) -> Vec<NetId> {
    let couriers = depot.place_named("Couriers").expect("Couriers");
    depot
        .tokens(couriers)
        .flat_map(|(token, _)| depot.nested(couriers, token).expect("nested"))
        .map(|(_, round)| round.id())
        .collect()
}

#[test]
fn a_new_net_in_a_token_a_transition_function_puts_out_is_told_as_a_new_net() {
    let mut net = depot();
    net.record_events(true);
    let couriers = net.place_named("Couriers").expect("Couriers");
    let (courier, _) = net.tokens(couriers).next().expect("a courier");
    let [old] = rounds(&net)[..] else {
        panic!("one round");
    };
    let restart = net.transition_named("Restart").expect("Restart");
    // Restart, then the new round's File, the round stepped inner first.
    let step = net
        .fire_choice_and_wait()
        .expect("Restart")
        .expect("Restart");
    assert_eq!((step.transition(), step.path()), (restart, &[][..]));
    let (restarted, _) = net.tokens(couriers).next().expect("a courier");
    assert_ne!(restarted, courier, "a new token");
    let step = net.fire_choice_and_wait().expect("File").expect("File");
    let [new] = rounds(&net)[..] else {
        panic!("one round");
    };
    assert_ne!(
        new, old,
        "the new net has an id of its own, and the old one is gone"
    );
    assert!(
        matches!(step.path(), [PathStep::Token { token, .. }] if *token == restarted)
            && step.nested_ids() == [new],
        "{step:?}"
    );
    // The firing consumed the old courier and produced the new one, and
    // every event of the net the new one carries names the new net.
    let events: Vec<Event> = net.drain_events().collect();
    let first = FiringId::new(1);
    assert!(
        matches!(&events[0], Event::Launched { firing, transition, tokens: Some(tokens), .. }
        if *firing == first
            && *transition == restart
            && tokens.contains(&InputToken {
                arc: 0,
                place: couriers,
                id: courier,
                does: Does::Take,
            })),
        "{events:?}"
    );
    assert!(
        matches!(&events[1], Event::Landed { firing, transition, produced, .. }
        if *firing == first
            && *transition == restart
            && produced.contains(&PlacedToken {
                arc: 1,
                place: couriers,
                id: restarted,
            })),
        "{events:?}"
    );
    let told: Vec<(NetId, &Event)> = events
        .iter()
        .filter_map(|event| match event {
            Event::Nested {
                nested_id, event, ..
            } => Some((*nested_id, &**event)),
            _ => None,
        })
        .collect();
    let carried = net.nested(couriers, restarted).expect("nested")[0].1;
    let file = carried.transition_named("File").expect("File");
    assert!(
        matches!(&told[..], [
                (launched_in, Event::Launched { transition: launched, .. }),
                (landed_in, Event::Landed { transition: landed, .. }),
            ]
            if *launched_in == new && *launched == file
                && *landed_in == new && *landed == file),
        "{told:?}"
    );
    assert_eq!(strings(carried, "Ledger"), ["Parcel"]);
}

// ----- a net a transition function holds, and the nets inside it -------------

/// A post: `Inbox`, a port unless `port` is false, and `Ledger`, its own
/// place, starting with `ledger`; a `Speed` parameter. Declared exposed when
/// `exposed` is. With `serde` both places are serializable, for an import.
fn post_of(port: bool, exposed: bool, ledger: &[&str]) -> Net {
    let mut b = NetBuilder::new();
    let inbox = b.place::<String>("Inbox");
    let ledger_place = b.place::<String>("Ledger");
    #[cfg(feature = "serde")]
    {
        b.serializable(inbox);
        b.serializable(ledger_place);
    }
    if port {
        b.port(inbox);
    }
    if exposed {
        b.exposed();
    }
    b.seed(ledger_place, ledger.iter().map(|entry| (*entry).to_owned()));
    b.param("speed", Speed(1));
    b.build().expect("a post")
}

/// An encapsulated post.
fn post() -> Net {
    post_of(true, false, &[])
}

/// How a refusal names a net built without a template: by its id.
fn name(net: &Net) -> String {
    format!("{:?}", net.id())
}

/// Puts `"Letter"` at `place` of `net`.
fn put_at(net: &mut Net, place: &str) -> Result<petritype::TokenId, NetError> {
    let place = net.place_ref::<String>(place).expect("a place of strings");
    net.try_put(place, "Letter".to_owned())
}

/// Puts `"Letter"` at `place` of a net a transition function took, as the
/// firing lands.
fn put_carried(net: &CarriedNet<'_>, place: &str) -> Result<(), NetError> {
    let place = net.place_ref::<String>(place).expect("a place of strings");
    net.put(place, "Letter".to_owned())
}

/// Calls `f` with the net of the front token of `place`, through
/// `nested_scope`.
fn in_token<R>(net: &mut Net, place: &str, f: impl FnOnce(&mut Net) -> R) -> R {
    let place = net.place_named(place).expect("a place");
    let (token, _) = net.tokens(place).next().expect("a token");
    net.nested_scope(place, token, |nets| f(nets[0].1))
        .expect("a nested place")
}

/// Calls `f` with the subnet of `place`, through `subnet_scope`.
fn in_subnet<R>(net: &mut Net, place: &str, f: impl FnOnce(&mut Net) -> R) -> R {
    let place = net.place_named(place).expect("a place");
    net.subnet_scope(place, f).expect("a subnet place")
}

/// The net of the front token of `place`, to read.
fn token_net<'a>(net: &'a Net, place: &str) -> &'a Net {
    let place = net.place_named(place).expect("a place");
    let (token, _) = net.tokens(place).next().expect("a token");
    net.nested(place, token).expect("a nested place")[0].1
}

/// The subnet of `place`, to read.
fn subnet_of<'a>(net: &'a Net, place: &str) -> &'a Net {
    net.subnet(net.place_named(place).expect("a place"))
        .expect("a subnet place")
}

/// Which refusal an error was, and where.
fn why(error: &NetError) -> (EncapsulatedRefusal, Option<String>, String) {
    match error {
        NetError::EncapsulatedNet {
            why, place, net, ..
        } => (why.clone(), place.clone(), net.clone()),
        other => panic!("a EncapsulatedNet refusal, not {other:?}"),
    }
}

/// An office around `unit`: `Letters` holding one letter, `Posts` holding
/// the unit (passive), `Done`, and `Use`, which takes the letter and the
/// unit through a take arc reaching `reach`; the transition function does
/// `act` to the unit and passes both on. Declared exposed when `exposed`
/// is.
fn office(unit: Net, reach: &[&str], act: fn(&CarriedNet<'_>), exposed: bool) -> Net {
    let mut b = NetBuilder::new();
    let letters = b.place::<String>("Letters");
    let posts = b.place_nested::<Net>("Posts");
    let done = b.place::<String>("Done");
    b.seed(letters, ["Letter".to_owned()]);
    b.seed(posts, [unit]);
    b.stepping(posts, Stepping::Passive);
    if exposed {
        b.exposed();
    }
    let reach: Vec<String> = reach.iter().map(|name| (*name).to_owned()).collect();
    b.transition(
        "Use",
        (
            TakeArc::new(letters).named("letters"),
            TakeArc::new(posts).reaching(reach).named("posts"),
        ),
        (
            done.named("done").passing_on("letters"),
            posts.named("posts").passing_on("posts"),
        ),
        move |letter: Lent<String>, unit: Lent<Net>| {
            act(&unit.net());
            (letter.pass_on(), unit.pass_on())
        },
    );
    b.build().expect("an office")
}

/// The refusal the one firing of `net` failed with.
fn failure(net: &mut Net) -> (EncapsulatedRefusal, Option<String>, String) {
    let failed = failed_with(net.step_one().expect_err("the function is refused"));
    why(refusal(&failed))
}

/// A unit holding `sack` in `Sacks` (passive), `Inbox` its port.
fn holding(sack: Net, exposed: bool) -> Net {
    let mut b = NetBuilder::new();
    let inbox = b.place::<String>("Inbox");
    let sacks = b.place_nested::<Net>("Sacks");
    b.port(inbox);
    b.seed(sacks, [sack]);
    b.stepping(sacks, Stepping::Passive);
    if exposed {
        b.exposed();
    }
    b.build().expect("a unit with a sack")
}

#[test]
fn a_net_inside_the_net_of_a_token_is_shielded_by_the_nearest_encapsulated_net_around() {
    // The program is refused by the nearest encapsulated net around the sack.
    for unit_exposed in [false, true] {
        let mut net = office(holding(post(), unit_exposed), &[], |_| {}, false);
        let office_name = name(&net);
        let unit_name = name(token_net(&net, "Posts"));
        let refused = in_token(&mut net, "Posts", |unit| {
            in_token(unit, "Sacks", |sack| put_at(sack, "Inbox"))
        })
        .expect_err("shielded");
        let around = if unit_exposed { office_name } else { unit_name };
        assert_eq!(
            why(&refused),
            (
                EncapsulatedRefusal::Around { net: around },
                Some("Inbox".to_owned()),
                name(token_net(token_net(&net, "Posts"), "Sacks"))
            )
        );
    }

    // Every net around declared exposed: the program's write lands.
    let mut net = office(holding(post(), true), &["Inbox"], |_| {}, true);
    in_token(&mut net, "Posts", |unit| {
        in_token(unit, "Sacks", |sack| put_at(sack, "Inbox"))
    })
    .expect("every net around is exposed");
    let sack = token_net(token_net(&net, "Posts"), "Sacks");
    assert_eq!(strings(sack, "Inbox"), ["Letter"]);
}

/// A branch office: `Desk`, its port, and the subnet place `Branch`
/// holding `branch`, with a window onto its `Inbox`. Declared exposed when
/// `exposed` is.
fn branch_office(branch: Net, exposed: bool) -> Net {
    let mut b = NetBuilder::new();
    let desk = b.place::<String>("Desk");
    let level = b.subnet_place("Branch", branch);
    b.port_of::<String>(level, "Inbox");
    b.port(desk);
    if exposed {
        b.exposed();
    }
    b.build().expect("a branch office")
}

#[test]
fn a_function_reads_the_subnet_of_a_net_it_holds_and_the_program_is_shielded_from_it() {
    // The transition function reads the subnet, through the loan.
    let mut net = office(
        branch_office(post(), false),
        &[],
        |unit| {
            let branch = unit.place_named("Branch").expect("Branch");
            let seen = strings(unit.subnet(branch).expect("a subnet"), "Inbox").len();
            assert_eq!(seen, 0, "reading is allowed");
        },
        false,
    );
    net.step_one().expect("reading").expect("Use");

    // The program's scope: refused inside the encapsulated branch office, and
    // landing once it and the office around it are declared exposed.
    let mut net = office(branch_office(post(), false), &[], |_| {}, false);
    let unit_name = name(token_net(&net, "Posts"));
    let refused = in_token(&mut net, "Posts", |unit| {
        in_subnet(unit, "Branch", |branch| put_at(branch, "Inbox"))
    })
    .expect_err("shielded");
    assert_eq!(
        why(&refused).0,
        EncapsulatedRefusal::Around { net: unit_name }
    );
    let mut net = office(branch_office(post(), true), &[], |_| {}, true);
    in_token(&mut net, "Posts", |unit| {
        in_subnet(unit, "Branch", |branch| put_at(branch, "Inbox"))
    })
    .expect("every net around is exposed");
    let branch = subnet_of(token_net(&net, "Posts"), "Branch");
    assert_eq!(strings(branch, "Inbox"), ["Letter"]);
}

/// A transition function writes through no window of a net it holds,
/// whatever its arc names and whichever of the held net and the subnet
/// behind the window are exposed: the subnet is a net inside the one it
/// holds, named with its port, as through a handle to the port itself. The
/// firing fails with it though the function lets the refusal go. The
/// program writes there where every net around is exposed.
#[test]
fn a_window_of_a_held_net_takes_no_write_from_a_transition_function() {
    fn window(unit: &Net) -> PlaceRef<String> {
        unit.port_ref::<String>(unit.place_named("Branch").unwrap(), "Inbox")
            .expect("a window")
    }
    let writes: [fn(&CarriedNet<'_>); 2] = [
        |unit| {
            let refused = unit.put(window(unit), "Letter".to_owned());
            assert_eq!(
                why(&refused.expect_err("deeper")).0,
                EncapsulatedRefusal::Deeper
            );
        },
        |unit| {
            let inbox = window(unit);
            let (letter, _) = unit.tokens(inbox.id()).next().expect("its letter");
            let refused = unit.remove(inbox, letter);
            assert_eq!(
                why(&refused.expect_err("deeper")).0,
                EncapsulatedRefusal::Deeper
            );
        },
    ];
    for write in writes {
        for (held_exposed, subnet_exposed) in
            [(false, false), (false, true), (true, false), (true, true)]
        {
            let mut post = post_of(true, subnet_exposed, &[]);
            put_at(&mut post, "Inbox").expect("a port");
            let post_name = name(&post);
            let mut net = office(branch_office(post, held_exposed), &["Inbox"], write, false);
            assert_eq!(
                failure(&mut net),
                (
                    EncapsulatedRefusal::Deeper,
                    Some("Inbox".to_owned()),
                    post_name
                ),
                "held exposed {held_exposed}, subnet exposed {subnet_exposed}"
            );
            let branch = subnet_of(token_net(&net, "Posts"), "Branch");
            assert_eq!(strings(branch, "Inbox"), ["Letter"], "as it was");
        }
    }
    // The program at the same window: refused inside the encapsulated office,
    // landing inside an exposed one.
    let program = |net: &mut Net| {
        in_token(net, "Posts", |unit| {
            unit.try_put(window(unit), "From the program".to_owned())
        })
    };
    let mut net = office(branch_office(post(), true), &["Inbox"], |_| {}, false);
    let office_name = name(&net);
    let refused = program(&mut net).expect_err("shielded");
    assert_eq!(
        why(&refused).0,
        EncapsulatedRefusal::Around { net: office_name }
    );
    let mut net = office(branch_office(post(), true), &["Inbox"], |_| {}, true);
    program(&mut net).expect("every net around is exposed");
}

/// A token the firing took is moved through no window of a net it holds
/// either: the firing fails, and the token is back where it was.
#[test]
fn a_window_of_a_held_net_takes_no_token_its_firing_took() {
    let mut b = NetBuilder::new();
    let letters = b.place::<String>("Letters");
    let posts = b.place_nested::<Net>("Posts");
    b.seed(letters, ["Letter".to_owned()]);
    b.seed(posts, [branch_office(post_of(true, true, &[]), true)]);
    b.stepping(posts, Stepping::Passive);
    b.transition(
        "Use",
        (
            TakeArc::new(letters).named("letter"),
            TakeArc::new(posts)
                .reaching([Reach::new("Inbox").passing_on("letter")])
                .named("post"),
        ),
        (posts.named("posts").passing_on("post"),),
        |letter: Lent<String>, unit: Lent<Net>| {
            let branch = unit.place_named("Branch").expect("a subnet place");
            let window = unit.port_ref::<String>(branch, "Inbox").expect("a window");
            let _ = unit.net().put_lent(window, letter);
            (unit.pass_on(),)
        },
    );
    let mut net = b.build().expect("an office");
    assert_eq!(failure(&mut net).0, EncapsulatedRefusal::Deeper);
    assert_eq!(strings(&net, "Letters"), ["Letter"]);
    let branch = subnet_of(token_net(&net, "Posts"), "Branch");
    assert_eq!(strings(branch, "Inbox"), Vec::<String>::new());
}

/// What the return of `Use`'s function tells as its error, the function,
/// `does`, handed the post in `Posts` and a gate it holds itself at, its
/// firing cancelled meanwhile: in the library's words, and in those of a
/// caller that names the post `the post`.
fn late_error<E: std::error::Error + Send + Sync + 'static>(
    does: fn(&CarriedNet<'_>, &Gate) -> Result<(), E>,
) -> (String, String) {
    let told = |naming: bool| {
        let post = post_of(true, true, &[]);
        let post_id = post.id();
        let gate = Gate::new();
        let held = gate.clone();
        let mut b = NetBuilder::new();
        let posts = b.place_nested::<Net>("Posts");
        b.seed(posts, [post]);
        b.transition(
            "Use",
            (TakeArc::new(posts).reaching(["Inbox"]).named("post"),),
            (posts.named("posts").passing_on("post"),),
            move |post: Lent<Net>| -> Result<(PassOn<Net>,), E> {
                does(&post.net(), &held)?;
                Ok((post.pass_on(),))
            },
        );
        let mut net = b.build().expect("an office");
        net.record_events(true);
        let returns = Returns::of(&mut net);
        net.fire(None).expect("it fires").expect("Use");
        gate.arrivals(1);
        net.cancel_in_flight();
        gate.open();
        returns.next();
        net.catch_up().expect("it has returned");
        let events: Vec<Event> = if naming {
            net.drain_events_naming(|mention| {
                assert_eq!(mention.id, Some(post_id), "{mention:?}");
                "the post".to_owned()
            })
        } else {
            net.drain_events().collect()
        };
        let error = events.into_iter().find_map(|event| match event {
            Event::FunctionReturned { error, .. } => error,
            _ => None,
        });
        error
            .expect("an error told with the return")
            .replace(&format!("{post_id:?}"), "NetId(the post)")
    };
    (told(false), told(true))
}

/// A write refused to a function once it is abandoned is told with its
/// return in the words of a caller that names nets its own way, however the
/// function passes it on: as it is, quoted in an error of its own with
/// another, or in the panic of an `unwrap`, which quotes its `Debug` form;
/// and so is one refused before it was abandoned that it unwraps after. So
/// is any other error of the library's it passes on, as a `Failed`'s is.
/// Nothing the caller is told spells an id of the library's.
#[test]
fn a_write_refused_once_abandoned_is_told_in_the_caller_s_words() {
    let put = |act: &str| {
        format!(
            "cannot put a token into \"{act}\" of the post from a transition function: firing 1 \
             of transition \"Use\" was cancelled and abandoned, and a write by its transition \
             function is refused, since what it writes was to land with its firing, which will \
             not land"
        )
    };
    let unwrapped = "panicked: called `Result::unwrap()` on an `Err` value: ";

    let (plain, named) = late_error::<NetError>(|post, gate| {
        gate.pass();
        put_carried(post, "Inbox")
    });
    assert!(plain.contains("of net \"NetId("), "{plain}");
    assert_eq!(named, put("Inbox"));

    let (_, named) = late_error::<std::io::Error>(|post, gate| {
        gate.pass();
        let inbox = put_carried(post, "Inbox").expect_err("refused");
        let ledger = put_carried(post, "Ledger").expect_err("refused");
        Err(std::io::Error::other(format!("no: {ledger}; {inbox}.")))
    });
    assert_eq!(named, format!("no: {}; {}.", put("Ledger"), put("Inbox")));

    let (plain, named) = late_error::<NetError>(|post, gate| {
        gate.pass();
        put_carried(post, "Inbox").unwrap();
        Ok(())
    });
    assert!(plain.contains("FiringAbandoned { firing: "), "{plain}");
    assert_eq!(named, format!("{unwrapped}{}", put("Inbox")));

    let (_, named) = late_error::<NetError>(|post, gate| {
        let refused = put_carried(post, "Ledger");
        gate.pass();
        refused.unwrap();
        Ok(())
    });
    assert!(
        named.starts_with(&format!(
            "{unwrapped}cannot put a token into \"Ledger\" of the post from a transition \
             function: the arc that hands"
        )),
        "{named}"
    );

    let (plain, named) = late_error::<NetError>(|_, gate| {
        gate.pass();
        let mut b = NetBuilder::new();
        let till = b.place::<u32>("Till");
        b.exposed();
        b.build().expect("a shop").try_take(till, 1).map(drop)
    });
    assert_eq!(plain, "place \"Till\" (PlaceId(0)) holds 0 tokens, not 1");
    assert_eq!(named, "place \"Till\" holds 0 tokens, not 1");
}

/// A write through a window once the firing has ended names the subnet
/// behind it and its port, as one through a handle to the port does.
#[test]
fn a_write_through_a_window_once_abandoned_names_the_subnet_and_its_port() {
    let post = post_of(true, true, &[]);
    let (post_id, inbox) = (post.id(), post.place_named("Inbox").expect("a port"));
    let gate = Gate::new();
    let held = gate.clone();
    let (told, heard) = std::sync::mpsc::channel();
    let mut b = NetBuilder::new();
    let posts = b.place_nested::<Net>("Posts");
    b.seed(posts, [branch_office(post, true)]);
    b.transition(
        "Use",
        (TakeArc::new(posts).reaching(["Inbox"]).named("post"),),
        (posts.named("posts").passing_on("post"),),
        move |unit: Lent<Net>| {
            held.pass();
            let branch = unit.place_named("Branch").expect("a subnet place");
            let window = unit.port_ref::<String>(branch, "Inbox").expect("a window");
            told.send(unit.net().put(window, "Letter".to_owned()))
                .expect("heard");
            (unit.pass_on(),)
        },
    );
    let mut net = b.build().expect("an office");
    let returns = Returns::of(&mut net);
    net.fire(None).expect("it fires").expect("Use");
    gate.arrivals(1);
    net.cancel_in_flight();
    gate.open();
    let refused = heard.recv().expect("told").expect_err("abandoned");
    let NetError::FiringAbandoned {
        place,
        place_name,
        net: of,
        ..
    } = &refused
    else {
        panic!("not {refused:?}");
    };
    assert_eq!((*of, *place, &**place_name), (post_id, inbox, "Inbox"));
    returns.next();
    net.catch_up().expect("it has returned");
}

#[test]
fn a_net_that_marks_no_port_takes_no_token_from_a_function_whatever_its_arc_names() {
    let acts: [fn(&CarriedNet<'_>); 2] = [
        |unit| {
            let _ = put_carried(unit, "Inbox");
        },
        |unit| {
            let ledger = place(unit, "Ledger");
            let (entry, _) = unit.tokens(ledger.id()).next().unwrap();
            let _ = unit.remove(ledger, entry);
        },
    ];
    for act in acts {
        let mut net = office(
            post_of(false, false, &["Entry"]),
            &["Inbox", "Ledger"],
            act,
            false,
        );
        assert_eq!(failure(&mut net).0, EncapsulatedRefusal::NotAPort);
        let unit = token_net(&net, "Posts");
        assert_eq!(strings(unit, "Inbox"), Vec::<String>::new());
        assert_eq!(strings(unit, "Ledger"), ["Entry"]);
    }
}

/// An exposed net takes a transition function's write at any place its
/// arc's reach names, a port or not, and refuses it at a place the reach
/// does not name, as an encapsulated net refuses one at a port the reach
/// does not name: the firing fails, and nothing lands.
#[test]
fn an_exposed_net_takes_the_function_s_write_at_any_place_its_arc_names_and_nowhere_else() {
    type Put = fn(&CarriedNet<'_>);
    let cases: [(&str, &str, Put, Put); 2] = [
        (
            "Inbox",
            "Ledger",
            |unit| put_carried(unit, "Inbox").expect("named"),
            |unit| drop(put_carried(unit, "Inbox").expect_err("not named")),
        ),
        (
            "Ledger",
            "Inbox",
            |unit| put_carried(unit, "Ledger").expect("named"),
            |unit| drop(put_carried(unit, "Ledger").expect_err("not named")),
        ),
    ];
    for (place, other, named, not_named) in cases {
        // Named nowhere, or only the other place: refused.
        for reach in [&[][..], &[other]] {
            let mut net = office(post_of(true, true, &[]), reach, not_named, false);
            let unit_name = name(token_net(&net, "Posts"));
            let failed = failed_with(net.step_one().expect_err("not named"));
            assert_eq!(
                failed.kind,
                FailureKind::TransitionFunction,
                "{place}, {reach:?}"
            );
            assert_eq!(
                why(refusal(&failed)),
                (
                    EncapsulatedRefusal::Undeclared,
                    Some(place.to_owned()),
                    unit_name
                ),
                "{place}, {reach:?}"
            );
            assert_eq!(
                strings(token_net(&net, "Posts"), place),
                Vec::<String>::new(),
                "nothing lands: {place}, {reach:?}"
            );
        }
        // Named, alone or beside the other: lands, a port or not.
        for reach in [&[place][..], &[other, place]] {
            let mut net = office(post_of(true, true, &[]), reach, named, false);
            net.step_one().expect("lands").expect("Use");
            assert_eq!(
                strings(token_net(&net, "Posts"), place),
                ["Letter"],
                "{place}, {reach:?}"
            );
        }
    }
}

// ----- an encapsulated net shields the nets inside it ------------------------

/// A sorting office: `Desk`, its port; `Sacks`, a port of nets (passive)
/// holding a post with `"Waiting"` in its inbox; and the subnet place
/// `Branch` holding another such post. Declared exposed when `exposed` is.
fn sorting_office(exposed: bool) -> Net {
    let waiting = || {
        let mut b = NetBuilder::new();
        let inbox = b.place::<String>("Inbox");
        let ledger = b.place::<String>("Ledger");
        b.port(inbox);
        b.seed(inbox, ["Waiting".to_owned()]);
        b.param("speed", Speed(1));
        #[cfg(feature = "serde")]
        {
            b.serializable(inbox);
            b.serializable(ledger);
        }
        let _ = ledger;
        b.build().expect("a post")
    };
    let mut b = NetBuilder::new();
    let desk = b.place::<String>("Desk");
    let sacks = b.place_nested::<Net>("Sacks");
    b.subnet_place("Branch", waiting());
    b.port(desk);
    b.port(sacks);
    b.stepping(sacks, Stepping::Passive);
    b.seed(sacks, [waiting()]);
    if exposed {
        b.exposed();
    }
    b.build().expect("a sorting office")
}

/// Each way the program reaches the nets inside a sorting office: the post
/// in a sack, and the post in the branch.
fn reaching_in<R>(office: &mut Net, f: impl Fn(&mut Net) -> R) -> [R; 2] {
    [
        in_token(office, "Sacks", &f),
        in_subnet(office, "Branch", &f),
    ]
}

#[test]
fn an_encapsulated_net_shields_its_subnet_and_the_nets_its_tokens_carry_at_their_ports() {
    let mut office = sorting_office(false);
    let around = name(&office);
    let puts = reaching_in(&mut office, |post| {
        let refused = put_at(post, "Inbox").expect_err("shielded");
        (why(&refused), name(post))
    });
    let removes = reaching_in(&mut office, |post| {
        let inbox = post.place_named("Inbox").unwrap();
        let (waiting, _) = post.tokens(inbox).next().unwrap();
        let refused = post.remove(inbox, waiting).expect_err("shielded");
        assert!(matches!(
            refused,
            NetError::EncapsulatedNet {
                act: "remove a token from",
                ..
            }
        ));
        (why(&refused), name(post))
    });
    for ((refusal, place, net), post) in puts.into_iter().chain(removes) {
        assert_eq!(
            refusal,
            EncapsulatedRefusal::Around {
                net: around.clone()
            }
        );
        assert_eq!(place.as_deref(), Some("Inbox"));
        assert_eq!(net, post, "the net written is named, and the net around");
    }
    assert_eq!(strings(token_net(&office, "Sacks"), "Inbox"), ["Waiting"]);
    assert_eq!(strings(subnet_of(&office, "Branch"), "Inbox"), ["Waiting"]);
}

#[test]
fn a_command_on_a_net_inside_an_encapsulated_net_is_refused_too() {
    let mut office = sorting_office(false);
    for command in [
        (|inbox| Command::put(inbox, "Letter".to_owned())) as fn(PlaceRef<String>) -> Command,
        |inbox| Command::set_tokens(inbox, ["Letter".to_owned()]),
    ] {
        let refused = reaching_in(&mut office, |post| {
            let inbox = place(post, "Inbox");
            post.apply(command(inbox))
        });
        for refused in refused {
            assert!(
                matches!(
                    refused,
                    Err(CommandError::Net(NetError::EncapsulatedNet {
                        why: EncapsulatedRefusal::Around { .. },
                        ..
                    }))
                ),
                "{refused:?}"
            );
        }
    }
    assert_eq!(strings(token_net(&office, "Sacks"), "Inbox"), ["Waiting"]);
}

#[test]
fn two_levels_down_every_net_around_must_be_declared_exposed() {
    // The top carries the middle net in a token, and the middle holds the
    // post in a subnet place. A refusal names the nearest encapsulated net
    // around. A window on the middle is a write at the middle: an encapsulated
    // middle refuses it by its own rule, and an exposed one as the nets
    // around it say.
    for (top_exposed, middle_exposed) in
        [(false, true), (true, false), (false, false), (true, true)]
    {
        let middle = branch_office(post(), middle_exposed);
        let middle_name = name(&middle);
        let mut b = NetBuilder::new();
        let floors = b.place_nested::<Net>("Floors");
        b.seed(floors, [middle]);
        b.stepping(floors, Stepping::Passive);
        if top_exposed {
            b.exposed();
        }
        let mut top = b.build().expect("a top");
        let top_name = name(&top);
        let down = in_token(&mut top, "Floors", |middle| {
            in_subnet(middle, "Branch", |bottom| put_at(bottom, "Inbox"))
        });
        let by_the_window = in_token(&mut top, "Floors", |middle| {
            let window = middle
                .port_ref::<String>(middle.place_named("Branch").unwrap(), "Inbox")
                .unwrap();
            middle.try_put(window, "By the window".to_owned())
        });
        let bottom = || subnet_of(token_net(&top, "Floors"), "Branch");
        match (top_exposed, middle_exposed) {
            (true, true) => {
                down.expect("every net around is exposed");
                by_the_window.expect("every net around is exposed");
                assert_eq!(strings(bottom(), "Inbox"), ["Letter", "By the window"]);
            }
            _ => {
                let nearest = if middle_exposed {
                    top_name.clone()
                } else {
                    middle_name
                };
                assert_eq!(
                    why(&down.expect_err("shielded")).0,
                    EncapsulatedRefusal::Around { net: nearest }
                );
                let at_window = why(&by_the_window.expect_err("refused")).0;
                if middle_exposed {
                    assert_eq!(at_window, EncapsulatedRefusal::Around { net: top_name });
                } else {
                    assert_eq!(at_window, EncapsulatedRefusal::NotAPort);
                }
                assert_eq!(strings(bottom(), "Inbox"), Vec::<String>::new());
            }
        }
    }
}

#[test]
fn an_exposed_net_around_lets_the_write_land_at_the_port_and_the_inner_net_s_own_rule_still_refuses_its_own_place()
 {
    let mut office = sorting_office(true);
    let results = reaching_in(&mut office, |post| {
        put_at(post, "Inbox").expect("a port, inside an exposed net");
        let inbox = post.place_named("Inbox").unwrap();
        let (waiting, _) = post.tokens(inbox).next().unwrap();
        post.remove(inbox, waiting).expect("a port");
        let refused = put_at(post, "Ledger").expect_err("its own place");
        (why(&refused).0, refused.to_string())
    });
    for (refusal, message) in results {
        assert_eq!(refusal, EncapsulatedRefusal::NotAPort);
        assert!(message.contains("declare the net exposed"), "{message}");
    }
    assert_eq!(strings(token_net(&office, "Sacks"), "Inbox"), ["Letter"]);
}

#[test]
fn inside_an_encapsulated_net_the_inner_net_s_own_rule_is_judged_first() {
    let mut office = sorting_office(false);
    for refused in reaching_in(&mut office, |post| put_at(post, "Ledger")) {
        assert_eq!(
            why(&refused.expect_err("refused")).0,
            EncapsulatedRefusal::NotAPort
        );
    }
}

#[test]
fn the_refusal_names_both_nets_and_says_how_to_put_it_right() {
    let mut office = sorting_office(false);
    let around = name(&office);
    let (refused, post) = in_token(&mut office, "Sacks", |post| {
        (put_at(post, "Inbox").expect_err("shielded"), name(post))
    });
    assert_eq!(
        refused.to_string(),
        format!(
            "cannot put a token into \"Inbox\" of net {post:?}: the net is inside net {around:?}, \
             which is encapsulated, so from outside {around:?} nothing inside it is written. Put the \
             token at a port of {around:?} and let one of its transitions carry it in, or declare \
             {around:?} exposed"
        )
    );
}

#[test]
fn a_net_the_program_puts_into_an_encapsulated_net_is_shielded_from_then_on() {
    // Rust's program cannot take a net back out of a place, as Python's
    // can: a removed token is dropped, and the net with it.
    let mut sack = post();
    put_at(&mut sack, "Inbox").expect("a port of a net inside nothing");
    let mut office = sorting_office(false);
    let sacks = office.place_ref::<Net>("Sacks").unwrap();
    office.put(sacks, sack);
    let sacks = sacks.id();
    let (token, _) = office.tokens(sacks).nth(1).expect("the new sack");
    let refused = office
        .nested_scope(sacks, token, |nets| put_at(nets[0].1, "Inbox"))
        .expect("a nested place")
        .expect_err("inside the office now");
    assert!(matches!(
        why(&refused).0,
        EncapsulatedRefusal::Around { .. }
    ));
}

#[test]
fn a_net_a_firing_moves_to_another_place_of_the_encapsulated_net_is_still_inside_it() {
    let mut b = NetBuilder::new();
    let sacks = b.place_nested::<Net>("Sacks");
    let sent = b.place_nested::<Net>("Sent");
    b.seed(sacks, [post()]);
    b.stepping(sacks, Stepping::Passive);
    b.stepping(sent, Stepping::Passive);
    b.transition(
        "Send",
        (TakeArc::new(sacks).named("sacks"),),
        (sent.named("sent").passing_on("sacks"),),
        |sack: Lent<Net>| (sack.pass_on(),),
    );
    let mut office = b.build().expect("an office");
    office.step_one().expect("Send").expect("fired");
    let refused =
        in_token(&mut office, "Sent", |sack| put_at(sack, "Inbox")).expect_err("still inside");
    assert_eq!(
        why(&refused).0,
        EncapsulatedRefusal::Around { net: name(&office) }
    );
}

#[test]
fn a_net_a_firing_moves_into_another_net_is_judged_by_that_net() {
    // An exposed depot locks the sack into its encapsulated vault's bay, through the
    // window, and takes it out again: the program writes the sack before
    // and after, and not while it rests in the vault.
    let mut vault = NetBuilder::new();
    let bay = vault.place_nested::<Net>("Bay");
    vault.port(bay);
    vault.stepping(bay, Stepping::Passive);
    let vault = vault.build().expect("a vault");
    let vault_name = name(&vault);
    let mut b = NetBuilder::new();
    let sacks = b.place_nested::<Net>("Sacks");
    let level = b.subnet_place("Vault", vault);
    let window = b.port_of::<Net>(level, "Bay");
    let out = b.place_nested::<Net>("Out");
    b.seed(sacks, [post()]);
    b.transition(
        "Lock",
        (TakeArc::new(sacks).named("sacks"),),
        (window.named("window").passing_on("sacks"),),
        |sack: Lent<Net>| (sack.pass_on(),),
    );
    b.transition(
        "Unlock",
        (TakeArc::new(window).named("window"),),
        (out.named("out").passing_on("window"),),
        |sack: Lent<Net>| (sack.pass_on(),),
    );
    b.exposed();
    let mut depot = b.build().expect("an exposed depot");
    let lock = depot.transition_named("Lock").unwrap();
    let unlock = depot.transition_named("Unlock").unwrap();

    in_token(&mut depot, "Sacks", |sack| put_at(sack, "Inbox")).expect("before");
    depot.fire_and_wait(lock).expect("Lock");
    let through_the_window = {
        let (token, _) = depot.tokens(window.id()).next().expect("in the bay");
        depot
            .nested_scope(window.id(), token, |nets| put_at(nets[0].1, "Inbox"))
            .expect("a nested place")
    };
    let through_the_vault = in_subnet(&mut depot, "Vault", |vault| {
        in_token(vault, "Bay", |sack| put_at(sack, "Inbox"))
    });
    for refused in [through_the_window, through_the_vault] {
        assert_eq!(
            why(&refused.expect_err("in the vault")).0,
            EncapsulatedRefusal::Around {
                net: vault_name.clone()
            }
        );
    }
    depot.fire_and_wait(unlock).expect("Unlock");
    in_token(&mut depot, "Out", |sack| put_at(sack, "Inbox")).expect("after");
    assert_eq!(
        strings(token_net(&depot, "Out"), "Inbox"),
        ["Letter", "Letter"]
    );
}

#[test]
fn a_function_whose_arc_names_the_port_writes_the_net_it_holds_inside_an_encapsulated_net() {
    // The office is carried by a token of an encapsulated top, and its `Use` fires
    // as a deep step of the top: the transition function is held to its
    // arc's reach, not to the nets around, while the program is refused at
    // the same port.
    let office = office(
        post(),
        &["Inbox"],
        |unit| put_carried(unit, "Inbox").expect("named"),
        false,
    );
    let office_name = name(&office);
    let mut b = NetBuilder::new();
    let offices = b.place_nested::<Net>("Offices");
    b.seed(offices, [office]);
    let mut top = b.build().expect("an encapsulated top");
    let refused = in_token(&mut top, "Offices", |office| {
        in_token(office, "Posts", |unit| put_at(unit, "Inbox"))
    })
    .expect_err("shielded");
    assert_eq!(
        why(&refused).0,
        EncapsulatedRefusal::Around { net: office_name }
    );
    let step = top
        .fire_choice_and_wait()
        .expect("nothing fails")
        .expect("Use fires");
    assert!(
        matches!(step.path(), [PathStep::Token { place, .. }] if *place == offices.id()),
        "Use, in the office the top carries: {step:?}"
    );
    let office = token_net(&top, "Offices");
    assert_eq!(strings(token_net(office, "Posts"), "Inbox"), ["Letter"]);
    assert_eq!(strings(office, "Done"), ["Letter"]);
}

#[test]
fn the_engine_s_own_deposit_into_a_subnet_s_port_lands_in_a_deep_step_too() {
    let mut b = NetBuilder::new();
    let door = b.place::<String>("Door");
    let level = b.subnet_place("Branch", post());
    let window = b.port_of::<String>(level, "Inbox");
    b.seed(door, ["Letter".to_owned()]);
    b.transition(
        "Enter",
        (TakeArc::new(door).named("door"),),
        (window.named("window").passing_on("door"),),
        |letter: Lent<String>| (letter.pass_on(),),
    );
    let world = b.build().expect("an encapsulated world");
    let mut b = NetBuilder::new();
    let worlds = b.place_nested::<Net>("Worlds");
    b.seed(worlds, [world]);
    let mut top = b.build().expect("an encapsulated top");
    top.fire_choice_and_wait()
        .expect("nothing fails")
        .expect("Enter fires");
    let world = token_net(&top, "Worlds");
    assert_eq!(strings(subnet_of(world, "Branch"), "Inbox"), ["Letter"]);
    assert_eq!(strings(world, "Door"), Vec::<String>::new());
}

#[test]
fn a_function_writes_the_ports_of_a_net_it_built_and_inside_it_only_if_it_built_it_exposed() {
    /// A builder: `Orders` holding one order, `Built` (passive), and
    /// `Build`, whose transition function builds a sorting office and
    /// writes it.
    fn builder(exposed: bool, reach: &'static str) -> Net {
        let mut b = NetBuilder::new();
        let orders = b.place::<String>("Orders");
        let built = b.place_nested::<Net>("Built");
        b.seed(orders, ["Letter".to_owned()]);
        b.stepping(built, Stepping::Passive);
        b.transition(
            "Build",
            (TakeArc::new(orders).named("orders"),),
            (built.named("built"),),
            move |order: Lent<String>| -> Result<(Net,), NetError> {
                let mut office = sorting_office(exposed);
                let desk = place(&office, "Desk");
                office.try_put(desk, order.clone())?;
                let inside = |post: &mut Net| {
                    let inbox = place(post, "Inbox");
                    post.try_put(inbox, order.clone()).map(drop)
                };
                match reach {
                    "sack" => in_token(&mut office, "Sacks", inside)?,
                    _ => in_subnet(&mut office, "Branch", inside)?,
                }
                Ok((office,))
            },
        );
        b.build().expect("a builder")
    }

    for reach in ["sack", "branch"] {
        let mut net = builder(true, reach);
        net.step_one()
            .expect("its own office, built exposed")
            .expect("Build");
        let office = token_net(&net, "Built");
        assert_eq!(strings(office, "Desk"), ["Letter"]);
        // Once the firing has put the office into a place of the encapsulated
        // builder, the program is refused inside it.
        let around = name(&net);
        let refused = in_token(&mut net, "Built", |office| {
            in_token(office, "Sacks", |post| put_at(post, "Inbox"))
        })
        .expect_err("inside the builder now");
        assert_eq!(why(&refused).0, EncapsulatedRefusal::Around { net: around });

        let mut net = builder(false, reach);
        let failed = failed_with(net.step_one().expect_err("the office built encapsulated"));
        let (kind, place, _) = why(refusal(&failed));
        assert!(
            matches!(kind, EncapsulatedRefusal::Around { .. }),
            "{reach}"
        );
        assert_eq!(place.as_deref(), Some("Inbox"));
    }
}

#[test]
fn a_function_that_reaches_a_net_by_a_closure_is_outside_the_nets_around_it_as_the_program_is() {
    use std::sync::{Arc, Mutex};
    for exposed in [false, true] {
        let office = Arc::new(Mutex::new(sorting_office(exposed)));
        let held = Arc::clone(&office);
        let mut b = NetBuilder::new();
        let orders = b.place::<String>("Orders");
        let done = b.place::<String>("Done");
        b.seed(orders, ["Letter".to_owned()]);
        b.transition(
            "Meddle",
            (TakeArc::new(orders).named("orders"),),
            (done.named("done").passing_on("orders"),),
            move |order: Lent<String>| -> Result<(PassOn<String>,), NetError> {
                let mut office = held.lock().unwrap();
                in_token(&mut office, "Sacks", |sack| put_at(sack, "Inbox"))?;
                Ok((order.pass_on(),))
            },
        );
        let mut other = b.build().expect("another net");
        let result = other.step_one();
        let office = office.lock().unwrap();
        let sack = token_net(&office, "Sacks");
        if exposed {
            result.expect("an exposed office").expect("Meddle");
            assert_eq!(strings(sack, "Inbox"), ["Waiting", "Letter"]);
        } else {
            let failed = failed_with(result.expect_err("an encapsulated office"));
            assert_eq!(
                why(refusal(&failed)).0,
                EncapsulatedRefusal::Around { net: name(&office) }
            );
            assert_eq!(strings(sack, "Inbox"), ["Waiting"]);
        }
    }
}

#[test]
fn a_new_net_a_function_puts_out_for_one_it_took_is_shielded_as_the_old_one_was() {
    let mut b = NetBuilder::new();
    let posts = b.place_nested::<Net>("Posts");
    b.seed(posts, [post()]);
    b.stepping(posts, Stepping::Passive);
    b.transition(
        "Use",
        (TakeArc::new(posts).named("posts"),),
        (posts.named("posts"),),
        |_: Lent<Net>| (post(),),
    );
    let mut net = b.build().expect("an office");
    let before = token_net(&net, "Posts").id();
    net.step_one().expect("let through").expect("Use");
    assert_ne!(token_net(&net, "Posts").id(), before, "a new net");
    let refused =
        in_token(&mut net, "Posts", |unit| put_at(unit, "Inbox")).expect_err("inside the office");
    assert_eq!(
        why(&refused).0,
        EncapsulatedRefusal::Around { net: name(&net) }
    );
}

#[test]
fn the_knobs_of_a_net_inside_an_encapsulated_net_stay_with_the_program() {
    let mut office = sorting_office(false);
    reaching_in(&mut office, |post| {
        post.set_param("speed", Speed(3)).expect("a parameter");
    });
    assert_eq!(
        token_net(&office, "Sacks").param::<Speed>("speed"),
        Some(&Speed(3))
    );
    assert_eq!(
        subnet_of(&office, "Branch").param::<Speed>("speed"),
        Some(&Speed(3))
    );
}

#[cfg(feature = "serde")]
mod imports {
    use super::*;
    use petritype::serde_json::{self, json};
    use petritype::{Marking, Params, Templates};

    fn marking() -> Marking {
        serde_json::from_value(json!({"Inbox": ["Loaded"], "Ledger": ["Loaded"]})).unwrap()
    }

    /// An import writes every place of a net, so an encapsulated net shields the
    /// nets inside it from one as from a put; the net around is loaded as a
    /// whole, or declared exposed. Its knobs stay the program's.
    #[test]
    fn an_import_into_a_net_inside_an_encapsulated_net_is_refused_and_lands_inside_an_exposed_one()
    {
        let mut office = sorting_office(false);
        let around = name(&office);
        let refused = reaching_in(&mut office, |post| {
            post.set_param("speed", Speed(3))
                .expect("a knob is the program's");
            post.import_marking(&marking())
        });
        for refused in refused {
            let Err(CommandError::Net(error)) = refused else {
                panic!("refused: {refused:?}");
            };
            assert!(
                matches!(&error, NetError::EncapsulatedNet { place: None, act: "import a marking into", why: EncapsulatedRefusal::Around { net }, .. }
                    if *net == around),
                "{error:?}"
            );
            let message = error.to_string();
            assert!(
                message.contains(&format!("into {around:?} as a whole")),
                "{message}"
            );
        }
        assert_eq!(
            strings(token_net(&office, "Sacks"), "Ledger"),
            Vec::<String>::new()
        );
        assert_eq!(
            strings(subnet_of(&office, "Branch"), "Ledger"),
            Vec::<String>::new()
        );

        let mut office = sorting_office(true);
        for loaded in reaching_in(&mut office, |post| post.import_marking(&marking())) {
            loaded.expect("inside an exposed net");
        }
        assert_eq!(strings(token_net(&office, "Sacks"), "Ledger"), ["Loaded"]);
        assert_eq!(strings(subnet_of(&office, "Branch"), "Ledger"), ["Loaded"]);
    }

    #[test]
    fn a_function_that_does_not_hold_the_net_is_refused_the_import_as_the_program_is() {
        use std::sync::{Arc, Mutex};
        let office = Arc::new(Mutex::new(sorting_office(false)));
        let held = Arc::clone(&office);
        let mut b = NetBuilder::new();
        let orders = b.place::<String>("Orders");
        let done = b.place::<String>("Done");
        b.seed(orders, ["Letter".to_owned()]);
        b.transition(
            "Meddle",
            (TakeArc::new(orders).named("orders"),),
            (done.named("done").passing_on("orders"),),
            move |order: Lent<String>| -> Result<(PassOn<String>,), CommandError> {
                let mut office = held.lock().unwrap();
                in_token(&mut office, "Sacks", |sack| sack.import_marking(&marking()))?;
                Ok((order.pass_on(),))
            },
        );
        let mut other = b.build().expect("another net");
        let failed = failed_with(other.step_one().expect_err("refused"));
        let error = failed
            .error
            .downcast_ref::<CommandError>()
            .expect("its error");
        assert!(
            matches!(
                error,
                CommandError::Net(NetError::EncapsulatedNet {
                    place: None,
                    why: EncapsulatedRefusal::Around { .. },
                    ..
                })
            ),
            "{error:?}"
        );
        let office = office.lock().unwrap();
        assert_eq!(
            strings(token_net(&office, "Sacks"), "Ledger"),
            Vec::<String>::new()
        );
    }

    /// A duplicate is a new net, which rests in no place: a shield does not go
    /// with it.
    #[test]
    fn a_duplicate_of_a_shielded_net_is_shielded_by_nothing() {
        let mut templates = Templates::new();
        templates.register("Test Post", |_: &Params| {
            Ok::<_, petritype::BuildError>(post())
        });
        let mut b = NetBuilder::new();
        let sacks = b.place_nested::<Net>("Sacks");
        b.seed(
            sacks,
            [templates.build("Test Post", &Params::new()).unwrap()],
        );
        b.stepping(sacks, Stepping::Passive);
        let mut office = b.build().expect("an encapsulated office");
        let mut duplicate = in_token(&mut office, "Sacks", |sack| {
            let refused = put_at(sack, "Inbox").expect_err("shielded");
            assert!(matches!(
                why(&refused).0,
                EncapsulatedRefusal::Around { .. }
            ));
            sack.duplicate().expect("a duplicate")
        });
        put_at(&mut duplicate, "Inbox").expect("a port of a net inside nothing");
        assert_eq!(strings(&duplicate, "Inbox"), ["Letter"]);
        assert_eq!(
            strings(token_net(&office, "Sacks"), "Inbox"),
            Vec::<String>::new()
        );
    }
}
