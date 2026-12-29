//! What a failed firing's error says, in its caller's words:
//! `Net::drain_events_naming` writes each `Failed`, lifted or
//! not, with every place and transition named by its name alone and every
//! net as the caller writes it, given what the failure knew of the net
//! (`NetMention`): the nets a refusal names by id when the firing held
//! them, the net a failure or a choice a transition function passed on was
//! in, and none for a net the function built. What it is written from lies
//! beside the event, never in it. `NetError::message_naming` and
//! `CommandError::message_naming` word an error with the caller's names for
//! its nets, and `SelectionFailed` says the nested id of the net that
//! chose, and words itself the same way.

use petritype::{
    EncapsulatedRefusal, Event, Guard, Lent, Net, NetBuilder, NetError, NetId, NetMention, Offered,
    PassOn, Placement, PlacementFunction, Priority, SelectionFailed, SelectionFault, Selector,
    Stepping, TakeArc, TransitionId,
};

use crate::support;
use support::Waiting;

/// An encapsulated post: `Inbox`, its port, and `Ledger`. Exposed when `exposed` is.
fn post(exposed: bool) -> Net {
    let mut b = NetBuilder::new();
    let inbox = b.place::<String>("Inbox");
    b.place::<String>("Ledger");
    b.port(inbox);
    if exposed {
        b.exposed();
    }
    b.build().expect("a post")
}

/// `f` with the first net of the first token of `place` of `net`.
fn first<R>(net: &mut Net, place: &str, f: impl FnOnce(&mut Net) -> R) -> R {
    let place = net.place_named(place).expect("the place");
    let (token, _) = net.tokens(place).next().expect("a token");
    net.nested_scope(place, token, |nets| f(&mut *nets[0].1))
        .expect("a place of nets")
}

/// What a transition function does with the net it is lent.
type Act = fn(&Lent<Net>) -> Result<(), NetError>;

/// The words of a refusal, given how it writes the net it names.
type Words<'a> = &'a dyn Fn(&str) -> String;

/// An exposed net whose `Use` lends its transition function `held` through
/// a take arc that reaches no place, and whose function does `act` with
/// it and passes it on.
fn field(held: Net, act: Act) -> Net {
    field_with(held, act)
}

/// [`field`], for a transition function with an error of its own type.
fn field_with<E: std::error::Error + Send + Sync + 'static>(
    held: Net,
    act: fn(&Lent<Net>) -> Result<(), E>,
) -> Net {
    field_reaching(held, Vec::new(), act)
}

/// [`field_with`], its take arc reaching `reach`.
fn field_reaching<E: std::error::Error + Send + Sync + 'static>(
    held: Net,
    reach: Vec<petritype::Reach>,
    act: fn(&Lent<Net>) -> Result<(), E>,
) -> Net {
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    let field = b.place_nested::<Net>("Field");
    b.seed(orders, [1]);
    b.seed(field, [held]);
    b.stepping(field, Stepping::Passive);
    b.exposed();
    b.transition(
        "Use",
        (
            TakeArc::new(orders).named("orders"),
            TakeArc::new(field).reaching(reach).named("field"),
        ),
        (field.named("field").passing_on("field"),),
        move |_: Lent<u32>, net: Lent<Net>| -> Result<(PassOn<Net>,), E> {
            act(&net)?;
            Ok((net.pass_on(),))
        },
    );
    b.build().expect("a field")
}

/// Puts a token into `place` of the net a transition function is lent, as
/// its firing lands.
fn put(net: &Lent<Net>, place: &str) -> Result<(), NetError> {
    let place = net.place_ref::<String>(place).expect("the place");
    net.net().put(place, "x".to_owned())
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
    net.fire_and_wait(use_).expect_err("Use fails");
    failures(net)
}

/// The choice a net could not make, as the error of the call that asked.
fn selection<T: std::fmt::Debug>(asked: Result<T, NetError>) -> SelectionFailed {
    match asked {
        Err(NetError::SelectionFailed(failed)) => failed,
        other => panic!("a choice that could not be made, not {other:?}"),
    }
}

/// A net written by [`mark`] as the error names it, with its id.
fn known(id: NetId) -> String {
    format!("<{id} NetId({id})>")
}

