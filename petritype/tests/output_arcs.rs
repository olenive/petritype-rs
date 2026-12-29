//! What an output arc declares: how many tokens one firing produces along
//! it, and whose. Refused when the net is built where the declaration
//! cannot be kept to, or the transition function's type does not fit it;
//! checked again as each firing lands, a firing that does not keep to it
//! failing with its tokens put back.

use petritype::{
    ArcInfo, AtMost, BuildError, CarryOn, FailureKind, Inputs, Lent, Nested, Net, NetBuilder,
    NetError, Out, OutputArc, OutputCount, OutputFault, OutputRefused, Outputs, PassOn, PlaceId,
    PlaceRef, Placement, PlacementFunction, ReadArc, ResetArc, Routed, TakeArc,
};

use crate::support;
use support::Waiting;

// ----- refused when the net is built ------------------------------------------

/// A net of one transition taking one `u32` from `In` as `n`, its
/// transition function returning a new token for one output arc declared by
/// `declare`.
fn one_out(declare: impl FnOnce(PlaceRef<u32>) -> OutputArc<u32>) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    let out = b.place::<u32>("Out");
    b.transition(
        "T",
        (TakeArc::new(inbox).named("n"),),
        (declare(out),),
        |n: Lent<u32>| (vec![*n],),
    );
    b.build()
}

fn invalid(result: Result<Net, BuildError>) -> String {
    match result {
        Err(BuildError::InvalidOutputCount {
            transition,
            arc,
            why,
            ..
        }) => {
            assert_eq!((transition.as_str(), arc.as_str()), ("T", "out"));
            why
        }
        other => panic!("expected InvalidOutputCount, got {:?}", other.map(|_| ())),
    }
}

#[test]
fn a_count_or_a_most_of_none_is_refused() {
    let why = invalid(one_out(|out| out.named("out").count(0)));
    assert!(why.contains("count of 0"), "{why}");
    let why = invalid(one_out(|out| out.named("out").at_most(0)));
    assert!(why.contains("most of 0"), "{why}");
}

#[test]
fn an_exact_count_beside_a_least_or_a_most_is_refused() {
    let why = invalid(one_out(|out| out.named("out").count(2).at_least(1)));
    assert!(why.contains("exact count with a least or a most"), "{why}");
    invalid(one_out(|out| out.named("out").count(2).at_most(3)));
    invalid(one_out(|out| {
        out.named("out").as_many_as("n").at_most_any()
    }));
}

#[test]
fn a_least_above_its_most_is_refused() {
    let why = invalid(one_out(|out| out.named("out").at_least(3).at_most(2)));
    assert!(why.contains("3..2"), "{why}");
    assert!(one_out(|out| out.named("out").at_least(2).at_most(2)).is_ok());
}

/// A least with no most on an arc that does not pass on says nothing of
/// how many tokens it may carry, so the message asks for a most.
#[test]
fn a_least_with_no_most_is_refused_unless_the_arc_passes_on() {
    let why = invalid(one_out(|out| out.named("out").at_least(1)));
    assert_eq!(
        why,
        "declares a least of 1 and no most: declare a most, a number (at_most), any \
         (at_most_any), or as many as an input arc took (at_most_as_many_as)"
    );

    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    let out = b.place::<u32>("Out");
    b.transition(
        "T",
        (ResetArc::new(inbox).named("all"),),
        (out.named("out").passing_on("all").at_least(1),),
        |all: Vec<Lent<u32>>| (all.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
    );
    let net = b
        .build()
        .expect("an arc that passes on takes its most from its input arc");
    let counts: Vec<_> = net
        .arcs()
        .filter_map(|arc| match arc {
            ArcInfo::Output {
                count, passes_on, ..
            } => Some((count, passes_on)),
            _ => None,
        })
        .collect();
    assert_eq!(
        counts,
        [(
            OutputCount::Range {
                at_least: 1,
                at_most: AtMost::AsManyAs("all".to_owned()),
            },
            Some("all".to_owned()),
        )]
    );
}

/// A net whose transition takes `n`, reads `cfg`, and is held back by
/// `none_waiting`, with one output arc declared by `declare`.
fn named_arcs(declare: impl FnOnce(PlaceRef<u32>) -> OutputArc<u32>) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    let cfg = b.place::<u32>("Cfg");
    let waiting = b.place::<u32>("Waiting");
    let out = b.place::<u32>("Out");
    b.transition(
        "T",
        (
            TakeArc::new(inbox).named("n"),
            ReadArc::new(cfg).named("cfg"),
        ),
        (declare(out),),
        |n: Lent<u32>, _cfg: &u32| (vec![*n],),
    )
    .inhibitor(petritype::InhibitorArc::new(waiting).named("none_waiting"));
    b.build()
}

