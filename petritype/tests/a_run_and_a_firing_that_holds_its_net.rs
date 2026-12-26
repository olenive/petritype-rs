//! A run and a firing of a net around that holds the net it runs
//! (`rules/time.md` 21, `rules/nets-inside-nets.md` 5, 20). Python's run of a
//! net inside sleeps while a firing around takes hold of that net, and looks
//! again then. Here neither can come to the other: a scope lends no net a
//! firing holds, by a token taken or read or at a port, reserved or between
//! tries, so no run begins there; and while a run goes in a net a scope lends,
//! the net around is borrowed, so that nothing launches there
//! (`tests/ui/fail_a_run_in_a_net_inside_borrows_the_net_around.rs`). What a
//! run can meet is a firing it launched itself taking hold of a net inside
//! the one it runs: it wakes for that firing's next try, and for what was due
//! in the net held once it is let go, two holding firings alike.

use crate::support;

use std::sync::atomic::{AtomicBool, Ordering};

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    Clock, Event, Lent, Net, NetBuilder, NetError, PlaceRef, ReadArc, Reservation, Stepping,
    TakeArc, Timing,
};
use support::held::{MINUTE, nine};

/// How `Tend` holds the level.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Holds {
    TakesItsToken,
    ReadsItsToken,
    ReadsAtItsPort,
    TakesAtItsPort,
    PutsAtItsPort,
}

const HOLDS: [Holds; 5] = [
    Holds::TakesItsToken,
    Holds::ReadsItsToken,
    Holds::ReadsAtItsPort,
    Holds::TakesAtItsPort,
    Holds::PutsAtItsPort,
];

impl Holds {
    fn by_token(self) -> bool {
        matches!(self, Holds::TakesItsToken | Holds::ReadsItsToken)
    }

    /// Whether `Watch`, which reads, may hold the level beside `Tend`.
    fn shares(self) -> bool {
        !matches!(self, Holds::TakesItsToken | Holds::TakesAtItsPort)
    }
}

/// `Grind`, timed, due 2 minutes after nine, in the level or, `deep`, in
/// the net of its subnet `Cellar`; `Door`, a port of the level.
fn level(deep: bool) -> Net {
    let grinding = |b: &mut NetBuilder| {
        let sacks = b.place::<u32>("Sacks");
        b.seed(sacks, [1]);
        b.transition(
            "Grind",
            (TakeArc::new(sacks).named("sack"),),
            (),
            |_: Lent<u32>| (),
        )
        .inline()
        .timing(Timing::after(2 * MINUTE));
    };
    let mut b = NetBuilder::new();
    if deep {
        let mut cellar = NetBuilder::new();
        grinding(&mut cellar);
        b.subnet_place("Cellar", cellar.build().expect("a cellar"));
    } else {
        grinding(&mut b);
    }
    let door = b.place::<u32>("Door");
    b.port(door);
    b.seed(door, [1]);
    b.build().expect("a level")
}

/// `Tend`, due a minute after nine, its first try declined and the next a
/// minute later, and `Watch`, declared before it, which reads where `Tend`
/// holds the level and waits for its launch. A clock that stands still.
fn mill(holds: Holds, deep: bool) -> Net {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let days = b.place::<u32>("Days");
    b.seed(days, [1]);
    let nights = b.place::<u32>("Nights");
    b.seed(nights, [1]);
    let from = |place: PlaceRef<u32>| TakeArc::new(place).named("time");
    let tried = AtomicBool::new(false);
    let declines = move || {
        if tried.swap(true, Ordering::SeqCst) {
            Ok(())
        } else {
            Err(std::io::Error::other("declined"))
        }
    };
    let mut tend = if holds.by_token() {
        let levels = b.place_nested::<Net>("Levels");
        b.seed(levels, [level(deep)]);
        b.transition(
            "Watch",
            (ReadArc::new(levels).named("level"), from(nights)),
            (),
            |_: &Net, _: Lent<u32>| (),
        )
        .waits_for_launch();
        if holds == Holds::TakesItsToken {
            b.transition(
                "Tend",
                (TakeArc::new(levels).named("level"), from(days)),
                (levels.named("out").passing_on("level"),),
                move |level: Lent<Net>, _: Lent<u32>| declines().map(|()| (level.pass_on(),)),
            )
        } else {
            b.transition(
                "Tend",
                (ReadArc::new(levels).named("level"), from(days)),
                (),
                move |_: &Net, _: Lent<u32>| declines(),
            )
        }
    } else {
        let place = b.subnet_place("Level", level(deep));
        b.stepping(place, Stepping::TakeTurns);
        let door = b.port_of::<u32>(place, "Door");
        b.transition(
            "Watch",
            (ReadArc::new(door).named("door"), from(nights)),
            (),
            |_: &u32, _: Lent<u32>| (),
        )
        .waits_for_launch();
        match holds {
            Holds::ReadsAtItsPort => b.transition(
                "Tend",
                (ReadArc::new(door).named("door"), from(days)),
                (),
                move |_: &u32, _: Lent<u32>| declines(),
            ),
            Holds::TakesAtItsPort => b.transition(
                "Tend",
                (TakeArc::new(door).named("door"), from(days)),
                (),
                move |_: Lent<u32>, _: Lent<u32>| declines(),
            ),
            _ => b.transition(
                "Tend",
                (from(days),),
                (door.named("door"),),
                move |day: Lent<u32>| declines().map(|()| (*day,)),
            ),
        }
    };
    tend.inline()
        .timing(Timing::after(MINUTE))
        .tries(2)
        .wait_between_tries(Timing::after(MINUTE));
    let mut net = b.build().expect("a mill");
    // On once a test has it hold the level.
    let watch = net.transition_named("Watch").expect("declared");
    net.switch_off(watch).expect("declared");
    net
}

