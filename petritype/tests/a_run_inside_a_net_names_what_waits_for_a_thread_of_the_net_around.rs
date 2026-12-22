//! A run on a net inside another, given an instant to run until, ends there
//! naming what was due by then and waited for a thread that a firing of the
//! net around it had, on either clock (`rules/time.md` 20, 21): a round
//! more would launch nothing. One given no instant that ends so has not
//! come to rest (`rules/firing.md` 4). No test sleeps or polls: the clock
//! stands still, or reads a source moved by hand, and transition functions
//! wait at gates.

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, Limits, Mode, RunSummary};
use petritype::{
    Clock, DueKind, Firing, Lent, ManualTime, Net, NetBuilder, TakeArc, Timing, Waiting,
};

mod support;
use support::gate::{Gate, Returns, patiently};

const MODES: [Mode; 2] = [Mode::Sequential, Mode::Concurrent];

/// 2026-12-12T09:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + secs(1_797_066_000)
}

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// What waits for a thread in the subnet `Oven`.
#[derive(Debug, Clone, Copy, PartialEq)]
enum What {
    /// `Charge`'s second try, due 10 seconds past nine, its first declined.
    Try,
    /// `Ring`, due 10 seconds past nine.
    Timed,
    /// `Ring`, not timed, from the first.
    Untimed,
    /// `Ring`, not timed, with no token to take.
    Nothing,
}

/// The net around, whose `Mix` waits at a gate, and its subnet `Oven`, run
/// on its own, beside `Hold`, which waits for its launch.
struct House {
    net: Net,
    what: What,
    hand: ManualTime,
    moving: bool,
    gate: Gate,
    returns: Returns,
}

