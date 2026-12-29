//! Integration tests for the read arcs (DESIGN §8.4): `ReadArc`, `ReadArc` with a
//! filter and `SurveyArc`, which lend the transition function tokens to
//! look at without taking or copying them.
//!
//! What is tested here: each form, and that nothing moves, no id changes and
//! the firing names a token read as read, never as taken; a place of net-carrying tokens read without
//! a copy, its nets keeping their ids; an empty place under a survey arc; a
//! read arc as either arc of a `same_key`; a port; a survey holding the
//! tokens it was handed while its function runs off the net; a struct of
//! inputs; the build checks; and the serialised kinds. The compile-time
//! half, that the function cannot change what it is lent, is in `tests/ui`.

use std::sync::mpsc;
use std::time::Duration;

use petritype::{
    ArcKind, BuildError, Count, Does, Event, Filter, FilterRefusal, FiringId, Guard, GuardRefusal,
    InputToken, Lent, Net, NetBuilder, NetError, PlaceRef, PlacedToken, ReadArc, SurveyArc,
    TakeArc, TokenId,
};

use crate::support;
use support::{UNTIMED, Waiting, timeless};

/// A read arc of one token.
const READ: ArcKind = ArcKind {
    does: Does::Read,
    count: Count::One,
};
/// A survey arc.
const SURVEY: ArcKind = ArcKind {
    does: Does::Read,
    count: Count::All {
        at_least: 0,
        at_most: None,
    },
};

/// A token type that is not `Clone`: what a read arc never asks for.
#[derive(Debug, PartialEq)]
struct Gauge {
    name: String,
    level: i64,
}

fn gauge(name: &str, level: i64) -> Gauge {
    Gauge {
        name: name.to_owned(),
        level,
    }
}

/// `Gauges`, declared with `place_no_clone` and keyed by `name`; `Asks`,
/// strings, a port where asks arrive; `Log`, strings.
struct Panel {
    b: NetBuilder,
    gauges: PlaceRef<Gauge>,
    asks: PlaceRef<String>,
    log: PlaceRef<String>,
}

fn panel(gauges: Vec<Gauge>) -> Panel {
    let mut b = NetBuilder::new();
    let gauges_place = b.place_no_clone::<Gauge>("Gauges");
    let asks = b.place::<String>("Asks");
    let log = b.place::<String>("Log");
    b.port(asks);
    b.key(gauges_place, "name", |g: &Gauge| g.name.clone());
    b.seed(gauges_place, gauges);
    Panel {
        b,
        gauges: gauges_place,
        asks,
        log,
    }
}

fn ids<T: 'static>(net: &Net, place: PlaceRef<T>) -> Vec<TokenId> {
    net.tokens(place.id()).map(|(id, _)| id).collect()
}

fn input<T>(arc: usize, place: PlaceRef<T>, id: TokenId, does: Does) -> InputToken {
    InputToken {
        arc,
        place: place.id(),
        id,
        does,
    }
}

fn lines(net: &Net, place: PlaceRef<String>) -> Vec<String> {
    net.tokens(place.id())
        .map(|(id, _)| net.token::<String>(place.id(), id).unwrap().clone())
        .collect()
}

/// The front token, lent: nothing moves, no id changes, and the firing
/// names it as read, beside the token it took.
#[test]
fn a_read_arc_lends_the_front_token_and_nothing_moves() {
    let mut p = panel(vec![gauge("Oil", 3), gauge("Fuel", 7)]);
    let look =
        p.b.transition(
            "Look",
            (
                TakeArc::new(p.asks).named("asks"),
                ReadArc::new(p.gauges).named("gauges"),
            ),
            (p.log.named("log"),),
            |who: Lent<String>, front: &Gauge| (format!("{who}: {} {}", front.name, front.level),),
        )
        .id();
    let Panel {
        b,
        gauges,
        asks,
        log,
    } = p;
    let mut net = b.build().unwrap();
    net.record_events(true);
    let before = ids(&net, gauges);
    let ask = net.put(asks, "Ada".to_owned());
    net.drain_events().for_each(drop);

    assert_eq!(net.step_one().unwrap(), Some(look));
    assert_eq!(lines(&net, log), ["Ada: Oil 3"]);
    assert_eq!(ids(&net, gauges), before, "both gauges stay, same ids");
    let produced = ids(&net, log)[0];
    let firing = FiringId::new(1);
    assert_eq!(
        timeless(net.drain_events()),
        [
            Event::Launched {
                firing,
                transition: look,
                launched_at: UNTIMED,
                tokens: Some(vec![
                    input(0, asks, ask, Does::Take),
                    input(1, gauges, before[0], Does::Read),
                ]),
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
                transition: look,
                produced: vec![PlacedToken {
                    arc: 0,
                    place: log.id(),
                    id: produced,
                }],
                note: None,
                amounts: vec![],
            },
        ],
        "the front gauge is named as read, and no other"
    );
    assert!(!net.transition_status(look).unwrap().enabled, "no ask left");
}