/// `Watch`, reserved, holds the level.
fn watch(net: &mut Net) {
    let watch = net.transition_named("Watch").expect("declared");
    net.switch_on(watch).expect("declared");
    assert!(
        net.fire(watch)
            .expect("enabled")
            .expect("named")
            .is_reserved()
    );
}

/// The scope that would lend the level, for a run there.
fn refused(net: &mut Net, holds: Holds, token: petritype::TokenId) -> NetError {
    let run = |level: &mut Net| drop(drivers::run(level, Mode::Concurrent, Limits::default()));
    if holds.by_token() {
        let levels = net.place_named("Levels").expect("declared");
        net.nested_scope(levels, token, |nets| run(&mut *nets[0].1))
            .expect_err("held")
    } else {
        let level = net.place_named("Level").expect("declared");
        net.subnet_scope(level, run).expect_err("held")
    }
}

/// While `Tend` is between tries, and while `Watch` is reserved, before it
/// or alone, no run goes in the level.
#[test]
fn no_run_begins_in_a_net_a_firing_holds() {
    for holds in HOLDS {
        for (tends, watches) in [(true, false), (false, true), (true, true)] {
            if watches && tends && !holds.shares() {
                continue;
            }
            let case = format!("{holds:?}, Tend {tends}, Watch {watches}");
            let mut net = mill(holds, false);
            let token = net
                .place_named("Levels")
                .and_then(|levels| net.tokens(levels).next().map(|(token, _)| token))
                .unwrap_or(petritype::TokenId::new(0));
            if watches {
                watch(&mut net);
            }
            if tends {
                net.advance_by(MINUTE).expect("nothing is due sooner");
                let tend = net.transition_named("Tend").expect("declared");
                let firing = net.fire(tend).expect("due").expect("named");
                assert!(firing.is_between_tries(), "{case}");
                assert_eq!(net.next_try_wake(), Some(nine() + 2 * MINUTE), "{case}");
            }
            let refused = refused(&mut net, holds, token);
            let as_expected = match holds {
                Holds::TakesItsToken if tends => matches!(refused, NetError::NoSuchToken { .. }),
                Holds::TakesItsToken | Holds::ReadsItsToken => {
                    matches!(refused, NetError::BeingRead { .. })
                }
                _ => matches!(refused, NetError::SubnetHeld { .. }),
            };
            assert!(as_expected, "{case}: {refused}");
        }
    }
}

/// A run launches `Tend` a minute in, which takes hold of the level, wakes
/// for its next try, and fires `Grind` there, due at that instant, once the
/// try has landed; where `Watch` holds the level too, once `Watch` is cancelled.
#[test]
fn a_run_wakes_for_the_next_try_of_its_own_firing_that_holds_a_net_inside() {
    for holds in HOLDS {
        for deep in [false, true] {
            for mode in [Mode::Sequential, Mode::Concurrent] {
                for watched in [false, true] {
                    if watched && !holds.shares() {
                        continue;
                    }
                    let case = format!("{holds:?}, deep {deep}, {mode:?}, Watch {watched}");
                    let mut net = mill(holds, deep);
                    if watched {
                        watch(&mut net);
                    }
                    net.record_events(true);
                    let limits = Limits {
                        until: Some(nine() + 10 * MINUTE),
                        ..Limits::default()
                    };
                    let ran = drivers::run(&mut net, mode, limits);
                    let ran = ran.unwrap_or_else(|error| panic!("{case}: {error}"));
                    let tried = net.drain_events().find_map(|event| match event {
                        Event::TryLaunched { launched_at, .. } => Some(launched_at),
                        _ => None,
                    });
                    assert_eq!(tried, Some(nine() + 2 * MINUTE), "{case}");
                    let landed = if watched { 1 } else { 2 };
                    assert_eq!(ran.counts.landed, landed, "{case}: {ran:?}");
                    if watched {
                        let watch = net.transition_named("Watch").expect("declared");
                        net.cancel(Reservation::Oldest(watch)).expect("reserved");
                        let ran = drivers::run(&mut net, mode, Limits::default());
                        assert_eq!(ran.expect("it runs").counts.landed, 1, "{case}");
                    }
                }
            }
        }
    }
}
