//! What a failed firing's error says, in its caller's words (since
//! 2026-11-30): `Net::drain_events_naming` writes each `Failed`, lifted or
//! not, with every place and transition named by its name alone and every
//! net as the caller writes it, given what the failure knew of the net
//! (`NetMention`): the nets a refusal names by id when the firing held
//! them, the net a failure or a choice a body passed on was in, and none
//! for a net the body built. What it is written from lies beside the event,
//! never in it. `NetError::message_naming` and `CommandError::message_naming`
//! word an error with the caller's names for its nets, and `SelectionFailed`
//! says the nested id of the net that chose, and words itself the same way.

use petritype::drivers::{self, Limits, Mode, OnFailure};
use petritype::{
    ClosedRefusal, Distribution, Event, MutateEdge, Net, NetBuilder, NetError, NetId, NetMention,
    SelectionFault, Stepping, TakeEdge, TieBreak,
};

/// A closed post: `Inbox`, its port, and `Ledger`. Open when `open` is.
fn post(open: bool) -> Net {
    let mut b = NetBuilder::new();
    let inbox = b.place::<String>("Inbox");
    b.place::<String>("Ledger");
    b.port(inbox);
    if open {
        b.open();
    }
    b.build().expect("a post")
}

/// A closed net with `Cabins`, a passive place of nets holding `cabin`.
fn berth(cabin: Net) -> Net {
    let mut b = NetBuilder::new();
    let cabins = b.place_nested::<Net>("Cabins");
    b.stepping(cabins, Stepping::Passive);
    b.seed(cabins, [cabin]);
    b.build().expect("a berth")
}

/// `f` with the first net of the first token of `place` of `net`.
fn first<R>(net: &mut Net, place: &str, f: impl FnOnce(&mut Net) -> R) -> R {
    let place = net.place_named(place).expect("the place");
    let (token, _) = net.tokens(place).next().expect("a token");
    net.nested_scope(place, token, |nets| f(&mut *nets[0].1))
        .expect("a place of nets")
}

/// What a body does with the net it holds.
type Body = fn(&mut Net) -> Result<(), NetError>;

/// The words of a refusal, given how it writes the net it names.
type Words<'a> = &'a dyn Fn(&str) -> String;

/// An open net whose `Use` lends its body `held` through an edge naming no
/// port, and whose body does `body` with it.
fn field(held: Net, body: Body) -> Net {
    field_with(held, body)
}

/// [`field`], for a body with an error of its own type.
fn field_with<E: std::error::Error + Send + Sync + 'static>(
    held: Net,
    body: fn(&mut Net) -> Result<(), E>,
) -> Net {
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    let field = b.place_nested::<Net>("Field");
    b.seed(orders, [1]);
    b.seed(field, [held]);
    b.stepping(field, Stepping::Passive);
    b.open();
    b.transition(
        "Use",
        (TakeEdge(orders), MutateEdge(field)),
        (),
        move |_: u32, net: &mut Net| body(net),
    );
    b.build().expect("a field")
}

fn put(net: &mut Net, place: &str) -> Result<(), NetError> {
    let place = net.place_ref::<String>(place).expect("the place");
    net.try_put(place, "x".to_owned()).map(drop)
}

/// The id of the first net of the first token of `place` of `net`.
fn id_in(net: &mut Net, place: &str) -> NetId {
    first(net, place, |inner| inner.id())
}

/// A net as a test writes it: what the failure knew of it.
fn mark(net: NetMention<'_>) -> String {
    format!(
        "<{}{}{}>",
        net.id.map_or("?".to_owned(), |id| id.to_string()),
        net.name.map_or(String::new(), |name| format!(" {name}")),
        if net.again { " again" } else { "" }
    )
}

/// The text of the `Failed` that `event` is, or wraps.
fn failed_text(event: &Event) -> Option<String> {
    match event {
        Event::Failed { error, .. } => Some(error.clone()),
        Event::Nested { event, .. } | Event::Subnet { event, .. } => failed_text(event),
        _ => None,
    }
}

