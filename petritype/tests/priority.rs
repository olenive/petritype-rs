//! A priority that holds lower transitions back, asked of the binding a
//! launch would take; firable; and the selector, handed only what is
//! firable and can launch now.

use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::Duration;

use petritype::control::{Control, Value};
use petritype::drivers::{Limits, Mode, run};
use petritype::{
    BuildError, Event, FunctionRefusal, FunctionUse, Guard, InhibitorArc, Launch, Lent, Net,
    NetBuilder, NetError, Offered, Outranked, PressError, Priority, PriorityInfo, ReadArc,
    SelectionFault, Selector, Stepping, TakeArc, TransitionId, TransitionStatus,
};

use crate::support;
use support::Waiting;
use support::gate::{Gate, PATIENCE, Returns};

/// `Low` and `High`, each taking from a place of its own holding one
/// token, `High` at priority 1, its transition function waiting at the gate
/// that comes with the net.
fn low_and_high() -> (Net, TransitionId, TransitionId, Gate) {
    let gate = Gate::new();
    let high_gate = gate.clone();
    let mut b = NetBuilder::new();
    let lows = b.place::<u32>("Lows");
    let highs = b.place::<u32>("Highs");
    b.seed(lows, [1]);
    b.seed(highs, [1]);
    let low = b
        .transition(
            "Low",
            (TakeArc::new(lows).named("low"),),
            (),
            |_: Lent<u32>| (),
        )
        .id();
    let high = b
        .transition(
            "High",
            (TakeArc::new(highs).named("high"),),
            (),
            move |_: Lent<u32>| high_gate.pass(),
        )
        .priority(1.0)
        .id();
    (b.build().expect("two transitions"), low, high, gate)
}

#[test]
fn a_higher_priority_that_is_firable_holds_a_lower_one_back() {
    let (mut net, low, high, gate) = low_and_high();
    gate.open();
    assert_eq!(net.enabled(), [low, high], "both are enabled");
    assert_eq!(net.firable().unwrap(), [high], "only the higher is firable");
    assert!(!net.transition_status(low).unwrap().firable);
    assert_eq!(net.priority_of(low).unwrap(), Some(0.0));
    assert_eq!(net.priority_of(high).unwrap(), Some(1.0));

    // Named, the lower one is refused, and nothing changes.
    let refused = net.fire(low).unwrap_err();
    let NetError::Outranked(Outranked {
        transition,
        outranked_by: by,
        ..
    }) = &refused
    else {
        panic!("outranked: {refused}");
    };
    assert_eq!((*transition, by.transition, by.firing), (low, high, None));
    assert_eq!(
        refused.to_string(),
        "transition \"Low\" is outranked, since transition \"High\", of priority 1, is firable; a \
         priority holds the transitions of lower priority in its net back"
    );
    assert!(matches!(
        net.fire_and_wait(low),
        Err(NetError::Outranked(_))
    ));
    assert_eq!(net.counts().launched, 0, "nothing launched");

    assert_eq!(net.step_one().unwrap(), Some(high));
    assert_eq!(net.firable().unwrap(), [low], "nothing higher is left");
    assert_eq!(net.step_one().unwrap(), Some(low));
}

#[test]
fn a_firing_keeps_the_priority_of_its_launch_and_holds_lower_ones_back_in_flight() {
    let (mut net, low, high, gate) = low_and_high();
    let firing = net.fire(high).unwrap().expect("High is firable");
    assert_eq!(
        net.priority_of(high).unwrap(),
        None,
        "its one firing fills its auto-concurrency: no binding, no priority"
    );
    assert!(net.transition_status(low).unwrap().enabled);
    assert!(
        !net.transition_status(low).unwrap().firable,
        "held back by the firing in flight"
    );
    assert_eq!(net.fire(None).unwrap(), None, "nothing firable can launch");
    let refused = net.fire(low).unwrap_err();
    let NetError::Outranked(outranked) = refused else {
        panic!("outranked: {refused}");
    };
    let by = outranked.outranked_by;
    assert_eq!(
        (by.transition, by.priority, by.firing.is_some()),
        (high, 1.0, true)
    );
    assert_eq!(
        outranked.to_string(),
        "transition \"Low\" is outranked, since a firing of transition \"High\", of priority 1, is \
         in flight; a priority holds the transitions of lower priority in its net back"
    );

    gate.open();
    assert!(net.wait(&[firing]).unwrap()[0].landed());
    assert_eq!(net.firable().unwrap(), [low]);
    net.fire_and_wait(low).expect("nothing holds it back now");
}

/// `First` and `Second` at priority 2.5, then `Low`, each taking from a
/// place of its own holding one token, each transition function waiting at
/// the one gate that comes with the net.
fn two_above_low() -> (Net, [TransitionId; 3], Gate) {
    let gate = Gate::new();
    let mut b = NetBuilder::new();
    let mut ids = Vec::new();
    for (name, priority) in [("First", 2.5), ("Second", 2.5), ("Low", 0.0)] {
        let place = b.place::<u32>(name);
        b.seed(place, [1]);
        let shut = gate.clone();
        ids.push(
            b.transition(
                name,
                (TakeArc::new(place).named("token"),),
                (),
                move |_: Lent<u32>| shut.pass(),
            )
            .priority(priority)
            .id(),
        );
    }
    (
        b.build().expect("three transitions"),
        ids.try_into().unwrap(),
        gate,
    )
}

