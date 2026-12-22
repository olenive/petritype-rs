//! After a designer's function fails as a transition's bindings are
//! searched for, or as its priority is asked, the answers the other calls
//! gave stand, kept as they would be had nothing failed: the next piece of
//! work asks again the call that failed alone, a failure being no answer.
//! Within one piece of work nothing is asked twice. A transition that
//! reads external state is asked everything afresh in each piece of work
//! (`rules/nets-and-tokens.md` 14). Each function records its call, and
//! every transition function is inline.

#[path = "support/call_counts.rs"]
mod call_counts;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use petritype::{
    BindingFunction, Candidates, Clock, ExternalState, Filter, Guard, Lent, Net, NetBuilder,
    Priority, ResetArc, TakeArc, Timing, TransitionId,
};

use call_counts::{Calls, check, nine};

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

/// A net with a function that fails, the transition it belongs to, the
/// record of its calls, and the words it fails with.
struct Bench {
    net: Net,
    failing: TransitionId,
    calls: Calls,
    words: &'static str,
}

/// The net `b` builds, not checking what it keeps: the check asks the
/// functions too.
fn built(b: NetBuilder, failing: TransitionId, calls: Calls, words: &'static str) -> Bench {
    let mut net = b.build().expect("the bench builds");
    net.check_kept_answers(false);
    Bench {
        net,
        failing,
        calls,
        words,
    }
}

/// How `T` of [`filter_then_guard`] is declared.
#[derive(Clone, Copy, PartialEq)]
enum Declared {
    Plain,
    /// It reads external state.
    External,
    /// It is timed, so it is noted enabled as its net is built, outside
    /// any piece of work.
    Timed,
}

/// `T` takes `x` from `P`, holding 1 and 2, through its filter, which
/// refuses 1, and its guard, which fails: the filter answers for two tokens
/// before the guard is asked.
fn filter_then_guard(declared: Declared) -> Bench {
    let calls = Calls::new();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let p = b.place::<u32>("P");
    b.seed(p, [1, 2]);
    let (filter, guard) = (calls.clone(), calls.clone());
    let mut t = b.transition(
        "T",
        (TakeArc::new(p)
            .filter(Filter::function("wanted", move |x: &u32| {
                filter.record("filter", x);
                *x != 1
            }))
            .named("x"),),
        (),
        |_: Lent<u32>| (),
    );
    t.guard(Guard::function("fits", ("x",), move |x: &u32| -> bool {
        guard.record("guard", x);
        panic!("the guard fails")
    }))
    .inline();
    match declared {
        Declared::Plain => {}
        Declared::External => {
            t.reads_external_state(ExternalState::new());
        }
        Declared::Timed => {
            t.timing(Timing::after(Duration::from_secs(30)));
        }
    }
    let t = t.id();
    built(b, t, calls, "the guard fails")
}

/// `T` takes `x` from `P`, holding 1 and 2, through its filter, which
/// accepts both, and its guard, which refuses 1 and, while `failing` is
/// set, fails of 2, else passes it: the second choice of the search.
fn guard_on_the_second_choice(failing: &Arc<AtomicBool>) -> Bench {
    let calls = Calls::new();
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    b.seed(p, [1, 2]);
    let (filter, guard, still) = (calls.clone(), calls.clone(), Arc::clone(failing));
    let mut t = b.transition(
        "T",
        (TakeArc::new(p)
            .filter(Filter::function("wanted", move |x: &u32| {
                filter.record("filter", x);
                true
            }))
            .named("x"),),
        (),
        |_: Lent<u32>| (),
    );
    t.guard(Guard::function("fits", ("x",), move |x: &u32| {
        guard.record("guard", x);
        assert!(*x == 1 || !still.load(Ordering::SeqCst), "the guard fails");
        *x == 2
    }))
    .inline();
    let t = t.id();
    built(b, t, calls, "the guard fails")
}

/// A closure shaped as `bind`: handed `x` and the candidates of `b`.
fn bind_shape<F>(f: F) -> F
where
    F: for<'a> Fn(&'a u32, Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)>,
{
    f
}

/// `T` takes `x` from `P`, holding 1, through its filter, and every token
/// of `B`, holding 10 and 20, through a filter of its own, which its binding
/// function `bind` decides, handed `x` and those candidates; `bind` fails.
fn binding_after_filters() -> Bench {
    let calls = Calls::new();
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let bb = b.place::<u32>("B");
    b.seed(p, [1]);
    b.seed(bb, [10, 20]);
    let (filter, binned, bind) = (calls.clone(), calls.clone(), calls.clone());
    let mut t = b.transition(
        "T",
        (
            TakeArc::new(p)
                .filter(Filter::function("wanted", move |x: &u32| {
                    filter.record("filter", x);
                    true
                }))
                .named("x"),
            ResetArc::new(bb)
                .filter(Filter::function("binned", move |token: &u32| {
                    binned.record("filter", token);
                    true
                }))
                .named("b"),
        ),
        (),
        |_: Lent<u32>, _: Vec<Lent<u32>>| (),
    );
    t.binding_function(BindingFunction::function(
        "bind",
        ("x", "b"),
        ("b",),
        bind_shape(move |x, candidates| {
            let written: Vec<String> = candidates.iter().map(ToString::to_string).collect();
            bind.record("bind", format!("{x},[{}]", written.join(",")));
            panic!("the binding function fails")
        }),
    ))
    .inline();
    let t = t.id();
    built(b, t, calls, "the binding function fails")
}

