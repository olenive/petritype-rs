//! Where something is due in a net a firing holds, taken or read with its
//! token or held at one of its ports, it waits until that firing lets go,
//! and what the net waits for names it, since when it has been due and the
//! firing (`ClockWaiting::holder`): a timed transition, a due try and a
//! deadline between tries alike, in the net around, whatever is in flight,
//! in the held net, looked at from the net around, as the runner asks it,
//! and as a run ends (`rules/time.md` 20). In the held net itself a timed
//! transition is enabled, and the firing that holds the net then goes before
//! what is due (`Waiting::Held`). No test sleeps: clocks stand still, and a
//! function on a thread waits at a gate.

use std::num::NonZeroUsize;
use std::time::Duration;

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    Clock, ClockWaiting, DueKind, FiringId, HolderState, Launch, Lent, Net, NetBuilder, PathStep,
    PlaceId, ReadArc, Reservation, Stepping, TakeArc, Timing, TransitionId, Waiting, WaitingHolder,
};

use crate::support;
use support::gate::Gate;
use support::held::{BY_ITS_TOKEN, HOLDS, HOW, Holds, How, MINUTE, What, Yard, begin, nine, till};

const SINCE: &str = "2026-12-12T09:01:00.000Z";

const DUE: [What; 3] = [What::Try, What::Timed, What::Deadline];

/// What the answer calls `what`, and its words.
fn called(what: What) -> (DueKind, String) {
    let firing = FiringId::new(1);
    match what {
        What::Try => (
            DueKind::Try(firing),
            format!("the next try of firing 1 of transition \"Charge\" has been due since {SINCE}"),
        ),
        What::Timed => (
            DueKind::Fire,
            format!("transition \"Charge\" has been due to fire since {SINCE}"),
        ),
        What::Deadline => (
            DueKind::Deadline(firing),
            format!("firing 1 of transition \"Charge\" reached its net_time_deadline at {SINCE}"),
        ),
        What::Recheck => unreachable!("made as the net is read"),
    }
}

/// How `Move` holds the till, as its state says it.
fn state_of(holds: Holds, how: How) -> HolderState {
    match (holds, how) {
        (Holds::Reads | Holds::ReadsThroughPort, _) => HolderState::Reads,
        (_, How::Reserved) => HolderState::Reserved,
        (_, How::InFlight) => HolderState::InFlight,
    }
}

/// What `net` waits for on the clock, beside a launch of `Look` or `Move`
/// where one is reserved.
fn on_clock(waiting: Option<Waiting>) -> Option<ClockWaiting> {
    match waiting {
        Some(Waiting::Clock(clock)) => Some(clock),
        Some(Waiting::Launch(launch)) => {
            assert!(["Look", "Move"].contains(&launch.name.as_str()));
            launch.clock
        }
        _ => None,
    }
}

/// The firing that holds the net asked, which the answer names whether it
/// says that the net is held or what is due there.
fn holder_of(waiting: Waiting) -> WaitingHolder {
    match waiting {
        Waiting::Clock(clock) => clock.holder.expect("due in a held net"),
        Waiting::Held(held) => {
            assert_eq!((held.token, held.path.len()), (None, 0));
            held.holder
        }
        other => panic!("no holder: {other:?}"),
    }
}

/// The names of the places on `path` down from `net`.
fn places(net: &Net, path: &[PathStep]) -> Vec<String> {
    let mut at = Some(net);
    path.iter()
        .map(|step| {
            let here = at.expect("a net on the way");
            at = match step {
                PathStep::Subnet { place } => here.subnet(*place),
                _ => None,
            };
            name_of(here, step.place())
        })
        .collect()
}

fn name_of(net: &Net, place: PlaceId) -> String {
    let (_, info) = net.places().find(|(id, _)| *id == place).unwrap();
    info.name.to_owned()
}

fn lands(how: How) -> &'static str {
    match how {
        How::Reserved => "until it lands or is cancelled",
        How::InFlight => "until it lands",
    }
}