/// The texts of the failures `net` logged, lifted or not, each net written
/// by [`mark`].
fn failures(net: &mut Net) -> Vec<String> {
    net.drain_events_naming(mark)
        .iter()
        .filter_map(failed_text)
        .collect()
}

/// The texts of the failures of firing `Use` of `net` once.
fn fail_use(net: &mut Net) -> Vec<String> {
    let use_ = net.transition_named("Use").expect("Use");
    net.fire(use_).expect_err("Use fails");
    failures(net)
}

/// A net written by [`mark`] as the error names it, with its id.
fn known(id: NetId) -> String {
    format!("<{id} NetId({id})>")
}

#[test]
fn a_refusal_names_the_nets_the_firing_held_by_id() {
    let not_a_port = |net: &str| {
        format!(
            "cannot put a token into \"Ledger\" from outside {net}, which is closed: from outside \
             it, tokens are written only at its ports, and \"Ledger\" is not one. Mark the place \
             as a port, start the net with the token in its definition, or declare the net open"
        )
    };
    let undeclared = |net: &str| {
        format!(
            "cannot put a token into \"Inbox\" of {net} from a body: the place is a port, but the \
             edge that hands the body the net does not name it in its reaching. Name it there, \
             .reaching([\"Inbox\"]), beside any port the edge names already"
        )
    };
    let held = |net: &str| {
        format!(
            "cannot set the tie-break of {net} from a body of the net around it: the parameters, \
             switches, tie-break, stepping rules, selector and controls of a net a body holds, \
             and firing its transitions by name, are for the program, its drivers and the \
             runner. Do it from the program, or give the net a transition of its own that does it"
        )
    };
    let deeper = |net: &str| {
        format!(
            "cannot put a token into \"Inbox\" of {net} from a body: the net is inside the net \
             the body holds, and an edge's reaching names ports of the net it hands over, not of \
             the nets inside it. Put the token at a port of the net the body holds, and let a \
             transition of that net carry it further in"
        )
    };
    let cases: [(Net, Body, Words<'_>); 4] = [
        (post(false), |net| put(net, "Ledger"), &not_a_port),
        (post(false), |net| put(net, "Inbox"), &undeclared),
        (
            post(false),
            |net| {
                // A knob of a net the body holds: refused, and the firing
                // fails with the refusal, though the call panics.
                net.set_tie_break(TieBreak::RoundRobin);
                Ok(())
            },
            &held,
        ),
        (
            berth(post(false)),
            |net| first(net, "Cabins", |cabin| put(cabin, "Inbox")),
            &deeper,
        ),
    ];
    for (held, body, said) in cases {
        let deep = held.place_named("Cabins").is_some();
        let mut net = field(held, body);
        let named = match deep {
            true => first(&mut net, "Field", |berth| id_in(berth, "Cabins")),
            false => id_in(&mut net, "Field"),
        };
        assert_eq!(fail_use(&mut net), [said(&known(named))]);
    }
}

#[test]
fn a_refusal_inside_a_closed_net_the_firing_held_names_both_by_id_and_the_second_again() {
    let mut dock = NetBuilder::new();
    let berths = dock.place_nested::<Net>("Berths");
    dock.stepping(berths, Stepping::Passive);
    dock.seed(berths, [berth(post(true))]);
    dock.open();
    let dock = dock.build().expect("a dock");
    let mut net = field(dock, |dock| {
        first(dock, "Berths", |berth| {
            first(berth, "Cabins", |cabin| put(cabin, "Inbox"))
        })
    });
    let (berth, cabin) = first(&mut net, "Field", |dock| {
        first(dock, "Berths", |berth| (berth.id(), id_in(berth, "Cabins")))
    });
    let again = format!("<{berth} NetId({berth}) again>");
    assert_eq!(
        fail_use(&mut net),
        [format!(
            "cannot put a token into \"Inbox\" of {}: the net is inside {}, which is closed, so \
             from outside {again} nothing inside it is written. Put the token at a port of \
             {again} and let one of its transitions carry it in, or declare {again} open",
            known(cabin),
            known(berth)
        )]
    );
}

#[test]
fn a_net_the_body_built_is_known_by_its_name_alone() {
    let mut net = field(post(false), |_| put(&mut post(false), "Ledger"));
    let texts = fail_use(&mut net);
    assert_eq!(texts.len(), 1);
    assert!(
        texts[0].starts_with("cannot put a token into \"Ledger\" from outside <? NetId("),
        "{texts:?}"
    );
}

#[test]
fn an_error_of_the_body_s_own_keeps_its_words_and_names_no_net() {
    #[derive(Debug)]
    struct Jammed;
    impl std::fmt::Display for Jammed {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("jammed: \"Ledger\" (PlaceId(1))")
        }
    }
    impl std::error::Error for Jammed {}
    let mut net = field_with(post(false), |_| Err(Jammed));
    let use_ = net.transition_named("Use").expect("Use");
    net.fire(use_).expect_err("jammed");
    let mut asked = 0;
    let texts: Vec<String> = net
        .drain_events_naming(|net| {
            asked += 1;
            mark(net)
        })
        .iter()
        .filter_map(failed_text)
        .collect();
    assert_eq!(texts, ["jammed: \"Ledger\" (PlaceId(1))"]);
    assert_eq!(asked, 0);
}

