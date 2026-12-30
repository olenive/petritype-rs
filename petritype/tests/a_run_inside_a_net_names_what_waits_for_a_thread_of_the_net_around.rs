//! A run on a net inside another, given an instant to run until, ends there
//! naming what was due by then and waited for a thread that a firing of the
//! net around it had, on either clock (`rules/time.md` 20, 21): a round
//! more would launch nothing. With nothing due by an instant, or given
//! none, it says that it waits for the thread, and has not come to rest
//! (`rules/firing.md` 4), as the net says at any time
//! (`Waiting::Thread`). No test sleeps or polls: the clock
//! stands still, or reads a source moved by hand, and transition functions
//! wait at gates.

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, Limits, Mode, RunSummary};
use petritype::{
    Clock, DueKind, Firing, HeldBackBy, HolderState, Lent, Loan, ManualTime, Net, NetBuilder,
    PathStep, TakeArc, Timing, TransitionBuilder, Waiting,
};

use crate::support;
use support::executors::Pool;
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
        House::with(what, moving, |_| {})
    }

    /// The same, the subnet with what `more` declares too.
    fn with(what: What, moving: bool, more: impl FnOnce(&mut NetBuilder)) -> House {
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
        more(&mut oven);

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

    /// What the subnet waits for while `mix`'s firing has the thread.
    fn for_the_thread(&mut self, mix: &Firing) -> Waiting {
        let around = format!("{:?}", self.net.id());
        let name = if self.what == What::Try {
            "Charge"
        } else {
            "Ring"
        };
        let waiting = self.inside(|oven| oven.waiting());
        let Some(Waiting::Thread(thread)) = &waiting else {
            panic!("{waiting:?}")
        };
        let what = match thread.firing {
            Some(firing) => format!("the next try of firing {firing} of transition {name:?}"),
            None => format!("transition {name:?}"),
        };
        assert_eq!(thread.firing.is_some(), self.what == What::Try);
        assert_eq!(
            thread.words,
            format!(
                "{what} waits for a thread: firing {} of transition \"Mix\" of net {around:?} has \
                 one, until it lands",
                mix.id()
            )
        );
        assert_eq!((thread.name.as_str(), thread.path.len()), (name, 0));
        let holder = &thread.holder;
        assert_eq!(
            (holder.firing, holder.transition, holder.name.as_str()),
            (mix.id(), mix.transition(), "Mix")
        );
        assert_eq!((holder.state, &holder.path), (HolderState::InFlight, &None));
        assert_eq!(self.net.waiting(), None, "the net around waits for nothing");
        waiting.expect("just matched")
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
/// once `Mix` has landed, so the run has not come to rest, and says that it
/// waits for the thread, where it named nothing.
#[test]
fn a_run_inside_with_nothing_due_at_its_instant_says_that_it_waits_for_the_thread() {
    for mode in MODES {
        let mut house = House::new(What::Untimed, true);
        let mix = house.mixing(false, 15);
        let summary = house.run(mode, true);
        let thread = house.for_the_thread(&mix);
        assert_eq!((summary.quiesced, summary.waiting), (false, Some(thread)));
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
            let (_, waits_for) = house.inside(|oven| {
                oven.why_a_run_ends_at(oven.now(), oven.last_piece_of_work())
                    .expect("a choice that can be made")
            });
            let held = &waits_for[0].held_back_by[..];
            let for_a_thread = matches!(held, [HeldBackBy::Thread { .. }]);
            assert_eq!(for_a_thread, !launches, "{what:?}, {threads}: {held:?}");
            assert_eq!(held.is_empty(), launches, "{what:?}, {threads}");
        }
        house.gate.open();
    }
}

/// A net a scope lends reaches no net around it, so no round of a run on
/// the subnet lands `Mix`, its function returned: its thread is in use, and
/// what is due is named still, or `Mix` as the firing that has the thread,
/// until a call on the net around lands it.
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
        let thread = house.for_the_thread(&mix);
        assert_eq!(house.run(mode, false).waiting, Some(thread), "{mode:?}");
        assert_eq!(house.paid(), 0, "{mode:?}");
        house.net.catch_up().unwrap();
        assert!(house.run(mode, true).quiesced, "{mode:?}");
        assert_eq!(house.paid(), 1, "{mode:?}");
    }
}