/// The refusal names what the Python library names: the first firable
/// transition of the top priority in declaration order, before any firing in
/// flight there, and only where none is firable the firing launched
/// earliest, with the priority that holds the transition back.
#[test]
fn an_outranked_transition_is_told_the_first_firable_and_else_the_earliest_firing() {
    let (mut net, [first, second, low], gate) = two_above_low();
    let _first_flies = net.fire(first).unwrap().expect("First is firable");
    let NetError::Outranked(outranked) = net.fire(low).unwrap_err() else {
        panic!("outranked");
    };
    let by = outranked.outranked_by;
    assert_eq!(
        (by.transition, by.priority, by.firing.is_some()),
        (second, 2.5, false),
        "the firable one, though a firing of the first declared is in flight"
    );
    assert_eq!(
        outranked.to_string(),
        "transition \"Low\" is outranked, since transition \"Second\", of priority 2.5, is firable; a \
         priority holds the transitions of lower priority in its net back"
    );
    gate.open();

    let (mut net, [first, second, low], gate) = two_above_low();
    // Two threads, for two functions in flight at once.
    let two = Launch {
        threads: std::num::NonZeroUsize::new(2),
        wait: false,
    };
    let _second_flies = net
        .fire_with(second, two)
        .unwrap()
        .expect("Second is firable");
    let _first_flies = net
        .fire_with(first, two)
        .unwrap()
        .expect("First is firable");
    let NetError::Outranked(outranked) = net.fire_with(low, two).unwrap_err() else {
        panic!("outranked");
    };
    let by = outranked.outranked_by;
    assert_eq!(
        (by.transition, by.firing.is_some()),
        (second, true),
        "none firable: the firing launched earliest, not the first declared"
    );
    assert_eq!(
        outranked.to_string(),
        "transition \"Low\" is outranked, since a firing of transition \"Second\", of priority 2.5, is \
         in flight; a priority holds the transitions of lower priority in its net back"
    );
    gate.open();
}

#[test]
fn a_transition_with_no_binding_has_no_priority_and_holds_nothing_back() {
    let mut b = NetBuilder::new();
    let empty = b.place::<u32>("Empty");
    let full = b.place::<u32>("Full");
    b.seed(full, [1]);
    let urgent = b
        .transition(
            "Urgent",
            (TakeArc::new(empty).named("empty"),),
            (),
            |_: Lent<u32>| (),
        )
        .priority(9.0)
        .id();
    let plain = b
        .transition(
            "Plain",
            (TakeArc::new(full).named("full"),),
            (),
            |_: Lent<u32>| (),
        )
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(net.priority_of(urgent).unwrap(), None);
    assert_eq!(net.firable().unwrap(), [plain]);
    assert_eq!(net.step_one().unwrap(), Some(plain));
}

#[derive(Debug, Clone)]
struct Job {
    size: f64,
}

/// `Work`, ranked by its job's size and the parameter `bonus`, taking
/// from `Jobs` (sizes 3 and 8), and `Other`, at 5, taking from `Others`
/// (one token).
fn jobs() -> (Net, TransitionId, TransitionId) {
    let mut b = NetBuilder::new();
    let jobs = b.place::<Job>("Jobs");
    let others = b.place::<u32>("Others");
    b.param("bonus", 0.0_f64);
    b.seed(jobs, [Job { size: 3.0 }, Job { size: 8.0 }]);
    b.seed(others, [1]);
    let work = b
        .transition(
            "Work",
            (TakeArc::new(jobs).named("job"),),
            (),
            |_: Lent<Job>| (),
        )
        .priority(Priority::function(
            "size",
            ("job", "bonus"),
            |job: &Job, bonus: &f64| job.size + bonus,
        ))
        .id();
    let other = b
        .transition(
            "Other",
            (TakeArc::new(others).named("other"),),
            (),
            |_: Lent<u32>| (),
        )
        .priority(5.0)
        .id();
    (b.build().unwrap(), work, other)
}

#[test]
fn a_priority_function_is_asked_of_the_oldest_binding_and_the_parameters_it_names() {
    let (mut net, work, other) = jobs();
    assert_eq!(net.priority_of(work).unwrap(), Some(3.0), "the oldest job");
    assert_eq!(net.firable().unwrap(), [other], "3 is below 5");
    net.set_param("bonus", 4.0_f64).unwrap();
    assert_eq!(net.priority_of(work).unwrap(), Some(7.0));
    assert_eq!(net.firable().unwrap(), [work], "7 is above 5");
    net.set_param("bonus", 0.0_f64).unwrap();

    assert_eq!(net.step_one().unwrap(), Some(other));
    assert_eq!(net.step_one().unwrap(), Some(work));
    assert_eq!(
        net.priority_of(work).unwrap(),
        Some(8.0),
        "the next job is the oldest now"
    );
    let info = net.transitions().nth(work.index() as usize).unwrap().1;
    assert_eq!(info.priority.function().map(|f| f.name()), Some("size"));
    assert_eq!(info.priority.function().map(|f| f.asks().len()), Some(2));
    let topology = net.topology();
    assert_eq!(
        topology.transitions[other.index() as usize].priority,
        PriorityInfo::Number(5.0)
    );
}

