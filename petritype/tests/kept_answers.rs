//! What a net keeps between calls: each transition's answer is worked out
//! when first needed and again only once a change that can reach it marks
//! it. Every test counts calls of a designer's function; none depends on
//! timing.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, Limits, Mode, RunSignal};
use petritype::{
    Clock, ExternalState, Guard, Launch, Lent, ManualTime, Nested, Net, NetBuilder, PlaceRef,
    Priority, ReadArc, TakeArc, TokenId, TransitionId,
};

use crate::support;
use support::Waiting;
use support::gate::{Gate, PATIENCE, Returns};

/// A counter a guard bumps each time it is asked.
fn counter() -> (Arc<AtomicUsize>, Arc<AtomicUsize>) {
    let count = Arc::new(AtomicUsize::new(0));
    (Arc::clone(&count), count)
}

/// 2027-01-15T08:00:00Z, where the `ManualTime` of a test of a recheck
/// starts.
fn start() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

fn asked(count: &AtomicUsize) -> usize {
    count.swap(0, Ordering::SeqCst)
}

/// The text a panic carried.
fn message(payload: Box<dyn std::any::Any + Send>) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| {
            payload
                .downcast_ref::<&str>()
                .map(|text| (*text).to_owned())
        })
        .unwrap_or_default()
}

/// The check finds a guard that reads what the net does not hold: the
/// answer it kept no longer holds once the outside thing changed.
#[test]
fn the_check_finds_a_guard_that_reads_outside_the_net() {
    let open = Arc::new(AtomicBool::new(true));
    let seen = Arc::clone(&open);
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    b.seed(a, [1]);
    let door = b
        .transition("Door", (ReadArc::new(a).named("a"),), (), |_: &u32| ())
        .guard(Guard::function("open", ("a",), move |_: &u32| {
            seen.load(Ordering::SeqCst)
        }))
        .id();
    let mut net = b.build().unwrap();
    net.check_kept_answers(true);
    assert_eq!(net.enabled(), [door]);
    open.store(false, Ordering::SeqCst);
    let caught = catch_unwind(AssertUnwindSafe(|| net.enabled()))
        .expect_err("the check finds the kept answer stale");
    let message = message(caught);
    assert!(message.contains("\"Door\""), "{message}");
    assert!(message.contains(&format!("{:?}", net.id())), "{message}");
    assert!(message.contains("launch binding"), "{message}");
}

/// Asked twice with no change between, a net asks its guard once.
#[test]
fn a_reading_asked_twice_asks_the_guard_once() {
    let (count, seen) = counter();
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let out = b.place::<u32>("Out");
    b.seed(a, [1]);
    b.transition(
        "T",
        (TakeArc::new(a).named("a"),),
        (out.named("out").passing_on("a"),),
        |n: Lent<u32>| (n.pass_on(),),
    )
    .guard(Guard::function("any", ("a",), move |_: &u32| {
        seen.fetch_add(1, Ordering::SeqCst);
        true
    }));
    let mut net = b.build().unwrap();
    // Counted, so not checked: the check asks every function again.
    net.check_kept_answers(false);
    let first = net.enabled();
    assert!(asked(&count) > 0);
    assert_eq!(net.enabled(), first);
    assert_eq!(net.transition_statuses(), net.transition_statuses());
    assert_eq!(asked(&count), 0, "nothing changed, nothing is asked");
}

/// One counter per transition, each bumped by that transition's guard.
fn counters(n: usize) -> Vec<Arc<AtomicUsize>> {
    (0..n).map(|_| Arc::new(AtomicUsize::new(0))).collect()
}

/// How often each counter was bumped since the last look, emptied.
fn each_asked(counts: &[Arc<AtomicUsize>]) -> Vec<usize> {
    counts.iter().map(|count| asked(count)).collect()
}