/// What follows of a put at `Ledger` of `net`, a place no arc's reach names.
fn not_reached(net: &str) -> String {
    format!(
        "; also, the arc that hands the transition function {net} does not name place \"Ledger\" \
         in its reaching, and a transition function changes only the places its arc reaches. \
         Name it there, .reaching([\"Ledger\"]), beside any place the arc names already"
    )
}

#[test]
fn a_refusal_names_the_nets_the_firing_held_by_id() {
    let not_a_port = |net: &str| {
        format!(
            "cannot put a token into \"Ledger\" from outside {net}, which is encapsulated: from outside \
             it, tokens are written only at its ports, and \"Ledger\" is not one. Mark the place \
             as a port, start the net with the token in its definition, or declare the net \
             exposed{}",
            not_reached(net)
        )
    };
    let undeclared = |net: &str| {
        format!(
            "cannot put a token into \"Inbox\" of {net} from a transition function: the arc that \
             hands the function the net does not name the place in its reaching. Name it there, \
             .reaching([\"Inbox\"]), beside any place the arc names already"
        )
    };
    let cases: [(Net, Act, Words<'_>); 2] = [
        (post(false), |net| put(net, "Ledger"), &not_a_port),
        (post(false), |net| put(net, "Inbox"), &undeclared),
    ];
    for (held, act, said) in cases {
        let mut net = field(held, act);
        net.record_events(true);
        let named = id_in(&mut net, "Field");
        assert_eq!(fail_use(&mut net), [said(&known(named))]);
    }
}

#[test]
fn a_net_the_transition_function_built_is_known_by_its_name_alone() {
    let mut net = field(post(false), |_| {
        let mut built = post(false);
        let ledger = built.place_ref::<String>("Ledger").expect("the place");
        built.try_put(ledger, "x".to_owned()).map(drop)
    });
    net.record_events(true);
    let texts = fail_use(&mut net);
    assert_eq!(texts.len(), 1);
    assert!(
        texts[0].starts_with("cannot put a token into \"Ledger\" from outside <? NetId("),
        "{texts:?}"
    );
}

#[test]
fn an_error_of_the_transition_function_s_own_keeps_its_words_and_names_no_net() {
    #[derive(Debug)]
    struct Jammed;
    impl std::fmt::Display for Jammed {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("jammed: \"Ledger\" (PlaceId(1))")
        }
    }
    impl std::error::Error for Jammed {}
    let mut net = field_with(post(false), |_| Err(Jammed));
    net.record_events(true);
    let use_ = net.transition_named("Use").expect("Use");
    net.fire_and_wait(use_).expect_err("jammed");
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
    let yard = b.subnet_place("Yard", refused());
    // Each failure leaves its order where it was, so the two nets take turns
    // for each to fail once.
    b.stepping(depots, Stepping::TakeTurns);
    b.stepping(yard, Stepping::TakeTurns);
    b.exposed();
    let mut outer = b.build().expect("an outer net");
    outer.record_events(true);
    let token_s = first(&mut outer, "Depots", |depot| id_in(depot, "Field"));
    let yard = outer.place_named("Yard").expect("Yard");
    let subnet_s = outer
        .subnet_scope(yard, |depot| id_in(depot, "Field"))
        .expect("a subnet");
    for _ in 0..2 {
        outer
            .fire_choice_and_wait()
            .expect_err("a firing inside fails");
    }
    let mut texts = failures(&mut outer);
    texts.sort();
    let mut expected = [token_s, subnet_s].map(|id| {
        format!(
            "cannot put a token into \"Ledger\" from outside {}, which is encapsulated: from outside \
             it, tokens are written only at its ports, and \"Ledger\" is not one. Mark the place \
             as a port, start the net with the token in its definition, or declare the net \
             exposed{}",
            known(id),
            not_reached(&known(id))
        )
    });
    expected.sort();
    assert_eq!(texts, expected);
}