/// The oldest token the filter accepts, lent where it stands.
#[test]
fn a_read_arc_with_a_filter_lends_the_oldest_match() {
    let mut p = panel(vec![gauge("Oil", 3), gauge("Fuel", 7), gauge("Fuel", 9)]);
    // The gauges are reset from outside below.
    p.b.port(p.gauges);
    let look =
        p.b.transition(
            "Fuel",
            (
                TakeArc::new(p.asks).named("asks"),
                ReadArc::new(p.gauges)
                    .filter(Filter::equal("name", "Fuel"))
                    .named("gauges"),
            ),
            (p.log.named("log"),),
            |_: Lent<String>, fuel: &Gauge| (format!("{}", fuel.level),),
        )
        .id();
    let Panel {
        b,
        gauges,
        asks,
        log,
        ..
    } = p;
    let mut net = b.build().unwrap();
    let before = ids(&net, gauges);
    net.put(asks, "Ada".to_owned());
    net.fire_and_wait(look).unwrap();
    assert_eq!(lines(&net, log), ["7"]);
    assert_eq!(ids(&net, gauges), before);

    net.set_tokens(gauges, [gauge("Oil", 1)]);
    net.put(asks, "Bo".to_owned());
    assert!(
        !net.transition_status(look).unwrap().enabled,
        "no fuel gauge, no firing"
    );
}

/// Every token, oldest first, and an empty place does not hold the
/// transition back: the transition function is lent nothing.
#[test]
fn a_survey_arc_lends_every_token_and_fires_on_an_empty_place() {
    let mut p = panel(vec![gauge("Oil", 3), gauge("Fuel", 7)]);
    // The gauges are emptied from outside below.
    p.b.port(p.gauges);
    let all =
        p.b.transition(
            "All",
            (
                TakeArc::new(p.asks).named("asks"),
                SurveyArc::new(p.gauges).named("gauges"),
            ),
            (p.log.named("log"),),
            |_: Lent<String>, every: Vec<&Gauge>| {
                let names: Vec<&str> = every.iter().map(|g| g.name.as_str()).collect();
                (format!("[{}]", names.join(", ")),)
            },
        )
        .id();
    let Panel {
        b,
        gauges,
        asks,
        log,
        ..
    } = p;
    let mut net = b.build().unwrap();
    let before = ids(&net, gauges);
    net.put(asks, "Ada".to_owned());
    net.fire_and_wait(all).unwrap();
    assert_eq!(ids(&net, gauges), before);

    net.set_tokens(gauges, []);
    net.put(asks, "Bo".to_owned());
    assert!(
        net.transition_status(all).unwrap().enabled,
        "an empty place does not hold a survey arc back"
    );
    net.fire_and_wait(all).unwrap();
    assert_eq!(lines(&net, log), ["[Oil, Fuel]", "[]"]);
}

