//! A guard, a priority function and a binding function are never asked twice
//! with the same inputs within one piece of work, a choice, a step, a round
//! of a run or a reading, though a change marks their transition in between
//! (`rules/nets-and-tokens.md` 14): the answer, or the failure, stands. A
//! function given to one transition as one given to several
//! (`a_function_two_transitions_share_is_asked_once.rs`), and as a filter. A
//! change that reaches what it was handed asks it again, and so does the
//! next piece of work. The same holds as in the Python library.
//!
//! Each function records what it is handed. `First`, chosen before `T`,
//! takes a token from a place that `T` takes from too, and so marks it; or a
//! program makes the change between two calls of one piece of work
//! (`Net::piece_of_work`).

#[path = "support/call_counts.rs"]
mod call_counts;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    BindingFunction, Candidates, Clock, ExternalState, Filter, Guard, Lent, Net, NetBuilder,
    Priority, ReadArc, TakeArc, Timing, TransitionBuilder,
};

use call_counts::Calls;

const MINUTE: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Guard,
    Priority,
    Binding,
}

const KINDS: [Kind; 3] = [Kind::Guard, Kind::Priority, Kind::Binding];

/// Gives `t` a function of `kind` that is handed its `x` alone, records it
/// and fails while `broken`: a guard that says yes, a priority of 0, which
/// `First` has too, and a binding function that takes the oldest.
fn give(t: &mut TransitionBuilder<'_>, kind: Kind, calls: &Calls, broken: &Arc<AtomicBool>) {
    fn picks<F>(f: F) -> F
    where
        F: for<'a> Fn(Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)>,
    {
        f
    }
    let (calls, broken) = (calls.clone(), Arc::clone(broken));
    let ask = move |handed: String| {
        calls.record("asked", handed);
        assert!(!broken.load(Ordering::SeqCst), "the scale is broken");
    };
    match kind {
        Kind::Guard => t.guard(Guard::function("f", ("x",), move |x: &u32| {
            ask(x.to_string());
            true
        })),
        Kind::Priority => t.priority(Priority::function("f", ("x",), move |x: &u32| {
            ask(x.to_string());
            0.0
        })),
        Kind::Binding => t.binding_function(BindingFunction::function(
            "f",
            ("x",),
            ("x",),
            picks(move |xs| {
                let handed: Vec<String> = xs.iter().map(ToString::to_string).collect();
                ask(handed.join(","));
                Some((vec![xs[0]],))
            }),
        )),
    };
}

/// What a function of `kind` is asked where `S` holds `tokens`.
fn of(kind: Kind, tokens: &[u32]) -> String {
    let handed = match kind {
        Kind::Binding => tokens,
        _ => &tokens[..1],
    };
    let handed: Vec<String> = handed.iter().map(ToString::to_string).collect();
    format!("asked({})", handed.join(","))
}

fn asked(calls: &Calls) -> Vec<String> {
    calls.take().iter().map(ToString::to_string).collect()
}

/// The net `b` builds, not checking what it keeps, since the check asks the
/// functions too, and the record of its calls emptied.
fn built(mut b: NetBuilder, calls: &Calls) -> Net {
    b.exposed();
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    calls.take();
    net
}

struct Bench {
    net: Net,
    calls: Calls,
    broken: Arc<AtomicBool>,
}

/// `T`, which takes `x` of `S`, 5 and 6, all that its function of `kind` is
/// handed, and `y` of `R`; and `First`, declared before it, which takes a
/// token of `R`, where there is one for each.
fn bench(kind: Kind, external: bool) -> Bench {
    let (calls, broken) = (Calls::new(), Arc::default());
    let mut b = NetBuilder::new();
    let (s, r) = (b.place::<u32>("S"), b.place::<u32>("R"));
    b.seed(s, [5, 6]);
    b.seed(r, [1, 2]);
    let go = b.place::<u32>("Go");
    b.seed(go, [1]);
    let arcs = (TakeArc::new(go).named("go"), TakeArc::new(r).named("y"));
    b.transition("First", arcs, (), |_: Lent<u32>, _: Lent<u32>| ())
        .inline();
    let arcs = (TakeArc::new(s).named("x"), TakeArc::new(r).named("y"));
    let mut t = b.transition("T", arcs, (), |_: Lent<u32>, _: Lent<u32>| ());
    t.inline();
    if external {
        t.reads_external_state(ExternalState::new().what("the door"));
    }
    give(&mut t, kind, &calls, &broken);
    let net = built(b, &calls);
    Bench { net, calls, broken }
}

