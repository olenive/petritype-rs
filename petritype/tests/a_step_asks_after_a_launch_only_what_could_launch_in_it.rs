//! After a launch a step asks a designer's function only of a transition that
//! could launch as the step began, can launch now and has not had its turn
//! (`rules/enabling.md` 13, `rules/firing.md` 1): any other launches nothing
//! more in the step, so that a function of it which fails does not fail the
//! step. A timed transition that waits is asked where it is due before one that
//! can launch, since it keeps that one off the offer (`rules/enabling.md` 14).
//!
//! The net is a [depot](depot). What the check for holds after the last launch
//! asks is in `holds_are_up_to_date_as_a_step_begins_and_ends.rs`.

use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use petritype::{
    BindingFunction, Candidates, Clock, Filter, Firing, Guard, Launch, Lent, ManualTime, Net,
    NetBuilder, PlaceRef, Priority, ReadArc, SurveyArc, TakeArc, Timing, TransitionBuilder,
};

use crate::support;
use support::gate::Gate;

const NINE: SystemTime = SystemTime::UNIX_EPOCH;
const MINUTE: Duration = Duration::from_secs(60);

/// Which function fails of any load but the first.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Fails {
    Guard,
    Filter,
    BindingFunction,
    Priority,
}

/// What a designer's function answers of `load`: it fails of any but the first.
fn judge(load: u32) -> bool {
    assert_eq!(load, 1, "no answer today");
    true
}

/// Ties what a binding function answers to what it is handed.
fn picks<F>(f: F) -> F
where
    F: for<'t> Fn(Candidates<'t, u32>) -> Option<(Vec<&'t u32>,)>,
{
    f
}

/// What takes a load for a transition one of whose functions `fails`.
fn load_arc(fails: Fails, loads: PlaceRef<u32>) -> TakeArc<u32> {
    let arc = TakeArc::new(loads);
    match fails {
        Fails::Filter => arc.filter(Filter::function("first", |load: &u32| judge(*load))),
        _ => arc,
    }
}

/// Declares that function, but for a filter, of the arc `load`. The priority is a
/// function in any case, so that the net ranks its transitions at each choice.
fn declares(transition: &mut TransitionBuilder<'_>, fails: Fails) {
    transition.priority(Priority::function("rank", ("load",), move |load: &u32| {
        f64::from(u8::from(fails == Fails::Priority && !judge(*load)))
    }));
    match fails {
        Fails::Guard => {
            transition.guard(Guard::function("first", ("load",), |load: &u32| {
                judge(*load)
            }));
        }
        Fails::BindingFunction => {
            transition.binding_function(BindingFunction::function(
                "first",
                ("load",),
                ("load",),
                picks(|loads| {
                    judge(*loads[0]);
                    Some((vec![loads[0]],))
                }),
            ));
        }
        Fails::Filter | Fails::Priority => {}
    }
}

/// The places of a depot.
#[derive(Clone, Copy)]
struct Places {
    vans: PlaceRef<u32>,
    loads: PlaceRef<u32>,
}

/// A depot with one van and `loads`, in which `Weigh`, inline, takes a load. What
/// is declared `before` it stands first in the net, and so is chosen first.
/// Its clock is `hand`'s, from 9 o'clock.
fn depot(
    hand: &ManualTime,
    loads: &[u32],
    before: impl FnOnce(&mut NetBuilder, Places),
    after: impl FnOnce(&mut NetBuilder, Places),
) -> Net {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(NINE).rate(1.0).source(hand.clone()));
    let at = Places {
        vans: b.place("Vans"),
        loads: b.place("Loads"),
    };
    b.seed(at.vans, [1]);
    b.seed(at.loads, loads.iter().copied());
    before(&mut b, at);
    let arcs = (TakeArc::new(at.loads).named("load"),);
    b.transition("Weigh", arcs, (), |_: Lent<u32>| {}).inline();
    after(&mut b, at);
    let mut net = b.build().unwrap();
    // The check asks the functions too, of transitions that nothing needs.
    net.check_kept_answers(false);
    net
}

/// `Look` reads the van, and waits for its launch where `reserved`.
fn look(b: &mut NetBuilder, at: Places, reserved: bool) {
    let arcs = (ReadArc::new(at.vans).named("van"),);
    let mut look = b.transition("Look", arcs, (), |_: &u32| {});
    look.inline();
    if reserved {
        look.waits_for_launch();
    }
}

