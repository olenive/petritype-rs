//! One designer's function given to two transitions of a net answers the
//! same question once in one piece of work (`rules/nets-and-tokens.md` 14):
//! a guard, a priority function and a binding function, asked of the same
//! tokens, parameters and figures of each level. The one answer, or the one
//! failure, stands for every transition that asks; the next piece of work,
//! other tokens and a change that reaches what it was handed ask again. The
//! same holds as in the Python library. Each function records what it is
//! handed, so that each test holds the questions themselves, and every
//! transition function is inline.

#[path = "support/call_counts.rs"]
mod call_counts;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    BindingFunction, Candidates, ExternalState, Guard, Lent, Level, Net, NetBuilder, PlaceRef,
    Priority, ReadArc, ResetArc, TakeArc, TransitionBuilder, TransitionStatus,
};

use call_counts::Calls;

/// Which kind of function two transitions share.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Guard,
    Priority,
    Binding,
}

const KINDS: [Kind; 3] = [Kind::Guard, Kind::Priority, Kind::Binding];
const MODES: [Mode; 2] = [Mode::Sequential, Mode::Concurrent];

/// One function of a kind to give to several transitions, which records
/// what it is handed and answers what `answers` does: a priority, and for a
/// guard yes and for a binding function its oldest token where that is not
/// 0.
#[derive(Clone)]
enum Shared {
    Guard(Guard),
    Priority(Priority),
    Binding(BindingFunction),
}

/// A closure as a binding function handed one arc's candidates.
fn picks<F>(f: F) -> F
where
    F: for<'a> Fn(Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)>,
{
    f
}

/// The tokens `xs`, as a call is recorded: `1,2`.
fn listed(xs: &[&u32]) -> String {
    let words: Vec<String> = xs.iter().map(ToString::to_string).collect();
    words.join(",")
}

impl Shared {
    fn new(
        kind: Kind,
        calls: &Calls,
        answers: impl Fn(u32) -> f64 + Send + Sync + 'static,
    ) -> Shared {
        let calls = calls.clone();
        match kind {
            Kind::Guard => Shared::Guard(Guard::function("shared", ("x",), move |x: &u32| {
                calls.record("shared", x);
                answers(*x) != 0.0
            })),
            Kind::Priority => {
                Shared::Priority(Priority::function("shared", ("x",), move |x: &u32| {
                    calls.record("shared", x);
                    answers(*x)
                }))
            }
            Kind::Binding => Shared::Binding(BindingFunction::function(
                "shared",
                ("x",),
                ("x",),
                picks(move |xs| {
                    calls.record("shared", listed(&xs));
                    (answers(*xs[0]) != 0.0).then(|| (vec![xs[0]],))
                }),
            )),
        }
    }

    fn give(&self, transition: &mut TransitionBuilder<'_>) {
        match self.clone() {
            Shared::Guard(guard) => transition.guard(guard),
            Shared::Priority(priority) => transition.priority(priority),
            Shared::Binding(binding) => transition.binding_function(binding),
        };
    }
}

/// The calls recorded since the last look, as `shared(1) shared(2)`.
fn asked(calls: &Calls) -> String {
    let calls: Vec<String> = calls.take().iter().map(ToString::to_string).collect();
    calls.join(" ")
}

/// How a listing asks a function of `kind` of `tokens`: all of them where it
/// chooses among them, else the oldest.
fn of(kind: Kind, tokens: &[u32]) -> String {
    let tokens = if kind == Kind::Binding {
        tokens
    } else {
        &tokens[..1]
    };
    format!("shared({})", listed(&tokens.iter().collect::<Vec<_>>()))
}

/// The net `b` builds, not checking what it keeps, since the check asks the
/// functions too; exposed, so that a test writes in it; and the record of
/// its calls emptied.
fn built(mut b: NetBuilder, calls: &Calls) -> Net {
    b.exposed();
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    calls.take();
    net
}

/// `T` and `U`, each taking one token of `S`, which holds `tokens`, both
/// given `shared`; with `external`, both read external state.
fn net_of(shared: &Shared, tokens: &[u32], external: bool, calls: &Calls) -> (Net, PlaceRef<u32>) {
    let mut b = NetBuilder::new();
    let s = b.place::<u32>("S");
    b.seed(s, tokens.iter().copied());
    for name in ["T", "U"] {
        let arc = TakeArc::new(s).named("x");
        let mut t = b.transition(name, (arc,), (), |_: Lent<u32>| ());
        t.inline();
        if external {
            t.reads_external_state(ExternalState::new());
        }
        shared.give(&mut t);
    }
    (built(b, calls), s)
}

