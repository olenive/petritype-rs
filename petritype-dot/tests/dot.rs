//! Integration tests for `petritype-dot`: the text a net renders to.
//!
//! The renderer has no state and no opinions of its own (the DOT it produces
//! is a pure function of the read API and the [`Style`]), so the tests here
//! compare whole strings where they can and single attribute lines where a
//! whole graph would bury the point. The first test is a golden file written
//! out in full: everything else is a variation on it, and if the shape of a
//! line ever changes, that test says so first.

use std::error::Error;
use std::fmt;

use petritype::{
    Event, Filter, FiringFailed, Guard, InhibitorArc, Launch, Lent, Net, NetBuilder, NetError,
    Param, Parameter, PassOnAll, PlaceRef, Placement, PlacementFunction, Reach, ReadArc, ResetArc,
    SurveyArc, TakeArc, TransitionId,
};
use petritype_dot::{Highlight, RankDir, Style, dot, dot_with};

/// A configuration token, chosen by its factor through a read arc with a
/// filter.
#[derive(Debug, Clone, PartialEq)]
struct Cfg(u32);

/// A running total, lent to look at through a read arc.
#[derive(Debug, Clone, PartialEq)]
struct Tally(u32);

/// A transition function's refusal, so that a firing can fail on purpose.
#[derive(Debug)]
struct Refused;

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("refused")
    }
}

impl Error for Refused {}

/// `Inbox -> Double -> Middle -> Halve -> Out`, seeded with two tokens: the
/// smallest net with two transitions and something in it.
fn chain() -> (Net, TransitionId) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let middle = b.place::<u32>("Middle");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 2]);
    let double = b
        .transition(
            "Double",
            (TakeArc::new(inbox).named("inbox"),),
            (middle.named("middle"),),
            |n: Lent<u32>| (*n * 2,),
        )
        .id();
    b.transition(
        "Halve",
        (TakeArc::new(middle).named("middle"),),
        (out.named("out"),),
        |n: Lent<u32>| (*n / 2,),
    );
    (b.build().expect("the net builds"), double)
}

/// One transition reading four places four different ways, a take, a reset
/// arc with a least, a read arc with a filter and a plain read arc, and
/// writing two: a new token to `Out`, and every token the reset arc took
/// passed on to `Spare`. The two consuming places start with `in_inbox` and
/// `in_batch`, and `Inbox` comes back. The net marks no port, so it takes
/// nothing from outside: what a test wants in it is in it from the start.
fn every_arc_kind(in_inbox: &[u32], in_batch: &[u32]) -> (Net, PlaceRef<u32>) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let batch = b.place::<u32>("Batch");
    let config = b.place::<Cfg>("Config");
    let tally = b.place::<Tally>("Tally");
    let out = b.place::<u32>("Out");
    let spare = b.place::<u32>("Spare");
    b.key(config, "factor", |cfg: &Cfg| i64::from(cfg.0));
    b.seed(inbox, in_inbox.to_vec());
    b.seed(batch, in_batch.to_vec());
    b.seed(config, [Cfg(2)]);
    b.seed(tally, [Tally(0)]);
    b.transition(
        "Scale",
        (
            TakeArc::new(inbox).named("inbox"),
            ResetArc::new(batch).at_least(1).named("batch"),
            ReadArc::new(config)
                .filter(Filter::greater_than("factor", 0_i64))
                .named("config"),
            ReadArc::new(tally).named("tally"),
        ),
        (out.named("out"), spare.named("spare").passing_on("batch")),
        |n: Lent<u32>, rest: Vec<Lent<u32>>, cfg: &Cfg, tally: &Tally| {
            (
                *n * cfg.0 + tally.0,
                rest.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),
            )
        },
    );
    (b.build().expect("the net builds"), inbox)
}

/// Fires `transition`, or the net's own choice for `None`, and waits for it
/// to end: its transition when it lands, its failure when it fails.
///
/// # Panics
///
/// When the net refuses, or nothing can fire.
fn fire_and_wait(
    net: &mut Net,
    transition: impl Into<Option<TransitionId>>,
) -> Result<TransitionId, FiringFailed> {
    let firing = net
        .fire_with(transition, Launch::WAIT)
        .expect("the net can fire")
        .expect("something can fire");
    let outcome = firing.outcome().cloned().expect("it has ended");
    outcome.into_result().map(|_| firing.transition())
}

/// The lines of a rendered graph that mention one node id, so that a test can
/// look at one node without pinning the rest of the graph.
fn lines_for<'a>(text: &'a str, id: &str) -> Vec<&'a str> {
    text.lines()
        .filter(|line| line.trim_start().starts_with(id))
        .collect()
}

// ----- the shape of the text -----------------------------------------------

#[test]
fn a_small_net_renders_exactly_this() {
    let (net, _double) = chain();

    assert_eq!(
        dot(&net),
        concat!(
            "digraph \"petritype\" {\n",
            "  rankdir=TB;\n",
            "  node [fontname=\"Helvetica\"];\n",
            "  p0 [shape=oval, style=filled, fillcolor=deepskyblue, color=black, penwidth=1, label=\"Inbox\\n1\\n2\"];\n",
            "  p1 [shape=oval, style=filled, fillcolor=deepskyblue, color=black, penwidth=1, label=\"Middle\"];\n",
            "  p2 [shape=oval, style=filled, fillcolor=deepskyblue, color=black, penwidth=1, label=\"Out\"];\n",
            "  t0 [shape=box, style=filled, fillcolor=lightgreen, color=black, penwidth=1, label=\"Double\", tooltip=\"Double: the transition's name\"];\n",
            "  t1 [shape=box, style=filled, fillcolor=lightgreen, color=black, penwidth=1, label=\"Halve\", tooltip=\"Halve: the transition's name\"];\n",
            "  p0 -> t0 [color=black, penwidth=1];\n",
            "  t0 -> p1 [color=black, penwidth=1];\n",
            "  p1 -> t1 [color=black, penwidth=1];\n",
            "  t1 -> p2 [color=black, penwidth=1];\n",
            "}\n",
        ),
    );
}

#[test]
fn a_snapshot_renders_the_same_text_as_its_net() {
    // Something in every place, and a firing behind us, so that the two
    // renders have a marking and a history to disagree about.
    let (mut net, inbox) = every_arc_kind(&[7, 8], &[9]);
    fire_and_wait(&mut net, None).expect("the transition fires");

    let snapshot = net.snapshot().expect("every place clones");
    assert_eq!(dot(&net), dot(&snapshot));

    // And with a style, including the highlight, which is not read off the
    // source at all.
    let style = Style {
        rankdir: RankDir::LR,
        max_tokens: 1,
        highlight: Some(Highlight {
            transition: net.transition_named("Scale").expect("the transition"),
            places: vec![inbox.id()],
            failed: false,
        }),
        ..Style::default()
    };
    assert_eq!(dot_with(&net, &style), dot_with(&snapshot, &style));
}

#[test]
fn tokens_can_be_hidden_or_cut_short() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 2, 3, 4, 5]);
    b.transition(
        "Double",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out"),),
        |n: Lent<u32>| (*n * 2,),
    );
    let net = b.build().expect("the net builds");

    let bare = Style {
        show_tokens: false,
        ..Style::default()
    };
    assert!(lines_for(&dot_with(&net, &bare), "p0")[0].ends_with("label=\"Inbox\"];"));
    assert!(!dot_with(&net, &bare).contains("Inbox\\n1"));

    let cut = Style {
        max_tokens: 2,
        ..Style::default()
    };
    assert!(
        lines_for(&dot_with(&net, &cut), "p0")[0]
            .contains("label=\"Inbox\\n1\\n2\\n… and 3 more\""),
        "two tokens and a count of the rest: {}",
        lines_for(&dot_with(&net, &cut), "p0")[0],
    );

    // Everything fits: no tail line at all.
    let roomy = Style {
        max_tokens: 5,
        ..Style::default()
    };
    assert!(!dot_with(&net, &roomy).contains("more"));
}

#[test]
fn a_token_label_is_escaped_for_dot() {
    let mut b = NetBuilder::new();
    let notes = b.place::<String>("Notes");
    let out = b.place::<String>("Out");
    b.seed(notes, [String::from("say \"hi\"\\ok\nnext")]);
    b.transition(
        "Copy",
        (TakeArc::new(notes).named("notes"),),
        (out.named("out").passing_on("notes"),),
        |s: Lent<String>| (s.pass_on(),),
    );
    let net = b.build().expect("the net builds");

    // `Debug` escapes the value once, and the renderer escapes that again, so
    // every backslash in the DOT source is one Graphviz will read back, and
    // the only bare `"` left are the pair delimiting the label.
    let line = lines_for(&dot(&net), "p0")[0].to_owned();
    assert_eq!(
        line,
        concat!(
            "  p0 [shape=oval, style=filled, fillcolor=deepskyblue, color=black, penwidth=1, ",
            r#"label="Notes\n\"say \\\"hi\\\"\\\\ok\\nnext\""];"#,
        ),
    );
}

// ----- what just happened --------------------------------------------------

#[test]
fn a_firing_s_two_events_outline_its_transition_places_and_arcs() {
    let (mut net, double) = chain();
    net.record_events(true);
    fire_and_wait(&mut net, None).expect("Double fires");
    let events: Vec<Event> = net.drain_events().collect();
    let [launched, landed] = &events[..] else {
        panic!("a firing logs two events: {events:?}")
    };
    assert!(matches!(launched, Event::Launched { .. }));
    assert!(matches!(landed, Event::Landed { .. }));
    let outlined = |event: &Event| {
        let style = Style {
            highlight: Highlight::from_event(event),
            ..Style::default()
        };
        dot_with(&net, &style)
    };

    // The launch: the place taken from, and its arc.
    assert_eq!(
        Highlight::from_event(launched).expect("a firing"),
        Highlight {
            transition: double,
            places: vec![net.place_named("Inbox").expect("the place")],
            failed: false,
        },
    );
    let text = outlined(launched);
    assert!(lines_for(&text, "t0")[0].contains("color=magenta, penwidth=3"));
    assert!(lines_for(&text, "p0")[0].contains("color=magenta, penwidth=2"));
    assert!(text.contains("  p0 -> t0 [color=magenta, penwidth=2];"));
    assert!(lines_for(&text, "p1")[0].contains("color=black, penwidth=1"));
    assert!(text.contains("  t0 -> p1 [color=black, penwidth=1];"));

    // The landing: the place produced into, and its arc.
    assert_eq!(
        Highlight::from_event(landed).expect("a firing"),
        Highlight {
            transition: double,
            places: vec![net.place_named("Middle").expect("the place")],
            failed: false,
        },
    );
    let text = outlined(landed);
    assert!(lines_for(&text, "t0")[0].contains("color=magenta, penwidth=3"));
    assert!(lines_for(&text, "p1")[0].contains("color=magenta, penwidth=2"));
    assert!(text.contains("  t0 -> p1 [color=magenta, penwidth=2];"));
    assert!(lines_for(&text, "p0")[0].contains("color=black, penwidth=1"));
    assert!(text.contains("  p0 -> t0 [color=black, penwidth=1];"));

    // The other half of the net is untouched by either.
    for event in [launched, landed] {
        let text = outlined(event);
        assert!(lines_for(&text, "t1")[0].contains("color=black, penwidth=1"));
        assert!(lines_for(&text, "p2")[0].contains("color=black, penwidth=1"));
        assert!(text.contains("  p1 -> t1 [color=black, penwidth=1];"));
    }
}

#[test]
fn a_failed_event_outlines_in_red() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    b.transition(
        "Refuse",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out"),),
        |_: Lent<u32>| -> Result<(u32,), Refused> { Err(Refused) },
    );
    let mut net = b.build().expect("the net builds");
    net.record_events(true);

    fire_and_wait(&mut net, None).expect_err("the function refuses");
    let failed = net.drain_events().next_back().expect("one Failed event");
    let highlight = Highlight::from_event(&failed).expect("a firing");
    assert!(highlight.failed);

    let text = dot_with(
        &net,
        &Style {
            highlight: Some(highlight),
            ..Style::default()
        },
    );
    assert!(lines_for(&text, "t0")[0].contains("color=red, penwidth=3"));
    assert!(lines_for(&text, "p0")[0].contains("color=red, penwidth=2"));
    assert!(text.contains("  p0 -> t0 [color=red, penwidth=2];"));
    // Nothing was produced, so the output arc and place stay at rest.
    assert!(text.contains("  t0 -> p1 [color=black, penwidth=1];"));
}

#[test]
fn an_in_flight_transition_is_gold_and_stays_gold_when_highlighted() {
    let (mut net, double) = chain();
    net.record_events(true);
    let firing = net
        .fire(double)
        .expect("Double launches")
        .expect("named, so launched");
    let launched = net.drain_events().next_back().expect("one Launched event");

    let resting = dot(&net);
    assert!(
        lines_for(&resting, "t0")[0]
            .contains("style=filled, fillcolor=gold, color=darkorange, penwidth=2"),
        "a firing is in flight: {}",
        lines_for(&resting, "t0")[0],
    );

    let lit = dot_with(
        &net,
        &Style {
            highlight: Highlight::from_event(&launched),
            ..Style::default()
        },
    );
    assert!(
        lines_for(&lit, "t0")[0].contains("fillcolor=gold, color=darkorange, penwidth=2"),
        "working now beats fired a moment ago",
    );
    // The place it took from is outlined all the same.
    assert!(lines_for(&lit, "p0")[0].contains("color=magenta, penwidth=2"));

    let outcomes = net.wait(&[firing]).expect("a firing of this net");
    assert!(outcomes[0].landed(), "the firing lands: {outcomes:?}");
}

#[test]
fn a_switched_off_transition_is_grey_and_dashed() {
    let (mut net, double) = chain();
    net.switch_off(double)
        .expect("the transition is this net's");

    let line = lines_for(&dot(&net), "t0")[0].to_owned();
    assert_eq!(
        line,
        "  t0 [shape=box, style=\"filled,dashed\", fillcolor=lightgray, \
         color=black, penwidth=1, label=\"Double\", \
         tooltip=\"Double: the transition's name\"];",
    );
    // Its neighbour is unaffected.
    assert!(lines_for(&dot(&net), "t1")[0].contains("style=filled, fillcolor=lightgreen"));
}

// ----- arcs, parameters, and the header -----------------------------------

#[test]
fn every_arc_kind_has_its_own_attributes() {
    let (net, _inbox) = every_arc_kind(&[], &[]);
    let text = dot(&net);

    assert!(
        text.contains("  p0 -> t0 [color=black, penwidth=1];\n"),
        "TakeArc"
    );
    assert!(
        text.contains("  p1 -> t0 [color=black, penwidth=1, dir=both, arrowtail=box];\n"),
        "a reset arc at least 1 takes the lot: a filled square at its tail",
    );
    assert!(
        text.contains("  p2 -> t0 [style=dashed, color=dimgray, arrowhead=normal, penwidth=1];\n"),
        "a read arc with a filter is dashed in the read's grey",
    );
    assert!(
        text.contains("  p3 -> t0 [style=dotted, color=dimgray, arrowhead=normal, penwidth=1];\n"),
        "a read arc lends without consuming",
    );
    // Two outputs of a transition function that returns a tuple, and no
    // name on either: a function's result is given per output arc by name,
    // which the inspector shows. An arc of one new token has no words; one
    // that passes on says whose tokens at its head.
    assert!(text.contains("  t0 -> p4 [color=black, penwidth=1];\n"));
    assert!(
        text.contains("  t0 -> p5 [color=black, penwidth=1, headlabel=\"passes on batch\"];\n")
    );

    // One output is drawn the same.
    let (single, _double) = chain();
    assert!(dot(&single).contains("  t0 -> p1 [color=black, penwidth=1];\n"));
}