#[test]
fn a_plain_drain_drops_what_its_failures_said_with_the_events() {
    let mut net = field(post(false), |net| put(net, "Ledger"));
    net.record_events(true);
    let use_ = net.transition_named("Use").expect("Use");
    net.fire_and_wait(use_).expect_err("refused");
    assert!(net.drain_events().count() > 0);
    let orders = net.place_ref::<u32>("Orders").expect("Orders");
    net.put(orders, 2);
    net.drain_events().for_each(drop);
    net.fire_and_wait(use_).expect_err("refused again");
    let held = id_in(&mut net, "Field");
    let texts = failures(&mut net);
    assert_eq!(texts.len(), 1);
    assert!(texts[0].contains(&known(held)), "{texts:?}");
}

#[cfg(feature = "serde")]
#[test]
fn a_failure_s_event_carries_nothing_more_when_written_out() {
    let mut net = field(post(false), |net| put(net, "Ledger"));
    net.record_events(true);
    let use_ = net.transition_named("Use").expect("Use");
    net.fire_and_wait(use_).expect_err("refused");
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
        ["error", "event", "firing", "kind", "put_back", "transition"]
    );
}

// ----- an error a transition function returns, and a failure it passes on ------------

#[test]
fn a_library_error_a_transition_function_returns_names_each_place_and_transition_alone() {
    fn ledger() -> Net {
        let mut b = NetBuilder::new();
        let ledger = b.place::<String>("Ledger");
        let spokes = b.place::<u32>("Spokes");
        b.transition(
            "Turn",
            (TakeArc::new(spokes).named("spokes"),),
            (),
            |_: Lent<u32>| (),
        );
        b.exposed();
        let _ = ledger;
        b.build().expect("a ledger")
    }
    let cases: [(Net, Act, &str); 3] = [
        (
            ledger(),
            |net| {
                let ledger = net.place_ref::<String>("Ledger").expect("Ledger");
                let gone = "99".parse().expect("an id");
                net.net().remove(ledger, gone).map(drop)
            },
            // A token has no name, and goes by its number.
            "place \"Ledger\" holds no token 99",
        ),
        (
            ledger(),
            |_| {
                // A scope on a subnet place is opened on a net the
                // transition function has to itself: one it built.
                let mut built = ledger();
                let ledger = built.place_named("Ledger").expect("Ledger");
                built.subnet_scope(ledger, |_| ())
            },
            "place \"Ledger\" holds no subnet",
        ),
        (
            ledger(),
            |_| {
                let mut built = NetBuilder::new();
                let spokes = built.place::<u32>("Spokes");
                built.transition(
                    "Turn",
                    (TakeArc::new(spokes).named("spokes"),),
                    (),
                    |_: Lent<u32>| (),
                );
                let mut built = built.build().expect("a net");
                let turn = built.transition_named("Turn").expect("Turn");
                built.fire_and_wait(turn)
            },
            "transition \"Turn\" is not enabled: no binding",
        ),
    ];
    for (held, act, said) in cases {
        // The arc names the place the first transition function removes
        // from, and states a removal there.
        let reach = vec![petritype::Reach::new("Ledger").removes_at_most_any()];
        let mut net = field_reaching(held, reach, act);
        net.record_events(true);
        assert_eq!(fail_use(&mut net), [said]);
    }

    // The engine's own refusal of what a transition function made.
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let uploads = b.place::<u32>("Uploads");
    let elsewhere = b.place::<u32>("Elsewhere").named("elsewhere").arc_ref();
    b.seed(inbox, [1]);
    b.transition(
        "Weigh",
        (TakeArc::new(inbox).named("inbox"),),
        (uploads.named("uploads"),),
        (|n: Lent<u32>| n.pass_on()).placement_function("astray", move |n: PassOn<u32>| {
            Placement::new().along(&elsewhere, n)
        }),
    );
    let mut net = b.build().expect("a net");
    net.record_events(true);
    net.step_one().expect_err("not an output arc");
    assert_eq!(
        failures(&mut net),
        [
            "transition \"Weigh\": pair 0 of its placement names \"elsewhere\" into place \
             \"Elsewhere\", which is not an output arc of the transition; its output arcs are \
             \"uploads\"; also, output arc \"uploads\" of transition \"Weigh\" carries exactly 1 token, and the \
             firing produced 0: declare the number it produces on the arc, a count, as_many_as, or \
             a range from at_least to at_most, at_most_any or at_most_as_many_as"
        ]
    );
}

