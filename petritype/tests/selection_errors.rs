//! A choice the net cannot make is an error (since 2026-11-28): an enabled
//! transition whose priority is not a finite number, and a custom
//! selector's answer that is not among the transitions it was offered, or
//! no answer at all. Whatever asked fails with [`SelectionFailed`], inside a
//! [`NetError`] for an unnamed fire or a step and a
//! [`DriverError::SelectionFailed`] for a driver, and nothing fires. Until
//! then a `NaN` counted as `0.0` and such an answer fired nothing; until
//! 2026-12-07 an infinity ranked as itself and a selector's `None` fired
//! nothing.
//!
//! The Python library has the same rule: its default selector raises
//! `ValueError` on a priority that is not a number.

use petritype::drivers::{self, DriverError, Limits, Mode, RunSignal};
use petritype::{
    BuildError, Lent, Net, NetBuilder, NetError, Offered, PathStep, PlaceId, Priority,
    SelectionFailed, SelectionFault, Selector, TakeArc, TieBreak, TransitionId,
};

mod support;
use support::Waiting;

const TIE_BREAKS: [TieBreak; 3] = [
    TieBreak::FirstDeclared,
    TieBreak::LastDeclared,
    TieBreak::RoundRobin,
];

/// One place, `In`, holding one token and feeding every named transition,
/// each of which puts into an `Out` of its own, so exactly one of them can
/// fire. `priority` gives each the number its priority function answers,
/// `None` for one that sets no priority.
fn shared_input_builder(
    names: &[&str],
    priority: impl Fn(&str) -> Option<f64>,
) -> (NetBuilder, PlaceId, Vec<TransitionId>) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    b.seed(inbox, [1]);
    let mut ids = Vec::new();
    for name in names {
        let out = b.place::<u32>(&format!("{name} Out"));
        let mut transition = b.transition(
            *name,
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |n: Lent<u32>| (*n + 1,),
        );
        if let Some(score) = priority(name) {
            // A function, not a number: a number that is not finite is
            // refused at build.
            transition.priority(Priority::function(
                format!("priority_of_{name}"),
                ("inbox",),
                move |_: &u32| score,
            ));
        }
        ids.push(transition.id());
    }
    (b, inbox.id(), ids)
}

/// [`shared_input_builder`]'s net, built with `tie_break`.
fn shared_input(
    names: &[&str],
    priority: impl Fn(&str) -> Option<f64>,
    tie_break: TieBreak,
) -> (Net, PlaceId, Vec<TransitionId>) {
    let (mut b, inbox, ids) = shared_input_builder(names, priority);
    b.tie_break(tie_break);
    (b.build().expect("the net builds"), inbox, ids)
}

/// The `NaN` a choice failed on, by its transition.
fn nan_on(failed: &SelectionFailed) -> TransitionId {
    match &failed.why {
        SelectionFault::NanPriority { transition, .. } => *transition,
        other => panic!("a NaN priority, not {other:?}"),
    }
}

/// The choice an unnamed fire or a step could not make: the error of each
/// call that asked.
fn selection_of(asked: Result<(), NetError>, context: &str) -> SelectionFailed {
    match asked {
        Err(NetError::SelectionFailed(failed)) => failed,
        other => panic!("{context}: a choice that cannot be made, not {other:?}"),
    }
}

/// Each call that asks the net for its choice: an unnamed fire, a step,
/// and an unnamed fire that waits, each failing on it.
fn each_choice(net: &mut Net, context: &str) -> Vec<SelectionFailed> {
    vec![
        selection_of(net.fire(None).map(|_| ()), context),
        selection_of(net.step().map(|_| ()), context),
        selection_of(net.fire_choice_and_wait().map(|_| ()), context),
    ]
}

/// Nothing fired and nothing was told.
fn untouched(net: &mut Net, inbox: PlaceId) {
    assert_eq!(net.count(inbox), 1, "the token is where it was");
    assert_eq!(net.counts().landed, 0);
    assert_eq!(net.drain_events().count(), 0, "nothing happened");
}

#[test]
fn a_nan_priority_fails_whatever_asked_and_nothing_fires() {
    for tie_break in TIE_BREAKS {
        for (on, at) in [("A", 0), ("B", 1)] {
            let nan = |name: &str| (name == on).then_some(f64::NAN);
            let (mut net, inbox, ids) = shared_input(&["A", "B"], nan, tie_break);
            net.drain_events().for_each(drop);
            let context = format!("{tie_break:?}, NaN on {on}");

            let failed = net.priority_of(ids[at]).expect_err(&context);
            assert_eq!(nan_on(&failed), ids[at], "{context}");
            assert!(failed.path.is_empty());
            for failed in each_choice(&mut net, &context) {
                assert_eq!(nan_on(&failed), ids[at], "{context}");
                assert!(failed.path.is_empty());
            }
            let failed = net.fire(None).unwrap_err();
            assert_eq!(
                failed.to_string(),
                format!(
                    "the priority of transition {on:?} ({:?}) is NaN, which ranks neither above \
                     nor below any other, so no transition can be chosen by it. A priority is a \
                     finite number",
                    ids[at]
                )
            );
            untouched(&mut net, inbox);
        }
    }
}