/// The arcs an empty place satisfies say so: a reset or a survey arc with
/// no least has a hollow square at its tail, every token, possibly none.
/// The survey is the shop's, the reset arc the traffic light's.
#[test]
fn reset_and_survey_arcs_say_every_token_possibly_none() {
    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders");
    let promotions = b.place::<String>("Promotions");
    let priced = b.place::<String>("Priced");
    b.transition(
        "Price Order",
        (
            TakeArc::new(orders).named("orders"),
            SurveyArc::new(promotions).named("promotions"),
        ),
        (priced.named("priced").passing_on("orders"),),
        |order: Lent<String>, _: Vec<&String>| (order.pass_on(),),
    );
    let shop = dot(&b.build().expect("the shop builds"));
    assert!(
        shop.contains(
            "  p1 -> t0 [style=dotted, color=dimgray, arrowhead=normal, penwidth=1, dir=both, \
             arrowtail=obox];\n"
        ),
        "SurveyArc reads every token, possibly none",
    );
    assert!(shop.contains("  p0 -> t0 [color=black, penwidth=1];\n"));

    // The light is one place, its token the colour: `Go` takes every car
    // and reads the light, and `Change` takes it and writes the next colour
    // back. (The example's guard on `Go`, its controls and its style change
    // nothing in the drawing.)
    #[derive(Debug, Clone, Copy)]
    enum Colour {
        Red,
    }
    let mut b = NetBuilder::new();
    let colour = b.place::<Colour>("Light");
    let waiting = b.place::<String>("Waiting");
    let passed = b.place::<String>("Passed");
    b.seed(colour, [Colour::Red]);
    b.transition(
        "Go",
        (
            ResetArc::new(waiting).named("waiting"),
            ReadArc::new(colour).named("colour"),
        ),
        (passed.named("passed").passing_on("waiting"),),
        |cars: Vec<Lent<String>>, _: &Colour| {
            (cars.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),)
        },
    );
    b.transition(
        "Change",
        (TakeArc::new(colour).named("colour"),),
        (colour.named("colour").passing_on("colour"),),
        |light: Lent<Colour>| (light.pass_on(),),
    );
    let light = dot(&b.build().expect("the light builds"));
    assert!(
        light.contains("  p1 -> t0 [color=black, penwidth=1, dir=both, arrowtail=obox];\n"),
        "a reset arc takes every token, possibly none",
    );
    assert!(
        light.contains("  p0 -> t0 [style=dotted, color=dimgray, arrowhead=normal, penwidth=1];\n"),
        "a read arc keeps its plain arrowhead: it needs a token",
    );
    assert!(
        light.contains("  t0 -> p2 [color=black, penwidth=1, headlabel=\"passes on waiting\"];\n")
    );
    assert!(light.contains("  p0 -> t1 [color=black, penwidth=1];\n"));
    assert!(
        light.contains("  t1 -> p0 [color=black, penwidth=1, headlabel=\"passes on colour\"];\n"),
        "taken from `Light` and written back: two arcs, one each way",
    );
}

/// An arc with a filter is drawn dashed, with no words on it, whatever the
/// filter asks: a take arc in black, a read arc in the read's grey. What
/// the filter is, an inspector says.
#[test]
fn a_keyed_arc_is_dashed_with_no_words_on_it() {
    let mut b = NetBuilder::new();
    let birds = b.place::<(String, i64)>("Birds");
    let nests = b.place::<(String, i64)>("Nests");
    let out = b.place::<(String, i64)>("Out");
    for place in [birds, nests] {
        b.key(place, "class", |(class, _): &(String, i64)| class.clone());
        b.key(place, "legs", |(_, legs): &(String, i64)| *legs);
    }
    b.param("legs", 2_i64);
    let flier = || {
        Filter::all_of([
            Filter::one_of("class", ["Bird", "Bat"]),
            Filter::equal("legs", Parameter::named("legs")),
        ])
    };
    b.transition(
        "Fly",
        (
            TakeArc::new(birds).filter(flier()).named("birds"),
            ReadArc::new(nests).filter(flier()).named("nests"),
        ),
        (out.named("out").passing_on("birds"),),
        |bird: Lent<(String, i64)>, _: &(String, i64)| (bird.pass_on(),),
    );
    let text = dot(&b.build().unwrap());

    assert!(
        text.contains("  p0 -> t0 [style=dashed, color=black, penwidth=1];\n"),
        "{text}"
    );
    assert!(
        text.contains("  p1 -> t0 [style=dashed, color=dimgray, arrowhead=normal, penwidth=1];\n"),
        "{text}"
    );
    assert!(
        !text.contains("label=\"class"),
        "no words on an arc: {text}"
    );
}

/// Two take arcs of one transition on one place are two
/// arrows, each drawn as itself: a take arc with its own filter and its
/// name, since it shares its place, and both outlined by a firing that took
/// a token through each.
#[test]
fn two_arcs_on_one_place_are_two_arrows() {
    let mut b = NetBuilder::new();
    let hall = b.place::<(String, String)>("Ballroom");
    let floor = b.place::<Vec<(String, String)>>("Floor");
    b.key(hall, "role", |(_, role): &(String, String)| role.clone());
    let dancer = |name: &str, role: &str| (name.to_owned(), role.to_owned());
    b.seed(hall, [dancer("Ada", "lady"), dancer("Ben", "gentleman")]);
    b.transition(
        "Dance",
        (
            TakeArc::new(hall)
                .filter(Filter::equal("role", "lady"))
                .named("hall"),
            TakeArc::new(hall)
                .filter(Filter::equal("role", "gentleman"))
                .named("hall_2"),
        ),
        (floor.named("floor"),),
        |a: Lent<(String, String)>, c: Lent<(String, String)>| (vec![(*a).clone(), (*c).clone()],),
    );
    let mut net = b.build().unwrap();
    net.record_events(true);
    let arrows = |text: &str| -> Vec<String> {
        lines_for(text, "p0 -> t0")
            .into_iter()
            .map(str::to_owned)
            .collect()
    };
    assert_eq!(
        arrows(&dot(&net)),
        [
            "  p0 -> t0 [style=dashed, color=black, penwidth=1, label=\"hall\"];",
            "  p0 -> t0 [style=dashed, color=black, penwidth=1, label=\"hall_2\"];",
        ]
    );

    fire_and_wait(&mut net, None).expect("Dance fires");
    let launched = net.drain_events().next().expect("the firing's launch");
    assert!(matches!(launched, Event::Launched { .. }));
    let style = Style {
        highlight: Highlight::from_event(&launched),
        ..Style::default()
    };
    let lit = arrows(&dot_with(&net, &style));
    assert_eq!(lit.len(), 2, "{lit:?}");
    assert!(
        lit.iter().all(|line| line.contains("color=magenta")),
        "{lit:?}"
    );
}

/// `Dance` takes a lady and a gentleman from `Ballroom` and passes both
/// back: the two take arcs and the two output arcs share the place, each
/// with another of its transition in the same direction, so each has its
/// name written at it.
#[test]
fn the_drawing_of_dance_writes_the_name_of_each_arc_that_shares_its_place() {
    let mut b = NetBuilder::new();
    let hall = b.place::<(String, String)>("Ballroom");
    b.key(hall, "role", |(_, role): &(String, String)| role.clone());
    b.transition(
        "Dance",
        (
            TakeArc::new(hall)
                .filter(Filter::equal("role", "lady"))
                .named("lady"),
            TakeArc::new(hall)
                .filter(Filter::equal("role", "gentleman"))
                .named("gentleman"),
        ),
        (
            hall.named("lady_back").passing_on("lady"),
            hall.named("gentleman_back").passing_on("gentleman"),
        ),
        |a: Lent<(String, String)>, c: Lent<(String, String)>| (a.pass_on(), c.pass_on()),
    );
    let text = dot(&b.build().unwrap());
    assert_eq!(
        lines_for(&text, "p0 -> t0"),
        [
            "  p0 -> t0 [style=dashed, color=black, penwidth=1, label=\"lady\"];",
            "  p0 -> t0 [style=dashed, color=black, penwidth=1, label=\"gentleman\"];",
        ]
    );
    assert_eq!(
        lines_for(&text, "t0 -> p0"),
        [
            "  t0 -> p0 [color=black, penwidth=1, headlabel=\"passes on lady\", label=\"lady_back\"];",
            "  t0 -> p0 [color=black, penwidth=1, headlabel=\"passes on gentleman\", \
             label=\"gentleman_back\"];",
        ]
    );
}

/// Graphviz reads the name written at each arc that shares its place, two
/// take arcs on `P` and two output arcs into `Q`, and draws it. Skipped
/// where Graphviz is not installed.
#[test]
fn graphviz_draws_the_name_of_each_arc_that_shares_its_place() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let q = b.place::<u32>("Q");
    b.transition(
        "T",
        (TakeArc::new(p).named("x"), TakeArc::new(p).named("y")),
        (
            q.named("from_x").passing_on("x"),
            q.named("from_y").passing_on("y"),
        ),
        |x: Lent<u32>, y: Lent<u32>| (x.pass_on(), y.pass_on()),
    );
    let text = dot(&b.build().expect("the net builds"));
    let Some(svg) = graphviz_svg(&text) else {
        eprintln!("dot is not installed; skipped");
        return;
    };
    for name in ["x", "y", "from_x", "from_y"] {
        assert!(svg.contains(&format!(">{name}</text>")), "{name}: {svg}");
    }
}

/// An arc is named only beside another arc of its transition in the same
/// direction: `T` takes from `P` and `Q` and puts into `Q` and `P`, and `U`
/// takes from `P` too, and no arc carries a `label`. A take beside two
/// inhibitor arcs on one place is not named either, and a take and a read
/// beside an inhibitor arc are named, the inhibitor arc not.
#[test]
fn an_arc_is_named_only_beside_another_of_its_transition_that_takes_or_reads() {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let q = b.place::<u32>("Q");
    b.transition(
        "T",
        (TakeArc::new(p).named("x"), TakeArc::new(q).named("y")),
        (q.named("a"), p.named("b").passing_on("y")),
        |x: Lent<u32>, y: Lent<u32>| (*x, y.pass_on()),
    );
    b.transition("U", (TakeArc::new(p).named("u"),), (), |_: Lent<u32>| ());
    let text = dot(&b.build().unwrap());
    let arcs = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|line| line.contains(" -> ") && line.contains(" label=\""))
            .map(str::to_owned)
            .collect()
    };
    assert!(arcs(&text).is_empty(), "{text}");

    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let q = b.place::<u32>("Q");
    let out = b.place::<u32>("Out");
    b.transition(
        "T",
        (
            TakeArc::new(p).named("x"),
            ReadArc::new(p).named("y"),
            TakeArc::new(q).named("z"),
        ),
        (out.named("out"),),
        |x: Lent<u32>, _: &u32, _: Lent<u32>| (*x,),
    )
    .inhibitor(InhibitorArc::new(p).count(3).named("stop"))
    .inhibitor(InhibitorArc::new(q).count(2).named("full"))
    .inhibitor(InhibitorArc::new(q).count(3).named("fuller"));
    let text = dot(&b.build().unwrap());
    assert_eq!(
        arcs(&text),
        [
            "  p0 -> t0 [color=black, penwidth=1, label=\"x\"];",
            "  p0 -> t0 [style=dotted, color=dimgray, arrowhead=normal, penwidth=1, label=\"y\"];",
        ],
        "{text}"
    );
}