fn enabled(net: &Net) -> Vec<bool> {
    let statuses = net.transition_statuses();
    statuses.iter().map(|status| status.enabled).collect()
}

/// Whether the function of `kind` is told to have failed.
fn failed(kind: Kind, status: &TransitionStatus) -> bool {
    match kind {
        Kind::Guard => status.enabling_failed,
        Kind::Priority => status.priority_failed,
        Kind::Binding => status.binding_failed,
    }
}

/// Runs `net` until nothing can go on.
fn run(net: &mut Net, mode: Mode) {
    drivers::run(net, mode, Limits::default()).expect("nothing fails");
}

// ----- one piece of work ------------------------------------------------------

#[test]
fn a_listing_asks_it_once_for_both() {
    for kind in KINDS {
        let calls = Calls::new();
        let (net, _) = net_of(&Shared::new(kind, &calls, |_| 1.0), &[1, 2], false, &calls);
        assert_eq!(enabled(&net), [true, true]);
        assert_eq!(asked(&calls), of(kind, &[1, 2]), "{kind:?}");
    }
}

#[test]
fn a_fire_never_hands_it_the_same_twice() {
    for kind in KINDS {
        for named in [false, true] {
            let calls = Calls::new();
            let shared = Shared::new(kind, &calls, |_| 1.0);
            let (mut net, _) = net_of(&shared, &[1, 2, 3], true, &calls);
            let u = net.transition_named("U").expect("U");
            net.fire(named.then_some(u))
                .expect("not refused")
                .expect("something is firable");
            assert_eq!(
                asked(&calls),
                of(kind, &[1, 2, 3]),
                "{kind:?}, named: {named}"
            );
        }
    }
}

#[test]
fn a_step_asks_it_again_only_of_what_the_firing_before_left() {
    for kind in KINDS {
        let calls = Calls::new();
        let shared = Shared::new(kind, &calls, |_| 1.0);
        let (mut net, _) = net_of(&shared, &[1, 2, 3], true, &calls);
        assert_eq!(net.step().expect("not refused").len(), 2);
        let expected = [of(kind, &[1, 2, 3]), of(kind, &[2, 3])];
        assert_eq!(asked(&calls), expected.join(" "), "{kind:?}");
    }
}

#[test]
fn a_run_in_either_mode_hands_it_no_token_twice() {
    for kind in KINDS {
        for mode in MODES {
            let calls = Calls::new();
            let shared = Shared::new(kind, &calls, |_| 1.0);
            let (mut net, s) = net_of(&shared, &[1, 2, 3], false, &calls);
            run(&mut net, mode);
            assert_eq!(net.count(s.id()), 0);
            let expected = [of(kind, &[1, 2, 3]), of(kind, &[2, 3]), of(kind, &[3])];
            assert_eq!(asked(&calls), expected.join(" "), "{kind:?}, {mode:?}");
        }
    }
}

// ----- state outside the net --------------------------------------------------

/// A function that reads external state gives both its one answer in a piece
/// of work, though it would answer otherwise the next time.
#[test]
fn a_door_that_opens_as_it_is_asked_gives_both_its_one_answer() {
    for kind in [Kind::Guard, Kind::Binding] {
        let calls = Calls::new();
        let times = AtomicU32::new(0);
        let shared = Shared::new(kind, &calls, move |_| {
            f64::from(times.fetch_add(1, Ordering::SeqCst).min(1))
        });
        let (net, _) = net_of(&shared, &[1], true, &calls);
        assert_eq!(enabled(&net), [false, false], "{kind:?}: one no for both");
        assert_eq!(enabled(&net), [true, true], "{kind:?}: asked again");
        assert_eq!(asked(&calls), "shared(1) shared(1)", "{kind:?}");
    }
}

#[test]
fn a_priority_that_moves_as_it_is_asked_gives_both_its_one_answer() {
    let calls = Calls::new();
    let times = AtomicU32::new(1);
    let shared = Shared::new(Kind::Priority, &calls, move |_| {
        f64::from(times.fetch_add(4, Ordering::SeqCst))
    });
    let (net, _) = net_of(&shared, &[1], true, &calls);
    for expected in [1.0, 5.0] {
        for status in net.transition_statuses() {
            assert_eq!((status.priority, status.firable), (Some(expected), true));
        }
    }
    assert_eq!(asked(&calls), "shared(1) shared(1)");
}