#[test]
fn what_is_due_in_a_held_net_is_named_with_its_instant_and_the_firing_that_holds_it() {
    for holds in HOLDS {
        for what in DUE {
            for how in HOW {
                let case = format!("{holds:?}, {what:?}, {how:?}");
                let mut yard = Yard::new(holds, what);
                yard.hold(how);
                let asked = |yard: &Yard| {
                    let around = on_clock(yard.net.waiting());
                    let held = yard.net.waiting_inside(yard.till());
                    let whose = held.as_ref().and_then(|(_, whose)| *whose);
                    (around, held.map(|(held, _)| held), whose)
                };
                // Of the held net itself, where `Charge` is enabled.
                let enabled = what == What::Timed;
                let on_its_clock = |held: Option<Waiting>| match held {
                    Some(Waiting::Held(_)) if enabled => None,
                    other => on_clock(other),
                };
                let (around, held, _) = asked(&yard);
                let was_held = held.clone();
                for before in [around, on_its_clock(held)].into_iter().flatten() {
                    assert_eq!(before.holder, None, "{case}: nothing is due yet");
                }
                yard.net.advance().unwrap();
                let (around, held, whose) = asked(&yard);
                if what == What::Deadline && holds == Holds::AtItsPort {
                    // It fails its firing at the next call.
                    for found in [around, on_clock(held)].into_iter().flatten() {
                        assert!(matches!(found.what, DueKind::Try(_)), "{case}");
                        let expected = (nine() + 2 * MINUTE, None);
                        assert_eq!((found.at, found.holder), expected, "{case}");
                    }
                    yard.gate.open();
                    continue;
                }
                assert_eq!(whose, Some(yard.net.id()), "{case}");
                if enabled {
                    assert_eq!(held, was_held, "{case}: whether it is due or not");
                    let holder = holder_of(held.clone().expect("Move holds the till"));
                    assert_eq!(
                        (holder.firing, holder.transition, holder.name.as_str()),
                        (FiringId::new(1), yard.mover, "Move"),
                        "{case}"
                    );
                    assert_eq!(
                        (holder.state, holder.path),
                        (state_of(holds, how), None),
                        "{case}"
                    );
                }
                let held = (!enabled).then(|| on_clock(held));
                let (kind, words) = called(what);
                for (is_around, found) in
                    std::iter::once((true, around)).chain(held.map(|held| (false, held)))
                {
                    let case = format!("{case}, the net around {is_around}");
                    let found = found.unwrap_or_else(|| panic!("{case}: no clock"));
                    assert_eq!((found.at, found.what), (nine() + MINUTE, kind), "{case}");
                    assert_eq!(found.name, "Charge", "{case}");
                    let holder = found.holder.expect("Move holds the till");
                    assert_eq!(
                        (holder.firing, holder.transition, holder.name.as_str()),
                        (FiringId::new(1), yard.mover, "Move"),
                        "{case}"
                    );
                    assert_eq!(holder.state, state_of(holds, how), "{case}");
                    // In the net asked itself, or around it, where no way
                    // down leads.
                    let path = is_around.then(Vec::new);
                    assert_eq!(holder.path, path, "{case}");
                    let said = format!(
                        "waits for the clock: {words}, its net held by firing 1 of transition \
                         \"Move\" of net \"{:?}\", {}",
                        yard.net.id(),
                        lands(how)
                    );
                    if is_around {
                        assert!(found.words.starts_with(&said), "{case}: {}", found.words);
                        assert_eq!(places(&yard.net, &found.path), holds.way(), "{case}");
                    } else {
                        assert_eq!((found.words, found.path), (said, Vec::new()), "{case}");
                    }
                }
                yard.let_go(how);
                let (around, held, _) = asked(&yard);
                for after in [around, on_clock(held)].into_iter().flatten() {
                    assert_eq!(after.holder, None, "{case}: let go");
                }
            }
        }
    }
}

#[test]
fn a_deadline_is_named_with_the_abandoned_function_that_keeps_the_token() {
    let second = Duration::from_secs(1);
    for holds in BY_ITS_TOKEN {
        let mut yard = Yard::with_limit(holds, What::Deadline, second);
        yard.held(How::InFlight);
        yard.abandon(second);
        let found = yard.net.waiting_inside(yard.till()).map(|(found, _)| found);
        let found = on_clock(found).expect("the till's deadline");
        let holder = found.holder.expect("Move's function keeps the till");
        assert!(matches!(found.what, DueKind::Deadline(_)), "{holds:?}");
        assert_eq!(
            (holder.firing, holder.state),
            (FiringId::new(1), HolderState::Keeps),
            "{holds:?}"
        );
        let said = format!(
            "its net held by the function of firing 1 of transition \"Move\" of net \"{:?}\", \
             abandoned when its firing ran out of time, until it returns",
            yard.net.id()
        );
        assert!(found.words.ends_with(&said), "{holds:?}: {}", found.words);
        yard.gate.open();
    }
}