/// A survey's transition function runs while its firing is in flight, as
/// every function does, on a thread of its own from the launch: the firing
/// holds a share of each token it was handed until a call lands it, after
/// its function has returned, and a token that arrives meanwhile is free.
#[test]
fn a_survey_holds_the_tokens_it_was_handed_and_its_transition_function_runs_in_flight() {
    let (ran, heard) = mpsc::channel::<()>();
    let mut p = panel(vec![gauge("Oil", 3)]);
    let look =
        p.b.transition(
            "Look",
            (
                TakeArc::new(p.asks).named("asks"),
                SurveyArc::new(p.gauges).named("gauges"),
            ),
            (),
            move |_: Lent<String>, gauges: Vec<&Gauge>| {
                assert_eq!(gauges, [&gauge("Oil", 3)], "handed what it chose at launch");
                ran.send(()).expect("the test hears");
            },
        )
        .id();
    let Panel {
        mut b,
        asks,
        gauges,
        ..
    } = p;
    b.exposed();
    let mut net = b.build().unwrap();
    net.put(asks, "Ada".to_owned());
    let firing = net.fire(look).unwrap().expect("named");
    let oil = net.tokens(gauges.id()).next().unwrap().0;
    assert!(matches!(
        net.remove(gauges.id(), oil),
        Err(NetError::BeingRead { token, .. }) if token == oil
    ));
    let water = net.put(gauges, gauge("Water", 5));
    net.remove(gauges.id(), water)
        .expect("a token that arrived later is free");
    heard
        .recv_timeout(Duration::from_secs(5))
        .expect("the function runs in flight");
    assert_eq!(net.in_flight(), [look], "nothing has landed it");
    assert!(matches!(
        net.remove(gauges.id(), oil),
        Err(NetError::BeingRead { token, .. }) if token == oil
    ));
    let outcomes = net.wait(&[firing]).unwrap();
    assert!(outcomes[0].landed(), "{outcomes:?}");
    net.remove(gauges.id(), oil)
        .expect("free once the survey landed");
}

