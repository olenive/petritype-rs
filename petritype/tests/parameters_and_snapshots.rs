//! `Param<T>` inputs, `set_param` and the `SetParam` command, and
//! `Net::snapshot`.
//!
//! Two features that both answer "what can a reader hold?". A **parameter** is
//! a value the net carries for its transitions rather than a token that flows
//! between them (DESIGN §10): declared as an input, handed to the
//! transition function as a clone, replaceable between steps, and
//! deliberately invisible to everything that is about places: arcs, whether
//! a transition is enabled, the marking. A **snapshot** is the net's state,
//! owned and independent (DESIGN §8.2), which is what a renderer on another
//! thread or a test comparing two moments needs.
//!
//! So most of what is tested here is what parameters are *not*: not arcs, not
//! tokens, no part of whether a transition is enabled, never consumed, and never printed.
//! With the `serde` feature, a JSON command sets a parameter marked
//! serialisable by the name its `ParamChanged` event gives.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    ArcKind, BuildError, Command, CommandError, Count, Does, Event, FiringId, InputToken, Lent,
    Net, NetBuilder, NetError, Param, PlaceId, PlaceRef, PlacedToken, ReadArc, TakeArc,
    TransitionId,
};

mod support;
use support::{UNTIMED, Waiting, timeless};

/// A read arc of one token.
const READ: ArcKind = ArcKind {
    does: Does::Read,
    count: Count::One,
};
/// A take arc of one token.
const TAKE: ArcKind = ArcKind {
    does: Does::Take,
    count: Count::One,
};

/// A parameter type with no `Debug`, as a secret would be.
#[derive(Clone, PartialEq)]
struct ApiToken(String);

#[derive(Clone, PartialEq, Debug)]
struct Scale(u32);

#[derive(Clone, PartialEq, Debug)]
struct Cfg(u32);

/// Reads a place back as plain values, oldest first.
fn values<T: Clone + Send + Sync + 'static>(net: &Net, place: PlaceId) -> Vec<T> {
    net.tokens(place)
        .map(|(_, value)| {
            value
                .downcast_ref::<T>()
                .expect("the place holds this type")
                .clone()
        })
        .collect()
}

/// `Urls -> Fetch -> Pages`, where `Fetch` needs an `ApiToken` it is not told
/// about through any place. Both places are ports: urls arrive from outside,
/// and pages are taken out.
fn token_net() -> (Net, PlaceRef<String>, PlaceRef<String>, TransitionId) {
    let mut b = NetBuilder::new();
    let urls = b.place::<String>("Urls");
    let pages = b.place::<String>("Pages");
    b.port(urls);
    b.port(pages);
    b.param("api_token", ApiToken(String::from("first")));
    let fetch = b
        .transition(
            "Fetch",
            (
                TakeArc::new(urls).named("urls"),
                Param::<ApiToken>::named("api_token"),
            ),
            (pages.named("pages"),),
            |url: Lent<String>, token: ApiToken| (format!("{url}/{}", token.0),),
        )
        .id();
    let net = b.build().expect("a well-formed net");
    (net, urls, pages, fetch)
}

// ----- the transition function gets the value -----------------------------

#[test]
fn a_parameter_value_reaches_the_transition_function() {
    let (mut net, urls, pages, fetch) = token_net();
    net.put(urls, String::from("a"));

    assert_eq!(net.step_one().expect("a working function"), Some(fetch));
    assert_eq!(values::<String>(&net, pages.id()), ["a/first"]);
}

#[test]
fn arguments_follow_the_order_of_the_input_tuple() {
    let mut b = NetBuilder::new();
    let numbers = b.place::<u32>("Numbers");
    let out = b.place::<String>("Out");
    b.seed(numbers, [7]);
    b.param("cfg", Cfg(1));
    b.param("scale", Scale(10));
    // A parameter before the arc, another after it: the transition
    // function's parameters are the tuple, in the order it was written.
    b.transition(
        "Mix",
        (
            Param::<Cfg>::named("cfg"),
            TakeArc::new(numbers).named("numbers"),
            Param::<Scale>::named("scale"),
        ),
        (out.named("out"),),
        |cfg: Cfg, n: Lent<u32>, scale: Scale| (format!("{}:{}:{}", cfg.0, n, scale.0),),
    );
    let mut net = b.build().expect("a well-formed net");

    net.step_one().expect("a working function");
    assert_eq!(values::<String>(&net, out.id()), ["1:7:10"]);
}

