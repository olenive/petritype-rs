//! Integration tests for net-declared controls and token styles (DESIGN §18,
//! "net-declared controls"; the `control` and `style` modules).
//!
//! A net declares, as data, how its tokens look and which buttons it wants;
//! a press asks a function written beside the net for one command, which
//! the net applies whole or refuses whole, so that everything it does is an
//! ordinary event. What is tested here: a style fills the tokens of the
//! place that declared it and no other, the trait and the closure say the
//! same, the place style is shape; each control constructor, each kind's
//! value check, an unknown name, a function that refuses or gives nothing,
//! a function that reads the net, each command a function gives, applied
//! or refused as the built-in that gives it is, and the events a press
//! leaves in the log.

use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use petritype::control::{Action, Control, ControlKind, Node, Pressed, Value};
use petritype::style::{Fill, PlaceStyle, Rgb, Style, TokenStyle};
use petritype::{
    BuildError, Command, Does, Event, FailureKind, FiringId, InputToken, Launch, Lent, Net,
    NetBuilder, NetError, NotEnabledReason, Outcome, PlaceRef, PlacedToken, PressError, TakeArc,
    TokenId, TransitionId,
};

use crate::support;
use support::gate::Gate;
use support::{UNTIMED, Waiting, timeless};

// ----- styles ------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq)]
enum Lamp {
    Red,
    Green,
    Off,
}

impl TokenStyle for Lamp {
    fn style(&self) -> Style {
        match self {
            Lamp::Red => Style::default().with_fill(Rgb(0xff, 0x63, 0x47)),
            Lamp::Green => Style::default().with_fill(Rgb(0x32, 0xcd, 0x32)),
            Lamp::Off => Style::default(),
        }
    }
}

/// The first token of a place.
fn first<T>(net: &Net, place: PlaceRef<T>) -> TokenId {
    net.tokens(place.id()).next().expect("a token").0
}

#[test]
fn a_styled_place_fills_its_tokens() {
    let mut b = NetBuilder::new();
    let lamps = b.place::<Lamp>("Lamps");
    b.styled(lamps);
    b.seed(lamps, [Lamp::Red, Lamp::Green, Lamp::Off]);
    let net = b.build().unwrap();

    let fills: Vec<Option<String>> = net
        .tokens(lamps.id())
        .map(|(token, _)| {
            net.style(lamps.id(), token)
                .expect("a styled place gives every token a style")
                .fill
                .map(|rgb| rgb.to_string())
        })
        .collect();
    assert_eq!(
        fills,
        [Some("#ff6347".to_owned()), Some("#32cd32".to_owned()), None],
        "a token whose style has no fill has none"
    );
}

#[test]
fn an_unstyled_place_gives_none() {
    let mut b = NetBuilder::new();
    let lamps = b.place::<Lamp>("Lamps");
    b.seed(lamps, [Lamp::Red]);
    let styled = b.place::<Lamp>("Styled");
    b.styled(styled);
    let net = b.build().unwrap();

    let red = first(&net, lamps);
    assert_eq!(
        net.style(lamps.id(), red),
        None,
        "Lamp is TokenStyle, but the place did not opt in"
    );
    assert_eq!(
        net.style(styled.id(), red),
        None,
        "no such token in that place"
    );
}

#[test]
fn the_trait_and_the_closure_say_the_same() {
    let mut b = NetBuilder::new();
    let by_trait = b.place::<Lamp>("By trait");
    let by_closure = b.place::<Lamp>("By closure");
    b.styled(by_trait);
    b.style(by_closure, |lamp: &Lamp| lamp.style());
    for place in [by_trait, by_closure] {
        b.seed(place, [Lamp::Green, Lamp::Off]);
    }
    let net = b.build().unwrap();

    let styles = |place: PlaceRef<Lamp>| -> Vec<Option<Style>> {
        net.tokens(place.id())
            .map(|(token, _)| net.style(place.id(), token))
            .collect()
    };
    assert_eq!(styles(by_trait), styles(by_closure));
    assert_eq!(
        styles(by_trait)[0].as_ref().unwrap().fill,
        Some(Rgb(0x32, 0xcd, 0x32))
    );
}

#[test]
fn a_style_follows_the_token_as_it_changes() {
    let mut b = NetBuilder::new();
    let lamp = b.place::<Lamp>("Lamp");
    let out = b.place::<Lamp>("Out");
    b.styled(lamp);
    b.styled(out);
    b.seed(lamp, [Lamp::Red]);
    b.transition(
        "Switch",
        (TakeArc::new(lamp).named("lamp"),),
        (out.named("out"),),
        |_: Lent<Lamp>| (Lamp::Green,),
    );
    let mut net = b.build().unwrap();

    net.step_one().unwrap();
    let green = first(&net, out);
    assert_eq!(
        net.style(out.id(), green).unwrap().fill,
        Some(Rgb(0x32, 0xcd, 0x32))
    );
}

