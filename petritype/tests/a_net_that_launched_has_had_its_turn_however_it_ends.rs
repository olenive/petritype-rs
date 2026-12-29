//! A net that launched has had its turn (`rules/nets-inside-nets.md` 23),
//! however the turn ended: where a designer's function panics in it after
//! the launch, or an observer attached to stop as it is told of the launch,
//! the turns go on from the next net, in the net around and in a net inside
//! alike. One that launched nothing has not.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use petritype::drivers::{self, Limits, Mode};
use petritype::priority::{Offered, Priority, Selector};
use petritype::{
    BindingFunction, Candidates, Event, Filter, Guard, Inside, Lent, Net, NetBuilder, Observing,
    Stepping, TakeArc,
};

/// What panics, once, in a net that has launched its first firing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fails {
    Nothing,
    Guard,
    Filter,
    Priority,
    Selector,
    BindingFunction,
    /// Nothing, and its firings wait for their launch.
    NothingAndWaits,
}

const FAILS: [Fails; 5] = [
    Fails::Guard,
    Fails::Filter,
    Fails::Priority,
    Fails::Selector,
    Fails::BindingFunction,
];

/// When the function that fails panics, once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum When {
    /// Asked anything by a run.
    AtFirst,
    /// Asked first after its net's first launch.
    Launched,
}

/// Panics the first time it is called once armed.
#[derive(Clone, Default)]
struct Once {
    armed: Arc<AtomicBool>,
}

impl Once {
    fn arm(&self) {
        self.armed.store(true, Ordering::SeqCst);
    }

    fn call(&self) {
        assert!(!self.armed.swap(false, Ordering::SeqCst), "not today");
    }
}

/// A closure as a binding function of one arc of one token.
fn deciding<F>(f: F) -> F
where
    F: for<'a> Fn(Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)>,
{
    f
}

/// Declares in `b` the place `In`, with six tokens, and `name`, inline,
/// which takes one and may have three firings at once, so that a step
/// launches three; `fails` panics as `when` says.
fn working(b: &mut NetBuilder, name: &str, fails: Fails, when: When) {
    let start = b.place::<u32>("In");
    b.seed(start, 1..=6);
    let once = Once::default();
    if when == When::AtFirst {
        once.arm();
    }
    let (arms, launches) = (once.clone(), AtomicUsize::new(0));
    let mut take = TakeArc::new(start);
    if fails == Fails::Filter {
        let once = once.clone();
        take = take.filter(Filter::function("fit", move |_: &u32| {
            once.call();
            true
        }));
    }
    let mut work = b.transition(name, (take.named("x"),), (), move |_: Lent<u32>| {
        if launches.fetch_add(1, Ordering::SeqCst) == 0 && when == When::Launched {
            arms.arm();
        }
    });
    work.inline().auto_concurrency(3);
    match fails {
        Fails::Nothing | Fails::Filter => {}
        Fails::NothingAndWaits => {
            work.waits_for_launch();
        }
        Fails::Guard => {
            work.guard(Guard::function("fit", ("x",), move |_: &u32| {
                once.call();
                true
            }));
        }
        Fails::Priority => {
            work.priority(Priority::function("one", ("x",), move |_: &u32| {
                once.call();
                1.0
            }));
        }
        Fails::BindingFunction => {
            work.binding_function(BindingFunction::function(
                "oldest",
                ("x",),
                ("x",),
                deciding(move |x: Candidates<'_, u32>| {
                    once.call();
                    Some((vec![x.first()?],))
                }),
            ));
        }
        Fails::Selector => {
            // Asked again once `Work` is offered no more, and `Also` alone is.
            work.auto_concurrency(1);
            let also = b.place::<u32>("Also in");
            b.seed(also, [1]);
            b.transition(
                "Also",
                (TakeArc::new(also).named("x"),),
                (),
                |_: Lent<u32>| {},
            )
            .inline();
            b.selector(Selector::function(
                "first",
                (),
                move |offered: &[Offered]| {
                    once.call();
                    offered.first().map(|each| each.transition)
                },
            ));
        }
    }
}

/// `World`, whose own `Own` and the `Work` of its take-turns subnet `Ring`
/// take turns, `own` panicking in the first and `ring` in the second, as
/// `when` says.
fn world(own: Fails, ring: Fails, when: When) -> Net {
    let mut inner = NetBuilder::new();
    working(&mut inner, "Work", ring, when);
    let mut b = NetBuilder::new();
    let place = b.subnet_place("Ring", inner.build().unwrap());
    b.stepping(place, Stepping::TakeTurns);
    working(&mut b, "Own", own, when);
    b.build().unwrap()
}

/// Asserts that a run of `net` in `mode` panics.
fn run_panics(net: &mut Net, mode: Mode, case: &str) {
    let ended = catch_unwind(AssertUnwindSafe(|| {
        drivers::run(net, mode, Limits::default())
    }));
    let panic = ended.err().unwrap_or_else(|| panic!("{case}: it panics"));
    let said = panic.downcast_ref::<&str>().copied();
    assert_eq!(said, Some("not today"), "{case}");
}

/// Whether the next fire with no transition named is `Own`'s.
fn own_is_next(net: &mut Net) -> bool {
    let fired = net.fire(None).unwrap().expect("both nets have work");
    fired.path().is_empty()
}

/// How many firings each net has launched or reserved, `Own`'s and then `Ring`'s.
fn fired(net: &Net) -> (u64, u64) {
    let place = net.place_named("Ring").unwrap();
    (
        net.counts().reserved,
        net.subnet(place).unwrap().counts().reserved,
    )
}