/// What is firable, or a try due, waits for the thread `Mix` has, and
/// launches once `Mix` has landed: the run, given no instant, ends having
/// nothing it can launch or land, but its net has not quiesced, and it says
/// that it waits for the thread, as the net does. A run once `Mix` has
/// landed launches it and quiesces.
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
                let thread = house.for_the_thread(&mix);
                assert_eq!(
                    (waits.quiesced, waits.waiting, waits.counts.launched),
                    (false, Some(thread), 0),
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

/// `name`, which takes the one token of its own place, `act` its function.
fn doing<'b>(
    b: &'b mut NetBuilder,
    name: &str,
    act: impl Fn() -> std::io::Result<()> + Send + Sync + 'static,
) -> TransitionBuilder<'b> {
    let from = b.place::<u32>(format!("In {name}"));
    b.seed(from, [1]);
    b.transition(
        name,
        (TakeArc::new(from).named("x"),),
        (),
        move |_: Lent<u32>| act(),
    )
}

/// What stands beside `Ring`, which waits for the thread.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Beside {
    /// `Hold`, reserved: it goes first.
    AReservation,
    /// `Later`, due a minute on: it comes after.
    SomethingDueLater,
    /// `Off`, between tries, its transition switched off: it comes after.
    AFiringSwitchedOff,
    /// `Quick`, inline: a run would launch it, so that nothing waits.
    OneThatNeedsNoThread,
    /// The same, in a net inside.
    OneDeeperInside,
}

/// A firing reserved goes before the thread, and the clock and a switch
/// after it; where anything else would launch without the thread, the net
/// waits for nothing.
#[test]
fn what_goes_before_a_launch_that_waits_for_the_thread_and_after_it() {
    for beside in [
        Beside::AReservation,
        Beside::SomethingDueLater,
        Beside::AFiringSwitchedOff,
        Beside::OneThatNeedsNoThread,
        Beside::OneDeeperInside,
    ] {
        let mut house = House::with(What::Untimed, false, |b| match beside {
            Beside::AReservation => {}
            Beside::SomethingDueLater => {
                doing(b, "Later", || Ok(())).timing(Timing::after(secs(60)));
            }
            Beside::AFiringSwitchedOff => {
                doing(b, "Off", || Err(std::io::Error::other("no")))
                    .inline()
                    .tries(2);
            }
            Beside::OneThatNeedsNoThread => {
                doing(b, "Quick", || Ok(())).inline();
            }
            Beside::OneDeeperInside => {
                let mut shelf = NetBuilder::new();
                doing(&mut shelf, "Quick", || Ok(())).inline();
                b.subnet_place("Shelf", shelf.build().unwrap());
            }
        });
        if beside == Beside::AFiringSwitchedOff {
            assert!(house.fire_inside("Off").is_between_tries());
            house.inside(|oven| {
                let off = oven.transition_named("Off").unwrap();
                oven.switch_off(off).unwrap();
            });
        }
        let mix = house.mixing(beside == Beside::AReservation, 0);
        match beside {
            Beside::AReservation => {
                let waiting = house.inside(|oven| oven.waiting());
                assert!(
                    matches!(&waiting, Some(Waiting::Launch(launch)) if launch.name == "Hold"),
                    "{waiting:?}"
                );
            }
            Beside::OneThatNeedsNoThread | Beside::OneDeeperInside => {
                assert_eq!(house.inside(|oven| oven.waiting()), None, "{beside:?}");
            }
            Beside::SomethingDueLater | Beside::AFiringSwitchedOff => {
                house.for_the_thread(&mix);
            }
        }
        house.land(&mix);
        let waiting = house.inside(|oven| oven.waiting());
        assert!(
            !matches!(waiting, Some(Waiting::Thread(_))),
            "{beside:?}: {waiting:?}"
        );
    }
}