#[test]
fn the_topology_carries_the_place_style() {
    let mut b = NetBuilder::new();
    let light = b.place::<Lamp>("Light");
    let plain = b.place::<u32>("Plain");
    b.place_style(light, PlaceStyle::fill_token());
    let net = b.build().unwrap();

    let styles: Vec<_> = net.places().map(|(_, info)| info.style).collect();
    assert_eq!(styles, [Some(PlaceStyle::fill_token()), None]);
    assert_eq!(styles[0].unwrap().fill, Fill::Token);
    let topology = net.topology();
    assert_eq!(
        topology.places[light.id().index() as usize].style,
        Some(PlaceStyle::fill_token())
    );
    assert_eq!(topology.places[plain.id().index() as usize].style, None);
    let snapshot = net.snapshot().unwrap();
    assert_eq!(snapshot.topology(), topology, "a snapshot carries it too");
}

#[cfg(feature = "serde")]
#[test]
fn a_place_style_serialises_as_fill_token() {
    let mut b = NetBuilder::new();
    let light = b.place::<Lamp>("Light");
    let _plain = b.place::<u32>("Plain");
    b.place_style(light, PlaceStyle::fill_token());
    let net = b.build().unwrap();

    let json = petritype::serde_json::to_value(net.topology()).unwrap();
    assert_eq!(
        json["places"][0]["style"],
        petritype::serde_json::json!({"fill": "token"})
    );
    assert!(
        json["places"][1].get("style").is_none(),
        "written only when there is one"
    );
}

// ----- controls ----------------------------------------------------------------

/// A counter with one control of every kind and every action.
struct Panel {
    net: Net,
    inbox: PlaceRef<String>,
    out: PlaceRef<String>,
    /// What the last press of a kind's control was handed.
    seen: Arc<std::sync::Mutex<Vec<Value>>>,
}

fn panel() -> Panel {
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let mut b = NetBuilder::new();
    let inbox = b.place::<String>("Inbox");
    let out = b.place::<String>("Out");
    let pass = b
        .transition(
            "Pass",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |s: Lent<String>| (s.pass_on(),),
        )
        .id();
    let record = |seen: &Arc<std::sync::Mutex<Vec<Value>>>| {
        let seen = Arc::clone(seen);
        move |value: Value, _: &Net| {
            seen.lock().unwrap().push(value);
            Ok(None)
        }
    };
    b.control(Control::button("button", "Button", record(&seen)))
        .control(Control::toggle("toggle", "Toggle", false, record(&seen)))
        .control(
            Control::slider("slider", "Slider", 0.0, 10.0, 0.5, 2.5, record(&seen))
                .expect("a slider a widget can show"),
        )
        .control(
            Control::select("select", "Select", ["low", "high"], "low", record(&seen))
                .expect("a select a widget can show"),
        )
        .control(Control::text("text", "Text", Some("hint"), record(&seen)))
        .control(Control::inject(
            "inject",
            "Inject",
            inbox,
            |value, _: &Net| match value {
                Value::Text(text) => text,
                _ => "nothing".to_owned(),
            },
        ))
        .control(Control::fire("fire", "Fire", pass))
        .control(Control::switch("switch", "Switch", pass));
    Panel {
        net: b.build().unwrap(),
        inbox,
        out,
        seen,
    }
}