/// `First` opens the door as it fires, and the round after it asks again.
#[test]
fn a_round_of_a_run_after_the_door_opens_asks_again() {
    for kind in [Kind::Guard, Kind::Binding] {
        for mode in MODES {
            let calls = Calls::new();
            let open = Arc::new(AtomicBool::new(false));
            let door = Arc::clone(&open);
            let shared = Shared::new(kind, &calls, move |_| {
                f64::from(u8::from(door.load(Ordering::SeqCst)))
            });
            let mut b = NetBuilder::new();
            let go = b.place::<u32>("Go");
            let s = b.place::<u32>("S");
            b.seed(go, [1]);
            b.seed(s, [1]);
            let arc = TakeArc::new(go).named("x");
            b.transition("First", (arc,), (), move |_: Lent<u32>| {
                open.store(true, Ordering::SeqCst);
            })
            .inline();
            for name in ["T", "U"] {
                let arc = TakeArc::new(s).named("x");
                let mut t = b.transition(name, (arc,), (), |_: Lent<u32>| ());
                shared.give(t.inline().reads_external_state(ExternalState::new()));
            }
            let mut net = built(b, &calls);
            run(&mut net, mode);
            assert_eq!(net.count(s.id()), 0);
            assert_eq!(
                asked(&calls),
                "shared(1) shared(1)",
                "{kind:?}, {mode:?}: no in the first round, yes in the second"
            );
        }
    }
}

// ----- a failure --------------------------------------------------------------

/// One that fails is asked once in a piece of work and fails for both, a
/// fire of either with its words; the next piece of work asks it once more.
#[test]
fn one_failure_stands_for_both_and_the_next_piece_of_work_asks_once_again() {
    for kind in KINDS {
        let calls = Calls::new();
        let broken = Arc::new(AtomicBool::new(true));
        let scale = Arc::clone(&broken);
        let shared = Shared::new(kind, &calls, move |_| {
            assert!(!scale.load(Ordering::SeqCst), "the scale is broken");
            1.0
        });
        let (mut net, _) = net_of(&shared, &[1], false, &calls);
        let work = net.piece_of_work();
        for status in net.transition_statuses() {
            assert!(failed(kind, &status), "{kind:?}: {}", status.enabled);
        }
        for name in ["T", "U"] {
            let transition = net.transition_named(name).expect("a transition");
            let met = catch_unwind(AssertUnwindSafe(|| net.fire(transition)));
            let words = met.expect_err("the failure goes on");
            let words = words
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| words.downcast_ref::<&str>().copied());
            assert_eq!(words, Some("the scale is broken"), "{kind:?}, {name}");
        }
        assert_eq!(asked(&calls), "shared(1)", "{kind:?}: one piece of work");
        drop(work);
        broken.store(false, Ordering::SeqCst);
        for status in net.transition_statuses() {
            assert!(status.enabled && !failed(kind, &status), "{kind:?}");
        }
        assert_eq!(asked(&calls), "shared(1)", "{kind:?}: asked once again");
    }
}

/// A priority that is no finite number fails for both, asked once: each
/// transition judges the one answer, and names itself.
#[test]
fn each_transition_judges_a_priority_that_is_no_number() {
    let calls = Calls::new();
    let shared = Shared::new(Kind::Priority, &calls, |_| f64::NAN);
    let (mut net, _) = net_of(&shared, &[1], false, &calls);
    let _work = net.piece_of_work();
    let statuses = net.transition_statuses();
    assert!(statuses.iter().all(|status| status.priority_failed));
    for name in ["T", "U"] {
        let transition = net.transition_named(name).expect("a transition");
        let refused = net.fire(transition).expect_err("no lawful priority");
        assert!(
            refused.to_string().contains(&format!("{name:?}")),
            "{refused}"
        );
    }
    assert_eq!(asked(&calls), "shared(1)");
}

// ----- which function, and what makes another question --------------------------

/// Two guards written in one place in the program whose captures differ are
/// two functions, which the build cannot tell apart, so each is asked.
#[test]
fn two_functions_of_one_type_are_two() {
    let calls = Calls::new();
    let above = |least: u32| {
        let calls = calls.clone();
        Guard::function("above", ("x",), move |x: &u32| {
            calls.record("above", least);
            *x > least
        })
    };
    let mut b = NetBuilder::new();
    let s = b.place::<u32>("S");
    b.seed(s, [5]);
    for (name, least) in [("T", 9), ("U", 1)] {
        let arc = TakeArc::new(s).named("x");
        b.transition(name, (arc,), (), |_: Lent<u32>| ())
            .inline()
            .guard(above(least));
    }
    let net = built(b, &calls);
    assert_eq!(enabled(&net), [false, true]);
    assert_eq!(asked(&calls), "above(9) above(1)");
}