/// `Ring` waits too, but a run launches the tries due first, and of them
/// `Second`'s, in the net inside, due before `First`'s.
#[test]
fn the_try_due_first_is_named_before_a_transition_in_a_net_deeper_inside() {
    let tried = |b: &mut NetBuilder, name: &str, wait: u64| {
        let calls = AtomicBool::new(false);
        doing(b, name, move || {
            if calls.swap(true, Ordering::SeqCst) {
                Ok(())
            } else {
                Err(std::io::Error::other("declined"))
            }
        })
        .tries(2)
        .wait_between_tries(Timing::after(secs(wait)));
    };
    let mut house = House::with(What::Untimed, true, |b| {
        tried(b, "First", 5);
        let mut shelf = NetBuilder::new();
        tried(&mut shelf, "Second", 3);
        b.subnet_place("Shelf", shelf.build().unwrap());
    });
    let first = house.fire_inside("First");
    house.returns.next();
    house.net.catch_up().unwrap();
    let (shelf, second) = house.inside(|oven| {
        let shelf = oven.place_named("Shelf").unwrap();
        let second = oven
            .subnet_scope(shelf, |shelf| shelf.fire(None).unwrap())
            .unwrap()
            .expect("Second");
        (shelf, second)
    });
    house.returns.next();
    house.net.catch_up().unwrap();
    assert!(first.is_between_tries() && second.is_between_tries());
    let mix = house.mixing(false, 6);
    let waiting = house.inside(|oven| oven.waiting());
    let Some(Waiting::Thread(thread)) = waiting else {
        panic!("{waiting:?}")
    };
    assert_eq!(
        (thread.name.as_str(), thread.firing, thread.path),
        (
            "Second",
            Some(second.id()),
            vec![PathStep::Subnet { place: shelf }]
        )
    );
    assert!(
        thread
            .words
            .starts_with("the next try of firing 1 of transition \"Second\" waits for a thread: ")
            && thread
                .words
                .ends_with("until it lands (in the net of the subnet place \"Shelf\")"),
        "{}",
        thread.words
    );
    house.land(&mix);
}

/// `Work`, of the subnet itself, has the thread, alone or beside `Mix`, the
/// limit since lowered to one: a run on the subnet would land it and go on,
/// so that the net waits for no thread of a net around.
#[test]
fn a_net_inside_whose_own_firing_has_the_thread_waits_for_none() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut house = House::with(What::Untimed, false, move |b| {
        doing(b, "Work", move || {
            held.pass();
            Ok(())
        })
        .real_time_limit(secs(600));
    });
    house.fire_inside("Work");
    gate.arrivals(1);
    assert_eq!(house.inside(|oven| oven.waiting()), None);
    house.net.set_thread_limit(NonZeroUsize::new(2).unwrap());
    let mix = house.mixing(false, 0);
    house.net.set_thread_limit(NonZeroUsize::MIN);
    assert_eq!(house.inside(|oven| oven.waiting()), None);
    gate.open();
    house.returns.next();
    house.net.catch_up().unwrap();
    house.for_the_thread(&mix);
    house.land(&mix);
}

/// `Slow`'s function, of the net around, abandoned, keeps every launch in
/// the tree back whatever thread is free, so that no answer says that the
/// thread `Mix` has would let `Ring` launch: read from the net around, which
/// lends the subnet nothing, and in a scope.
#[test]
fn a_net_inside_that_an_abandoned_function_holds_up_waits_for_no_thread() {
    let mut oven = NetBuilder::new();
    oven.exposed();
    doing(&mut oven, "Ring", || Ok(()));
    let (hand, mix, slow) = (ManualTime::new(nine()), Gate::new(), Gate::new());
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::real().source(hand.clone()));
    let place = b.subnet_place("Oven", oven.build().unwrap());
    for (name, gate, limit) in [("Mix", &mix, 600), ("Slow", &slow, 5)] {
        let held = gate.clone();
        doing(&mut b, name, move || {
            held.pass();
            Ok(())
        })
        .real_time_limit(secs(limit));
    }
    let mut net = b.build().unwrap();
    net.set_thread_limit(NonZeroUsize::new(2).unwrap());
    for name in ["Mix", "Slow"] {
        let transition = net.transition_named(name).unwrap();
        net.fire(transition).unwrap().expect("named");
    }
    mix.arrivals(1);
    slow.arrivals(1);
    net.set_thread_limit(NonZeroUsize::MIN);
    let waiting = |net: &mut Net| {
        let read = net.subnet(place.id()).unwrap().waiting();
        let lent = net.subnet_scope(place.id(), |oven| oven.waiting()).unwrap();
        assert_eq!(read, lent);
        lent
    };
    assert!(matches!(waiting(&mut net), Some(Waiting::Thread(_))));
    hand.move_on(secs(6));
    net.catch_up().unwrap();
    assert_eq!(net.abandoned().len(), 1, "Slow's");
    assert_eq!(waiting(&mut net), None);
    mix.open();
    slow.open();
}