#[test]
fn a_deadline_of_a_firing_whose_transition_is_switched_off_is_named_so_too() {
    let mut yard = Yard::new(Holds::Takes, What::Deadline);
    yard.at_till(|till| {
        let charge = till.transition_named("Charge").unwrap();
        till.switch_off(charge).unwrap();
    });
    yard.held(How::Reserved);
    let found = on_clock(yard.net.waiting()).unwrap();
    assert!(found.switched_off && found.holder.is_some());
    let said = format!(
        "waits for the clock: firing 1 of transition \"Charge\" waits between tries for its \
         transition to be switched on, and reached its net_time_deadline at {SINCE}, its net held \
         by firing 1 of "
    );
    assert!(found.words.starts_with(&said), "{}", found.words);
}

#[test]
fn a_run_that_ends_beside_a_reservation_names_what_waits_in_the_net_it_holds() {
    for holds in BY_ITS_TOKEN {
        for what in DUE {
            for mode in [Mode::Sequential, Mode::Concurrent] {
                for until in [None, Some(nine() + 5 * MINUTE)] {
                    let case = format!("{holds:?}, {what:?}, {mode:?}, {until:?}");
                    let mut yard = Yard::new(holds, what);
                    yard.hold(How::Reserved);
                    if until.is_none() {
                        yard.net.advance().unwrap();
                    }
                    let limits = Limits {
                        until,
                        ..Limits::default()
                    };
                    let summary = drivers::run(&mut yard.net, mode, limits).unwrap();
                    assert!(!summary.quiesced, "{case}");
                    assert_eq!(summary.waiting, yard.net.waiting(), "{case}");
                    let found = on_clock(summary.waiting).unwrap();
                    assert_eq!(
                        (found.at, found.what),
                        (nine() + MINUTE, called(what).0),
                        "{case}"
                    );
                    assert_eq!(found.holder.unwrap().name, "Move", "{case}");
                }
            }
        }
    }
}

/// On a clock that moves, a run beside a reservation that holds a net with
/// something overdue in it ends at once, naming it, rather than sleep for
/// it.
#[test]
fn a_run_on_a_clock_that_moves_does_not_sleep_for_what_waits_in_a_held_net() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let mut yard = Yard::new(Holds::Reads, What::Timed);
        yard.held(How::Reserved);
        yard.net.set_clock_rate(1.0).unwrap();
        let summary = drivers::run(&mut yard.net, mode, Limits::default()).unwrap();
        let found = on_clock(summary.waiting).unwrap();
        assert_eq!(found.holder.unwrap().name, "Move", "{mode:?}");
    }
}