impl House {
    fn new(what: What, moving: bool) -> House {
        let mut oven = NetBuilder::new();
        oven.exposed();
        let from = oven.place::<u32>("From");
        let paid = oven.place::<u32>("Paid");
        if what != What::Nothing {
            oven.seed(from, [7]);
        }
        let tried = AtomicBool::new(what != What::Try);
        let mut waits = oven.transition(
            if what == What::Try { "Charge" } else { "Ring" },
            (TakeArc::new(from).named("one"),),
            (paid.named("paid").passing_on("one"),),
            move |one: Lent<u32>| {
                if tried.swap(true, Ordering::SeqCst) {
                    Ok((one.pass_on(),))
                } else {
                    Err(std::io::Error::other("declined"))
                }
            },
        );
        match what {
            What::Try => {
                waits.tries(2).wait_between_tries(Timing::after(secs(10)));
            }
            What::Timed => {
                waits.timing(Timing::after(secs(10)));
            }
            What::Untimed | What::Nothing => {}
        }
        let calls = oven.place::<u32>("Calls");
        oven.seed(calls, [1]);
        oven.transition(
            "Hold",
            (TakeArc::new(calls).named("call"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .waits_for_launch();

        let (hand, gate) = (ManualTime::new(nine()), Gate::new());
        let mut b = NetBuilder::new();
        b.exposed();
        let clock = Clock::simulated(nine()).source(hand.clone());
        b.clock(if moving { clock.rate(1.0) } else { clock });
        b.subnet_place("Oven", oven.build().unwrap());
        let jobs = b.place::<u32>("Jobs");
        b.seed(jobs, [1]);
        let held = gate.clone();
        b.transition(
            "Mix",
            (TakeArc::new(jobs).named("job"),),
            (),
            move |_: Lent<u32>| held.pass(),
        )
        .real_time_limit(secs(600));
        let mut net = b.build().unwrap();
        net.set_thread_limit(NonZeroUsize::MIN);
        let returns = Returns::of(&mut net);
        House {
            net,
            what,
            hand,
            moving,
            gate,
            returns,
        }
    }

    /// `act` on the subnet.
    fn inside<R>(&mut self, act: impl FnOnce(&mut Net) -> R) -> R {
        let oven = self.net.place_named("Oven").unwrap();
        self.net.subnet_scope(oven, act).expect("the subnet")
    }

    /// The firing of `name` in the subnet.
    fn fire_inside(&mut self, name: &str) -> Firing {
        self.inside(|oven| {
            let transition = oven.transition_named(name).unwrap();
            oven.fire(transition).unwrap().expect("named")
        })
    }

    /// `Hold` reserved, or switched off so that no run reserves it; `Charge`
    /// left between its tries, where the subnet has it; `Mix` launched into
    /// the one thread; and `seconds` past nine.
    fn mixing(&mut self, reserved: bool, seconds: u64) -> Firing {
        if reserved {
            assert!(self.fire_inside("Hold").is_reserved());
        } else {
            self.inside(|oven| {
                let hold = oven.transition_named("Hold").unwrap();
                oven.switch_off(hold).unwrap();
            });
        }
        if self.what == What::Try {
            let charge = self.fire_inside("Charge");
            self.returns.next();
            self.net.catch_up().unwrap();
            assert!(charge.is_between_tries());
        }
        let mix = self.net.transition_named("Mix").unwrap();
        let mix = self.net.fire(mix).unwrap().expect("named");
        self.gate.arrivals(1);
        if self.moving {
            self.hand.move_on(secs(seconds));
        } else {
            self.net.advance_by(secs(seconds)).unwrap();
        }
        mix
    }

    /// A run on the subnet in `mode`, until 15 seconds past nine where
    /// `until`.
    fn run(&mut self, mode: Mode, until: bool) -> RunSummary {
        let limits = Limits {
            until: until.then(|| nine() + secs(15)),
            ..Limits::default()
        };
        patiently("the run", &mut self.net, move |net| {
            let oven = net.place_named("Oven").unwrap();
            net.subnet_scope(oven, |oven| drivers::run(oven, mode, limits))
                .expect("the subnet")
        })
        .unwrap()
    }

    fn paid(&mut self) -> usize {
        self.inside(|oven| oven.count(oven.place_named("Paid").unwrap()))
    }

    /// `Mix` let go, returned and landed.
    fn land(&mut self, mix: &Firing) {
        self.gate.open();
        self.returns.next();
        self.net.catch_up().unwrap();
        assert!(mix.outcome().is_some());
    }
}

/// `Mix` has the one thread as the run ends at its instant: what has been
/// due since 10 seconds past nine is named, on a clock that moves as on one
/// that stands still, beside a reservation or not. On one that moves the
/// run ended as a limit ends it, naming nothing.
#[test]
fn a_run_inside_names_at_until_what_waited_for_the_thread_of_the_net_around() {
    for mode in MODES {
        for what in [What::Try, What::Timed] {
            for reserved in [false, true] {
                for moving in [false, true] {
                    let case = format!("{mode:?}, {what:?}, {reserved}, moving {moving}");
                    let mut house = House::new(what, moving);
                    let mix = house.mixing(reserved, if moving { 15 } else { 10 });
                    let summary = house.run(mode, true);
                    assert!(mix.outcome().is_none(), "{case}: it waited for no landing");
                    assert!(!summary.quiesced, "{case}");
                    let clock = match summary.waiting {
                        Some(Waiting::Launch(launch)) if reserved => {
                            assert_eq!(launch.name, "Hold", "{case}");
                            launch.clock
                        }
                        Some(Waiting::Clock(clock)) if !reserved => Some(clock),
                        other => panic!("{case}: {other:?}"),
                    }
                    .expect("the clock");
                    let said = if what == What::Try {
                        assert!(matches!(clock.what, DueKind::Try(_)), "{case}");
                        format!(
                            "the next try of firing {} of transition \"Charge\" has been due",
                            u8::from(reserved) + 1
                        )
                    } else {
                        assert_eq!(clock.what, DueKind::Fire, "{case}");
                        "transition \"Ring\" has been due to fire".to_owned()
                    };
                    assert_eq!(clock.at, nine() + secs(10), "{case}");
                    assert_eq!(
                        clock.words,
                        format!("waits for the clock: {said} since 2026-12-12T09:00:10.000Z"),
                        "{case}"
                    );
                    assert_eq!(house.paid(), 0, "{case}");
                    house.gate.open();
                }
            }
        }
    }
}

/// `Ring`, not timed, waits for the thread: nothing is due, and it launches
/// once `Mix` has landed, so the run has not come to rest, and names
/// nothing.
#[test]
fn a_run_inside_with_nothing_due_that_waits_for_the_thread_ends_as_a_limit_ends_it() {
    for mode in MODES {
        let mut house = House::new(What::Untimed, true);
        house.mixing(false, 15);
        let summary = house.run(mode, true);
        assert_eq!((summary.quiesced, summary.waiting), (false, None));
        assert_eq!(house.paid(), 0, "{mode:?}");
        house.gate.open();
    }
}

/// With a second thread the run launches what is due, and quiesces.
#[test]
fn a_run_inside_whose_limit_leaves_a_thread_launches_what_is_due() {
    for mode in MODES {
        for what in [What::Try, What::Timed] {
            let mut house = House::new(what, true);
            house.mixing(false, 15);
            house.net.set_thread_limit(NonZeroUsize::new(2).unwrap());
            let summary = house.run(mode, true);
            assert_eq!((summary.quiesced, summary.waiting), (true, None));
            assert_eq!(house.paid(), 1, "{mode:?}, {what:?}");
            house.gate.open();
        }
    }
}

/// What is due is left so whether or not a thread is to be had for it: with
/// a second one, a round more would launch it.
#[test]
fn what_is_left_due_says_whether_a_free_thread_would_launch_it() {
    for what in [What::Try, What::Timed] {
        let mut house = House::new(what, true);
        house.mixing(false, 10);
        for (threads, launches) in [(1, false), (2, true), (1, false)] {
            house
                .net
                .set_thread_limit(NonZeroUsize::new(threads).unwrap());
            let found = house.inside(|oven| {
                oven.waiting_left_due(oven.now(), oven.last_piece_of_work())
                    .expect("a choice that can be made")
            });
            let more = found.map(|(_, more)| more);
            assert_eq!(more, Some(launches), "{what:?}, {threads}");
        }
        house.gate.open();
    }
}

/// A net a scope lends reaches no net around it, so no round of a run on
/// the subnet lands `Mix`, its function returned: its thread is in use, and
/// what is due is named still, until a call on the net around lands it.
#[test]
fn a_firing_of_the_net_around_keeps_its_thread_until_a_call_there_lands_it() {
    for mode in MODES {
        let mut house = House::new(What::Timed, true);
        let mix = house.mixing(false, 15);
        house.gate.open();
        house.returns.next();
        let summary = house.run(mode, true);
        assert!(mix.outcome().is_none(), "{mode:?}: the run cannot land it");
        assert!(
            matches!(summary.waiting, Some(Waiting::Clock(ref clock)) if clock.name == "Ring"),
            "{mode:?}: {:?}",
            summary.waiting
        );
        assert_eq!(house.paid(), 0, "{mode:?}");
        house.net.catch_up().unwrap();
        assert!(house.run(mode, true).quiesced, "{mode:?}");
        assert_eq!(house.paid(), 1, "{mode:?}");
    }
}

/// What is firable, or a try due, waits for the thread `Mix` has, and
/// launches once `Mix` has landed: the run, given no instant, ends having
/// nothing it can launch or land, but its net has not quiesced, where it
/// said it had. It names nothing. A run once `Mix` has landed launches it
/// and quiesces.
#[test]
fn a_run_inside_given_no_instant_that_waits_for_the_thread_has_not_come_to_rest() {
    for mode in MODES {
        for what in [What::Try, What::Timed, What::Untimed] {
            for moving in [false, true] {
                let case = format!("{mode:?}, {what:?}, moving {moving}");
                let mut house = House::new(what, moving);
                let mix = house.mixing(false, 10);
                let waits = house.run(mode, false);
                assert!(mix.outcome().is_none(), "{case}");
                assert_eq!(house.paid(), 0, "{case}");
                assert_eq!(
                    (waits.quiesced, waits.waiting, waits.counts.launched),
                    (false, None, 0),
                    "{case}"
                );
                house.land(&mix);
                let rests = house.run(mode, false);
                assert_eq!((rests.quiesced, rests.waiting), (true, None), "{case}");
                assert_eq!(house.paid(), 1, "{case}");
            }
        }
    }
}

/// With nothing firable in it, the subnet quiesces though the net around
/// has the thread.
#[test]
fn a_run_inside_with_nothing_firable_quiesces_though_the_net_around_has_the_thread() {
    for mode in MODES {
        let mut house = House::new(What::Nothing, false);
        house.mixing(false, 0);
        let summary = house.run(mode, false);
        assert_eq!(
            (summary.quiesced, summary.waiting),
            (true, None),
            "{mode:?}"
        );
        house.gate.open();
    }
}