/// So does an async one, abandoned within a step of its task, which has no
/// thread of the tree's.
#[test]
fn a_net_inside_that_an_abandoned_async_function_holds_up_waits_for_no_thread() {
    let (hand, mix, slow) = (ManualTime::new(nine()), Gate::new(), Gate::new());
    let pool = Pool::new(1);
    let mut oven = NetBuilder::new();
    oven.exposed();
    doing(&mut oven, "Ring", || Ok(()));
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::real().source(hand.clone()));
    let place = b.subnet_place("Oven", oven.build().unwrap());
    let held = mix.clone();
    doing(&mut b, "Mix", move || {
        held.pass();
        Ok(())
    })
    .real_time_limit(secs(600));
    let jobs = b.place::<u32>("Jobs");
    b.seed(jobs, [1]);
    let held = slow.clone();
    b.transition_async(
        "Slow",
        (TakeArc::new(jobs).named("job"),),
        (),
        move |_: Loan<u32>| {
            let held = held.clone();
            async move { held.pass() }
        },
    )
    .real_time_limit(secs(5));
    let mut net = b.build().unwrap();
    net.set_spawner(pool.spawner()).unwrap();
    net.set_thread_limit(NonZeroUsize::MIN);
    for name in ["Mix", "Slow"] {
        let transition = net.transition_named(name).unwrap();
        net.fire(transition).unwrap().expect("named");
    }
    mix.arrivals(1);
    slow.arrivals(1);
    let waiting = |net: &mut Net| net.subnet_scope(place.id(), |oven| oven.waiting()).unwrap();
    assert!(matches!(waiting(&mut net), Some(Waiting::Thread(_))));
    hand.move_on(secs(6));
    net.catch_up().unwrap();
    assert_eq!(net.abandoned().len(), 1, "Slow's");
    assert_eq!(waiting(&mut net), None);
    mix.open();
    slow.open();
}

/// `name` fired in the net `way` leads down to, each step a subnet place, in
/// scopes opened from `net`, and then `then` done there.
fn down<R>(net: &mut Net, way: &[&str], act: &mut dyn FnMut(&mut Net) -> R) -> R {
    match way.split_first() {
        None => act(net),
        Some((step, rest)) => {
            let place = net.place_named(step).unwrap();
            net.subnet_scope(place, |inner| down(inner, rest, act))
                .expect("a subnet")
        }
    }
}

