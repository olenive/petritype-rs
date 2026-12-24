//! The search for a binding asks a filter about a token only once it has
//! come to it (`rules/enabling.md` 3), so a filter that panics for a token
//! the search never needs hides no binding. The Python library's test of
//! the same name holds the same cases.
//!
//! `T` has its input arcs on one place, `P`, but where a test says
//! otherwise, each with a filter that records what it is asked, accepts
//! some tokens and may panic for others; its inline function records what
//! each arc was given.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, PoisonError};

use petritype::{
    Filter, Guard, Lent, Net, NetBuilder, PlaceRef, ReadArc, ResetArc, SurveyArc, TakeArc,
};

/// What was asked and what was bound, in order.
#[derive(Clone, Default)]
struct Record(Arc<Mutex<Vec<String>>>);

impl Record {
    fn note(&self, what: String) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(what);
    }

    /// What was noted since the last look.
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// The filter of `arc`: `accepts` of the token, `None` a panic.
    fn filter(
        &self,
        arc: &'static str,
        accepts: impl Fn(u32) -> Option<bool> + Send + Sync + 'static,
    ) -> Filter {
        let record = self.clone();
        Filter::function(format!("{arc} accepts"), move |token: &u32| {
            record.note(format!("{arc}({token})"));
            accepts(*token).expect("no answer")
        })
    }
}

/// Accepts 1 and panics for any other token.
fn one_alone(token: u32) -> Option<bool> {
    (token == 1).then_some(true)
}

fn below_three(token: u32) -> Option<bool> {
    Some(token < 3)
}

fn place(b: &mut NetBuilder, name: &str, tokens: &[u32]) -> PlaceRef<u32> {
    let place = b.place::<u32>(name);
    b.seed(place, tokens.iter().copied());
    place
}

/// The net built, not checking what it keeps, since the check asks the
/// filters too.
fn built(b: NetBuilder) -> Net {
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    net
}

/// What a fire of `T` binds, `None` where it is not enabled, and what was
/// asked for it: the last note is the binding.
fn fires(net: &mut Net, record: &Record) -> (Option<String>, Vec<String>) {
    let transition = net.transition_named("T").expect("declared");
    let fired = net.fire(None).expect("not refused");
    let mut asked = record.take();
    let bound = fired.map(|firing| {
        assert_eq!(firing.transition(), transition);
        asked.pop().expect("its function noted it")
    });
    (bound, asked)
}