/// A `same_key` is drawn under its transition's name, never on an arc: the
/// arcs it pairs keep the drawing of an arc without a filter, a port's
/// included, and a snapshot and a live net draw it alike.
#[test]
fn a_same_key_is_drawn_on_its_transition_and_its_arcs_are_plain() {
    let mut yard = NetBuilder::new();
    let bay = yard.place::<(String, i64)>("Bay");
    yard.key(bay, "name", |(name, _): &(String, i64)| name.clone());
    yard.port(bay);
    let yard = yard.build().unwrap();

    let mut b = NetBuilder::new();
    let orders = b.place::<(String, i64)>("Orders");
    let couriers = b.place::<(String, i64)>("Couriers");
    b.key(orders, "courier", |(courier, _): &(String, i64)| {
        courier.clone()
    });
    b.key(couriers, "name", |(name, _): &(String, i64)| name.clone());
    let yard = b.subnet_place("Yard", yard);
    let bay = b.port_of::<(String, i64)>(yard, "Bay");
    b.transition(
        "Load",
        (
            TakeArc::new(orders).named("order"),
            TakeArc::new(couriers).named("courier"),
        ),
        (couriers.named("courier"),),
        |_: Lent<(String, i64)>, courier: Lent<(String, i64)>| {
            ((courier.0.clone(), courier.1 + 1),)
        },
    )
    .guard(Guard::same_key(("order", "courier"), ("courier", "name")));
    b.transition(
        "Call",
        (
            ReadArc::new(bay).named("bay"),
            TakeArc::new(orders).named("order"),
        ),
        (orders.named("order").passing_on("order"),),
        |_: &(String, i64), order: Lent<(String, i64)>| (order.pass_on(),),
    )
    .guard(Guard::same_key(("bay", "name"), ("order", "courier")));
    let net = b.build().unwrap();
    let text = dot(&net);

    assert!(
        text.contains("  p1 -> t0 [color=black, penwidth=1];\n"),
        "{text}"
    );
    assert!(
        text.contains(r#"label="Load\n[order.courier = courier.name]""#),
        "{text}"
    );
    assert!(
        text.contains(r#"label="Call\n[bay.name = order.courier]""#),
        "{text}"
    );
    assert_eq!(text, dot(&net.snapshot().unwrap()));
}

#[test]
fn parameters_are_a_last_label_line_of_their_names_in_angle_brackets() {
    let mut b = NetBuilder::new();
    let urls = b.place::<String>("Urls");
    let pages = b.place::<String>("Pages");
    b.param("site", String::from("elsewhere"));
    b.param("factors", vec![1_u32]);
    b.transition(
        "Fetch",
        (
            TakeArc::new(urls).named("urls"),
            Param::<String>::named("site"),
            Param::<Vec<u32>>::named("factors"),
        ),
        (pages.named("pages"),),
        |url: Lent<String>, site: String, factors: Vec<u32>| {
            (format!("{}/{}/{}", *url, site, factors.len()),)
        },
    );
    let net = b.build().expect("the net builds");

    let line = lines_for(&dot(&net), "t0")[0].to_owned();
    assert!(
        line.ends_with(
            "label=\"Fetch\\n<site, factors>\", tooltip=\"Fetch: the transition's name\\n\
             <site, factors>: parameters the transition function reads\"];"
        ),
        "the names, in the function's order: {line}",
    );
    // A parameter is not an arc: the transition still has exactly two.
    assert_eq!(dot(&net).matches(" -> ").count(), 2);
    // And the value is never printed.
    assert!(!dot(&net).contains("elsewhere"));
}

/// Two parameters of one type are two names; a parameter that only the
/// guard asks for is not on the line, which lists what the transition
/// function is handed, and a transition function handed none has no line.
/// The guard keeps the square brackets.
#[test]
fn two_parameters_of_one_type_are_two_names_and_a_guard_s_alone_are_not_drawn() {
    let mut b = NetBuilder::new();
    let readings = b.place::<f64>("Readings");
    let kept = b.place::<f64>("Kept");
    b.param("lower", 1.0_f64);
    b.param("upper", 9.0_f64);
    b.param("paused", false);
    // One guard, so one function, on both transitions.
    let running = Guard::function("running", ("paused",), |paused: &bool| !*paused);
    b.transition(
        "Clamp",
        (
            TakeArc::new(readings).named("reading"),
            Param::<f64>::named("lower"),
            Param::<f64>::named("upper"),
        ),
        (kept.named("kept"),),
        |reading: Lent<f64>, lower: f64, upper: f64| (reading.clamp(lower, upper),),
    )
    .guard(running.clone());
    b.transition(
        "Pass",
        (TakeArc::new(kept).named("kept"),),
        (),
        |_: Lent<f64>| (),
    )
    .guard(running);
    let net = b.build().expect("the net builds");
    let text = dot(&net);
    assert!(
        text.contains(r#"label="Clamp\n[running]\n<lower, upper>""#),
        "{text}"
    );
    assert!(text.contains(r#"label="Pass\n[running]""#), "{text}");
    assert!(!text.contains("<paused>"), "{text}");
    // Graphviz reads the angle brackets as text in a plain label, and
    // draws them.
    let Some(svg) = graphviz_svg(&text) else {
        eprintln!("dot is not installed; skipped");
        return;
    };
    assert!(svg.contains("&lt;lower, upper&gt;"), "{svg}");
}

/// A transition's auto-concurrency above 1 is drawn as `×3`, a line of its
/// own straight after the name and before the guard and the parameters; at
/// 1 nothing is drawn. The node's tooltip has a line for each row of the
/// box, in its order, each starting with what the row shows and saying
/// what it is, and no line for a row the box lacks.
#[test]
fn auto_concurrency_above_one_is_drawn_straight_after_the_name() {
    let mut b = NetBuilder::new();
    let orders = b.place::<f64>("Orders");
    let plates = b.place::<f64>("Plates");
    b.param("rush", false);
    let open = Guard::function("open", ("rush",), |rush: &bool| !*rush);
    b.transition(
        "Cook",
        (
            TakeArc::new(orders).named("order"),
            Param::<bool>::named("rush"),
        ),
        (plates.named("plate").passing_on("order"),),
        |order: Lent<f64>, _: bool| (order.pass_on(),),
    )
    .guard(open.clone())
    .auto_concurrency(3);
    b.transition(
        "Serve",
        (TakeArc::new(plates).named("plate"),),
        (),
        |_: Lent<f64>| (),
    )
    .guard(open)
    .auto_concurrency(1);
    let net = b.build().expect("the net builds");
    let text = dot(&net);
    assert!(
        text.contains(r#"label="Cook\n×3\n[open]\n<rush>""#),
        "{text}"
    );
    assert!(text.contains(r#"label="Serve\n[open]""#), "{text}");
    assert!(
        text.contains(concat!(
            r#"label="Cook\n×3\n[open]\n<rush>", tooltip="Cook: the transition's name\n"#,
            r#"×3: auto-concurrency, up to 3 firings reserved, in flight or between tries at once\n"#,
            r#"[open]: guard, which must pass for the transition to be enabled\n"#,
            r#"<rush>: parameters the transition function reads"];"#,
        )),
        "{text}"
    );
    assert!(
        text.contains(concat!(
            r#"label="Serve\n[open]", tooltip="Serve: the transition's name\n"#,
            r#"[open]: guard, which must pass for the transition to be enabled"];"#,
        )),
        "{text}"
    );
    // Graphviz keeps the tooltip, one line to a row, as the node's title.
    let Some(svg) = graphviz_svg(&text) else {
        eprintln!("dot is not installed; skipped");
        return;
    };
    assert!(
        svg.contains(
            "xlink:title=\"Cook: the transition&#39;s name&#10;\
             ×3: auto&#45;concurrency, up to 3 firings reserved, in flight or between tries at once&#10;\
             [open]: guard, which must pass for the transition to be enabled&#10;\
             &lt;rush&gt;: parameters the transition function reads\""
        ),
        "{svg}"
    );
}

/// A transition whose function has a placement function draws it by its
/// name, `placement route`, straight after its guard, beside the
/// parameters' line; one without draws no such row.
#[test]
fn a_placement_function_is_drawn_by_its_name_after_the_guard() {
    let mut b = NetBuilder::new();
    let orders = b.place::<f64>("Orders");
    let small = b.place::<f64>("Small");
    let large = b.place::<f64>("Large");
    b.param("rush", false);
    let (to_small, to_large) = (
        small.named("small").at_most(1),
        large.named("large").at_most(1),
    );
    let (small_arc, large_arc) = (to_small.arc_ref(), to_large.arc_ref());
    b.transition(
        "Sort",
        (
            TakeArc::new(orders).named("order"),
            Param::<bool>::named("rush"),
        ),
        (to_small, to_large),
        (|order: Lent<f64>, _: bool| *order).placement_function("route", move |order: f64| {
            Placement::new().along(if order < 5.0 { &small_arc } else { &large_arc }, order)
        }),
    )
    .guard(Guard::function("open", ("rush",), |rush: &bool| !*rush));
    b.transition(
        "Serve",
        (TakeArc::new(small).named("plate"),),
        (),
        |_: Lent<f64>| (),
    );
    let net = b.build().expect("the net builds");
    let text = dot(&net);
    assert!(
        text.contains(concat!(
            r#"label="Sort\n[open]\nplacement route\n<rush>", tooltip="Sort: the transition's name\n"#,
            r#"[open]: guard, which must pass for the transition to be enabled\n"#,
            r#"placement route: placement function, which says along which output arc each token "#,
            r#"goes and in what order they land\n"#,
            r#"<rush>: parameters the transition function reads"];"#,
        )),
        "{text}"
    );
    assert!(
        text.contains(r#"label="Serve", tooltip="Serve: the transition's name"];"#),
        "{text}"
    );
}

/// How many calls of a transition's function count for each thread is a
/// row when it is not 1, straight after the auto-concurrency and before
/// the priority.
#[test]
fn per_thread_is_drawn_after_the_auto_concurrency_and_before_the_priority() {
    let mut b = NetBuilder::new();
    let urls = b.place::<u32>("Urls");
    b.transition(
        "Fetch",
        (TakeArc::new(urls).named("url"),),
        (),
        |_: Lent<u32>| (),
    )
    .auto_concurrency(3)
    .per_thread(10)
    .priority(5.0);
    b.transition(
        "Drop",
        (TakeArc::new(urls).named("url"),),
        (),
        |_: Lent<u32>| (),
    );
    let net = b.build().expect("the net builds");
    let text = dot(&net);
    assert!(
        text.contains(concat!(
            r#"label="Fetch\n×3\n10 per thread\npriority 5", "#,
            r#"tooltip="Fetch: the transition's name\n"#,
            r#"×3: auto-concurrency, up to 3 firings reserved, in flight or between tries at once\n"#,
            r#"10 per thread: 10 calls of its transition function count as one thread against "#,
            r#"the thread limit, "#,
            r#"each running on a thread of its own\n"#,
            r#"priority 5: holds back transitions of lower priority in this net"];"#,
        )),
        "{text}"
    );
    assert!(
        text.contains(r#"label="Drop", tooltip="#),
        "1 draws nothing: {text}"
    );
    assert_eq!(text, dot(&net.snapshot().expect("a snapshot")));
}

/// A net that departs from the default way of settling a conflict says so
/// in one caption line under it: its selector by name, or else its
/// tie-break; first declared with no selector draws none.
#[test]
fn a_net_that_settles_a_conflict_its_own_way_has_a_caption_under_it() {
    use petritype::{Offered, Selector, TieBreak};

    let drawn = |tie_break: TieBreak, selector: bool| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let sorted = b.place::<u32>("Sorted");
        let sorting = b.group("Sorting");
        b.in_group(sorting, inbox);
        for name in ["Accept", "Reject"] {
            b.transition(
                name,
                (TakeArc::new(inbox).named("inbox"),),
                (sorted.named("sorted").passing_on("inbox"),),
                |n: Lent<u32>| (n.pass_on(),),
            );
        }
        b.tie_break(tie_break);
        if selector {
            b.selector(Selector::function(
                "prefer_reject",
                (),
                |offered: &[Offered]| offered.last().map(|offered| offered.transition),
            ));
        }
        let net = b.build().expect("the net builds");
        let text = dot(&net);
        assert_eq!(text, dot(&net.snapshot().expect("a snapshot")));
        text
    };
    let caption = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|line| line.starts_with("  label=") || line.starts_with("  labelloc="))
            .map(str::to_owned)
            .collect()
    };
    assert!(caption(&drawn(TieBreak::FirstDeclared, false)).is_empty());
    assert_eq!(
        caption(&drawn(TieBreak::LastDeclared, false)),
        [r#"  label="ties: last declared";"#, "  labelloc=b;"]
    );
    assert_eq!(
        caption(&drawn(TieBreak::RoundRobin, false)),
        [r#"  label="ties: round robin";"#, "  labelloc=b;"]
    );
    for tie_break in [TieBreak::FirstDeclared, TieBreak::RoundRobin] {
        assert_eq!(
            caption(&drawn(tie_break, true)),
            [r#"  label="selector: prefer_reject";"#, "  labelloc=b;"],
            "the selector alone, its tie-break not being used"
        );
    }
    // After the groups, so that no frame takes the caption for its title.
    let text = drawn(TieBreak::RoundRobin, false);
    let frame = text.find("subgraph cluster_0").expect("the group's frame");
    let under = text.find("ties: round robin").expect("the caption");
    assert!(frame < under, "{text}");
    assert!(
        text.ends_with("  label=\"ties: round robin\";\n  labelloc=b;\n}\n"),
        "{text}"
    );
    let Some(svg) = graphviz_svg(&text) else {
        eprintln!("dot is not installed; skipped");
        return;
    };
    assert!(svg.contains(">ties: round robin</text>"), "{svg}");
    assert_eq!(svg.matches(">Sorting</text>").count(), 1, "{svg}");
}

#[test]
fn the_header_carries_the_layout_and_the_graph_name() {
    let (net, _double) = chain();
    let style = Style {
        rankdir: RankDir::LR,
        graph_name: String::from("a \"named\" net"),
        ..Style::default()
    };
    let text = dot_with(&net, &style);

    assert!(text.starts_with(concat!(
        "digraph \"a \\\"named\\\" net\" {\n",
        "  rankdir=LR;\n",
        "  node [fontname=\"Helvetica\"];\n",
    )));
    assert_eq!(dot(&net).lines().next(), Some("digraph \"petritype\" {"));
}

#[test]
fn a_net_with_no_transitions_still_renders() {
    let mut b = NetBuilder::new();
    let _empty: PlaceRef<u32> = b.place::<u32>("Empty");
    let net = b.build().expect("a net of one place is a net");

    assert_eq!(
        dot(&net),
        concat!(
            "digraph \"petritype\" {\n",
            "  rankdir=TB;\n",
            "  node [fontname=\"Helvetica\"];\n",
            "  p0 [shape=oval, style=filled, fillcolor=deepskyblue, color=black, penwidth=1, label=\"Empty\"];\n",
            "}\n",
        ),
    );
}

#[test]
fn a_net_with_no_subnet_places_renders_as_it_did_before_them() {
    // Every kind of arc, a firing outlined, left to right: the text the
    // commit before subnet places came to this crate wrote, word for word,
    // but for the head label an output arc that passes on has had since.
    // The firing takes 3, the front of `Inbox`, and leaves 6.
    let (mut net, _inbox) = every_arc_kind(&[3, 6], &[4, 5]);
    let scale = fire_and_wait(&mut net, None).expect("Scale fires");
    // Outlined as the firing's one event was then: the places it took from
    // and those it produced into. A firing now logs two events, neither of
    // which names both.
    let place = |name: &str| net.place_named(name).expect("the place");
    let style = Style {
        rankdir: RankDir::LR,
        highlight: Some(Highlight {
            transition: scale,
            places: ["Inbox", "Batch", "Out", "Spare"].map(place).to_vec(),
            failed: false,
        }),
        ..Style::default()
    };
    assert_eq!(
        dot_with(&net, &style),
        concat!(
            "digraph \"petritype\" {\n",
            "  rankdir=LR;\n",
            "  node [fontname=\"Helvetica\"];\n",
            "  p0 [shape=oval, style=filled, fillcolor=deepskyblue, color=magenta, penwidth=2, label=\"Inbox\\n6\"];\n",
            "  p1 [shape=oval, style=filled, fillcolor=deepskyblue, color=magenta, penwidth=2, label=\"Batch\"];\n",
            "  p2 [shape=oval, style=filled, fillcolor=deepskyblue, color=black, penwidth=1, label=\"Config\\nCfg(2)\"];\n",
            "  p3 [shape=oval, style=filled, fillcolor=deepskyblue, color=black, penwidth=1, label=\"Tally\\nTally(0)\"];\n",
            "  p4 [shape=oval, style=filled, fillcolor=deepskyblue, color=magenta, penwidth=2, label=\"Out\\n6\"];\n",
            "  p5 [shape=oval, style=filled, fillcolor=deepskyblue, color=magenta, penwidth=2, label=\"Spare\\n4\\n5\"];\n",
            "  t0 [shape=box, style=filled, fillcolor=lightgreen, color=magenta, penwidth=3, label=\"Scale\", tooltip=\"Scale: the transition's name\"];\n",
            "  p0 -> t0 [color=magenta, penwidth=2];\n",
            "  p1 -> t0 [color=magenta, penwidth=2, dir=both, arrowtail=box];\n",
            "  p2 -> t0 [style=dashed, color=dimgray, arrowhead=normal, penwidth=1];\n",
            "  p3 -> t0 [style=dotted, color=dimgray, arrowhead=normal, penwidth=1];\n",
            "  t0 -> p4 [color=magenta, penwidth=2];\n",
            "  t0 -> p5 [color=magenta, penwidth=2, headlabel=\"passes on batch\"];\n",
            "}\n",
        ),
    );
}

// ----- subnet places -------------------------------------------------------

/// A level: `Lobby -> Fight -> Arena -> Rest -> Exit Hall`, whose lobby and
/// exit hall are its ports, the lobby holding `heroes`.
fn level(heroes: &[u32]) -> Net {
    let mut b = NetBuilder::new();
    let lobby = b.place::<u32>("Lobby");
    let arena = b.place::<u32>("Arena");
    let exit = b.place::<u32>("Exit Hall");
    b.port(lobby);
    b.port(exit);
    b.seed(lobby, heroes.to_vec());
    b.transition(
        "Fight",
        (TakeArc::new(lobby).named("lobby"),),
        (arena.named("arena").passing_on("lobby"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    b.transition(
        "Rest",
        (TakeArc::new(arena).named("arena"),),
        (exit.named("exit").passing_on("arena"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    b.build().expect("the level builds")
}

/// `Door -> Enter -> Level 3 [Lobby | Exit Hall] -> Leave -> Out`, with one
/// hero at the door and two in the lobby, each there from the start: the
/// world is encapsulated, as every net not declared exposed is, so from outside it
/// takes nothing at the level's ports. Returns the subnet place too.
fn world() -> (Net, petritype::PlaceId) {
    let mut b = NetBuilder::new();
    let door = b.place::<u32>("Door");
    let level_3 = b.subnet_place("Level 3", level(&[2, 3]));
    let lobby = b.port_of::<u32>(level_3, "Lobby");
    let exit = b.port_of::<u32>(level_3, "Exit Hall");
    let out = b.place::<u32>("Out");
    b.seed(door, [1]);
    b.transition(
        "Enter",
        (TakeArc::new(door).named("door"),),
        (lobby.named("lobby").passing_on("door"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    b.transition(
        "Leave",
        (TakeArc::new(exit).named("exit"),),
        (out.named("out").passing_on("exit"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    let net = b.build().expect("the world builds");
    (net, level_3.id())
}

#[test]
fn a_subnet_place_is_one_box_with_a_cell_per_port() {
    let (net, _level) = world();

    // The ports, places 2 and 3 of the world, are cells of p1, not nodes.
    assert_eq!(
        dot(&net),
        concat!(
            "digraph \"petritype\" {\n",
            "  rankdir=TB;\n",
            "  node [fontname=\"Helvetica\"];\n",
            "  p0 [shape=oval, style=filled, fillcolor=deepskyblue, color=black, penwidth=1, label=\"Door\\n1\"];\n",
            "  p1 [shape=Mrecord, style=filled, fillcolor=lightskyblue, color=black, penwidth=1, label=\"{Level 3|{<port0> Lobby\\n2|<port1> Exit Hall\\n0}}\"];\n",
            "  p4 [shape=oval, style=filled, fillcolor=deepskyblue, color=black, penwidth=1, label=\"Out\"];\n",
            "  t0 [shape=box, style=filled, fillcolor=lightgreen, color=black, penwidth=1, label=\"Enter\", tooltip=\"Enter: the transition's name\"];\n",
            "  t1 [shape=box, style=filled, fillcolor=lightgreen, color=black, penwidth=1, label=\"Leave\", tooltip=\"Leave: the transition's name\"];\n",
            "  p0 -> t0 [color=black, penwidth=1];\n",
            "  t0 -> p1 [color=black, penwidth=1, headlabel=\"passes on door\", headport=port0];\n",
            "  p1 -> t1 [color=black, penwidth=1, tailport=port1];\n",
            "  t1 -> p4 [color=black, penwidth=1, headlabel=\"passes on exit\"];\n",
            "}\n",
        ),
    );
}

/// `Watch` reads the whole level, and `Enter` puts at a port of it.
#[test]
fn a_drawing_ends_the_arc_at_the_head_of_the_subnet() {
    let drawn = |reads: bool| {
        let mut b = NetBuilder::new();
        let door = b.place::<u32>("Door");
        let level_3 = b.subnet_place("Level 3", level(&[]));
        let lobby = b.port_of::<u32>(level_3, "Lobby");
        b.transition(
            "Enter",
            (TakeArc::new(door).named("door"),),
            (lobby.named("lobby").passing_on("door"),),
            |n: Lent<u32>| (n.pass_on(),),
        );
        if reads {
            let arc = ReadArc::new(level_3).filter(Filter::equal("quiescent", true));
            b.transition("Watch", (arc.named("level"),), (), |_: &Net| {});
        }
        dot(&b.build().expect("the world builds"))
    };
    let text = drawn(true);
    let whole = lines_for(&text, "p1 [");
    assert!(
        whole[0].contains("{<whole> Level 3|{<port0> Lobby"),
        "{whole:?}"
    );
    let watch = lines_for(&text, "p1 -> t1 ");
    assert_eq!(watch.len(), 1, "{text}");
    assert!(watch[0].contains("tailport=whole"), "{watch:?}");
    assert!(lines_for(&text, "t0 -> p1 ")[0].contains("headport=port0"));
    let without = lines_for(&drawn(false), "p1 [")[0].to_owned();
    assert!(without.contains("label=\"{Level 3|"), "{without}");
}

#[test]
fn a_snapshot_draws_a_subnet_place_as_its_net_does() {
    let (net, _level) = world();
    let snapshot = net.snapshot().expect("the world snapshots");
    assert_eq!(dot(&net), dot(&snapshot));
}

#[test]
fn with_tokens_hidden_a_cell_shows_its_port_s_name_alone() {
    let (net, _level) = world();
    let style = Style {
        show_tokens: false,
        ..Style::default()
    };
    let text = dot_with(&net, &style);
    assert!(
        lines_for(&text, "p1 [")[0]
            .ends_with("label=\"{Level 3|{<port0> Lobby|<port1> Exit Hall}}\"];")
    );
}

#[test]
fn a_firing_into_a_port_outlines_the_box_and_the_arc_to_its_cell() {
    let (mut net, _level) = world();
    net.record_events(true);
    net.drain_events().for_each(drop);
    // Named: the net's own choice, but the level inside has a firing to
    // offer too, and an unnamed fire takes turns with it.
    let enter = net.transition_named("Enter").expect("Enter");
    fire_and_wait(&mut net, enter).expect("Enter fires");
    let landed = net
        .drain_events()
        .next_back()
        .expect("the firing's landing");
    assert!(matches!(landed, Event::Landed { .. }));
    let style = Style {
        highlight: Highlight::from_event(&landed),
        ..Style::default()
    };
    let text = dot_with(&net, &style);

    assert!(lines_for(&text, "p1 [")[0].contains("color=magenta, penwidth=2"));
    assert!(lines_for(&text, "p1 [")[0].contains("<port0> Lobby\\n3|<port1> Exit Hall\\n0"));
    assert!(text.contains(
        "  t0 -> p1 [color=magenta, penwidth=2, headlabel=\"passes on door\", headport=port0];"
    ));
    assert!(text.contains("  p1 -> t1 [color=black, penwidth=1, tailport=port1];"));
}

#[test]
fn an_arc_of_any_kind_on_a_port_keeps_its_attributes_and_ends_at_the_cell() {
    let mut b = NetBuilder::new();
    let level_3 = b.subnet_place("Level 3", level(&[]));
    let lobby = b.port_of::<u32>(level_3, "Lobby");
    let exit = b.port_of::<u32>(level_3, "Exit Hall");
    let seen = b.place::<u32>("Seen");
    let all = b.place::<u32>("All");
    b.transition(
        "Peek",
        (ReadArc::new(lobby).named("lobby"),),
        (seen.named("seen"),),
        |n: &u32| (*n,),
    );
    b.transition(
        "Sweep",
        (ResetArc::new(exit).named("exit"),),
        (all.named("all"),),
        |n: Vec<Lent<u32>>| (n.len() as u32,),
    );
    let net = b.build().expect("the net builds");
    let text = dot(&net);

    assert!(text.contains(
        "  p0 -> t0 [style=dotted, color=dimgray, arrowhead=normal, penwidth=1, tailport=port0];"
    ));
    assert!(text.contains(
        "  p0 -> t1 [color=black, penwidth=1, dir=both, arrowtail=obox, tailport=port1];"
    ));
    assert!(text.contains("  t0 -> p3 [color=black, penwidth=1];"));
}

#[test]
fn a_subnet_place_s_names_are_escaped_for_a_record() {
    let mut b = NetBuilder::new();
    let gate = b.place::<u32>("\"Gate\" <1>");
    let drive = b.place::<u32>(r"C:\in");
    b.port(gate);
    b.port(drive);
    let wing = b.build().expect("the wing builds");
    let mut b = NetBuilder::new();
    let _wing = b.subnet_place("Wing {A|B}", wing);
    let net = b.build().expect("the net builds");

    assert_eq!(
        lines_for(&dot(&net), "p0 [")[0].trim_start(),
        concat!(
            "p0 [shape=Mrecord, style=filled, fillcolor=lightskyblue, color=black, penwidth=1, ",
            r#"label="{Wing \{A\|B\}|{<port0> \"Gate\" \<1\>\n0|<port1> C:\\in\n0}}"];"#,
        ),
    );
}

#[test]
fn a_subnet_place_with_no_ports_is_a_box_with_its_title() {
    let mut b = NetBuilder::new();
    let _sealed = b.subnet_place("Sealed", level_without_ports());
    let net = b.build().expect("the net builds");
    assert!(lines_for(&dot(&net), "p0 [")[0].ends_with("label=\"{Sealed}\"];"));
}

/// A net with one place and no ports.
fn level_without_ports() -> Net {
    let mut b = NetBuilder::new();
    let _inside: PlaceRef<u32> = b.place::<u32>("Inside");
    b.build().expect("the level builds")
}

/// In the drawing of the encapsulated net that marks it, a port is one dotted
/// ring, and its other places are plain.
#[test]
fn in_a_subnet_s_own_drawing_a_port_is_one_dotted_ring() {
    let (net, level_3) = world();
    let inside = net.subnet(level_3).expect("a subnet place");
    assert!(inside.is_encapsulated());
    let text = dot(inside);

    assert_eq!(
        lines_for(&text, "p0 [")[0].trim_start(),
        "p0 [shape=oval, style=\"filled,dotted\", fillcolor=deepskyblue, color=black, \
         penwidth=1, label=\"Lobby\\n2\\n3\"];"
    );
    assert_eq!(
        lines_for(&text, "p1 [")[0].trim_start(),
        "p1 [shape=oval, style=filled, fillcolor=deepskyblue, color=black, penwidth=1, \
         label=\"Arena\"];"
    );
    assert_eq!(
        lines_for(&text, "p2 [")[0].trim_start(),
        "p2 [shape=oval, style=\"filled,dotted\", fillcolor=deepskyblue, color=black, \
         penwidth=1, label=\"Exit Hall\"];"
    );
    assert!(!text.contains("peripheries"), "{text}");
    // The subnet's own arcs are plain: there are no cells inside it.
    assert!(text.contains("  p0 -> t0 [color=black, penwidth=1];"));
}

/// A highlight recolours a port and keeps its dots: it changes only `color`
/// and `penwidth`.
#[test]
fn a_highlighted_port_keeps_its_dots() {
    let mut net = level(&[2]);
    net.record_events(true);
    net.drain_events().for_each(drop);
    fire_and_wait(&mut net, None).expect("Fight fires");
    let events: Vec<Event> = net.drain_events().collect();
    let [launched, landed] = &events[..] else {
        panic!("a firing logs two events: {events:?}")
    };
    let outlined = |event: &Event| {
        let style = Style {
            highlight: Highlight::from_event(event),
            ..Style::default()
        };
        dot_with(&net, &style)
    };
    // The launch outlines the port it took from, the landing the arena.
    let text = outlined(launched);
    assert_eq!(
        lines_for(&text, "p0 [")[0].trim_start(),
        "p0 [shape=oval, style=\"filled,dotted\", fillcolor=deepskyblue, color=magenta, \
         penwidth=2, label=\"Lobby\"];"
    );
    assert!(
        lines_for(&outlined(landed), "p1 [")[0]
            .contains("style=filled, fillcolor=deepskyblue, color=magenta, penwidth=2")
    );
    assert!(
        lines_for(&text, "p2 [")[0]
            .contains("style=\"filled,dotted\", fillcolor=deepskyblue, color=black, penwidth=1")
    );
}

// ----- groups ---------------------------------------------------------------------

/// A hike: `Energy`, in no group, which `Fund Walk` (in `Walk`) and `Eat`
/// (in `Eat`) both take and put back; `Trail` and `Walked` in `Walk`,
/// `Pack` in `Eat`, `Rest` in no group, and an empty group, `Later`,
/// declared between the two others. Not the hike example's net: this one
/// has the empty group and the transition in no group that the drawing
/// must handle.
fn hike() -> Net {
    let mut b = NetBuilder::new();
    let walk = b.group("Walk");
    let _later = b.group("Later");
    let eat = b.group("Eat");
    let energy = b.place::<u32>("Energy");
    let trail = b.place::<u32>("Trail");
    let pack = b.place::<u32>("Pack");
    let walked = b.place::<u32>("Walked");
    b.in_group(walk, trail);
    b.in_group(eat, pack);
    b.in_group(walk, walked);
    b.seed(energy, [3]);
    b.seed(trail, [1]);
    b.seed(pack, [2]);
    b.transition(
        "Fund Walk",
        (
            TakeArc::new(trail).named("trail"),
            TakeArc::new(energy).named("energy"),
        ),
        (
            walked.named("walked").passing_on("trail"),
            energy.named("energy"),
        ),
        |leg: Lent<u32>, energy: Lent<u32>| (leg.pass_on(), *energy - 1),
    )
    .group(walk);
    b.transition(
        "Eat",
        (
            TakeArc::new(pack).named("pack"),
            TakeArc::new(energy).named("energy"),
        ),
        (energy.named("energy"),),
        |meal: Lent<u32>, energy: Lent<u32>| (*energy + *meal,),
    )
    .group(eat);
    b.transition(
        "Rest",
        (TakeArc::new(walked).named("walked"),),
        (),
        |_: Lent<u32>| {},
    );
    b.build().expect("the hike builds")
}

#[test]
fn each_group_is_a_dotted_cluster_in_declared_order() {
    // The nodes in no group first, at the top level, then each group's
    // places and transitions in its cluster; the empty group's cluster
    // holds nothing, which Graphviz does not draw. Every node keeps its id.
    assert_eq!(
        dot(&hike()),
        concat!(
            "digraph \"petritype\" {\n",
            "  rankdir=TB;\n",
            "  node [fontname=\"Helvetica\"];\n",
            "  p0 [shape=oval, style=filled, fillcolor=deepskyblue, color=black, penwidth=1, label=\"Energy\\n3\"];\n",
            "  t2 [shape=box, style=filled, fillcolor=lightgreen, color=black, penwidth=1, label=\"Rest\", tooltip=\"Rest: the transition's name\"];\n",
            "  subgraph cluster_0 {\n",
            "    label=\"Walk\";\n",
            "    style=dotted;\n",
            "    p1 [shape=oval, style=filled, fillcolor=deepskyblue, color=black, penwidth=1, label=\"Trail\\n1\"];\n",
            "    p3 [shape=oval, style=filled, fillcolor=deepskyblue, color=black, penwidth=1, label=\"Walked\"];\n",
            "    t0 [shape=box, style=filled, fillcolor=lightgreen, color=black, penwidth=1, label=\"Fund Walk\", tooltip=\"Fund Walk: the transition's name\"];\n",
            "  }\n",
            "  subgraph cluster_1 {\n",
            "    label=\"Later\";\n",
            "    style=dotted;\n",
            "  }\n",
            "  subgraph cluster_2 {\n",
            "    label=\"Eat\";\n",
            "    style=dotted;\n",
            "    p2 [shape=oval, style=filled, fillcolor=deepskyblue, color=black, penwidth=1, label=\"Pack\\n2\"];\n",
            "    t1 [shape=box, style=filled, fillcolor=lightgreen, color=black, penwidth=1, label=\"Eat\", tooltip=\"Eat: the transition's name\"];\n",
            "  }\n",
            "  p1 -> t0 [color=black, penwidth=1];\n",
            "  p0 -> t0 [color=black, penwidth=1];\n",
            "  t0 -> p3 [color=black, penwidth=1, headlabel=\"passes on trail\"];\n",
            "  t0 -> p0 [color=black, penwidth=1];\n",
            "  p2 -> t1 [color=black, penwidth=1];\n",
            "  p0 -> t1 [color=black, penwidth=1];\n",
            "  t1 -> p0 [color=black, penwidth=1];\n",
            "  p3 -> t2 [color=black, penwidth=1];\n",
            "}\n",
        ),
    );
}

#[test]
fn a_snapshot_draws_the_groups_as_its_net_does() {
    let net = hike();
    assert_eq!(dot(&net), dot(&net.snapshot().expect("the hike snapshots")));
}

#[test]
fn a_node_in_a_frame_is_drawn_as_it_is_outside_one() {
    // A firing outlined, a switch off, tokens hidden: each node line inside
    // a cluster is the line the same node has in the same net with no
    // groups, indented once more.
    let mut grouped = hike();
    grouped.record_events(true);
    fire_and_wait(&mut grouped, None).expect("Fund Walk fires");
    let launched = grouped.drain_events().next().expect("the firing's launch");
    assert!(matches!(launched, Event::Launched { .. }));
    let eat = grouped.transition_named("Eat").unwrap();
    grouped.switch_off(eat).unwrap();
    let style = Style {
        show_tokens: false,
        highlight: Highlight::from_event(&launched),
        ..Style::default()
    };
    let text = dot_with(&grouped, &style);
    assert!(text.contains(
        "    p1 [shape=oval, style=filled, fillcolor=deepskyblue, color=magenta, penwidth=2, label=\"Trail\"];\n"
    ));
    assert!(text.contains(
        "    t0 [shape=box, style=filled, fillcolor=lightgreen, color=magenta, penwidth=3, label=\"Fund Walk\", tooltip=\"Fund Walk: the transition's name\"];\n"
    ));
    assert!(text.contains(
        "    t1 [shape=box, style=\"filled,dashed\", fillcolor=lightgray, color=black, penwidth=1, label=\"Eat\", tooltip=\"Eat: the transition's name\"];\n"
    ));
    assert!(text.contains("  p1 -> t0 [color=magenta, penwidth=2];\n"));
}

#[test]
fn a_group_s_name_is_escaped_for_dot() {
    let mut b = NetBuilder::new();
    let odd = b.group("Walk \"fast\"\\slow\nnow");
    let trail = b.place::<u32>("Trail");
    b.in_group(odd, trail);
    let net = b.build().expect("no character means anything");
    assert!(
        dot(&net).contains("    label=\"Walk \\\"fast\\\"\\\\slow\\nnow\";\n"),
        "{}",
        dot(&net)
    );
}

#[test]
fn a_subnet_place_in_a_group_is_drawn_inside_its_frame() {
    // The world of the subnet tests with its door, its level and its
    // `Enter` in `Walk`: the box is drawn in the frame, its ports are
    // still cells of the box, and an arc on a port still ends at its cell.
    let mut b = NetBuilder::new();
    let walk = b.group("Walk");
    let door = b.place::<u32>("Door");
    let level_3 = b.subnet_place("Level 3", level(&[]));
    let lobby = b.port_of::<u32>(level_3, "Lobby");
    let exit = b.port_of::<u32>(level_3, "Exit Hall");
    let out = b.place::<u32>("Out");
    b.in_group(walk, door);
    b.in_group(walk, level_3);
    b.seed(door, [1]);
    b.transition(
        "Enter",
        (TakeArc::new(door).named("door"),),
        (lobby.named("lobby").passing_on("door"),),
        |n: Lent<u32>| (n.pass_on(),),
    )
    .group(walk);
    b.transition(
        "Leave",
        (TakeArc::new(exit).named("exit"),),
        (out.named("out").passing_on("exit"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    let net = b.build().expect("the world builds");

    assert_eq!(
        dot(&net),
        concat!(
            "digraph \"petritype\" {\n",
            "  rankdir=TB;\n",
            "  node [fontname=\"Helvetica\"];\n",
            "  p4 [shape=oval, style=filled, fillcolor=deepskyblue, color=black, penwidth=1, label=\"Out\"];\n",
            "  t1 [shape=box, style=filled, fillcolor=lightgreen, color=black, penwidth=1, label=\"Leave\", tooltip=\"Leave: the transition's name\"];\n",
            "  subgraph cluster_0 {\n",
            "    label=\"Walk\";\n",
            "    style=dotted;\n",
            "    p0 [shape=oval, style=filled, fillcolor=deepskyblue, color=black, penwidth=1, label=\"Door\\n1\"];\n",
            "    p1 [shape=Mrecord, style=filled, fillcolor=lightskyblue, color=black, penwidth=1, label=\"{Level 3|{<port0> Lobby\\n0|<port1> Exit Hall\\n0}}\"];\n",
            "    t0 [shape=box, style=filled, fillcolor=lightgreen, color=black, penwidth=1, label=\"Enter\", tooltip=\"Enter: the transition's name\"];\n",
            "  }\n",
            "  p0 -> t0 [color=black, penwidth=1];\n",
            "  t0 -> p1 [color=black, penwidth=1, headlabel=\"passes on door\", headport=port0];\n",
            "  p1 -> t1 [color=black, penwidth=1, tailport=port1];\n",
            "  t1 -> p4 [color=black, penwidth=1, headlabel=\"passes on exit\"];\n",
            "}\n",
        ),
    );
}

#[test]
fn a_subnet_s_own_drawing_has_its_own_groups() {
    let mut b = NetBuilder::new();
    let inside = b.group("Inside");
    let lobby = b.place::<u32>("Lobby");
    let arena = b.place::<u32>("Arena");
    b.port(lobby);
    b.in_group(inside, lobby);
    b.in_group(inside, arena);
    let level = b.build().expect("the level builds");
    let mut b = NetBuilder::new();
    let level_3 = b.subnet_place("Level 3", level);
    let net = b.build().expect("the world builds");

    let outside = dot(&net);
    assert!(!outside.contains("subgraph"), "{outside}");
    let text = dot(net.subnet(level_3.id()).expect("a subnet place"));
    assert!(text.contains(concat!(
        "  subgraph cluster_0 {\n",
        "    label=\"Inside\";\n",
        "    style=dotted;\n",
        "    p0 [shape=oval, style=\"filled,dotted\", fillcolor=deepskyblue, color=black, penwidth=1, label=\"Lobby\"];\n",
        "    p1 [shape=oval",
    )));
}

/// A read and a survey arc are dotted in grey: a read arc with a filter is
/// dashed in the same grey, and a survey arc has the hollow square of an
/// arc that reads every token, zero or more.
#[test]
fn read_arcs_are_dotted() {
    let mut b = NetBuilder::new();
    let limits = b.place::<(String, i64)>("Limits");
    let gauges = b.place::<(String, i64)>("Gauges");
    let notes = b.place::<(String, i64)>("Notes");
    b.key(gauges, "name", |(name, _): &(String, i64)| name.clone());
    b.transition(
        "Look",
        (
            ReadArc::new(limits).named("limits"),
            ReadArc::new(gauges)
                .filter(Filter::equal("name", "Oil"))
                .named("gauges"),
            SurveyArc::new(notes).named("notes"),
        ),
        (),
        |_: &(String, i64), _: &(String, i64), _: Vec<&(String, i64)>| {},
    );
    let text = dot(&b.build().unwrap());
    for line in [
        "  p0 -> t0 [style=dotted, color=dimgray, arrowhead=normal, penwidth=1];\n",
        "  p1 -> t0 [style=dashed, color=dimgray, arrowhead=normal, penwidth=1];\n",
        "  p2 -> t0 [style=dotted, color=dimgray, arrowhead=normal, penwidth=1, dir=both, arrowtail=obox];\n",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
}

/// An arc that names the places it reaches, which only an arc that takes
/// may, is drawn as any arc that takes; the place it takes from shows a
/// cell for each place a reach of its arcs names, in the order first named,
/// and each entry's arrows end there, each with what it passes on and its
/// number where that is not the default; and a net drawn on its own, such
/// as the net a token carries, dots its ports as a subnet's drawing does.
#[test]
fn an_arc_writes_the_ports_it_reaches_and_a_net_dots_its_ports() {
    let mut unit = NetBuilder::new();
    let orders_in = unit.place::<String>("Orders In");
    let shots_out = unit.place::<String>("Shots Out");
    unit.place::<String>("Notes");
    unit.port(orders_in);
    unit.port(shots_out);
    let unit = unit.build().unwrap();
    let dotted = dot(&unit);
    assert_eq!(
        dotted.matches("style=\"filled,dotted\"").count(),
        2,
        "the two trays, not the notes: {dotted}"
    );
    assert!(
        lines_for(&dotted, "p2 [")[0].contains("style=filled,"),
        "{dotted}"
    );
    assert!(!dotted.contains("peripheries"), "{dotted}");

    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders");
    let field = b.place_nested::<Net>("Field");
    let squads = b.place_nested::<Net>("Squads");
    b.seed(field, [unit]);
    b.transition(
        "Hand Over",
        (
            TakeArc::new(orders).named("orders"),
            TakeArc::new(field).reaching(["Orders In"]).named("field"),
            ResetArc::new(squads)
                .reaching(["Orders In", "Shots Out"])
                .named("squads"),
        ),
        (
            field.named("field").passing_on("field"),
            squads.named("squads").passing_on("squads"),
        ),
        |_: Lent<String>, field: Lent<Net>, squads: Vec<Lent<Net>>| {
            (field.pass_on(), squads.pass_on())
        },
    );
    let text = dot(&b.build().unwrap());
    for line in [
        "  p1 -> t0 [color=black, penwidth=1];\n",
        "  t0 -> p1 [color=black, penwidth=1, headlabel=\"0..any\", headport=reach0];\n",
        "  p2 -> t0 [color=black, penwidth=1, dir=both, arrowtail=obox];\n",
        "  t0 -> p2 [color=black, penwidth=1, headlabel=\"0..any\", headport=reach0];\n",
        "  t0 -> p2 [color=black, penwidth=1, headlabel=\"0..any\", headport=reach1];\n",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
    assert!(
        lines_for(&text, "p2 [")[0]
            .contains("shape=Mrecord, style=filled, fillcolor=deepskyblue, color=black, penwidth=1, label=\"{Squads|{<reach0> Orders In|<reach1> Shots Out}}\"];"),
        "{text}"
    );

    // Each entry: what it puts, `passes on <arc>` where it passes on, and
    // its number where it is not the default, which for an entry that
    // passes on is as many as that arc took; what it removes, its number
    // where it is not exactly one; a removal alone draws no arrow of what
    // is put.
    let mut b = NetBuilder::new();
    let riders = b.place::<String>("Riders");
    let stops = b.place_nested::<Net>("Stops");
    b.transition(
        "Board",
        (
            TakeArc::new(riders).named("rider"),
            TakeArc::new(stops)
                .reaching([
                    "Orders In".into(),
                    Reach::new("Seats").at_most(4),
                    Reach::new("Bays").passing_on("rider"),
                    Reach::new("Rows").passing_on("rider").at_least(0),
                    Reach::new("Notes").count(2),
                    Reach::new("Shots Out").removes_at_least(1),
                    Reach::new("Spare").removes(2),
                    Reach::new("Driver").removes(1).count(1),
                ])
                .named("bus"),
        ),
        (stops.named("bus").passing_on("bus"),),
        |_: Lent<String>, bus: Lent<Net>| (bus.pass_on(),),
    );
    let text = dot(&b.build().unwrap());
    let arrows: Vec<&str> = text
        .lines()
        .filter(|line| line.starts_with("  t0 -> p1 ") || line.contains("tailport=reach"))
        .collect();
    assert_eq!(
        arrows,
        [
            "  t0 -> p1 [color=black, penwidth=1, headlabel=\"0..any\", headport=reach0];",
            "  t0 -> p1 [color=black, penwidth=1, headlabel=\"0..4\", headport=reach1];",
            "  t0 -> p1 [color=black, penwidth=1, headlabel=\"passes on rider\", headport=reach2];",
            "  t0 -> p1 [color=black, penwidth=1, headlabel=\"passes on rider\\n0..as many as \
             rider\", headport=reach3];",
            "  t0 -> p1 [color=black, penwidth=1, headlabel=\"2\", headport=reach4];",
            "  p1 -> t0 [color=black, penwidth=1, taillabel=\"1..any\", tailport=reach5];",
            "  p1 -> t0 [color=black, penwidth=1, taillabel=\"2\", tailport=reach6];",
            "  t0 -> p1 [color=black, penwidth=1, headport=reach7];",
            "  p1 -> t0 [color=black, penwidth=1, tailport=reach7];",
            "  t0 -> p1 [color=black, penwidth=1, headlabel=\"passes on bus\"];",
        ],
        "{text}"
    );
    assert!(!text.contains("reaches"), "{text}");
}

/// Row 15 of the reach rules. The rank of taxis shows a cell for `Driver`
/// and one for `Log`; the entry that puts 1 into `Driver` and removes 1
/// draws an arrow to its cell and one from it, neither with a number; the
/// entry that removes at most 2 from `Log` draws one arrow from its cell,
/// with its number. No arc writes `reaches`, and none has a diamond.
#[test]
fn a_reach_is_drawn_as_arrows_to_and_from_the_cells_of_the_place_that_holds_the_nets() {
    let mut b = NetBuilder::new();
    let rank = b.place_nested::<Net>("Rank");
    let depot = b.place::<String>("Depot");
    b.transition(
        "Change shift",
        (
            TakeArc::new(rank)
                .reaching([
                    Reach::new("Driver").count(1).removes(1),
                    Reach::new("Log").removes_at_most(2),
                ])
                .named("taxi"),
            TakeArc::new(depot).named("driver"),
        ),
        (rank.named("taxi").passing_on("taxi"),),
        |taxi: Lent<Net>, _: Lent<String>| (taxi.pass_on(),),
    );
    let text = dot(&b.build().unwrap());
    assert_eq!(
        text,
        "digraph \"petritype\" {\n  \
         rankdir=TB;\n  \
         node [fontname=\"Helvetica\"];\n  \
         p0 [shape=Mrecord, style=filled, fillcolor=deepskyblue, color=black, penwidth=1, \
         label=\"{Rank|{<reach0> Driver|<reach1> Log}}\"];\n  \
         p1 [shape=oval, style=filled, fillcolor=deepskyblue, color=black, penwidth=1, \
         label=\"Depot\"];\n  \
         t0 [shape=box, style=filled, fillcolor=lightgreen, color=black, penwidth=1, \
         label=\"Change shift\", tooltip=\"Change shift: the transition's name\"];\n  \
         p0 -> t0 [color=black, penwidth=1];\n  \
         t0 -> p0 [color=black, penwidth=1, headport=reach0];\n  \
         p0 -> t0 [color=black, penwidth=1, tailport=reach0];\n  \
         p0 -> t0 [color=black, penwidth=1, taillabel=\"0..2\", tailport=reach1];\n  \
         p1 -> t0 [color=black, penwidth=1];\n  \
         t0 -> p0 [color=black, penwidth=1, headlabel=\"passes on taxi\"];\n\
         }\n"
    );
    assert!(
        !text.contains("reaches") && !text.contains("diamond"),
        "{text}"
    );
}

// ----- characters Graphviz cannot draw as they are -----------------------------

/// A net whose names hold a tab, a carriage return, a carriage return and a
/// line feed, and a NUL, in every kind of label: a place, a transition, a
/// subnet place and its port, a group and a token.
fn odd_characters() -> Net {
    let mut b = NetBuilder::new();
    let port = b.place::<String>("Gate\tA\0");
    b.port(port);
    let wing = b.build().expect("the wing builds");
    let mut b = NetBuilder::new();
    let notes = b.place::<String>("Notes\r\nKept");
    let out = b.place::<String>("Out\rFront");
    let wing = b.subnet_place("Wing\t1\0", wing);
    let gate = b.port_of::<String>(wing, "Gate\tA\0");
    let frame = b.group("Frame\tOne\0");
    b.in_group(frame, out);
    b.seed(notes, ["a\tb\0c".to_owned()]);
    b.transition(
        "Copy\tIt\0",
        (TakeArc::new(notes).named("notes"),),
        (out.named("out"), gate.named("gate").passing_on("notes")),
        |s: Lent<String>| ((*s).clone(), s.pass_on()),
    );
    b.build().expect("every name has a character")
}

#[test]
fn a_tab_a_carriage_return_and_a_nul_are_drawn_as_graphviz_can() {
    let net = odd_characters();
    let text = dot(&net);
    assert!(!text.contains('\t'), "no tab: {text:?}");
    assert!(!text.contains('\r'), "no carriage return: {text:?}");
    assert!(!text.contains('\0'), "no NUL: {text:?}");
    assert!(text.contains(r#"label="Notes\nKept"#), "{text}");
    assert!(text.contains(r#"label="Out\nFront"];"#), "{text}");
    assert!(
        text.contains(r#"label="Copy    It", tooltip="Copy    It: the transition's name"];"#),
        "{text}"
    );
    assert!(text.contains(r#"label="Frame    One";"#), "{text}");
    assert!(
        text.contains(r#"label="{Wing    1|{<port0> Gate    A\n0}}"];"#),
        "{text}"
    );
    // The names are the net's as they were given.
    assert!(net.place_named("Notes\r\nKept").is_some());
    assert!(net.transition_named("Copy\tIt\0").is_some());
}

/// `dot` draws the text, where a NUL made it fail. Skipped where Graphviz is
/// not installed.
#[test]
fn graphviz_draws_a_net_whose_names_hold_them() {
    let Some(svg) = graphviz_svg(&dot(&odd_characters())) else {
        eprintln!("dot is not installed; skipped");
        return;
    };
    assert!(svg.contains("<svg"));
}

// ----- a source whose ids disagree ---------------------------------------------

/// A net that lists every arc but leaves one place and one transition out
/// of its lists, as a custom source that is wrong about itself might.
struct Forgetful(Net);

impl petritype_dot::DotSource for Forgetful {
    fn places(&self) -> impl Iterator<Item = (petritype::PlaceId, petritype::PlaceInfo<'_>)> {
        self.0.places().filter(|(_, info)| info.name != "Lost")
    }

    fn transitions(&self) -> impl Iterator<Item = (TransitionId, petritype::TransitionInfo<'_>)> {
        self.0.transitions().filter(|(_, info)| info.name != "Gone")
    }

    fn arcs(&self) -> impl Iterator<Item = petritype::ArcInfo> {
        self.0.arcs()
    }

    fn groups(&self) -> impl Iterator<Item = &str> {
        self.0.groups()
    }

    fn token_ids(&self, place: petritype::PlaceId) -> impl Iterator<Item = petritype::TokenId> {
        self.0.tokens(place).map(|(id, _)| id)
    }

    fn label(&self, place: petritype::PlaceId, token: petritype::TokenId) -> Option<String> {
        self.0.label(place, token)
    }
}

/// An arc whose place or transition the source does not list is left
/// undrawn, where the renderer panicked on the lookup.
#[test]
fn an_arc_on_a_node_the_source_does_not_list_is_left_undrawn() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let lost = b.place::<u32>("Lost");
    let out = b.place::<u32>("Out");
    b.transition(
        "Keep",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out").passing_on("inbox"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    b.transition(
        "Drop",
        (TakeArc::new(inbox).named("inbox"),),
        (lost.named("lost").passing_on("inbox"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    b.transition(
        "Gone",
        (TakeArc::new(out).named("out"),),
        (inbox.named("inbox").passing_on("out"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    let text = dot_with(&Forgetful(b.build().unwrap()), &Style::default());
    let arcs: Vec<&str> = text.lines().filter(|line| line.contains(" -> ")).collect();
    assert_eq!(
        arcs,
        [
            "  p0 -> t0 [color=black, penwidth=1];",
            "  t0 -> p1 [color=black, penwidth=1, headlabel=\"passes on inbox\"];",
            "  p0 -> t1 [color=black, penwidth=1];",
        ],
        "{text}"
    );
}

/// A net that lists its places, transitions and arcs but none of its
/// groups, as a custom source that is wrong about itself might.
struct Groupless(Net);

impl petritype_dot::DotSource for Groupless {
    fn places(&self) -> impl Iterator<Item = (petritype::PlaceId, petritype::PlaceInfo<'_>)> {
        self.0.places()
    }

    fn transitions(&self) -> impl Iterator<Item = (TransitionId, petritype::TransitionInfo<'_>)> {
        self.0.transitions()
    }

    fn arcs(&self) -> impl Iterator<Item = petritype::ArcInfo> {
        self.0.arcs()
    }

    fn groups(&self) -> impl Iterator<Item = &str> {
        std::iter::empty()
    }

    fn token_ids(&self, place: petritype::PlaceId) -> impl Iterator<Item = petritype::TokenId> {
        self.0.tokens(place).map(|(id, _)| id)
    }

    fn label(&self, place: petritype::PlaceId, token: petritype::TokenId) -> Option<String> {
        self.0.label(place, token)
    }
}

/// A node whose group the source does not list is drawn among the nodes in
/// no group, where it was left out and its arcs drew to a bare Graphviz
/// node of its id.
#[test]
fn a_node_whose_group_the_source_does_not_list_is_drawn_among_the_rest() {
    let net = hike();
    let text = dot(&Groupless(hike()));
    assert!(!text.contains("subgraph"), "{text}");
    let nodes = net.places().count() + net.transitions().count();
    let drawn = text
        .lines()
        .filter(|line| line.starts_with("  p") || line.starts_with("  t"))
        .filter(|line| !line.contains(" -> "))
        .count();
    assert_eq!(drawn, nodes, "every node, once: {text}");
    // The same nodes and arcs as the source that lists its groups.
    let listed = dot(&net);
    let arcs = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|line| line.contains(" -> "))
            .map(str::to_owned)
            .collect()
    };
    assert_eq!(arcs(&text), arcs(&listed));
}

#[test]
fn two_styles_compare_with_eq() {
    fn eq<T: Eq>(a: &T, b: &T) -> bool {
        a == b
    }
    let wide = Style {
        rankdir: RankDir::LR,
        ..Style::default()
    };
    assert!(eq(&Style::default(), &Style::default()));
    assert!(!eq(&wide, &Style::default()));
}

// ----- exposed nets --------------------------------------------------------------------

/// A depot declared exposed: `Inbox`, a port, in no group; `Shelf` and `Stock`
/// in the group `Store`; `Packer`, a subnet place holding an encapsulated net whose
/// ports are `In` and `Out`; `Send` from the shelf into the packer and
/// `Ship` out of it into `Outbox`. With `exposed` false, the same net encapsulated.
fn depot(exposed: bool) -> Net {
    let mut p = NetBuilder::new();
    let into = p.place::<u32>("In");
    let out = p.place::<u32>("Out");
    p.port(into);
    p.port(out);
    p.transition(
        "Pack",
        (TakeArc::new(into).named("into"),),
        (out.named("out").passing_on("into"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    let packer = p.build().expect("an encapsulated packer");

    let mut b = NetBuilder::new();
    let store = b.group("Store");
    let inbox = b.place::<u32>("Inbox");
    let shelf = b.place::<u32>("Shelf");
    let outbox = b.place::<u32>("Outbox");
    b.port(inbox);
    b.in_group(store, shelf);
    b.seed(inbox, [1, 2]);
    let packer = b.subnet_place("Packer", packer);
    let into = b.port_of::<u32>(packer, "In");
    let from = b.port_of::<u32>(packer, "Out");
    b.transition(
        "Stock",
        (TakeArc::new(inbox).named("inbox"),),
        (shelf.named("shelf").passing_on("inbox"),),
        |n: Lent<u32>| (n.pass_on(),),
    )
    .group(store);
    b.transition(
        "Send",
        (TakeArc::new(shelf).named("shelf"),),
        (into.named("into").passing_on("shelf"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    b.transition(
        "Ship",
        (TakeArc::new(from).named("from"),),
        (outbox.named("outbox").passing_on("from"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    if exposed {
        b.exposed();
    }
    b.build().expect("a depot")
}

/// An exposed net's places are dashed but for its port, which is dotted as a
/// port is in an encapsulated net, and never dashed as well.
#[test]
fn an_exposed_net_draws_its_places_dashed_and_its_port_and_a_frame_dotted() {
    let net = depot(true);
    assert_eq!(
        dot(&net),
        concat!(
            "digraph \"petritype\" {\n",
            "  rankdir=TB;\n",
            "  node [fontname=\"Helvetica\"];\n",
            "  p0 [shape=oval, style=\"filled,dotted\", fillcolor=deepskyblue, color=black, penwidth=1, label=\"Inbox\\n1\\n2\"];\n",
            "  p2 [shape=oval, style=\"filled,dashed\", fillcolor=deepskyblue, color=black, penwidth=1, label=\"Outbox\"];\n",
            "  p3 [shape=Mrecord, style=filled, fillcolor=lightskyblue, color=black, penwidth=1, label=\"{Packer|{<port0> In\\n0|<port1> Out\\n0}}\"];\n",
            "  t1 [shape=box, style=filled, fillcolor=lightgreen, color=black, penwidth=1, label=\"Send\", tooltip=\"Send: the transition's name\"];\n",
            "  t2 [shape=box, style=filled, fillcolor=lightgreen, color=black, penwidth=1, label=\"Ship\", tooltip=\"Ship: the transition's name\"];\n",
            "  subgraph cluster_0 {\n",
            "    label=\"Store\";\n",
            "    style=dotted;\n",
            "    p1 [shape=oval, style=\"filled,dashed\", fillcolor=deepskyblue, color=black, penwidth=1, label=\"Shelf\"];\n",
            "    t0 [shape=box, style=filled, fillcolor=lightgreen, color=black, penwidth=1, label=\"Stock\", tooltip=\"Stock: the transition's name\"];\n",
            "  }\n",
            "  p0 -> t0 [color=black, penwidth=1];\n",
            "  t0 -> p1 [color=black, penwidth=1, headlabel=\"passes on inbox\"];\n",
            "  p1 -> t1 [color=black, penwidth=1];\n",
            "  t1 -> p3 [color=black, penwidth=1, headlabel=\"passes on shelf\", headport=port0];\n",
            "  p3 -> t2 [color=black, penwidth=1, tailport=port1];\n",
            "  t2 -> p2 [color=black, penwidth=1, headlabel=\"passes on from\"];\n",
            "}\n",
        )
    );
    assert_eq!(dot(&net), dot(&net.snapshot().expect("a snapshot")));
}

#[test]
fn an_encapsulated_net_differs_from_its_exposed_twin_only_in_its_places_outlines() {
    let (exposed, encapsulated) = (dot(&depot(true)), dot(&depot(false)));
    let dashed = "style=\"filled,dashed\", fillcolor=deepskyblue";
    assert_eq!(
        exposed.matches(dashed).count(),
        2,
        "every place but the port and the subnet place"
    );
    assert_eq!(
        exposed.replace(dashed, "style=filled, fillcolor=deepskyblue"),
        encapsulated
    );
    assert!(!encapsulated.contains("dashed"));
    // The port, Inbox, is dotted in both, and the encapsulated net's other places
    // are plain.
    for text in [&exposed, &encapsulated] {
        assert!(
            lines_for(text, "p0 [")[0].contains("style=\"filled,dotted\", fillcolor=deepskyblue"),
            "{text}"
        );
        assert_eq!(
            text.matches("dotted").count(),
            2,
            "the port and the frame: {text}"
        );
        assert!(!text.contains("peripheries"), "{text}");
    }
    assert_eq!(
        encapsulated
            .matches("style=filled, fillcolor=deepskyblue")
            .count(),
        2
    );

    // The encapsulated subnet is drawn encapsulated in its own drawing, its ports dotted.
    let net = depot(true);
    let packer = net.place_named("Packer").expect("the subnet place");
    let inside = dot(net.subnet(packer).expect("a subnet"));
    assert!(!inside.contains("dashed"), "{inside}");
    assert_eq!(
        inside
            .matches(
                "style=\"filled,dotted\", fillcolor=deepskyblue, color=black, penwidth=1, label="
            )
            .count(),
        2,
        "{inside}"
    );
    assert!(!inside.contains("peripheries"), "{inside}");

    // An exposed net a token carries is drawn dashed on its own.
    let mut w = NetBuilder::new();
    let todo = w.place::<u32>("Todo");
    w.exposed();
    w.seed(todo, [1]);
    let worker = w.build().expect("an exposed worker");
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    b.seed(yard, [worker]);
    let net = b.build().expect("an encapsulated yard");
    assert!(!dot(&net).contains("dashed"));
    let (token, _) = net.tokens(yard.id()).next().expect("the worker");
    let inner = net.nested(yard.id(), token).expect("a nested place")[0].1;
    assert!(dot(inner).contains("p0 [shape=oval, style=\"filled,dashed\""));
}

/// The SVG Graphviz draws of DOT text, or `None` where `dot` is not
/// installed.
fn graphviz_svg(text: &str) -> Option<String> {
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    let mut child = Command::new("dot")
        .arg("-Tsvg")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    child
        .stdin
        .take()
        .expect("piped")
        .write_all(text.as_bytes())
        .expect("dot reads its input");
    let drawn = child.wait_with_output().expect("dot runs");
    assert!(
        drawn.status.success(),
        "{}",
        String::from_utf8_lossy(&drawn.stderr)
    );
    Some(String::from_utf8_lossy(&drawn.stdout).into_owned())
}

/// What Graphviz makes of the attributes, for the depot exposed and encapsulated: an
/// exposed net's places dashed `5,2`, and the frame and the port dotted `1,5`,
/// the port with one outline. Skipped where Graphviz is not installed.
#[test]
fn graphviz_dashes_an_exposed_net_s_places_longer_than_it_dots_a_frame_and_a_port() {
    // Shelf and Outbox when the depot is exposed, and none when it is encapsulated.
    for (exposed, dashed) in [(true, 2), (false, 0)] {
        let Some(svg) = graphviz_svg(&dot(&depot(exposed))) else {
            eprintln!("dot is not installed; skipped");
            return;
        };
        let count = |element: &str, pattern: &str| {
            let dashes = format!("stroke-dasharray=\"{pattern}\"");
            svg.lines()
                .filter(|line| line.starts_with(element) && line.contains(&dashes))
                .count()
        };
        assert_eq!(count("<ellipse", "5,2"), dashed, "{svg}");
        assert_eq!(count("<polygon", "1,5"), 1, "the frame: {svg}");
        assert_eq!(count("<ellipse", "1,5"), 1, "the port: {svg}");
        // Inbox, `p0`, is drawn with one outline, its dotted ring.
        let inbox: Vec<&str> = svg
            .lines()
            .skip_while(|line| *line != "<title>p0</title>")
            .take_while(|line| *line != "</g>")
            .filter(|line| line.starts_with("<ellipse"))
            .collect();
        assert_eq!(inbox.len(), 1, "one ring: {svg}");
        assert!(inbox[0].contains("stroke-dasharray=\"1,5\""), "{svg}");
    }
}

// ----- the head, the line and the tail -------------------------------------------

/// The drawing of an arc says what it declares: the head what it does (an
/// arrowhead, or the small circle of an inhibitor arc), the line whether
/// its tokens stay and whether it has a filter, the tail how many (the
/// number of a take or a read arc's list, a 1 included, nothing for an arc
/// of one token, an inhibitor arc's count above 1, a square for all, filled
/// for a least, and a least above 1 written beside it); an arc that
/// reaches has no words and no diamond, its reach drawn as arrows to and
/// from cells of the place it takes from.
#[test]
fn an_arc_is_drawn_by_what_it_declares() {
    let mut b = NetBuilder::new();
    let names = [
        "Pair", "Three", "Reset", "Survey", "Alarms", "Urgent", "Calm", "Nested", "One", "Glance",
        "Plain", "Look",
    ];
    let p: Vec<_> = names.iter().map(|&name| b.place::<u32>(name)).collect();
    let nested = b.place_nested::<Net>("Units");
    b.key(p[5], "n", |n: &u32| i64::from(*n));
    b.transition(
        "T",
        (
            TakeArc::new(p[0]).list_of(2).named("pair"),
            ReadArc::new(p[1]).list_of(3).named("three"),
            ResetArc::new(p[2]).at_least(4).named("reset"),
            SurveyArc::new(p[3]).at_least(1).named("survey"),
            TakeArc::new(nested).reaching(["In"]).named("unit"),
            TakeArc::new(p[8]).list_of(1).named("one"),
            ReadArc::new(p[9]).list_of(1).named("glance"),
            TakeArc::new(p[10]).named("plain"),
            ReadArc::new(p[11]).named("look"),
        ),
        (),
        |_: Vec<Lent<u32>>,
         _: Vec<&u32>,
         _: Vec<Lent<u32>>,
         _: Vec<&u32>,
         _: Lent<Net>,
         _: Vec<Lent<u32>>,
         _: Vec<&u32>,
         _: Lent<u32>,
         _: &u32| {},
    )
    .inhibitor(InhibitorArc::new(p[4]).named("no_alarm"))
    .inhibitor(
        InhibitorArc::new(p[5])
            .filter(Filter::equal("n", 1_i64))
            .count(2)
            .named("few_urgent"),
    )
    .inhibitor(InhibitorArc::new(p[6]).count(3).named("calm"));
    let text = dot(&b.build().unwrap());
    for line in [
        "  p0 -> t0 [color=black, penwidth=1, taillabel=\"2\"];\n",
        "  p1 -> t0 [style=dotted, color=dimgray, arrowhead=normal, penwidth=1, taillabel=\"3\"];\n",
        "  p2 -> t0 [color=black, penwidth=1, dir=both, arrowtail=box, taillabel=\"4\"];\n",
        "  p3 -> t0 [style=dotted, color=dimgray, arrowhead=normal, penwidth=1, dir=both, \
         arrowtail=box];\n",
        "  p12 -> t0 [color=black, penwidth=1];\n",
        "  t0 -> p12 [color=black, penwidth=1, headlabel=\"0..any\", headport=reach0];\n",
        "  p8 -> t0 [color=black, penwidth=1, taillabel=\"1\"];\n",
        "  p9 -> t0 [style=dotted, color=dimgray, arrowhead=normal, penwidth=1, taillabel=\"1\"];\n",
        "  p10 -> t0 [color=black, penwidth=1];\n",
        "  p11 -> t0 [style=dotted, color=dimgray, arrowhead=normal, penwidth=1];\n",
        "  p4 -> t0 [style=dotted, color=dimgray, arrowhead=odot, penwidth=1];\n",
        "  p5 -> t0 [style=dashed, color=dimgray, arrowhead=odot, penwidth=1, taillabel=\"2\"];\n",
        "  p6 -> t0 [style=dotted, color=dimgray, arrowhead=odot, penwidth=1, taillabel=\"3\"];\n",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }
    assert!(!text.contains("label=\"*"), "no star on an arc: {text}");
}

/// An arc that cancels what is reserved writes `cancels reserved` at its
/// tail, on a line above any number: alone on an arc of one token or on an
/// arc of all with no least above 1, above the number of a list and above a
/// least above 1, the square for all unchanged; in a snapshot's drawing and
/// a styled one alike.
#[test]
fn an_arc_that_cancels_what_is_reserved_writes_it_at_its_tail() {
    let mut b = NetBuilder::new();
    let names = ["One", "Pair", "All", "Least"];
    let p: Vec<_> = names
        .iter()
        .map(|&name| b.place_nested::<Net>(name))
        .collect();
    b.transition(
        "T",
        (
            TakeArc::new(p[0]).cancels_reserved().named("one"),
            TakeArc::new(p[1])
                .list_of(2)
                .cancels_reserved()
                .named("pair"),
            ResetArc::new(p[2]).cancels_reserved().named("all"),
            ResetArc::new(p[3])
                .at_least(3)
                .cancels_reserved()
                .named("least"),
        ),
        (),
        |_: Lent<Net>, _: Vec<Lent<Net>>, _: Vec<Lent<Net>>, _: Vec<Lent<Net>>| {},
    );
    let net = b.build().unwrap();
    let mut texts = vec![
        dot(&net),
        dot_with(
            &net,
            &Style {
                rankdir: RankDir::LR,
                ..Style::default()
            },
        ),
    ];
    // A place of nets is copied for a snapshot only under `petritype`'s
    // `serde` feature, which this crate does not name: without it the
    // snapshot is refused, and the two drawings of the net stand.
    match net.snapshot() {
        Ok(snapshot) => texts.push(dot(&snapshot)),
        Err(refused) => assert!(
            matches!(refused, NetError::NoClonePlace { .. }),
            "{refused}"
        ),
    }
    for text in texts {
        for line in [
            "  p0 -> t0 [color=black, penwidth=1, taillabel=\"cancels reserved\"];\n",
            "  p1 -> t0 [color=black, penwidth=1, taillabel=\"cancels reserved\\n2\"];\n",
            "  p2 -> t0 [color=black, penwidth=1, dir=both, arrowtail=obox, taillabel=\"cancels \
             reserved\"];\n",
            "  p3 -> t0 [color=black, penwidth=1, dir=both, arrowtail=box, taillabel=\"cancels \
             reserved\\n3\"];\n",
        ] {
            assert!(text.contains(line), "{line}\n{text}");
        }
    }
}

/// A guarded transition carries its guard as one bracketed line under its
/// name, never cut short: `same_key` as `arc.key = arc.key`, a designer's
/// guard by its name, `all_of` joined by `and` with an inner one in round
/// brackets. The arcs a `same_key` pairs are drawn plain.
#[test]
fn a_guard_is_one_bracketed_line_under_the_transition_s_name() {
    let mut b = NetBuilder::new();
    let parcels = b.place::<u32>("Parcels");
    let vans = b.place::<u32>("Vans");
    b.key(parcels, "zone", |n: &u32| i64::from(*n));
    b.key(vans, "zone", |n: &u32| i64::from(*n));
    b.transition(
        "Load",
        (
            TakeArc::new(parcels).named("parcel"),
            TakeArc::new(vans).named("van"),
        ),
        (),
        |_: Lent<u32>, _: Lent<u32>| (),
    )
    .guard(Guard::all_of([
        Guard::same_key(("parcel", "zone"), ("van", "zone")),
        Guard::all_of([
            Guard::function("fits", ("parcel", "van"), |_: &u32, _: &u32| true),
            Guard::function(
                "a_guard_whose_name_is_long_enough_to_be_cut_short_if_anything_were",
                ("parcel",),
                |_: &u32| true,
            ),
        ]),
    ]));
    b.transition(
        "Check",
        (TakeArc::new(parcels).named("parcel"),),
        (),
        |_: Lent<u32>| (),
    )
    .guard(Guard::function("small", ("parcel",), |n: &u32| *n < 3));
    let net = b.build().unwrap();
    let text = dot(&net);
    assert!(
        text.contains(
            r#"label="Load\n[parcel.zone = van.zone and (fits and a_guard_whose_name_is_long_enough_to_be_cut_short_if_anything_were)]""#
        ),
        "{text}"
    );
    assert!(text.contains(r#"label="Check\n[small]""#), "{text}");
    assert!(
        !text.contains("dashed"),
        "the paired arcs have no filter, so they are plain: {text}"
    );
}

/// A transition that declares it reads external state has a row for it
/// under its guard: `reads external state`, then `: <what>` when it says
/// what, then `, rechecked every <length>` when it says how often, with a
/// tooltip line for the row. One that declares none has no such row. A
/// quote in what it reads is escaped as any label's is, and a snapshot
/// draws the same.
#[test]
fn reading_external_state_is_a_row_under_the_guard() {
    use petritype::ExternalState;
    use std::time::Duration;

    let mut b = NetBuilder::new();
    let ready = b.place::<u32>("Ready");
    let daytime = Guard::function("daytime", ("ready",), |_: &u32| true);
    let marks = [
        ("Plain", None),
        ("Marked", Some(ExternalState::new())),
        (
            "Said",
            Some(ExternalState::new().what("the \"wall\" clock")),
        ),
        (
            "Clock",
            Some(
                ExternalState::new()
                    .what("the clock")
                    .recheck_every(Duration::from_secs(1)),
            ),
        ),
    ];
    for (name, external) in &marks {
        let mut transition = b.transition(
            *name,
            (ReadArc::new(ready).named("ready"),),
            (),
            |_: &u32| (),
        );
        transition.guard(daytime.clone());
        if let Some(external) = external {
            transition.reads_external_state(external.clone());
        }
    }
    let net = b.build().expect("the net builds");
    let text = dot(&net);
    let what = "its guard, a filter, its priority or its binding function reads what the \
                net does not hold, so the net asks again rather than keeping the answer";
    let node = |name: &str, row: Option<&str>| {
        let (label, tooltip) = match row {
            None => (String::new(), String::new()),
            Some(row) => (format!("\\n{row}"), format!("\\n{row}: {what}")),
        };
        format!(
            "label=\"{name}\\n[daytime]{label}\", tooltip=\"{name}: the transition's name\\n\
             [daytime]: guard, which must pass for the transition to be enabled{tooltip}\"];"
        )
    };
    for (index, (name, row)) in [
        ("Plain", None),
        ("Marked", Some("reads external state")),
        ("Said", Some(r#"reads external state: the \"wall\" clock"#)),
        (
            "Clock",
            Some("reads external state: the clock, rechecked every 1s"),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let line = lines_for(&text, &format!("t{index}"))[0];
        assert!(line.ends_with(&node(name, row)), "{line}");
    }
    assert!(
        !lines_for(&text, "t0")[0].contains("external"),
        "no row when unmarked"
    );
    assert_eq!(text, dot(&net.snapshot().expect("a snapshot")));
}

/// A transition whose firings wait for their launch has a row for it,
/// `waits for launch`, after the row for reading external state and before
/// its parameters, with a tooltip line saying what it means. One that does
/// not wait has no such row, and a snapshot draws the same.
#[test]
fn waiting_for_launch_is_a_row_after_reading_external_state() {
    use petritype::ExternalState;

    let mut b = NetBuilder::new();
    let ready = b.place::<u32>("Ready");
    b.param("rush", false);
    for (name, waits) in [("Plain", false), ("Approve", true)] {
        let mut transition = b.transition(
            name,
            (
                TakeArc::new(ready).named("ready"),
                Param::<bool>::named("rush"),
            ),
            (),
            |_: Lent<u32>, _: bool| (),
        );
        transition.reads_external_state(ExternalState::new().what("a clerk"));
        if waits {
            transition.waits_for_launch();
        }
    }
    let net = b.build().expect("the net builds");
    let text = dot(&net);
    let node = |name: &str, row: &str, tooltip: &str| {
        format!(
            "label=\"{name}\\nreads external state: a clerk{row}\\n<rush>\", \
             tooltip=\"{name}: the transition's name\\n\
             reads external state: a clerk: its guard, a filter, its priority or its binding \
             function reads what the net does not hold, so the net asks again rather than \
             keeping the answer\
             {tooltip}\\n<rush>: parameters the transition function reads\"];"
        )
    };
    let plain = lines_for(&text, "t0")[0];
    assert!(plain.ends_with(&node("Plain", "", "")), "{plain}");
    let approve = lines_for(&text, "t1")[0];
    assert!(
        approve.ends_with(&node(
            "Approve",
            "\\nwaits for launch",
            "\\nwaits for launch: a firing chosen is reserved, its tokens taken, \
             and its transition function runs once it is launched",
        )),
        "{approve}"
    );
    assert_eq!(text, dot(&net.snapshot().expect("a snapshot")));
}

/// A transition with a firing reserved and none in flight is filled
/// `lightgoldenrod1`: it waits for its launch and is not working. A
/// highlight outlines it as any other, and a firing in flight still draws
/// it gold. A snapshot draws the same.
#[test]
fn a_reserved_transition_is_light_goldenrod_and_one_in_flight_still_gold() {
    use petritype::control::Value;
    use std::sync::{Mutex, mpsc};

    let (go, gate) = mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 2]);
    let approve = b
        .transition(
            "Approve",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            move |n: Lent<u32>| {
                gate.lock().unwrap().recv().expect("let go");
                (n.pass_on(),)
            },
        )
        .auto_concurrency(2)
        .waits_for_launch()
        .id();
    let mut net = b.build().expect("the net builds");
    net.record_events(true);
    let resting = |net: &Net| {
        let text = dot(net);
        assert_eq!(text, dot(&net.snapshot().expect("a snapshot")));
        lines_for(&text, "t0")[0].to_owned()
    };
    assert!(resting(&net).contains("style=filled, fillcolor=lightgreen, color=black, penwidth=1"));

    let first = net
        .fire(approve)
        .expect("Approve reserves")
        .expect("named, so reserved");
    assert!(first.is_reserved());
    let reserved = net.drain_events().next_back().expect("one Reserved event");
    assert!(matches!(reserved, Event::Reserved { .. }), "{reserved:?}");
    let line = resting(&net);
    assert!(
        line.contains("style=filled, fillcolor=lightgoldenrod1, color=black, penwidth=1"),
        "a firing waits for its launch: {line}",
    );
    let lit = dot_with(
        &net,
        &Style {
            highlight: Highlight::from_event(&reserved),
            ..Style::default()
        },
    );
    assert!(
        lines_for(&lit, "t0")[0].contains("fillcolor=lightgoldenrod1, color=magenta, penwidth=3"),
        "the outline of a reservation: {}",
        lines_for(&lit, "t0")[0],
    );
    assert!(lines_for(&lit, "p0")[0].contains("color=magenta, penwidth=2"));

    // A second reserved and the first launched: one in flight wins.
    let second = net
        .fire(approve)
        .expect("Approve reserves again")
        .expect("named, so reserved");
    assert!(second.is_reserved());
    let first = net
        .launch(first.id(), Value::None)
        .expect("the first launches");
    // Its launch took nothing: its reservation did.
    let launched = net.drain_events().next_back().expect("one Launched event");
    assert!(
        matches!(launched, Event::Launched { tokens: None, .. }),
        "{launched:?}"
    );
    let highlight = Highlight::from_event(&launched).expect("a firing is highlightable");
    assert_eq!((highlight.transition, highlight.places), (approve, vec![]));
    assert!(
        resting(&net).contains("style=filled, fillcolor=gold, color=darkorange, penwidth=2"),
        "working beats waiting: {}",
        resting(&net),
    );

    go.send(()).expect("the first function waits");
    let outcomes = net.wait(&[first]).expect("a firing of this net");
    assert!(outcomes[0].landed(), "the first lands: {outcomes:?}");
    assert!(
        resting(&net).contains("fillcolor=lightgoldenrod1"),
        "the second still waits: {}",
        resting(&net),
    );
    let second = net
        .launch(second.id(), Value::None)
        .expect("the second launches");
    go.send(()).expect("the second function waits");
    let outcomes = net.wait(&[second]).expect("a firing of this net");
    assert!(outcomes[0].landed(), "the second lands: {outcomes:?}");
    assert!(resting(&net).contains("fillcolor=lightgreen"));
}

/// A transition with a reservation keeps the outline it would have for
/// its last event: an earlier firing's `Landed` outlines it magenta and its
/// `Failed` red, its fill the reservation's `lightgoldenrod1` all the same.
#[test]
fn a_reserved_transition_keeps_the_outline_of_its_last_event() {
    use petritype::control::Value;
    use petritype::{AskFiring, FiringInfo};

    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 2, 3]);
    let approve = b
        .transition(
            "Approve",
            (TakeArc::new(inbox).named("inbox"), AskFiring),
            (out.named("out"),),
            |n: Lent<u32>, firing: FiringInfo| -> Result<(u32,), Refused> {
                match firing.launch_value() {
                    Value::Bool(false) => Err(Refused),
                    _ => Ok((*n,)),
                }
            },
        )
        .auto_concurrency(2)
        .inline()
        .waits_for_launch()
        .id();
    let mut net = b.build().expect("the net builds");
    net.record_events(true);
    let outlined = |net: &Net, last: &Event| {
        let text = dot_with(
            net,
            &Style {
                highlight: Highlight::from_event(last),
                ..Style::default()
            },
        );
        lines_for(&text, "t0")[0].to_owned()
    };

    for (value, outline) in [
        (Value::Bool(true), "color=magenta, penwidth=3"),
        (Value::Bool(false), "color=red, penwidth=3"),
    ] {
        let first = net.fire(approve).expect("reserves").expect("named");
        net.fire(approve).expect("reserves").expect("named");
        net.launch(first.id(), value)
            .expect("an inline firing lands at its launch");
        let last = net.drain_events().next_back().expect("its end");
        assert!(
            matches!(last, Event::Landed { .. } | Event::Failed { .. }),
            "{last:?}"
        );
        assert_eq!(net.firings_reserved().len(), 1, "the second waits");
        let line = outlined(&net, &last);
        assert!(
            line.contains(&format!("fillcolor=lightgoldenrod1, {outline}")),
            "{line}"
        );
        net.cancel_in_flight();
        net.drain_events().for_each(drop);
    }
}

// ----- what an output arc declares --------------------------------------------

/// `All -> Sort`, a reset arc named `all`, and an output arc of each count
/// out of `Sort`: `One` (nothing declared), `Three`, `Each`, `Maybe`,
/// `Dozen`, `Many`, `Some`, and `Passed`, which passes on every token `all`
/// took; and `All -> Pick -> Picked`, which passes on some of them. `All`
/// starts with `all`, and `Sort` comes back.
fn counted(all: &[u32]) -> (Net, TransitionId) {
    let mut b = NetBuilder::new();
    let source = b.place::<u32>("All");
    let names = [
        "One", "Three", "Each", "Maybe", "Dozen", "Many", "Some", "Passed", "Picked",
    ];
    let p: Vec<_> = names.iter().map(|&name| b.place::<u32>(name)).collect();
    b.seed(source, all.to_vec());
    let sort = b
        .transition(
            "Sort",
            (ResetArc::new(source).named("all"),),
            (
                p[0].named("one"),
                p[1].named("three").count(3),
                p[2].named("each").as_many_as("all"),
                p[3].named("maybe").at_most(1),
                p[4].named("dozen").at_least(2).at_most(12),
                p[5].named("many").at_least(1).at_most_any(),
                p[6].named("some").at_most_as_many_as("all"),
                p[7].named("passed").passing_on("all"),
            ),
            |all: Vec<Lent<u32>>| {
                let values: Vec<u32> = all.iter().map(|n| **n).collect();
                let odd: Vec<u32> = values.iter().copied().filter(|n| n % 2 == 1).collect();
                (
                    values.iter().sum::<u32>(),
                    vec![0_u32; 3],
                    values.clone(),
                    values.first().copied(),
                    vec![1_u32, 2],
                    vec![1_u32],
                    odd,
                    all.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),
                )
            },
        )
        .id();
    b.transition(
        "Pick",
        (ResetArc::new(source).named("all"),),
        (p[8].named("picked").passing_on("all").at_least(0),),
        |all: Vec<Lent<u32>>| {
            (all.into_iter()
                .filter(|n| **n > 1)
                .map(Lent::pass_on)
                .collect::<Vec<_>>(),)
        },
    );
    (b.build().expect("the net builds"), sort)
}

/// The lines of a rendered graph that draw an arc out of a transition, in
/// the order they are drawn.
fn output_arcs(text: &str) -> Vec<&str> {
    text.lines()
        .filter(|line| line.starts_with("  t") && line.contains(" -> "))
        .collect()
}

/// An output arc says at its head how many tokens it carries, in
/// `OutputCount`'s words, where that is not one, and whose tokens it passes
/// on: nothing for an arc of one new token, `passes on <arc>` for an arc
/// that passes on every token its input arc took, and under that, on a line
/// of its own, a count it declares besides. Graphviz draws the two lines.
#[test]
fn an_output_arc_says_at_its_head_how_many_tokens_and_whose() {
    let (net, _sort) = counted(&[]);
    let text = dot(&net);
    assert_eq!(
        output_arcs(&text),
        [
            "  t0 -> p1 [color=black, penwidth=1];",
            "  t0 -> p2 [color=black, penwidth=1, headlabel=\"3\"];",
            "  t0 -> p3 [color=black, penwidth=1, headlabel=\"as many as all\"];",
            "  t0 -> p4 [color=black, penwidth=1, headlabel=\"0..1\"];",
            "  t0 -> p5 [color=black, penwidth=1, headlabel=\"2..12\"];",
            "  t0 -> p6 [color=black, penwidth=1, headlabel=\"1..any\"];",
            "  t0 -> p7 [color=black, penwidth=1, headlabel=\"0..as many as all\"];",
            "  t0 -> p8 [color=black, penwidth=1, headlabel=\"passes on all\"];",
            r#"  t1 -> p9 [color=black, penwidth=1, headlabel="passes on all\n0..as many as all"];"#,
        ],
        "{text}"
    );
    assert_eq!(text, dot(&net.snapshot().expect("a snapshot")));
    let Some(svg) = graphviz_svg(&text) else {
        eprintln!("dot is not installed; skipped");
        return;
    };
    // `Passed` and the first line of `Picked`; `Some` and the second.
    assert_eq!(svg.matches(">passes on all</text>").count(), 2, "{svg}");
    assert_eq!(svg.matches(">0..as many as all</text>").count(), 2, "{svg}");
}

/// A count of 1 is written only where it is not the arc's default: not on
/// an arc of new tokens, nor on one that passes on the token of an arc
/// that takes one; on one that passes on an arc that takes more, it is.
#[test]
fn a_count_of_one_that_is_the_default_is_not_written() {
    let mut b = NetBuilder::new();
    let parcels = b.place::<u32>("Parcels");
    let pairs = b.place::<u32>("Pairs");
    let new = b.place::<u32>("New");
    let kept = b.place::<u32>("Kept");
    let picked = b.place::<u32>("Picked");
    b.transition(
        "Sort",
        (
            TakeArc::new(parcels).named("parcel"),
            TakeArc::new(pairs).list_of(2).named("pair"),
        ),
        (
            new.named("new").count(1),
            kept.named("kept").passing_on("parcel").count(1),
            picked.named("picked").passing_on("pair").count(1),
        ),
        |parcel: Lent<u32>, pair: Vec<Lent<u32>>| {
            let first = pair.into_iter().next().expect("a pair").pass_on();
            (*parcel, parcel.pass_on(), first)
        },
    );
    let net = b.build().expect("the net builds");
    let text = dot(&net);
    assert_eq!(
        output_arcs(&text),
        [
            "  t0 -> p2 [color=black, penwidth=1];",
            "  t0 -> p3 [color=black, penwidth=1, headlabel=\"passes on parcel\"];",
            r#"  t0 -> p4 [color=black, penwidth=1, headlabel="passes on pair\n1"];"#,
        ],
        "{text}"
    );
}

/// A highlight recolours an output arc and keeps its head label, as it
/// keeps the shape of an input arc.
#[test]
fn a_highlighted_output_arc_keeps_its_head_label() {
    let (mut net, sort) = counted(&[1, 2, 3]);
    net.record_events(true);
    fire_and_wait(&mut net, sort).expect("Sort fires");
    let landed = net
        .drain_events()
        .next_back()
        .expect("the firing's landing");
    assert!(matches!(landed, Event::Landed { .. }), "{landed:?}");
    let style = Style {
        highlight: Highlight::from_event(&landed),
        ..Style::default()
    };
    let text = dot_with(&net, &style);
    assert_eq!(
        output_arcs(&text),
        [
            "  t0 -> p1 [color=magenta, penwidth=2];",
            "  t0 -> p2 [color=magenta, penwidth=2, headlabel=\"3\"];",
            "  t0 -> p3 [color=magenta, penwidth=2, headlabel=\"as many as all\"];",
            "  t0 -> p4 [color=magenta, penwidth=2, headlabel=\"0..1\"];",
            "  t0 -> p5 [color=magenta, penwidth=2, headlabel=\"2..12\"];",
            "  t0 -> p6 [color=magenta, penwidth=2, headlabel=\"1..any\"];",
            "  t0 -> p7 [color=magenta, penwidth=2, headlabel=\"0..as many as all\"];",
            "  t0 -> p8 [color=magenta, penwidth=2, headlabel=\"passes on all\"];",
            r#"  t1 -> p9 [color=black, penwidth=1, headlabel="passes on all\n0..as many as all"];"#,
        ],
        "{text}"
    );
}

// ----- a place's limits ------------------------------------------------------

/// A place writes its limits under its name, each on a line of its own and
/// only where declared, and a place with a capacity says what it holds over
/// the firings in flight where tokens are out or coming, a part that is 0
/// left out.
#[test]
fn a_place_writes_its_limits_and_what_it_holds_over_the_firings_in_flight() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let shelf = b.place::<u32>("Shelf");
    let float = b.place::<u32>("Float");
    let plain = b.place::<u32>("Plain");
    b.capacity(inbox, 5);
    b.capacity(shelf, 5);
    b.minimum(float, 2);
    b.capacity(float, 4);
    b.seed(inbox, [1, 2]);
    b.seed(shelf, [7, 8, 9]);
    b.seed(float, [3]);
    let stock = b
        .transition(
            "Stock",
            (TakeArc::new(inbox).named("n"),),
            (shelf.named("out").passing_on("n"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .waits_for_launch()
        .id();
    let _ = plain;
    let mut net = b.build().expect("the net builds");
    let label = |text: &str, id: &str| {
        let line = lines_for(text, id)[0].to_owned();
        let start = line.find("label=\"").expect("a label") + 7;
        line[start..line.len() - 3].to_owned()
    };
    let text = dot(&net);
    assert_eq!(label(&text, "p0 "), r"Inbox\ncapacity 5\n1\n2");
    assert_eq!(label(&text, "p1 "), r"Shelf\ncapacity 5\n7\n8\n9");
    assert_eq!(label(&text, "p2 "), r"Float\ncapacity 4\nkeeps 2\n3");
    assert_eq!(label(&text, "p3 "), "Plain");

    let _reserved = net.fire(stock).expect("enabled").expect("named");
    let text = dot(&net);
    assert_eq!(label(&text, "p0 "), r"Inbox\ncapacity 5\n1 here, 1 out\n2");
    assert_eq!(
        label(&text, "p1 "),
        r"Shelf\ncapacity 5\n3 here, 1 coming\n7\n8\n9"
    );
    // With the tokens hidden, the limits stay and what it holds goes.
    let text = dot_with(
        &net,
        &Style {
            show_tokens: false,
            ..Style::default()
        },
    );
    assert_eq!(label(&text, "p1 "), r"Shelf\ncapacity 5");
}

/// A port's cell in its subnet place's box writes the port's limits as a
/// place does.
#[test]
fn a_port_s_cell_writes_its_limits() {
    let mut level = NetBuilder::new();
    let lobby = level.place::<u32>("Lobby");
    level.port(lobby);
    level.capacity(lobby, 2);
    level.seed(lobby, [1]);
    let mut b = NetBuilder::new();
    b.subnet_place("Level", level.build().expect("the level builds"));
    let net = b.build().expect("the net builds");
    let text = dot(&net);
    let line = lines_for(&text, "p0 ")[0];
    assert!(line.contains(r"<port0> Lobby\ncapacity 2\n1"), "{line}");
}

/// A port of a subnet that holds nets, which an arc of the net around takes
/// from and reaches into, shows the cells of the places its reach names
/// inside the port's own cell, and the arrows end there.
#[test]
fn a_reach_through_a_subnet_s_port_ends_at_cells_inside_the_port_s_cell() {
    let mut inner = NetBuilder::new();
    let lot = inner.place_nested::<Net>("Lot");
    inner.port(lot);
    let mut b = NetBuilder::new();
    let yard = b.subnet_place("Yard", inner.build().unwrap());
    let lot = b.port_of::<Net>(yard, "Lot");
    b.transition(
        "Wash",
        (TakeArc::new(lot)
            .reaching([Reach::new("Seats").removes(1)])
            .named("bus"),),
        (lot.named("bus").passing_on("bus"),),
        |bus: Lent<Net>| (bus.pass_on(),),
    );
    let text = dot(&b.build().unwrap());
    assert!(
        text.contains("label=\"{Yard|{{<port0> Lot\\n0|{<port0reach0> Seats}}}}\"];"),
        "{text}"
    );
    assert!(
        text.contains("  p0 -> t0 [color=black, penwidth=1, tailport=port0reach0];\n"),
        "{text}"
    );
    assert!(
        text.contains("  p0 -> t0 [color=black, penwidth=1, tailport=port0];\n"),
        "{text}"
    );
}