#[derive(Debug, Clone)]
struct Squad {
    size: u32,
}

/// Roll-call: `Call the Roll` reads a squad, its transition function
/// waiting at the gate that comes with the net, `Dismiss` takes one at the
/// squad's size as its priority, and `Inspect`, at 0, takes a note.
fn roll_call() -> (Net, TransitionId, TransitionId, TransitionId, Gate) {
    let gate = Gate::new();
    let roll_gate = gate.clone();
    let mut b = NetBuilder::new();
    let squads = b.place::<Squad>("Squads");
    let notes = b.place::<u32>("Notes");
    b.seed(squads, [Squad { size: 4 }]);
    b.seed(notes, [1]);
    let roll = b
        .transition(
            "Call the Roll",
            (ReadArc::new(squads).named("squad"),),
            (),
            move |_: &Squad| roll_gate.pass(),
        )
        .auto_concurrency(2)
        .id();
    let dismiss = b
        .transition(
            "Dismiss",
            (TakeArc::new(squads).named("squad"),),
            (),
            |_: Lent<Squad>| (),
        )
        .priority(Priority::function("size", ("squad",), |squad: &Squad| {
            f64::from(squad.size)
        }))
        .id();
    let inspect = b
        .transition(
            "Inspect",
            (TakeArc::new(notes).named("note"),),
            (),
            |_: Lent<u32>| (),
        )
        .id();
    (b.build().unwrap(), roll, dismiss, inspect, gate)
}

#[test]
fn a_transition_that_waits_for_a_free_token_is_firable_holds_lower_ones_back_and_is_not_offered() {
    let (mut net, roll, dismiss, inspect, gate) = roll_call();
    // Dismiss outranks the reader until it is switched off.
    net.switch_off(dismiss).unwrap();
    let reading = net.fire(roll).unwrap().expect("the roll is called");
    net.switch_on(dismiss).unwrap();

    assert!(
        net.transition_status(dismiss)
            .unwrap()
            .waiting_for_free_token
    );
    assert_eq!(
        net.priority_of(dismiss).unwrap(),
        Some(4.0),
        "asked of the binding counting the squad in use"
    );
    assert_eq!(net.firable().unwrap(), [dismiss], "it holds the rest back");
    assert_eq!(
        net.fire(None).unwrap(),
        None,
        "the top level holds only a transition that waits: nothing launches"
    );
    assert_eq!(net.step().unwrap(), [], "nor in a step");
    assert!(
        matches!(net.fire(inspect), Err(NetError::Outranked(o)) if o.outranked_by.transition == dismiss)
    );
    assert!(matches!(net.fire(roll), Err(NetError::Outranked(_))));
    assert!(matches!(
        net.fire(dismiss),
        Err(NetError::TokensBeingRead { .. })
    ));

    gate.open();
    assert!(net.wait(&[reading]).unwrap()[0].landed());
    let chosen = net.fire(None).unwrap().expect("the squad is free");
    assert_eq!(chosen.transition(), dismiss);
    net.wait(&[chosen]).unwrap();
    assert_eq!(net.step_one().unwrap(), Some(inspect));
}

#[test]
fn a_priority_that_is_not_a_finite_number_is_an_error_before_launch_and_left_out_of_a_reading() {
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let c = b.place::<u32>("C");
    b.seed(a, [1]);
    b.seed(c, [1]);
    let wild = b
        .transition("Wild", (TakeArc::new(a).named("a"),), (), |_: Lent<u32>| ())
        .priority(Priority::function("wild", ("a",), |_: &u32| f64::INFINITY))
        .id();
    let calm = b
        .transition("Calm", (TakeArc::new(c).named("c"),), (), |_: Lent<u32>| ())
        .id();
    let mut net = b.build().unwrap();

    let Err(NetError::SelectionFailed(failed)) = net.fire(None) else {
        panic!("a choice that could not be made");
    };
    assert_eq!(
        failed.why,
        SelectionFault::InfinitePriority {
            transition: wild,
            name: "Wild".into()
        }
    );
    assert!(matches!(net.fire(calm), Err(NetError::SelectionFailed(_))));
    assert!(net.priority_of(wild).is_err());
    assert_eq!(net.counts().launched, 0, "nothing launched");

    // A reader is told on: the wild one has no priority, is not firable
    // and holds nothing back.
    let statuses: Vec<TransitionStatus> = net.transition_statuses();
    assert_eq!(statuses[wild.index() as usize].priority, None);
    assert!(!statuses[wild.index() as usize].firable);
    assert_eq!(statuses[calm.index() as usize].priority, Some(0.0));
    assert!(statuses[calm.index() as usize].firable);
}

