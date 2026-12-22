//! A transition whose search finds a lawful first binding is enabled,
//! though its guard, a filter or its binding function panics as its
//! enabling degree is counted: its status tells it enabled and firable as
//! it would be for that binding, its enabling degree the firings counted
//! before the failure, and `enabling_failed`, or `binding_failed` where
//! its binding function failed, beside it, saying the count stopped at a
//! failure. A fire that takes the lawful binding fires it and asks nothing
//! of the tokens it does not take; the next call, which asks of the token
//! the function fails for, fails with its words. Where no lawful binding is
//! found before the failure, the transition is not enabled, with the mark,
//! and a fire fails (`rules/enabling.md` 7). Each designer's function
//! records its call, and every transition function is inline, as in the
//! Python library's twin of this file.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    BindingFunction, Candidates, Counts, Guard, Lent, Net, NetBuilder, PlaceId, ResetArc, TakeArc,
    TransitionId, TransitionStatus,
};

/// The calls of the net's functions, each written `name(arguments)`, in
/// order.
#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<String>>>);

impl Asked {
    fn record(&self, call: String) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(call);
    }

    /// The calls recorded since the last take, written in one line.
    fn take(&self) -> String {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner)).join(" ")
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

/// What fails: `Ship`'s guard, or its binding function.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Fails {
    Guard,
    Binding,
}

const FAILS: [Fails; 2] = [Fails::Guard, Fails::Binding];

impl Fails {
    /// What the listing asks: the first binding, then the count of a
    /// second firing, which fails.
    fn counted(self) -> [&'static str; 2] {
        match self {
            Fails::Guard => ["inspect(1)", "inspect(2)"],
            Fails::Binding => ["load(1, [10, 20])", "load(2, [20])"],
        }
    }

    /// The words of the failure for parcel 2.
    fn words(self) -> &'static str {
        match self {
            Fails::Guard => "parcel 2 cannot be inspected",
            Fails::Binding => "parcel 2 cannot be loaded",
        }
    }
}