thread_local! {
    /// What [`noted`] was handed, on this test's thread.
    static HANDED: std::cell::RefCell<Vec<u32>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn noted(x: &u32) -> bool {
    HANDED.with(|handed| handed.borrow_mut().push(*x));
    true
}

/// A function that captures nothing is one function wherever a guard is
/// made of it, under two names too.
#[test]
fn one_function_under_two_names_is_one() {
    let mut b = NetBuilder::new();
    let s = b.place::<u32>("S");
    b.seed(s, [1]);
    for name in ["T", "U"] {
        let arc = TakeArc::new(s).named("x");
        b.transition(name, (arc,), (), |_: Lent<u32>| ())
            .inline()
            .guard(Guard::function(name, ("x",), noted));
    }
    let net = built(b, &Calls::new());
    assert_eq!(enabled(&net), [true, true]);
    assert_eq!(HANDED.with(std::cell::RefCell::take), [1]);
}

/// The same number in two places is two tokens, so two questions; and so is
/// one in a port, whose tokens have the ids the net inside gives them.
#[test]
fn an_equal_token_of_another_place_is_another_token() {
    let calls = Calls::new();
    let shared = Shared::new(Kind::Guard, &calls, |_| 1.0);
    let mut inner = NetBuilder::new();
    let port = inner.place::<u32>("Port");
    inner.port(port);
    inner.seed(port, [1]);
    let inner = built(inner, &calls);
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let other = b.place::<u32>("B");
    b.seed(a, [1]);
    b.seed(other, [1]);
    let sub = b.subnet_place("Sub", inner);
    let window = b.port_of::<u32>(sub, "Port");
    for (name, place) in [("T", a), ("U", other), ("V", window), ("W", window)] {
        let arc = TakeArc::new(place).named("x");
        let mut t = b.transition(name, (arc,), (), |_: Lent<u32>| ());
        shared.give(t.inline());
    }
    let net = built(b, &calls);
    let inside = net.subnet(sub.id()).expect("the subnet");
    assert_eq!(
        inside.tokens(port.id()).next().map(|(token, _)| token),
        net.tokens(a.id()).next().map(|(token, _)| token),
        "the two have one id, each in its own net"
    );
    assert_eq!(enabled(&net), [true; 4]);
    assert_eq!(asked(&calls), "shared(1) shared(1) shared(1)");
}

/// `T` takes one token and `U` two, and the function answers one: right for
/// `T`, an error for `U`, though it is asked once.
#[test]
fn each_transition_judges_a_binding_functions_one_answer_by_its_own_arcs() {
    let calls = Calls::new();
    let shared = Shared::new(Kind::Binding, &calls, |_| 1.0);
    let mut b = NetBuilder::new();
    let s = b.place::<u32>("S");
    b.seed(s, [1, 2]);
    for (name, number) in [("T", 1), ("V", 1), ("U", 2)] {
        let arc = TakeArc::new(s).list_of(number).named("x");
        let mut t = b.transition(name, (arc,), (), |_: Vec<Lent<u32>>| ());
        shared.give(t.inline());
    }
    let net = built(b, &calls);
    let statuses = net.transition_statuses();
    assert_eq!(
        statuses.iter().map(|s| s.enabled).collect::<Vec<_>>(),
        [true, true, false]
    );
    assert_eq!(
        statuses
            .iter()
            .map(|s| s.binding_failed)
            .collect::<Vec<_>>(),
        [false, false, true]
    );
    assert_eq!(asked(&calls), "shared(1,2)");
}

/// The tokens a shared answer gives are the ones it gave, whichever they
/// are: not the oldest, and not by where they stood when it was asked.
#[test]
fn a_binding_functions_one_answer_gives_both_the_tokens_it_gave() {
    let calls = Calls::new();
    let record = calls.clone();
    let last = BindingFunction::function(
        "last",
        ("x",),
        ("x",),
        picks(move |xs| {
            record.record("last", listed(&xs));
            Some((vec![*xs.last()?],))
        }),
    );
    let mut b = NetBuilder::new();
    let s = b.place::<u32>("S");
    b.seed(s, [1, 2, 3]);
    for name in ["T", "U"] {
        let into = b.place::<u32>(name);
        b.transition(
            name,
            (TakeArc::new(s).named("x"),),
            (into.named("into").passing_on("x"),),
            |x: Lent<u32>| (x.pass_on(),),
        )
        .inline()
        .binding_function(last.clone());
    }
    let mut net = built(b, &calls);
    let _work = net.piece_of_work();
    assert_eq!(enabled(&net), [true, true]);
    let u = net.transition_named("U").expect("U");
    net.fire(u).expect("not refused").expect("named");
    let into = net.place_named("U").expect("U's place");
    let landed = net
        .tokens(into)
        .next()
        .map(|(token, _)| token)
        .expect("one");
    assert_eq!(net.token::<u32>(into, landed), Some(&3));
    assert_eq!(asked(&calls), "last(1,2,3)");
}

/// Which arc each part of an answer is for is its transition's to say: `U`
/// names the arcs `split` gives the other way round, so what it answers for
/// `T` is no lawful answer for `U`.
#[test]
fn what_a_binding_function_gives_is_read_as_its_transition_names_it() {
    fn split<'a>(
        a: Candidates<'a, u32>,
        b: Candidates<'a, u32>,
    ) -> Option<(Vec<&'a u32>, Vec<&'a u32>)> {
        Some((a.to_vec(), b.to_vec()))
    }
    let mut net = NetBuilder::new();
    let places = [net.place::<u32>("A"), net.place::<u32>("B")];
    for (place, token) in places.into_iter().zip([1, 2]) {
        net.seed(place, [token]);
    }
    for (name, gives) in [("T", ("a", "b")), ("U", ("b", "a"))] {
        net.transition(
            name,
            (
                TakeArc::new(places[0]).named("a"),
                TakeArc::new(places[1]).named("b"),
            ),
            (),
            |_: Lent<u32>, _: Lent<u32>| (),
        )
        .inline()
        .binding_function(BindingFunction::function(name, ("a", "b"), gives, split));
    }
    let net = built(net, &Calls::new());
    let statuses = net.transition_statuses();
    assert_eq!([statuses[0].enabled, statuses[1].enabled], [true, false]);
    assert!(statuses[1].binding_failed);
}