/// The infinity a choice failed on, by its transition.
fn infinity_on(failed: &SelectionFailed) -> TransitionId {
    match &failed.why {
        SelectionFault::InfinitePriority { transition, .. } => *transition,
        other => panic!("an infinite priority, not {other:?}"),
    }
}

#[test]
fn an_infinite_priority_fails_whatever_asked_and_nothing_fires() {
    // Until 2026-12-07 an infinity ranked as itself.
    for tie_break in TIE_BREAKS {
        for infinity in [f64::INFINITY, f64::NEG_INFINITY] {
            let context = format!("{tie_break:?}, {infinity} on A and C");
            let priority = |name: &str| match name {
                "A" | "C" => Some(infinity),
                _ => None,
            };
            let (mut net, inbox, ids) = shared_input(&["A", "B", "C"], priority, tie_break);
            net.drain_events().for_each(drop);

            assert_eq!(infinity_on(&net.priority_of(ids[0]).unwrap_err()), ids[0]);
            assert_eq!(net.priority_of(ids[1]), Ok(Some(0.0)), "none set");
            assert_eq!(infinity_on(&net.priority_of(ids[2]).unwrap_err()), ids[2]);
            // The first in declaration order is named.
            assert_eq!(infinity_on(&net.firable().expect_err(&context)), ids[0]);
            for failed in each_choice(&mut net, &context) {
                assert_eq!(infinity_on(&failed), ids[0], "{context}");
            }
            assert_eq!(
                net.fire(None).unwrap_err().to_string(),
                format!(
                    "the priority of transition \"A\" ({:?}) is infinite, so no transition can \
                     be chosen by it. A priority is a finite number",
                    ids[0]
                )
            );
            untouched(&mut net, inbox);
        }
    }
    // A declared number that is not finite is refused when the net is built.
    for number in [f64::INFINITY, f64::NEG_INFINITY, f64::NAN] {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("In");
        b.transition(
            "A",
            (TakeArc::new(inbox).named("inbox"),),
            (),
            |_: Lent<u32>| (),
        )
        .priority(number);
        assert!(
            matches!(
                b.build(),
                Err(BuildError::InvalidPriority { transition }) if transition == "A"
            ),
            "{number}"
        );
    }
}

#[test]
fn a_selector_that_names_a_transition_it_was_not_offered_is_an_error() {
    // An id this net does not have: the third transition of another net.
    let (_, _, others) = shared_input(&["X", "Y", "Z"], |_| None, TieBreak::FirstDeclared);
    let foreign = others[2];

    // A and B share one input; B is switched off, so only A is offered.
    let with_selector = |selector: Selector| {
        let (mut b, inbox, ids) = shared_input_builder(&["A", "B"], |_| None);
        b.selector(selector);
        let mut net = b.build().expect("the net builds");
        net.switch_off(ids[1]).expect("B exists");
        net.drain_events().for_each(drop);
        (net, inbox, ids)
    };
    let ids = with_selector(Selector::function("any", (), |_: &[Offered]| None)).2;
    let offered = vec![(ids[0], "A".to_owned())];
    for (chosen, name) in [(ids[1], Some("B".to_owned())), (foreign, None)] {
        let (mut net, inbox, _) =
            with_selector(Selector::function("fixed", (), move |_: &[Offered]| {
                Some(chosen)
            }));
        let expected = SelectionFault::NotOffered {
            chosen,
            name: name.clone(),
            offered: offered.clone(),
        };
        for failed in each_choice(&mut net, "a choice not offered") {
            assert_eq!((&failed.why, failed.path.len()), (&expected, 0));
        }
        let message = net.fire(None).unwrap_err().to_string();
        match name {
            Some(_) => assert_eq!(
                message,
                format!(
                    "the selector chose transition \"B\" ({:?}); it was offered the firable \
                     transitions [\"A\" ({:?})], and answers with one of them",
                    ids[1], ids[0]
                )
            ),
            None => assert!(
                message.starts_with(&format!(
                    "the selector chose {foreign:?}, which this net does not have;"
                )),
                "{message}"
            ),
        }
        untouched(&mut net, inbox);
    }
    // None is no choice (until 2026-12-07 it fired nothing).
    let (mut net, inbox, _) = with_selector(Selector::function("none", (), |_: &[Offered]| None));
    let expected = SelectionFault::Declined {
        offered: offered.clone(),
    };
    for failed in each_choice(&mut net, "no choice") {
        assert_eq!(failed.why, expected);
    }
    assert_eq!(
        net.fire(None).unwrap_err().to_string(),
        format!(
            "the selector chose nothing; it was offered the firable transitions [\"A\" ({:?})], \
             and answers with one of them",
            ids[0]
        )
    );
    untouched(&mut net, inbox);
    // One of the transitions offered is a choice.
    let (mut net, ..) = with_selector(Selector::function("first", (), |offered: &[Offered]| {
        offered.first().map(|o| o.transition)
    }));
    assert_eq!(net.step_one().unwrap(), Some(ids[0]));
}