/// Of several firings outside the net that have a thread, the first in the
/// order the tree is walked is named, a net before the nets inside it, each
/// net's own in the order launched, as in the Python library, whichever was
/// launched first. In `house`, `Attic`, `Oven` and `Yard` are subnets in
/// that order; `Ring` waits in `Grill`, a subnet of `Oven`, whose own
/// `Baste` may have a thread too.
#[test]
fn of_several_firings_that_have_a_thread_the_first_in_walk_order_is_named() {
    // Each launch, by the way to its net and its transition, and the one
    // named; the last ones within the scope the question is asked in.
    let attic: (&[&str], &str) = (&["Attic"], "Dust");
    let yard: (&[&str], &str) = (&["Yard"], "Dig");
    let (mix, stir): ((&[&str], &str), _) = ((&[], "Mix"), (&[][..], "Stir"));
    for (launches, baste, named) in [
        (&[yard, attic, mix][..], false, "Mix"),
        (&[yard, stir, mix], false, "Stir"),
        (&[mix, stir], false, "Mix"),
        (&[yard, attic], false, "Dust"),
        (&[yard], false, "Dig"),
        (&[yard], true, "Baste"),
        (&[yard, attic], true, "Dust"),
        (&[], true, "Baste"),
    ] {
        let gate = Gate::new();
        let held = |b: &mut NetBuilder, name: &str| {
            let held = gate.clone();
            doing(b, name, move || {
                held.pass();
                Ok(())
            });
        };
        let subnet = |name: &str| {
            let mut b = NetBuilder::new();
            b.exposed();
            held(&mut b, name);
            b
        };
        let mut oven = subnet("Baste");
        let mut grill = NetBuilder::new();
        grill.exposed();
        doing(&mut grill, "Ring", || Ok(()));
        oven.subnet_place("Grill", grill.build().unwrap());
        let mut b = NetBuilder::new();
        b.exposed();
        b.subnet_place("Attic", subnet("Dust").build().unwrap());
        b.subnet_place("Oven", oven.build().unwrap());
        b.subnet_place("Yard", subnet("Dig").build().unwrap());
        held(&mut b, "Mix");
        held(&mut b, "Stir");
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);
        let fire = |net: &mut Net, name: &str| {
            let transition = net.transition_named(name).unwrap();
            net.fire(transition).unwrap().expect("named");
        };
        let threads = launches.len() + usize::from(baste);
        net.set_thread_limit(NonZeroUsize::new(threads).unwrap());
        for (way, name) in launches {
            down(&mut net, way, &mut |net| fire(net, name));
        }
        let waiting = down(&mut net, &["Oven"], &mut |oven| {
            if baste {
                fire(oven, "Baste");
            }
            down(oven, &["Grill"], &mut |grill| grill.waiting())
        });
        let case = format!("{launches:?}, baste {baste}");
        let Some(Waiting::Thread(thread)) = waiting else {
            panic!("{case}: {waiting:?}")
        };
        assert_eq!(thread.name, "Ring", "{case}");
        assert_eq!(thread.holder.name, named, "{case}");
        assert_eq!(thread.holder.path, None, "{case}: no way down");
        assert!(
            thread.words.contains(&format!("transition {named:?}")),
            "{case}: {}",
            thread.words
        );
        gate.open();
        returns.take(threads);
    }
}

/// Nets that tokens carry stand in the order their tokens arrived, after
/// those of the places declared before theirs: `Lots` comes after the subnet
/// `Attic` and before `Oven`, where `Ring` waits. The answer is the same
/// read from outside, without a scope.
#[test]
fn a_net_a_token_carries_stands_where_its_token_arrived() {
    for (fired, named) in [
        (&["Lots 1", "Lots 0"][..], "Dig 0"),
        (&["Lots 1"], "Dig 1"),
        (&["Yard", "Lots 1"], "Dig 1"),
        (&["Lots 0", "Attic"], "Dust"),
    ] {
        let gate = Gate::new();
        let held = |name: &str| {
            let held = gate.clone();
            let mut b = NetBuilder::new();
            b.exposed();
            doing(&mut b, name, move || {
                held.pass();
                Ok(())
            });
            b.build().unwrap()
        };
        let mut oven = NetBuilder::new();
        oven.exposed();
        doing(&mut oven, "Ring", || Ok(()));
        let mut b = NetBuilder::new();
        b.exposed();
        b.subnet_place("Attic", held("Dust"));
        let lots = b.place_nested::<Net>("Lots");
        b.seed(lots, [held("Dig 0"), held("Dig 1")]);
        let oven = b.subnet_place("Oven", oven.build().unwrap());
        b.subnet_place("Yard", held("Mow"));
        let mut net = b.build().unwrap();
        net.set_thread_limit(NonZeroUsize::new(fired.len()).unwrap());
        let returns = Returns::of(&mut net);
        let fire = |net: &mut Net| {
            let (only, _) = net.transitions().next().unwrap();
            net.fire(only).unwrap().expect("named");
        };
        let tokens: Vec<_> = net.tokens(lots.id()).map(|(token, _)| token).collect();
        for at in fired {
            match at.strip_prefix("Lots ") {
                Some(which) => net
                    .nested_scope(lots.id(), tokens[which.parse::<usize>().unwrap()], |nets| {
                        fire(&mut *nets[0].1);
                    })
                    .unwrap(),
                None => down(&mut net, &[at], &mut |inner| fire(inner)),
            }
        }
        let read = net.subnet(oven.id()).unwrap().waiting();
        assert_eq!(down(&mut net, &["Oven"], &mut |oven| oven.waiting()), read);
        let Some(Waiting::Thread(thread)) = read else {
            panic!("{fired:?}: {read:?}")
        };
        assert_eq!(thread.holder.name, named, "{fired:?}");
        gate.open();
        returns.take(fired.len());
    }
}