#[test]
fn a_declared_parameter_with_no_value_is_refused() {
    let mut b = NetBuilder::new();
    let urls = b.place::<String>("Urls");
    let pages = b.place::<String>("Pages");
    // Everything else about the net is fine; only the value is missing.
    b.transition(
        "Fetch",
        (
            TakeArc::new(urls).named("urls"),
            Param::<ApiToken>::named("api_token"),
        ),
        (pages.named("pages"),),
        |url: Lent<String>, token: ApiToken| (format!("{url}/{}", token.0),),
    );

    let error = b.build().expect_err("no value for api_token");
    assert!(
        matches!(
            error,
            BuildError::MissingParam { ref transition, ref name }
                if transition == "Fetch" && name == "api_token"
        ),
        "{error:?}",
    );
}

#[test]
fn a_parameter_asked_for_at_another_type_is_refused() {
    let mut b = NetBuilder::new();
    let urls = b.place::<String>("Urls");
    let pages = b.place::<String>("Pages");
    b.param("api_token", Scale(1));
    b.transition(
        "Fetch",
        (
            TakeArc::new(urls).named("urls"),
            Param::<ApiToken>::named("api_token"),
        ),
        (pages.named("pages"),),
        |url: Lent<String>, token: ApiToken| (format!("{url}/{}", token.0),),
    );

    let error = b.build().expect_err("api_token is a Scale");
    assert!(
        matches!(
            error,
            BuildError::ParamTypeMismatch { ref transition, ref name, asked, has }
                if transition == "Fetch"
                    && name == "api_token"
                    && asked.ends_with("ApiToken")
                    && has.ends_with("Scale")
        ),
        "{error:?}",
    );
}

#[test]
fn two_parameters_given_one_name_are_refused() {
    let mut b = NetBuilder::new();
    b.param("scale", Scale(1));
    b.param("scale", Scale(2));

    let error = b.build().expect_err("one name, two parameters");
    assert!(
        matches!(error, BuildError::DuplicateParamName { ref name } if name == "scale"),
        "{error:?}",
    );
}

#[test]
fn an_input_arc_named_as_a_parameter_is_refused() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.param("scale", Scale(2));
    b.transition(
        "Scale",
        (
            TakeArc::new(inbox).named("scale"),
            Param::<Scale>::named("scale"),
        ),
        (out.named("out"),),
        |n: Lent<u32>, s: Scale| (*n * s.0,),
    );

    let error = b
        .build()
        .expect_err("the arc and the parameter share a name");
    assert!(
        matches!(
            error,
            BuildError::InputNamedAsParam { ref transition, ref name }
                if transition == "Scale" && name == "scale"
        ),
        "{error:?}",
    );
}

#[test]
fn two_parameters_of_one_type_are_found_by_name() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    b.param("low", 2_u32);
    b.param("high", 30_u32);
    b.transition(
        "Span",
        (
            TakeArc::new(inbox).named("inbox"),
            Param::<u32>::named("high"),
            Param::<u32>::named("low"),
        ),
        (out.named("out"),),
        |n: Lent<u32>, high: u32, low: u32| (*n * high + low,),
    );
    let mut net = b.build().expect("two names, one type");

    net.step_one().expect("a working function");
    assert_eq!(values::<u32>(&net, out.id()), [32]);
    assert_eq!(net.param::<u32>("low"), Some(&2));
    assert_eq!(net.param::<u32>("high"), Some(&30));
    assert_eq!(
        net.params().collect::<Vec<_>>(),
        [("low", "u32"), ("high", "u32")],
        "in the order they were given",
    );
}

#[test]
fn a_registered_parameter_no_transition_declares_is_fine() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.param("scale", Scale(3));
    b.transition(
        "Copy",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out").passing_on("inbox"),),
        |n: Lent<u32>| (n.pass_on(),),
    );

    let net = b
        .build()
        .expect("a value nobody asked for is still a value");
    assert_eq!(net.param::<Scale>("scale"), Some(&Scale(3)));
}

// ----- changing and reading -----------------------------------------------

#[test]
fn set_param_replaces_the_value_for_the_next_firing() {
    let (mut net, urls, pages, _) = token_net();
    net.record_events(true);
    net.put(urls, String::from("a"));
    net.step_one().expect("a working function");
    let before = net.state_counter();
    net.drain_events().count();

    net.set_param("api_token", ApiToken(String::from("second")))
        .expect("a parameter of this net");

    assert_eq!(net.state_counter(), before + 1, "one event, one tick");
    let events: Vec<Event> = net.drain_events().collect();
    assert!(
        matches!(
            &events[..],
            [Event::ParamChanged { name }] if name == "api_token"
        ),
        "{events:?}",
    );

    net.put(urls, String::from("b"));
    net.step_one().expect("a working function");
    assert_eq!(values::<String>(&net, pages.id()), ["a/first", "b/second"]);
}