/// `A` takes from `P`, holding 1, through its filter, and is ranked by a
/// priority function; `B` takes from `R`, holding 5, through its filter and
/// its guard, and its priority function fails. `A` is declared first, so
/// its search and its priority, and `B`'s search, answer before `B`'s
/// priority is asked.
fn priority_after_two_searches() -> Bench {
    let calls = Calls::new();
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let r = b.place::<u32>("R");
    b.seed(p, [1]);
    b.seed(r, [5]);
    let (filter, ranked) = (calls.clone(), calls.clone());
    b.transition(
        "A",
        (TakeArc::new(p)
            .filter(Filter::function("wanted", move |x: &u32| {
                filter.record("filter", x);
                true
            }))
            .named("x"),),
        (),
        |_: Lent<u32>| (),
    )
    .priority(Priority::function("rank", ("x",), move |x: &u32| {
        ranked.record("priority", x);
        0.0
    }))
    .inline();
    let (filter, guard, urgency) = (calls.clone(), calls.clone(), calls.clone());
    let mut t = b.transition(
        "B",
        (TakeArc::new(r)
            .filter(Filter::function("kept", move |y: &u32| {
                filter.record("filter", y);
                true
            }))
            .named("y"),),
        (),
        |_: Lent<u32>| (),
    );
    t.guard(Guard::function("fits", ("y",), move |y: &u32| {
        guard.record("guard", y);
        true
    }))
    .priority(Priority::function(
        "urgency",
        ("y",),
        move |y: &u32| -> f64 {
            urgency.record("priority", y);
            panic!("the priority fails")
        },
    ))
    .inline();
    let t = t.id();
    built(b, t, calls, "the priority fails")
}

/// `act` on `bench`, one piece of work: a listing of every transition's
/// status tells the failure, and an unnamed fire panics with its words.
fn act(bench: &mut Bench, act: &str) {
    let failing = bench.failing.index() as usize;
    match act {
        "listing" => {
            let status = &bench.net.transition_statuses()[failing];
            assert!(
                status.enabling_failed || status.binding_failed || status.priority_failed,
                "{act}: {status:?}"
            );
        }
        "fire" => {
            let words = panicked(|| bench.net.fire(None));
            assert_eq!(words.as_deref(), Some(bench.words), "{act}");
        }
        other => panic!("no act is named {other:?}"),
    }
}