#[test]
fn the_net_around_has_had_its_turn_where_a_function_of_its_own_panics_after_its_launch() {
    for fails in FAILS {
        let mut net = world(fails, Fails::Nothing, When::Launched);
        run_panics(&mut net, Mode::Concurrent, &format!("{fails:?}"));
        assert_eq!(fired(&net), (1, 0), "{fails:?}");
        assert!(
            !own_is_next(&mut net),
            "{fails:?}: the net around had its turn"
        );
        assert!(own_is_next(&mut net), "{fails:?}: and then the net inside");
    }
}

/// `Own` launches its three first, its net's turn being the first of all.
#[test]
fn a_net_inside_has_had_its_turn_where_a_function_of_its_own_panics_after_its_launch() {
    for fails in FAILS {
        let mut net = world(Fails::Nothing, fails, When::Launched);
        run_panics(&mut net, Mode::Concurrent, &format!("{fails:?}"));
        assert_eq!(fired(&net), (3, 1), "{fails:?}");
        assert!(
            own_is_next(&mut net),
            "{fails:?}: the net inside had its turn"
        );
        assert!(!own_is_next(&mut net), "{fails:?}: and then the net around");
    }
}

/// A function that panics before its net has launched anything takes no
/// turn: the net is asked first again.
#[test]
fn a_net_whose_function_panics_before_its_first_launch_has_had_no_turn() {
    for fails in FAILS {
        let mut net = world(fails, Fails::Nothing, When::AtFirst);
        run_panics(&mut net, Mode::Concurrent, &format!("{fails:?}"));
        assert_eq!(fired(&net), (0, 0), "{fails:?}");
        assert!(own_is_next(&mut net), "{fails:?}");
        assert!(!own_is_next(&mut net), "{fails:?}");
    }
}

/// Nor does one in a net inside, asked by a fire of the net around: that net
/// is asked again before the net around has another turn.
#[test]
fn a_fire_that_panics_before_it_launches_inside_takes_no_turn() {
    let mut net = world(Fails::Nothing, Fails::Guard, When::AtFirst);
    assert!(own_is_next(&mut net), "the net around begins");
    catch_unwind(AssertUnwindSafe(|| net.fire(None))).expect_err("the guard panics");
    assert_eq!(fired(&net), (1, 0));
    assert!(!own_is_next(&mut net));
}

/// A firing in an inner-first net is no turn among those that take turns,
/// an observer's panic or not: after `Own`, `Ring` is next.
#[test]
fn an_inner_first_net_whose_firing_an_observer_panics_at_moves_no_turn() {
    let mut desk = NetBuilder::new();
    let tray = desk.place::<u32>("Tray");
    desk.port(tray);
    desk.transition(
        "File",
        (TakeArc::new(tray).named("x"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline();
    let mut ring = NetBuilder::new();
    working(&mut ring, "Work", Fails::Nothing, When::Launched);
    let mut b = NetBuilder::new();
    b.exposed();
    let desk = b.subnet_place("Desk", desk.build().unwrap());
    let tray = b.port_of::<u32>(desk, "Tray");
    let ring = b.subnet_place("Ring", ring.build().unwrap());
    b.stepping(ring, Stepping::TakeTurns);
    working(&mut b, "Own", Fails::Nothing, When::Launched);
    let mut net = b.build().unwrap();
    assert!(own_is_next(&mut net), "the net around begins");
    net.put(tray, 1);
    let seen = net.observe_with(
        |event, _, _| assert!(!matches!(event, Event::Launched { .. }), "not today"),
        Observing {
            inside: Inside::Yes,
            stop_on_failure: true,
        },
    );
    catch_unwind(AssertUnwindSafe(|| net.fire(None))).expect_err("File launched");
    net.unobserve(seen);
    assert_eq!(net.count(tray.id()), 0);
    assert!(!own_is_next(&mut net), "Ring is next");
}

/// An observer attached to stop, which panics as it is told that a firing of
/// the net around, or of the net inside, launched or was reserved, in either
/// mode of a run and in a fire.
#[test]
fn a_net_has_had_its_turn_where_an_observer_panics_as_it_is_told_of_its_firing() {
    for fails in [Fails::Nothing, Fails::NothingAndWaits] {
        for inside in [false, true] {
            for act in ["concurrent", "sequential", "fire"] {
                let case = format!("{fails:?}, {act}, inside: {inside}");
                let mut net = world(fails, fails, When::Launched);
                if inside {
                    assert!(own_is_next(&mut net), "{case}: the net around begins");
                }
                let seen = net.observe_with(
                    |event, _, _| match event {
                        Event::Launched { .. } | Event::Reserved { .. } => {
                            panic!("not today")
                        }
                        _ => {}
                    },
                    Observing {
                        inside: Inside::Yes,
                        stop_on_failure: true,
                    },
                );
                match act {
                    "fire" => {
                        catch_unwind(AssertUnwindSafe(|| net.fire(None))).expect_err(&case);
                    }
                    "sequential" => run_panics(&mut net, Mode::Sequential, &case),
                    _ => run_panics(&mut net, Mode::Concurrent, &case),
                }
                net.unobserve(seen);
                assert_eq!(fired(&net), (1, u64::from(inside)), "{case}");
                assert_eq!(own_is_next(&mut net), inside, "{case}");
            }
        }
    }
}