#[test]
fn a_failure_is_written_where_it_is_lifted_from_a_token_s_net_and_from_a_subnet() {
    let refused = || field(post(false), |net| put(net, "Ledger"));
    let mut b = NetBuilder::new();
    let depots = b.place_nested::<Net>("Depots");
    b.seed(depots, [refused()]);
    b.subnet_place("Yard", refused());
    b.open();
    let mut outer = b.build().expect("an outer net");
    let token_s = first(&mut outer, "Depots", |depot| id_in(depot, "Field"));
    let yard = outer.place_named("Yard").expect("Yard");
    let subnet_s = outer
        .subnet_scope(yard, |depot| id_in(depot, "Field"))
        .expect("a subnet");
    for _ in 0..2 {
        outer.step_deep().expect_err("a firing inside fails");
    }
    let mut texts = failures(&mut outer);
    texts.sort();
    let mut expected = [token_s, subnet_s].map(|id| {
        format!(
            "cannot put a token into \"Ledger\" from outside {}, which is closed: from outside \
             it, tokens are written only at its ports, and \"Ledger\" is not one. Mark the place \
             as a port, start the net with the token in its definition, or declare the net open",
            known(id)
        )
    });
    expected.sort();
    assert_eq!(texts, expected);
}

#[test]
fn a_plain_drain_drops_what_its_failures_said_with_the_events() {
    let mut net = field(post(false), |net| put(net, "Ledger"));
    let use_ = net.transition_named("Use").expect("Use");
    net.fire(use_).expect_err("refused");
    assert!(net.drain_events().count() > 0);
    let orders = net.place_ref::<u32>("Orders").expect("Orders");
    net.put(orders, 2);
    net.drain_events().for_each(drop);
    net.fire(use_).expect_err("refused again");
    let held = id_in(&mut net, "Field");
    let texts = failures(&mut net);
    assert_eq!(texts.len(), 1);
    assert!(texts[0].contains(&known(held)), "{texts:?}");
}

#[cfg(feature = "serde")]
#[test]
fn a_failure_s_event_carries_nothing_more_when_written_out() {
    let mut net = field(post(false), |net| put(net, "Ledger"));
    let use_ = net.transition_named("Use").expect("Use");
    net.fire(use_).expect_err("refused");
    let events = net.drain_events_naming(mark);
    let failed = events
        .iter()
        .find(|event| matches!(event, Event::Failed { .. }))
        .expect("a failure");
    let written = serde_json::to_value(failed).expect("JSON");
    let keys: Vec<&str> = written
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        ["consumed", "error", "event", "restored", "transition"]
    );
}

// ----- an error a body returns, and a failure it passes on ---------------------------