#[test]
fn set_param_of_an_unknown_name_or_another_type_is_refused() {
    let (mut net, _, _, _) = token_net();
    net.record_events(true);

    let error = net
        .set_param("scale", Scale(2))
        .expect_err("no scale parameter");
    assert!(
        matches!(error, NetError::NoSuchParam { ref name } if name == "scale"),
        "{error:?}",
    );
    let error = net
        .set_param("api_token", Scale(2))
        .expect_err("api_token is an ApiToken");
    assert!(
        matches!(
            error,
            NetError::ParamTypeMismatch { ref name, expected, found }
                if name == "api_token" && expected.ends_with("ApiToken") && found.ends_with("Scale")
        ),
        "{error:?}",
    );
    assert_eq!(net.state_counter(), 0, "a refusal changes nothing");
    assert_eq!(net.drain_events().count(), 0);
    assert!(
        net.param::<ApiToken>("api_token")
            .is_some_and(|t| t.0 == "first")
    );
}

#[test]
fn param_reads_the_current_value_and_nothing_else() {
    let (mut net, _, _, _) = token_net();

    assert!(
        net.param::<ApiToken>("api_token")
            .is_some_and(|t| t.0 == "first")
    );
    assert_eq!(
        net.param::<Scale>("scale"),
        None,
        "not a parameter of this net"
    );
    assert_eq!(
        net.param::<Scale>("api_token"),
        None,
        "a parameter of this net, of another type"
    );

    net.set_param("api_token", ApiToken(String::from("second")))
        .expect("registered");
    assert!(
        net.param::<ApiToken>("api_token")
            .is_some_and(|t| t.0 == "second")
    );
}

#[test]
fn two_newtypes_over_one_type_are_two_parameters() {
    #[derive(Clone, PartialEq, Debug)]
    struct GithubToken(String);
    #[derive(Clone, PartialEq, Debug)]
    struct OpenAiToken(String);

    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<String>("Out");
    b.seed(inbox, [1]);
    b.param("github_token", GithubToken(String::from("gh")));
    b.param("open_ai_token", OpenAiToken(String::from("oa")));
    b.transition(
        "Both",
        (
            TakeArc::new(inbox).named("inbox"),
            Param::<GithubToken>::named("github_token"),
            Param::<OpenAiToken>::named("open_ai_token"),
        ),
        (out.named("out"),),
        |_: Lent<u32>, gh: GithubToken, oa: OpenAiToken| (format!("{}+{}", gh.0, oa.0),),
    );
    let mut net = b.build().expect("two parameters");

    net.step_one().expect("a working function");
    assert_eq!(values::<String>(&net, out.id()), ["gh+oa"]);
    assert_eq!(
        net.param::<GithubToken>("github_token"),
        Some(&GithubToken(String::from("gh")))
    );

    net.set_param("github_token", GithubToken(String::from("gh2")))
        .expect("registered");
    assert_eq!(
        net.param::<OpenAiToken>("open_ai_token"),
        Some(&OpenAiToken(String::from("oa"))),
        "the other one is untouched",
    );
}

// ----- not an arc ---------------------------------------------------------

#[test]
fn the_read_api_lists_parameters_apart_from_arcs() {
    let mut b = NetBuilder::new();
    let urls = b.place::<String>("Urls");
    let config = b.place::<u32>("Config");
    let pages = b.place::<String>("Pages");
    b.param("cfg", Cfg(1));
    b.param("scale", Scale(2));
    b.transition(
        "Fetch",
        (
            TakeArc::new(urls).named("urls"),
            Param::<Cfg>::named("cfg"),
            ReadArc::new(config).named("config"),
            Param::<Scale>::named("scale"),
        ),
        (pages.named("pages").passing_on("urls"),),
        |url: Lent<String>, _: Cfg, _: &u32, _: Scale| (url.pass_on(),),
    );
    let net = b.build().expect("a well-formed net");

    let (_, info) = net.transitions().next().expect("one transition");
    assert_eq!(
        info.inputs,
        [(urls.id(), TAKE), (config.id(), READ),],
        "the arcs, in order, and only the arcs",
    );
    assert_eq!(info.params.len(), 2, "the parameters, in order");
    assert!(info.params[0].ends_with("Cfg"));
    assert!(info.params[1].ends_with("Scale"));
    assert_eq!(info.param_names, ["cfg", "scale"]);

    // A parameter is no node and no arc, so a diagram never draws one.
    assert_eq!(net.arcs().count(), 3, "two input arcs and one output arc");
}