/// A place of net-carrying tokens is read without a copy: the token keeps
/// its id, its net keeps its id, and only the launch names it, as read.
#[test]
fn a_place_of_nets_is_read_without_copying() {
    let mut inner = NetBuilder::new();
    let members = inner.place::<String>("Members");
    inner.seed(members, ["Ada".to_owned(), "Ben".to_owned()]);
    let squad = inner.build().unwrap();
    let squad_id = squad.id();

    let mut b = NetBuilder::new();
    let barracks = b.place_nested::<Net>("Barracks");
    let calls = b.place::<String>("Calls");
    let roll = b.place::<String>("Roll");
    b.port(calls);
    b.seed(barracks, [squad]);
    let call = b
        .transition(
            "Call",
            (
                TakeArc::new(calls).named("calls"),
                ReadArc::new(barracks).named("barracks"),
            ),
            (roll.named("roll"),),
            move |caller: Lent<String>, squad: &Net| {
                (format!("{caller}: {}", squad.count(members.id())),)
            },
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let token = ids(&net, barracks)[0];
    let call_token = net.put(calls, "Sarge".to_owned());
    net.drain_events().for_each(drop);

    net.fire_and_wait(call).unwrap();
    assert_eq!(lines(&net, roll), ["Sarge: 2"]);
    assert_eq!(ids(&net, barracks), [token]);
    let nets = net.nested(barracks.id(), token).unwrap();
    assert_eq!(nets[0].1.id(), squad_id, "the same net, not a copy");
    let events: Vec<Event> = net.drain_events().collect();
    let read = [
        input(0, calls, call_token, Does::Take),
        input(1, barracks, token, Does::Read),
    ];
    assert!(
        matches!(&events[..], [Event::Launched { tokens: Some(tokens), .. }, Event::Landed { .. }] if *tokens == read),
        "{events:?}"
    );
}

/// A read arc gives one token, so it may be either arc of a `same_key`:
/// the earlier, whose token the later is looked up by, or the later.
#[test]
fn a_read_arc_may_be_either_arc_of_a_same_key() {
    let mut p = panel(vec![gauge("Oil", 3), gauge("Fuel", 7)]);
    let names = p.b.place::<String>("Names");
    p.b.key(names, "name", |n: &String| n.clone());
    p.b.seed(names, ["Gas".to_owned(), "Fuel".to_owned()]);
    // The asked-for gauge, read by the name an ask carries.
    p.b.key(p.asks, "name", |a: &String| a.clone());
    let by_ask =
        p.b.transition(
            "By Ask",
            (
                TakeArc::new(p.asks).named("asks"),
                ReadArc::new(p.gauges).named("gauges"),
            ),
            (p.log.named("log"),),
            |ask: Lent<String>, g: &Gauge| (format!("{ask} {}", g.level),),
        )
        .guard(Guard::same_key(("asks", "name"), ("gauges", "name")))
        .id();
    // A name read as the earlier arc, and the gauge it names read too.
    let by_name =
        p.b.transition(
            "By Name",
            (
                ReadArc::new(names).named("names"),
                ReadArc::new(p.gauges).named("gauges"),
            ),
            (p.log.named("log"),),
            |name: &String, g: &Gauge| (format!("{name}={}", g.level),),
        )
        .guard(Guard::same_key(("names", "name"), ("gauges", "name")))
        .id();
    let Panel {
        b,
        gauges,
        asks,
        log,
    } = p;
    let mut net = b.build().unwrap();
    let before = ids(&net, gauges);
    net.switch_off(by_name).unwrap();
    net.put(asks, "Oil".to_owned());
    net.fire_and_wait(by_ask).unwrap();
    assert_eq!(lines(&net, log), ["Oil 3"]);

    net.switch_off(by_ask).unwrap();
    net.switch_on(by_name).unwrap();
    assert!(
        net.transition_status(by_name).unwrap().enabled,
        "Gas has no gauge, Fuel behind it has"
    );
    net.fire_and_wait(by_name).unwrap();
    assert_eq!(lines(&net, log), ["Oil 3", "Fuel=7"]);
    assert_eq!(ids(&net, gauges), before);
    assert_eq!(net.count(names.id()), 2, "a read moves nothing");
}

/// A read arc on a port of a subnet place reads the port's tokens.
#[test]
fn a_read_arc_may_be_a_port() {
    let mut inner = NetBuilder::new();
    let dial = inner.place_no_clone::<Gauge>("Dial");
    inner.key(dial, "name", |g: &Gauge| g.name.clone());
    inner.port(dial);
    inner.seed(dial, [gauge("Oil", 3), gauge("Fuel", 7)]);
    let cabin = inner.build().unwrap();

    let mut p = panel(vec![]);
    let cabin = p.b.subnet_place("Cabin", cabin);
    let dial = p.b.port_of::<Gauge>(cabin, "Dial");
    let spare = dial_twin(&mut p.b);
    let look =
        p.b.transition(
            "Look",
            (
                TakeArc::new(p.asks).named("asks"),
                ReadArc::new(dial)
                    .filter(Filter::equal("name", "Fuel"))
                    .named("dial"),
                SurveyArc::new(spare).named("spare"),
            ),
            (p.log.named("log"),),
            |_: Lent<String>, fuel: &Gauge, others: Vec<&Gauge>| {
                (format!("{} of {}", fuel.level, others.len()),)
            },
        )
        .id();
    let Panel { b, asks, log, .. } = p;
    let mut net = b.build().unwrap();
    let before = ids(&net, dial);
    net.put(asks, "Ada".to_owned());
    net.fire_and_wait(look).unwrap();
    assert_eq!(lines(&net, log), ["7 of 0"]);
    assert_eq!(ids(&net, dial), before);
}

/// A second place for the port test's survey arc, so that no two arcs of
/// one transition read one place.
fn dial_twin(b: &mut NetBuilder) -> PlaceRef<Gauge> {
    b.place_no_clone::<Gauge>("Spare Dials")
}

/// A transition function that takes its inputs as a struct may have read
/// fields.
#[test]
fn read_arcs_may_fill_the_fields_of_a_struct_of_inputs() {
    #[derive(petritype::Inputs)]
    struct Looking<'a> {
        who: Lent<'a, String>,
        front: &'a Gauge,
        every: Vec<&'a Gauge>,
    }

    let mut p = panel(vec![gauge("Oil", 3)]);
    let spare = p.b.place_no_clone::<Gauge>("Spare");
    p.b.seed(spare, [gauge("Fuel", 7), gauge("Gas", 1)]);
    let look =
        p.b.transition(
            "Look",
            (LookingArcs {
                who: TakeArc::new(p.asks),
                front: ReadArc::new(p.gauges),
                every: SurveyArc::new(spare),
            },),
            (p.log.named("log"),),
            |l: Looking<'_>| (format!("{}: {} +{}", l.who, l.front.name, l.every.len()),),
        )
        .id();
    let Panel { b, asks, log, .. } = p;
    let mut net = b.build().unwrap();
    net.put(asks, "Ada".to_owned());
    net.fire_and_wait(look).unwrap();
    assert_eq!(lines(&net, log), ["Ada: Oil +2"]);
}