fn names_no_taking_arc(result: Result<Net, BuildError>, name: &str) -> String {
    match result {
        Err(BuildError::OutputNamesNoTakingArc {
            transition,
            arc,
            named,
            why,
            ..
        }) => {
            assert_eq!(
                (transition.as_str(), arc.as_str(), named.as_str()),
                ("T", "out", name)
            );
            why
        }
        other => panic!(
            "expected OutputNamesNoTakingArc, got {:?}",
            other.map(|_| ())
        ),
    }
}

#[test]
fn an_arc_named_must_be_an_input_arc_of_the_transition_that_takes() {
    let why = names_no_taking_arc(
        named_arcs(|out| out.named("out").as_many_as("nope")),
        "nope",
    );
    assert_eq!(why, "which is no input arc of its transition");
    let why = names_no_taking_arc(named_arcs(|out| out.named("out").passing_on("cfg")), "cfg");
    assert!(why.starts_with("a ReadArc, which takes no token"), "{why}");
    let why = names_no_taking_arc(
        named_arcs(|out| out.named("out").at_most_as_many_as("none_waiting")),
        "none_waiting",
    );
    assert!(
        why.starts_with("an InhibitorArc, which takes no token"),
        "{why}"
    );
    assert!(named_arcs(|out| out.named("out").at_most_as_many_as("n")).is_ok());
}

/// A least above a most that follows an arc that takes a number is refused
/// as one above a most that is a number, since no firing could keep to it.
#[test]
fn a_least_above_what_the_arc_its_most_follows_takes_is_refused() {
    let net = |least: u32| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("In");
        let out = b.place::<u32>("Out");
        b.transition(
            "Copy",
            (TakeArc::new(inbox).list_of(2).named("letters"),),
            (out.named("copies")
                .at_least(least)
                .at_most_as_many_as("letters"),),
            |letters: Vec<Lent<u32>>| (letters.iter().map(|each| **each).collect::<Vec<_>>(),),
        );
        b.build()
    };
    assert!(net(2).is_ok());
    let refused = net(3).expect_err("no firing could keep to it");
    assert!(
        matches!(&refused, BuildError::InvalidOutputCount { arc, .. } if arc == "copies"),
        "{refused:?}"
    );
    assert_eq!(
        refused.to_string(),
        "output arc \"copies\" of transition \"Copy\" declares 3..as many as letters, a least \
         above its most: no firing can keep to it"
    );
}

/// An arc cannot pass on more tokens than its input arc takes, where that
/// arc takes a number: neither its count, its least nor its most is above.
#[test]
fn an_arc_passes_on_no_more_than_its_input_arc_takes() {
    let net = |declare: fn(PlaceRef<u32>) -> OutputArc<u32>| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("In");
        let out = b.place::<u32>("Out");
        b.transition(
            "T",
            (TakeArc::new(inbox).list_of(2).named("pair"),),
            (declare(out),),
            |pair: Vec<Lent<u32>>| (pair.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        );
        b.build()
    };
    for (declares, declared) in [
        (
            (|out: PlaceRef<u32>| out.named("out").passing_on("pair").count(3))
                as fn(PlaceRef<u32>) -> OutputArc<u32>,
            "3",
        ),
        (|out| out.named("out").passing_on("pair").at_most(3), "0..3"),
        (
            |out| out.named("out").passing_on("pair").at_least(3),
            "3..as many as pair",
        ),
        (
            |out| {
                let out = out.named("out").passing_on("pair");
                out.at_least(3).at_most_as_many_as("pair")
            },
            "3..as many as pair",
        ),
        (
            |out| {
                let out = out.named("out").passing_on("pair");
                out.at_least(3).at_most_any()
            },
            "3..any",
        ),
    ] {
        assert_eq!(
            invalid(net(declares)),
            format!(
                "passes on pair, which takes 2, and declares {declared}: it cannot pass on more \
                 than that arc took. Declare 2 or fewer, or leave the number out to pass on all \
                 it took"
            )
        );
    }
    assert!(net(|out| out.named("out").passing_on("pair").at_least(2)).is_ok());
    let any = |out: PlaceRef<u32>| out.named("out").passing_on("pair").at_most_any();
    assert!(net(any).is_ok());
    assert!(net(|out| out.named("out").passing_on("pair").count(2)).is_ok());
    assert!(net(|out| out.named("out").passing_on("pair").at_most(1)).is_ok());
    assert!(net(|out| out.named("out").passing_on("pair")).is_ok());
}