/// `Wash` takes the van and a load, and one of its functions `fails`.
fn wash(b: &mut NetBuilder, at: Places, fails: Fails, timing: Option<Timing>) {
    let arcs = (
        TakeArc::new(at.vans).named("van"),
        load_arc(fails, at.loads).named("load"),
    );
    let mut wash = b.transition("Wash", arcs, (), |_: Lent<u32>, _: Lent<u32>| {});
    wash.inline();
    declares(&mut wash, fails);
    if let Some(timing) = timing {
        wash.timing(timing);
    }
}

/// `Ring`, timed `after` a delay, takes a load, may have two firings in flight, and
/// its priority fails of any load but the first.
fn ring(b: &mut NetBuilder, at: Places, after: Duration) {
    let arcs = (TakeArc::new(at.loads).named("load"),);
    let mut ring = b.transition("Ring", arcs, (), |_: Lent<u32>| {});
    ring.inline()
        .auto_concurrency(2)
        .timing(Timing::after(after));
    declares(&mut ring, Fails::Priority);
}

/// `Polish`, due at 9:02, takes the one cloth.
fn polish(b: &mut NetBuilder) {
    let cloths = b.place::<u32>("Cloths");
    b.seed(cloths, [1]);
    let arcs = (TakeArc::new(cloths).named("cloth"),);
    b.transition("Polish", arcs, (), |_: Lent<u32>| {})
        .inline()
        .timing(Timing::after(2 * MINUTE));
}

/// Reserves `Look` with the van.
fn reserve_look(net: &mut Net) {
    let look = net.transition_named("Look").unwrap();
    net.fire(look).unwrap().expect("named");
}

/// The name of the transition of `firing`.
fn name_of(net: &Net, firing: &Firing) -> String {
    let at = firing.transition().index() as usize;
    net.transitions().nth(at).unwrap().1.name.to_owned()
}

/// The transitions that a step of `net` launches, by name.
fn step(net: &mut Net, launch: Launch) -> Vec<String> {
    let launched = net.step_with(launch).unwrap();
    net.wait(&launched).unwrap();
    launched.iter().map(|firing| name_of(net, firing)).collect()
}

/// Asserts that a step of `net` fails with what a designer's function says.
fn step_fails(net: &mut Net, what: &str) {
    let failed = catch_unwind(AssertUnwindSafe(|| net.step().map(drop)));
    let panic = failed.expect_err(what);
    let said = panic.downcast_ref::<String>().expect("words");
    assert!(said.contains("no answer today"), "{what}: {said}");
}

const EACH: [Fails; 4] = [
    Fails::Guard,
    Fails::Filter,
    Fails::BindingFunction,
    Fails::Priority,
];

/// `Wash` waits for the van that `Look`, reserved, reads, and `Weigh` takes load 1.
/// The step ends without a failure, and the next one, which asks every transition
/// as it begins, meets the function that fails of load 2.
#[test]
fn a_transition_that_waits_as_the_step_begins_is_not_asked_after_a_launch() {
    for fails in EACH {
        let mut net = depot(
            &ManualTime::new(NINE),
            &[1, 2],
            |b, at| look(b, at, true),
            |b, at| wash(b, at, fails, None),
        );
        // One load a step.
        reserve_look(&mut net);
        assert_eq!(step(&mut net, Launch::default()), ["Weigh"], "{fails:?}");
        step_fails(&mut net, &format!("{fails:?}"));
        assert_eq!(net.counts().launched, 1, "{fails:?}");
    }
}

/// `Wash` can launch as the step begins, and waits for the van once `Look` reads it.
/// Its search is made again, and its priority is not asked of load 2.
#[test]
fn a_transition_that_a_launch_leaves_waiting_is_not_asked_its_priority() {
    let mut net = depot(
        &ManualTime::new(NINE),
        &[1, 2],
        |b, at| look(b, at, false),
        |b, at| wash(b, at, Fails::Priority, None),
    );
    assert_eq!(step(&mut net, Launch::default()), ["Look", "Weigh"]);
    step_fails(&mut net, "the next step");
}