#[test]
fn parameters_do_not_affect_whether_a_transition_is_enabled() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.port(inbox);
    b.param("scale", Scale(2));
    let scale = b
        .transition(
            "Scale",
            (
                TakeArc::new(inbox).named("inbox"),
                Param::<Scale>::named("scale"),
            ),
            (out.named("out"),),
            |n: Lent<u32>, s: Scale| (*n * s.0,),
        )
        .id();
    let mut net = b.build().expect("a well-formed net");

    assert!(
        !net.transition_status(scale).unwrap().enabled,
        "the input place is empty"
    );
    net.put(inbox, 1);
    assert!(
        net.transition_status(scale).unwrap().enabled,
        "a parameter never withholds a firing"
    );

    net.switch_off(scale).expect("a transition of this net");
    assert!(
        !net.transition_status(scale).unwrap().enabled,
        "the switch still works"
    );
    net.switch_on(scale).expect("a transition of this net");
    assert!(net.transition_status(scale).unwrap().enabled);

    // And replacing one leaves which transitions are enabled as it was.
    net.set_param("scale", Scale(5)).expect("registered");
    assert!(net.transition_status(scale).unwrap().enabled);
}

/// A read arc lends its token from the firing's share, filled in by argument
/// position, so a parameter standing in front of one must not shift the
/// loan onto the wrong argument.
#[test]
fn a_read_arc_after_a_parameter_still_reads_its_own_token() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let live = b.place::<u32>("Live");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    b.seed(live, [100]);
    b.param("scale", Scale(3));
    let bump = b
        .transition(
            "Bump",
            (
                Param::<Scale>::named("scale"),
                TakeArc::new(inbox).named("inbox"),
                ReadArc::new(live).named("live"),
            ),
            (out.named("out"),),
            |scale: Scale, n: Lent<u32>, live: &u32| (*live + *n * scale.0,),
        )
        .id();
    let mut net = b.build().expect("a well-formed net");
    net.record_events(true);

    let (_, info) = net.transitions().next().expect("one transition");
    assert_eq!(info.params.len(), 1);

    let taken = net.tokens(inbox.id()).next().expect("the input").0;
    net.step_one().expect("a working function");
    let live_token = net.tokens(live.id()).next().expect("the live token").0;
    assert_eq!(net.token::<u32>(live.id(), live_token), Some(&100));
    let token = net.tokens(out.id()).next().expect("the sum").0;
    assert_eq!(net.token::<u32>(out.id(), token), Some(&103));
    assert_eq!(net.count(inbox.id()), 0);

    // The firing is reported with what it took, read and made, each under
    // its arc as counted without the parameter, and the parameter not at all.
    let events: Vec<Event> = timeless(net.drain_events());
    assert_eq!(
        events,
        [
            Event::Launched {
                firing: FiringId::new(1),
                transition: bump,
                launched_at: UNTIMED,
                tokens: Some(vec![
                    InputToken {
                        arc: 0,
                        place: inbox.id(),
                        id: taken,
                        does: Does::Take,
                    },
                    InputToken {
                        arc: 1,
                        place: live.id(),
                        id: live_token,
                        does: Does::Read,
                    },
                ]),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
            },
            Event::Landed {
                firing: FiringId::new(1),
                transition: bump,
                produced: vec![PlacedToken {
                    arc: 0,
                    place: out.id(),
                    id: token,
                }],
                note: None,
            },
        ],
    );
}

#[test]
fn a_transition_whose_only_input_is_a_parameter_is_a_source() {
    let mut b = NetBuilder::new();
    b.assert_no_source_transitions();
    let out = b.place::<u32>("Out");
    b.param("scale", Scale(2));
    b.transition(
        "Spawn",
        (Param::<Scale>::named("scale"),),
        (out.named("out"),),
        |s: Scale| (s.0,),
    );

    let error = b.build().expect_err("a parameter consumes nothing");
    assert!(
        matches!(error, BuildError::SourceTransition { ref transition } if transition == "Spawn"),
        "{error:?}",
    );
}

#[test]
fn a_firing_neither_consumes_nor_reports_a_parameter() {
    let (mut net, urls, pages, fetch) = token_net();
    net.record_events(true);
    net.put(urls, String::from("a"));
    net.drain_events().count();
    let url = net.tokens(urls.id()).next().expect("the url").0;

    net.step_one().expect("a working function");
    let page = net.tokens(pages.id()).next().expect("the page").0;

    let events: Vec<Event> = timeless(net.drain_events());
    assert_eq!(
        events,
        [
            Event::Launched {
                firing: FiringId::new(1),
                transition: fetch,
                launched_at: UNTIMED,
                tokens: Some(vec![InputToken {
                    arc: 0,
                    place: urls.id(),
                    id: url,
                    does: Does::Take,
                }]),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
            },
            Event::Landed {
                firing: FiringId::new(1),
                transition: fetch,
                produced: vec![PlacedToken {
                    arc: 0,
                    place: pages.id(),
                    id: page,
                }],
                note: None,
            },
        ],
        "the url, nothing for the parameter, and no ParamChanged"
    );
}

// ----- in a concurrent run ------------------------------------------------