#[test]
fn a_priority_function_that_panics_is_left_out_of_a_reading_and_goes_on_from_a_step() {
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    b.seed(a, [1]);
    b.transition(
        "Broken",
        (TakeArc::new(a).named("a"),),
        (),
        |_: Lent<u32>| (),
    )
    .priority(Priority::function("broken", ("a",), |_: &u32| -> f64 {
        panic!("no priority today")
    }));
    let mut net = b.build().unwrap();
    let statuses = net.transition_statuses();
    assert_eq!(statuses[0].priority, None);
    assert!(!statuses[0].firable);
    let stepped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| net.step_one()));
    assert!(stepped.is_err(), "the panic goes on, as a guard's does");
    assert_eq!(net.count(a.id()), 1, "nothing moved");
}

#[test]
fn a_declared_priority_is_a_finite_number() {
    for number in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut b = NetBuilder::new();
        let a = b.place::<u32>("A");
        b.transition("Odd", (TakeArc::new(a).named("a"),), (), |_: Lent<u32>| ())
            .priority(number);
        assert_eq!(
            b.build().unwrap_err(),
            BuildError::InvalidPriority {
                transition: "Odd".into(),
                also: Box::default()
            },
            "{number}"
        );
    }
}

/// A net of `Take` on `A`, with an inhibitor arc `none` on `B`, the
/// parameter `limit`, its priority given, built.
fn priority_built(priority: Priority) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let blocker = b.place::<u32>("B");
    b.param("limit", 2_u32);
    b.transition("Take", (TakeArc::new(a).named("a"),), (), |_: Lent<u32>| ())
        .inhibitor(InhibitorArc::new(blocker).named("none"))
        .priority(priority);
    b.build()
}

#[test]
fn a_priority_function_is_refused_what_its_transition_and_the_net_cannot_hand_it() {
    let refusal = |priority| match priority_built(priority) {
        Err(BuildError::PriorityRefused {
            transition,
            refusal,
            ..
        }) => {
            assert_eq!(transition, "Take");
            *refusal
        }
        other => panic!("refused: {other:?}"),
    };
    assert_eq!(
        refusal(Priority::function("nothing", (), || 1.0)),
        FunctionRefusal::HandedNothing {
            function: "nothing".into()
        }
    );
    assert_eq!(
        refusal(Priority::function(
            "twice",
            ("a", "a"),
            |_: &u32, _: &u32| 1.0
        )),
        FunctionRefusal::AskedTwice {
            function: "twice".into(),
            name: "a".into()
        }
    );
    assert_eq!(
        refusal(Priority::function("lost", ("b",), |_: &u32| 1.0)),
        FunctionRefusal::NoSuchInput {
            function: "lost".into(),
            name: "b".into()
        }
    );
    assert_eq!(
        refusal(Priority::function("blocked", ("none",), |_: &u32| 1.0)),
        FunctionRefusal::AsksForInhibitor {
            function: "blocked".into(),
            arc: "none".into()
        }
    );
    assert!(matches!(
        refusal(Priority::function("typed", ("limit",), |_: &f64| 1.0)),
        FunctionRefusal::TypeMismatch { function, input, .. } if function == "typed" && input == "limit"
    ));
    let built = priority_built(Priority::function(
        "fine",
        ("a", "limit"),
        |a: &u32, limit: &u32| f64::from(*a + *limit),
    ));
    assert!(built.is_ok(), "{built:?}");
}

#[test]
fn a_priority_and_a_selector_are_under_the_one_name_rule() {
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    b.transition("Take", (TakeArc::new(a).named("a"),), (), |_: Lent<u32>| ())
        .guard(Guard::function("rank", ("a",), |_: &u32| true))
        .priority(Priority::function("rank", ("a",), |_: &u32| 1.0));
    assert_eq!(
        b.build().unwrap_err(),
        BuildError::DuplicateFunctionName {
            name: "rank".into(),
            given: Box::new(FunctionUse::GuardOf {
                transition: "Take".into()
            }),
            first: Box::new(FunctionUse::PriorityOf {
                transition: "Take".into()
            }),
            why: "is another function".into(),
            also: Box::default()
        }
    );

    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    b.transition("Take", (TakeArc::new(a).named("a"),), (), |_: Lent<u32>| ())
        .priority(Priority::function("rank", ("a",), |_: &u32| 1.0));
    b.selector(Selector::function("rank", (), |offered: &[Offered]| {
        offered.first().map(|o| o.transition)
    }));
    assert_eq!(
        b.build().unwrap_err(),
        BuildError::DuplicateFunctionName {
            name: "rank".into(),
            given: Box::new(FunctionUse::PriorityOf {
                transition: "Take".into()
            }),
            first: Box::new(FunctionUse::NetSelector),
            why: "is another function".into(),
            also: Box::default()
        }
    );

    // One function under one name on two transitions is one function.
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let rank = Priority::function("rank", ("a",), |n: &u32| f64::from(*n));
    b.transition("One", (TakeArc::new(a).named("a"),), (), |_: Lent<u32>| ())
        .priority(rank.clone());
    b.transition("Two", (TakeArc::new(a).named("a"),), (), |_: Lent<u32>| ())
        .priority(rank);
    assert!(b.build().is_ok());
}