/// `n` independent transitions, `T0` to `Tn-1`, each taking from a place of
/// its own, `P0` to `Pn-1`, with a guard that counts how often it is asked;
/// every place starts with one token. Not checked: the check asks every
/// function again.
fn independent(n: usize) -> (Net, Vec<PlaceRef<u32>>, Vec<Arc<AtomicUsize>>) {
    let counts = counters(n);
    let mut b = NetBuilder::new();
    let out = b.place::<u32>("Out");
    let mut places = Vec::new();
    for (index, count) in counts.iter().enumerate() {
        let place = b.place::<u32>(&format!("P{index}"));
        b.port(place);
        b.seed(place, [1]);
        let count = Arc::clone(count);
        b.transition(
            format!("T{index}"),
            (TakeArc::new(place).named("in"),),
            (out.named("out").passing_on("in"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .guard(Guard::function("counted", ("in",), move |_: &u32| {
            count.fetch_add(1, Ordering::SeqCst);
            true
        }));
        places.push(place);
    }
    let mut net = b.build().unwrap();
    net.check_kept_answers(false);
    (net, places, counts)
}

/// In a net of a hundred independent transitions, a token arriving in one
/// place asks only the transition on that place, once.
#[test]
fn one_token_arriving_asks_only_the_transitions_on_its_place() {
    let (mut net, places, counts) = independent(100);
    assert_eq!(net.enabled().len(), 100);
    assert_eq!(
        each_asked(&counts),
        vec![1; 100],
        "each asked once at first"
    );
    net.put(places[7], 2);
    assert_eq!(net.enabled().len(), 100);
    let mut only = vec![0; 100];
    only[7] = 1;
    assert_eq!(each_asked(&counts), only);
}

/// A change of a place reaches a transition that only produces into it
/// where the place has a capacity, whose room is part of the answer; and
/// nowhere else, so that a net without limits is asked no more than
/// before.
#[test]
fn a_place_reaches_what_produces_into_it_only_where_it_has_a_capacity() {
    for capacity in [None, Some(5)] {
        let (count, seen) = counter();
        let mut b = NetBuilder::new();
        b.exposed();
        let source = b.place::<u32>("Source");
        let shelf = b.place::<u32>("Shelf");
        if let Some(capacity) = capacity {
            b.capacity(shelf, capacity);
        }
        b.seed(source, [1]);
        b.transition(
            "Fill",
            (TakeArc::new(source).named("in"),),
            (shelf.named("out").passing_on("in"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .guard(counted(&seen, true));
        let mut net = b.build().unwrap();
        net.check_kept_answers(false);
        assert_eq!(net.enabled().len(), 1);
        assert_eq!(asked(&count), 1, "asked once at first");
        net.put(shelf, 2);
        assert_eq!(net.enabled().len(), 1);
        assert_eq!(
            asked(&count),
            usize::from(capacity.is_some()),
            "a token into the shelf, with capacity {capacity:?}"
        );
    }
}

/// Choices and readings asked again with no change between ask nothing.
#[test]
fn choices_and_readings_with_no_change_ask_nothing() {
    let (count, seen) = counter();
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let out = b.place::<u32>("Out");
    b.seed(a, [1]);
    let shut = b
        .transition(
            "Shut",
            (TakeArc::new(a).named("a"),),
            (out.named("out").passing_on("a"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .guard(Guard::function("never", ("a",), move |_: &u32| {
            seen.fetch_add(1, Ordering::SeqCst);
            false
        }))
        .id();
    let mut net = b.build().unwrap();
    net.check_kept_answers(false);
    let ask_everything = |net: &mut Net| {
        assert!(net.fire(None).unwrap().is_none());
        assert!(net.step().unwrap().is_empty());
        assert!(net.enabled().is_empty());
        assert!(net.firable().unwrap().is_empty());
        assert_eq!(net.transition_statuses()[0].priority, None);
        let status = net.transition_status(shut).unwrap();
        assert_eq!(status.enabling_degree, 0);
        assert!(!status.waiting_for_free_token);
        assert_eq!(net.waiting(), None);
        assert!(net.fire(shut).is_err());
    };
    ask_everything(&mut net);
    assert!(asked(&count) > 0);
    ask_everything(&mut net);
    assert_eq!(asked(&count), 0, "nothing changed, nothing is asked");
}

/// A parameter set asks only the transitions whose guard names it; a
/// switch, only its own transition.
#[test]
fn a_parameter_set_and_a_switch_ask_only_what_they_reach() {
    let counts = counters(3);
    let mut b = NetBuilder::new();
    let out = b.place::<u32>("Out");
    b.param("x", 1_u32);
    b.param("y", 1_u32);
    let mut ids = Vec::new();
    for (index, (name, param)) in [("X", "x"), ("Y", "y"), ("Z", "x")].into_iter().enumerate() {
        let place = b.place::<u32>(&format!("{name}In"));
        b.seed(place, [1]);
        let count = Arc::clone(&counts[index]);
        let guard = move |_: &u32, value: &u32| {
            count.fetch_add(1, Ordering::SeqCst);
            *value > 0
        };
        ids.push(
            b.transition(
                name,
                (TakeArc::new(place).named("in"),),
                (out.named("out").passing_on("in"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .guard(Guard::function(
                format!("positive_{index}"),
                ("in", param),
                guard,
            ))
            .id(),
        );
    }
    let mut net = b.build().unwrap();
    net.check_kept_answers(false);
    assert_eq!(net.enabled().len(), 3);
    each_asked(&counts);

    net.set_param("y", 2_u32).unwrap();
    assert_eq!(net.enabled().len(), 3);
    assert_eq!(each_asked(&counts), [0, 1, 0], "only Y names y");

    net.set_param("x", 0_u32).unwrap();
    assert_eq!(net.enabled(), [ids[1]]);
    // Refused, each is asked once: nothing is in use, so no search counts
    // the tokens in use after the search for a launch.
    assert_eq!(each_asked(&counts), [1, 0, 1], "X and Z name x");

    net.switch_off(ids[1]).unwrap();
    assert!(net.enabled().is_empty());
    net.switch_on(ids[1]).unwrap();
    assert_eq!(net.enabled(), [ids[1]]);
    assert_eq!(each_asked(&counts), [0, 1, 0], "the switch reaches Y alone");
}

/// `First` moves a token from `A` to `B`, where `Second` waits for it;
/// `Apart` has a place of its own. A launch of `First` asks `First` again,
/// its landing asks `First` and `Second`, and neither asks `Apart`.
#[test]
fn a_launch_and_a_landing_ask_only_the_transitions_on_their_places() {
    let counts = counters(3);
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let mid = b.place::<u32>("B");
    let alone = b.place::<u32>("Alone");
    let out = b.place::<u32>("Out");
    b.seed(a, [1]);
    b.seed(alone, [1]);
    let gate = Gate::new();
    let held = gate.clone();
    let mut ids = Vec::new();
    for (index, (name, from, to)) in [
        ("First", a, mid),
        ("Second", mid, out),
        ("Apart", alone, out),
    ]
    .into_iter()
    .enumerate()
    {
        let count = Arc::clone(&counts[index]);
        let held = held.clone();
        ids.push(
            b.transition(
                name,
                (TakeArc::new(from).named("in"),),
                (to.named("out").passing_on("in"),),
                move |n: Lent<u32>| {
                    held.pass();
                    (n.pass_on(),)
                },
            )
            .guard(Guard::function("counted", ("in",), move |_: &u32| {
                count.fetch_add(1, Ordering::SeqCst);
                true
            }))
            .id(),
        );
    }
    let mut net = b.build().unwrap();
    net.check_kept_answers(false);
    let returns = Returns::of(&mut net);
    assert_eq!(net.enabled(), [ids[0], ids[2]]);
    each_asked(&counts);

    net.fire(ids[0]).unwrap();
    assert_eq!(
        each_asked(&counts),
        [0, 0, 0],
        "the launch took the kept binding"
    );
    assert_eq!(net.enabled(), [ids[2]]);
    assert_eq!(each_asked(&counts), [0, 0, 0], "A is empty: nothing to ask");

    gate.open();
    returns.next();
    net.catch_up().unwrap();
    assert_eq!(net.enabled(), [ids[1], ids[2]]);
    assert_eq!(each_asked(&counts), [0, 1, 0], "the landing reaches B");
}

/// `Reader` reads the token in `S` for as long as its transition function
/// is held; `Taker` would take it. The launch and the landing each ask
/// `Taker` again, and nothing between does.
#[test]
fn a_token_read_by_a_firing_asks_its_place_at_the_launch_and_the_landing() {
    let (count, seen) = counter();
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let s = b.place::<u32>("S");
    let out = b.place::<u32>("Out");
    b.seed(s, [1]);
    let reader = b
        .transition(
            "Reader",
            (ReadArc::new(s).named("s"),),
            (),
            move |_: &u32| {
                held.pass();
            },
        )
        .id();
    let taker = b
        .transition(
            "Taker",
            (TakeArc::new(s).named("s"),),
            (out.named("out").passing_on("s"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .guard(Guard::function("counted", ("s",), move |_: &u32| {
            seen.fetch_add(1, Ordering::SeqCst);
            true
        }))
        .id();
    let mut net = b.build().unwrap();
    net.check_kept_answers(false);
    let returns = Returns::of(&mut net);
    assert_eq!(net.transition_status(taker).unwrap().enabling_degree, 1);
    asked(&count);

    net.fire(reader).unwrap();
    assert_eq!(
        net.transition_status(taker).unwrap().enabling_degree,
        0,
        "the token is read"
    );
    assert!(asked(&count) > 0, "the launch reaches S");
    for _ in 0..3 {
        assert!(net.transition_status(taker).unwrap().waiting_for_free_token);
        assert!(net.firable().unwrap().contains(&taker));
    }
    assert_eq!(asked(&count), 0, "nothing between asks again");

    gate.open();
    returns.next();
    net.catch_up().unwrap();
    assert_eq!(
        net.transition_status(taker).unwrap().enabling_degree,
        1,
        "free again"
    );
    assert!(asked(&count) > 0, "the landing reaches S");
}

/// A guard that panics, and a priority that is not a number, are asked
/// again at the next need and fail again: nothing of theirs is kept.
#[test]
fn a_function_that_fails_is_asked_again_and_fails_again() {
    let (panics, seen) = counter();
    let (nans, priced) = counter();
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let c = b.place::<u32>("C");
    let out = b.place::<u32>("Out");
    b.seed(a, [1]);
    b.seed(c, [1]);
    b.transition(
        "Panics",
        (TakeArc::new(a).named("a"),),
        (out.named("out").passing_on("a"),),
        |n: Lent<u32>| (n.pass_on(),),
    )
    .guard(Guard::function("panics", ("a",), move |_: &u32| -> bool {
        seen.fetch_add(1, Ordering::SeqCst);
        panic!("a guard that panics")
    }));
    b.transition(
        "NotANumber",
        (TakeArc::new(c).named("c"),),
        (out.named("out").passing_on("c"),),
        |n: Lent<u32>| (n.pass_on(),),
    )
    .priority(Priority::function("nan", ("c",), move |_: &u32| {
        priced.fetch_add(1, Ordering::SeqCst);
        f64::NAN
    }));
    let mut net = b.build().unwrap();
    net.check_kept_answers(false);
    for _ in 0..2 {
        assert!(catch_unwind(AssertUnwindSafe(|| net.enabled())).is_err());
        assert_eq!(asked(&panics), 1, "the guard is asked again");
    }
    let not_a_number: TransitionId = net.transition_named("NotANumber").unwrap();
    for _ in 0..2 {
        assert!(net.priority_of(not_a_number).is_err());
        assert_eq!(asked(&nans), 1, "the priority is asked again");
    }
}

/// A function the engine abandoned keeps the tokens its firing held in use
/// until the net notices it returned, at its next call that changes it: not
/// as its thread lets go of them.
#[test]
fn an_abandoned_function_frees_its_tokens_when_the_net_notices_it() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let out = b.place::<u32>("Out");
    b.seed(a, [1]);
    let slow = b
        .transition(
            "Slow",
            (TakeArc::new(a).named("in"),),
            (out.named("out").passing_on("in"),),
            move |n: Lent<u32>| {
                held.pass();
                (n.pass_on(),)
            },
        )
        .real_time_limit(Duration::from_millis(30))
        .id();
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    assert!(net.fire_and_wait(slow).is_err(), "out of time");
    assert_eq!(
        net.transition_status(slow).unwrap().enabling_degree,
        0,
        "its token is back, in use"
    );

    gate.open();
    returns.next();
    assert_eq!(net.abandoned().len(), 1, "not noticed yet");
    let status = net.transition_status(slow).unwrap();
    assert_eq!(status.enabling_degree, 0, "in use until the net notices");
    assert!(status.waiting_for_free_token);

    net.catch_up().unwrap();
    assert!(net.abandoned().is_empty());
    assert_eq!(
        net.transition_status(slow).unwrap().enabling_degree,
        1,
        "free once noticed"
    );
}

/// A marking loaded marks every answer: a place it empties leaves no
/// transition enabled on a kept answer.
#[cfg(feature = "serde")]
#[test]
fn a_marking_loaded_marks_everything() {
    let (count, seen) = counter();
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let out = b.place::<u32>("Out");
    b.serializable(a);
    b.serializable(out);
    b.port(a);
    b.seed(a, [1]);
    let t = b
        .transition(
            "T",
            (TakeArc::new(a).named("a"),),
            (out.named("out").passing_on("a"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .guard(Guard::function("counted", ("a",), move |_: &u32| {
            seen.fetch_add(1, Ordering::SeqCst);
            true
        }))
        .id();
    let mut net = b.build().unwrap();
    net.check_kept_answers(false);
    assert_eq!(net.enabled(), [t]);
    net.import_marking(&petritype::Marking::new()).unwrap();
    assert!(net.enabled().is_empty(), "A was emptied");
    net.import_marking(&net.export_marking().unwrap()).unwrap();
    asked(&count);
    net.put(a, 2);
    assert_eq!(net.enabled(), [t]);
    assert_eq!(asked(&count), 1);
}

/// A duplicate, like a net just built or restored, starts with every answer
/// marked, whatever the original kept, and keeps its own from then on.
#[cfg(feature = "serde")]
#[test]
fn a_duplicate_starts_with_everything_marked() {
    let (count, seen) = counter();
    let mut templates = petritype::Templates::new();
    templates.register("Counted", move |_: &petritype::Params| {
        let seen = Arc::clone(&seen);
        let mut b = NetBuilder::new();
        let a = b.place::<u32>("A");
        let out = b.place::<u32>("Out");
        b.serializable(a);
        b.serializable(out);
        b.seed(a, [1]);
        b.transition(
            "T",
            (TakeArc::new(a).named("a"),),
            (out.named("out").passing_on("a"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .guard(Guard::function("counted", ("a",), move |_: &u32| {
            seen.fetch_add(1, Ordering::SeqCst);
            true
        }));
        b.build()
    });
    let mut net = templates
        .build("Counted", &petritype::Params::new())
        .unwrap();
    net.check_kept_answers(false);
    assert_eq!(net.enabled().len(), 1);
    assert_eq!(asked(&count), 1);
    let mut copy = net.duplicate().unwrap();
    copy.check_kept_answers(false);
    assert_eq!(copy.enabled().len(), 1);
    assert_eq!(asked(&count), 1, "the copy works its answer out afresh");
    assert_eq!(copy.enabled().len(), 1);
    assert_eq!(net.enabled().len(), 1);
    assert_eq!(asked(&count), 0, "each keeps its own");
    let mut restored = templates.restore(net.to_json().unwrap()).unwrap();
    restored.check_kept_answers(false);
    assert_eq!(restored.enabled().len(), 1);
    assert_eq!(asked(&count), 1, "a restored net works it out afresh");
}

// ----- nets inside a net ---------------------------------------------------------

/// A guard on the arc `in`, of a `u32`, that bumps `count` each time it is
/// asked and answers `answer`.
fn counted(count: &Arc<AtomicUsize>, answer: bool) -> Guard {
    let count = Arc::clone(count);
    Guard::function("counted", ("in",), move |_: &u32| {
        count.fetch_add(1, Ordering::SeqCst);
        answer
    })
}

/// A token that carries one net and counts how often a call enters it: a
/// deep step, a run's pass and a scope reach a net to change it through
/// `nets_mut`. Listing or reading its net, through `nets`, is not counted.
#[derive(Debug)]
struct Carrier {
    net: Net,
    entered: Arc<AtomicUsize>,
}

impl Nested for Carrier {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("net", &self.net)]
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        self.entered.fetch_add(1, Ordering::SeqCst);
        vec![("net", &mut self.net)]
    }
}

/// The positions of the counters bumped since the last look, emptied: the
/// nets entered, for counters of entries.
fn bumped(counts: &[Arc<AtomicUsize>]) -> Vec<usize> {
    each_asked(counts)
        .into_iter()
        .enumerate()
        .filter(|&(_, times)| times > 0)
        .map(|(at, _)| at)
        .collect()
}

/// A change in the net around asks nothing of a net inside it that did not
/// change, and does not enter it. The carried net's `Shut` holds a token
/// its guard says no to; the net around moves tokens of its own from `Own`
/// to `Done`.
#[test]
fn a_change_around_asks_nothing_of_a_net_inside_nor_enters_it() {
    let (shut, _) = counter();
    let mut b = NetBuilder::new();
    let held = b.place::<u32>("Held");
    let out = b.place::<u32>("Out");
    b.seed(held, [1]);
    b.transition(
        "Shut",
        (TakeArc::new(held).named("in"),),
        (out.named("out").passing_on("in"),),
        |n: Lent<u32>| (n.pass_on(),),
    )
    .guard(counted(&shut, false));
    let mut inner = b.build().unwrap();
    inner.check_kept_answers(false);

    let (entered, _) = counter();
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Carrier>("Yard");
    let own = b.place::<u32>("Own");
    let done = b.place::<u32>("Done");
    b.port(own);
    b.seed(
        yard,
        [Carrier {
            net: inner,
            entered: Arc::clone(&entered),
        }],
    );
    let moves = b
        .transition(
            "Move",
            (TakeArc::new(own).named("in"),),
            (done.named("out").passing_on("in"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inline()
        .id();
    let mut net = b.build().unwrap();
    net.check_kept_answers(false);
    assert!(net.is_quiescent_deep());
    assert!(asked(&shut) > 0, "worked out once");
    asked(&entered);

    net.put(own, 1);
    let fired = net.fire(None).unwrap().expect("Move fires");
    assert_eq!((fired.transition(), fired.path()), (moves, &[][..]));
    assert!(net.step().unwrap().is_empty());
    net.put(own, 2);
    assert_eq!(net.step().unwrap().len(), 1);
    assert_eq!(net.count(done.id()), 2);
    assert!(net.enabled().is_empty());
    assert!(net.firable().unwrap().is_empty());
    assert!(net.is_quiescent_deep());
    assert_eq!(net.waiting(), None);
    assert!(net.fire(None).unwrap().is_none());
    assert_eq!(
        (asked(&shut), asked(&entered)),
        (0, 0),
        "the net inside, which did not change, is neither asked nor entered"
    );
}

/// Through a window, both ways. A token the net around puts into its
/// window on the subnet's port `A` asks the subnet's transition on `A` and
/// the net around's on that window, and neither transition on `B`; a token
/// the subnet takes in at `B`, through a scope, asks those on `B` alone.
#[test]
fn a_token_through_a_port_asks_only_the_transitions_on_that_port() {
    // The subnet's `InA` and `InB`, then the net around's `OnA` and `OnB`.
    let counts = counters(4);
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let port_b = b.place::<u32>("B");
    let out = b.place::<u32>("Out");
    b.port(a);
    b.port(port_b);
    for (index, (name, place)) in [("InA", a), ("InB", port_b)].into_iter().enumerate() {
        b.transition(
            name,
            (TakeArc::new(place).named("in"),),
            (out.named("out").passing_on("in"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .guard(counted(&counts[index], true));
    }
    let level = b.build().unwrap();

    let mut b = NetBuilder::new();
    b.exposed();
    let sub = b.subnet_place("Level", level);
    let window_a = b.port_of::<u32>(sub, "A");
    let window_b = b.port_of::<u32>(sub, "B");
    let done = b.place::<u32>("Done");
    for (index, (name, place)) in [("OnA", window_a), ("OnB", window_b)]
        .into_iter()
        .enumerate()
    {
        b.transition(
            name,
            (TakeArc::new(place).named("in"),),
            (done.named("out").passing_on("in"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .guard(counted(&counts[2 + index], true));
    }
    let mut net = b.build().unwrap();
    net.check_kept_answers(false);
    net.subnet_scope(sub.id(), |level| level.check_kept_answers(false))
        .unwrap();
    let readings = |net: &Net| {
        assert_eq!(net.enabled().len(), 2);
        assert_eq!(net.firable().unwrap().len(), 2);
        assert_eq!(net.transition_statuses().len(), 2);
        assert!(!net.is_quiescent_deep());
        let level = net.subnet(sub.id()).expect("a subnet");
        assert_eq!(level.enabled().len(), 2);
        assert_eq!(level.transition_statuses().len(), 2);
    };
    net.put(window_a, 1);
    net.put(window_b, 1);
    readings(&net);
    each_asked(&counts);

    net.put(window_a, 2);
    readings(&net);
    readings(&net);
    assert_eq!(each_asked(&counts), [1, 0, 1, 0], "A, on both sides, once");

    net.subnet_scope(sub.id(), |level| level.put(port_b, 2))
        .unwrap();
    readings(&net);
    readings(&net);
    assert_eq!(each_asked(&counts), [0, 1, 0, 1], "B, on both sides, once");
}

/// A net that carries `inner` in `name` and reads it with `On`, whose guard
/// bumps `on`, beside `Apart`, which takes from a place of its own, `Own`,
/// with a guard that bumps `apart`. Both guards say yes. Exposed, so that
/// the program reaches the net it carries; not checked, since it is
/// counted.
fn carrying(
    name: &str,
    inner: Net,
    on: &Arc<AtomicUsize>,
    apart: &Arc<AtomicUsize>,
) -> (Net, PlaceRef<Net>) {
    let mut b = NetBuilder::new();
    b.exposed();
    let held = b.place_nested::<Net>(name);
    let own = b.place::<u32>("Own");
    let out = b.place::<u32>("Out");
    b.seed(held, [inner]);
    b.seed(own, [1]);
    let seen = Arc::clone(on);
    b.transition("On", (ReadArc::new(held).named("held"),), (), |_: &Net| ())
        .guard(Guard::function("reads", ("held",), move |_: &Net| {
            seen.fetch_add(1, Ordering::SeqCst);
            true
        }));
    b.transition(
        "Apart",
        (TakeArc::new(own).named("in"),),
        (out.named("out").passing_on("in"),),
        |n: Lent<u32>| (n.pass_on(),),
    )
    .guard(counted(apart, true));
    let mut net = b.build().unwrap();
    net.check_kept_answers(false);
    (net, held)
}

/// Two levels down: the outer net carries `Middle` in `Ms`, and `Middle`
/// carries `Low` in `Ls`. A change in `Low`, made through a scope at each
/// level, asks in each net around it the transition on the place of the
/// token that carries the change, once, and no other.
#[test]
fn a_change_two_levels_down_asks_only_the_transitions_on_the_carrying_places() {
    // The outer net's `On` and `Apart`, then the middle net's.
    let counts = counters(4);
    let mut b = NetBuilder::new();
    let note = b.place::<u32>("Note");
    b.port(note);
    let low = b.build().unwrap();
    let (middle, ls) = carrying("Ls", low, &counts[2], &counts[3]);
    let (mut net, ms) = carrying("Ms", middle, &counts[0], &counts[1]);
    let (carrier, _) = net.tokens(ms.id()).next().expect("the middle net");
    let readings = |net: &mut Net| {
        assert_eq!(net.enabled().len(), 2);
        assert_eq!(net.transition_statuses().len(), 2);
        assert!(!net.is_quiescent_deep());
        assert_eq!(net.waiting(), None);
        net.nested_scope(ms.id(), carrier, |nets| {
            let middle = &*nets[0].1;
            assert_eq!(middle.enabled().len(), 2);
            assert_eq!(middle.transition_statuses().len(), 2);
        })
        .unwrap();
    };
    readings(&mut net);
    each_asked(&counts);
    readings(&mut net);
    assert_eq!(
        each_asked(&counts),
        [0, 0, 0, 0],
        "a scope that reads changes nothing"
    );

    net.nested_scope(ms.id(), carrier, |nets| {
        let middle = &mut *nets[0].1;
        let (low, _) = middle.tokens(ls.id()).next().expect("the low net");
        middle
            .nested_scope(ls.id(), low, |nets| nets[0].1.put(note, 1))
            .unwrap();
    })
    .unwrap();
    readings(&mut net);
    readings(&mut net);
    assert_eq!(
        each_asked(&counts),
        [1, 0, 1, 0],
        "the carrying places' alone, once"
    );
}

/// How many nets the tree holds.
const TREE: usize = 50;

/// `Yard`, of [`TREE`] carriers, each with a counter of its own and a
/// worker net: `Port`, its port, empty, and `Work`, which moves a token
/// from it to `Done`. Exposed, so that the program reaches the ports. Not
/// checked: the check reads every net inside.
fn tree() -> (Net, PlaceRef<Carrier>, Vec<TokenId>, Vec<Arc<AtomicUsize>>) {
    let entered = counters(TREE);
    let mut b = NetBuilder::new();
    b.exposed();
    let yard = b.place_nested::<Carrier>("Yard");
    b.seed(
        yard,
        entered.iter().map(|entered| {
            let mut b = NetBuilder::new();
            let port = b.place::<u32>("Port");
            let done = b.place::<u32>("Done");
            b.port(port);
            b.transition(
                "Work",
                (TakeArc::new(port).named("in"),),
                (done.named("out").passing_on("in"),),
                |n: Lent<u32>| (n.pass_on(),),
            );
            let mut net = b.build().unwrap();
            net.check_kept_answers(false);
            Carrier {
                net,
                entered: Arc::clone(entered),
            }
        }),
    );
    let mut net = b.build().unwrap();
    net.check_kept_answers(false);
    let tokens = net.tokens(yard.id()).map(|(token, _)| token).collect();
    each_asked(&entered);
    (net, yard, tokens, entered)
}

/// Puts a token into the port of the worker `token` carries.
fn feed(net: &mut Net, yard: PlaceRef<Carrier>, token: TokenId) {
    net.nested_scope(yard.id(), token, |nets| {
        let worker = &mut *nets[0].1;
        let port = worker.place_ref::<u32>("Port").expect("a port");
        worker.put(port, 1);
    })
    .unwrap();
}

/// How many tokens `Done` holds in the worker `token` carries.
fn done(net: &Net, yard: PlaceRef<Carrier>, token: TokenId) -> usize {
    let nets = net.nested(yard.id(), token).expect("a carrier");
    let worker = nets[0].1;
    worker.count(worker.place_named("Done").expect("Done"))
}

/// Of fifty nets inside, a deep step enters none while nothing changes in
/// them, and only the one that changed once one does.
#[test]
fn a_deep_step_enters_only_the_net_inside_that_changed() {
    let (mut net, yard, tokens, entered) = tree();
    assert!(net.fire(None).unwrap().is_none(), "nothing is enabled");
    assert_eq!(bumped(&entered), [0_usize; 0], "no net is entered");

    feed(&mut net, yard, tokens[37]);
    bumped(&entered);
    let fired = net.fire_with(None, Launch::WAIT).unwrap();
    let fired = fired.expect("the fed worker fires");
    assert_eq!(fired.path().len(), 1, "inside");
    assert_eq!(done(&net, yard, tokens[37]), 1);
    assert_eq!(bumped(&entered), [37], "the one fed alone is entered");

    assert!(net.fire(None).unwrap().is_none());
    assert_eq!(bumped(&entered), [0_usize; 0], "idle again");
}

/// Of fifty nets inside, a run, one firing at a time or concurrent, enters
/// only the one that changed.
#[test]
fn a_run_enters_only_the_net_inside_that_changed() {
    let (mut net, yard, tokens, entered) = tree();
    let runs = [(Mode::Sequential, 5), (Mode::Concurrent, 42)];
    let mut seen = Vec::new();
    for (mode, fed) in runs {
        feed(&mut net, yard, tokens[fed]);
        bumped(&entered);
        let summary = drivers::run(&mut net, mode, Limits::default()).unwrap();
        assert!(summary.quiesced, "{mode:?}");
        assert_eq!(summary.counts.landed, 1, "{mode:?}");
        assert_eq!(done(&net, yard, tokens[fed]), 1, "{mode:?}");
        seen.push((mode, bumped(&entered)));
    }
    let fed_alone: Vec<(Mode, Vec<usize>)> =
        runs.iter().map(|&(mode, fed)| (mode, vec![fed])).collect();
    assert_eq!(
        seen, fed_alone,
        "in each mode, the one fed alone is entered"
    );
}

// ----- external state ------------------------------------------------------------

/// A transition that reads external state is asked again at every choice
/// and every reading, with nothing changed between; its twin beside it,
/// which declares none, keeps its answer.
#[test]
fn a_transition_that_reads_external_state_is_asked_at_every_choice() {
    // `Outside`, then `Twin`.
    let counts = counters(2);
    let mut b = NetBuilder::new();
    let out = b.place::<u32>("Out");
    for (index, name) in ["Outside", "Twin"].into_iter().enumerate() {
        let place = b.place::<u32>(&format!("{name}In"));
        b.seed(place, [1]);
        let mut transition = b.transition(
            name,
            (TakeArc::new(place).named("in"),),
            (out.named("out").passing_on("in"),),
            |n: Lent<u32>| (n.pass_on(),),
        );
        transition.guard(counted(&counts[index], false));
        if index == 0 {
            transition.reads_external_state(ExternalState::new().what("the weather"));
        }
    }
    let mut net = b.build().unwrap();
    net.check_kept_answers(false);
    let mut calls = Vec::new();
    for _ in 0..2 {
        assert!(net.fire(None).unwrap().is_none());
        calls.push(each_asked(&counts));
    }
    for _ in 0..2 {
        assert!(net.enabled().is_empty());
        calls.push(each_asked(&counts));
    }
    // Each time the guard says no, once: its one answer stands.
    assert_eq!(
        calls,
        [[1, 1], [1, 0], [1, 0], [1, 0]],
        "Outside at each, Twin at the first"
    );
}

/// `recheck_in` says when a run that waits asks again: never, for a net
/// that reads nothing outside or reads it with no interval; the interval
/// on, for one that has one, also from a net around it. Real time is a
/// `ManualTime` that stands still, so the interval is what is left.
#[test]
fn recheck_in_is_when_an_answer_read_outside_runs_out() {
    const EVERY: Duration = Duration::from_secs(60);
    let hand = ManualTime::new(start());
    let build = |external: Option<ExternalState>| {
        let mut b = NetBuilder::new();
        b.clock(Clock::real().source(hand.clone()));
        let a = b.place::<u32>("A");
        let out = b.place::<u32>("Out");
        b.seed(a, [1]);
        let mut transition = b.transition(
            "T",
            (TakeArc::new(a).named("in"),),
            (out.named("out").passing_on("in"),),
            |n: Lent<u32>| (n.pass_on(),),
        );
        if let Some(external) = external {
            transition.reads_external_state(external);
        }
        b.build().unwrap()
    };
    assert_eq!(build(None).recheck_in(), None);
    assert_eq!(build(Some(ExternalState::new())).recheck_in(), None);
    let timed = build(Some(ExternalState::new().recheck_every(EVERY)));
    assert_eq!(timed.recheck_in(), Some(EVERY));

    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let yard = b.place_nested::<Net>("Yard");
    b.seed(yard, [timed]);
    let around = b.build().unwrap();
    assert_eq!(around.recheck_in(), Some(EVERY), "from inside");
}

/// `recheck_in` is taken over the nets a step of the net would enter: an
/// answer read outside in a net held by a firing that reads its token, or
/// in a place that takes no turn, wakes no one, and counts again once the
/// net is stepped. Real time is a `ManualTime` that stands still, so the
/// interval is what is left.
#[test]
fn recheck_in_counts_only_the_nets_a_step_enters() {
    const EVERY: Duration = Duration::from_secs(60);
    let hand = ManualTime::new(start());
    let timed = || {
        let mut b = NetBuilder::new();
        b.clock(Clock::real().source(hand.clone()));
        let a = b.place::<u32>("A");
        let out = b.place::<u32>("Out");
        b.seed(a, [1]);
        b.transition(
            "T",
            (TakeArc::new(a).named("in"),),
            (out.named("out").passing_on("in"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .reads_external_state(ExternalState::new().recheck_every(EVERY));
        b.build().unwrap()
    };

    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let shelf = b.place_nested::<Net>("Shelf");
    b.stepping(shelf, petritype::Stepping::Passive);
    b.seed(shelf, [timed()]);
    assert_eq!(
        b.build().unwrap().recheck_in(),
        None,
        "a place that takes no turn"
    );

    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let yard = b.place_nested::<Net>("Yard");
    b.seed(yard, [timed()]);
    let watch = b
        .transition(
            "Watch",
            (ReadArc::new(yard).named("yard"),),
            (),
            move |_: &Net| held.pass(),
        )
        .id();
    let mut around = b.build().unwrap();
    assert_eq!(around.recheck_in(), Some(EVERY), "a net the step enters");
    let launch = petritype::Launch {
        threads: std::num::NonZeroUsize::new(1),
        wait: false,
    };
    let watching = around.fire_with(watch, launch).unwrap().expect("named");
    gate.arrivals(1);
    assert_eq!(around.recheck_in(), None, "a net a firing holds");
    gate.open();
    around.wait(&[watching]).expect("lands");
    assert_eq!(around.recheck_in(), Some(EVERY), "free again");
}

/// An endless run with nothing to do wakes when an answer read from outside
/// runs out, and asks again, in each mode. Real time is a `ManualTime`,
/// which the test moves on by the interval once the guard has been asked at
/// its reading, and which wakes the run; the guard stops the run once asked
/// at the last reading. So the guard is asked at every reading from the
/// start to the last, each one the interval after the one before, more
/// than one round asks it, and `each_round` is called after a round woken
/// so. A run that waited for good would not get there: the test stops it
/// once no ask comes within [`PATIENCE`], so that a failure fails rather
/// than hangs.
#[test]
fn a_waiting_endless_run_wakes_to_ask_again() {
    const EVERY: Duration = Duration::from_secs(60);
    const MOVES: u32 = 9;
    let last = start() + EVERY * MOVES;
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let hand = ManualTime::new(start());
        let (asked, asks) = mpsc::channel::<SystemTime>();
        let signal = RunSignal::new();
        let stop = signal.clone();
        let reading = hand.clone();
        let mut b = NetBuilder::new();
        b.clock(Clock::real().source(hand.clone()));
        let a = b.place::<u32>("A");
        let out = b.place::<u32>("Out");
        b.seed(a, [1]);
        b.transition(
            "Outside",
            (TakeArc::new(a).named("in"),),
            (out.named("out").passing_on("in"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .guard(Guard::function("counted", ("in",), move |_: &u32| {
            let at = reading.time_of_day();
            if at >= last {
                stop.stop();
            }
            let _ = asked.send(at);
            false
        }))
        .reads_external_state(ExternalState::new().recheck_every(EVERY));
        let mut net = b.build().unwrap();
        net.check_kept_answers(false);

        // Moves the source on once the guard is asked at its reading, and
        // gives the readings asked at; stops the run if an ask does not
        // come.
        let mover = {
            let (hand, watchdog) = (hand.clone(), signal.clone());
            thread::spawn(move || {
                let mut readings = Vec::new();
                loop {
                    let Ok(at) = asks.recv_timeout(PATIENCE) else {
                        watchdog.stop();
                        return readings;
                    };
                    if readings.last() != Some(&at) {
                        readings.push(at);
                    }
                    if at >= last {
                        return readings;
                    }
                    if at == hand.time_of_day() {
                        hand.move_on(EVERY);
                    }
                }
            })
        };
        let mut rounds = 0_usize;
        let summary =
            drivers::run_indefinitely(&mut net, mode, None, &signal, |_| rounds += 1).unwrap();
        let readings = mover.join().unwrap();
        let each: Vec<SystemTime> = (0..=MOVES).map(|n| start() + EVERY * n).collect();
        assert_eq!(readings, each, "{mode:?}: asked at each reading");
        assert!(rounds > 2, "{mode:?}: {rounds} calls of each_round");
        assert_eq!(summary.counts.launched, 0, "{mode:?}");
        assert_eq!(net.now(), last, "{mode:?}");
    }
}

/// Changing a subnet place's or nested place's stepping rule to or from
/// `Passive` invalidates the outer net's kept readiness summary so
/// `is_quiescent_deep`, `waiting`, and `check_kept_answers(true)` agree with
/// the new rule.
#[test]
fn set_stepping_forgets_kept_readiness() {
    let mut inner_b = NetBuilder::new();
    let inbox = inner_b.place::<u32>("In");
    let out = inner_b.place::<u32>("Out");
    inner_b.seed(inbox, [1]);
    inner_b
        .transition(
            "Work",
            (TakeArc::new(inbox).named("x"),),
            (out.named("x").passing_on("x"),),
            |x: Lent<u32>| (x.pass_on(),),
        )
        .inline();
    let inner = inner_b.build().unwrap();

    let mut outer_b = NetBuilder::new();
    let sub = outer_b.subnet_place("Sub", inner);
    let mut outer = outer_b.build().unwrap();
    outer.check_kept_answers(true);

    // Populate kept readiness while the subnet is stepped.
    assert!(!outer.is_quiescent_deep());
    assert_eq!(outer.waiting(), None);

    // Switching to Passive must forget the kept readiness summary.
    outer
        .set_stepping(sub.id(), petritype::Stepping::Passive)
        .unwrap();
    assert!(outer.is_quiescent_deep());
    assert_eq!(outer.waiting(), None);

    // Switching back to InnerFirst must reflect the active subnet again.
    outer
        .set_stepping(sub.id(), petritype::Stepping::InnerFirst)
        .unwrap();
    assert!(!outer.is_quiescent_deep());
    assert_eq!(outer.waiting(), None);
}

/// A firing between tries inside a subnet held still by an outer port
/// reservation already counts as busy before its retry is due, so advancing
/// the clock past the retry instant does not flip `busy` under an outer
/// kept readiness summary that did not inherit the held subnet's `until`.
#[test]
fn between_tries_in_held_subnet_keeps_readiness_consistent_across_advance() {
    #[derive(Debug)]
    struct RetryErr;
    impl std::fmt::Display for RetryErr {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("retry")
        }
    }
    impl std::error::Error for RetryErr {}

    let hand = ManualTime::new(start());
    let mut inner_b = NetBuilder::new();
    let port_in = inner_b.place::<u32>("PortIn");
    let port_out = inner_b.place::<u32>("PortOut");
    inner_b.port(port_in);
    inner_b.port(port_out);
    inner_b.seed(port_in, [1]);
    let retry = inner_b
        .transition(
            "Retry",
            (TakeArc::new(port_in).named("x"),),
            (port_out.named("x").passing_on("x"),),
            |_: Lent<u32>| -> Result<(petritype::PassOn<u32>,), RetryErr> { Err(RetryErr) },
        )
        .inline()
        .tries(3)
        .wait_between_tries(petritype::Timing::after(Duration::from_secs(2)))
        .id();
    let mut inner = inner_b.build().unwrap();
    inner.check_kept_answers(true);

    let mut outer_b = NetBuilder::new();
    outer_b.clock(Clock::simulated(start()).source(hand));
    let feed = outer_b.place::<u32>("Feed");
    outer_b.seed(feed, [2]);
    let sub = outer_b.subnet_place("Sub", inner);
    let win_in = outer_b.port_of::<u32>(sub, "PortIn");
    let hold = outer_b
        .transition(
            "Hold",
            (TakeArc::new(feed).named("x"),),
            (win_in.named("x").passing_on("x"),),
            |x: Lent<u32>| (x.pass_on(),),
        )
        .waits_for_launch()
        .inline()
        .id();
    let mut outer = outer_b.build().unwrap();
    outer.check_kept_answers(true);

    // Put inner Retry into between-tries (due at start + 2s).
    outer
        .subnet_scope(sub.id(), |s| s.fire(retry).unwrap().unwrap())
        .unwrap();
    // Reserve Hold on the port window so Sub is held still.
    outer.fire(hold).unwrap().unwrap();
    // Populate outer's kept readiness before the retry is due.
    assert!(!outer.is_quiescent_deep());
    assert!(matches!(
        outer.waiting(),
        Some(petritype::Waiting::Launch(launch)) if launch.transition == hold
    ));
    // Advance to start + 2s (when Retry is due): kept readiness must still agree with fresh.
    outer.advance().unwrap();
    assert!(!outer.is_quiescent_deep());
    assert!(matches!(
        outer.waiting(),
        Some(petritype::Waiting::Launch(launch)) if launch.transition == hold
    ));
}

/// A net taken through a window onto a subnet's port is counted, once its
/// firing lands, where it landed, and no longer in the subnet, whose summary
/// counted it while the firing held it. The net `Till`, at the port `Bay`
/// of the subnet `Desk`, has a firing of `Charge` between tries throughout,
/// on a clock that stands still; `Move`, reserved and then launched, takes
/// it through the window to `Moved`.
#[test]
fn a_net_taken_through_a_window_leaves_the_subnet_s_summary_as_it_lands() {
    #[derive(Debug)]
    struct Declined;
    impl std::fmt::Display for Declined {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("declined")
        }
    }
    impl std::error::Error for Declined {}

    let mut b = NetBuilder::new();
    b.exposed();
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    b.seed(orders, [1]);
    let charge = b
        .transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (paid.named("paid"),),
            |_: Lent<u32>| -> Result<(u32,), Declined> { Err(Declined) },
        )
        .inline()
        .tries(2)
        .wait_between_tries(petritype::Timing::after(Duration::from_secs(60)))
        .id();
    let till = b.build().unwrap();

    let mut b = NetBuilder::new();
    let bay = b.place_nested::<Net>("Bay");
    b.port(bay);
    b.seed(bay, [till]);
    let desk = b.build().unwrap();

    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()));
    let desk = b.subnet_place("Desk", desk);
    let yard = b.port_of::<Net>(desk, "Bay");
    let moved = b.place_nested::<Net>("Moved");
    let move_till = b
        .transition(
            "Move",
            (TakeArc::new(yard).named("till"),),
            (moved.named("till").passing_on("till"),),
            |till: Lent<Net>| (till.pass_on(),),
        )
        .waits_for_launch()
        .inline()
        .id();
    let mut net = b.build().unwrap();
    let (token, _) = net.tokens(yard.id()).next().expect("the till");
    let charging = net
        .nested_scope(yard.id(), token, |nets| nets[0].1.fire(charge).unwrap())
        .unwrap()
        .expect("named");
    assert!(charging.is_between_tries());
    // Reserved, then between tries, around and in the subnet.
    let counted = |net: &Net| {
        let around = net.in_flight_summary();
        let desk = net.subnet(desk.id()).expect("a subnet").in_flight_summary();
        (around.reserved, around.between_tries, desk.between_tries)
    };
    assert_eq!(counted(&net), (0, 1, 1), "at the port");

    let reserved = net.fire(move_till).unwrap().expect("named");
    assert!(reserved.is_reserved());
    assert_eq!(counted(&net), (1, 1, 1), "taken from the port");

    let landed = net
        .launch_with(
            move_till,
            petritype::control::Value::None,
            petritype::Launch::WAIT,
        )
        .unwrap();
    assert!(landed.outcome().is_some_and(|outcome| outcome.landed()));
    assert_eq!(net.count(moved.id()), 1);
    assert!(charging.is_between_tries());
    assert_eq!(counted(&net), (0, 1, 0), "in Moved alone");
}