#[test]
fn a_concurrent_run_hands_every_transition_function_the_value() {
    let seen = Arc::new(AtomicU32::new(0));
    let mut b = NetBuilder::new();
    let left = b.place::<u32>("Left");
    let right = b.place::<u32>("Right");
    let out = b.place::<u32>("Out");
    b.seed(left, [1]);
    b.seed(right, [2]);
    b.param("scale", Scale(10));

    for (name, place) in [("Left scale", left), ("Right scale", right)] {
        let seen = Arc::clone(&seen);
        b.transition(
            name,
            (
                TakeArc::new(place).named("place"),
                Param::<Scale>::named("scale"),
            ),
            (out.named("out"),),
            move |n: Lent<u32>, s: Scale| {
                seen.fetch_add(s.0, Ordering::Relaxed);
                (*n * s.0,)
            },
        );
    }
    let mut net = b.build().expect("a well-formed net");

    let summary =
        drivers::run(&mut net, Mode::Concurrent, Limits::default()).expect("nothing fails");
    assert!(summary.quiesced);
    assert_eq!(summary.counts.landed, 2);
    assert_eq!(
        seen.load(Ordering::Relaxed),
        20,
        "both functions saw Scale(10)"
    );

    let mut produced = values::<u32>(&net, out.id());
    produced.sort();
    assert_eq!(produced, [10, 20]);
}

// ----- the erased command -------------------------------------------------

#[test]
fn a_set_param_command_replaces_the_value() {
    let (mut net, urls, pages, _) = token_net();
    net.record_events(true);

    net.apply(Command::set_param(
        "api_token",
        ApiToken(String::from("second")),
    ))
    .expect("a parameter of this net");
    assert_eq!(net.state_counter(), 1);
    let events: Vec<Event> = net.drain_events().collect();
    assert!(
        matches!(
            &events[..],
            [Event::ParamChanged { name }] if name == "api_token"
        ),
        "{events:?}",
    );

    net.put(urls, String::from("a"));
    net.step_one().expect("a working function");
    assert_eq!(values::<String>(&net, pages.id()), ["a/second"]);
}

#[test]
fn a_set_param_command_of_an_unknown_name_or_another_type_is_refused() {
    let (mut net, _, _, _) = token_net();
    net.record_events(true);

    let error = net
        .apply(Command::set_param("scale", Scale(2)))
        .expect_err("no scale parameter");
    assert!(
        matches!(
            error,
            CommandError::Net(NetError::NoSuchParam { ref name }) if name == "scale"
        ),
        "{error:?}",
    );
    let error = net
        .apply(Command::set_param("api_token", Scale(2)))
        .expect_err("api_token is an ApiToken");
    // Erased: the value's type cannot be named on the way in, only blamed.
    assert!(
        matches!(
            error,
            CommandError::Net(NetError::ParamTypeMismatch { ref name, expected, found })
                if name == "api_token" && expected.ends_with("ApiToken") && found == "<erased>"
        ),
        "{error:?}",
    );
    assert_eq!(net.state_counter(), 0, "a rejected command changes nothing");
    assert_eq!(net.drain_events().count(), 0);
}

#[test]
fn the_debug_of_a_set_param_command_shows_no_value() {
    let command = Command::set_param("api_token", ApiToken(String::from("s3cret")));
    let text = format!("{command:?}");

    assert!(text.starts_with("SetParam"), "{text}");
    assert!(
        !text.contains("s3cret"),
        "a parameter is never printed: {text}"
    );
}

// ----- snapshots ----------------------------------------------------------

#[test]
fn a_snapshot_copies_the_marking_and_then_goes_its_own_way() {
    let (mut net, urls, pages, fetch) = token_net();
    net.put(urls, String::from("a"));
    let token = net.tokens(urls.id()).next().expect("one token").0;

    let taken = net.snapshot().expect("every place can clone");
    assert_eq!(taken.count(urls.id()), 1);
    assert_eq!(taken.count(pages.id()), 0);
    assert_eq!(
        taken
            .tokens(urls.id())
            .map(|(id, _)| id)
            .collect::<Vec<_>>(),
        [token],
        "the same token ids, not new ones",
    );
    assert_eq!(
        taken.token::<String>(urls.id(), token),
        Some(&String::from("a"))
    );
    assert_eq!(net.label(urls.id(), token), taken.label(urls.id(), token));
    assert_eq!(taken.place_named("Urls"), Some(urls.id()));
    assert_eq!(taken.transition_named("Fetch"), Some(fetch));

    // The net moves on; the snapshot does not.
    net.put(urls, String::from("b"));
    net.step_one().expect("a working function");
    let page = net.tokens(pages.id()).next().expect("a page").0;
    net.remove(pages.id(), page).expect("a token of this place");
    assert_eq!(taken.count(urls.id()), 1);
    assert_eq!(taken.count(pages.id()), 0);
    assert_eq!(taken.counts().landed, 0);
    assert_eq!(net.counts().landed, 1);

    // And the snapshot cannot be changed at all: it has no `&mut` API, so
    // nothing done to it can reach the net either.
    assert_eq!(net.count(urls.id()), 1, "\"b\" was consumed, not \"a\"");
}