/// The places of two levels may differ; their figures decide: `T` sends to
/// `A` and `V` to `C`, both empty, and `U` to `B`, which holds two.
#[test]
fn a_binding_function_handed_another_level_is_asked_again() {
    fn shape<F>(f: F) -> F
    where
        F: for<'a> Fn(Candidates<'a, u32>, &'a Level<i64>) -> Option<(Vec<&'a u32>,)>,
    {
        f
    }
    let calls = Calls::new();
    let record = calls.clone();
    let until_two = BindingFunction::function(
        "until_two",
        ("xs", "out"),
        ("xs",),
        shape(move |xs, out| {
            record.record("until_two", out.amount);
            (out.amount < 2).then(|| (xs.to_vec(),))
        }),
    );
    let mut b = NetBuilder::new();
    let s = b.place::<u32>("S");
    b.seed(s, [1]);
    for (name, place, tokens) in [("T", "A", 0), ("U", "B", 2), ("V", "C", 0)] {
        let into = b.place::<usize>(place);
        b.seed(into, std::iter::repeat_n(7, tokens));
        b.transition(
            name,
            (ResetArc::new(s).named("xs"),),
            (into.named("out"),),
            |xs: Vec<Lent<u32>>| (xs.len(),),
        )
        .inline()
        .binding_function(until_two.clone());
    }
    let net = built(b, &calls);
    assert_eq!(enabled(&net), [true, false, true]);
    assert_eq!(asked(&calls), "until_two(0) until_two(2)");
}

// ----- a change that reaches what it was handed, within a piece of work ---------

#[test]
fn a_parameter_set_within_a_piece_of_work_asks_again_once() {
    let calls = Calls::new();
    let record = calls.clone();
    let under = Guard::function("under", ("x", "most"), move |x: &u32, most: &u32| {
        record.record("under", format!("{x},{most}"));
        x < most
    });
    let mut b = NetBuilder::new();
    b.param("most", 9_u32);
    let s = b.place::<u32>("S");
    b.seed(s, [5]);
    for name in ["T", "U"] {
        let arc = TakeArc::new(s).named("x");
        b.transition(name, (arc,), (), |_: Lent<u32>| ())
            .inline()
            .guard(under.clone());
    }
    let mut net = built(b, &calls);
    let _work = net.piece_of_work();
    assert_eq!(enabled(&net), [true, true]);
    net.set_param("most", 3_u32).expect("a parameter");
    assert_eq!(enabled(&net), [false, false]);
    assert_eq!(asked(&calls), "under(5,9) under(5,3)");
}

