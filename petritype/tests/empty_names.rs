//! No name is the empty string: the build refuses one for a place of every
//! kind, a subnet place, a key, a transition, a designer's priority, timing,
//! net-time deadline or selector function, a group, a control, a parameter
//! and a template, with `BuildError::EmptyName` saying which. A name may be
//! anything else, a space included. Two empty names keep their meaning: a bare
//! net carried as a token is its own unnamed inner net, and a control that
//! acts on no node says so with `None`.

use petritype::control::Control;
use petritype::{BuildError, Command, Lent, Named, Net, NetBuilder, TakeArc};

fn empty(b: NetBuilder) -> Named {
    match b.build() {
        Err(BuildError::EmptyName { what, .. }) => what,
        other => panic!("expected EmptyName, got {other:?}"),
    }
}

fn noop(_: petritype::control::Value, _: &Net) -> Result<Option<Command>, String> {
    Ok(None)
}

#[test]
fn a_place_of_every_kind_is_refused_the_empty_name() {
    let mut b = NetBuilder::new();
    b.place::<u32>("");
    assert_eq!(empty(b), Named::Place);
    let mut b = NetBuilder::new();
    b.place_no_clone::<u32>("");
    assert_eq!(empty(b), Named::Place);
    let mut b = NetBuilder::new();
    b.place_nested::<Net>("");
    assert_eq!(empty(b), Named::Place);
    let mut b = NetBuilder::new();
    b.subnet_place("", NetBuilder::new().build().unwrap());
    assert_eq!(empty(b), Named::SubnetPlace);

    // Two places named "" are refused for the name, not as a duplicate.
    let mut b = NetBuilder::new();
    b.place::<u32>("");
    b.place::<u32>("");
    let error = b.build().unwrap_err();
    assert_eq!(
        error.to_string(),
        "a place is named by the empty string: a name has at least one character"
    );
}

#[test]
fn a_key_is_refused_the_empty_name() {
    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders");
    b.key(orders, "unit", |o: &String| o.clone());
    b.key(orders, "", |o: &String| o.clone());
    assert_eq!(
        empty(b),
        Named::Key {
            place: "Orders".into()
        }
    );
}

#[test]
fn a_transition_a_group_and_a_control_are_refused_the_empty_name() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.transition(
        "",
        (TakeArc::new(inbox).named("inbox"),),
        (),
        |_: Lent<u32>| {},
    );
    assert_eq!(empty(b), Named::Transition);

    let mut b = NetBuilder::new();
    b.group("");
    assert_eq!(empty(b), Named::Group);

    let mut b = NetBuilder::new();
    b.control(Control::button("", "Press", noop));
    assert_eq!(empty(b), Named::Control);
}

/// A designer's priority, timing, net-time deadline and selector function
/// is known by its name on the wire and in a drawing, as a filter or a
/// guard is, so the build refuses the empty one, naming the transition.
#[test]
fn a_priority_a_timing_a_deadline_and_a_selector_are_refused_the_empty_name() {
    use std::time::SystemTime;

    use petritype::timing::Timing;
    use petritype::{Offered, Priority, Selector};

    let with = |declare: &dyn Fn(&mut petritype::TransitionBuilder<'_>)| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let mut work = b.transition(
            "Work",
            (TakeArc::new(inbox).named("inbox"),),
            (),
            |_: Lent<u32>| {},
        );
        declare(&mut work);
        b
    };
    let at_once = |start: SystemTime| Some(start);
    let b = with(&|work| {
        work.priority(Priority::function("", (), || 1.0));
    });
    let what = empty(b);
    assert_eq!(
        what,
        Named::PriorityOf {
            transition: "Work".into()
        }
    );
    assert_eq!(
        BuildError::EmptyName {
            what,
            also: Box::default()
        }
        .to_string(),
        "the priority function of transition \"Work\" is named by the empty string: a name has \
         at least one character"
    );
    let b = with(&|work| {
        work.timing(Timing::function("", (), at_once));
    });
    let what = empty(b);
    assert_eq!(
        BuildError::EmptyName {
            what,
            also: Box::default()
        }
        .to_string(),
        "the timing function of transition \"Work\" is named by the empty string: a name has at \
         least one character"
    );
    let b = with(&|work| {
        work.net_time_deadline(Timing::function("", (), at_once));
    });
    let what = empty(b);
    assert_eq!(
        what,
        Named::DeadlineOf {
            transition: "Work".into()
        }
    );
    assert_eq!(
        BuildError::EmptyName {
            what,
            also: Box::default()
        }
        .to_string(),
        "the net-time deadline function of transition \"Work\" is named by the empty string: a \
         name has at least one character"
    );
    let mut b = with(&|_| {});
    b.selector(Selector::function("", (), |offered: &[Offered]| {
        offered.first().map(|offered| offered.transition)
    }));
    let what = empty(b);
    assert_eq!(what, Named::NetSelector);
    assert_eq!(
        BuildError::EmptyName {
            what,
            also: Box::default()
        }
        .to_string(),
        "the net's selector is named by the empty string: a name has at least one character"
    );
}