#[test]
fn a_snapshot_is_send_sync_and_clone() {
    fn assert_send_sync_clone<T: Send + Sync + Clone>() {}
    assert_send_sync_clone::<petritype::Snapshot>();

    let (mut net, urls, _, _) = token_net();
    net.put(urls, String::from("a"));
    let taken = net.snapshot().expect("every place can clone");
    let copy = taken.clone();

    let token = copy.tokens(urls.id()).next().expect("one token").0;
    assert_eq!(copy.count(urls.id()), taken.count(urls.id()));
    assert_eq!(copy.label(urls.id(), token), taken.label(urls.id(), token));

    // It really can cross a thread.
    let over_there = std::thread::spawn(move || copy.count(urls.id()))
        .join()
        .expect("nothing panics");
    assert_eq!(over_there, 1);
}

#[test]
fn a_place_that_cannot_clone_refuses_the_snapshot() {
    let mut b = NetBuilder::new();
    let _fine = b.place::<u32>("Fine");
    let handles = b.place_no_clone::<String>("Handles");
    b.seed(handles, [String::from("a socket, say")]);
    let net = b.build().expect("a well-formed net");

    let error = net.snapshot().expect_err("Handles cannot clone its tokens");
    assert!(
        matches!(error, NetError::NoClonePlace { place, .. } if place == handles.id()),
        "{error:?}",
    );
    assert_eq!(
        error.to_string(),
        format!(
            "place \"Handles\" ({:?}) cannot clone its tokens",
            handles.id()
        ),
        "the name is for the reader, the id for a program",
    );
}

#[test]
fn a_snapshot_copies_the_switches_the_flight_and_the_counters() {
    let (mut net, urls, _, fetch) = token_net();
    net.put(urls, String::from("a"));
    net.put(urls, String::from("b"));
    net.step_one().expect("a working function");
    net.switch_off(fetch).expect("a transition of this net");
    net.switch_on(fetch).expect("a transition of this net");
    net.set_param("api_token", ApiToken(String::from("second")))
        .expect("registered");

    // Taken with the transition airborne: nothing lands it until a call of
    // the net's does.
    let firing = net.fire(fetch).expect("enabled").expect("named");
    let taken = net.snapshot().expect("every place can clone");

    assert!(taken.is_in_flight(fetch), "it was in flight at the time");
    assert_eq!(taken.in_flight(), [fetch]);
    assert!(taken.is_switched_on(fetch));
    assert_eq!(taken.counts().landed, 1);
    assert_eq!(taken.state_counter(), net.state_counter());
    assert_eq!(taken.topology_counter(), 0);
    assert_eq!(taken.id(), net.id());
    assert!(
        taken
            .param::<ApiToken>("api_token")
            .is_some_and(|t| t.0 == "second")
    );

    // The net lands the firing and moves its parameter on; the snapshot is
    // still the moment it was taken.
    assert!(net.wait(&[firing]).expect("its own net")[0].landed());
    net.set_param("api_token", ApiToken(String::from("third")))
        .expect("registered");
    assert!(taken.is_in_flight(fetch));
    assert!(
        taken
            .param::<ApiToken>("api_token")
            .is_some_and(|t| t.0 == "second")
    );
    assert!(net.in_flight().is_empty());
}

#[test]
fn a_snapshot_labels_tokens_as_its_net_would() {
    let mut b = NetBuilder::new();
    b.label_limit(4);
    let notes = b.place::<String>("Notes");
    b.seed(notes, [String::from("a long enough note")]);
    let net = b.build().expect("a well-formed net");
    let token = net.tokens(notes.id()).next().expect("one token").0;

    let taken = net.snapshot().expect("every place can clone");
    assert_eq!(taken.label_limit(), 4);
    assert_eq!(taken.label(notes.id(), token), net.label(notes.id(), token));
    assert_eq!(
        taken.label(notes.id(), token),
        Some(String::from("\"a l...")),
        "the net's own limit, truncation and all",
    );
}

#[test]
fn a_snapshot_renders_debug_as_its_net_would() {
    let mut b = NetBuilder::new();
    b.label_limit(4);
    let notes = b.place::<String>("Notes");
    b.seed(notes, [String::from("a long enough note")]);
    let net = b.build().expect("a well-formed net");
    let token = net.tokens(notes.id()).next().expect("one token").0;

    let taken = net.snapshot().expect("every place can clone");
    assert_eq!(taken.debug(notes.id(), token), net.debug(notes.id(), token));
    assert_eq!(
        taken.debug(notes.id(), token),
        Some(String::from("\"a long enough note\"")),
        "the full rendering, no limit applied",
    );
}

