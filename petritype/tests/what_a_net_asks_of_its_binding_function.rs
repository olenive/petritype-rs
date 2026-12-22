//! What a net asks of a transition's binding function, recorded call by
//! call beside its other functions (`rules/nets-and-tokens.md` 13, 14), as
//! `the_library_asks_a_designers_function_these_questions.rs` records them.
//!
//! `T` takes `x` from `P`, which the engine picks, through a filter and a
//! guard, and every token of `B`, which its binding function `bind`
//! decides; it puts one token into `Q`, whose capacity is 3, and `bind`
//! reads that place's level along the output arc `y`. `bind` is recorded
//! with what it is handed: `x`, the candidates of `b`, and the room in `Q`.
//! It answers the oldest candidate, or that nothing can move, as each
//! situation says. `|` marks where a program's next call begins; a
//! firing's transition function, which changes the net, ends a piece of
//! work. Nothing waits: every transition function is inline, and nothing
//! reads a clock.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, PoisonError};

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    BindingFunction, Candidates, ExternalState, Filter, Guard, Lent, Level, Net, NetBuilder,
    Priority, ResetArc, TakeArc, TransitionId,
};

/// The calls of a net's functions, each as `name(arguments)`, in order.
#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<String>>>);

impl Asked {
    fn record(&self, call: String) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(call);
    }

    fn calls(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// The tokens of a list, as a call is written: `[10, 20]`.
fn listed(tokens: &[&u32]) -> String {
    format!(
        "{:?}",
        tokens.iter().map(|token| **token).collect::<Vec<u32>>()
    )
}

/// A closure as `bind`: handed `x`, the candidates of `b` and the level of
/// `Q`.
fn bind_shape<F>(f: F) -> F
where
    F: for<'a> Fn(&'a u32, Candidates<'a, u32>, &'a Level<i64>) -> Option<(Vec<&'a u32>,)>,
{
    f
}

/// A closure as `bind_on_b`: handed the candidates of `b` and the level of
/// `Q`, and no arc the engine picks.
fn bind_on_b_shape<F>(f: F) -> F
where
    F: for<'a> Fn(Candidates<'a, u32>, &'a Level<i64>) -> Option<(Vec<&'a u32>,)>,
{
    f
}

const CAN_LAUNCH: &str = "can_launch";
const GOES_BACK: &str = "goes_back";
const SAME_INPUTS: &str = "same_inputs";
const FAILS: &str = "fails";
const DECLARED: &str = "declared";

/// The net of `situation`: `can_launch`, `bind` answering for any `x`;
/// `goes_back`, `bind` saying nothing can move with `x` 1, so the search
/// goes back to the engine's next choice; `same_inputs`, `bind_on_b`
/// naming no arc the engine picks, and a guard part after it refusing `x`
/// 1, so the next choice hands it what it was handed; `fails`, `bind`
/// panicking; `declared`, as `can_launch`, its transition reading external
/// state.
fn net_of(situation: &'static str, asked: &Asked) -> (Net, TransitionId) {
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let bb = b.place::<u32>("B");
    let q = b.place::<u32>("Q");
    b.capacity(q, 3);
    b.seed(p, [1, 2]);
    b.seed(bb, [10, 20]);
    let (filter, guard, priority, function) =
        (asked.clone(), asked.clone(), asked.clone(), asked.clone());
    let mut t = b.transition(
        "T",
        (
            TakeArc::new(p)
                .filter(Filter::function("filter", move |token: &u32| {
                    filter.record(format!("filter({token})"));
                    true
                }))
                .named("x"),
            ResetArc::new(bb).named("b"),
        ),
        (q.named("y"),),
        move |x: Lent<u32>, b: Vec<Lent<u32>>| {
            let b: Vec<&u32> = b.iter().map(|token| &**token).collect();
            function.record(format!("function({}, {})", *x, listed(&b)));
            (*x,)
        },
    );
    t.inline().priority(Priority::function(
        "priority",
        ("x", "b"),
        move |x: &u32, b: &[&u32]| {
            priority.record(format!("priority({x}, {})", listed(b)));
            0.0
        },
    ));
    let guard_on_x = Guard::function("guard", ("x",), move |x: &u32| {
        guard.record(format!("guard({x})"));
        true
    });
    if situation == SAME_INPUTS {
        let (bind, after) = (asked.clone(), asked.clone());
        t.guard(Guard::all_of([
            guard_on_x,
            Guard::function("after", ("x", "b"), move |x: &u32, b: &[&u32]| {
                after.record(format!("after({x}, {})", listed(b)));
                *x != 1
            }),
        ]))
        .binding_function(BindingFunction::function(
            "bind_on_b",
            ("b", "y"),
            ("b",),
            bind_on_b_shape(move |b, y| {
                bind.record(format!(
                    "bind_on_b({}, room={})",
                    listed(&b),
                    y.room.unwrap_or(-1)
                ));
                Some((b.iter().copied().take(1).collect(),))
            }),
        ));
    } else {
        let bind = asked.clone();
        t.guard(guard_on_x)
            .binding_function(BindingFunction::function(
                "bind",
                ("x", "b", "y"),
                ("b",),
                bind_shape(move |x, b, y| {
                    bind.record(format!(
                        "bind({x}, {}, room={})",
                        listed(&b),
                        y.room.unwrap_or(-1)
                    ));
                    assert!(situation != FAILS, "bind fails");
                    if situation == GOES_BACK && *x == 1 {
                        return None;
                    }
                    Some((b.iter().copied().take(1).collect(),))
                }),
            ));
    }
    if situation == DECLARED {
        t.reads_external_state(ExternalState::new());
    }
    let id = t.id();
    let mut net = b.build().expect("the net builds");
    // The check calls the functions too.
    net.check_kept_answers(false);
    (net, id)
}