/// The names of the transitions a step of `net` fires.
fn step(net: &mut Net) -> Vec<String> {
    let fired = net.step().expect("not refused");
    let names = fired.iter().map(|firing| {
        let mut all = net.transitions();
        let found = all.find(|(id, _)| *id == firing.transition());
        found.expect("a transition").1.name.to_owned()
    });
    names.collect()
}

#[test]
fn a_change_beside_what_it_was_handed_asks_it_nothing_again_within_a_step() {
    for kind in KINDS {
        for external in [false, true] {
            let mut bench = bench(kind, external);
            assert_eq!(step(&mut bench.net), ["First", "T"]);
            assert_eq!(
                asked(&bench.calls),
                [of(kind, &[5, 6])],
                "{kind:?}, external {external}"
            );
        }
    }
}

/// One put between two readings of one piece of work, behind the tokens it
/// was handed: a guard and a priority are handed the same, a binding
/// function a token more.
#[test]
fn a_token_put_behind_the_one_it_was_handed_asks_it_nothing_again() {
    for kind in KINDS {
        let Bench { mut net, calls, .. } = bench(kind, false);
        let s = net.place_ref::<u32>("S").unwrap();
        let _work = net.piece_of_work();
        net.transition_statuses();
        net.put(s, 7);
        net.transition_statuses();
        let expected = match kind {
            Kind::Binding => vec![of(kind, &[5, 6]), of(kind, &[5, 6, 7])],
            _ => vec![of(kind, &[5])],
        };
        assert_eq!(asked(&calls), expected, "{kind:?}");
    }
}

/// The round after the one that fired `First` is another piece of work,
/// which the change reaches; a round of a concurrent run chooses both.
#[test]
fn nor_within_a_round_of_a_run() {
    for kind in KINDS {
        for mode in [Mode::Sequential, Mode::Concurrent] {
            let mut bench = bench(kind, false);
            drivers::run(&mut bench.net, mode, Limits::default()).expect("nothing fails");
            let s = bench.net.place_named("S").unwrap();
            assert_eq!(bench.net.count(s), 1, "R had a token for one of T's");
            let whole = of(kind, &[5, 6]);
            let mut expected = match mode {
                Mode::Sequential => vec![whole.clone(), whole],
                _ => vec![whole],
            };
            if kind == Kind::Guard {
                // Asked as the token is chosen, before R is found empty.
                expected.push(of(kind, &[6]));
            }
            assert_eq!(asked(&bench.calls), expected, "{kind:?}, {mode:?}");
        }
    }
}

/// The failure stands for the piece of work, whatever changed beside what
/// failed; the next asks once more.
#[test]
fn a_failure_stands_for_its_piece_of_work_as_an_answer_does() {
    for kind in KINDS {
        let Bench {
            mut net,
            calls,
            broken,
        } = bench(kind, false);
        broken.store(true, Ordering::SeqCst);
        let t = net.transition_named("T").unwrap();
        let r = net.place_ref::<u32>("R").unwrap();
        let whole = || vec![of(kind, &[5, 6])];
        {
            let _work = net.piece_of_work();
            for _look in 0..2 {
                let met = catch_unwind(AssertUnwindSafe(|| net.fire(t)));
                let met = met.expect_err("it goes on");
                let words = met.downcast_ref::<String>().map(String::as_str);
                let words = words.or_else(|| met.downcast_ref::<&str>().copied());
                assert_eq!(words, Some("the scale is broken"), "{kind:?}");
                net.put(r, 2);
            }
        }
        assert_eq!(asked(&calls), whole(), "{kind:?}: one piece of work");
        broken.store(false, Ordering::SeqCst);
        assert!(net.transition_status(t).unwrap().enabled);
        assert_eq!(asked(&calls), whole(), "{kind:?}: the next");
    }
}

#[test]
fn the_next_piece_of_work_asks_again_what_reads_external_state() {
    for kind in KINDS {
        let Bench { net, calls, .. } = bench(kind, true);
        for _reading in 0..2 {
            net.transition_statuses();
            assert_eq!(asked(&calls), [of(kind, &[5, 6])], "{kind:?}");
        }
    }
}

// ----- a change that reaches what it was handed --------------------------------