/// An arc that passes on one input arc's tokens takes its number from that
/// arc alone: as many as another arc, exactly or as the most, is refused.
#[test]
fn a_passed_on_arc_s_number_follows_only_the_arc_it_passes_on() {
    let net = |declare: fn(PlaceRef<u32>) -> OutputArc<u32>| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("In");
        let rest = b.place::<u32>("Rest");
        let out = b.place::<u32>("Out");
        b.transition(
            "T",
            (
                ResetArc::new(inbox).named("all"),
                ResetArc::new(rest).named("rest"),
            ),
            (declare(out),),
            |all: Vec<Lent<u32>>, _rest: Vec<Lent<u32>>| {
                (all.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),)
            },
        );
        b.build()
    };
    let why = invalid(net(|out| {
        out.named("out").passing_on("all").as_many_as("rest")
    }));
    assert_eq!(
        why,
        "passes on all and declares as many as rest: a passed-on arc's number can follow only \
         the arc it passes on, all"
    );
    let why = invalid(net(|out| {
        out.named("out")
            .passing_on("all")
            .at_most_as_many_as("rest")
    }));
    assert!(
        why.starts_with("passes on all and declares 0..as many as rest: "),
        "{why}"
    );
    invalid(net(|out| {
        out.named("out")
            .passing_on("all")
            .at_least(1)
            .at_most_as_many_as("rest")
    }));
    assert!(net(|out| out.named("out").passing_on("all").as_many_as("all")).is_ok());
    assert!(net(|out| out.named("out").passing_on("all").at_most_as_many_as("all")).is_ok());
    assert!(net(|out| out.named("out").passing_on("all").at_most(3)).is_ok());
}

fn does_not_fit(result: Result<Net, BuildError>) -> String {
    match result {
        Err(BuildError::OutputDoesNotFit { arc, why, .. }) => {
            assert_eq!(arc, "out");
            why
        }
        other => panic!("expected OutputDoesNotFit, got {:?}", other.map(|_| ())),
    }
}

/// A net whose transition takes one token as `n` and every token of
/// `Rest` as `rest`, its transition function returning `value` for its one
/// output arc.
macro_rules! fits {
    ($declare:expr, |$n:ident, $rest:ident| $value:expr) => {{
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("In");
        let rest = b.place::<u32>("Rest");
        let out = b.place::<u32>("Out");
        let declare: fn(PlaceRef<u32>) -> OutputArc<u32> = $declare;
        b.transition(
            "T",
            (
                TakeArc::new(inbox).named("n"),
                ResetArc::new(rest).named("rest"),
            ),
            (declare(out),),
            |$n: Lent<u32>, $rest: Vec<Lent<u32>>| ($value,),
        );
        b.build()
    }};
}

#[test]
fn a_type_of_one_token_fits_only_an_arc_of_exactly_one() {
    let why = does_not_fit(fits!(|out| out.named("out").count(2), |n, _rest| *n));
    assert!(
        why.starts_with(
            "carries exactly 2 tokens, and the transition function's type gives exactly one token"
        ),
        "{why}"
    );
    does_not_fit(fits!(|out| out.named("out").at_most(1), |n, _rest| *n));
    does_not_fit(fits!(
        |out| out.named("out").passing_on("rest").at_most(1),
        |_n, rest| { rest.into_iter().next().unwrap().pass_on() }
    ));
    does_not_fit(fits!(
        |out| out.named("out").passing_on("rest"),
        |_n, rest| { rest.into_iter().next().unwrap().pass_on() }
    ));
    // As many as an arc that takes one is exactly one.
    assert!(
        fits!(|out| out.named("out").passing_on("n"), |n, _rest| n
            .pass_on())
        .is_ok()
    );
    assert!(fits!(|out| out.named("out").count(1), |n, _rest| *n).is_ok());
    assert!(fits!(|out| out.named("out").at_least(1).at_most(1), |n, _rest| *n).is_ok());
    assert!(fits!(|out| out.named("out"), |n, _rest| Out::from(*n)).is_ok());
}