#[test]
fn a_library_error_a_body_returns_names_each_place_and_transition_alone() {
    let ledger = || {
        let mut b = NetBuilder::new();
        let ledger = b.place::<String>("Ledger");
        let spokes = b.place::<u32>("Spokes");
        b.transition("Turn", (TakeEdge(spokes),), (), |_: u32| ());
        b.open();
        let _ = ledger;
        b.build().expect("a ledger")
    };
    let cases: [(Net, Body, &str); 3] = [
        (
            ledger(),
            |net| {
                let ledger = net.place_named("Ledger").expect("Ledger");
                let gone = "99".parse().expect("an id");
                net.remove(ledger, gone).map(drop)
            },
            // A token has no name, and keeps its id.
            "place \"Ledger\" holds no token TokenId(99)",
        ),
        (
            ledger(),
            |net| {
                let ledger = net.place_named("Ledger").expect("Ledger");
                net.subnet_scope(ledger, |_| ())
            },
            "place \"Ledger\" holds no subnet",
        ),
        (
            ledger(),
            |_| {
                let mut built = NetBuilder::new();
                let spokes = built.place::<u32>("Spokes");
                built.transition("Turn", (TakeEdge(spokes),), (), |_: u32| ());
                let mut built = built.build().expect("a net");
                let turn = built.transition_named("Turn").expect("Turn");
                built.fire(turn)
            },
            "transition \"Turn\" is not fireable",
        ),
    ];
    for (held, body, said) in cases {
        let mut net = field(held, body);
        assert_eq!(fail_use(&mut net), [said]);
    }

    // The engine's own refusal of what a body made.
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let uploads = b.place::<u32>("Uploads");
    let elsewhere = b.place::<u32>("Elsewhere");
    b.seed(inbox, [1]);
    b.transition("Weigh", (TakeEdge(inbox),), (uploads,), move |n: u32| {
        Distribution::new().to(elsewhere, n)
    });
    let mut net = b.build().expect("a net");
    net.step().expect_err("not an output");
    assert_eq!(
        failures(&mut net),
        [
            "transition \"Weigh\" distributed a token to place \"Elsewhere\", which is not one of \
          its outputs"
        ]
    );
}

#[cfg(feature = "serde")]
#[test]
fn an_error_of_the_json_route_a_body_returns_names_its_place_alone() {
    let mut b = NetBuilder::new();
    let ledger = b.place::<String>("Ledger");
    b.serializable(ledger);
    b.open();
    let mut net = field_with(b.build().expect("a ledger"), |net| {
        net.apply_json(petritype::JsonCommand::Extend {
            place: "Ledger".into(),
            tokens: vec![7.into()],
        })
    });
    assert_eq!(
        fail_use(&mut net),
        [
            "place \"Ledger\": token does not parse as alloc::string::String: invalid type: \
          integer `7`, expected a string"
        ]
    );
}

/// An open net holding `held` in `Inside`, which it steps.
fn around(held: Net) -> Net {
    let mut b = NetBuilder::new();
    let inside = b.place_nested::<Net>("Inside");
    b.seed(inside, [held]);
    b.open();
    b.build().expect("a net around")
}

/// The words of a refusal at `Ledger` of the net written `net`.
fn not_a_port(net: &str) -> String {
    format!(
        "cannot put a token into \"Ledger\" from outside {net}, which is closed: from outside it, \
         tokens are written only at its ports, and \"Ledger\" is not one. Mark the place as a \
         port, start the net with the token in its definition, or declare the net open"
    )
}

#[test]
fn a_failure_a_body_passes_on_says_what_the_held_net_s_firing_knew() {
    let refused = || field(post(false), |net| put(net, "Ledger"));
    let passing: [(Net, Body, bool); 3] = [
        (
            refused(),
            |net| net.step().map(drop).map_err(NetError::from),
            false,
        ),
        (
            around(refused()),
            |net| net.step_deep().map(drop).map_err(NetError::from),
            true,
        ),
        (
            around(refused()),
            |net| {
                drivers::run(net, Mode::Concurrent, Limits::default(), OnFailure::Stop)
                    .map(drop)
                    .map_err(|error| match error {
                        drivers::DriverError::FiringFailed { error, .. } => {
                            NetError::FiringFailed(error)
                        }
                        other => panic!("{other}"),
                    })
            },
            true,
        ),
    ];
    for (held, body, deep) in passing {
        let mut net = field(held, body);
        let (where_, post) = first(&mut net, "Field", |held| match deep {
            true => first(held, "Inside", |inner| {
                (Some(inner.id()), id_in(inner, "Field"))
            }),
            false => (None, id_in(held, "Field")),
        });
        let refused = not_a_port(&known(post));
        let inside = where_.map_or(String::new(), |id| format!(" inside <{id}>"));
        assert_eq!(
            fail_use(&mut net),
            [
                refused.clone(),
                format!("transition \"Use\"{inside} failed: {refused}")
            ],
            "deep: {deep}"
        );
    }
}