#[test]
fn a_snapshot_reports_the_same_transitions() {
    let mut b = NetBuilder::new();
    let urls = b.place::<String>("Urls");
    let pages = b.place::<String>("Pages");
    b.param("cfg", Cfg(1));
    b.transition(
        "Fetch",
        (TakeArc::new(urls).named("urls"), Param::<Cfg>::named("cfg")),
        (pages.named("pages").passing_on("urls"),),
        |url: Lent<String>, _: Cfg| (url.pass_on(),),
    );
    b.transition("Idle", (), (), || {});
    let mut net = b.build().expect("a well-formed net");
    net.switch_off(net.transition_named("Idle").expect("declared"))
        .expect("a transition of this net");

    let taken = net.snapshot().expect("every place can clone");
    let from_net: Vec<_> = net
        .transitions()
        .map(|(id, info)| {
            (
                id,
                info.name.to_owned(),
                info.switched_on,
                info.params.to_vec(),
            )
        })
        .collect();
    let from_snapshot: Vec<_> = taken
        .transitions()
        .map(|(id, info)| {
            (
                id,
                info.name.to_owned(),
                info.switched_on,
                info.params.to_vec(),
            )
        })
        .collect();
    assert_eq!(from_net, from_snapshot);
    assert_eq!(from_snapshot[0].3.len(), 1, "Fetch declares one parameter");

    // The wiring comes along too, so a renderer needs only the snapshot.
    let (_, info) = taken.transitions().next().expect("a first transition");
    assert_eq!(info.inputs, [(urls.id(), TAKE)]);
    assert_eq!(info.outputs, [pages.id()]);
}

#[test]
fn snapshotting_says_nothing_and_counts_nothing() {
    let (mut net, urls, _, _) = token_net();
    net.record_events(true);
    net.put(urls, String::from("a"));
    net.drain_events().count();
    let before = net.state_counter();

    let _first = net.snapshot().expect("every place can clone");
    let _second = net.snapshot().expect("every place can clone");

    assert_eq!(net.state_counter(), before, "reading is not a change");
    assert_eq!(net.topology_counter(), 0);
    assert_eq!(net.drain_events().count(), 0);
}

// ----- the JSON route -----------------------------------------------------

#[cfg(feature = "serde")]
mod json {
    use super::*;

    use petritype::JsonCommand;
    use petritype::serde_json::{self, json};
    use serde::{Deserialize, Serialize};

    /// The token of `wire_net`'s `api_token` parameter, which crosses a
    /// wire; its `scale` parameter was never marked, and so cannot.
    #[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
    struct WireToken(String);

    fn wire_net() -> (Net, PlaceRef<String>, PlaceRef<String>) {
        let mut b = NetBuilder::new();
        let urls = b.place::<String>("Urls");
        let pages = b.place::<String>("Pages");
        b.serializable(pages);
        b.port(urls);
        b.serializable_param("api_token", WireToken(String::from("first")));
        b.param("scale", Scale(2));
        b.transition(
            "Fetch",
            (
                TakeArc::new(urls).named("urls"),
                Param::<WireToken>::named("api_token"),
            ),
            (pages.named("pages"),),
            |url: Lent<String>, token: WireToken| (format!("{url}/{}", token.0),),
        );
        let net = b.build().expect("a well-formed net");
        (net, urls, pages)
    }

    #[test]
    fn a_json_set_param_replaces_the_value() {
        let (mut net, urls, pages) = wire_net();

        net.apply_json(JsonCommand::SetParam {
            param: String::from("api_token"),
            value: json!("second"),
        })
        .expect("a marked parameter");

        assert!(
            net.param::<WireToken>("api_token")
                .is_some_and(|t| t.0 == "second")
        );
        net.put(urls, String::from("a"));
        net.step_one().expect("a working function");
        assert_eq!(values::<String>(&net, pages.id()), ["a/second"]);
    }

    #[test]
    fn an_unknown_parameter_name_is_refused() {
        let (mut net, _, _) = wire_net();

        let error = net
            .apply_json(JsonCommand::SetParam {
                param: String::from("nope"),
                value: json!("second"),
            })
            .expect_err("no parameter of that name");
        assert!(
            matches!(error, CommandError::NoSuchParamName { ref name } if name == "nope"),
            "{error:?}",
        );
        assert!(
            net.param::<WireToken>("api_token")
                .is_some_and(|t| t.0 == "first")
        );
        assert_eq!(net.state_counter(), 0);
    }

    #[test]
    fn a_value_of_the_wrong_shape_is_refused() {
        let (mut net, _, _) = wire_net();

        let error = net
            .apply_json(JsonCommand::SetParam {
                param: String::from("api_token"),
                value: json!(7),
            })
            .expect_err("a WireToken is a string");
        assert!(
            matches!(error, CommandError::InvalidParam { ref param, .. } if param == "api_token"),
            "{error:?}",
        );
        assert!(
            net.param::<WireToken>("api_token")
                .is_some_and(|t| t.0 == "first")
        );
    }