#[test]
fn a_selector_asks_for_parameters_alone() {
    let built = |selector: Selector| {
        let mut b = NetBuilder::new();
        let a = b.place::<u32>("A");
        b.param("season", 2_u32);
        b.transition("Take", (TakeArc::new(a).named("a"),), (), |_: Lent<u32>| ());
        b.selector(selector);
        b.build()
    };
    let refusal = |selector| match built(selector) {
        Err(BuildError::SelectorRefused { refusal, .. }) => *refusal,
        other => panic!("refused: {other:?}"),
    };
    assert_eq!(
        refusal(Selector::function(
            "arc",
            ("a",),
            |_: &[Offered], _: &u32| None
        )),
        FunctionRefusal::NoSuchParameter {
            function: "arc".into(),
            name: "a".into()
        },
        "an arc is no parameter"
    );
    assert!(matches!(
        refusal(Selector::function(
            "typed",
            ("season",),
            |_: &[Offered], _: &f64| None
        )),
        FunctionRefusal::TypeMismatch { .. }
    ));
    assert!(
        built(Selector::function(
            "fine",
            ("season",),
            |o: &[Offered], _: &u32| { o.first().map(|o| o.transition) }
        ))
        .is_ok()
    );
}

/// `A`, `B` and `C`, each taking from a place of its own holding one
/// token, `C` at priority 2 and the others at 1, and `D` at 0, with the
/// selector given.
fn offered_to(selector: Selector) -> (Net, [TransitionId; 4]) {
    let mut b = NetBuilder::new();
    let mut ids = Vec::new();
    for (name, priority) in [("A", 1.0), ("B", 1.0), ("C", 2.0), ("D", 0.0)] {
        let place = b.place::<u32>(name.to_lowercase());
        b.seed(place, [1]);
        ids.push(
            b.transition(
                name,
                (TakeArc::new(place).named("in"),),
                (),
                |_: Lent<u32>| (),
            )
            .priority(priority)
            .id(),
        );
    }
    b.param("pick", 1_usize);
    b.selector(selector);
    (b.build().unwrap(), [ids[0], ids[1], ids[2], ids[3]])
}

#[test]
fn a_selector_is_handed_the_firable_transitions_that_can_launch_by_name_and_its_parameters() {
    let seen: Arc<Mutex<Vec<Vec<String>>>> = Arc::default();
    let log = Arc::clone(&seen);
    let (mut net, [a, b, c, d]) = offered_to(Selector::function(
        "by_pick",
        ("pick",),
        move |offered: &[Offered], pick: &usize| {
            log.lock()
                .unwrap()
                .push(offered.iter().map(|o| o.name.to_owned()).collect());
            offered.get(*pick).or(offered.first()).map(|o| o.transition)
        },
    ));
    let fired: Vec<TransitionId> = std::iter::from_fn(|| net.step_one().unwrap()).collect();
    assert_eq!(
        fired,
        [c, b, a, d],
        "the top level first, the selector's pick within it"
    );
    assert_eq!(
        *seen.lock().unwrap(),
        [
            vec!["C".to_owned()],
            vec!["A".to_owned(), "B".to_owned()],
            vec!["A".to_owned()],
            vec!["D".to_owned()],
        ],
        "only the firable that can launch, in declared order, sharing one priority"
    );
}

#[test]
fn a_selector_that_declines_or_answers_what_it_was_not_offered_is_an_error_before_launch() {
    let (mut net, [_, _, c, _]) = offered_to(Selector::function("never", (), |_: &[Offered]| None));
    let failed = net.fire(None).unwrap_err();
    let NetError::SelectionFailed(selection) = &failed else {
        panic!("a choice that could not be made: {failed}");
    };
    assert_eq!(
        selection.why,
        SelectionFault::Declined {
            offered: vec![(c, "C".into())]
        }
    );
    assert_eq!(net.counts().launched, 0);
    assert!(
        failed
            .to_string()
            .contains("the selector chose nothing; it was offered the firable transitions"),
        "{failed}"
    );

    // A is declared first: its id is its index.
    let (mut net, [a, _, c, _]) = offered_to(Selector::function("stray", (), |_: &[Offered]| {
        Some(TransitionId::new(0))
    }));
    let Err(NetError::SelectionFailed(failed)) = net.fire(None) else {
        panic!("a choice that could not be made");
    };
    assert_eq!(
        failed.why,
        SelectionFault::NotOffered {
            chosen: a,
            name: Some("A".into()),
            offered: vec![(c, "C".into())]
        },
        "A is enabled, and outranked by C"
    );
    assert_eq!(net.counts().launched, 0);
}

