//! A designer's function that fails, a guard, a filter or a priority
//! function that panics or a priority that is not a finite number, is asked
//! once in a piece of work: what it failed with is kept there, and fails
//! again there without asking, a panic with its words, and the next piece
//! of work asks it again, whether or not its transition declares that it
//! reads external state. A timing is asked as its transition is noted
//! enabled; one that failed at the build, in no piece of work, is asked again
//! by the first. A key function that panics refuses its token as it would land, and
//! is asked again only of a token put again. Each function records its call.

use crate::call_counts;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use petritype::{Clock, Guard, Lent, Net, NetBuilder, NetError, PlaceRef, SelectionFault, TakeArc};

use call_counts::{Calls, FAILS, check, failing, nine};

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

/// What `Work` asks in a reading, one piece of work, and in the reading
/// after it, by what fails and whether it declares that it reads external
/// state.
fn expected(fails: &str, external: bool) -> (&'static str, &'static str) {
    match (fails, external) {
        ("guard", false) => ("filter(1) guard(1)", "guard(1)"),
        ("guard", true) => ("filter(1) guard(1)", "filter(1) guard(1)"),
        ("filter", _) => ("filter(1)", "filter(1)"),
        // The bindings stand, and the priority is asked afresh.
        ("priority" | "nan", false) => ("filter(1) guard(1) priority(1)", "priority(1)"),
        ("priority" | "nan", true) => (
            "filter(1) guard(1) priority(1)",
            "filter(1) guard(1) priority(1)",
        ),
        // Its timing failed first at the build, in no piece of work.
        ("timing", false) => ("priority(1) timing(+0s)", "timing(+0s)"),
        ("timing", true) => (
            "filter(1) guard(1) priority(1) timing(+0s)",
            "filter(1) guard(1) priority(1) timing(+0s)",
        ),
        _ => unreachable!("no bench fails {fails:?}"),
    }
}

/// A reading, one piece of work: the statuses, the status of `Work`, what
/// the net waits for and an unnamed fire, which fails as the function did
/// without asking it again. Then the next reading asks afresh.
#[test]
#[rustfmt::skip]
fn what_a_function_failed_with_stands_for_its_piece_of_work() {
    for fails in FAILS {
        for external in [false, true] {
            let case = format!("{fails} fails, external state declared {external}");
            let calls = Calls::new();
            let mut net = failing(fails, external, &calls);
            let built = calls.take();
            if fails == "timing" {
                check(&format!("{case}, build"), &built, "
                    filter(1) guard(1) timing(+0s) -- noting the timed transition enabled
                ");
            }
            let work = net.transition_named("Work").expect("the bench works");
            let (reading, next) = expected(fails, external);
            let fired = {
                let _work = net.piece_of_work();
                let statuses = net.transition_statuses();
                assert!(!statuses[0].firable, "{case}");
                assert!(!net.transition_status(work).expect("Work").firable, "{case}");
                let _ = panicked(|| net.waiting());
                catch_unwind(AssertUnwindSafe(|| net.fire(None)))
            };
            match (fails, fired) {
                ("nan", Ok(Err(NetError::SelectionFailed(failed)))) => {
                    assert!(matches!(failed.why, SelectionFault::NanPriority { .. }), "{case}");
                }
                ("timing", Ok(Err(NetError::SelectionFailed(failed)))) => {
                    assert!(matches!(failed.why, SelectionFault::TimingFailed { .. }), "{case}");
                }
                (_, Err(payload)) => {
                    assert_eq!(
                        payload.downcast_ref::<String>().map(String::as_str),
                        Some(format!("the {fails} fails").as_str()),
                        "{case}: the fire fails with the words it failed with"
                    );
                }
                (_, other) => panic!("{case}: the fire fails, not {other:?}"),
            }
            check(&format!("{case}, the reading"), &calls.take(), reading);
            let _ = net.transition_statuses();
            check(&format!("{case}, the next reading"), &calls.take(), next);
        }
    }
}

/// A net inside whose guard or priority function panics, met by an
/// unnamed fire of the net around: the fire looks whether the net inside
/// can go and then chooses there, one piece of work, so the function is
/// asked once and its panic reaches the caller with its words. The next
/// fire asks again the call that failed; what answered before it stands.
#[test]
#[rustfmt::skip]
fn a_net_inside_whose_function_panics_is_asked_once_by_each_fire_of_the_net_around() {
    for (fails, first, second) in [
        ("guard", "filter(1) guard(1)", "guard(1)"),
        ("priority", "filter(1) guard(1) priority(1)", "priority(1)"),
    ] {
        let calls = Calls::new();
        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(nine()));
        let yard = b.place_nested::<Net>("Yard");
        b.seed(yard, [failing(fails, false, &calls)]);
        let mut outer = b.build().expect("the yard builds");
        outer.check_kept_answers(false);
        calls.take();
        for (fire, expected) in [("the first fire", first), ("the second fire", second)] {
            let words = panicked(|| outer.fire(None));
            assert_eq!(words, Some(format!("the {fails} fails")), "{fails}, {fire}");
            check(&format!("{fails}, {fire}"), &calls.take(), expected);
        }
    }
}