#[test]
fn an_option_fits_only_an_arc_of_none_or_one() {
    let why = does_not_fit(fits!(|out| out.named("out"), |n, _rest| Some(*n)));
    assert!(
        why.starts_with(
            "carries exactly 1 token, and the transition function's type gives none or one token"
        ),
        "{why}"
    );
    does_not_fit(fits!(|out| out.named("out").at_most(2), |n, _rest| Some(
        *n
    )));
    does_not_fit(fits!(
        |out| out.named("out").at_least(1).at_most(1),
        |n, _rest| Some(*n)
    ));
    assert!(fits!(|out| out.named("out").at_most(1), |n, _rest| Some(*n)).is_ok());
    assert!(
        fits!(
            |out| out.named("out").passing_on("n").at_least(0),
            |n, _rest| Some(n.pass_on())
        )
        .is_ok()
    );
}

#[test]
fn a_vec_fits_any_arc_that_declares_how_many() {
    let why = does_not_fit(fits!(|out| out.named("out"), |n, _rest| vec![*n]));
    assert!(
        why.starts_with(
            "carries exactly 1 token, and the transition function's type gives any number of tokens"
        ),
        "{why}"
    );
    assert!(fits!(|out| out.named("out").count(1), |n, _rest| vec![*n]).is_ok());
    assert!(fits!(|out| out.named("out").count(3), |n, _rest| vec![*n; 3]).is_ok());
    assert!(
        fits!(|out| out.named("out").as_many_as("rest"), |_n, rest| {
            rest.iter().map(|r| **r).collect::<Vec<_>>()
        })
        .is_ok()
    );
}

#[test]
fn new_tokens_do_not_fit_an_arc_that_passes_on() {
    let why = does_not_fit(fits!(|out| out.named("out").passing_on("n"), |n, _rest| *n));
    assert!(
        why.ends_with(
            "the transition function's type gives new tokens (`T` or `CarryOn<T>`, or an `Option` \
             or a `Vec` of one): pass on what n took with `Lent::pass_on`, or send new tokens \
             along an arc that does not pass on"
        ),
        "{why}"
    );
    does_not_fit(fits!(
        |out| out.named("out").passing_on("rest"),
        |_n, rest| { rest.iter().map(|r| **r).collect::<Vec<_>>() }
    ));
}

/// A type that says passed on, one token, an `Option` or a `Vec` of them,
/// fits only an arc that passes on; `Out`, which may be either, is left to
/// the landing.
#[test]
fn tokens_passed_on_do_not_fit_an_arc_that_does_not_pass_on() {
    let why = does_not_fit(fits!(|out| out.named("out"), |n, _rest| n.pass_on()));
    assert_eq!(
        why,
        "is given tokens the transition function passes on (its type gives `PassOn<T>`, or an \
         `Option` or a `Vec` of one), and does not declare passing them on: declare it with \
         passing_on(\"<input arc>\"), naming the input arc that took them, or have the function \
         send new tokens"
    );
    does_not_fit(fits!(|out| out.named("out").at_most(1), |n, _rest| Some(
        n.pass_on()
    )));
    does_not_fit(fits!(
        |out| out.named("out").as_many_as("rest"),
        |_n, rest| { rest.into_iter().map(Lent::pass_on).collect::<Vec<_>>() }
    ));
    assert!(fits!(|out| out.named("out"), |n, _rest| Out::from(n.pass_on())).is_ok());
    assert!(
        fits!(|out| out.named("out").passing_on("rest"), |_n, rest| {
            rest.into_iter().map(Lent::pass_on).collect::<Vec<_>>()
        })
        .is_ok()
    );
}