    #[test]
    fn a_set_param_command_goes_out_as_json_under_its_name() {
        let (net, _, _) = wire_net();
        let command = Command::set_param("api_token", WireToken(String::from("secret")));

        let wire = command.to_json(&net).expect("a marked parameter");
        assert_eq!(
            wire,
            JsonCommand::SetParam {
                param: String::from("api_token"),
                value: json!("secret"),
            },
        );
        assert_eq!(
            serde_json::to_string(&wire).expect("plain data"),
            r#"{"command":"set_param","param":"api_token","value":"secret"}"#,
        );
    }

    #[test]
    fn an_unmarked_parameter_cannot_be_encoded() {
        let (net, _, _) = wire_net();

        // A parameter of this net, but not one that crosses a wire.
        let error = Command::set_param("scale", Scale(3))
            .to_json(&net)
            .expect_err("scale was never marked");
        assert!(
            matches!(
                error,
                CommandError::ParamNotSerializable { ref name } if name == "scale"
            ),
            "{error:?}",
        );

        // Not a parameter of this net at all.
        let error = Command::set_param("cfg", Cfg(1))
            .to_json(&net)
            .expect_err("cfg is not a parameter here");
        assert!(
            matches!(
                error,
                CommandError::Net(NetError::NoSuchParam { ref name }) if name == "cfg"
            ),
            "{error:?}",
        );

        // A value of another type than the parameter's: erased, so the
        // value's type is unnameable.
        let error = Command::set_param("api_token", Cfg(1))
            .to_json(&net)
            .expect_err("api_token is a WireToken");
        assert!(
            matches!(
                error,
                CommandError::Net(NetError::ParamTypeMismatch { ref name, found, .. })
                    if name == "api_token" && found == "<erased>"
            ),
            "{error:?}",
        );
    }

    #[test]
    fn two_parameters_with_one_wire_name_are_refused() {
        let mut b = NetBuilder::new();
        b.serializable_param("api_token", WireToken(String::from("a")));
        b.serializable_param("api_token", OtherToken(String::from("b")));

        let error = b.build().expect_err("one name, two types");
        assert!(
            matches!(error, BuildError::DuplicateParamName { ref name } if name == "api_token"),
            "{error:?}",
        );
    }

    #[derive(Clone, serde::Serialize, serde::Deserialize)]
    struct OtherToken(String);

    #[derive(Debug, Clone, Serialize, Deserialize)]
    struct Speed(u32);

    /// A parameter that never crosses a wire.
    #[derive(Debug, Clone)]
    struct Secret;

    /// A `ParamChanged` names its parameter, whether it crosses a wire or
    /// not; for one that does, a JSON command sets it by that name.
    #[test]
    fn a_param_changed_names_the_parameter_a_json_command_sets() {
        let mut b = NetBuilder::new();
        b.serializable_param("speed", Speed(1));
        b.param("secret", Secret);
        let mut net = b.build().unwrap();
        net.record_events(true);

        net.set_param("speed", Speed(2)).unwrap();
        net.set_param("secret", Secret).unwrap();
        let changed: Vec<String> = net
            .drain_events()
            .map(|event| match event {
                Event::ParamChanged { name } => name,
                other => panic!("only parameters changed: {other:?}"),
            })
            .collect();
        assert_eq!(changed, ["speed", "secret"]);

        net.apply_json(JsonCommand::SetParam {
            param: changed[0].clone(),
            value: json!(3),
        })
        .expect("speed crosses a wire");
        assert_eq!(net.param::<Speed>("speed").map(|speed| speed.0), Some(3));
        let refused = net
            .apply_json(JsonCommand::SetParam {
                param: changed[1].clone(),
                value: json!(null),
            })
            .expect_err("secret does not cross a wire");
        assert!(
            matches!(&refused, CommandError::ParamNotSerializable { name } if name == "secret"),
            "{refused:?}"
        );
    }

    #[test]
    fn a_snapshot_renders_tokens_as_json_like_its_net() {
        let (mut net, urls, pages) = wire_net();
        net.put(urls, String::from("a"));
        net.step_one().expect("a working function");
        let token = net.tokens(pages.id()).next().expect("one page").0;

        let taken = net.snapshot().expect("every place can clone");
        assert_eq!(taken.json(pages.id(), token), Some(Ok(json!("a/first"))));
        assert_eq!(taken.json(pages.id(), token), net.json(pages.id(), token));
        assert_eq!(
            taken.json(urls.id(), token),
            None,
            "Urls is not serialisable"
        );
    }
}