/// A yard on a clock that stands still at nine whose `Look`, `looks` firings
/// of it to reserve, reads the till, which has `what` due a minute on, with
/// `Ring` due `rings` seconds on where given.
fn yard_beside(looks: u32, rings: Option<u64>) -> (Net, TransitionId) {
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::simulated(nine()));
    let bay = b.place_nested::<Net>("Bay");
    b.stepping(bay, Stepping::Passive);
    b.seed(bay, [till(What::Timed)]);
    let go = b.place::<u32>("Go");
    b.seed(go, 0..looks);
    let look = b
        .transition(
            "Look",
            (
                ReadArc::new(bay).named("till"),
                TakeArc::new(go).named("go"),
            ),
            (),
            |_: &Net, _: Lent<u32>| {},
        )
        .waits_for_launch()
        .auto_concurrency(2)
        .id();
    if let Some(seconds) = rings {
        let bells = b.place::<u32>("Bells");
        b.seed(bells, [1]);
        b.transition(
            "Ring",
            (TakeArc::new(bells).named("x"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .timing(Timing::after(Duration::from_secs(seconds)));
    }
    (b.build().unwrap(), look)
}

/// The net the one token of `Bay` carries.
fn inner(net: &Net) -> &Net {
    let bay = net.place_named("Bay").unwrap();
    let token = net.tokens(bay).next().unwrap().0;
    net.nested(bay, token).unwrap()[0].1
}

#[test]
fn what_waits_in_a_held_net_goes_before_what_is_due_later_and_after_what_would_launch() {
    let (mut net, look) = yard_beside(1, Some(90));
    net.fire(look).unwrap();
    let found = on_clock(net.waiting()).unwrap();
    assert_eq!(
        (found.name.as_str(), found.holder),
        ("Ring", None),
        "Charge is held and not yet due"
    );
    net.advance().unwrap();
    let found = on_clock(net.waiting()).unwrap();
    assert_eq!((found.name.as_str(), found.at), ("Charge", nine() + MINUTE));
    assert!(found.holder.is_some());

    let (mut net, look) = yard_beside(1, Some(60));
    net.fire(look).unwrap();
    net.advance().unwrap();
    assert_eq!(net.waiting(), None, "Ring launches");
    let (held, _) = net
        .waiting_inside(inner(&net))
        .expect("the held net says it");
    assert_eq!(holder_of(held).name, "Look");
}

#[test]
fn of_two_firings_that_read_the_token_the_first_listed_is_named() {
    let (mut net, look) = yard_beside(2, None);
    for _ in 0..2 {
        net.fire(look).unwrap();
    }
    net.advance().unwrap();
    let named = |net: &Net| {
        let (found, _) = net.waiting_inside(inner(net)).unwrap();
        let firing = holder_of(found).firing;
        assert_eq!(firing, net.net_held_by(inner(net).id())[0].firing);
        firing
    };
    assert_eq!(named(&net), FiringId::new(1));
    net.cancel(Reservation::Firing(FiringId::new(1))).unwrap();
    assert_eq!(named(&net), FiringId::new(2));
}

/// Of two nets held, the one with the thing due first is named, though the
/// walk comes to it last; and of things due together, the first in the
/// walk.
#[test]
fn of_two_held_nets_the_first_due_is_named() {
    for (seconds, first) in [([60, 30], "Second"), ([30, 30], "First")] {
        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(
            Clock::simulated(nine())
                .rate(1.0)
                .source(petritype::ManualTime::new(nine())),
        );
        let bay = b.place_nested::<Net>("Bay");
        b.stepping(bay, Stepping::Passive);
        let nets = ["First", "Second"].into_iter().zip(seconds);
        let nets: Vec<Net> = nets
            .map(|(name, seconds)| {
                let mut inner = NetBuilder::new();
                inner.exposed();
                let from = inner.place::<u32>("From");
                inner.seed(from, [1]);
                inner
                    .transition(
                        name,
                        (TakeArc::new(from).named("x"),),
                        (),
                        |_: Lent<u32>| {},
                    )
                    .timing(Timing::after(Duration::from_secs(seconds)));
                inner.build().unwrap()
            })
            .collect();
        b.seed(bay, nets);
        let look = b
            .transition(
                "Look",
                (petritype::SurveyArc::new(bay).named("all"),),
                (),
                |_: Vec<&Net>| {},
            )
            .waits_for_launch()
            .id();
        let mut net = b.build().unwrap();
        net.fire(look).unwrap();
        net.advance_by(2 * MINUTE).unwrap();
        let found = on_clock(net.waiting()).unwrap();
        assert_eq!(found.name, first);
        assert_eq!(found.holder.unwrap().name, "Look");
    }
}

/// The till is a subnet of the net whose token is read. `Charge`, timed, is
/// enabled there, in the net asked or in one a step of it enters.
#[test]
fn a_net_inside_the_held_net_says_it_too() {
    for what in [What::Try, What::Timed] {
        inside_the_held_net(what);
    }
}

fn inside_the_held_net(what: What) {
    let mut middle = NetBuilder::new();
    middle.exposed();
    let seat = middle.subnet_place("Till", till(what)).id();
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::simulated(nine()));
    let bay = b.place_nested::<Net>("Bay");
    b.stepping(bay, Stepping::Passive);
    b.seed(bay, [middle.build().unwrap()]);
    let look = b
        .transition("Look", (ReadArc::new(bay).named("till"),), (), |_: &Net| {})
        .waits_for_launch()
        .id();
    let mut net = b.build().unwrap();
    let token = net.tokens(bay.id()).next().unwrap().0;
    net.nested_scope(bay.id(), token, |nets| {
        nets[0].1.subnet_scope(seat, |till| begin(till, what))
    })
    .unwrap()
    .unwrap();
    net.fire(look).unwrap();
    net.advance().unwrap();
    let middle = inner(&net);
    let till = middle.subnet(seat).unwrap();
    for (asked, way) in [(till, &[][..]), (middle, &["Till"])] {
        let (found, whose) = net.waiting_inside(asked).unwrap();
        if what == What::Try {
            let found = on_clock(Some(found.clone())).expect("the try is due");
            assert_eq!(places(asked, &found.path), way);
        } else {
            assert!(matches!(found, Waiting::Held(_)), "{found:?}");
        }
        let holder = holder_of(found);
        assert_eq!(
            (holder.name.as_str(), holder.state),
            ("Look", HolderState::Reads)
        );
        assert_eq!((holder.path, whose), (None, Some(net.id())));
    }
}

/// `Desk`, asked itself: the firing is of the net around it, and the till it
/// holds was in a place of `Desk`.
#[test]
fn the_net_a_token_was_reached_in_through_a_port_says_it_too() {
    for holds in [Holds::TakesThroughPort, Holds::ReadsThroughPort] {
        for how in HOW {
            let mut yard = Yard::new(holds, What::Timed);
            yard.held(how);
            let desk = yard.desk().unwrap();
            let (found, whose) = yard.net.waiting_inside(desk).unwrap();
            let found = on_clock(Some(found)).unwrap();
            assert_eq!(places(desk, &found.path), ["Bay"], "{holds:?}");
            let holder = found.holder.unwrap();
            assert_eq!(holder.state, state_of(holds, how), "{holds:?}");
            assert_eq!((holder.path, whose), (None, Some(yard.net.id())));
            yard.gate.open();
        }
    }
}

/// The firing that holds the net is of a subnet of the net asked: its path
/// leads down to that subnet.
#[test]
fn a_holder_in_a_net_inside_is_named_by_the_way_to_it() {
    let (yard, look) = yard_beside(1, None);
    let mut b = NetBuilder::new();
    b.exposed();
    let seat = b.subnet_place("Yard", yard);
    b.clock(Clock::simulated(nine()));
    let mut net = b.build().unwrap();
    net.subnet_scope(seat.id(), |yard| yard.fire(look).unwrap())
        .unwrap();
    net.advance().unwrap();
    let way = [PathStep::Subnet { place: seat.id() }];
    let holder = on_clock(net.waiting()).unwrap().holder.unwrap();
    assert_eq!(
        (holder.name.as_str(), holder.path),
        ("Look", Some(way.into()))
    );
    let yard = net.subnet(seat.id()).unwrap();
    let (found, whose) = net.waiting_inside(inner(yard)).unwrap();
    assert_eq!(holder_of(found).path, None);
    assert_eq!(whose, Some(yard.id()));
}

/// `Mix`, which has the one thread, reads the net where the next try of
/// `Bake` is due and needs one.
#[test]
fn what_waits_in_a_held_net_goes_before_a_thread_its_holder_has() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut kitchen = NetBuilder::new();
    kitchen.exposed();
    let dough = kitchen.place::<u32>("Dough");
    kitchen.seed(dough, [1]);
    kitchen
        .transition(
            "Bake",
            (TakeArc::new(dough).named("x"),),
            (),
            |_: Lent<u32>| Err::<(), _>(std::io::Error::other("burnt")),
        )
        .tries(2)
        .wait_between_tries(Timing::after(MINUTE));
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::simulated(nine()));
    let bay = b.place_nested::<Net>("Bay");
    b.seed(bay, [kitchen.build().unwrap()]);
    let mix = b
        .transition(
            "Mix",
            (ReadArc::new(bay).named("net"),),
            (),
            move |_: &Net| held.pass(),
        )
        .id();
    let mut net = b.build().unwrap();
    let one = Launch {
        threads: NonZeroUsize::new(1),
        wait: false,
    };
    let token = net.tokens(bay.id()).next().unwrap().0;
    net.nested_scope(bay.id(), token, |nets| {
        let bake = nets[0].1.transition_named("Bake").unwrap();
        nets[0].1.fire_with(bake, Launch::WAIT).unwrap();
    })
    .unwrap();
    net.fire_with(mix, one).unwrap();
    net.advance().unwrap();
    let (found, _) = net.waiting_inside(inner(&net)).unwrap();
    let Waiting::Clock(found) = found else {
        panic!("{found:?}");
    };
    assert_eq!(
        (found.name.as_str(), found.holder.unwrap().name),
        ("Bake", "Mix".to_owned())
    );
    gate.open();
}

/// A net nothing holds says of itself what it says alone.
#[test]
fn a_net_no_firing_holds_is_told_as_it_tells_itself() {
    let mut yard = Yard::new(Holds::Takes, What::Timed);
    assert_eq!(
        yard.net.waiting_inside(yard.till()).map(|(found, _)| found),
        yard.till().waiting()
    );
    assert_eq!(
        yard.net.waiting_inside(&yard.net).map(|(found, _)| found),
        yard.net.waiting()
    );
    yard.held(How::Reserved);
    assert_eq!(
        yard.net.waiting_inside(&yard.net).map(|(found, _)| found),
        yard.net.waiting()
    );
}