/// `Ring` is timed, and so launches once in a step: its priority is not asked of
/// the second load, and the next step meets it.
#[test]
fn a_timed_transition_that_has_launched_is_not_asked_its_priority_again() {
    let rings = |b: &mut NetBuilder, at: Places| ring(b, at, Duration::ZERO);
    let mut net = depot(&ManualTime::new(NINE), &[1, 2], rings, |_, _| {});
    let weigh = net.transition_named("Weigh").unwrap();
    net.switch_off(weigh).unwrap();
    assert_eq!(step(&mut net, Launch::default()), ["Ring"]);
    step_fails(&mut net, "the next step");
}

/// `Ring`, due at 9:01, has launched, and `Polish`, due at 9:02, launches after it in
/// the same step: whether `Ring` is due again is not asked, nor its priority.
#[test]
fn a_timed_transition_that_has_launched_keeps_none_off_the_offer() {
    let hand = ManualTime::new(NINE);
    let mut net = depot(
        &hand,
        &[1, 2],
        |b, at| ring(b, at, MINUTE),
        |b, _| polish(b),
    );
    let weigh = net.transition_named("Weigh").unwrap();
    net.switch_off(weigh).unwrap();
    hand.move_on(2 * MINUTE);
    assert_eq!(step(&mut net, Launch::default()), ["Ring", "Polish"]);
}

/// The one thread a call is given.
fn one_thread() -> Launch {
    Launch {
        threads: Some(NonZeroUsize::MIN),
        ..Launch::default()
    }
}

/// `Haul` has the one thread, so that it cannot launch again in the step, whichever of
/// its functions fails of the second load.
#[test]
fn a_transition_that_waits_for_a_thread_is_asked_nothing() {
    for fails in EACH {
        let haul = |b: &mut NetBuilder, at: Places| {
            let arcs = (load_arc(fails, at.loads).named("load"),);
            let mut haul = b.transition("Haul", arcs, (), |_: Lent<u32>| {});
            haul.auto_concurrency(2);
            declares(&mut haul, fails);
        };
        let mut net = depot(&ManualTime::new(NINE), &[1, 2], haul, |_, _| {});
        let weigh = net.transition_named("Weigh").unwrap();
        net.switch_off(weigh).unwrap();
        assert_eq!(step(&mut net, one_thread()), ["Haul"], "{fails:?}");
        step_fails(&mut net, &format!("{fails:?}"));
    }
}

/// The system refuses `Haul` a thread while `Press` has one. `Tow`, which needs one
/// too, waits as `Haul` does, and `Weigh`, which needs none, launches.
#[test]
fn a_transition_whose_thread_the_system_would_refuse_too_is_not_tried() {
    static REFUSED: AtomicUsize = AtomicUsize::new(0);
    fn no_thread(_: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
        REFUSED.fetch_add(1, Ordering::SeqCst);
        Err(std::io::Error::other("no threads here"))
    }
    let gate = Gate::new();
    let presses = |b: &mut NetBuilder, at: Places| {
        let (bales, cars) = (b.place::<u32>("Bales"), b.place::<u32>("Cars"));
        b.seed(bales, [1]);
        b.seed(cars, [1]);
        let gate = gate.clone();
        let bale = (TakeArc::new(bales).named("bale"),);
        b.transition("Press", bale, (), move |_: Lent<u32>| gate.pass());
        let van = (TakeArc::new(at.vans).named("van"),);
        b.transition("Haul", van, (), |_: Lent<u32>| {});
        let car = (TakeArc::new(cars).named("car"),);
        b.transition("Tow", car, (), |_: Lent<u32>| {});
    };
    let mut net = depot(&ManualTime::new(NINE), &[1], presses, |_, _| {});
    let press = net.transition_named("Press").unwrap();
    let pressing = net.fire(press).unwrap().expect("named");
    net.set_thread_starter(no_thread);
    assert_eq!(step(&mut net, Launch::default()), ["Weigh"]);
    assert_eq!(REFUSED.load(Ordering::SeqCst), 1);
    gate.open();
    net.wait(&[pressing]).unwrap();
}