fn values(tokens: &[Lent<'_, u32>]) -> Vec<u32> {
    tokens.iter().map(|token| **token).collect()
}

/// `a` would panic for 2 and 3; `c` finds nothing while `b` has 2, which
/// `b` gives up for 3.
#[test]
fn a_filter_that_panics_for_a_token_not_come_to_hides_no_binding() {
    let record = Record::default();
    let mut b = NetBuilder::new();
    let p = place(&mut b, "P", &[1, 2, 3]);
    let note = record.clone();
    b.transition(
        "T",
        (
            TakeArc::new(p)
                .filter(record.filter("a", one_alone))
                .named("a"),
            TakeArc::new(p).named("b"),
            TakeArc::new(p)
                .filter(record.filter("c", below_three))
                .named("c"),
        ),
        (),
        move |a: Lent<u32>, b: Lent<u32>, c: Lent<u32>| note.note(format!("a={a} b={b} c={c}")),
    )
    .inline();
    let mut net = built(b);
    let status = &net.transition_statuses()[0];
    assert!(status.enabled && !status.enabling_failed);
    let asked = record.take();
    assert_eq!(asked.iter().filter(|call| call.starts_with('a')).count(), 1);
    assert_eq!(
        fires(&mut net, &record),
        (Some("a=1 b=3 c=2".into()), vec![])
    );
}

/// An arc that takes two asks only as far as its next pair needs: `a` has
/// 1 and 2, and would panic for 3 and 4.
#[test]
fn nor_where_the_arc_that_would_panic_takes_several() {
    let record = Record::default();
    let mut b = NetBuilder::new();
    let p = place(&mut b, "P", &[1, 2, 3, 4]);
    let note = record.clone();
    let first_two = record.filter("a", |token| (token < 3).then_some(true));
    b.transition(
        "T",
        (
            TakeArc::new(p).list_of(2).filter(first_two).named("a"),
            TakeArc::new(p).named("b"),
            TakeArc::new(p)
                .filter(record.filter("c", |token| Some(token < 4)))
                .named("c"),
        ),
        (),
        move |a: Vec<Lent<u32>>, b: Lent<u32>, c: Lent<u32>| {
            note.note(format!("a={:?} b={b} c={c}", values(&a)));
        },
    )
    .inline();
    let (bound, asked) = fires(&mut built(b), &record);
    assert_eq!(bound.as_deref(), Some("a=[1, 2] b=4 c=3"));
    assert!(!asked.contains(&"a(3)".to_owned()), "{asked:?}");
}

/// The arc that finds too few may take or read all: `c` has only the token
/// `b` leaves it, 3, which it refuses, until `b` takes 3 in place of 2.
#[test]
fn nor_where_the_arc_that_found_too_few_takes_or_reads_all() {
    for reads in [false, true] {
        let record = Record::default();
        let mut b = NetBuilder::new();
        let p = place(&mut b, "P", &[1, 2, 3]);
        let note = record.clone();
        let first = TakeArc::new(p)
            .filter(record.filter("a", one_alone))
            .named("a");
        let second = TakeArc::new(p).named("b");
        let wanted = record.filter("c", below_three);
        if reads {
            let third = SurveyArc::new(p).at_least(1).filter(wanted).named("c");
            b.transition(
                "T",
                (first, second, third),
                (),
                move |a: Lent<u32>, b: Lent<u32>, c: Vec<&u32>| {
                    note.note(format!("a={a} b={b} c={c:?}"));
                },
            )
            .inline();
        } else {
            let third = ResetArc::new(p).at_least(1).filter(wanted).named("c");
            b.transition(
                "T",
                (first, second, third),
                (),
                move |a: Lent<u32>, b: Lent<u32>, c: Vec<Lent<u32>>| {
                    note.note(format!("a={a} b={b} c={:?}", values(&c)));
                },
            )
            .inline();
        }
        let (bound, asked) = fires(&mut built(b), &record);
        assert_eq!(bound.as_deref(), Some("a=1 b=3 c=[2]"), "reads: {reads}");
        assert!(!asked.contains(&"a(2)".to_owned()), "{asked:?}");
    }
}

/// Nor where a survey arc reads what a reset arc leaves.
#[test]
fn nor_where_an_arc_reads_what_a_reset_arc_leaves() {
    let record = Record::default();
    let mut b = NetBuilder::new();
    let p = place(&mut b, "P", &[1, 2, 3, 4]);
    let note = record.clone();
    b.transition(
        "T",
        (
            TakeArc::new(p)
                .filter(record.filter("a", one_alone))
                .named("a"),
            TakeArc::new(p).named("b"),
            ResetArc::new(p)
                .filter(record.filter("r", |token| Some(token > 2)))
                .named("r"),
            SurveyArc::new(p).at_least(1).named("s"),
        ),
        (),
        move |a: Lent<u32>, b: Lent<u32>, r: Vec<Lent<u32>>, s: Vec<&u32>| {
            note.note(format!("a={a} b={b} r={:?} s={s:?}", values(&r)));
        },
    )
    .inline();
    let (bound, asked) = fires(&mut built(b), &record);
    assert_eq!(bound.as_deref(), Some("a=1 b=3 r=[4] s=[2]"));
    assert!(!asked.contains(&"a(2)".to_owned()), "{asked:?}");
}

/// Nor where a token in use holds back an arc that takes all: a firing
/// reserved reads 3, which `c` would take, until `b` reads 3 in place of 2.
#[test]
fn nor_where_a_token_in_use_holds_back_an_arc_that_takes_all() {
    let record = Record::default();
    let mut b = NetBuilder::new();
    let p = place(&mut b, "P", &[1, 2, 3]);
    let note = record.clone();
    b.transition(
        "T",
        (
            TakeArc::new(p)
                .filter(record.filter("a", one_alone))
                .named("a"),
            ReadArc::new(p).named("b"),
            ResetArc::new(p).at_least(1).named("c"),
        ),
        (),
        move |a: Lent<u32>, b: &u32, c: Vec<Lent<u32>>| {
            note.note(format!("a={a} b={b} c={:?}", values(&c)));
        },
    )
    .inline();
    let three = Filter::function("three", |token: &u32| *token == 3);
    let hold = b
        .transition(
            "Hold",
            (ReadArc::new(p).filter(three).named("held"),),
            (),
            |_: &u32| (),
        )
        .waits_for_launch()
        .id();
    let mut net = built(b);
    assert!(net.fire(hold).unwrap().unwrap().is_reserved());
    record.take();
    let (bound, asked) = fires(&mut net, &record);
    assert_eq!(bound.as_deref(), Some("a=1 b=3 c=[2]"));
    assert!(!asked.contains(&"a(2)".to_owned()), "{asked:?}");
}

/// An arc paired by the same key asks its filter only of the tokens that
/// have the key: `b`'s would panic for 9, whose key is another than that of
/// the 1 `a` takes, wherever 9 lies in `Q`.
#[test]
fn an_arc_paired_by_a_key_asks_only_of_the_tokens_that_have_it() {
    for tokens in [[1, 9], [9, 1]] {
        let record = Record::default();
        let mut b = NetBuilder::new();
        let r = place(&mut b, "R", &[1]);
        let q = place(&mut b, "Q", &tokens);
        b.key(r, "size", |token: &u32| *token);
        b.key(q, "size", |token: &u32| *token);
        let note = record.clone();
        b.transition(
            "T",
            (
                TakeArc::new(r).named("a"),
                TakeArc::new(q)
                    .filter(record.filter("b", one_alone))
                    .named("b"),
            ),
            (),
            move |a: Lent<u32>, b: Lent<u32>| note.note(format!("a={a} b={b}")),
        )
        .guard(Guard::same_key(("a", "size"), ("b", "size")))
        .inline();
        let mut net = built(b);
        assert!(!net.transition_statuses()[0].enabling_failed);
        assert_eq!(record.take(), ["b(1)"], "{tokens:?}");
        assert_eq!(fires(&mut net, &record).0.as_deref(), Some("a=1 b=1"));
    }
}

/// And of none where the token it is paired with lacks the key.
#[test]
fn an_arc_paired_with_a_token_that_lacks_the_key_asks_nothing() {
    let record = Record::default();
    let mut b = NetBuilder::new();
    let p = place(&mut b, "P", &[1, 2]);
    b.key(p, "size", |_: &u32| None::<u32>);
    b.transition(
        "T",
        (
            TakeArc::new(p).named("a"),
            TakeArc::new(p)
                .filter(record.filter("b", |token| Some(token % 2 == 0)))
                .named("b"),
        ),
        (),
        |_: Lent<u32>, _: Lent<u32>| (),
    )
    .guard(Guard::same_key(("a", "size"), ("b", "size")))
    .inline();
    assert_eq!(fires(&mut built(b), &record), (None, vec![]));
}

/// A filter that panics for a token the search does come back for is told:
/// nothing but another token of `a` could leave `c` the 1 it wants.
#[test]
fn a_filter_that_panics_for_a_token_the_search_comes_back_for_is_told() {
    let record = Record::default();
    let mut b = NetBuilder::new();
    let p = place(&mut b, "P", &[1, 2]);
    b.transition(
        "T",
        (
            TakeArc::new(p)
                .filter(record.filter("a", one_alone))
                .named("a"),
            TakeArc::new(p)
                .filter(record.filter("c", |token| Some(token == 1)))
                .named("c"),
        ),
        (),
        |_: Lent<u32>, _: Lent<u32>| (),
    )
    .inline();
    let mut net = built(b);
    assert!(net.transition_statuses()[0].enabling_failed);
    let asked = record.take();
    assert_eq!(asked.last().map(String::as_str), Some("a(2)"), "{asked:?}");
    let fired = catch_unwind(AssertUnwindSafe(|| net.fire(None).map(|_| ())));
    assert!(fired.is_err(), "a fire tells it as it failed");
    assert_eq!(record.take(), ["a(2)"], "the call that failed alone");
}

/// Three arcs of one token on three tokens, over two thousand draws of what
/// each filter answers for each token, a panic among them, held to a plain
/// reckoning: each arc tries its tokens oldest first, asks its filter as it
/// comes to one, and where an arc finds none the one before it goes on. The
/// binding is the same, and no filter is asked what the reckoning did not
/// ask.
#[test]
fn the_search_asks_no_more_than_a_plain_reckoning() {
    type Answers = [[Option<bool>; 3]; 3];
    const ARCS: [&str; 3] = ["a", "b", "c"];

    /// The tokens the arcs from `arc` on take beside `taken`, `Err` where a
    /// filter panics.
    fn reckoned(
        answers: &Answers,
        taken: &[u32],
        asked: &mut Vec<String>,
    ) -> Result<Option<Vec<u32>>, ()> {
        let arc = taken.len();
        if arc == ARCS.len() {
            return Ok(Some(taken.to_vec()));
        }
        for token in 1..=3 {
            asked.push(format!("{}({token})", ARCS[arc]));
            if !answers[arc][token as usize - 1].ok_or(())? || taken.contains(&token) {
                continue;
            }
            let with: Vec<u32> = taken.iter().copied().chain([token]).collect();
            if let Some(found) = reckoned(answers, &with, asked)? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    // A linear congruential generator with a fixed seed.
    let mut state = 1_u64;
    let mut draw = |of: u64| {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) % of
    };
    let mut found_beside_a_panic = 0;
    for _ in 0..2_000 {
        let answers: Answers = std::array::from_fn(|_| {
            std::array::from_fn(|_| match draw(8) {
                0 => None,
                drawn => Some(drawn < 5),
            })
        });
        let mut plainly = Vec::new();
        let Ok(expected) = reckoned(&answers, &[], &mut plainly) else {
            continue;
        };
        let record = Record::default();
        let mut b = NetBuilder::new();
        let p = place(&mut b, "P", &[1, 2, 3]);
        let arc = |arc: usize| {
            let answers = answers[arc];
            let filter = record.filter(ARCS[arc], move |token| answers[token as usize - 1]);
            TakeArc::new(p).filter(filter).named(ARCS[arc])
        };
        let note = record.clone();
        b.transition(
            "T",
            (arc(0), arc(1), arc(2)),
            (),
            move |a: Lent<u32>, b: Lent<u32>, c: Lent<u32>| note.note(format!("{a} {b} {c}")),
        )
        .inline();
        let (bound, asked) = fires(&mut built(b), &record);
        let expected = expected.map(|each| format!("{} {} {}", each[0], each[1], each[2]));
        assert_eq!(bound, expected, "{answers:?}");
        for (at, call) in asked.iter().enumerate() {
            assert!(plainly.contains(call), "{call} not come to: {answers:?}");
            assert!(!asked[..at].contains(call), "{call} twice: {answers:?}");
        }
        let panics = answers.iter().flatten().any(Option::is_none);
        found_beside_a_panic += u32::from(bound.is_some() && panics);
    }
    assert!(found_beside_a_panic > 100, "{found_beside_a_panic}");
}
