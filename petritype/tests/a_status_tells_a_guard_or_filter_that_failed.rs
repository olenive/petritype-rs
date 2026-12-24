//! A guard or a filter that panics as a transition's enabling is worked
//! out is told in its status, `enabling_failed`, and never goes on from a
//! status, one transition's or the listing. Where it panicked before a
//! binding was found, as the bindings or what a place's limit holds the
//! transition back by were searched for, the transition is not enabled,
//! not firable, holds nothing back and is held back by nothing, and a
//! fire, a step and a run still panic with the function's words; where it
//! panicked as why a place's limit holds the transition back was worked
//! out, the status and a named fire's refusal, which ask why, tell it, and
//! a choice, which does not, goes on; where it panicked as the enabling
//! degree was counted, the transition is enabled with the firings counted
//! before it, firable as for its binding
//! (`a_transition_with_a_lawful_binding_is_enabled_though_its_enabling_degree_failed.rs`).
//! A status keeps what the function failed with for its piece of work, so
//! what needs that answer there fails with the same words without asking
//! again, or takes the binding found, asking nothing, and the next piece
//! of work asks again the call that failed alone (`rules/enabling.md` 7,
//! `rules/nets-and-tokens.md` 13, 14). Each function records its call.

#[path = "support/call_counts.rs"]
mod call_counts;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    Filter, Guard, InhibitorArc, Lent, Net, NetBuilder, PlaceRef, Reach, ResetArc, TakeArc,
    TransitionId, TransitionStatus,
};

use call_counts::{Calls, check};

/// The designer's functions of `High` that may fail, each by the name its
/// calls are recorded under.
const WHERE: [&str; 4] = ["guard", "filter", "filter_over_all", "inhibitor_filter"];

/// The stage of the working-out at which the function fails.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Stage {
    /// The search for a binding: it fails of the first token it is asked
    /// about.
    Search,
    /// The enabling degree: `High` has an auto-concurrency of 2, and the
    /// guard or the filter passes the oldest token of `P` and fails of the
    /// next, which only the degree asks about.
    Degree,
    /// What a place's limit holds `High` back by: `P` keeps 2, so the
    /// search for a binding stops before it asks anything, and only the
    /// search with no limit looked at asks the functions.
    HeldBack,
}

const STAGES: [Stage; 3] = [Stage::Search, Stage::Degree, Stage::HeldBack];

/// The functions that may fail at `stage`: at the enabling degree, only
/// those asked about the second token of `P`.
fn failing_at(stage: Stage) -> &'static [&'static str] {
    match stage {
        Stage::Degree => &WHERE[..2],
        Stage::Search | Stage::HeldBack => &WHERE,
    }
}

/// A net, its transitions, the places they put into and the record of
/// its calls.
struct Bench {
    net: Net,
    high: TransitionId,
    low: TransitionId,
    outputs: [PlaceRef<u32>; 2],
    calls: Calls,
    /// Whether the function that fails still does: cleared, it answers.
    failing: Arc<AtomicBool>,
}

impl Bench {
    /// Whether nothing has fired: neither transition put a token.
    fn nothing_fired(&self) -> bool {
        self.outputs
            .iter()
            .all(|place| self.net.count(place.id()) == 0)
    }
}