#[test]
fn a_press_of_an_outranked_transition_is_refused() {
    let mut b = NetBuilder::new();
    let lows = b.place::<u32>("Lows");
    let highs = b.place::<u32>("Highs");
    b.seed(lows, [1]);
    b.seed(highs, [1]);
    let low = b
        .transition(
            "Low",
            (TakeArc::new(lows).named("low"),),
            (),
            |_: Lent<u32>| (),
        )
        .id();
    b.transition(
        "High",
        (TakeArc::new(highs).named("high"),),
        (),
        |_: Lent<u32>| (),
    )
    .priority(1.0);
    b.control(Control::fire("low", "Low", low));
    let mut net = b.build().unwrap();
    let refused = net.press("low", Value::None).unwrap_err();
    assert!(
        matches!(&refused, PressError::Fire(NetError::Outranked(o)) if o.transition == low),
        "{refused}"
    );
    assert_eq!(net.counts().launched, 0);
}

/// Named or pressed, a transition is asked whether it is outranked before
/// whether a token it needs is free, as PROTOCOL.md §6.6 refuses an enabled
/// transition that is outranked: `Take`, waiting for the squad `Read`'s
/// firing reads, is refused as outranked by that firing.
#[test]
fn an_outranked_transition_is_refused_so_before_it_waits_for_a_free_token() {
    let mut b = NetBuilder::new();
    let squads = b.place::<u32>("Squads");
    b.seed(squads, [1]);
    let gate = Gate::new();
    let read_gate = gate.clone();
    let read = b
        .transition(
            "Read",
            (ReadArc::new(squads).named("squad"),),
            (),
            move |_: &u32| read_gate.pass(),
        )
        .priority(1.0)
        .id();
    let take = b
        .transition(
            "Take",
            (TakeArc::new(squads).named("squad"),),
            (),
            |_: Lent<u32>| (),
        )
        .id();
    b.control(Control::fire("take", "Take", take));
    let mut net = b.build().unwrap();
    let reading = net.fire(read).unwrap().expect("Read is firable");
    assert!(net.transition_status(take).unwrap().waiting_for_free_token);
    assert!(
        !net.transition_status(take).unwrap().firable,
        "held back by Read's firing"
    );

    for refused in [net.fire(take).map(|_| ()), net.fire_and_wait(take)] {
        assert!(
            matches!(&refused, Err(NetError::Outranked(o)) if (o.outranked_by.transition, o.outranked_by.firing.is_some()) == (read, true)),
            "{refused:?}"
        );
    }
    let pressed = net.press("take", Value::None);
    assert!(
        matches!(&pressed, Err(PressError::Fire(NetError::Outranked(o))) if o.outranked_by.transition == read),
        "{pressed:?}"
    );
    assert_eq!(net.counts().launched, 1, "Read's firing alone");

    gate.open();
    net.wait(&[reading]).unwrap();
    net.switch_off(read).unwrap();
    net.fire_and_wait(take)
        .expect("the squad free, and nothing holds Take back");
}

#[test]
fn firable_is_worked_out_as_usual_while_the_net_refuses_every_launch() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let slow = b.place::<u32>("Slow");
    let rest = b.place::<u32>("Rest");
    b.seed(slow, [1]);
    b.seed(rest, [1]);
    let late = b
        .transition(
            "Late",
            (TakeArc::new(slow).named("slow"),),
            (),
            move |_: Lent<u32>| held.pass(),
        )
        .priority(1.0)
        .real_time_limit(Duration::from_millis(5))
        .id();
    let after = b
        .transition(
            "After",
            (TakeArc::new(rest).named("rest"),),
            (),
            |_: Lent<u32>| (),
        )
        .id();
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    assert!(net.fire_and_wait(late).is_err(), "it runs out of time");
    assert!(!net.abandoned().is_empty(), "its function runs on");
    // Late's token is back, in use until the function returns: Late waits
    // for it, firable, and holds After back.
    assert!(net.transition_status(late).unwrap().waiting_for_free_token);
    assert_eq!(net.firable().unwrap(), [late]);
    assert!(!net.transition_status(after).unwrap().firable);
    assert!(matches!(
        net.fire(after),
        Err(NetError::FunctionStillRunning(_))
    ));

    gate.open();
    returns.next();
    net.catch_up().unwrap();
    assert!(net.abandoned().is_empty(), "its function has returned");
}

// ----- the concurrent driver ------------------------------------------------------

/// The transitions of the launches and landings of `net`'s log, in order,
/// as `+Name` and `-Name`.
fn moves(net: &mut Net) -> Vec<String> {
    let names: Vec<String> = net.transitions().map(|(_, t)| t.name.to_owned()).collect();
    net.drain_events()
        .filter_map(|event| match event {
            Event::Launched { transition, .. } => {
                Some(format!("+{}", names[transition.index() as usize]))
            }
            Event::Landed { transition, .. } => {
                Some(format!("-{}", names[transition.index() as usize]))
            }
            _ => None,
        })
        .collect()
}