/// A list at a place of lists is one token, whatever the arc declares.
#[test]
fn a_list_at_a_place_of_lists_is_one_token() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    let lists = b.place::<Vec<u32>>("Lists");
    b.seed(inbox, [3]);
    b.transition(
        "T",
        (TakeArc::new(inbox).named("n"),),
        (lists.named("list"),),
        |n: Lent<u32>| (vec![*n, *n],),
    );
    let mut net = b.build().expect("a Vec at a place of Vecs is one token");
    net.step_one().unwrap();
    assert_eq!(net.count(lists.id()), 1);
}

#[derive(Inputs)]
struct Taken<'a> {
    n: Lent<'a, u32>,
}

#[derive(Outputs)]
struct Answer {
    maybe: Option<PassOn<u32>>,
    log: Vec<String>,
}

/// A field of a struct of outputs is checked as a tuple's element is, and
/// declares what its arc carries as an unnamed [`OutputArc`].
#[test]
fn a_field_declares_its_arc_unnamed_and_is_checked_against_its_type() {
    let function = |t: Taken<'_>| Answer {
        log: vec![format!("{}", *t.n)],
        maybe: Some(t.n.pass_on()),
    };
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    let maybe = b.place::<u32>("Maybe");
    let log = b.place::<String>("Log");
    b.transition(
        "T",
        (TakenArcs {
            n: TakeArc::new(inbox),
        },),
        AnswerArcs { maybe, log },
        function,
    );
    match b.build() {
        Err(BuildError::OutputDoesNotFit { arc, .. }) => assert_eq!(arc, "maybe"),
        other => panic!("expected OutputDoesNotFit, got {:?}", other.map(|_| ())),
    }

    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    let maybe = b.place::<u32>("Maybe");
    let log = b.place::<String>("Log");
    b.seed(inbox, [7]);
    b.transition(
        "T",
        (TakenArcs {
            n: TakeArc::new(inbox),
        },),
        AnswerArcs {
            maybe: OutputArc::new(maybe).passing_on("n").at_least(0),
            log: OutputArc::new(log).count(1),
        },
        function,
    );
    let mut net = b.build().expect("each field declares what it carries");
    let arcs: Vec<_> = net
        .arcs()
        .filter_map(|arc| match arc {
            ArcInfo::Output {
                name,
                count,
                passes_on,
                ..
            } => Some((name, count.to_string(), passes_on)),
            _ => None,
        })
        .collect();
    assert_eq!(
        arcs,
        [
            (
                "maybe".to_owned(),
                "0..as many as n".to_owned(),
                Some("n".to_owned())
            ),
            ("log".to_owned(), "1".to_owned(), None),
        ]
    );
    net.step_one().unwrap();
    assert_eq!((net.count(maybe.id()), net.count(log.id())), (1, 1));
}

// ----- checked as a firing lands ----------------------------------------------

/// The refusal a failed firing carries, its tokens back where they were and
/// nothing produced: `inbox` holds `before` tokens again and `out` none.
fn refused(net: &mut Net, inbox: PlaceId, before: usize, outs: &[PlaceId]) -> OutputRefused {
    let Err(NetError::FiringFailed(failure)) = net.step_one() else {
        panic!("the firing breaks what its arc declares")
    };
    assert_eq!(failure.kind, FailureKind::Unplaced);
    assert_eq!(net.count(inbox), before, "its tokens are put back");
    for &out in outs {
        assert_eq!(net.count(out), 0, "nothing is produced");
    }
    failure
        .error
        .downcast_ref::<OutputRefused>()
        .expect("an output arc's refusal")
        .clone()
}

