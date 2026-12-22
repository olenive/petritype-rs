//! A designer's function that fails, a guard, a filter or a priority
//! function that panics or a priority that is not a finite number, is asked
//! once in a piece of work: what it failed with is kept there, and fails
//! again there without asking, a panic with its words, and the next piece
//! of work asks it again, whether or not its transition declares that it
//! reads external state. A timing that fails is asked as its transition is
//! noted enabled, and a key function that panics refuses its token as it
//! would land; neither is asked again until a change reaches it. Each
//! function records its call.

#[path = "support/call_counts.rs"]
mod call_counts;

use std::panic::{AssertUnwindSafe, catch_unwind};

use petritype::{Clock, Lent, Net, NetBuilder, NetError, SelectionFault, TakeArc};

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
        // Its timing was asked as it was noted enabled, at the build.
        ("timing", false) => ("priority(1)", ""),
        ("timing", true) => (
            "filter(1) guard(1) priority(1)",
            "filter(1) guard(1) priority(1)",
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
    assert!(matches!(refused, Err(NetError::KeyRefused(_))), "{refused:?}");
    check("the put", &calls.take(), "
        key(Jobs:1) -- the token would land
    ");
    let _ = net.transition_statuses();
    assert_eq!(net.count(jobs.id()), 0);
    check("a reading", &calls.take(), "");
}