/// A concurrent run with `n` threads.
fn threads(n: usize) -> Mode {
    Mode::ConcurrentWith {
        threads: std::num::NonZeroUsize::new(n).expect("not zero"),
    }
}

/// `High`'s transition function may return at once: a launch phase passes
/// over the net again after each pass that launched, and a firing lands
/// only in the land phase after it, so the pass after High's launch sees it
/// in flight however soon its function returns.
#[test]
fn a_concurrent_run_launches_nothing_lower_while_a_higher_firing_is_in_flight() {
    let mut b = NetBuilder::new();
    let lows = b.place::<u32>("Lows");
    let highs = b.place::<u32>("Highs");
    b.seed(lows, [1, 2]);
    b.seed(highs, [1]);
    b.transition(
        "Low",
        (TakeArc::new(lows).named("low"),),
        (),
        |_: Lent<u32>| (),
    )
    .auto_concurrency(2);
    b.transition(
        "High",
        (TakeArc::new(highs).named("high"),),
        (),
        |_: Lent<u32>| (),
    )
    .priority(1.0);
    let mut net = b.build().unwrap();
    net.record_events(true);
    net.drain_events().for_each(drop);
    run(&mut net, threads(2), Limits::default()).unwrap();
    let moves = moves(&mut net);
    assert_eq!(&moves[..2], ["+High", "-High"], "{moves:?}");
    assert_eq!(
        &moves[2..4],
        ["+Low", "+Low"],
        "one step, both lows: {moves:?}"
    );
}

/// `Sized`, whose priority is its job, may have two firings in flight. A step
/// launches it at 5, and asks its priority again of its next job, of 0, which does
/// not launch in that step: `Low`, of 1, goes before it. Where the next job is of 5
/// too, one step launches both.
#[test]
fn a_priority_function_is_asked_again_and_launches_only_at_the_steps_level() {
    for (jobs, steps) in [
        ([5, 0], &[&["Sized"][..], &["Low"], &["Sized"]][..]),
        ([5, 5], &[&["Sized", "Sized"], &["Low"]]),
    ] {
        let mut b = NetBuilder::new();
        let sizes = b.place::<u32>("Sizes");
        let lows = b.place::<u32>("Lows");
        b.seed(sizes, jobs);
        b.seed(lows, [1]);
        b.transition(
            "Sized",
            (TakeArc::new(sizes).named("job"),),
            (),
            |_: Lent<u32>| (),
        )
        .inline()
        .auto_concurrency(2)
        .priority(Priority::function("size", ("job",), |job: &u32| {
            f64::from(*job)
        }));
        b.transition(
            "Low",
            (TakeArc::new(lows).named("low"),),
            (),
            |_: Lent<u32>| (),
        )
        .inline()
        .priority(1.0);
        let mut net = b.build().unwrap();
        for launches in steps {
            let launched = net.step().unwrap();
            let names: Vec<String> = launched
                .iter()
                .map(|firing| {
                    let at = firing.transition().index() as usize;
                    net.transitions().nth(at).unwrap().1.name.to_owned()
                })
                .collect();
            assert_eq!(names, *launches, "{jobs:?}");
        }
    }
}

/// `Serve` is held at a gate until `Restock` has landed, so that Restock's
/// whole flight falls within Serve's.
#[test]
fn a_launch_lets_nothing_into_the_step_it_was_made_in_and_the_next_starts_at_once() {
    // Serving the last order lets Restock, of higher priority, be enabled;
    // it waits for the next step, which starts at once, so Restock lands
    // while Serve still runs.
    let serving = Gate::new();
    let held = serving.clone();
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    let stock = b.place::<u32>("Stock");
    b.seed(orders, [1]);
    b.seed(stock, [1]);
    b.transition(
        "Serve",
        (TakeArc::new(orders).named("order"),),
        (),
        move |_: Lent<u32>| held.pass(),
    );
    let restock = b
        .transition(
            "Restock",
            (TakeArc::new(stock).named("stock"),),
            (),
            |_: Lent<u32>| (),
        )
        .inhibitor(InhibitorArc::new(orders).named("no_order"))
        .priority(5.0)
        .id();
    let mut net = b.build().unwrap();
    net.observe(move |event, _, _| {
        if matches!(event, Event::Landed { transition, .. } if *transition == restock) {
            serving.open();
        }
    });
    net.record_events(true);
    net.drain_events().for_each(drop);
    run(&mut net, threads(2), Limits::default()).unwrap();
    assert_eq!(
        moves(&mut net),
        ["+Serve", "+Restock", "-Restock", "-Serve"]
    );
}

/// What keeps a ship's functions restless: how many of them are running,
/// how many have started in all, and whether they have been let go.
#[derive(Default)]
struct Deck {
    state: Mutex<DeckState>,
    changed: Condvar,
}

#[derive(Default)]
struct DeckState {
    running: usize,
    started: usize,
    let_go: bool,
}