/// A placement's type tells nothing per arc, so each arc is checked as its
/// firing lands: two tokens along an arc of one fail it, and none
/// along it does too, every way of producing no token counting as 0.
#[test]
fn a_firing_that_produces_another_number_than_its_arc_allows_fails() {
    let net = |two: bool| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("In");
        let a = b.place::<u32>("A");
        let other = b.place::<u32>("Other");
        b.seed(inbox, [5]);
        let arcs = (a.named("a"), other.named("other").at_most(1));
        let (to_a, to_other) = (arcs.0.arc_ref(), arcs.1.arc_ref());
        b.transition(
            "Split",
            (TakeArc::new(inbox).named("n"),),
            arcs,
            (|n: Lent<u32>| *n).placement_function("split", move |n: u32| {
                if two {
                    Placement::new()
                        .along(&to_a, n)
                        .along(&to_a, n + 1)
                        .along(&to_other, 0)
                } else {
                    Placement::new().along(&to_other, n)
                }
            }),
        );
        (b.build().unwrap(), inbox.id(), [a.id(), other.id()])
    };
    let (mut too_many, inbox, outs) = net(true);
    let refusal = refused(&mut too_many, inbox, 1, &outs);
    assert_eq!(refusal.name, "Split");
    assert_eq!(refusal.arc, "a");
    assert_eq!(
        refusal.why,
        OutputFault::Count {
            count: OutputCount::ONE,
            passes_on: None,
            took: None,
            produced: 2,
            times: None,
        }
    );
    assert_eq!(
        refusal.to_string(),
        "output arc \"a\" of transition \"Split\" carries exactly 1 token, and the firing \
         produced 2: declare the number it produces on the arc, a count, as_many_as, or a \
         range from at_least to at_most, at_most_any or at_most_as_many_as"
    );

    let (mut none, inbox, outs) = net(false);
    let refusal = refused(&mut none, inbox, 1, &outs);
    assert_eq!(refusal.arc, "a");
    assert!(matches!(
        refusal.why,
        OutputFault::Count { produced: 0, .. }
    ));
}

/// "As many as" an arc is read as the number that arc took in the firing.
#[test]
fn as_many_as_reads_what_the_arc_took_in_the_firing() {
    let net = |keep: usize| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("In");
        let labels = b.place::<String>("Labels");
        b.seed(inbox, [1, 2, 3]);
        b.transition(
            "Label",
            (ResetArc::new(inbox).named("all"),),
            (labels.named("labels").as_many_as("all"),),
            move |all: Vec<Lent<u32>>| {
                (all.iter()
                    .take(keep)
                    .map(|n| n.to_string())
                    .collect::<Vec<_>>(),)
            },
        );
        (b.build().unwrap(), inbox.id(), labels.id())
    };
    let (mut whole, _, labels) = net(3);
    whole.step_one().unwrap();
    assert_eq!(whole.count(labels), 3);

    let (mut short, inbox, labels) = net(2);
    let refusal = refused(&mut short, inbox, 3, &[labels]);
    assert_eq!(
        refusal.why,
        OutputFault::Count {
            count: OutputCount::AsManyAs("all".to_owned()),
            passes_on: None,
            took: Some(3),
            produced: 2,
            times: None,
        }
    );
    assert!(
        refusal
            .to_string()
            .starts_with("output arc \"labels\" of transition \"Label\" carries as many tokens as all took (all took 3 in this firing), and the firing produced 2"),
        "{refusal}"
    );
}

#[derive(Routed)]
enum Answered {
    Yes(u32),
    Nothing,
}

/// A routed transition function's count is checked as it lands: a unit
/// variant produces no token, which an arc of one does not allow.
#[test]
fn a_routed_transition_function_that_produces_nothing_along_an_arc_of_one_fails() {
    let net = |at_most_one: bool| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("In");
        let out = b.place::<u32>("Out");
        b.seed(inbox, [0]);
        let arc = if at_most_one {
            out.named("out").at_most(1)
        } else {
            out.named("out")
        };
        b.transition(
            "Ask",
            (TakeArc::new(inbox).named("n"),),
            (arc,),
            |n: Lent<u32>| {
                if *n > 0 {
                    Answered::Yes(*n)
                } else {
                    Answered::Nothing
                }
            },
        );
        (
            b.build()
                .expect("a routed function's count is not told by its type"),
            inbox.id(),
            out.id(),
        )
    };
    let (mut one, inbox, out) = net(false);
    let refusal = refused(&mut one, inbox, 1, &[out]);
    assert!(matches!(
        refusal.why,
        OutputFault::Count { produced: 0, .. }
    ));
    let (mut none_or_one, _, out) = net(true);
    none_or_one.step_one().unwrap();
    assert_eq!(none_or_one.count(out), 0);
}