/// A net carried by a token in `Desk`, whose one transition, `Work`, has a
/// priority of `NaN`.
fn desk_around_a_nan() -> (Net, PlaceId, PlaceId) {
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    let done = inner.place::<u32>("Done");
    inner.seed(todo, [1]);
    inner
        .transition(
            "Work",
            (TakeArc::new(todo).named("todo"),),
            (done.named("done"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .priority(Priority::function("nan", ("todo",), |_: &u32| f64::NAN));
    let inner = inner.build().expect("the inner net builds");
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    b.seed(desk, [inner]);
    (b.build().expect("the net builds"), desk.id(), todo.id())
}

#[test]
fn a_choice_an_inner_net_cannot_make_says_where_and_fires_nothing() {
    let (mut net, desk, todo) = desk_around_a_nan();
    let (token, _) = net.tokens(desk).next().expect("a desk");
    net.drain_events().for_each(drop);

    for stepped in [net.fire(None), net.fire_choice_and_wait()] {
        let NetError::SelectionFailed(failed) = stepped.expect_err("Work's priority is NaN") else {
            panic!("a choice, not a firing");
        };
        let way = vec![PathStep::Token {
            place: desk,
            token,
            net: String::new(),
        }];
        assert_eq!(failed.path, way);
        assert!(
            failed
                .to_string()
                .starts_with("the priority of transition \"Work\" (TransitionId(0)) inside "),
            "{failed}"
        );
    }
    let inner = &net.nested(desk, token).expect("the desk's net")[0].1;
    assert_eq!(inner.count(todo), 1, "Work did not fire");
    assert_eq!(net.drain_events().count(), 0);
    assert_eq!(
        net.step()
            .expect("a step asks only the net's own transitions"),
        [],
        "and launches nothing inside"
    );
}

#[test]
fn a_choice_a_subnet_cannot_make_names_the_subnet_place() {
    let mut inner = NetBuilder::new();
    let todo = inner.place::<u32>("Todo");
    let done = inner.place::<u32>("Done");
    inner.seed(todo, [1]);
    inner
        .transition(
            "Work",
            (TakeArc::new(todo).named("todo"),),
            (done.named("done"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .priority(Priority::function("nan", ("todo",), |_: &u32| f64::NAN));
    let inner = inner.build().expect("the subnet builds");
    let mut b = NetBuilder::new();
    let level = b.subnet_place("Level", inner);
    let mut net = b.build().expect("the net builds");
    let failed = selection_of(net.fire(None).map(|_| ()), "Work's priority is NaN");
    assert_eq!(failed.path, [PathStep::Subnet { place: level.id() }]);
    assert!(matches!(
        &failed.why,
        SelectionFault::NanPriority { name, .. } if name == "Work"
    ));
}

#[test]
fn a_run_stops_on_a_choice_it_cannot_make() {
    let (mut net, inbox, ids) = shared_input(
        &["A", "B"],
        |name| (name == "B").then_some(f64::NAN),
        TieBreak::FirstDeclared,
    );
    let error = drivers::run(&mut net, Mode::Sequential, Limits::default())
        .expect_err("B's priority is NaN");
    let DriverError::SelectionFailed { summary, error } = error else {
        panic!("a choice, not {error:?}");
    };
    assert_eq!(nan_on(&error), ids[1]);
    assert_eq!(
        (
            summary.quiesced,
            summary.counts.landed,
            summary.counts.failed
        ),
        (false, 0, 0),
        "nothing fired, nothing failed"
    );
    assert_eq!(net.count(inbox), 1);
    assert!(net.is_switched_on(ids[1]), "nothing is switched off");

    let error =
        drivers::run_indefinitely(&mut net, Mode::Sequential, None, &RunSignal::new(), |_| {})
            .expect_err("B's priority is NaN");
    assert!(
        matches!(error, DriverError::SelectionFailed { .. }),
        "{error:?}"
    );

    // The concurrent driver steps inner nets by their own selectors.
    let (mut net, ..) = desk_around_a_nan();
    let error = drivers::run(&mut net, Mode::Concurrent, Limits::default())
        .expect_err("Work's priority is NaN");
    let DriverError::SelectionFailed { summary, error } = error else {
        panic!("a choice, not {error:?}");
    };
    assert_eq!(error.path.len(), 1, "inside the desk's net");
    assert_eq!((summary.counts.landed, summary.counts.failed), (0, 0));
    let error =
        drivers::run_indefinitely(&mut net, Mode::Concurrent, None, &RunSignal::new(), |_| {})
            .expect_err("Work's priority is NaN");
    assert!(
        matches!(error, DriverError::SelectionFailed { .. }),
        "{error:?}"
    );
}