#[test]
fn a_choice_a_body_passes_on_names_its_transitions_alone_and_the_net_that_chose() {
    let nan = || {
        let mut b = NetBuilder::new();
        let spokes = b.place::<u32>("Spokes");
        b.seed(spokes, [1]);
        b.transition("Turn", (TakeEdge(spokes),), (), |_: u32| ())
            .priority(|_| f64::NAN);
        b.build().expect("a wheel")
    };
    let said = |inside: &str| {
        format!(
            "the priority of transition \"Turn\"{inside} is NaN, which ranks neither above nor \
             below any other, so no transition can be chosen by it. Give it a number; infinity \
             ranks as itself"
        )
    };
    let mut net = field(nan(), |net| net.step().map(drop).map_err(NetError::from));
    assert_eq!(fail_use(&mut net), [said("")]);
    let mut net = field(around(nan()), |net| {
        net.step_deep().map(drop).map_err(NetError::from)
    });
    let wheel = first(&mut net, "Field", |held| id_in(held, "Inside"));
    assert_eq!(fail_use(&mut net), [said(&format!(" inside <{wheel}>"))]);
}

// ----- message_naming -------------------------------------------------------------

fn closed(place: Option<&str>, why: ClosedRefusal) -> NetError {
    NetError::ClosedNet {
        net: "NetId(7)".into(),
        place: place.map(str::to_owned),
        act: "put a token into",
        why,
    }
}

#[test]
fn each_refusal_names_its_nets_as_the_caller_gives_them_and_keeps_every_other_word() {
    let around = || ClosedRefusal::Around {
        net: "Berth".into(),
    };
    let net = Some(("the net with nested_id 7", "the net with nested_id 7"));
    let berth = Some(("a net that is not loaded", "that net"));
    for (error, named) in [
        (
            closed(Some("Ledger"), ClosedRefusal::NotAPort),
            "cannot put a token into \"Ledger\" from outside the net with nested_id 7, which is \
             closed: from outside it, tokens are written only at its ports, and \"Ledger\" is not \
             one. Mark the place as a port, start the net with the token in its definition, or \
             declare the net open",
        ),
        (
            closed(Some("Inbox"), ClosedRefusal::Undeclared),
            "cannot put a token into \"Inbox\" of the net with nested_id 7 from a body: the place \
             is a port, but the edge that hands the body the net does not name it in its \
             reaching. Name it there, .reaching([\"Inbox\"]), beside any port the edge names \
             already",
        ),
        (
            closed(Some("Inbox"), ClosedRefusal::Deeper),
            "cannot put a token into \"Inbox\" of the net with nested_id 7 from a body: the net \
             is inside the net the body holds, and an edge's reaching names ports of the net it \
             hands over, not of the nets inside it. Put the token at a port of the net the body \
             holds, and let a transition of that net carry it further in",
        ),
        (
            closed(Some("Inbox"), around()),
            "cannot put a token into \"Inbox\" of the net with nested_id 7: the net is inside a \
             net that is not loaded, which is closed, so from outside that net nothing inside it \
             is written. Put the token at a port of that net and let one of its transitions \
             carry it in, or declare that net open",
        ),
        (
            NetError::ClosedNet {
                net: "NetId(7)".into(),
                place: None,
                act: "import a marking into",
                why: around(),
            },
            "cannot import a marking into the net with nested_id 7: the net is inside a net that \
             is not loaded, which is closed, and an import replaces the tokens of every place, so \
             from outside that net it is not done. Import a marking into that net as a whole, \
             which loads the nets inside it, or declare that net open",
        ),
        (
            NetError::HeldByBody {
                net: "NetId(7)".into(),
                act: "set a parameter of",
            },
            "cannot set a parameter of the net with nested_id 7 from a body of the net around \
             it: the parameters, switches, tie-break, stepping rules, selector and controls of a \
             net a body holds, and firing its transitions by name, are for the program, its \
             drivers and the runner. Do it from the program, or give the net a transition of its \
             own that does it",
        ),
    ] {
        assert_eq!(error.message_naming(net, berth), named);
        assert_eq!(error.message_naming(None, None), error.to_string());
    }
    // A net not given keeps the error's own name.
    assert_eq!(
        closed(Some("Inbox"), around()).message_naming(None, berth),
        "cannot put a token into \"Inbox\" of net \"NetId(7)\": the net is inside a net that is \
         not loaded, which is closed, so from outside that net nothing inside it is written. Put \
         the token at a port of that net and let one of its transitions carry it in, or declare \
         that net open"
    );
    let other = NetError::NoSuchParam { type_name: "Speed" };
    assert_eq!(other.message_naming(net, berth), other.to_string());
}