/// Every token along an arc that passes on is one its input arc took,
/// passed on: a new token there fails the firing, as does a token another
/// input arc took.
#[test]
fn an_arc_that_passes_on_carries_only_what_its_input_arc_took() {
    let net = |how: u8| {
        let mut b = NetBuilder::new();
        let left = b.place::<u32>("Left");
        let right = b.place::<u32>("Right");
        let out = b.place::<u32>("Out");
        b.seed(left, [1]);
        b.seed(right, [2]);
        b.transition(
            "Pair",
            (
                TakeArc::new(left).named("left"),
                TakeArc::new(right).named("right"),
            ),
            (out.named("out").passing_on("left").count(1),),
            move |left: Lent<u32>, right: Lent<u32>| -> (Out<u32>,) {
                match how {
                    0 => (left.pass_on().into(),),
                    1 => (Out::from(*left + *right),),
                    _ => (right.pass_on().into(),),
                }
            },
        );
        (b.build().unwrap(), left.id(), out.id())
    };
    let (mut fine, _, out) = net(0);
    fine.step_one().unwrap();
    assert_eq!(fine.count(out), 1);

    let (mut new, left, out) = net(1);
    let refusal = refused(&mut new, left, 1, &[out]);
    assert_eq!(
        refusal.why,
        OutputFault::New {
            passes_on: "left".to_owned()
        }
    );
    assert_eq!(
        refusal.to_string(),
        "output arc \"out\" of transition \"Pair\" passes on what left took, and the firing \
         produced a new token along it: pass on left's tokens with Lent::pass_on, or send a new \
         token, a carried-on one included, along an arc that does not pass on"
    );

    let (mut other, left, out) = net(2);
    let refusal = refused(&mut other, left, 1, &[out]);
    assert_eq!(
        refusal.why,
        OutputFault::FromAnotherArc {
            passes_on: "left".to_owned(),
            from: "right".to_owned(),
        }
    );
    assert!(
        refusal.to_string().contains("passing_on(\"right\")"),
        "{refusal}"
    );
}

/// A token is passed on along no arc that does not declare it, whatever
/// form the transition function returns it in.
#[test]
fn a_token_passed_on_along_an_arc_that_does_not_declare_it_fails() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [4]);
    let to_out = out.named("out");
    let along = to_out.arc_ref();
    b.transition(
        "Move",
        (TakeArc::new(inbox).named("n"),),
        (to_out,),
        (|n: Lent<u32>| n.pass_on()).placement_function("along_out", move |n: PassOn<u32>| {
            Placement::new().along(&along, n)
        }),
    );
    let mut net = b.build().expect("a placement's type tells nothing per arc");
    let refusal = refused(&mut net, inbox.id(), 1, &[out.id()]);
    assert_eq!(
        refusal.why,
        OutputFault::Undeclared {
            from: "n".to_owned()
        }
    );
    assert_eq!(
        refusal.to_string(),
        "output arc \"out\" of transition \"Move\" declares no passing on, and the firing passed \
         on a token n took along it: declare passing_on(\"n\") on the arc, or send a new token"
    );
}

/// A token that carries a net.
#[derive(Debug)]
struct Van {
    loads: u32,
    round: Net,
}

impl Nested for Van {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("round", &self.round)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("round", &mut self.round)]
    }
}

/// The van `van` is carried on into: one load more, round a stand-in.
fn next(van: &Van) -> Van {
    Van {
        loads: van.loads + 1,
        round: Net::stand_in(),
    }
}

/// A net that takes one van from `Vans` as `van`, its transition function
/// returning `value` for its one output arc to `Loaded`, declared by
/// `declare`.
macro_rules! load {
    ($declare:expr, |$van:ident| $value:expr) => {{
        let mut b = NetBuilder::new();
        let vans = b.place_nested::<Van>("Vans");
        let loaded = b.place_nested::<Van>("Loaded");
        b.seed(
            vans,
            [Van {
                loads: 0,
                round: NetBuilder::new().build().unwrap(),
            }],
        );
        let declare: fn(PlaceRef<Van>) -> OutputArc<Van> = $declare;
        b.transition(
            "Load",
            (TakeArc::new(vans).named("van"),),
            (declare(loaded),),
            |$van: Lent<Van>| ($value,),
        );
        b.build().map(|net| (net, vans.id(), loaded.id()))
    }};
}