/// A read and a survey arc may share a place, two survey arcs may not, and
/// a survey arc gives every token, so `same_key` cannot pair it.
#[test]
fn the_build_checks_hold_for_read_arcs() {
    // A read and a survey share a place; two surveys do not.
    let mut p = panel(vec![]);
    p.b.transition(
        "Twice",
        (
            ReadArc::new(p.gauges).named("gauges"),
            SurveyArc::new(p.gauges).named("gauges_2"),
        ),
        (),
        |_: &Gauge, _: Vec<&Gauge>| {},
    );
    assert!(p.b.build().is_ok());
    let mut p = panel(vec![]);
    p.b.transition(
        "Twice",
        (
            SurveyArc::new(p.gauges).named("gauges"),
            SurveyArc::new(p.gauges).named("gauges_2"),
        ),
        (),
        |_: Vec<&Gauge>, _: Vec<&Gauge>| {},
    );
    assert!(matches!(
        p.b.build(),
        Err(BuildError::ArcCannotSharePlace { place, kind, .. })
            if place == "Gauges" && kind.does == Does::Read && matches!(kind.count, Count::All { .. })
    ));

    let mut p = panel(vec![]);
    let names = p.b.place::<String>("Names");
    p.b.key(names, "name", |n: &String| n.clone());
    p.b.transition(
        "Many",
        (
            SurveyArc::new(names).named("names"),
            ReadArc::new(p.gauges).named("gauges"),
        ),
        (),
        |_: Vec<&String>, _: &Gauge| {},
    )
    .guard(Guard::same_key(("names", "name"), ("gauges", "name")));
    assert!(matches!(
        p.b.build(),
        Err(BuildError::GuardRefused { refusal, .. })
            if *refusal == GuardRefusal::NotOneToken { arc: "names".to_owned() }
    ));

    let mut p = panel(vec![]);
    p.b.transition(
        "Unkeyed",
        (ReadArc::new(p.asks)
            .filter(Filter::equal("name", "x"))
            .named("asks"),),
        (),
        |_: &String| {},
    );
    assert_eq!(
        p.b.build().unwrap_err(),
        BuildError::FilterRefused {
            transition: "Unkeyed".to_owned(),
            arc: "asks".to_owned(),
            refusal: Box::new(FilterRefusal::KeyNotDeclared {
                place: "Asks".to_owned(),
                key: "name".to_owned(),
            }),
            also: Box::default()
        }
    );
}

/// The read API reports the kinds, a read arc's filter with its kind, and none
/// of them consumes or counts towards the opt-in checks.
#[test]
fn the_read_api_reports_the_kinds() {
    let mut p = panel(vec![]);
    let spare = p.b.place_no_clone::<Gauge>("Spare");
    let other = p.b.place_no_clone::<Gauge>("Other");
    p.b.key(other, "name", |g: &Gauge| g.name.clone());
    let fuel = Filter::equal("name", "Fuel");
    p.b.transition(
        "Look",
        (
            ReadArc::new(p.gauges).named("gauges"),
            SurveyArc::new(spare).named("spare"),
            ReadArc::new(other).filter(fuel.clone()).named("other"),
        ),
        (),
        |_: &Gauge, _: Vec<&Gauge>, _: &Gauge| {},
    );
    p.b.assert_no_source_transitions();
    assert!(
        matches!(p.b.build(), Err(BuildError::SourceTransition { transition, .. }) if transition == "Look"),
        "read arcs consume nothing"
    );

    let mut p = panel(vec![]);
    let spare = p.b.place_no_clone::<Gauge>("Spare");
    p.b.transition(
        "Look",
        (
            ReadArc::new(p.gauges).named("gauges"),
            SurveyArc::new(spare).named("spare"),
        ),
        (),
        |_: &Gauge, _: Vec<&Gauge>| {},
    );
    let net = p.b.build().unwrap();
    let (_, info) = net.transitions().next().unwrap();
    assert_eq!(info.inputs, [(p.gauges.id(), READ), (spare.id(), SURVEY)]);
    assert!(!READ.consumes() && !SURVEY.consumes());
}

#[cfg(feature = "serde")]
mod json {
    use super::{READ, SURVEY};
    use petritype::serde_json::{self, json};

    /// A read and a survey arc serialise as what they do and how many: one
    /// token, or every token with no least.
    #[test]
    fn the_read_kinds_serialise_as_what_they_do_and_how_many() {
        assert_eq!(
            [READ, SURVEY].map(|kind| serde_json::to_value(kind).unwrap()),
            [
                json!({"does": "read"}),
                json!({"does": "read", "list_of": "all", "at_least": 0})
            ]
        );
    }
}