// ----- SelectionFailed -----------------------------------------------------------

/// A wheel whose `Turn` has a priority of NaN.
fn wheel() -> Net {
    let mut b = NetBuilder::new();
    let spokes = b.place::<u32>("Spokes");
    b.seed(spokes, [1]);
    b.transition("Turn", (TakeEdge(spokes),), (), |_: u32| ())
        .priority(|_| f64::NAN);
    b.build().expect("a wheel")
}

/// A net holding `inner` in a place of nets, `Wheels`.
fn holding(inner: Net) -> Net {
    let mut b = NetBuilder::new();
    let wheels = b.place_nested::<Net>("Wheels");
    b.seed(wheels, [inner]);
    b.build().expect("a net of nets")
}

#[test]
fn a_choice_inside_says_the_nested_id_of_the_net_that_chose_and_words_itself_with_its_name() {
    let mut cart = holding(holding(wheel()));
    let axle = id_in(&mut cart, "Wheels");
    let rim = first(&mut cart, "Wheels", |axle| id_in(axle, "Wheels"));
    let failed = cart.step_deep().expect_err("NaN");
    let failed = failed.selection().expect("a choice that could not be made");
    assert_eq!(
        failed.nested_id(),
        Some(rim),
        "the net that chose, not {axle}"
    );
    assert_eq!(failed.path.len(), 2);
    assert_eq!(
        failed.message_naming("the net with nested_id 9"),
        "the priority of transition \"Turn\" inside the net with nested_id 9 is NaN, which ranks \
         neither above nor below any other, so no transition can be chosen by it. Give it a \
         number; infinity ranks as itself"
    );

    let mut own = wheel();
    let failed = own.step().expect_err("NaN");
    let failed = failed.selection().expect("a choice that could not be made");
    assert!(failed.nested_id().is_none() && failed.path.is_empty());
    assert!(failed.to_string().contains("\"Turn\" (TransitionId(0))"));
    assert!(
        failed
            .message_naming("unused")
            .starts_with("the priority of transition \"Turn\" is NaN"),
        "no net named for the net's own choice"
    );
}

#[test]
fn a_selector_s_answer_not_offered_names_transitions_by_name_alone() {
    let mut b = NetBuilder::new();
    let spokes = b.place::<u32>("Spokes");
    b.seed(spokes, [1]);
    b.transition("Turn", (TakeEdge(spokes),), (), |_: u32| ());
    b.transition("Brake", (TakeEdge(spokes),), (), |_: u32| ())
        .guard(|_| false);
    let mut inner = b.build().expect("a wheel");
    let brake = inner.transition_named("Brake").expect("Brake");
    inner.set_selector(move |_, _| Some(brake));
    let mut cart = holding(inner);
    let failed = cart.step_deep().expect_err("not offered");
    let failed = failed.selection().expect("a choice that could not be made");
    assert!(matches!(failed.why, SelectionFault::NotOffered { .. }));
    assert_eq!(
        failed.message_naming("the front wheel"),
        "the selector inside the front wheel chose transition \"Brake\", which is not fireable \
         now; it was offered the fireable transitions [\"Turn\"], and answers with one of them, \
         or None to fire nothing"
    );
}