/// `Haul` could launch as the step began, can launch still and has a thread: the
/// step asks its priority of the load that `Weigh` leaves, or that `Haul` leaves
/// itself, and fails with it.
#[test]
fn a_transition_that_can_launch_still_is_asked_its_priority() {
    let haul = |b: &mut NetBuilder, at: Places| {
        let arcs = (TakeArc::new(at.loads).named("load"),);
        let mut haul = b.transition("Haul", arcs, (), |_: Lent<u32>| {});
        haul.inline().auto_concurrency(2);
        declares(&mut haul, Fails::Priority);
    };
    let hand = ManualTime::new(NINE);
    let first = depot(&hand, &[1, 2], haul, |_, _| {});
    let last = depot(&hand, &[1, 2], |_, _| {}, haul);
    for (mut net, chosen) in [(first, "Haul"), (last, "Weigh")] {
        step_fails(&mut net, chosen);
        assert_eq!(net.counts().launched, 1, "{chosen}");
    }
}

/// `Pack` waits as the step begins: its guard accepts load 9, which `Look`,
/// reserved, reads, and accepts load 5 once no crate is left. `Open` takes the last
/// crate, after which `Pack` can launch. It is no part of that step, whether the
/// net ranks its transitions by one number or by a function.
#[test]
fn a_transition_that_waits_as_the_step_begins_is_no_part_of_it() {
    for by_function in [false, true] {
        let mut b = NetBuilder::new();
        let crates = b.place::<u32>("Crates");
        let loads = b.place::<u32>("Loads");
        b.seed(crates, [1]);
        b.seed(loads, [5, 9]);
        let nine = Filter::function("nine", |load: &u32| *load == 9);
        let arcs = (ReadArc::new(loads).filter(nine).named("load"),);
        b.transition("Look", arcs, (), |_: &u32| {})
            .inline()
            .waits_for_launch();
        let arcs = (TakeArc::new(crates).named("crate"),);
        b.transition("Open", arcs, (), |_: Lent<u32>| {}).inline();
        let arcs = (
            TakeArc::new(loads).named("load"),
            SurveyArc::new(crates).named("crates"),
        );
        let mut pack = b.transition("Pack", arcs, (), |_: Lent<u32>, _: Vec<&u32>| {});
        pack.inline().guard(Guard::function(
            "light, or no crate",
            ("load", "crates"),
            |load: &u32, crates: &[&u32]| *load == 9 || crates.is_empty(),
        ));
        if by_function {
            pack.priority(Priority::function("none", ("load",), |_: &u32| 0.0));
        }
        let mut net = b.build().unwrap();
        reserve_look(&mut net);
        assert_eq!(step(&mut net, Launch::default()), ["Open"], "{by_function}");
        assert_eq!(step(&mut net, Launch::default()), ["Pack"], "{by_function}");
    }
}

/// A depot at 9:02, where `Wash`, due at 9:01, waits for the van that `Look`,
/// reserved, reads, and `Polish`, due at 9:02, can launch.
fn two_timed(loads: &[u32], fails: Fails) -> Net {
    with_wash_due(MINUTE, loads, fails)
}

/// The same with `Wash` due so long `after` 9:00.
fn with_wash_due(after: Duration, loads: &[u32], fails: Fails) -> Net {
    let hand = ManualTime::new(NINE);
    let mut net = depot(
        &hand,
        loads,
        |b, at| look(b, at, true),
        |b, at| {
            wash(b, at, fails, Some(Timing::after(after)));
            polish(b);
        },
    );
    reserve_look(&mut net);
    hand.move_on(2 * MINUTE);
    net
}

/// `Wash`, which waits, keeps `Polish` off the offer after a launch as before it,
/// for as long as it is firable: `Polish` launches in the same step once `Weigh`
/// has taken the last load that `Wash` could take.
#[test]
fn a_timed_transition_that_waits_keeps_one_due_later_off_the_offer_after_a_launch() {
    let mut net = two_timed(&[1, 1], Fails::Guard);
    assert_eq!(step(&mut net, Launch::default()), ["Weigh"]);
    let mut net = two_timed(&[1], Fails::Guard);
    assert_eq!(step(&mut net, Launch::default()), ["Weigh", "Polish"]);
}