#[test]
fn every_constructor_declares_its_kind_node_action_and_initial() {
    let panel = panel();
    let net = &panel.net;
    let pass = net.transition_named("Pass").unwrap();
    let rows: Vec<_> = net
        .controls()
        .iter()
        .map(|c| {
            (
                c.name(),
                c.label(),
                c.kind().clone(),
                c.node(),
                c.action(),
                c.initial().cloned(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            ("button", "Button", ControlKind::Button, None, None, None),
            (
                "toggle",
                "Toggle",
                ControlKind::Toggle,
                None,
                None,
                Some(Value::Bool(false))
            ),
            (
                "slider",
                "Slider",
                ControlKind::Slider {
                    start: 0.0,
                    stop: 10.0,
                    step: 0.5
                },
                None,
                None,
                Some(Value::Number(2.5)),
            ),
            (
                "select",
                "Select",
                ControlKind::Select {
                    options: vec!["low".into(), "high".into()]
                },
                None,
                None,
                Some(Value::Text("low".into())),
            ),
            (
                "text",
                "Text",
                ControlKind::Text {
                    placeholder: Some("hint".into())
                },
                None,
                None,
                None,
            ),
            (
                "inject",
                "Inject",
                ControlKind::Button,
                Some(Node::Place(panel.inbox.id())),
                Some(Action::Inject),
                None,
            ),
            (
                "fire",
                "Fire",
                ControlKind::Button,
                Some(Node::Transition(pass)),
                Some(Action::Fire),
                None
            ),
            (
                "switch",
                "Switch",
                ControlKind::Toggle,
                Some(Node::Transition(pass)),
                Some(Action::Switch),
                Some(Value::Bool(true)),
            ),
        ]
    );
}

/// A control with a function of its own is given the place or transition
/// it acts on, and declares no action, as the built net reads it back; a
/// second node replaces the first, and its kind, initial value and function
/// are kept. A control with an action keeps its action's node: another is
/// refused.
#[test]
fn a_control_with_code_of_its_own_is_given_its_node() {
    let seen = Arc::new(AtomicUsize::new(0));
    let mut b = NetBuilder::new();
    let shelf = b.place::<u32>("Shelf");
    let out = b.place::<u32>("Out");
    let pass = b
        .transition(
            "Pass",
            (TakeArc::new(shelf).named("n"),),
            (out.named("out").passing_on("n"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let counted = Arc::clone(&seen);
    let clear = Control::button("clear", "Clear", move |_, _| {
        counted.fetch_add(1, Ordering::SeqCst);
        Ok(Some(Command::set_tokens(shelf, [])))
    })
    .with_node(Node::Place(out.id()))
    .and_then(|control| control.with_node(Node::Place(shelf.id())))
    .expect("a button takes a node");
    let gate = Control::toggle("gate", "Gate", true, |_, _| Ok(None))
        .with_node(Node::Transition(pass))
        .expect("a toggle takes a node");
    b.control(clear).control(gate);
    let mut net = b.build().unwrap();
    let rows: Vec<_> = net
        .controls()
        .iter()
        .map(|c| {
            (
                c.name(),
                c.kind().clone(),
                c.node(),
                c.action(),
                c.initial().cloned(),
            )
        })
        .collect();
    assert_eq!(
        rows,
        [
            (
                "clear",
                ControlKind::Button,
                Some(Node::Place(shelf.id())),
                None,
                None
            ),
            (
                "gate",
                ControlKind::Toggle,
                Some(Node::Transition(pass)),
                None,
                Some(Value::Bool(true))
            ),
        ]
    );
    assert_eq!(net.press("clear", Value::None).unwrap(), Pressed::Applied);
    assert_eq!(seen.load(Ordering::SeqCst), 1, "its own code runs");

    for (control, action) in [
        (
            Control::inject("inject", "Inject", shelf, |_, _| 1),
            "inject",
        ),
        (Control::fire("fire", "Fire", pass), "fire"),
        (Control::launch("launch", "Launch", pass), "launch"),
        (Control::switch("switch", "Switch", pass), "switch"),
    ] {
        let refused = control.with_node(Node::Place(out.id())).unwrap_err();
        assert_eq!(
            refused.to_string(),
            format!(
                "control {action:?}: its node is the one its action, {action:?}, works on, \
                 and it takes no other"
            )
        );
        assert_eq!(refused.control, action);
    }
}

#[test]
fn each_kind_takes_its_own_value_and_nothing_else() {
    let mut panel = panel();
    let net = &mut panel.net;
    net.record_events(true);
    let accepted = [
        ("button", Value::None),
        ("toggle", Value::Bool(true)),
        ("slider", Value::Number(10.0)),
        ("select", Value::Text("high".into())),
        ("text", Value::Text(String::new())),
    ];
    for (name, value) in accepted.clone() {
        assert_eq!(
            net.press(name, value).expect("a value of its kind"),
            Pressed::Nothing(format!("{name} has nothing to do")),
        );
    }
    assert_eq!(
        *panel.seen.lock().unwrap(),
        accepted.map(|(_, value)| value),
        "each function is handed the value pressed"
    );

    let refused = [
        ("button", Value::Bool(true)),
        ("toggle", Value::Text("on".into())),
        ("slider", Value::Number(10.5)),
        ("slider", Value::Number(-0.5)),
        ("slider", Value::Text("5".into())),
        ("select", Value::Text("medium".into())),
        ("select", Value::Number(1.0)),
        ("text", Value::Number(7.0)),
        ("text", Value::None),
        ("inject", Value::Text("a button".into())),
        ("switch", Value::None),
    ];
    for (name, value) in refused {
        let error = net.press(name, value.clone()).unwrap_err();
        assert!(
            matches!(&error, PressError::WrongKind { control, .. } if control == name),
            "{name} with {value:?}: {error}"
        );
    }
    assert_eq!(
        panel.seen.lock().unwrap().len(),
        5,
        "no function ran for a wrong value"
    );
    assert_eq!(
        net.drain_events().count(),
        0,
        "these functions record and give nothing"
    );
}

#[test]
fn an_unknown_control_is_an_error_and_changes_nothing() {
    let mut panel = panel();
    let error = panel.net.press("nope", Value::None).unwrap_err();
    assert!(
        matches!(&error, PressError::UnknownControl { name } if name == "nope"),
        "{error:?}"
    );
    assert_eq!(error.to_string(), "no control named \"nope\"");
    assert_eq!(panel.net.state_counter(), 0);
}

#[test]
fn a_duplicate_control_name_does_not_build() {
    let mut b = NetBuilder::new();
    let place = b.place::<u32>("Place");
    b.control(Control::inject("same", "One", place, |_, _| 1));
    b.control(Control::inject("same", "Two", place, |_, _| 2));
    match b.build() {
        Err(BuildError::DuplicateControlName { name, .. }) => assert_eq!(name, "same"),
        other => panic!("expected DuplicateControlName, got {other:?}"),
    }
}

#[test]
fn inject_puts_what_make_returns() {
    let mut panel = panel();
    let net = &mut panel.net;
    net.record_events(true);
    assert!(matches!(
        net.press("inject", Value::None),
        Ok(Pressed::Applied)
    ));
    let token = first(net, panel.inbox);
    assert_eq!(
        net.token::<String>(panel.inbox.id(), token).unwrap(),
        "nothing"
    );
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [Event::Added {
            place: panel.inbox.id(),
            token,
            firing: None,
        }],
        "an ordinary Added"
    );
}

#[test]
fn an_inject_given_another_kind_takes_that_kind_s_value() {
    let mut b = NetBuilder::new();
    let names = b.place::<String>("Names");
    b.control(
        Control::inject("name", "Name", names, |value, _| match value {
            Value::Text(text) => text,
            _ => unreachable!("a text control is handed text"),
        })
        .with_kind(ControlKind::Text {
            placeholder: Some("name".into()),
        })
        .expect("a text box"),
    );
    let mut net = b.build().unwrap();
    assert!(matches!(
        net.press("name", Value::None),
        Err(PressError::WrongKind { .. })
    ));
    net.press("name", Value::Text("Ada".into())).unwrap();
    assert_eq!(
        net.token::<String>(names.id(), first(&net, names)).unwrap(),
        "Ada"
    );
}

/// A press of a fire control is a fire of its transition: refused with the
/// reason when it cannot launch, and otherwise back at launch with the
/// firing, which lands as any other does.
#[test]
fn fire_fires_or_says_why_not() {
    let mut panel = panel();
    let net = &mut panel.net;
    net.record_events(true);
    let pass = net.transition_named("Pass").unwrap();
    let refused = net.press("fire", Value::None).unwrap_err();
    assert!(
        matches!(
            &refused,
            PressError::Fire(NetError::NotEnabled {
                transition,
                reason,
                ..
            }) if *transition == pass && **reason == NotEnabledReason::NoBinding
        ),
        "{refused:?}"
    );
    assert!(
        refused.to_string().contains("\"Pass\""),
        "the message names the transition: {refused}"
    );
    assert_eq!(
        net.state_counter(),
        0,
        "a refused fire leaves the net untouched"
    );

    net.press("inject", Value::None).unwrap();
    let car = first(net, panel.inbox);
    net.drain_events().count();
    let Ok(Pressed::Fired(fired)) = net.press("fire", Value::None) else {
        panic!("a fire control whose transition can launch fires it");
    };
    assert_eq!(fired.transition(), pass);
    assert!(fired.outcome().is_none(), "back at launch");
    assert_eq!(
        (net.count(panel.inbox.id()), net.count(panel.out.id())),
        (0, 0),
        "the car taken, nothing out until the firing lands"
    );
    assert!(net.wait(std::slice::from_ref(&fired)).unwrap()[0].landed());
    let passed = first(net, panel.out);
    let firing = FiringId::new(1);
    assert_eq!(fired.id(), firing);
    assert_eq!(
        timeless(net.drain_events()),
        [
            Event::Launched {
                firing,
                transition: pass,
                launched_at: UNTIMED,
                tokens: Some(vec![InputToken {
                    arc: 0,
                    place: panel.inbox.id(),
                    id: car,
                    does: Does::Take,
                }]),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
                amounts: vec![],
            },
            Event::Landed {
                firing,
                transition: pass,
                produced: vec![PlacedToken {
                    arc: 0,
                    place: panel.out.id(),
                    id: passed,
                }],
                note: None,
                amounts: vec![],
            },
        ],
        "an ordinary firing, as Net::fire gives"
    );
}

/// A press of a fire control whose transition function fails is not
/// refused: the press fired, and the failure is the firing's outcome, in
/// the log as for any firing.
#[test]
fn a_fire_whose_transition_function_fails_has_the_failure_as_its_outcome() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let fail = b
        .transition(
            "Fail",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |_: Lent<u32>| -> Result<(u32,), std::io::Error> { Err(std::io::Error::other("no")) },
        )
        .id();
    b.control(Control::fire("fail", "Fail", fail));
    let mut net = b.build().unwrap();
    net.record_events(true);
    let firing = match net.press("fail", Value::None) {
        Ok(Pressed::Fired(firing)) => firing,
        other => panic!("expected Fired, got {other:?}"),
    };
    assert_eq!(firing.transition(), fail);
    let outcomes = net.wait(&[firing]).unwrap();
    let failed = outcomes[0].failure().expect("the function failed");
    assert_eq!(failed.kind, FailureKind::TransitionFunction);
    assert_eq!(failed.error.to_string(), "no");
    assert_eq!(net.count(inbox.id()), 1, "its token back where it was");
    assert!(
        net.drain_events().any(|event| matches!(
            event,
            Event::Failed {
                kind: FailureKind::TransitionFunction,
                ..
            }
        )),
        "the failure is in the log as for any firing"
    );
}

/// `press_with` presses as `press` does, a fire control's firing judged
/// against its launch: returning at launch, the net as the launch left it,
/// or, with `wait`, ended within the press. A press of any other kind
/// minds no launch.
#[test]
fn press_with_fires_as_its_launch_says_and_no_other_press_minds_it() {
    let mut panel = panel();
    let net = &mut panel.net;
    let pass = net.transition_named("Pass").unwrap();
    let (inbox, out) = (panel.inbox.id(), panel.out.id());

    assert!(matches!(
        net.press_with("fire", Value::None, Launch::default()),
        Err(PressError::Fire(NetError::NotEnabled { transition, .. })) if transition == pass
    ));
    assert!(matches!(
        net.press_with("inject", Value::None, Launch::default()),
        Ok(Pressed::Applied)
    ));
    assert_eq!(
        net.press_with("button", Value::None, Launch::WAIT)
            .expect("a button"),
        Pressed::Nothing("button has nothing to do".into())
    );
    let Ok(Pressed::Fired(firing)) = net.press_with("fire", Value::None, Launch::default()) else {
        panic!("a fire control whose transition can launch fires it");
    };
    assert_eq!(firing.transition(), pass);
    assert!(firing.outcome().is_none(), "the press returned at launch");
    assert_eq!(
        (net.count(inbox), net.count(out), net.in_flight()),
        (0, 0, vec![pass]),
        "as its launch left the net: the car taken, nothing out yet"
    );
    assert!(net.wait(&[firing]).unwrap()[0].landed());
    assert_eq!((net.count(inbox), net.count(out)), (0, 1), "then landed");

    net.press("inject", Value::None).unwrap();
    let Ok(Pressed::Fired(firing)) = net.press_with("fire", Value::None, Launch::WAIT) else {
        panic!("a fire control whose transition can launch fires it");
    };
    assert!(
        firing.outcome().is_some_and(Outcome::landed),
        "waited for within the press"
    );
    assert_eq!((net.count(inbox), net.count(out)), (0, 2));
}

/// A fire control's press is judged against the thread limit its launch
/// states: with one thread, and a transition function holding it,
/// the press is refused as waiting for a thread and takes nothing; once
/// that function has landed, the press fires, and with `wait` hands back
/// its firing ended.
#[test]
fn press_with_one_thread_is_refused_while_a_transition_function_holds_it() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let spare = b.place::<u32>("Spare");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    b.seed(spare, [2]);
    let pass = b
        .transition(
            "Pass",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let hold = b
        .transition(
            "Hold",
            (TakeArc::new(spare).named("spare"),),
            (out.named("out").passing_on("spare"),),
            move |n: Lent<u32>| {
                held.pass();
                (n.pass_on(),)
            },
        )
        .id();
    b.control(Control::fire("fire", "Fire", pass));
    let mut net = b.build().unwrap();
    let one = |wait| Launch {
        threads: NonZeroUsize::new(1),
        wait,
    };

    let holding = net.fire_with(hold, one(false)).unwrap().expect("named");
    match net.press_with("fire", Value::None, one(false)) {
        Err(PressError::Fire(NetError::WaitingForThread(waiting))) => {
            assert_eq!(waiting.transition, pass);
            assert_eq!(waiting.limit.get(), 1);
        }
        other => panic!("the one thread is in use: {other:?}"),
    }
    assert_eq!(net.count(inbox.id()), 1, "the refused press took nothing");
    assert_eq!(net.in_flight(), [hold]);

    gate.open();
    assert!(net.wait(&[holding]).unwrap()[0].landed());
    let Ok(Pressed::Fired(firing)) = net.press_with("fire", Value::None, one(true)) else {
        panic!("the thread is free again");
    };
    assert_eq!(firing.transition(), pass);
    assert!(
        firing.outcome().is_some_and(Outcome::landed),
        "waited for within the press"
    );
    assert_eq!(net.count(out.id()), 2);
}

#[test]
fn a_switch_control_switches_the_transition() {
    let mut panel = panel();
    let net = &mut panel.net;
    net.record_events(true);
    let pass = net.transition_named("Pass").unwrap();
    assert!(matches!(
        net.press("switch", Value::Bool(false)),
        Ok(Pressed::Applied)
    ));
    assert!(!net.is_switched_on(pass));
    assert!(matches!(
        net.press("switch", Value::Bool(true)),
        Ok(Pressed::Applied)
    ));
    assert!(net.is_switched_on(pass));
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [
            Event::Switched {
                transition: pass,
                switched_on: false
            },
            Event::Switched {
                transition: pass,
                switched_on: true
            },
        ]
    );
}

#[test]
fn a_function_that_refuses_is_refused() {
    let mut b = NetBuilder::new();
    b.control(Control::button("no", "No", |_, _| {
        Err("not today".to_owned())
    }));
    let mut net = b.build().unwrap();
    let error = net.press("no", Value::None).unwrap_err();
    assert!(
        matches!(&error, PressError::Refused(message) if message == "not today"),
        "{error:?}"
    );
    assert_eq!(error.to_string(), "not today");
}

#[test]
fn a_function_reads_the_net_and_its_command_changes_it() {
    // A text box whose own function names a car after the cars there are
    // when it is empty, and puts it.
    let mut b = NetBuilder::new();
    let waiting = b.place::<String>("Waiting");
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&calls);
    b.control(Control::text(
        "car",
        "+ Car",
        Some("name"),
        move |value, net| {
            counted.fetch_add(1, Ordering::Relaxed);
            let name = match value {
                Value::Text(name) if !name.is_empty() => name,
                _ => format!("Car {}", net.count(waiting.id()) + 1),
            };
            Ok(Some(Command::put(waiting, name)))
        },
    ));
    let mut net = b.build().unwrap();

    for value in ["", "", "Taxi", ""] {
        net.press("car", Value::Text(value.into())).unwrap();
    }
    let cars: Vec<&String> = net
        .tokens(waiting.id())
        .map(|(token, _)| net.token::<String>(waiting.id(), token).unwrap())
        .collect();
    assert_eq!(cars, ["Car 1", "Car 2", "Taxi", "Car 4"]);
    assert_eq!(calls.load(Ordering::Relaxed), 4);
    assert_eq!(net.state_counter(), 4, "four Added, one per press");
}

/// An inject's `make` is handed the net as it stands before the token goes
/// in, so it can name what it makes from the marking, as the traffic
/// light's `car` does; given another kind, the node and the action stay the
/// constructor's.
#[test]
fn an_inject_s_make_reads_the_net_before_its_token_goes_in() {
    let mut b = NetBuilder::new();
    let waiting = b.place::<String>("Waiting");
    let passed = b.place::<String>("Passed");
    b.seed(passed, ["Car 1".to_owned()]);
    b.control(
        Control::inject("car", "+ Car", waiting, move |value, net| match value {
            Value::Text(name) if !name.is_empty() => name,
            _ => format!(
                "Car {}",
                net.count(waiting.id()) + net.count(passed.id()) + 1
            ),
        })
        .with_kind(ControlKind::Text {
            placeholder: Some("name".into()),
        })
        .expect("a text box"),
    );
    let mut net = b.build().unwrap();
    let car = &net.controls()[0];
    assert_eq!(
        (car.node(), car.action()),
        (Some(Node::Place(waiting.id())), Some(Action::Inject))
    );

    for typed in ["", "Taxi", ""] {
        assert!(matches!(
            net.press("car", Value::Text(typed.into())),
            Ok(Pressed::Applied)
        ));
    }
    let cars: Vec<&String> = net
        .tokens(waiting.id())
        .map(|(token, _)| net.token::<String>(waiting.id(), token).unwrap())
        .collect();
    assert_eq!(cars, ["Car 2", "Taxi", "Car 4"]);
    assert_eq!(net.state_counter(), 3, "one Added per press");
}

#[test]
fn an_inject_into_another_net_s_place_is_refused() {
    let mut other = NetBuilder::new();
    let elsewhere = other.place::<u32>("Elsewhere");
    let mut b = NetBuilder::new();
    let _here = b.place::<u32>("Here");
    b.control(Control::inject("stray", "Stray", elsewhere, |_, _| 1));
    let mut net = b.build().unwrap();
    assert!(matches!(
        net.press("stray", Value::None),
        Err(PressError::Refused(_))
    ));
    assert_eq!(net.state_counter(), 0);
}

#[test]
fn controls_are_debug_without_their_function() {
    let panel = panel();
    let text = format!("{:?}", panel.net.controls()[0]);
    assert!(text.starts_with("Control { name: \"button\""), "{text}");
    assert!(format!("{:?}", panel.net).contains("controls: [\"button\""));
}

// ----- a function's command ----------------------------------------------------

/// An exposed net: a shelf that holds two at most and keeps one at least,
/// holding `1`; `Ship`, inline, which takes from `Dock` and waits for its
/// launch; a parameter `speed`; and beside each built-in control, a control
/// of its own whose function gives the same command.
struct Yard {
    net: Net,
    shelf: PlaceRef<u32>,
    dock: PlaceRef<u32>,
    ship: TransitionId,
}

fn yard() -> Yard {
    let mut b = NetBuilder::new();
    b.exposed();
    let shelf = b.place::<u32>("Shelf");
    let dock = b.place::<u32>("Dock");
    let out = b.place::<u32>("Out");
    b.capacity(shelf, 2);
    b.minimum(shelf, 1);
    b.seed(shelf, [1]);
    b.param("speed", 1_u32);
    let ship = b
        .transition(
            "Ship",
            (TakeArc::new(dock).named("dock"),),
            (out.named("out").passing_on("dock"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .waits_for_launch()
        .inline()
        .id();
    b.control(Control::inject("inject", "", shelf, |_, _| 7))
        .control(Control::button("put", "", move |_, _| {
            Ok(Some(Command::put(shelf, 7)))
        }))
        .control(Control::fire("fire", "", ship))
        .control(Control::button("give_fire", "", move |_, _| {
            Ok(Some(Command::fire(ship)))
        }))
        .control(Control::launch("launch", "", ship))
        .control(Control::button("give_launch", "", move |value, _| {
            Ok(Some(Command::launch(ship, value)))
        }))
        .control(Control::cancel("cancel", "", ship))
        .control(Control::button("give_cancel", "", move |_, _| {
            Ok(Some(Command::cancel(ship)))
        }))
        .control(Control::switch("switch", "", ship))
        .control(Control::toggle("give_switch", "", true, move |value, _| {
            Ok(Some(if value == Value::Bool(true) {
                Command::switch_on(ship)
            } else {
                Command::switch_off(ship)
            }))
        }))
        .control(Control::button("break_one", "", move |_, net| {
            let oldest = net.tokens(shelf.id()).next();
            Ok(oldest.map(|(token, _)| Command::remove(shelf, token)))
        }))
        .control(Control::button("double", "", move |_, net| {
            let (token, value) = net.tokens(shelf.id()).next().expect("a token");
            let value = *value.downcast_ref::<u32>().expect("a u32");
            Ok(Some(Command::replace(shelf, token, value * 2)))
        }))
        .control(Control::button("restock", "", move |_, _| {
            Ok(Some(Command::extend(shelf, [5, 6])))
        }))
        .control(Control::button("empty", "", move |_, _| {
            Ok(Some(Command::set_tokens(shelf, [])))
        }))
        .control(
            Control::slider("speed", "", 0.0, 9.0, 1.0, 1.0, |value, _| {
                let Value::Number(speed) = value else {
                    return Err("a slider gives a number".to_owned());
                };
                Ok(Some(Command::set_param("speed", speed as u32)))
            })
            .expect("a slider"),
        )
        .control(Control::button("slow", "", |_, _| {
            Ok(Some(Command::set_param("slow", 1_u32)))
        }));
    Yard {
        net: b.build().expect("a yard"),
        shelf,
        dock,
        ship,
    }
}

/// `text` with each net's id written `NetId(_)`.
fn any_net(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("NetId(") {
        out.push_str(&rest[..at]);
        out.push_str("NetId(_)");
        rest = &rest[at..];
        rest = &rest[rest.find(')').expect("a closing bracket") + 1..];
    }
    out.push_str(rest);
    out
}

/// The values of a place, oldest first.
fn values(net: &Net, place: PlaceRef<u32>) -> Vec<u32> {
    net.tokens(place.id())
        .map(|(token, _)| *net.token::<u32>(place.id(), token).unwrap())
        .collect()
}

/// A function's command is applied as `apply` applies it, one write a
/// press, with the events of the typed method; refused whole, by the same
/// refusal under `Write`, nothing changed and nothing told.
#[test]
fn a_function_s_write_is_applied_whole_or_refused_whole() {
    let Yard { mut net, shelf, .. } = yard();
    net.record_events(true);

    assert_eq!(net.press("double", Value::None).unwrap(), Pressed::Applied);
    let token = first(&net, shelf);
    assert_eq!(values(&net, shelf), [2]);
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [Event::Mutated {
            place: shelf.id(),
            token,
            firing: None
        }],
        "its id kept"
    );

    // Two more into a place with room for one: neither lands.
    let refused = net.press("restock", Value::None).unwrap_err();
    let PressError::Write(error @ NetError::PlaceFull { .. }) = &refused else {
        panic!("refused as full: {refused:?}");
    };
    let applied = net.apply(Command::extend(shelf, [5, 6])).unwrap_err();
    assert_eq!(
        error.to_string(),
        applied.to_string(),
        "as apply refuses it"
    );
    // One out of a place at its minimum, and all of it.
    for name in ["break_one", "empty"] {
        assert!(
            matches!(
                net.press(name, Value::None),
                Err(PressError::Write(NetError::BelowMinimum { .. }))
            ),
            "{name}"
        );
    }
    assert_eq!(values(&net, shelf), [2], "nothing changed");
    assert_eq!(net.drain_events().count(), 0, "and nothing told");

    net.press("put", Value::None).unwrap();
    assert_eq!(
        net.press("break_one", Value::None).unwrap(),
        Pressed::Applied
    );
    assert_eq!(
        values(&net, shelf),
        [7],
        "the oldest removed, the other kept"
    );
}

/// A function that gives the command a built-in control gives is pressed
/// as that control is: the same answer, the same refusal under the same
/// variant, the same events.
#[test]
fn a_function_giving_a_built_in_s_command_is_pressed_as_the_built_in_is() {
    let pairs = [
        ("inject", "put"),
        ("fire", "give_fire"),
        ("launch", "give_launch"),
        ("cancel", "give_cancel"),
    ];
    let mut built_in = yard();
    let mut own = yard();
    built_in.net.record_events(true);
    own.net.record_events(true);
    let answer = |net: &mut Net, name: &str| match net.press(name, Value::None) {
        Ok(Pressed::Applied) => "applied".to_owned(),
        Ok(Pressed::Fired(firing)) => format!("fired {}", firing.id()),
        Ok(Pressed::Launched(firing)) => format!("launched {}", firing.id()),
        Ok(Pressed::Cancelled(firing)) => format!("cancelled {}", firing.id()),
        Ok(other) => format!("{other:?}"),
        Err(error) => {
            let variant = match error {
                PressError::Write(_) => "write",
                PressError::Fire(_) => "fire",
                PressError::Launch(_) => "launch",
                PressError::Cancel(_) => "cancel",
                _ => "other",
            };
            format!("{variant}: {}", any_net(&error.to_string()))
        }
    };
    // Refused first (the shelf full once the first lands, nothing reserved,
    // nothing at the dock), then applied, then refused again.
    for round in 0..3 {
        if round == 1 {
            for yard in [&mut built_in, &mut own] {
                yard.net.put(yard.dock, 3);
                yard.net.put(yard.dock, 4);
            }
        }
        for (built, function) in pairs {
            let ours = answer(&mut own.net, function);
            let theirs = answer(&mut built_in.net, built);
            assert_eq!(ours, theirs, "{built} in round {round}");
        }
    }
    for (value, on) in [(false, "off"), (true, "on")] {
        assert_eq!(
            own.net.press("give_switch", Value::Bool(value)).unwrap(),
            built_in.net.press("switch", Value::Bool(value)).unwrap(),
            "{on}"
        );
        assert_eq!(own.net.is_switched_on(own.ship), value);
    }
    assert_eq!(
        timeless(own.net.drain_events()),
        timeless(built_in.net.drain_events())
    );
}

/// A command for a place of another net is refused as `try_put` refuses a
/// foreign handle, never written to the place of this net that has its
/// index; a switch or a parameter change this net cannot make is refused
/// under its own variant.
#[test]
fn a_command_this_net_cannot_take_is_refused_under_its_own_variant() {
    let Yard { mut net, shelf, .. } = yard();
    // Another net whose own `Shelf` has the yard shelf's index and type.
    let mut b = NetBuilder::new();
    b.exposed();
    let own_shelf = b.place::<u32>("Shelf");
    b.control(Control::button("stray", "", move |_, _| {
        Ok(Some(Command::put(shelf, 9)))
    }));
    b.control(Control::button("stray_remove", "", move |_, net| {
        let (token, _) = net.tokens(own_shelf.id()).next().expect("its own token");
        Ok(Some(Command::remove(shelf, token)))
    }));
    b.seed(own_shelf, [8]);
    let mut other = b.build().unwrap();
    assert_eq!(own_shelf.id(), shelf.id());
    for name in ["stray", "stray_remove"] {
        assert!(
            matches!(
                other.press(name, Value::None),
                Err(PressError::Write(NetError::NoSuchPlace { .. }))
            ),
            "{name}"
        );
    }
    assert_eq!(values(&other, own_shelf), [8], "nothing changed");
    assert_eq!(other.state_counter(), 0);

    assert!(matches!(
        net.press("slow", Value::None),
        Err(PressError::SetParam(NetError::NoSuchParam { .. }))
    ));
    assert_eq!(
        net.press("speed", Value::Number(4.0)).unwrap(),
        Pressed::Applied
    );
    assert_eq!(net.param::<u32>("speed"), Some(&4));
    let mut b = NetBuilder::new();
    let ship = yard().ship;
    b.control(Control::switch("switch", "", ship));
    let mut bare = b.build().unwrap();
    assert!(matches!(
        bare.press("switch", Value::Bool(false)),
        Err(PressError::Switch(NetError::UnknownTransition { .. }))
    ));
}

/// `press_with` judges a function's fire and launch against its launch, as
/// a built-in control's.
#[test]
fn press_with_judges_a_function_s_fire_against_its_launch() {
    let Yard {
        mut net,
        dock,
        ship,
        ..
    } = yard();
    net.put(dock, 3);
    let Pressed::Fired(reserved) = net.press("give_fire", Value::None).unwrap() else {
        panic!("Ship reserves");
    };
    assert!(reserved.is_reserved());
    let Pressed::Launched(firing) = net
        .press_with("give_launch", Value::None, Launch::WAIT)
        .unwrap()
    else {
        panic!("the reservation launches");
    };
    assert_eq!((firing.id(), firing.transition()), (reserved.id(), ship));
    assert!(firing.outcome().is_some_and(Outcome::landed), "waited for");
}

/// A press is two moments, as the runner calls them apart: asking the
/// control checks its value and asks its function, applying nothing, and
/// applying its command does what `press_with` does with it; no command is
/// nothing to do. A control's own panic is met in the first.
#[test]
fn a_press_is_the_control_asked_then_its_command_applied() {
    let mut p = panel();
    p.net
        .press("inject", Value::None)
        .expect("the inject control puts a token");
    let version = p.net.state_counter();
    let command = p
        .net
        .press_asked("fire", Value::None)
        .expect("the fire control gives its fire");
    assert!(matches!(command, Some(Command::Fire { .. })), "{command:?}");
    assert_eq!(p.net.state_counter(), version, "asking applies nothing");
    assert_eq!(p.net.count(p.inbox.id()), 1);
    let pressed = p
        .net
        .press_applied("fire", command, Launch::WAIT)
        .expect("the fire applies");
    assert!(matches!(pressed, Pressed::Fired(_)), "{pressed:?}");
    assert_eq!(p.net.count(p.out.id()), 1, "as press_with fires");

    let nothing = p.net.press_asked("button", Value::None).expect("a button");
    assert!(nothing.is_none());
    assert!(matches!(
        p.net.press_applied("button", nothing, Launch::default()),
        Ok(Pressed::Nothing(reason)) if reason == "button has nothing to do"
    ));
    assert!(matches!(
        p.net.press_asked("nowhere", Value::None),
        Err(PressError::UnknownControl { .. })
    ));
    assert!(matches!(
        p.net.press_asked("toggle", Value::None),
        Err(PressError::WrongKind { .. })
    ));

    let mut b = NetBuilder::new();
    b.control(Control::button(
        "jam",
        "Jam",
        |_, _| -> Result<Option<Command>, String> { panic!("the button jammed") },
    ));
    let net = b.build().unwrap();
    let asked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        net.press_asked("jam", Value::None).is_ok()
    }));
    assert!(asked.is_err(), "the control's panic is met as it is asked");
}