/// The words a panic of `call` carried, or `None` where it did not panic.
fn panicked<R>(call: impl FnOnce() -> R) -> Option<String> {
    catch_unwind(AssertUnwindSafe(call)).err().map(|payload| {
        payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| {
                payload
                    .downcast_ref::<&str>()
                    .map(|words| (*words).to_owned())
            })
            .unwrap_or_default()
    })
}

const LISTING: &str = "listing";
const FIRE: &str = "fire";
const STEP: &str = "step";
const RUN: &str = "run";

/// What `act` asks in `situation`, on a net of its own: the listing a
/// program reads, then the status of `T` alone and what the net waits for;
/// an unnamed fire; a step; a sequential run to rest. A panic the act meets
/// is the binding function's, in the failing situation alone.
fn asked_by(act: &str, situation: &'static str) -> Vec<String> {
    let asked = Asked::default();
    let (mut net, t) = net_of(situation, &asked);
    let failed = match act {
        LISTING => panicked(|| {
            let _ = net.transition_statuses();
            asked.record("|".to_owned());
            let _ = net.transition_status(t);
            asked.record("|".to_owned());
            let _ = net.waiting();
        }),
        FIRE => panicked(|| net.fire(None)),
        STEP => panicked(|| net.step()),
        RUN => panicked(|| drivers::run(&mut net, Mode::Sequential, Limits::default())),
        other => panic!("no act is named {other:?}"),
    };
    if let Some(words) = failed {
        assert!(
            situation == FAILS && words == "bind fails",
            "{situation}, {act}: {words}"
        );
    }
    asked.calls()
}