// ----- names alone, without the ids `Display` writes beside them ---------------------

/// A wheel whose selector chooses `chosen` of its `Turn` and `Brake`,
/// `Brake` never fireable.
fn chooser(chosen: impl Fn(&Net) -> petritype::TransitionId + Send + Sync + 'static) -> Net {
    let mut b = NetBuilder::new();
    let spokes = b.place::<u32>("Spokes");
    b.seed(spokes, [1]);
    b.transition("Turn", (TakeEdge(spokes),), (), |_: u32| ());
    b.transition("Brake", (TakeEdge(spokes),), (), |_: u32| ())
        .guard(|_| false);
    let mut net = b.build().expect("a wheel");
    net.set_selector(move |net, _| Some(chosen(net)));
    net
}

#[test]
fn the_net_s_own_choice_names_each_transition_alone_and_keeps_its_display() {
    let failure = |mut net: Net| {
        net.step()
            .expect_err("no choice")
            .selection()
            .cloned()
            .expect("a choice that could not be made")
    };
    let offered = "it was offered the fireable transitions [\"Turn\"], and answers with one of \
                   them, or None to fire nothing";
    let brake = chooser(|net| net.transition_named("Brake").expect("Brake"));
    let nowhere = chooser(|_| "9".parse().expect("an id"));
    for (failed, display, alone) in [
        (
            failure(wheel()),
            "the priority of transition \"Turn\" (TransitionId(0)) is NaN, which ranks neither \
             above nor below any other, so no transition can be chosen by it. Give it a number; \
             infinity ranks as itself"
                .to_owned(),
            "the priority of transition \"Turn\" is NaN, which ranks neither above nor below any \
             other, so no transition can be chosen by it. Give it a number; infinity ranks as \
             itself"
                .to_owned(),
        ),
        (
            failure(brake),
            "the selector chose transition \"Brake\" (TransitionId(1)), which is not fireable \
             now; it was offered the fireable transitions [\"Turn\" (TransitionId(0))], and \
             answers with one of them, or None to fire nothing"
                .to_owned(),
            format!(
                "the selector chose transition \"Brake\", which is not fireable now; {offered}"
            ),
        ),
        (
            failure(nowhere),
            "the selector chose TransitionId(9), which this net does not have; it was offered \
             the fireable transitions [\"Turn\" (TransitionId(0))], and answers with one of \
             them, or None to fire nothing"
                .to_owned(),
            // A transition the net does not have has no name to go by.
            format!("the selector chose TransitionId(9), which this net does not have; {offered}"),
        ),
    ] {
        assert_eq!(failed.to_string(), display);
        assert_eq!(failed.message_naming("no net: the net's own choice"), alone);
    }
}