/// The step needs to know whether `Wash` is still firable, since `Polish` can
/// launch: a function of `Wash` that fails of load 2 fails the step.
#[test]
fn a_timed_transition_that_waits_is_asked_where_one_due_later_can_launch() {
    for fails in EACH {
        let mut net = two_timed(&[1, 2], fails);
        step_fails(&mut net, &format!("{fails:?}"));
        assert_eq!(net.counts().launched, 1, "{fails:?}: Weigh");
    }
}

/// `Polish` is switched off, so that nothing in the step rests on whether `Wash` is
/// still firable.
#[test]
fn a_timed_transition_that_waits_is_not_asked_where_none_due_later_can_launch() {
    for fails in EACH {
        let mut net = two_timed(&[1, 2], fails);
        let polish = net.transition_named("Polish").unwrap();
        net.switch_off(polish).unwrap();
        assert_eq!(step(&mut net, Launch::default()), ["Weigh"], "{fails:?}");
        step_fails(&mut net, &format!("{fails:?}"));
    }
}

/// `Wash` came due at 9:02 as `Polish` did, so it keeps `Polish` off no offer: its
/// priority is not asked of load 2, and the next step meets it.
#[test]
fn a_timed_transition_that_waits_and_came_due_no_earlier_is_not_asked() {
    let mut net = with_wash_due(2 * MINUTE, &[1, 2], Fails::Priority);
    assert_eq!(step(&mut net, Launch::default()), ["Weigh", "Polish"]);
    step_fails(&mut net, "load 2");
}

/// `Wash`, due at 9:01, needs the one thread, which `Haul` has as the step begins or
/// takes in this very step. It keeps `Polish`, due at 9:02, off the offer after
/// `Weigh` has launched too.
#[test]
fn a_timed_transition_that_waits_for_a_thread_keeps_one_due_later_off_the_offer_after_a_launch() {
    for in_the_step in [false, true] {
        let (hand, gate) = (ManualTime::new(NINE), Gate::new());
        let haul = |b: &mut NetBuilder, at: Places| {
            let (arcs, gate) = ((TakeArc::new(at.vans).named("van"),), gate.clone());
            b.transition("Haul", arcs, (), move |_: Lent<u32>| gate.pass());
        };
        let wash_and_polish = |b: &mut NetBuilder, _: Places| {
            let cars = b.place::<u32>("Cars");
            b.seed(cars, [1]);
            let arcs = (TakeArc::new(cars).named("car"),);
            b.transition("Wash", arcs, (), |_: Lent<u32>| {})
                .timing(Timing::after(MINUTE));
            polish(b);
        };
        let mut net = depot(&hand, &[1], haul, wash_and_polish);
        let haul = net.transition_named("Haul").unwrap();
        let mut running: Vec<Firing> = Vec::new();
        if !in_the_step {
            running.extend(net.fire_with(haul, one_thread()).unwrap());
        }
        hand.move_on(2 * MINUTE);
        let launched = net.step_with(one_thread()).unwrap();
        let names: Vec<String> = launched.iter().map(|each| name_of(&net, each)).collect();
        let expected: &[&str] = if in_the_step {
            &["Haul", "Weigh"]
        } else {
            &["Weigh"]
        };
        assert_eq!(names, expected);
        gate.open();
        running.extend(launched);
        net.wait(&running).unwrap();
    }
}

/// `Wash` waits, and is firable no more once its priority has fallen for the load
/// that `Weigh` leaves: `Polish` launches in the same step.
#[test]
fn a_timed_transition_that_waits_at_a_lower_priority_keeps_none_off_the_offer() {
    let hand = ManualTime::new(NINE);
    let mut net = depot(
        &hand,
        &[1, 2],
        |b, at| look(b, at, true),
        |b, at| {
            let arcs = (
                TakeArc::new(at.vans).named("van"),
                TakeArc::new(at.loads).named("load"),
            );
            b.transition("Wash", arcs, (), |_: Lent<u32>, _: Lent<u32>| {})
                .inline()
                .timing(Timing::after(MINUTE))
                .priority(Priority::function(
                    "light first",
                    ("load",),
                    |load: &u32| 1.0 - f64::from(*load),
                ));
            polish(b);
        },
    );
    reserve_look(&mut net);
    hand.move_on(2 * MINUTE);
    assert_eq!(step(&mut net, Launch::default()), ["Weigh", "Polish"]);
}