/// A closure shaped as `load`: handed the parcel, the candidates of
/// `crates` and the parameter `strict`.
fn load_shape<F>(f: F) -> F
where
    F: for<'a> Fn(&'a u32, Candidates<'a, u32>, &'a bool) -> Option<(Vec<&'a u32>,)>,
{
    f
}

/// The harbour, its transitions and places, and the record of its calls.
struct Harbour {
    net: Net,
    ship: TransitionId,
    idle: TransitionId,
    dock: PlaceId,
    shipped: PlaceId,
    asked: Asked,
    /// Whether the function that fails still does: cleared, it answers.
    failing: Arc<AtomicBool>,
}

impl Harbour {
    /// The parcels in `place`, oldest first.
    fn parcels(&self, place: PlaceId) -> Vec<u32> {
        self.net
            .tokens(place)
            .map(|(token, _)| *self.net.token::<u32>(place, token).expect("a parcel"))
            .collect()
    }

    fn status(&self, transition: TransitionId) -> TransitionStatus {
        self.net
            .transition_status(transition)
            .expect("a transition of the net")
    }

    fn listed(&self, transition: TransitionId) -> TransitionStatus {
        self.net.transition_statuses()[transition.index() as usize].clone()
    }
}

/// `Ship`, of priority 5 and auto-concurrency 2, takes a parcel from
/// `Dock`, holding 1 and 2, where its guard `inspect` lets it; where its
/// binding function fails, it also takes crates from `Crates`, holding 10
/// and 20, which its binding function `load` decides, the oldest
/// candidate, and has no guard. `inspect`, or `load`, panics for parcel
/// `fails_for` while the parameter `strict` holds and `failing` is set, and
/// passes every other. `Idle`, of priority 0, takes from `Bench` and asks
/// no designer's function. The net does not check what it keeps, since the
/// check asks the functions too.
fn harbour(fails: Fails, fails_for: u32) -> Harbour {
    let asked = Asked::default();
    let failing = Arc::new(AtomicBool::new(true));
    let mut b = NetBuilder::new();
    let dock = b.place::<u32>("Dock");
    let crates = b.place::<u32>("Crates");
    let shipped = b.place::<u32>("Shipped");
    let bench = b.place::<u32>("Bench");
    let done = b.place::<u32>("Done");
    b.seed(dock, [1, 2]);
    b.seed(crates, [10, 20]);
    b.seed(bench, [7]);
    b.param("strict", true);
    let (record, still) = (asked.clone(), Arc::clone(&failing));
    let ship = match fails {
        Fails::Guard => {
            let mut ship = b.transition(
                "Ship",
                (TakeArc::new(dock).named("parcel"),),
                (shipped.named("out").passing_on("parcel"),),
                |parcel: Lent<u32>| (parcel.pass_on(),),
            );
            ship.guard(Guard::function(
                "inspect",
                ("parcel", "strict"),
                move |parcel: &u32, strict: &bool| {
                    record.record(format!("inspect({parcel})"));
                    assert!(
                        !(*strict && still.load(Ordering::SeqCst) && *parcel == fails_for),
                        "parcel {parcel} cannot be inspected"
                    );
                    true
                },
            ));
            ship.priority(5.0).auto_concurrency(2).inline().id()
        }
        Fails::Binding => {
            let mut ship = b.transition(
                "Ship",
                (
                    TakeArc::new(dock).named("parcel"),
                    ResetArc::new(crates).named("crates"),
                ),
                (shipped.named("out").passing_on("parcel"),),
                |parcel: Lent<u32>, _: Vec<Lent<u32>>| (parcel.pass_on(),),
            );
            ship.binding_function(BindingFunction::function(
                "load",
                ("parcel", "crates", "strict"),
                ("crates",),
                load_shape(move |parcel, crates, strict| {
                    let listed: Vec<u32> = crates.iter().map(|crate_| **crate_).collect();
                    record.record(format!("load({parcel}, {listed:?})"));
                    assert!(
                        !(*strict && still.load(Ordering::SeqCst) && *parcel == fails_for),
                        "parcel {parcel} cannot be loaded"
                    );
                    Some((crates.iter().copied().take(1).collect(),))
                }),
            ));
            ship.priority(5.0).auto_concurrency(2).inline().id()
        }
    };
    let idle = b
        .transition(
            "Idle",
            (TakeArc::new(bench).named("x"),),
            (done.named("y").passing_on("x"),),
            |x: Lent<u32>| (x.pass_on(),),
        )
        .inline()
        .id();
    let mut net = b.build().expect("the harbour builds");
    net.check_kept_answers(false);
    Harbour {
        net,
        ship,
        idle,
        dock: dock.id(),
        shipped: shipped.id(),
        asked,
        failing,
    }
}

/// Checks that `status` is `Ship`'s with its count stopped at a failure:
/// enabled and firable for parcel 1, one firing counted before the
/// failure, priority 5, and the mark of what failed beside it.
fn assert_counted_to_a_failure(status: &TransitionStatus, fails: Fails, case: &str) {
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
    assert_eq!(
        (status.enabling_failed, status.binding_failed),
        (fails == Fails::Guard, fails == Fails::Binding),
        "{case}: {status:?}"
    );
    assert!(
        status.outranked_by.is_none()
            && status.held_back.is_none()
            && !status.priority_failed
            && !status.timing_failed,
        "{case}: {status:?}"
    );
}

/// Checks that `status` is `Idle`'s, enabled and held back by `Ship` at 5.
fn assert_held_back_by_ship(harbour: &Harbour, status: &TransitionStatus, case: &str) {
    assert!(status.enabled && !status.firable, "{case}: {status:?}");
    assert_eq!(
        status
            .outranked_by
            .map(|by| (by.transition, by.priority, by.firing)),
        Some((harbour.ship, 5.0, None)),
        "{case}: Ship holds lower ones back"
    );
}

#[test]
fn the_status_shows_it_enabled_and_firable_with_the_firings_counted_before_the_failure() {
    for fails in FAILS {
        let case = format!("{fails:?} fails");
        let harbour = harbour(fails, 2);
        let statuses = harbour.net.transition_statuses();
        assert_eq!(harbour.asked.take(), fails.counted().join(" "), "{case}");
        assert_counted_to_a_failure(&statuses[harbour.ship.index() as usize], fails, &case);
        assert_held_back_by_ship(&harbour, &statuses[harbour.idle.index() as usize], &case);
    }
}

/// On a net of its own and on the net listed, in the next piece of work.
/// The status of `Idle` asks `Ship` its binding and priority, which hold
/// `Idle` back, and not its enabling degree, which changes nothing there.
#[test]
fn the_status_of_one_transition_is_its_entry_in_the_listing() {
    for fails in FAILS {
        let case = format!("{fails:?} fails");
        let listed = harbour(fails, 2);
        let statuses = listed.net.transition_statuses();
        for (transition, name) in [(listed.ship, "Ship"), (listed.idle, "Idle")] {
            let index = transition.index() as usize;
            assert_eq!(
                harbour(fails, 2).status(transition),
                statuses[index],
                "{case}, {name} on a net of its own"
            );
            assert_eq!(
                listed.status(transition),
                statuses[index],
                "{case}, {name} on the net listed"
            );
        }
        let alone = harbour(fails, 2);
        assert_eq!(
            alone.status(alone.idle),
            statuses[alone.idle.index() as usize]
        );
        assert_eq!(
            alone.asked.take(),
            fails.counted()[0],
            "{case}: the first binding alone"
        );
    }
}

/// A fire, named or not, in the piece of work of the listing or in the
/// next, takes parcel 1 and asks nothing of parcel 2; the fire after it
/// asks of parcel 2 and fails with the function's words.
#[test]
fn a_fire_takes_the_lawful_binding_and_the_next_call_meets_the_failure() {
    for fails in FAILS {
        for named in [false, true] {
            for within in [true, false] {
                let case = format!(
                    "{fails:?} fails, a {} fire {} the piece of work of the listing",
                    if named { "named" } else { "unnamed" },
                    if within { "in" } else { "after" }
                );
                let mut harbour = harbour(fails, 2);
                let ship = harbour.ship;
                let named = named.then_some(ship);
                {
                    let _work = within.then(|| harbour.net.piece_of_work());
                    let listed = harbour.listed(ship);
                    assert_counted_to_a_failure(&listed, fails, &case);
                    harbour.asked.take();
                    let fired = harbour
                        .net
                        .fire(named)
                        .expect("Ship fires")
                        .expect("Ship is firable");
                    assert_eq!(fired.transition(), ship, "{case}");
                }
                assert_eq!(harbour.asked.take(), "", "{case}: parcel 2 is not asked of");
                assert_eq!(
                    (
                        harbour.parcels(harbour.dock),
                        harbour.parcels(harbour.shipped)
                    ),
                    (vec![2], vec![1]),
                    "{case}"
                );
                let words = panicked(|| harbour.net.fire(named));
                assert_eq!(words.as_deref(), Some(fails.words()), "{case}");
                assert_eq!(
                    harbour.asked.take(),
                    fails.counted()[1],
                    "{case}: the call for parcel 2, the one the fire would take"
                );
                assert_eq!(
                    harbour.net.transition_counts(ship),
                    Counts {
                        reserved: 1,
                        launched: 1,
                        landed: 1,
                        failed: 0
                    },
                    "{case}"
                );
            }
        }
    }
}

/// A step after the listing launches `Ship` with parcel 1, asking nothing,
/// then looks for the next firing its auto-concurrency allows, asks of
/// parcel 2 and fails with its words, what it launched staying in flight
/// until the next call lands it (`rules/firing.md` 22).
#[test]
fn a_step_launches_the_lawful_binding_and_meets_the_failure_at_the_next_firing() {
    for fails in FAILS {
        let case = format!("{fails:?} fails");
        let mut harbour = harbour(fails, 2);
        let _ = harbour.net.transition_statuses();
        harbour.asked.take();
        let words = panicked(|| harbour.net.step());
        assert_eq!(words.as_deref(), Some(fails.words()), "{case}");
        assert_eq!(harbour.asked.take(), fails.counted()[1], "{case}");
        assert_eq!(harbour.net.in_flight(), [harbour.ship], "{case}");
        assert_eq!(harbour.parcels(harbour.dock), [2], "{case}");
        harbour.net.catch_up();
        assert_eq!(
            (
                harbour.parcels(harbour.dock),
                harbour.parcels(harbour.shipped)
            ),
            (vec![2], vec![1]),
            "{case}"
        );
        assert_eq!(
            harbour.net.transition_counts(harbour.ship),
            Counts {
                reserved: 1,
                launched: 1,
                landed: 1,
                failed: 0
            },
            "{case}"
        );
    }
}

/// A run after the listing fires `Ship` with parcel 1 and ends with the
/// function's words as it meets the failure: one at a time in the round
/// after, which asks of parcel 2 for its first binding; concurrently in
/// the same round, whose step looks for a second firing. Either way parcel
/// 1 has landed and nothing else fired.
#[test]
fn a_run_fires_the_lawful_binding_and_ends_with_the_failure() {
    for fails in FAILS {
        for mode in [Mode::Sequential, Mode::Concurrent] {
            let case = format!("{fails:?} fails, {mode:?}");
            let mut harbour = harbour(fails, 2);
            let _ = harbour.net.transition_statuses();
            harbour.asked.take();
            let words = panicked(|| drivers::run(&mut harbour.net, mode, Limits::default()));
            assert_eq!(words.as_deref(), Some(fails.words()), "{case}");
            assert_eq!(harbour.asked.take(), fails.counted()[1], "{case}");
            assert_eq!(
                (
                    harbour.parcels(harbour.dock),
                    harbour.parcels(harbour.shipped)
                ),
                (vec![2], vec![1]),
                "{case}"
            );
            assert_eq!(
                (
                    harbour.net.transition_counts(harbour.ship),
                    harbour.net.transition_counts(harbour.idle)
                ),
                (
                    Counts {
                        reserved: 1,
                        launched: 1,
                        landed: 1,
                        failed: 0
                    },
                    Counts::default()
                ),
                "{case}"
            );
        }
    }
}

#[test]
fn with_no_lawful_binding_before_the_failure_it_is_not_enabled_and_a_fire_fails() {
    for fails in FAILS {
        let case = format!("{fails:?} fails for parcel 1");
        let mut harbour = harbour(fails, 1);
        let statuses = harbour.net.transition_statuses();
        let ship = &statuses[harbour.ship.index() as usize];
        assert_eq!(
            (
                ship.enabled,
                ship.enabling_degree,
                ship.firable,
                ship.priority,
                ship.enabling_failed,
                ship.binding_failed
            ),
            (
                false,
                0,
                false,
                None,
                fails == Fails::Guard,
                fails == Fails::Binding
            ),
            "{case}: {ship:?}"
        );
        let idle = &statuses[harbour.idle.index() as usize];
        assert!(
            idle.firable && idle.outranked_by.is_none(),
            "{case}: {idle:?}"
        );
        assert_eq!(harbour.asked.take(), fails.counted()[0], "{case}");
        let words = panicked(|| harbour.net.fire(None)).expect("the fire fails");
        assert!(words.starts_with("parcel 1 cannot be"), "{case}: {words}");
        assert_eq!(
            (
                harbour.net.transition_counts(harbour.ship),
                harbour.net.transition_counts(harbour.idle)
            ),
            (Counts::default(), Counts::default()),
            "{case}"
        );
    }
}

/// A net that checks what it keeps passes over a count that stopped at a
/// failure, which a count afresh would stop at too, and finds the degree
/// counted again from the answers that stood, once the call that failed
/// answers, the one a count afresh gives: each reading below would panic
/// were it otherwise.
#[test]
fn the_check_of_what_a_net_keeps_agrees_with_a_count_made_again_from_what_stood() {
    for fails in FAILS {
        let case = format!("{fails:?} fails");
        let mut harbour = harbour(fails, 2);
        harbour.net.check_kept_answers(true);
        assert_counted_to_a_failure(&harbour.listed(harbour.ship), fails, &case);
        assert_counted_to_a_failure(&harbour.status(harbour.ship), fails, &case);
        harbour.failing.store(false, Ordering::SeqCst);
        let ship = harbour.listed(harbour.ship);
        assert_eq!(
            (ship.enabled, ship.enabling_degree, ship.firable),
            (true, 2, true),
            "{case}: {ship:?}"
        );
        assert!(
            !ship.enabling_failed && !ship.binding_failed,
            "{case}: {ship:?}"
        );
        assert_eq!(harbour.status(harbour.ship), ship, "{case}");
    }
}