/// A key function that panics refuses its token as it would land, asked
/// once; the token is not placed, so no reading asks it again.
#[test]
#[rustfmt::skip]
fn a_key_that_panics_is_asked_once_as_its_token_would_land() {
    let calls = Calls::new();
    let mut b = NetBuilder::new();
    let jobs = b.place::<u32>("Jobs");
    b.port(jobs);
    let record = calls.clone();
    b.key(jobs, "number", move |job: &u32| -> i64 {
        record.record("key", format!("Jobs:{job}"));
        panic!("the key fails")
    });
    b.transition("Work", (TakeArc::new(jobs).named("job"),), (), |_: Lent<u32>| ());
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    let refused = net.try_put(jobs, 1);
    assert!(matches!(refused, Err(NetError::KeyRefused { .. })), "{refused:?}");
    check("the put", &calls.take(), "
        key(Jobs:1) -- the token would land
    ");
    let _ = net.transition_statuses();
    assert_eq!(net.count(jobs.id()), 0);
    check("a reading", &calls.take(), "");
}

/// A net whose transition `T` takes `x` from `P`, holding 1 and 2, its
/// guard passing 1 and, while `failing` is set, failing of 2, else passing
/// it; at an auto-concurrency of 2, only its enabling degree asks about 2.
/// Its net does not check what it keeps.
fn failing_at_the_degree(calls: &Calls, failing: &Arc<AtomicBool>) -> Net {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let p = b.place::<u32>("P");
    b.seed(p, [1, 2]);
    let (record, still) = (calls.clone(), Arc::clone(failing));
    b.transition("T", (TakeArc::new(p).named("x"),), (), |_: Lent<u32>| ())
        .guard(Guard::function("fits", ("x",), move |x: &u32| {
            record.record("guard", x);
            assert!(*x == 1 || !still.load(Ordering::SeqCst), "the guard fails");
            true
        }))
        .auto_concurrency(2)
        .inline();
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    net
}

/// A net that carries nets in `Yard`, a port, and the place.
fn a_yard() -> (Net, PlaceRef<Net>) {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let yard = b.place_nested::<Net>("Yard");
    b.port(yard);
    let mut net = b.build().expect("the yard builds");
    net.check_kept_answers(false);
    (net, yard)
}

/// Checks the status of `T`, the guard answering now: its enabling degree
/// asks again about 2, which failed in a piece of work of another tree.
fn assert_asked_again(net: &Net, calls: &Calls, case: &str) {
    let status = net.transition_statuses()[0].clone();
    check(
        case,
        &calls.take(),
        "guard(2) -- the call that failed, in a piece of work of its own",
    );
    assert!(!status.enabling_failed, "{case}: {status:?}");
    assert_eq!(status.enabling_degree, 2, "{case}: {status:?}");
}

/// What a later stage failed with holds for its piece of work in the tree
/// it was asked in alone: a net that comes to go by another tree's clock,
/// put into a net or taken out of one, asks the call that failed again in
/// its first piece of work there, whatever that piece of work is numbered.
/// Each number of pieces of work between the move and the reading is
/// tried.
#[test]
fn a_failure_kept_for_its_piece_of_work_is_asked_again_once_its_net_moves() {
    for between in 0..4 {
        // Failed in a tree of its own, then read in the yard's.
        let (calls, failing) = (Calls::new(), Arc::new(AtomicBool::new(true)));
        let net = failing_at_the_degree(&calls, &failing);
        assert!(net.transition_statuses()[0].enabling_failed);
        calls.take();
        let (mut outer, yard) = a_yard();
        let carried = outer.put(yard, net);
        for _ in 0..between {
            drop(outer.piece_of_work());
        }
        failing.store(false, Ordering::SeqCst);
        let inside = outer.nested(yard.id(), carried).expect("its nets")[0].1;
        assert_asked_again(
            inside,
            &calls,
            &format!("put into the yard, {between} between"),
        );

        // Failed in the yard's tree, after two pieces of work there, then
        // read in a tree of its own.
        let (calls, failing) = (Calls::new(), Arc::new(AtomicBool::new(true)));
        let (mut outer, yard) = a_yard();
        let carried = outer.put(yard, failing_at_the_degree(&calls, &failing));
        for _ in 0..2 {
            drop(outer.piece_of_work());
        }
        let inside = outer.nested(yard.id(), carried).expect("its nets")[0].1;
        assert!(inside.transition_statuses()[0].enabling_failed);
        calls.take();
        let net = outer.take(yard, 1).pop().expect("the net put");
        for _ in 0..between {
            drop(net.piece_of_work());
        }
        failing.store(false, Ordering::SeqCst);
        assert_asked_again(
            &net,
            &calls,
            &format!("taken out of the yard, {between} between"),
        );
    }
}