/// What each act asks in each situation, as the Python library's twin
/// records it.
const ASKED: [(&str, &str, &str); 20] = [
    (
        CAN_LAUNCH,
        LISTING,
        "filter(1) guard(1) bind(1, [10, 20], room=2) priority(1, [10]) | |",
    ),
    (
        CAN_LAUNCH,
        FIRE,
        "filter(1) guard(1) bind(1, [10, 20], room=2) priority(1, [10]) function(1, [10])",
    ),
    (
        CAN_LAUNCH,
        STEP,
        "filter(1) guard(1) bind(1, [10, 20], room=2) priority(1, [10]) function(1, [10])",
    ),
    (
        CAN_LAUNCH,
        RUN,
        "filter(1) guard(1) bind(1, [10, 20], room=2) priority(1, [10]) function(1, [10]) \
         filter(2) guard(2) bind(2, [20], room=1) priority(2, [20]) function(2, [20])",
    ),
    (
        GOES_BACK,
        LISTING,
        "filter(1) guard(1) bind(1, [10, 20], room=2) filter(2) guard(2) bind(2, [10, 20], \
         room=2) priority(2, [10]) | |",
    ),
    (
        GOES_BACK,
        FIRE,
        "filter(1) guard(1) bind(1, [10, 20], room=2) filter(2) guard(2) bind(2, [10, 20], \
         room=2) priority(2, [10]) function(2, [10])",
    ),
    (
        GOES_BACK,
        STEP,
        "filter(1) guard(1) bind(1, [10, 20], room=2) filter(2) guard(2) bind(2, [10, 20], \
         room=2) priority(2, [10]) function(2, [10])",
    ),
    (
        GOES_BACK,
        RUN,
        "filter(1) guard(1) bind(1, [10, 20], room=2) filter(2) guard(2) bind(2, [10, 20], \
         room=2) priority(2, [10]) function(2, [10]) filter(1) guard(1) bind(1, [20], room=1)",
    ),
    (
        SAME_INPUTS,
        LISTING,
        "filter(1) guard(1) bind_on_b([10, 20], room=2) after(1, [10]) filter(2) guard(2) \
         after(2, [10]) priority(2, [10]) | |",
    ),
    (
        SAME_INPUTS,
        FIRE,
        "filter(1) guard(1) bind_on_b([10, 20], room=2) after(1, [10]) filter(2) guard(2) \
         after(2, [10]) priority(2, [10]) function(2, [10])",
    ),
    (
        SAME_INPUTS,
        STEP,
        "filter(1) guard(1) bind_on_b([10, 20], room=2) after(1, [10]) filter(2) guard(2) \
         after(2, [10]) priority(2, [10]) function(2, [10])",
    ),
    (
        SAME_INPUTS,
        RUN,
        "filter(1) guard(1) bind_on_b([10, 20], room=2) after(1, [10]) filter(2) guard(2) \
         after(2, [10]) priority(2, [10]) function(2, [10]) filter(1) guard(1) \
         bind_on_b([20], room=1) after(1, [20])",
    ),
    (
        FAILS,
        LISTING,
        "filter(1) guard(1) bind(1, [10, 20], room=2) | filter(1) guard(1) bind(1, [10, 20], \
         room=2) | filter(1) guard(1) bind(1, [10, 20], room=2)",
    ),
    (FAILS, FIRE, "filter(1) guard(1) bind(1, [10, 20], room=2)"),
    (FAILS, STEP, "filter(1) guard(1) bind(1, [10, 20], room=2)"),
    (FAILS, RUN, "filter(1) guard(1) bind(1, [10, 20], room=2)"),
    (
        DECLARED,
        LISTING,
        "filter(1) guard(1) bind(1, [10, 20], room=2) priority(1, [10]) | filter(1) guard(1) \
         bind(1, [10, 20], room=2) priority(1, [10]) | filter(1) guard(1) bind(1, [10, 20], \
         room=2) priority(1, [10])",
    ),
    (
        DECLARED,
        FIRE,
        "filter(1) guard(1) bind(1, [10, 20], room=2) priority(1, [10]) function(1, [10])",
    ),
    (
        DECLARED,
        STEP,
        "filter(1) guard(1) bind(1, [10, 20], room=2) priority(1, [10]) function(1, [10])",
    ),
    (
        DECLARED,
        RUN,
        "filter(1) guard(1) bind(1, [10, 20], room=2) priority(1, [10]) function(1, [10]) \
         filter(2) guard(2) bind(2, [20], room=1) priority(2, [20]) function(2, [20])",
    ),
];

#[test]
fn an_act_asks_what_is_recorded() {
    for (situation, act, expected) in ASKED {
        assert_eq!(
            asked_by(act, situation).join(" "),
            expected,
            "{situation}, {act}"
        );
    }
}

/// No act asks a function twice with the same inputs in one piece of work:
/// a firing's transition function ends one, as does the program's next
/// call where a failure or external state asks afresh.
#[test]
fn no_act_asks_a_function_twice_with_the_same_inputs_in_one_piece_of_work() {
    for (situation, act, _) in ASKED {
        let afresh = situation == FAILS || situation == DECLARED;
        let calls = asked_by(act, situation);
        let mut seen: Vec<&String> = Vec::new();
        for call in &calls {
            if call.starts_with("function(") || (call == "|" && afresh) {
                seen.clear();
                continue;
            }
            if call == "|" {
                continue;
            }
            assert!(
                !seen.contains(&call),
                "{situation}, {act}: {call} in {calls:?}"
            );
            seen.push(call);
        }
    }
}

#[test]
fn a_status_tells_a_binding_function_that_fails_and_never_panics_with_it() {
    let asked = Asked::default();
    let (mut net, t) = net_of(FAILS, &asked);
    let told = net.transition_statuses()[0].clone();
    assert_eq!(
        (told.binding_failed, told.enabling_failed, told.enabled),
        (true, false, false)
    );
    assert_eq!(
        asked.calls().join(" "),
        "filter(1) guard(1) bind(1, [10, 20], room=2)",
        "asked once in the listing"
    );
    assert_eq!(panicked(|| net.step()).as_deref(), Some("bind fails"));
    assert!(net.transition_status(t).expect("T").binding_failed);
}