/// `High`, of priority 5, takes `x` from `P`, holding 1 and 2, through its
/// filter, which its guard is asked of; every token of `Bin`, holding 3,
/// through a filter over all; and is held back by a token of `Stop`,
/// holding 9, that its inhibitor arc's filter accepts, which it refuses.
/// `Low`, of priority 0, takes from `R`, holding 7, and asks no designer's
/// function. The function `fails` names panics, saying `the <fails>
/// fails`, as `stage` says; any other name fails nothing. The net does not
/// check what it keeps, since the check asks the functions too.
fn bench(fails: &'static str, stage: Stage) -> Bench {
    let calls = Calls::new();
    let from = if stage == Stage::Degree { 2 } else { 1 };
    let mut b = NetBuilder::new();
    let p = b.place::<u32>("P");
    let bin = b.place::<u32>("Bin");
    let stop = b.place::<u32>("Stop");
    let q = b.place::<u32>("Q");
    let r = b.place::<u32>("R");
    let s = b.place::<u32>("S");
    b.seed(p, [1, 2]);
    b.seed(bin, [3]);
    b.seed(stop, [9]);
    b.seed(r, [7]);
    if stage == Stage::HeldBack {
        b.minimum(p, 2);
    }
    let failing = Arc::new(AtomicBool::new(true));
    let still = Arc::clone(&failing);
    let fail = move |function: &str, token: u32| {
        assert!(
            !(function == fails && token >= from && still.load(Ordering::SeqCst)),
            "the {fails} fails"
        );
    };
    let (filter, guard, over_all, inhibitor) =
        (calls.clone(), calls.clone(), calls.clone(), calls.clone());
    let (fails_filter, fails_over_all, fails_guard) = (fail.clone(), fail.clone(), fail.clone());
    let mut high = b.transition(
        "High",
        (
            TakeArc::new(p)
                .filter(Filter::function("wanted", move |x: &u32| {
                    filter.record("filter", x);
                    fails_filter("filter", *x);
                    true
                }))
                .named("x"),
            ResetArc::new(bin)
                .filter_all("binned", move |tokens: &[&u32]| {
                    let written: Vec<String> = tokens.iter().map(ToString::to_string).collect();
                    over_all.record("filter_over_all", written.join(","));
                    fails_over_all("filter_over_all", 1);
                    tokens.to_vec()
                })
                .named("bin"),
        ),
        (q.named("y"),),
        |x: Lent<u32>, _: Vec<Lent<u32>>| (*x,),
    );
    high.guard(Guard::function("fits", ("x",), move |x: &u32| {
        guard.record("guard", x);
        fails_guard("guard", *x);
        true
    }))
    .inhibitor(
        InhibitorArc::new(stop)
            .filter(Filter::function("stopping", move |token: &u32| {
                inhibitor.record("inhibitor_filter", token);
                fail("inhibitor_filter", 1);
                false
            }))
            .named("stop"),
    )
    .priority(5.0)
    .auto_concurrency(if stage == Stage::Degree { 2 } else { 1 })
    .inline();
    let high = high.id();
    let low = b
        .transition(
            "Low",
            (TakeArc::new(r).named("y"),),
            (s.named("z").passing_on("y"),),
            |y: Lent<u32>| (y.pass_on(),),
        )
        .inline()
        .id();
    let mut net = b.build().expect("the bench builds");
    net.check_kept_answers(false);
    Bench {
        net,
        high,
        low,
        outputs: [q, s],
        calls,
        failing,
    }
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

/// Checks that `status` tells a guard or a filter that failed: not enabled,
/// not firable, holding nothing back and held back by nothing, and nothing
/// else told.
fn assert_failed(status: &TransitionStatus, case: &str) {
    assert!(status.enabling_failed, "{case}: {status:?}");
    assert_eq!(
        (
            status.enabled,
            status.enabling_degree,
            status.waiting_for_free_token,
            status.firable
        ),
        (false, 0, false, false),
        "{case}: {status:?}"
    );
    assert!(
        status.priority.is_none() && status.outranked_by.is_none() && status.held_back.is_none(),
        "{case}: {status:?}"
    );
    assert!(
        !status.priority_failed && !status.timing_failed,
        "{case}: {status:?}"
    );
    assert!(
        status.enabled_since.is_none() && status.due.is_none(),
        "{case}: {status:?}"
    );
}

/// Checks that `status` tells a guard or a filter that failed as the
/// enabling degree was counted: enabled with the one firing counted before
/// it, firable with priority 5 as for its binding, and marked.
fn assert_count_stopped(status: &TransitionStatus, case: &str) {
    assert!(status.enabling_failed, "{case}: {status:?}");
    assert_eq!(
        (
            status.enabled,
            status.enabling_degree,
            status.waiting_for_free_token,
            status.firable,
            status.priority,
        ),
        (true, 1, false, true, Some(5.0)),
        "{case}: {status:?}"
    );
    assert!(
        status.outranked_by.is_none() && status.held_back.is_none() && !status.binding_failed,
        "{case}: {status:?}"
    );
}

/// Checks that `status` of `High` tells a failure at `stage`.
fn assert_told(status: &TransitionStatus, stage: Stage, case: &str) {
    if stage == Stage::Degree {
        assert_count_stopped(status, case);
    } else {
        assert_failed(status, case);
    }
}

/// Checks that `status` is of `Low`, firable and held back by nothing.
fn assert_free(status: &TransitionStatus, case: &str) {
    assert!(
        status.firable && status.outranked_by.is_none() && !status.enabling_failed,
        "{case}: held back by nothing that failed, {status:?}"
    );
}

/// Checks that `status` is of `Low`, held back by `High` at 5.
fn assert_held_back_by_high(bench: &Bench, status: &TransitionStatus, case: &str) {
    assert!(status.enabled && !status.firable, "{case}: {status:?}");
    assert_eq!(
        status
            .outranked_by
            .map(|by| (by.transition, by.priority, by.firing)),
        Some((bench.high, 5.0, None)),
        "{case}: {status:?}"
    );
}

/// Checks that `status` is of `Low` as a failure of `High` at `stage`
/// leaves it: held back by `High` where its count stopped, else by nothing.
fn assert_low(bench: &Bench, status: &TransitionStatus, stage: Stage, case: &str) {
    if stage == Stage::Degree {
        assert_held_back_by_high(bench, status, case);
    } else {
        assert_free(status, case);
    }
}

#[test]
fn a_listing_tells_the_failure_at_every_stage() {
    for stage in STAGES {
        for &fails in failing_at(stage) {
            let case = format!("{fails} fails at {stage:?}");
            let bench = bench(fails, stage);
            let statuses = bench.net.transition_statuses();
            assert_told(&statuses[bench.high.index() as usize], stage, &case);
            assert_low(&bench, &statuses[bench.low.index() as usize], stage, &case);
        }
    }
}

#[test]
fn a_status_of_one_tells_the_failure_at_every_stage() {
    for stage in STAGES {
        for &fails in failing_at(stage) {
            let case = format!("{fails} fails at {stage:?}");
            let bench = bench(fails, stage);
            let status = bench.net.transition_status(bench.high).expect("High");
            assert_told(&status, stage, &case);
        }
    }
    // Low asks High, whose bindings fail, which then holds nothing back.
    for &fails in &WHERE {
        let bench = bench(fails, Stage::Search);
        let status = bench.net.transition_status(bench.low).expect("Low");
        assert_free(&status, &format!("{fails} fails, the status of Low"));
    }
}

/// The status of each transition is its entry in the listing, at every
/// stage a guard or a filter fails at: `Low`'s status asks of `High`, whose
/// priority is above its own, what holds `Low` back. Where `High` failed
/// before a binding was found, it holds `Low` back in neither; where the
/// count of its enabling degree met the failure, it is firable with its
/// binding and holds `Low` back in both.
#[test]
fn the_status_of_one_transition_is_its_entry_in_the_listing_whatever_stage_failed() {
    for stage in STAGES {
        for &fails in failing_at(stage) {
            let case = format!("{fails} fails at {stage:?}");
            let listed = bench(fails, stage);
            let statuses = listed.net.transition_statuses();
            assert_told(&statuses[listed.high.index() as usize], stage, &case);
            assert_low(
                &listed,
                &statuses[listed.low.index() as usize],
                stage,
                &case,
            );
            for name in ["High", "Low"] {
                let alone = bench(fails, stage);
                let transition = alone.net.transition_named(name).expect(name);
                assert_eq!(
                    alone.net.transition_status(transition).as_ref(),
                    statuses.get(transition.index() as usize),
                    "{case}, {name}"
                );
            }
        }
    }
}

/// `High`, above `Low`, holds `Low` back with its binding whatever the
/// count of its enabling degree meets, so the status of `Low` asks
/// `High`'s binding and nothing of the second token of `P`.
#[test]
fn the_status_of_a_lower_transition_asks_the_binding_of_one_above_it_and_not_its_enabling_degree() {
    let bench = bench("guard", Stage::Degree);
    let status = bench.net.transition_status(bench.low).expect("Low");
    assert_held_back_by_high(&bench, &status, "the status of Low");
    check(
        "the status of Low",
        &bench.calls.take(),
        "
            inhibitor_filter(9) filter(1) guard(1) filter_over_all(3) -- High's binding
        ",
    );
}

/// What a listing asks of each function, by stage: each is asked once, the
/// one that fails last.
#[test]
#[rustfmt::skip]
fn a_listing_asks_each_function_once_and_stops_at_the_one_that_fails() {
    for (stage, fails, expected) in [
        (Stage::Search, "guard", "
            inhibitor_filter(9) filter(1) guard(1) -- the search for a binding
        "),
        (Stage::Degree, "guard", "
            inhibitor_filter(9) filter(1) guard(1) filter_over_all(3) -- the search for a binding
            filter(2) guard(2) -- the enabling degree; other: the second token of P
        "),
        (Stage::Degree, "filter", "
            inhibitor_filter(9) filter(1) guard(1) filter_over_all(3) -- the search for a binding
            filter(2) -- the enabling degree; other: the second token of P
        "),
        (Stage::HeldBack, "guard", "
            inhibitor_filter(9) filter(1) guard(1) -- what P's minimum holds it back by: the search with no limit
        "),
        (Stage::HeldBack, "filter_over_all", "
            inhibitor_filter(9) filter(1) guard(1) filter_over_all(3) -- what P's minimum holds it back by
        "),
    ] {
        let case = format!("{fails} fails at {stage:?}");
        let bench = bench(fails, stage);
        let statuses = bench.net.transition_statuses();
        assert!(statuses[bench.high.index() as usize].enabling_failed, "{case}");
        check(&case, &bench.calls.take(), expected);
    }
}

#[test]
fn a_transition_whose_functions_answer_says_nothing_failed() {
    for stage in STAGES {
        let bench = bench("nothing", stage);
        let statuses = bench.net.transition_statuses();
        let high = &statuses[bench.high.index() as usize];
        let low = &statuses[bench.low.index() as usize];
        assert!(!high.enabling_failed && !low.enabling_failed, "{stage:?}");
        if stage == Stage::HeldBack {
            assert!(!high.enabled && high.held_back.is_some(), "{high:?}");
            assert!(low.firable, "{low:?}");
        } else {
            assert!(high.firable, "{high:?}");
            assert!(low.outranked_by.is_some(), "{low:?}");
        }
    }
}

#[test]
fn a_fire_a_step_and_a_run_still_fail_with_the_function_s_words() {
    type Act = fn(&mut Net, TransitionId);
    let acts: [(&str, Act); 5] = [
        ("an unnamed fire", |net, _| drop(net.fire(None))),
        ("a fire of High", |net, high| drop(net.fire(high))),
        ("a step", |net, _| drop(net.step())),
        ("a sequential run", |net, _| {
            drop(drivers::run(net, Mode::Sequential, Limits::default()));
        }),
        ("a concurrent run", |net, _| {
            drop(drivers::run(net, Mode::Concurrent, Limits::default()));
        }),
    ];
    for &fails in &WHERE {
        for (act, call) in acts {
            let case = format!("{fails} fails, {act}");
            let mut bench = bench(fails, Stage::Search);
            let statuses = bench.net.transition_statuses();
            assert!(
                statuses[bench.high.index() as usize].enabling_failed,
                "{case}"
            );
            let high = bench.high;
            let words = panicked(|| call(&mut bench.net, high));
            assert_eq!(words, Some(format!("the {fails} fails")), "{case}");
            assert!(bench.nothing_fired(), "{case}");
        }
    }
}

/// Within the piece of work of a listing that met the failure, a choice
/// asks nothing: it fails with the same words where the failure was met as
/// a binding was searched for; where the count of the enabling degree met
/// it, `High` is firable with its binding; and where why a limit holds
/// `High` back met it, which no choice asks, `Low` is. The next piece of work asks
/// again what failed, and no more: what answered before it stands, at
/// whichever stage it failed.
#[test]
#[rustfmt::skip]
fn a_choice_in_the_piece_of_work_of_the_status_asks_nothing_again() {
    for (stage, next) in [
        (Stage::Search, "guard(1) -- the search for a binding, from the answers that stand"),
        (Stage::Degree, "guard(2) -- the enabling degree, afresh; the bindings stand"),
        (Stage::HeldBack, "guard(1) -- what P's minimum holds it back by, afresh"),
    ] {
        let case = format!("the guard fails at {stage:?}");
        let mut bench = bench("guard", stage);
        {
            let _work = bench.net.piece_of_work();
            let statuses = bench.net.transition_statuses();
            assert!(statuses[bench.high.index() as usize].enabling_failed, "{case}");
            bench.calls.take();
            // What the choice offers, read without launching it.
            match stage {
                Stage::Degree => {
                    assert_eq!(bench.net.firable().expect("a choice"), [bench.high], "{case}");
                }
                Stage::HeldBack => {
                    assert_eq!(bench.net.firable().expect("a choice"), [bench.low], "{case}");
                }
                Stage::Search => {
                    let words = panicked(|| bench.net.fire(None));
                    assert_eq!(words, Some("the guard fails".to_owned()), "{case}");
                }
            }
            check(&format!("{case}, the choice"), &bench.calls.take(), "");
        }
        assert!(bench.nothing_fired(), "{case}");
        let statuses = bench.net.transition_statuses();
        assert!(statuses[bench.high.index() as usize].enabling_failed, "{case}");
        check(&format!("{case}, the next listing"), &bench.calls.take(), next);
    }
}

/// After a later stage failed, what the stages before it asked, and what
/// that stage asked before the call that failed, stands: each next piece of
/// work asks the call that failed alone, however often it fails, and once
/// it answers goes on from there; the piece of work after asks nothing. A
/// filter that failed has not said no: its token is asked again, not passed
/// over. By stage and function: what the first piece of work asks, the call
/// asked again, and what the next asks once that call answers, which for
/// the enabling degree reaches the bin the first binding would empty.
#[test]
#[rustfmt::skip]
fn after_a_later_stage_failed_the_next_piece_of_work_asks_again_only_what_failed() {
    for (stage, fails, first, again, after) in [
        (Stage::Degree, "guard", "
            inhibitor_filter(9) filter(1) guard(1) filter_over_all(3) -- the search for a binding
            filter(2) guard(2) -- the enabling degree; other: the second token of P
        ", "
            guard(2) -- the call that failed, its filter's answer standing
        ", "
            guard(2) filter_over_all() -- the degree goes on, to the bin the first binding empties
        "),
        (Stage::Degree, "filter", "
            inhibitor_filter(9) filter(1) guard(1) filter_over_all(3) -- the search for a binding
            filter(2) -- the enabling degree; other: the second token of P
        ", "
            filter(2) -- the call that failed
        ", "
            filter(2) guard(2) filter_over_all() -- the degree goes on, to the bin the first binding empties
        "),
        (Stage::HeldBack, "guard", "
            inhibitor_filter(9) filter(1) guard(1) -- what P's minimum holds it back by: the search with no limit
        ", "
            guard(1) -- the call that failed, the filters' answers standing
        ", "
            guard(1) filter_over_all(3) -- the search with no limit goes on
        "),
    ] {
        let case = format!("{fails} fails at {stage:?}");
        let bench = bench(fails, stage);
        let high = bench.high.index() as usize;
        assert_told(&bench.net.transition_statuses()[high], stage, &case);
        check(&format!("{case}, first"), &bench.calls.take(), first);
        for time in 1..=2 {
            assert_told(&bench.net.transition_statuses()[high], stage, &case);
            check(&format!("{case}, again {time}"), &bench.calls.take(), again);
        }
        bench.failing.store(false, Ordering::SeqCst);
        let answered = bench.net.transition_statuses()[high].clone();
        check(&format!("{case}, once it answers"), &bench.calls.take(), after);
        assert!(!answered.enabling_failed, "{case}: {answered:?}");
        assert_eq!(
            (answered.enabling_degree, answered.held_back.is_some()),
            if stage == Stage::Degree { (2, false) } else { (0, true) },
            "{case}: {answered:?}"
        );
        assert_eq!(bench.net.transition_statuses()[high], answered, "{case}: kept");
        check(&format!("{case}, kept"), &bench.calls.take(), "");
    }
}

/// `High`, of priority 5, takes a box whose `Slot` is full, to put a token
/// there, with a filter that accepts it and a guard that fails; `Low`
/// takes from `R`, holding 7. The search for a launch asks the filter and
/// passes the box over for the room it lacks, so that the guard is asked
/// only by the search that looks at no limit, for why `High` is held back.
/// Hands back the net, `High`, `Low` and the record of the calls.
fn packing() -> (Net, TransitionId, TransitionId, Calls) {
    let calls = Calls::new();
    let mut b = NetBuilder::new();
    b.exposed();
    let slot = b.place::<u32>("Slot");
    b.capacity(slot, 1);
    b.seed(slot, [1]);
    let packed = b.build().expect("a box builds");
    let mut b = NetBuilder::new();
    let boxes = b.place_nested::<Net>("Boxes");
    let r = b.place::<u32>("R");
    b.seed(boxes, [packed]);
    b.seed(r, [7]);
    let held = |of: &Net| {
        let slot = of.place_ref::<u32>("Slot").expect("a slot");
        of.count(slot.id())
    };
    let (filter, guard) = (calls.clone(), calls.clone());
    let mut high = b.transition(
        "High",
        (TakeArc::new(boxes)
            .reaching([Reach::new("Slot").count(1)])
            .filter(Filter::function("wanted", move |packed: &Net| {
                filter.record("filter", held(packed));
                true
            }))
            .named("box"),),
        (),
        |_: Lent<Net>| (),
    );
    high.guard(Guard::function(
        "fits",
        ("box",),
        move |packed: &Net| -> bool {
            guard.record("guard", held(packed));
            panic!("the guard fails")
        },
    ))
    .priority(5.0)
    .inline();
    let high = high.id();
    let low = b
        .transition("Low", (TakeArc::new(r).named("y"),), (), |_: Lent<u32>| ())
        .inline()
        .id();
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    (net, high, low, calls)
}

/// What a listing that asks why first asks: the search for a launch, then
/// the search that says why.
const WHY: &str = "filter(1) guard(1) -- the search, then why the full slot holds High back";
/// What the search for a launch asks alone.
const SEARCH: &str = "filter(1) -- the search for a launch";
/// What a reader that asks why asks again in its own piece of work.
const WHY_AGAIN: &str = "guard(1) -- why, the call that failed alone";

/// Checks that a listing of [`packing`] tells `High` failed and `Low`
/// firable.
fn assert_listed(net: &Net, high: TransitionId, low: TransitionId) {
    let statuses = net.transition_statuses();
    assert_failed(&statuses[high.index() as usize], "High");
    assert_free(&statuses[low.index() as usize], "Low");
}

type Choice = fn(&mut Net);

/// The acts that choose, each firing `Low` of [`packing`].
const CHOICES: [(&str, Choice); 4] = [
    ("an unnamed fire", |net| {
        drop(net.fire(None).expect("a choice").expect("Low"));
    }),
    ("a step", |net| {
        assert_eq!(net.step().expect("a choice").len(), 1);
    }),
    ("a sequential run", |net| {
        drivers::run(net, Mode::Sequential, Limits::default()).expect("the run rests");
    }),
    ("a concurrent run", |net| {
        drivers::run(net, Mode::Concurrent, Limits::default()).expect("the run rests");
    }),
];

/// A choice never asks why a limit holds `High` back: whether it can fire
/// was answered before the guard failed. In the listing's own piece of
/// work each choice fires `Low`, asking nothing, while whoever asks why
/// there again meets the failure, which is not asked again.
#[test]
fn a_choice_in_the_piece_of_work_of_a_listing_is_not_ended_by_a_failure_of_why() {
    for (act, choose) in CHOICES {
        let (mut net, high, low, calls) = packing();
        let _work = net.piece_of_work();
        assert_listed(&net, high, low);
        check(&format!("{act}, the listing"), &calls.take(), WHY);
        let words = panicked(|| net.why_held_back(high));
        assert_eq!(words, Some("the guard fails".to_owned()), "{act}");
        choose(&mut net);
        assert_eq!(net.transition_counts(low).landed, 1, "{act}");
        let words = panicked(|| net.fire(high));
        assert_eq!(words, Some("the guard fails".to_owned()), "{act}");
        check(&format!("{act}, nothing asked again"), &calls.take(), "");
    }
}

/// In one piece of work, a choice before the listing asks the search
/// alone, and the listing after it the guard alone.
#[test]
fn a_listing_in_the_piece_of_work_of_a_choice_asks_why_alone() {
    for (act, choose) in CHOICES {
        let (mut net, high, low, calls) = packing();
        let _work = net.piece_of_work();
        choose(&mut net);
        assert_eq!(net.transition_counts(low).landed, 1, "{act}");
        check(&format!("{act}, the choice"), &calls.take(), SEARCH);
        assert_failed(
            &net.transition_statuses()[high.index() as usize],
            &format!("{act}, the listing"),
        );
        check(&format!("{act}, the listing"), &calls.take(), WHY_AGAIN);
    }
}

/// Each a piece of work of its own, in either order: the choice asks the
/// filter alone, and a listing the guard too.
#[test]
fn a_choice_and_a_listing_in_turn_ask_only_what_each_needs() {
    for (act, choose) in CHOICES {
        let (mut net, high, low, calls) = packing();
        assert_listed(&net, high, low);
        check(&format!("{act}, a listing first"), &calls.take(), WHY);
        choose(&mut net);
        check(&format!("{act}, then the choice"), &calls.take(), "");
        assert_failed(&net.transition_statuses()[high.index() as usize], act);
        check(&format!("{act}, a listing again"), &calls.take(), WHY_AGAIN);

        let (mut net, high, _, calls) = packing();
        choose(&mut net);
        check(&format!("{act}, first"), &calls.take(), SEARCH);
        assert_failed(&net.transition_statuses()[high.index() as usize], act);
        check(&format!("{act}, then a listing"), &calls.take(), WHY_AGAIN);
    }
}

/// A fire of `High` by name asks why it is refused, and so fails with the
/// guard's words, the next as well, asking that call alone; a fire of
/// `Low` by name meets nothing of it.
#[test]
fn a_named_fire_s_refusal_that_says_why_meets_the_failure() {
    let (mut net, high, low, calls) = packing();
    for asked in [WHY, WHY_AGAIN] {
        let words = panicked(|| net.fire(high));
        assert_eq!(words, Some("the guard fails".to_owned()));
        check("a fire of High", &calls.take(), asked);
    }
    net.fire(low).expect("Low is firable").expect("named");
    assert_eq!(net.transition_counts(low).landed, 1);
    check("a fire of Low", &calls.take(), "");
}

#[test]
fn a_net_inside_tells_its_own_failure() {
    let inner = bench("filter", Stage::Search);
    let mut b = NetBuilder::new();
    let units = b.place_nested::<Net>("Units");
    b.seed(units, [inner.net]);
    let outer = b.build().expect("the outer net builds");
    let (token, _) = outer.tokens(units.id()).next().expect("a unit");
    let nets = outer.nested(units.id(), token).expect("a nested place");
    let statuses = nets[0].1.transition_statuses();
    assert_failed(&statuses[inner.high.index() as usize], "the net inside");
    assert_free(&statuses[inner.low.index() as usize], "the net inside");
}