#[cfg(feature = "serde")]
#[test]
fn an_error_of_the_json_route_names_its_place_alone_and_keeps_its_display() {
    use petritype::{CommandError, JsonCommand, PlaceId};
    use serde_json::json;

    let mut b = NetBuilder::new();
    let inbox = b.place::<String>("Inbox");
    b.serializable(inbox);
    b.place::<String>("Notes");
    b.open();
    let mut net = b.build().expect("a net");
    let mut extend = |place: &str, token: serde_json::Value| {
        net.apply_json(JsonCommand::Extend {
            place: place.into(),
            tokens: vec![token],
        })
        .unwrap_err()
    };
    let place = |n: u32| -> PlaceId { serde_json::from_value(json!(n)).expect("a place id") };
    let parse = || serde_json::from_str::<u32>("\"seven\"").unwrap_err();
    let subnet = CommandError::CannotLoadSubnet {
        place: place(4),
        name: "Branch".into(),
        source: Box::new(CommandError::NoSuchPlaceName {
            name: "Shelf".into(),
        }),
    };
    let encode = CommandError::CannotEncodeToken {
        place: place(2),
        name: "Tally".into(),
        source: parse(),
    };
    for (error, display, alone) in [
        (
            extend("Notes", json!("x")),
            "place \"Notes\" (PlaceId(1)) is not marked serializable",
            "place \"Notes\" is not marked serializable",
        ),
        (
            extend("Inbox", json!(7)),
            "place \"Inbox\" (PlaceId(0)): token does not parse as alloc::string::String: \
             invalid type: integer `7`, expected a string",
            "place \"Inbox\": token does not parse as alloc::string::String: invalid type: \
             integer `7`, expected a string",
        ),
        (
            subnet,
            "place \"Branch\" (PlaceId(4)): the saved subnet does not load: no place named \
             \"Shelf\"",
            "place \"Branch\": the saved subnet does not load: no place named \"Shelf\"",
        ),
        (
            encode,
            "place \"Tally\" (PlaceId(2)): a token cannot be serialised: invalid type: string \
             \"seven\", expected u32 at line 1 column 7",
            "place \"Tally\": a token cannot be serialised: invalid type: string \"seven\", \
             expected u32 at line 1 column 7",
        ),
    ] {
        assert_eq!(error.to_string(), display);
        assert_eq!(error.message_naming(None, None), alone);
    }
    // A refusal on the JSON route words its nets as `NetError` does.
    let refused = CommandError::Net(closed(Some("Ledger"), ClosedRefusal::NotAPort));
    let net = Some(("the net with nested_id 7", "the net with nested_id 7"));
    assert_eq!(
        refused.message_naming(net, None),
        closed(Some("Ledger"), ClosedRefusal::NotAPort).message_naming(net, None)
    );
}

#[test]
fn a_driver_s_error_a_body_returns_says_the_failure_it_quotes_in_the_same_words() {
    let refused = field(post(false), |net| put(net, "Ledger"));
    let mut net = field_with(around(refused), |net| {
        drivers::run(net, Mode::Sequential, Limits::default(), OnFailure::Stop).map(drop)
    });
    let (inside, post) = first(&mut net, "Field", |held| {
        first(held, "Inside", |inner| (inner.id(), id_in(inner, "Field")))
    });
    let refused = not_a_port(&known(post));
    assert_eq!(
        fail_use(&mut net),
        [
            refused.clone(),
            format!(
                "the run stopped on a failed firing: transition \"Use\" inside <{inside}> \
                 failed: {refused}"
            )
        ]
    );
}

/// A net a body builds: `Yard`, a subnet place whose subnet's `Turn` is in
/// flight, launched and never landed, and an import into the net refused
/// for it.
#[cfg(feature = "serde")]
fn import_into_a_net_in_flight() -> Result<(), petritype::CommandError> {
    let mut yard = NetBuilder::new();
    let spokes = yard.place::<u32>("Spokes");
    yard.seed(spokes, [1]);
    yard.transition("Turn", (TakeEdge(spokes),), (), |_: u32| ());
    yard.open();
    let mut b = NetBuilder::new();
    b.subnet_place("Yard", yard.build().expect("a yard"));
    b.open();
    let mut built = b.build().expect("a net");
    let place = built.place_named("Yard").expect("Yard");
    built
        .subnet_scope(place, |yard| {
            let turn = yard.transition_named("Turn").expect("Turn");
            yard.launch(turn).map(drop)
        })
        .and_then(|launched| launched)
        .expect("launched, and left in flight");
    // Refused before the marking is read.
    built.import_marking(&petritype::Marking::new())
}

#[cfg(feature = "serde")]
#[test]
fn a_firing_in_flight_in_a_subnet_names_the_subnet_by_where_it_is_not_by_its_place_id() {
    let refused = import_into_a_net_in_flight().expect_err("in flight");
    assert_eq!(
        refused.to_string(),
        "transition \"Turn\" (TransitionId(0)) inside PlaceId(0) is in flight",
        "the error's own words"
    );
    let mut net = field_with(post(false), |_| import_into_a_net_in_flight());
    assert_eq!(
        fail_use(&mut net),
        ["transition \"Turn\" inside <?> is in flight"]
    );
}