#[cfg(feature = "serde")]
#[test]
fn an_error_of_the_json_route_a_transition_function_returns_names_its_place_alone() {
    fn ledger() -> Net {
        let mut b = NetBuilder::new();
        let ledger = b.place::<String>("Ledger");
        b.serializable(ledger);
        b.exposed();
        b.build().expect("a ledger")
    }
    // The JSON route writes a net the transition function has to itself:
    // one it built.
    let mut net = field_with(ledger(), |_| {
        ledger()
            .apply_json(petritype::JsonCommand::Extend {
                place: "Ledger".into(),
                tokens: vec![7.into()],
            })
            .map(drop)
    });
    net.record_events(true);
    assert_eq!(
        fail_use(&mut net),
        [
            "place \"Ledger\": token does not parse as alloc::string::String: invalid type: \
          integer `7`, expected a string"
        ]
    );
}

// ----- message_naming -------------------------------------------------------------

fn encapsulated(place: Option<&str>, why: EncapsulatedRefusal) -> NetError {
    NetError::EncapsulatedNet {
        net: "NetId(7)".into(),
        place: place.map(str::to_owned),
        act: "put a token into",
        why,
        also: Box::default(),
    }
}

#[test]
fn each_refusal_names_its_nets_as_the_caller_gives_them_and_keeps_every_other_word() {
    let around = || EncapsulatedRefusal::Around {
        net: "Berth".into(),
    };
    let net = Some(("the net with nested_id 7", "the net with nested_id 7"));
    let berth = Some(("a net that is not loaded", "that net"));
    for (error, named) in [
        (
            encapsulated(Some("Ledger"), EncapsulatedRefusal::NotAPort),
            "cannot put a token into \"Ledger\" from outside the net with nested_id 7, which is \
             encapsulated: from outside it, tokens are written only at its ports, and \"Ledger\" is not \
             one. Mark the place as a port, start the net with the token in its definition, or \
             declare the net exposed",
        ),
        (
            encapsulated(Some("Inbox"), EncapsulatedRefusal::Undeclared),
            "cannot put a token into \"Inbox\" of the net with nested_id 7 from a transition \
             function: the arc that hands the function the net does not name the place in its \
             reaching. Name it there, .reaching([\"Inbox\"]), beside any place the arc names \
             already",
        ),
        (
            encapsulated(Some("Inbox"), EncapsulatedRefusal::Deeper),
            "cannot put a token into \"Inbox\" of the net with nested_id 7 from a transition \
             function: the net is inside the net the function holds, and an arc's reaching names \
             ports of the net it hands over, not of the nets inside it. Put the token at a port of \
             the net the function holds, and let a transition of that net carry it further in",
        ),
        (
            encapsulated(Some("Inbox"), around()),
            "cannot put a token into \"Inbox\" of the net with nested_id 7: the net is inside a \
             net that is not loaded, which is encapsulated, so from outside that net nothing inside it \
             is written. Put the token at a port of that net and let one of its transitions \
             carry it in, or declare that net exposed",
        ),
        (
            NetError::EncapsulatedNet {
                net: "NetId(7)".into(),
                place: None,
                act: "import a marking into",
                why: around(),
                also: Box::default(),
            },
            "cannot import a marking into the net with nested_id 7: the net is inside a net that \
             is not loaded, which is encapsulated, and an import replaces the tokens of every place, so \
             from outside that net it is not done. Import a marking into that net as a whole, \
             which loads the nets inside it, or declare that net exposed",
        ),
    ] {
        assert_eq!(error.message_naming(net, berth), named);
        assert_eq!(error.message_naming(None, None), error.to_string());
    }
    // A net not given keeps the error's own name.
    assert_eq!(
        encapsulated(Some("Inbox"), around()).message_naming(None, berth),
        "cannot put a token into \"Inbox\" of net \"NetId(7)\": the net is inside a net that is \
         not loaded, which is encapsulated, so from outside that net nothing inside it is written. Put \
         the token at a port of that net and let one of its transitions carry it in, or declare \
         that net exposed"
    );
    let other = NetError::NoSuchParam {
        name: "speed".into(),
    };
    assert_eq!(other.message_naming(net, berth), other.to_string());
}

// ----- SelectionFailed -----------------------------------------------------------