/// A token replaced, which keeps its id, is asked of again once; one that
/// arrives beside it changes nothing the guard was handed.
#[test]
fn a_token_replaced_within_a_piece_of_work_is_asked_of_again_once() {
    for kind in [Kind::Guard, Kind::Priority] {
        let calls = Calls::new();
        let shared = Shared::new(kind, &calls, |x| f64::from(3 - x));
        let (mut net, s) = net_of(&shared, &[1], false, &calls);
        let (token, _) = net.tokens(s.id()).next().expect("a token");
        let _work = net.piece_of_work();
        net.transition_statuses();
        net.put(s, 7);
        net.transition_statuses();
        assert_eq!(asked(&calls), "shared(1)", "{kind:?}");
        net.replace(s, token, 2).expect("replaced");
        net.transition_statuses();
        assert_eq!(asked(&calls), "shared(2)", "{kind:?}");
    }
}

/// A yard of one carrier whose port `Cargo` is empty, in a port of the
/// subnet `Sub`, or in a place of the net itself: `T` and `U` read it under
/// one guard, which says yes while the carrier is empty.
fn yard(in_a_port: bool, calls: &Calls) -> (Net, petritype::PlaceId, Option<petritype::PlaceId>) {
    let carrier = || {
        let mut b = NetBuilder::new();
        let cargo = b.place::<u32>("Cargo");
        b.port(cargo);
        b.build().expect("a carrier")
    };
    let record = calls.clone();
    let empty = Guard::function("empty", ("net",), move |net: &Net| {
        let cargo = net.place_named("Cargo").expect("Cargo");
        record.record("empty", net.count(cargo));
        net.count(cargo) == 0
    });
    let mut b = NetBuilder::new();
    let (nets, sub) = if in_a_port {
        let mut inner = NetBuilder::new();
        let nets = inner.place_nested::<Net>("Nets");
        inner.port(nets);
        inner.seed(nets, [carrier()]);
        let sub = b.subnet_place("Sub", built(inner, calls));
        (b.port_of::<Net>(sub, "Nets"), Some(sub.id()))
    } else {
        let nets = b.place_nested::<Net>("Nets");
        b.seed(nets, [carrier()]);
        (nets, None)
    };
    for name in ["T", "U"] {
        let arc = ReadArc::new(nets).named("net");
        b.transition(name, (arc,), (), |_: &Net| ())
            .inline()
            .guard(empty.clone());
    }
    (built(b, calls), nets.id(), sub)
}

/// A net the token carries that changes within a piece of work has it asked
/// again once: reached in a place of the net, through a window on a port,
/// or by a change the subnet made of its own.
#[test]
fn a_net_a_token_carries_that_changes_within_a_piece_of_work_asks_again_once() {
    let load = |net: &mut Net, place| {
        let (token, _) = net.tokens(place).next().expect("a carrier");
        net.nested_scope(place, token, |nets| {
            let cargo = nets[0].1.place_ref::<u32>("Cargo").expect("Cargo");
            nets[0].1.put(cargo, 7);
        })
        .expect("the carrier is at rest");
    };
    for (in_a_port, by_the_subnet) in [(false, false), (true, false), (true, true)] {
        let calls = Calls::new();
        let (mut net, nets, sub) = yard(in_a_port, &calls);
        let _work = net.piece_of_work();
        assert_eq!(enabled(&net), [true, true]);
        assert_eq!(asked(&calls), "empty(0)");
        match sub.filter(|_| by_the_subnet) {
            Some(sub) => net
                .subnet_scope(sub, |subnet| {
                    let port = subnet.place_named("Nets").expect("Nets");
                    load(subnet, port);
                })
                .expect("the subnet is at rest"),
            None => load(&mut net, nets),
        }
        let case = format!("in a port: {in_a_port}, by the subnet: {by_the_subnet}");
        assert_eq!(enabled(&net), [false, false], "{case}");
        assert_eq!(enabled(&net), [false, false], "{case}");
        assert_eq!(asked(&calls), "empty(1)", "{case}");
    }
}