/// A token carried on is a new token, under a new id: its type says so, so
/// it fits an arc that does not pass on and is refused on one that does,
/// one token, an `Option` or a `Vec` of them.
#[test]
fn a_token_carried_on_is_new_and_goes_along_an_arc_that_does_not_pass_on() {
    let (mut net, vans, loaded) = load!(|to| to.named("van"), |van| {
        let new = next(&van);
        van.carry_on(new)
    })
    .expect("a carried-on token is new");
    let before: Vec<_> = net.tokens(vans).map(|(id, _)| id).collect();
    net.step_one().unwrap();
    let after: Vec<_> = net.tokens(loaded).map(|(id, _)| id).collect();
    assert_eq!(after.len(), 1);
    assert_ne!(after, before, "a token carried on lands under a new id");

    let (mut net, _, loaded) = load!(|to| to.named("van").at_most(1), |van| {
        let new = next(&van);
        Some(van.carry_on(new))
    })
    .expect("an Option of one carried on fits an arc of none or one");
    net.step_one().unwrap();
    assert_eq!(net.count(loaded), 1);
    let (mut net, _, loaded) = load!(|to| to.named("van").count(1), |van| {
        let new = next(&van);
        vec![van.carry_on(new)]
    })
    .expect("a Vec of them carried on fits an arc that declares how many");
    net.step_one().unwrap();
    assert_eq!(net.count(loaded), 1);

    let why = match load!(|to| to.named("van").passing_on("van"), |van| {
        let new = next(&van);
        van.carry_on(new)
    }) {
        Err(BuildError::OutputDoesNotFit { arc, why, .. }) => {
            assert_eq!(arc, "van");
            why
        }
        other => panic!("expected OutputDoesNotFit, got {:?}", other.map(|_| ())),
    };
    assert!(
        why.contains("the transition function's type gives new tokens (`T` or `CarryOn<T>`"),
        "{why}"
    );
    assert!(matches!(
        load!(|to| to.named("van").passing_on("van").at_least(0), |van| {
            let new = next(&van);
            Some(van.carry_on(new))
        }),
        Err(BuildError::OutputDoesNotFit { .. })
    ));
    assert!(matches!(
        load!(|to| to.named("van").passing_on("van"), |van| {
            let new = next(&van);
            vec![van.carry_on(new)]
        }),
        Err(BuildError::OutputDoesNotFit { .. })
    ));
}

/// `Out` and a `Placement` take a token carried on too; their types do not
/// tell, so the landing finds it new: it lands along an arc that does not
/// pass on, and fails its firing along one that does.
#[test]
fn a_token_carried_on_in_an_out_or_a_placement_is_new_as_it_lands() {
    let (mut net, vans, loaded) = load!(|to| to.named("van").passing_on("van"), |van| {
        let new = next(&van);
        Out::from(van.carry_on(new))
    })
    .expect("an Out's type does not tell");
    let refusal = refused(&mut net, vans, 1, &[loaded]);
    assert_eq!(
        refusal.why,
        OutputFault::New {
            passes_on: "van".to_owned()
        }
    );

    let net = |passing: bool| {
        let mut b = NetBuilder::new();
        let vans = b.place_nested::<Van>("Vans");
        let loaded = b.place_nested::<Van>("Loaded");
        b.seed(
            vans,
            [Van {
                loads: 0,
                round: NetBuilder::new().build().unwrap(),
            }],
        );
        let arc = if passing {
            loaded.named("van").passing_on("van")
        } else {
            loaded.named("van")
        };
        let along = arc.arc_ref();
        b.transition(
            "Load",
            (TakeArc::new(vans).named("van"),),
            (arc,),
            (|van: Lent<Van>| {
                let new = next(&van);
                van.carry_on(new)
            })
            .placement_function("along_van", move |van: CarryOn<Van>| {
                Placement::new().along(&along, van)
            }),
        );
        (b.build().unwrap(), vans.id(), loaded.id())
    };
    let (mut fine, _, loaded) = net(false);
    fine.step_one().unwrap();
    assert_eq!(
        fine.token::<Van>(loaded, fine.tokens(loaded).next().unwrap().0)
            .unwrap()
            .loads,
        1
    );
    let (mut passing, vans, loaded) = net(true);
    let refusal = refused(&mut passing, vans, 1, &[loaded]);
    assert_eq!(
        refusal.why,
        OutputFault::New {
            passes_on: "van".to_owned()
        }
    );
}