/// A case: what fails, the bench, the calls of the first piece of work, and
/// of each after it, which asks again the call that failed alone.
type Case = (&'static str, fn() -> Bench, &'static str, &'static str);

#[rustfmt::skip]
fn cases() -> [Case; 4] {
    [
        ("a guard fails after a filter answered for two tokens", || filter_then_guard(Declared::Plain), "
            filter(1) filter(2) guard(2) -- the search; other: the filter refuses 1, so 2 is asked
        ", "
            guard(2) -- the call that failed; the filter's answers stand
        "),
        ("a guard fails on the second choice after answering for the first", || {
            guard_on_the_second_choice(&Arc::new(AtomicBool::new(true)))
        }, "
            filter(1) guard(1) filter(2) guard(2) -- the search; other: the guard refuses 1, so 2 is asked
        ", "
            guard(2) -- the call that failed; the answers for 1 and the filter's for 2 stand
        "),
        ("a binding function fails after the filters answered", binding_after_filters, "
            filter(1) filter(10) filter(20) bind(1,[10,20]) -- the search; other: the filters of x and of b, a token each
        ", "
            bind(1,[10,20]) -- the call that failed; the filters' answers stand
        "),
        ("a priority function fails after two searches answered", priority_after_two_searches, "
            filter(1) priority(1) -- A's search and its priority
            filter(5) guard(5) priority(5) -- B's search and its priority; other: B's own token
        ", "
            priority(5) -- the call that failed; both searches and A's priority stand
        "),
    ]
}

/// The first piece of work asks each function once and meets the failure;
/// the second, a listing or a fire alike, asks again the call that failed
/// alone, and meets it again.
#[test]
fn the_next_piece_of_work_asks_again_the_call_that_failed_alone() {
    for (case, bench, first, second) in cases() {
        for (one, other) in [
            ("listing", "listing"),
            ("fire", "fire"),
            ("listing", "fire"),
        ] {
            let case = format!("{case}, a {one} then a {other}");
            let mut bench = bench();
            act(&mut bench, one);
            check(&format!("{case}: the first"), &bench.calls.take(), first);
            act(&mut bench, other);
            check(&format!("{case}: the second"), &bench.calls.take(), second);
        }
    }
}

/// The same net read twice, by a listing and by the status of the
/// transition alone, which is its entry in the listing, then fired, which
/// ends with the failure, and listed again: each piece of work after the
/// first asks the call that failed, and only it.
#[test]
fn the_same_net_read_twice_then_fired_asks_the_call_that_failed_in_each() {
    for (case, bench, first, second) in cases() {
        let mut bench = bench();
        let failing = bench.failing.index() as usize;
        let listed = bench.net.transition_statuses()[failing].clone();
        check(&format!("{case}: the listing"), &bench.calls.take(), first);
        let alone = bench.net.transition_status(bench.failing);
        assert_eq!(
            alone.as_ref(),
            Some(&listed),
            "{case}: the status alone is its entry"
        );
        check(
            &format!("{case}: the status alone"),
            &bench.calls.take(),
            second,
        );
        act(&mut bench, "fire");
        check(&format!("{case}: the fire"), &bench.calls.take(), second);
        assert_eq!(
            bench.net.transition_statuses()[failing],
            listed,
            "{case}: told as before"
        );
        check(
            &format!("{case}: the next listing"),
            &bench.calls.take(),
            second,
        );
    }
}

/// Once the call that failed answers, the search goes on from the answers
/// that stand and finds its binding, which is kept: the piece of work after
/// asks nothing, and a fire takes the token the search found.
#[test]
fn once_the_call_that_failed_answers_the_search_goes_on_from_what_stands() {
    let failing = Arc::new(AtomicBool::new(true));
    let mut bench = guard_on_the_second_choice(&failing);
    let t = bench.failing.index() as usize;
    act(&mut bench, "listing");
    bench.calls.take();
    failing.store(false, Ordering::SeqCst);
    let answered = bench.net.transition_statuses()[t].clone();
    check(
        "once it answers",
        &bench.calls.take(),
        "guard(2) -- the call that failed, which passes 2 now",
    );
    assert!(answered.enabled && answered.firable, "{answered:?}");
    assert_eq!(bench.net.transition_statuses()[t], answered, "kept");
    check("kept", &bench.calls.take(), "");
    bench
        .net
        .fire(None)
        .expect("T fires")
        .expect("T is firable");
    check("the fire", &bench.calls.take(), "");
    let p = bench.net.place_ref::<u32>("P").expect("P").id();
    let left: Vec<u32> = bench
        .net
        .tokens(p)
        .map(|(token, _)| *bench.net.token::<u32>(p, token).expect("a number"))
        .collect();
    assert_eq!(left, [1], "the fire took 2, the binding the search found");
}

/// A net that checks what it keeps against answers worked out afresh
/// passes over a search that failed, which it cannot work out afresh
/// without failing, and finds the binding later searched for from the
/// answers that stood the one a search afresh finds: each reading, the
/// status alone and the fire below would panic were it otherwise.
#[test]
fn the_check_of_what_a_net_keeps_agrees_with_a_search_made_from_what_stood() {
    let failing = Arc::new(AtomicBool::new(true));
    let mut bench = guard_on_the_second_choice(&failing);
    bench.net.check_kept_answers(true);
    let t = bench.failing.index() as usize;
    act(&mut bench, "listing");
    act(&mut bench, "fire");
    failing.store(false, Ordering::SeqCst);
    let answered = bench.net.transition_statuses()[t].clone();
    assert!(answered.enabled && answered.firable, "{answered:?}");
    assert_eq!(bench.net.transition_status(bench.failing), Some(answered));
    bench
        .net
        .fire(None)
        .expect("T fires")
        .expect("T is firable");
    assert!(!bench.net.transition_statuses()[t].enabled, "1 is refused");
}

/// A failure met outside any piece of work, as a timed transition is noted
/// enabled when its net is built, keeps what answered before it as one
/// met in a piece of work does: each piece of work after asks again the
/// call that failed alone.
#[test]
#[rustfmt::skip]
fn a_failure_outside_any_piece_of_work_keeps_what_answered_before_it() {
    let mut bench = filter_then_guard(Declared::Timed);
    check("the build", &bench.calls.take(), "
        filter(1) filter(2) guard(2) -- noting T enabled; other: the filter refuses 1, so 2 is asked
    ");
    for one in ["listing", "fire", "listing"] {
        act(&mut bench, one);
        check(&format!("a {one}"), &bench.calls.take(), "
            guard(2) -- the call that failed; the filter's answers stand
        ");
    }
}

/// A transition that reads external state is asked everything afresh in
/// each piece of work, a failure or none.
#[test]
#[rustfmt::skip]
fn a_transition_that_reads_external_state_is_asked_everything_afresh() {
    let everything = "
        filter(1) filter(2) guard(2) -- the search; other: the filter refuses 1, so 2 is asked
    ";
    for one in ["listing", "fire"] {
        let mut bench = filter_then_guard(Declared::External);
        act(&mut bench, one);
        check(&format!("a {one}: the first"), &bench.calls.take(), everything);
        act(&mut bench, one);
        check(&format!("a {one}: the second"), &bench.calls.take(), everything);
    }
}