/// A wheel whose `Turn` has a priority of NaN.
fn wheel() -> Net {
    let mut b = NetBuilder::new();
    let spokes = b.place::<u32>("Spokes");
    b.seed(spokes, [1]);
    b.transition(
        "Turn",
        (TakeArc::new(spokes).named("spokes"),),
        (),
        |_: Lent<u32>| (),
    )
    .priority(Priority::function("nan", ("spokes",), |_: &u32| f64::NAN));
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
    let failed = selection(cart.fire(None));
    assert_eq!(
        failed.nested_id(),
        Some(rim),
        "the net that chose, not {axle}"
    );
    assert_eq!(failed.path.len(), 2);
    assert_eq!(
        failed.message_naming("the net with nested_id 9"),
        "the priority of transition \"Turn\" inside the net with nested_id 9 is NaN, which ranks \
         neither above nor below any other, so no transition can be chosen by it. A priority is \
         a finite number"
    );

    let mut own = wheel();
    let failed = selection(own.fire(None));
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
    b.transition(
        "Turn",
        (TakeArc::new(spokes).named("spokes"),),
        (),
        |_: Lent<u32>| (),
    );
    let brake = b
        .transition(
            "Brake",
            (TakeArc::new(spokes).named("spokes"),),
            (),
            |_: Lent<u32>| (),
        )
        .guard(Guard::function("never", ("spokes",), |_: &u32| false))
        .id();
    b.selector(Selector::function("brake", (), move |_: &[Offered]| {
        Some(brake)
    }));
    let inner = b.build().expect("a wheel");
    let mut cart = holding(inner);
    let failed = selection(cart.fire(None));
    assert!(matches!(failed.why, SelectionFault::NotOffered { .. }));
    assert_eq!(
        failed.message_naming("the front wheel"),
        "the selector inside the front wheel chose transition \"Brake\"; it was offered the \
         firable transitions [\"Turn\"], and answers with one of them"
    );
}

// ----- names alone, without the ids `Display` writes beside them ---------------------

/// A wheel whose selector answers what `chosen` makes of the id of
/// `Brake`, of its `Turn` and `Brake`, `Brake` never enabled.
fn chooser(chosen: impl FnOnce(TransitionId) -> Option<TransitionId>) -> Net {
    let mut b = NetBuilder::new();
    let spokes = b.place::<u32>("Spokes");
    b.seed(spokes, [1]);
    b.transition(
        "Turn",
        (TakeArc::new(spokes).named("spokes"),),
        (),
        |_: Lent<u32>| (),
    );
    let brake = b
        .transition(
            "Brake",
            (TakeArc::new(spokes).named("spokes"),),
            (),
            |_: Lent<u32>| (),
        )
        .guard(Guard::function("never", ("spokes",), |_: &u32| false))
        .id();
    let chosen = chosen(brake);
    b.selector(Selector::function("chooser", (), move |_: &[Offered]| {
        chosen
    }));
    b.build().expect("a wheel")
}