#[test]
fn a_parameter_is_refused_the_empty_name() {
    #[derive(Clone)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    struct Limit;

    let mut b = NetBuilder::new();
    b.param("", Limit);
    assert!(matches!(
        empty(b),
        Named::Parameter { type_name } if type_name.ends_with("Limit")
    ));
}

#[test]
fn a_name_of_one_character_or_a_space_is_a_name() {
    let mut b = NetBuilder::new();
    let place = b.place::<String>(" ");
    b.key(place, "k", |s: &String| s.clone());
    b.transition(
        "T",
        (TakeArc::new(place).named("place"),),
        (),
        |_: Lent<String>| {},
    );
    b.group(" ");
    b.control(Control::button("c", "", noop));
    b.selector(petritype::Selector::function(
        " ",
        (),
        |offered: &[petritype::Offered]| offered.first().map(|offered| offered.transition),
    ));
    b.build()
        .expect("every name has a character; a label may be empty");
}

#[test]
fn the_two_empty_names_with_a_meaning_are_kept() {
    let inner = NetBuilder::new().build().unwrap();
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    b.seed(yard, [inner]);
    b.control(Control::button("noop", "No-op", noop));
    let net = b.build().expect("a bare net is its own unnamed inner net");
    let (token, _) = net.tokens(yard.id()).next().unwrap();
    assert_eq!(net.nested(yard.id(), token).unwrap()[0].0, "");
    assert_eq!(net.controls()[0].node(), None, "a control on no node");
}

#[cfg(feature = "serde")]
mod with_serde {
    use super::*;
    use petritype::serde_json::json;
    use petritype::{Params, TemplateError, Templates};

    #[derive(Clone, serde::Serialize, serde::Deserialize)]
    struct Limit(u32);

    #[test]
    fn a_parameter_that_crosses_a_wire_is_refused_the_empty_name() {
        let mut b = NetBuilder::new();
        b.param("", Limit(3));
        assert!(matches!(
            empty(b),
            Named::Parameter { type_name } if type_name.ends_with("Limit")
        ));
    }

    #[test]
    fn a_template_is_refused_the_empty_name() {
        let mut b = NetBuilder::new();
        b.template("", |_: &Params| NetBuilder::new().build());
        assert_eq!(empty(b), Named::Template);

        let mut templates = Templates::new();
        templates.register("", |_: &Params| NetBuilder::new().build());
        let mut b = NetBuilder::new();
        b.templates(&templates);
        assert_eq!(empty(b), Named::Template);

        assert!(matches!(
            templates.build("", &Params::new()),
            Err(TemplateError::EmptyName)
        ));
        let saved =
            json!({"template": "", "marking": {}, "params": {}, "switched_on": {}, "stepping": {}});
        let restored = templates.restore(saved);
        assert!(restored.is_err(), "no net is rebuilt under the empty name");
    }
}