#[test]
fn a_parameter_it_reads_asks_it_again_and_another_does_not() {
    for (name, expected) in [
        ("most", &["under(5,9)", "under(5,8)"][..]),
        ("other", &["under(5,9)"]),
    ] {
        let calls = Calls::new();
        let record = calls.clone();
        let mut b = NetBuilder::new();
        b.param("most", 9_u32);
        b.param("other", 0_u32);
        let s = b.place::<u32>("S");
        b.seed(s, [5]);
        b.transition("T", (TakeArc::new(s).named("x"),), (), |_: Lent<u32>| ())
            .inline()
            .guard(Guard::function(
                "under",
                ("x", "most"),
                move |x: &u32, most: &u32| {
                    record.record("under", format!("{x},{most}"));
                    x < most
                },
            ))
            .priority(Priority::function(
                "weight",
                ("x", "other"),
                |_: &u32, other: &u32| f64::from(*other),
            ));
        let mut net = built(b, &calls);
        let _work = net.piece_of_work();
        assert!(net.transition_statuses()[0].enabled);
        net.set_param(name, 8_u32).unwrap();
        assert!(net.transition_statuses()[0].enabled);
        assert_eq!(asked(&calls), expected, "{name}");
    }
}

#[test]
fn a_net_it_was_handed_that_changes_asks_it_again() {
    let calls = Calls::new();
    let record = calls.clone();
    let mut inner = NetBuilder::new();
    let bays = inner.place::<u32>("Bays");
    inner.port(bays);
    let mut b = NetBuilder::new();
    let nets = b.place_nested::<Net>("Nets");
    b.seed(nets, [inner.build().unwrap()]);
    b.transition("T", (ReadArc::new(nets).named("net"),), (), |_: &Net| ())
        .inline()
        .guard(Guard::function("empty", ("net",), move |net: &Net| {
            let held = net.count(net.place_named("Bays").unwrap());
            record.record("empty", held);
            held == 0
        }));
    let mut net = built(b, &calls);
    let (token, _) = net.tokens(nets.id()).next().unwrap();
    let _work = net.piece_of_work();
    assert!(net.transition_statuses()[0].enabled);
    net.nested_scope(nets.id(), token, |inside| inside[0].1.put(bays, 7))
        .unwrap();
    assert!(!net.transition_statuses()[0].enabled);
    assert_eq!(asked(&calls), ["empty(0)", "empty(1)"]);
}

// ----- a timed transition, noted as a change is made ---------------------------

/// Between two calls: the noting reads no answer the old parameter gave.
#[test]
fn a_timed_transition_is_noted_by_the_parameter_as_it_is_set() {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(std::time::SystemTime::UNIX_EPOCH));
    b.param("most", 9_u32);
    let s = b.place::<u32>("S");
    b.seed(s, [5]);
    b.transition("T", (TakeArc::new(s).named("x"),), (), |_: Lent<u32>| ())
        .inline()
        .timing(Timing::after(MINUTE))
        .guard(Guard::function(
            "under",
            ("x", "most"),
            |x: &u32, most: &u32| x < most,
        ));
    let mut net = b.build().unwrap();
    for (most, enabled) in [(3_u32, false), (8, true), (2, false)] {
        net.set_param("most", most).unwrap();
        assert_eq!(net.next_due().is_some(), enabled, "most {most}");
    }
}

#[test]
fn a_timed_transition_is_noted_by_the_net_it_reads_as_that_changes() {
    let empty = |net: &Net| net.count(net.place_named("Bays").unwrap()) == 0;
    for by_a_filter in [false, true] {
        let mut inner = NetBuilder::new();
        inner.exposed();
        let bays = inner.place::<u32>("Bays");
        inner.port(bays);
        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(Clock::simulated(std::time::SystemTime::UNIX_EPOCH));
        let nets = b.place_nested::<Net>("Nets");
        b.seed(nets, [inner.build().unwrap()]);
        let read = ReadArc::new(nets);
        let read = match by_a_filter {
            true => read.filter(Filter::function("empty", empty)),
            false => read,
        };
        let mut t = b.transition("T", (read.named("net"),), (), |_: &Net| ());
        t.inline().timing(Timing::after(MINUTE));
        if !by_a_filter {
            t.guard(Guard::function("empty", ("net",), empty));
        }
        let mut net = b.build().unwrap();
        assert!(net.next_due().is_some());
        let (token, _) = net.tokens(nets.id()).next().unwrap();
        net.nested_scope(nets.id(), token, |inside| inside[0].1.put(bays, 7))
            .unwrap();
        assert_eq!(net.next_due(), None, "by a filter: {by_a_filter}");
    }
}
