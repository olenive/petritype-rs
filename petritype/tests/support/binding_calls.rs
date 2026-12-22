//! The net whose functions record what a net asks of a transition's
//! binding function, shared by the library's record and the runner's
//! (`what_a_net_asks_of_its_binding_function.rs`,
//! `petritype-runner/tests/a_request_asks_a_binding_function_these_questions.rs`).
//!
//! `T` takes `x` from `P`, which the engine picks, through a filter and a
//! guard, and every token of `B`, which its binding function `bind`
//! decides; it puts one token into `Q`, whose capacity is 3, and `bind`
//! reads that place's level along the output arc `y`. `bind` is recorded
//! with what it is handed: `x`, the candidates of `b`, and the room in `Q`.
//! It answers the oldest candidate, or that nothing can move, as each
//! situation says.

#![allow(dead_code, reason = "each test binary uses the parts it needs")]

use std::sync::{Arc, Mutex, PoisonError};

use petritype::{
    BindingFunction, Candidates, ExternalState, Filter, Guard, Lent, Level, Net, NetBuilder,
    Priority, ResetArc, TakeArc, TransitionId,
};

/// The calls of a net's functions, each as `name(arguments)`, in order.
#[derive(Clone, Default)]
pub struct Asked(Arc<Mutex<Vec<String>>>);

impl Asked {
    pub fn record(&self, call: String) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(call);
    }

    pub fn calls(&self) -> Vec<String> {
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

pub const CAN_LAUNCH: &str = "can_launch";
pub const GOES_BACK: &str = "goes_back";
pub const SAME_INPUTS: &str = "same_inputs";
pub const FAILS: &str = "fails";
pub const DECLARED: &str = "declared";

/// The net of `situation`: `can_launch`, `bind` answering for any `x`;
/// `goes_back`, `bind` saying nothing can move with `x` 1, so the search
/// goes back to the engine's next choice; `same_inputs`, `bind_on_b`
/// naming no arc the engine picks, and a guard part after it refusing `x`
/// 1, so the next choice hands it what it was handed; `fails`, `bind`
/// panicking; `declared`, as `can_launch`, its transition reading external
/// state.
pub fn net_of(situation: &'static str, asked: &Asked) -> (Net, TransitionId) {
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