impl Deck {
    fn state(&self) -> std::sync::MutexGuard<'_, DeckState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A ship transition function: it returns only while another ship
    /// function is running, so that from the first one on a ship firing is
    /// always in flight, until the deck is let go.
    fn sail(&self) {
        let mut state = self.state();
        state.running += 1;
        state.started += 1;
        self.changed.notify_all();
        let (mut state, waited) = self
            .changed
            .wait_timeout_while(state, PATIENCE, |state| state.running < 2 && !state.let_go)
            .unwrap_or_else(PoisonError::into_inner);
        assert!(!waited.timed_out(), "the other side never set sail");
        state.running -= 1;
        self.changed.notify_all();
    }

    /// Waits until a ship transition function has started: the ship is
    /// under way.
    fn under_way(&self) {
        let state = self.state();
        let (state, waited) = self
            .changed
            .wait_timeout_while(state, PATIENCE, |state| state.started == 0)
            .unwrap_or_else(PoisonError::into_inner);
        drop(state);
        assert!(!waited.timed_out(), "the ship never set sail");
    }

    /// Lets every ship transition function return as it pleases, now and
    /// from now on.
    fn let_go(&self) {
        self.state().let_go = true;
        self.changed.notify_all();
    }
}

/// A ship that never rests: `Fore` and `Aft` each take their place's one
/// token and put it back, each transition function returning only while the
/// other side's is running ([`Deck::sail`]), so that whenever one lands the
/// other is in flight, until the deck is let go.
fn restless_ship(deck: &Arc<Deck>) -> Net {
    let mut b = NetBuilder::new();
    for name in ["Fore", "Aft"] {
        let sail = b.place::<u32>(name.to_lowercase());
        b.seed(sail, [1]);
        let deck = Arc::clone(deck);
        b.transition(
            name,
            (TakeArc::new(sail).named("sail"),),
            (sail.named("sail").passing_on("sail"),),
            move |n: Lent<u32>| {
                deck.sail();
                (n.pass_on(),)
            },
        );
    }
    b.build().expect("a ship")
}

/// The order to unload comes once the ship is under way, and with it a
/// bell. The net's own step that rings the bell is the first to find
/// Unload waiting for the ship, so the hold is set as that step ends, and
/// the ship is let go as the bell's firing launches. From then on nothing
/// may launch in the ship: without the hold, the passes after the bell
/// would step the ship first, as the bell's launch moved the turn on.
#[test]
fn a_transition_that_waits_for_a_restless_net_s_token_holds_that_net_still_until_it_launches() {
    let deck = Arc::new(Deck::default());
    let mut b = NetBuilder::new();
    let harbour = b.place_nested::<Net>("Harbour");
    // Inner first would never let the net around a restless net take its
    // turn at all.
    b.stepping(harbour, Stepping::TakeTurns);
    b.seed(harbour, [restless_ship(&deck)]);
    let desk = b.place::<u32>("Desk");
    let orders = b.place::<u32>("Orders");
    let bells = b.place::<u32>("Bells");
    b.seed(desk, [1]);
    let ordering = Arc::clone(&deck);
    b.transition(
        "Order",
        (TakeArc::new(desk).named("desk"),),
        (
            orders.named("order").passing_on("desk"),
            bells.named("bell"),
        ),
        move |n: Lent<u32>| {
            ordering.under_way();
            (n.pass_on(), 1)
        },
    );
    let ring = b
        .transition(
            "Ring",
            (TakeArc::new(bells).named("bell"),),
            (),
            |_: Lent<u32>| (),
        )
        .id();
    let unload = b
        .transition(
            "Unload",
            (
                TakeArc::new(harbour).named("ship"),
                TakeArc::new(orders).named("order"),
            ),
            (),
            |_: Lent<Net>, _: Lent<u32>| (),
        )
        .id();
    let mut net = b.build().unwrap();
    let letting_go = Arc::clone(&deck);
    net.observe(move |event, way, _| {
        if way.is_empty()
            && matches!(event, Event::Launched { transition, .. } if *transition == ring)
        {
            letting_go.let_go();
        }
    });
    net.record_events(true);
    // Room for Order and both sides of the ship at once, whatever the
    // machine.
    let summary = run(
        &mut net,
        threads(4),
        Limits {
            error_after_n_firings: Some(500),
            ..Limits::default()
        },
    )
    .expect("the ship is held still, lands, and is unloaded");
    assert!(summary.quiesced);
    assert_eq!(net.transition_counts(unload).landed, 1);

    let events: Vec<Event> = net.drain_events().collect();
    let launched = |wanted: TransitionId| {
        events
            .iter()
            .position(|event| matches!(event, Event::Launched { transition, .. } if *transition == wanted))
            .expect("launched")
    };
    let (rung, unloaded) = (launched(ring), launched(unload));
    assert!(rung < unloaded, "{events:?}");
    let sailed: Vec<&Event> = events[rung..unloaded]
        .iter()
        .filter(|event| matches!(event, Event::Nested { event, .. } if matches!(**event, Event::Launched { .. })))
        .collect();
    assert!(
        sailed.is_empty(),
        "the ship launched nothing once it was held: {sailed:?}"
    );
}