#[test]
fn the_net_s_own_choice_names_each_transition_alone_and_keeps_its_display() {
    let failure = |mut net: Net| selection(net.fire(None));
    let offered = "it was offered the firable transitions [\"Turn\"], and answers with one of \
                   them";
    let brake = chooser(Some);
    let nowhere = chooser(|_| Some("9".parse().expect("an id")));
    let declining = chooser(|_| None);
    for (failed, display, alone) in [
        (
            failure(wheel()),
            "the priority of transition \"Turn\" (TransitionId(0)) is NaN, which ranks neither \
             above nor below any other, so no transition can be chosen by it. A priority is a \
             finite number"
                .to_owned(),
            "the priority of transition \"Turn\" is NaN, which ranks neither above nor below any \
             other, so no transition can be chosen by it. A priority is a finite number"
                .to_owned(),
        ),
        (
            failure(brake),
            "the selector chose transition \"Brake\" (TransitionId(1)); it was offered the \
             firable transitions [\"Turn\" (TransitionId(0))], and answers with one of them"
                .to_owned(),
            format!("the selector chose transition \"Brake\"; {offered}"),
        ),
        (
            failure(nowhere),
            "the selector chose TransitionId(9), which this net does not have; it was offered \
             the firable transitions [\"Turn\" (TransitionId(0))], and answers with one of \
             them"
                .to_owned(),
            // A transition the net does not have has no name to go by,
            // and its id is not told.
            format!("the selector chose a transition this net does not have; {offered}"),
        ),
        (
            failure(declining),
            "the selector chose nothing; it was offered the firable transitions [\"Turn\" \
             (TransitionId(0))], and answers with one of them"
                .to_owned(),
            format!("the selector chose nothing; {offered}"),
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
    b.exposed();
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
    let subnet = CommandError::Net(NetError::CannotLoadSubnet {
        place: place(4),
        name: "Branch".into(),
        source: Box::new(CommandError::Net(NetError::UnknownPlace {
            name: "Shelf".into(),
            also: Box::default(),
        })),
        also: Box::default(),
    });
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
            "in subnet place \"Branch\" (PlaceId(4)): no place named \"Shelf\"",
            "in subnet place \"Branch\": no place named \"Shelf\"",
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
    let refused = CommandError::Net(encapsulated(Some("Ledger"), EncapsulatedRefusal::NotAPort));
    let net = Some(("the net with nested_id 7", "the net with nested_id 7"));
    assert_eq!(
        refused.message_naming(net, None),
        encapsulated(Some("Ledger"), EncapsulatedRefusal::NotAPort).message_naming(net, None)
    );
}

/// A net a transition function builds: `Yard`, a subnet place whose
/// subnet's `Turn` is in flight, launched and not landed, as nothing lands
/// it until a call of the subnet's does, and an import into the net refused
/// for it.
#[cfg(feature = "serde")]
fn import_into_a_net_in_flight() -> Result<(), petritype::CommandError> {
    a_net_with_a_subnet_in_flight()
        .0
        .import_marking(&petritype::Marking::new())
}

/// The net of [`import_into_a_net_in_flight`], before the import, and the
/// id of its subnet.
#[cfg(feature = "serde")]
fn a_net_with_a_subnet_in_flight() -> (Net, petritype::NetId) {
    let mut yard = NetBuilder::new();
    let spokes = yard.place::<u32>("Spokes");
    yard.seed(spokes, [1]);
    yard.transition(
        "Turn",
        (TakeArc::new(spokes).named("spokes"),),
        (),
        |_: Lent<u32>| (),
    );
    yard.exposed();
    let mut b = NetBuilder::new();
    b.subnet_place("Yard", yard.build().expect("a yard"));
    b.exposed();
    let mut built = b.build().expect("a net");
    let place = built.place_named("Yard").expect("Yard");
    built
        .subnet_scope(place, |yard| {
            let turn = yard.transition_named("Turn").expect("Turn");
            yard.fire(turn).map(drop)
        })
        .and_then(|launched| launched)
        .expect("launched, and left in flight");
    let subnet = built.subnet(place).expect("Yard").id();
    (built, subnet)
}

#[cfg(feature = "serde")]
#[test]
fn a_firing_in_flight_in_a_subnet_names_the_subnet_by_where_it_is_not_by_its_place_id() {
    let (mut built, yard) = a_net_with_a_subnet_in_flight();
    // Its subnet, which no template built, has no saved form either.
    let refused = built
        .import_marking(&petritype::Marking::new())
        .expect_err("in flight");
    assert_eq!(
        refused.to_string(),
        format!(
            "subnet place \"Yard\" (PlaceId(0)) holds a net built without a template, so it has no \
             saved form to load; also, firing 1 of transition \"Turn\" is in flight in net \
             \"{yard:?}\", the subnet of place \"Yard\", until it lands"
        ),
        "the error's own words"
    );
    // A failed firing's text says the same, the subnet by its id, which
    // is the id of a net the transition function built.
    let mut net = field_with(post(false), |_| import_into_a_net_in_flight());
    net.record_events(true);
    let said = fail_use(&mut net);
    let subnet = said[0]
        .split_once("; also, firing 1 of transition \"Turn\" is in flight in <")
        .and_then(|(_, rest)| rest.strip_suffix(">, the subnet of place \"Yard\", until it lands"))
        .and_then(|net| net.split_once(' '));
    assert!(
        subnet.is_some_and(|(id, name)| name == format!("NetId({id})")),
        "{said:?}"
    );
}
