//! A run's summary says why the run ended: every reason that the run knows to
//! hold, the primary first, and everything it waits for with what holds it
//! back, in one fixed order (`rules/firing.md` 36). The nets are said to be at
//! rest exactly where that is among the reasons.
//!
//! `r` and a number in a test's name is the row, in the report on how runs
//! end, of the ending it holds. The Python library's tests of the same names
//! begin with `p`. The outermost net is a yard on a clock that reads 09:00, and
//! each car is a token that carries a net. Nothing waits by time: a function
//! waits at a gate, and the source of real time is moved by hand.

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, DriverError, Limits, Mode, RunSignal, RunSummary};
use petritype::{
    Clock, DueKind, EndReason, ExternalState, Guard, HeldBackBy, HolderState, HorizonForRunsInside,
    Lent, Loan, ManualTime, Net, NetBuilder, NotFiredHere, PassOn, PathStep, PlaceId, PlaceRef,
    ReadArc, SurveyArc, TakeArc, Timing, TransitionBuilder, WaitedFor, WaitedForKind, Waiting,
};

use EndReason::{
    AtRest, HorizonReached, InstantReached, LaunchLimitReached, Stopped, Waiting as Waits,
};

use crate::support;
use support::executors::Pool;
use support::gate::{Gate, Returns, patiently};

const MODES: [Mode; 2] = [Mode::Sequential, Mode::Concurrent];
const MINUTE: Duration = Duration::from_secs(60);

/// 2027-01-15T09:00:00Z and `minutes` more.
fn at(minutes: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_799_971_200 + 9 * 3_600 + 60 * minutes)
}

fn after(minutes: u32) -> Timing {
    Timing::after(MINUTE * minutes)
}

fn until(minutes: u64) -> Limits {
    Limits {
        until: Some(at(minutes)),
        ..Limits::default()
    }
}

/// `name`, inline, which takes the one token of a place of its own.
fn fire<'b>(b: &'b mut NetBuilder, name: &str) -> TransitionBuilder<'b> {
    let own = b.place::<u32>(format!("Bells of {name}"));
    b.seed(own, [1]);
    let mut work = b.transition(name, (TakeArc::new(own).named("x"),), (), |_: Lent<u32>| {});
    work.inline();
    work
}

fn timed(b: &mut NetBuilder, name: &str, minutes: u32) {
    fire(b, name).timing(after(minutes));
}

fn reserving(b: &mut NetBuilder, name: &str) {
    fire(b, name).waits_for_launch();
}

/// `name`, whose every try is declined and whose second is due `minutes` on.
fn declining<'b>(b: &'b mut NetBuilder, name: &str, minutes: u32) -> TransitionBuilder<'b> {
    let orders = b.place::<u32>(format!("{name} orders"));
    b.seed(orders, [1]);
    let order = (TakeArc::new(orders).named("x"),);
    let mut work = b.transition(name, order, (), |_: Lent<u32>| {
        Err::<(), _>(std::io::Error::other("declined"))
    });
    work.tries(2).inline().wait_between_tries(after(minutes));
    work
}

/// `Inspect`, once reserved, reads the tool that `Grind`, declared by the
/// caller's `more`, would take.
fn shared_tool(
    b: &mut NetBuilder,
    takers: &[&str],
    more: impl Fn(&mut TransitionBuilder<'_>),
) -> PlaceRef<u32> {
    let tools = b.place::<u32>("Tools");
    let looks = b.place::<u32>("Looks");
    b.seed(tools, [1]);
    b.seed(looks, [1]);
    let arcs = (
        ReadArc::new(tools).named("tool"),
        TakeArc::new(looks).named("look"),
    );
    let mut inspect = b.transition("Inspect", arcs, (), |_: &u32, _: Lent<u32>| {});
    inspect.waits_for_launch();
    more(&mut inspect);
    for &taker in takers {
        let tool = (TakeArc::new(tools).named("tool"),);
        let mut grind = b.transition(taker, tool, (), |_: Lent<u32>| {});
        grind.inline();
        more(&mut grind);
    }
    tools
}

/// A net that everyone may write to, of what `declare` adds.
fn inner(declare: impl FnOnce(&mut NetBuilder)) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    declare(&mut b);
    b.build().expect("a net")
}

/// The same, outermost, on a simulated clock at 09:00 that runs at `rate`.
fn net_of(rate: f64, source: &ManualTime, declare: impl FnOnce(&mut NetBuilder)) -> Net {
    inner(|b| {
        b.clock(Clock::simulated(at(0)).rate(rate).source(source.clone()));
        declare(b);
    })
}

fn still(declare: impl FnOnce(&mut NetBuilder)) -> Net {
    net_of(0.0, &ManualTime::new(at(0)), declare)
}

/// Fires `name` of `net`, launched, reserved or between its tries.
fn begin(net: &mut Net, name: &str) -> petritype::Firing {
    let transition = net.transition_named(name).expect("a transition");
    net.fire(transition).expect("it fires").expect("named")
}

fn run(net: &mut Net, mode: Mode, limits: Limits) -> RunSummary {
    drivers::run(net, mode, limits).expect("it runs")
}

/// What a run that goes on until stopped gives, stopped before its first
/// round.
fn stopped_at_once(net: &mut Net, mode: Mode) -> RunSummary {
    let signal = RunSignal::new();
    signal.stop();
    drivers::run_indefinitely(net, mode, None, &signal, |_| {}).expect("it runs")
}

/// Token `number`, counted from 1, of the place `place`.
fn token(net: &Net, place: &str, number: usize) -> (petritype::PlaceId, petritype::TokenId) {
    let place = net.place_named(place).expect("a place");
    (place, net.tokens(place).nth(number - 1).expect("a token").0)
}

/// `act` on the net of car `number`, counted from 1.
fn in_car<R>(net: &mut Net, number: usize, act: impl FnOnce(&mut Net) -> R) -> R {
    let (cars, car) = token(net, "Cars", number);
    net.nested_scope(cars, car, |nets| act(nets[0].1))
        .expect("a car nothing holds")
}

fn place_name(net: &Net, place: PlaceId) -> String {
    let mut places = net.places();
    let (_, info) = places.find(|(id, _)| *id == place).expect("a place");
    info.name.to_owned()
}

type Said = (
    &'static str,
    Option<String>,
    Option<u64>,
    Option<u64>,
    Vec<String>,
    Vec<&'static str>,
);

/// Each thing named, as `(what is due or its kind, its transition, its
/// firing's id, the minute past nine of its instant, the places on the way
/// down from `outermost`, what holds it back)`.
fn names(outermost: &Net, summary: &RunSummary) -> Vec<Said> {
    let each = |each: &WaitedFor| {
        let kind = match each.what {
            Some(DueKind::Fire) => "fire",
            Some(DueKind::Recheck) => "recheck",
            Some(DueKind::Try(_)) => "try",
            Some(DueKind::Deadline(_)) => "deadline",
            None => each.kind.name(),
            other => panic!("{other:?}"),
        };
        let past = |instant: SystemTime| instant.duration_since(at(0)).expect("past nine");
        let mut net = Some(outermost);
        let mut places = Vec::new();
        for step in &each.path {
            let around = net.expect("a net on the way");
            places.push(place_name(around, step.place()));
            net = match step {
                PathStep::Subnet { place } => around.subnet(*place),
                PathStep::Token { place, token, net } => {
                    around.nested(*place, *token).and_then(|nets| {
                        nets.into_iter()
                            .find(|(name, _)| name == net)
                            .map(|(_, net)| net)
                    })
                }
                other => panic!("{other:?}"),
            };
        }
        (
            kind,
            each.name.clone(),
            each.firing.map(petritype::FiringId::get),
            each.at.map(|at| past(at).as_secs() / 60),
            places,
            each.held_back_by.iter().map(held).collect(),
        )
    };
    summary.waits_for.iter().map(each).collect()
}

fn held(by: &HeldBackBy) -> &'static str {
    match by {
        HeldBackBy::HeldNet { .. } => "held_net",
        HeldBackBy::Token { .. } => "token",
        HeldBackBy::Thread { .. } => "thread",
        HeldBackBy::NotFiredHere { why, .. } => why.name(),
        HeldBackBy::Outranked { .. } => "outranked",
        HeldBackBy::AbandonedFunction { .. } => "abandoned_function",
        HeldBackBy::SwitchedOff => "switched_off",
        other => panic!("{other:?}"),
    }
}

/// One thing named, as [`names`] has it.
fn said(
    kind: &'static str,
    transition: impl Into<Option<&'static str>>,
    firing: impl Into<Option<u64>>,
    minute: impl Into<Option<u64>>,
    path: &[&str],
    held_back_by: &[&'static str],
) -> Said {
    (
        kind,
        transition.into().map(str::to_owned),
        firing.into(),
        minute.into(),
        path.iter().map(|&place| place.to_owned()).collect(),
        held_back_by.to_vec(),
    )
}

/// Asserts the reasons and the names of `summary`, and what holds of every
/// summary of a run that did not fail.
#[track_caller]
fn assert_told(outermost: &Net, summary: &RunSummary, reasons: &[EndReason], named: &[Said]) {
    assert_eq!(summary.reasons, reasons, "{summary:#?}");
    assert_eq!(summary.ended_because, summary.reasons.first().copied());
    assert_eq!(summary.quiesced, summary.reasons.contains(&AtRest));
    assert_eq!(summary.waits_for.is_empty(), !reasons.contains(&Waits));
    assert_eq!(names(outermost, summary), named, "{summary:#?}");
}

// ----- the rows of the table ------------------------------------------------

#[test]
fn r1_a_net_with_nothing_left_is_at_rest() {
    for mode in MODES {
        let mut net = still(|b| {
            fire(b, "Work");
        });
        let summary = run(&mut net, mode, Limits::default());
        assert_told(&net, &summary, &[AtRest], &[]);
    }
}

#[test]
fn r2_a_run_given_no_instant_names_everything_due_later() {
    for mode in MODES {
        let mut net = still(|b| {
            timed(b, "Late", 20);
            timed(b, "Soon", 10);
            declining(b, "Charge", 15).net_time_deadline(after(30));
        });
        let summary = run(&mut net, mode, Limits::default());
        let named = [
            said("fire", "Soon", None, 10, &[], &[]),
            said("try", "Charge", 1, 15, &[], &[]),
            said("fire", "Late", None, 20, &[], &[]),
            said("deadline", "Charge", 1, 30, &[], &[]),
        ];
        assert_told(&net, &summary, &[Waits], &named);
    }
}

#[test]
fn r2_a_recheck_is_named_where_it_comes_sooner_than_what_is_due() {
    for mode in MODES {
        for (every, is_named) in [(5, true), (15, false)] {
            let mut net = still(|b| {
                timed(b, "Soon", 10);
                fire(b, "Look")
                    .guard(Guard::function("refuses", ("x",), |_: &u32| false))
                    .reads_external_state(ExternalState::new().recheck_every(MINUTE * every));
            });
            let summary = run(&mut net, mode, Limits::default());
            let mut named = vec![said("fire", "Soon", None, 10, &[], &[])];
            if is_named {
                named.insert(0, said("recheck", "Look", None, 5, &[], &[]));
            }
            assert_told(&net, &summary, &[Waits], &named);
        }
    }
}

#[test]
fn r4_a_run_that_reached_its_instant_says_so() {
    for mode in MODES {
        for left in [None, Some(40)] {
            let mut net = still(|b| {
                timed(b, "Soon", 10);
                if let Some(left) = left {
                    timed(b, "Late", left);
                }
            });
            let summary = run(&mut net, mode, until(35));
            let reasons: &[EndReason] = match left {
                None => &[InstantReached, AtRest],
                Some(_) => &[InstantReached],
            };
            assert_told(&net, &summary, reasons, &[]);
            // Today's one answer stays as it is.
            assert_eq!(summary.waiting.is_none(), left.is_none());
        }
    }
}

#[test]
fn r5_what_is_due_in_a_driven_net_is_named_with_why_the_run_does_not_fire_it() {
    for mode in MODES {
        for minutes in [10, 4] {
            let mut net = still(|b| {
                let tills = b.place_nested::<Net>("Tills");
                b.autonomous(tills, false);
                b.seed(
                    tills,
                    [inner(|b| {
                        timed(b, "Ring", 4);
                        timed(b, "Chime", 4);
                    })],
                );
            });
            let summary = run(&mut net, mode, until(minutes));
            let reasons: &[EndReason] = match minutes {
                4 => &[InstantReached, Waits],
                _ => &[Waits],
            };
            let named = [
                said("fire", "Ring", None, 4, &["Tills"], &["driven"]),
                said("fire", "Chime", None, 4, &["Tills"], &["driven"]),
            ];
            assert_told(&net, &summary, reasons, &named);
        }
    }
}

#[test]
fn r6_a_reservation_is_named_at_the_instant() {
    for mode in MODES {
        for rate in [0.0, 1.0] {
            let mut net = net_of(rate, &ManualTime::new(at(0)), |b| {
                fire(b, "Work");
                reserving(b, "Hold");
            });
            begin(&mut net, "Hold");
            let summary = run(&mut net, mode, until(0));
            let named = [said("launch", "Hold", 1, None, &[], &[])];
            assert_told(&net, &summary, &[InstantReached, Waits], &named);
        }
    }
}

/// Its round at the instant is its last: `Pack` could launch once `Work` has
/// landed.
#[test]
fn r7_a_run_that_could_launch_more_at_its_instant_is_not_at_rest() {
    for mode in MODES {
        let mut net = net_of(1.0, &ManualTime::new(at(0)), |b| {
            let [from, mid] = ["In", "Mid"].map(|name| b.place::<u32>(name));
            b.seed(from, [1]);
            let work = (TakeArc::new(from).named("x"),);
            let out = (mid.named("y").passing_on("x"),);
            b.transition("Work", work, out, |x: Lent<u32>| (x.pass_on(),))
                .inline();
            let pack = (TakeArc::new(mid).named("x"),);
            b.transition("Pack", pack, (), |_: Lent<u32>| {}).inline();
        });
        let summary = run(&mut net, mode, until(0));
        assert_told(&net, &summary, &[InstantReached], &[]);
        assert!(summary.waiting.is_none());
        assert_eq!(net.count(net.place_named("Mid").unwrap()), 1);
    }
}

/// `Grind` waits for the tool that `Inspect`, reserved, reads, and outranks
/// `Paint`.
#[test]
fn r8_what_was_due_by_the_instant_is_named_with_what_holds_it_back() {
    for mode in MODES {
        for rate in [0.0, 1.0] {
            let mut net = net_of(rate, &ManualTime::new(at(0)), |b| {
                timed(b, "Paint", 0);
                shared_tool(b, &["Grind"], |work| {
                    work.priority(1.0);
                });
            });
            begin(&mut net, "Inspect");
            let summary = run(&mut net, mode, until(0));
            let named = [
                said("fire", "Paint", None, 0, &[], &["outranked"]),
                said("launch", "Inspect", 1, None, &[], &[]),
                said("free_token", "Grind", None, None, &[], &["token"]),
            ];
            assert_told(&net, &summary, &[InstantReached, Waits], &named);
            let HeldBackBy::Outranked { outranker, .. } = &summary.waits_for[0].held_back_by[0]
            else {
                panic!("{summary:?}");
            };
            assert_eq!(net.transition_named("Grind"), Some(outranker.transition));
            let HeldBackBy::Token {
                holder: Some(holder),
                token: Some(held),
                token_use,
                next_try_at,
                ..
            } = &summary.waits_for[2].held_back_by[0]
            else {
                panic!("{summary:?}");
            };
            assert_eq!((holder.name.as_str(), holder.firing.get()), ("Inspect", 1));
            assert_eq!(holder.state, HolderState::Reads);
            assert_eq!(held.name, "Tools");
            assert_eq!(held.id, Some(token(&net, "Tools", 1).1));
            assert_eq!(*token_use, petritype::TokenUse::Take);
            assert_eq!(*next_try_at, None);
        }
    }
}

/// The same where the transition that waits for the token is timed: it is
/// named once, with its instant.
#[test]
fn r8_a_timed_transition_that_waits_for_a_token_is_named_with_its_instant() {
    for mode in MODES {
        let mut net = still(|b| {
            let tools = shared_tool(b, &[], |_| {});
            let tool = (TakeArc::new(tools).named("tool"),);
            b.transition("Grind", tool, (), |_: Lent<u32>| {})
                .inline()
                .timing(after(0));
        });
        begin(&mut net, "Inspect");
        for limits in [until(0), Limits::default()] {
            let summary = run(&mut net, mode, limits);
            let reasons: &[EndReason] = match limits.until {
                Some(_) => &[InstantReached, Waits],
                None => &[Waits],
            };
            let named = [
                said("fire", "Grind", None, 0, &[], &["token"]),
                said("launch", "Inspect", 1, None, &[], &[]),
            ];
            assert_told(&net, &summary, reasons, &named);
        }
    }
}

#[test]
fn r9_a_run_at_its_limit_says_so_and_names_what_it_knows() {
    for mode in MODES {
        let mut net = still(|b| {
            fire(b, "Work");
            reserving(b, "Keep");
            declining(b, "Charge", 15);
            timed(b, "Late", 20);
        });
        begin(&mut net, "Keep");
        begin(&mut net, "Charge");
        let limits = Limits {
            stop_after_n_firings: Some(1),
            ..Limits::default()
        };
        let summary = run(&mut net, mode, limits);
        let named = [
            said("try", "Charge", 2, 15, &[], &[]),
            said("fire", "Late", None, 20, &[], &[]),
            said("launch", "Keep", 1, None, &[], &[]),
        ];
        assert_told(&net, &summary, &[LaunchLimitReached, Waits], &named);
        assert!(summary.waiting.is_none());
    }
}

#[test]
fn r9_a_run_at_its_limit_with_nothing_left_does_not_say_that_the_net_is_at_rest() {
    for mode in MODES {
        let mut net = still(|b| {
            fire(b, "Work");
        });
        let limits = Limits {
            stop_after_n_firings: Some(1),
            ..Limits::default()
        };
        let summary = run(&mut net, mode, limits);
        assert_told(&net, &summary, &[LaunchLimitReached], &[]);
    }
}

/// Two timers due at 09:10 and a run until 09:10 that may launch once: on
/// either clock it reached its instant and its limit, and names the second.
#[test]
fn r10_reached_means_that_the_clock_reads_the_instant() {
    for mode in MODES {
        for rate in [0.0, 1.0] {
            let source = ManualTime::new(at(0));
            let mut net = net_of(rate, &source, |b| {
                timed(b, "First", 10);
                timed(b, "Second", 10);
            });
            source.move_on(MINUTE * 10);
            let limits = Limits {
                stop_after_n_firings: Some(1),
                ..until(10)
            };
            let summary = run(&mut net, mode, limits);
            let reasons = [InstantReached, LaunchLimitReached, Waits];
            let named = [said("fire", "Second", None, 10, &[], &[])];
            assert_told(&net, &summary, &reasons, &named);
        }
    }
}

/// `Jump` holds the run from 09:00 to 09:12.
#[test]
fn r10_what_came_due_after_the_instant_is_not_named_however_late_the_run_looks() {
    for mode in MODES {
        let source = ManualTime::new(at(0));
        let mut net = net_of(1.0, &source, |b| {
            let tills = b.place_nested::<Net>("Tills");
            b.autonomous(tills, false);
            b.seed(
                tills,
                [inner(|b| {
                    timed(b, "Ring", 4);
                    timed(b, "Chime", 11);
                })],
            );
            let own = b.place::<u32>("Jumps");
            b.seed(own, [1]);
            let hand = source.clone();
            let jump = (TakeArc::new(own).named("x"),);
            b.transition("Jump", jump, (), move |_: Lent<u32>| {
                hand.move_on(MINUTE * 12)
            })
            .real_time_limit(MINUTE * 60)
            .inline();
        });
        let summary = run(&mut net, mode, until(10));
        let named = [said("fire", "Ring", None, 4, &["Tills"], &["driven"])];
        assert_told(&net, &summary, &[InstantReached, Waits], &named);
    }
}

#[test]
fn r11_r12_a_run_that_fails_gives_its_error_and_no_reason() {
    for mode in MODES {
        let mut net = still(|b| {
            fire(b, "First");
            fire(b, "Second");
        });
        let limits = Limits {
            error_after_n_firings: Some(1),
            ..Limits::default()
        };
        let Err(DriverError::TooManyFirings { summary, .. }) = drivers::run(&mut net, mode, limits)
        else {
            panic!("it goes past its failing limit");
        };
        assert_eq!(summary.counts.launched, 1);
        assert_eq!((summary.ended_because, summary.quiesced), (None, false));
        assert!(summary.reasons.is_empty() && summary.waits_for.is_empty());
        let mut net = still(|b| {
            b.transition("Work", (), (), || {
                Err::<(), _>(std::io::Error::other("broken"))
            })
            .inline();
        });
        let Err(DriverError::FiringFailed { summary, .. }) =
            drivers::run(&mut net, mode, Limits::default())
        else {
            panic!("it fails");
        };
        assert!(summary.ended_because.is_none() && summary.reasons.is_empty());
    }
}

/// A net whose `Work` ran out of time, its function abandoned and running
/// still, on a clock that moves and reads 09:01. `Work` is switched off, so
/// that a run waits for the return.
struct Abandoned {
    net: Net,
    gate: Gate,
    returns: Returns,
}

impl Abandoned {
    fn new(more: impl FnOnce(&mut NetBuilder)) -> Abandoned {
        let (gate, source) = (Gate::new(), ManualTime::new(at(0)));
        let held = gate.clone();
        let mut net = net_of(1.0, &source, |b| {
            let jobs = b.place::<u32>("Jobs");
            b.seed(jobs, [1]);
            let job = (TakeArc::new(jobs).named("x"),);
            b.transition("Work", job, (), move |_: Lent<u32>| held.pass())
                .real_time_limit(Duration::from_secs(1))
                .switched_off_when_failed(true);
            more(b);
        });
        let returns = Returns::of(&mut net);
        begin(&mut net, "Work");
        gate.arrivals(1);
        source.move_on(MINUTE);
        net.catch_up().expect("it runs out of time");
        assert_eq!(net.abandoned().len(), 1);
        Abandoned { net, gate, returns }
    }

    fn end(self) {
        self.gate.open();
        self.returns.next();
    }
}

#[test]
fn r14_an_abandoned_function_is_named_and_what_it_holds_back() {
    for mode in MODES {
        for (more, due) in [(false, None), (true, None), (true, Some(1))] {
            let mut shop = Abandoned::new(|b| {
                if more {
                    let mut ring = fire(b, "Ring");
                    if let Some(due) = due {
                        ring.timing(after(due));
                    }
                }
            });
            let summary = patiently("the run", &mut shop.net, move |net| {
                run(net, mode, until(1))
            });
            let mut named = vec![said("abandoned_function", "Work", 1, None, &[], &[])];
            if due.is_some() {
                named.insert(
                    0,
                    said("fire", "Ring", None, 1, &[], &["abandoned_function"]),
                );
            }
            assert_told(&shop.net, &summary, &[InstantReached, Waits], &named);
            assert_eq!(
                summary.waits_for.last().unwrap().words,
                "the function of firing 1 of transition \"Work\", abandoned when its firing ran \
                 out of time, has not returned"
            );
            if due.is_some() {
                let [HeldBackBy::AbandonedFunction { holder, .. }] =
                    &summary.waits_for[0].held_back_by[..]
                else {
                    panic!("{summary:?}");
                };
                assert_eq!((holder.name.as_str(), holder.firing.get()), ("Work", 1));
                assert_eq!(holder.state, HolderState::Keeps);
            }
            shop.end();
        }
    }
}

/// It counts what it landed as it ended, and does not say that the net is at
/// rest.
#[test]
fn r15_a_run_that_is_stopped_says_so() {
    for mode in MODES {
        let signal = RunSignal::new();
        let stops = signal.clone();
        let mut net = still(|b| {
            let from = b.place::<u32>("In");
            b.seed(from, [1]);
            let x = (TakeArc::new(from).named("x"),);
            b.transition("Work", x, (), move |_: Lent<u32>| stops.stop())
                .inline();
        });
        let summary = drivers::run_indefinitely(&mut net, mode, None, &signal, |_| {}).unwrap();
        assert_told(&net, &summary, &[Stopped], &[]);
        assert_eq!((summary.counts.launched, summary.counts.landed), (1, 1));
        assert!(summary.waiting.is_none());
    }
}

/// Not `Grind`, which waits for the tool in use: that rests on what is
/// enabled.
#[test]
fn r15_a_stopped_run_names_what_it_knows_without_asking() {
    for mode in MODES {
        let mut net = still(|b| {
            timed(b, "Late", 20);
            shared_tool(b, &["Grind"], |_| {});
            declining(b, "Charge", 5);
        });
        begin(&mut net, "Inspect");
        begin(&mut net, "Charge");
        net.switch_off(net.transition_named("Charge").unwrap())
            .unwrap();
        let summary = stopped_at_once(&mut net, mode);
        let named = [
            said("fire", "Late", None, 20, &[], &[]),
            said("launch", "Inspect", 1, None, &[], &[]),
            said("switch", "Charge", 2, None, &[], &[]),
        ];
        assert_told(&net, &summary, &[Stopped, Waits], &named);
    }
}

/// A yard on a clock that moves, whose `Tow`, which passes the car on, runs on
/// a thread: out of time or cancelled, its abandoned function keeps the car.
/// `Wash` of the car runs on a thread too.
struct Kept {
    net: Net,
    gate: Gate,
    source: ManualTime,
    returns: Returns,
}

impl Kept {
    fn new(more: impl FnOnce(&mut NetBuilder)) -> Kept {
        let (gate, source) = (Gate::new(), ManualTime::new(at(0)));
        let [washing, towing] = [gate.clone(), gate.clone()];
        let car = inner(|b| {
            more(b);
            let buckets = b.place::<u32>("Buckets");
            b.seed(buckets, [1]);
            let bucket = (TakeArc::new(buckets).named("x"),);
            b.transition("Wash", bucket, (), move |_: Lent<u32>| washing.pass())
                .real_time_limit(MINUTE * 600);
        });
        let mut net = net_of(1.0, &source, |b| {
            let cars = b.place_nested::<Net>("Cars");
            let away = b.place_nested::<Net>("Away");
            b.seed(cars, [car]);
            let car = (TakeArc::new(cars).named("car"),);
            let out = (away.named("away").passing_on("car"),);
            b.transition("Tow", car, out, move |car: Lent<Net>| {
                towing.pass();
                (car.pass_on(),) as (PassOn<Net>,)
            })
            .real_time_limit(Duration::from_secs(1))
            .switched_off_when_failed(true);
        });
        let returns = Returns::of(&mut net);
        Kept {
            net,
            gate,
            source,
            returns,
        }
    }

    fn end(self, functions: usize) {
        self.gate.open();
        self.returns.take(functions);
    }
}

/// `Wash` is in flight in the car that `Tow`'s abandoned function keeps, and
/// cannot land: the nets are not at rest.
#[test]
fn a_firing_in_flight_in_a_net_that_an_abandoned_function_keeps_is_named() {
    for mode in MODES {
        for stops in [false, true] {
            let mut yard = Kept::new(|_| {});
            in_car(&mut yard.net, 1, |car| begin(car, "Wash"));
            yard.gate.arrivals(1);
            begin(&mut yard.net, "Tow");
            yard.gate.arrivals(2);
            yard.source.move_on(MINUTE);
            yard.net.catch_up().unwrap();
            let summary = patiently("the run", &mut yard.net, move |net| match stops {
                true => stopped_at_once(net, mode),
                false => run(net, mode, until(1)),
            });
            let reasons = [if stops { Stopped } else { InstantReached }, Waits];
            let named = [
                said("abandoned_function", "Tow", 1, None, &[], &[]),
                said("in_flight", "Wash", 1, None, &["Cars"], &["held_net"]),
            ];
            assert_told(&yard.net, &summary, &reasons, &named);
            let [HeldBackBy::HeldNet { holder, .. }] = &summary.waits_for[1].held_back_by[..]
            else {
                panic!("{summary:?}");
            };
            assert_eq!((holder.name.as_str(), holder.firing.get()), ("Tow", 1));
            assert_eq!(holder.path.as_deref(), Some(&[][..]));
            assert_eq!(holder.state, HolderState::Keeps);
            yard.end(2);
        }
    }
}

/// In a net that an abandoned function keeps, it waits for that function, and
/// not for a launch.
#[test]
fn r20_a_reservation_whose_cancel_was_asked_is_not_named() {
    for mode in MODES {
        let mut yard = Kept::new(|b| reserving(b, "Hold"));
        in_car(&mut yard.net, 1, |car| begin(car, "Hold"));
        begin(&mut yard.net, "Tow");
        yard.gate.arrivals(1);
        yard.net.cancel_in_flight();
        let tow = yard.net.transition_named("Tow").unwrap();
        yard.net.switch_off(tow).unwrap();
        let summary = patiently("the run", &mut yard.net, move |net| {
            run(net, mode, until(0))
        });
        // `Wash` of the car is enabled.
        let named = [
            said("abandoned_function", "Tow", 1, None, &[], &[]),
            said("held", None, None, None, &["Cars"], &["held_net"]),
        ];
        assert_told(&yard.net, &summary, &[InstantReached, Waits], &named);
        yard.end(1);
    }
}

/// In the order declared, two of one transition by their ids; one switched off
/// says so.
#[test]
fn r20_every_reservation_is_named() {
    for mode in MODES {
        let mut net = still(|b| {
            b.subnet_place(
                "Till",
                inner(|b| {
                    let doors = b.place::<u32>("Doors");
                    b.seed(doors, [1, 2]);
                    let door = (TakeArc::new(doors).named("x"),);
                    b.transition("Load", door, (), |_: Lent<u32>| {})
                        .auto_concurrency(2)
                        .waits_for_launch();
                    reserving(b, "Ship");
                }),
            );
            reserving(b, "Hold");
        });
        let till = net.place_named("Till").unwrap();
        let in_till = |net: &mut Net, act: &mut dyn FnMut(&mut Net)| {
            net.subnet_scope(till, act).unwrap();
        };
        in_till(&mut net, &mut |till| {
            begin(till, "Ship");
            begin(till, "Load");
        });
        begin(&mut net, "Hold");
        in_till(&mut net, &mut |till| {
            begin(till, "Load");
            let ship = till.transition_named("Ship").unwrap();
            till.switch_off(ship).unwrap();
        });
        let summary = run(&mut net, mode, Limits::default());
        let named = [
            said("launch", "Hold", 1, None, &[], &[]),
            said("launch", "Load", 2, None, &["Till"], &[]),
            said("launch", "Load", 3, None, &["Till"], &[]),
            said("launch", "Ship", 1, None, &["Till"], &["switched_off"]),
        ];
        assert_told(&net, &summary, &[Waits], &named);
    }
}

#[test]
fn r21_every_transition_that_waits_for_a_token_in_use_is_named() {
    for mode in MODES {
        let mut net = still(|b| {
            shared_tool(b, &["Grind", "Polish"], |_| {});
        });
        begin(&mut net, "Inspect");
        let summary = run(&mut net, mode, Limits::default());
        let named = [
            said("launch", "Inspect", 1, None, &[], &[]),
            said("free_token", "Grind", None, None, &[], &["token"]),
            said("free_token", "Polish", None, None, &[], &["token"]),
        ];
        assert_told(&net, &summary, &[Waits], &named);
    }
}

/// With a deadline its instant names it, once, with the switch as what holds
/// it back.
#[test]
fn r22_every_firing_whose_transition_is_switched_off_is_named() {
    for mode in MODES {
        for deadline in [false, true] {
            let mut net = still(|b| {
                let mut charge = declining(b, "Charge", 5);
                if deadline {
                    charge.net_time_deadline(after(30));
                }
                declining(b, "Refund", 5);
            });
            for name in ["Charge", "Refund"] {
                begin(&mut net, name);
                net.switch_off(net.transition_named(name).unwrap()).unwrap();
            }
            let summary = run(&mut net, mode, Limits::default());
            let named = [
                match deadline {
                    true => said("deadline", "Charge", 1, 30, &[], &["switched_off"]),
                    false => said("switch", "Charge", 1, None, &[], &[]),
                },
                said("switch", "Refund", 2, None, &[], &[]),
            ];
            assert_told(&net, &summary, &[Waits], &named);
        }
    }
}

/// `Look`, once reserved, reads every car.
fn looks_at(b: &mut NetBuilder, cars: Vec<Net>) {
    let place = b.place_nested::<Net>("Cars");
    let looks = b.place::<u32>("Looks");
    b.seed(place, cars);
    b.seed(looks, [1]);
    let arcs = (
        SurveyArc::new(place).named("cars"),
        TakeArc::new(looks).named("x"),
    );
    b.transition("Look", arcs, (), |_: Vec<&Net>, _: Lent<u32>| {})
        .waits_for_launch();
}

/// `Look` reads each car, and nothing is enabled in the third.
#[test]
fn r23_every_held_net_with_something_enabled_is_named() {
    for mode in MODES {
        let cars = [Some("Wash"), Some("Wax"), None].map(|name| {
            inner(|b| {
                if let Some(name) = name {
                    fire(b, name);
                }
            })
        });
        let mut net = still(|b| looks_at(b, cars.into()));
        begin(&mut net, "Look");
        let summary = run(&mut net, mode, Limits::default());
        let named = [
            said("launch", "Look", 1, None, &[], &[]),
            said("held", None, None, None, &["Cars"], &["held_net"]),
            said("held", None, None, None, &["Cars"], &["held_net"]),
        ];
        assert_told(&net, &summary, &[Waits], &named);
        for (number, held) in [1, 2].into_iter().zip(&summary.waits_for[1..]) {
            let [PathStep::Token { token: at, .. }] = held.path[..] else {
                panic!("{held:?}");
            };
            assert_eq!(at, token(&net, "Cars", number).1);
            let [HeldBackBy::HeldNet { holder, .. }] = &held.held_back_by[..] else {
                panic!("{held:?}");
            };
            assert_eq!(
                (holder.name.as_str(), holder.state),
                ("Look", HolderState::Reads)
            );
            assert_eq!(holder.path.as_deref(), Some(&[][..]));
        }
    }
}

/// A yard whose `Mix` has the only thread, and a car of what `declare` adds,
/// on a clock that runs at `rate`.
fn one_thread(rate: f64, declare: impl FnOnce(&mut NetBuilder)) -> (Net, Gate, Returns) {
    let gate = Gate::new();
    let held = gate.clone();
    let mut net = net_of(rate, &ManualTime::new(at(0)), |b| {
        let cars = b.place_nested::<Net>("Cars");
        b.seed(cars, [inner(declare)]);
        let mixes = b.place::<u32>("Mixes");
        b.seed(mixes, [1]);
        let mix = (TakeArc::new(mixes).named("x"),);
        b.transition("Mix", mix, (), move |_: Lent<u32>| held.pass())
            .real_time_limit(MINUTE * 600);
    });
    net.set_thread_limit(NonZeroUsize::MIN);
    let returns = Returns::of(&mut net);
    begin(&mut net, "Mix");
    gate.arrivals(1);
    (net, gate, returns)
}

fn on_a_thread<'b>(b: &'b mut NetBuilder, name: &str) -> TransitionBuilder<'b> {
    let left = b.place::<u32>(format!("{name} left"));
    b.seed(left, [1]);
    b.transition(
        name,
        (TakeArc::new(left).named("x"),),
        (),
        |_: Lent<u32>| {},
    )
}

/// `name`, whose function waits at `gate` on a thread.
fn on_a_thread_at(b: &mut NetBuilder, name: &str, gate: Gate) {
    let left = b.place::<u32>(format!("{name} left"));
    b.seed(left, [1]);
    let arc = (TakeArc::new(left).named("x"),);
    b.transition(name, arc, (), move |_: Lent<u32>| gate.pass())
        .real_time_limit(MINUTE * 600);
}

/// On a clock that moves too, where nothing but a scope says where the car is.
#[test]
fn r24_every_launch_that_waits_for_a_thread_is_named() {
    for mode in MODES {
        for rate in [0.0, 1.0] {
            let (mut net, gate, returns) = one_thread(rate, |b| {
                on_a_thread(b, "Wash");
                on_a_thread(b, "Wax");
                on_a_thread(b, "Ring").timing(after(0));
            });
            let summary = in_car(&mut net, 1, |car| run(car, mode, Limits::default()));
            let named = [
                said("fire", "Ring", None, 0, &["Cars"], &["thread"]),
                said("thread", "Wash", None, None, &["Cars"], &["thread"]),
                said("thread", "Wax", None, None, &["Cars"], &["thread"]),
            ];
            assert_told(&net, &summary, &[Waits], &named);
            let words = &summary.waits_for[1].words;
            assert!(
                words.starts_with("transition \"Wash\" waits for a thread: firing 1 of transition")
                    && words.ends_with(
                        " has one, until it lands (in the net of token 0 of place \"Cars\")"
                    ),
                "{words}"
            );
            let [HeldBackBy::Thread { holder, .. }] = &summary.waits_for[1].held_back_by[..] else {
                panic!("{summary:?}");
            };
            assert_eq!(
                (holder.name.as_str(), holder.state),
                ("Mix", HolderState::InFlight)
            );
            assert_eq!(holder.path.as_deref(), Some(&[][..]));
            gate.open();
            returns.next();
        }
    }
}

// ----- a run of a net inside: the horizon, and what is around it ------------

/// The yard of `cars`, with what `declare` adds, that lets a run inside go to
/// `horizon`.
fn yard(
    horizon: HorizonForRunsInside,
    cars: impl IntoIterator<Item = Net>,
    declare: impl FnOnce(&mut NetBuilder),
) -> Net {
    still(|b| {
        b.horizon_for_runs_inside(horizon);
        let place = b.place_nested::<Net>("Cars");
        b.seed(place, cars);
        declare(b);
    })
}

#[test]
fn r27_a_run_at_the_horizon_says_so() {
    use HorizonForRunsInside::{NotAtAll, UpTo};
    let cases: [(_, Option<u32>, &[EndReason]); 6] = [
        (UpTo(at(5)), None, &[HorizonReached, AtRest]),
        (UpTo(at(5)), Some(9), &[HorizonReached]),
        (NotAtAll, Some(9), &[HorizonReached]),
        (UpTo(at(0) - MINUTE * 9), Some(9), &[HorizonReached]),
        (UpTo(at(20)), None, &[InstantReached, AtRest]),
        (UpTo(at(10)), Some(30), &[InstantReached, HorizonReached]),
    ];
    for mode in MODES {
        for (horizon, left, reasons) in cases {
            let car = inner(|b| {
                if let Some(left) = left {
                    timed(b, "Strip", left);
                }
            });
            let mut net = yard(horizon, [car], |_| {});
            let summary = in_car(&mut net, 1, |car| run(car, mode, until(10)));
            assert_told(&net, &summary, reasons, &[]);
        }
    }
}

/// The horizon is at 09:30, the instant at 10:00 and a timer of the car's own
/// at 09:45.
#[test]
fn r27_a_later_timer_counts_as_waited_for_only_where_no_instant_was_given() {
    for mode in MODES {
        let car = inner(|b| timed(b, "Strip", 45));
        let mut net = yard(HorizonForRunsInside::UpTo(at(30)), [car], |_| {});
        let summary = in_car(&mut net, 1, |car| run(car, mode, until(60)));
        assert_told(&net, &summary, &[HorizonReached], &[]);
        assert_eq!(net.now(), at(30));
        let summary = in_car(&mut net, 1, |car| run(car, mode, Limits::default()));
        let named = [said("fire", "Strip", None, 45, &["Cars"], &[])];
        assert_told(&net, &summary, &[Waits], &named);
        assert_eq!(
            summary.waits_for[0].words,
            "waits for the clock: transition \"Strip\" is due to fire at \
             2027-01-15T09:45:00.000Z (in the net of token 0 of place \"Cars\")"
        );
    }
}

/// In the yard, in the car beside, and in a driven place of the car's own.
#[test]
fn r27_at_something_due_around_everything_due_by_then_is_named() {
    use HorizonForRunsInside::{ToAnyInstant, UpTo};
    for mode in MODES {
        for horizon in [ToAnyInstant, UpTo(at(6))] {
            let beside = inner(|b| timed(b, "Polish", 6));
            let car = inner(|b| {
                let radios = b.place_nested::<Net>("Radios");
                b.autonomous(radios, false);
                b.seed(radios, [inner(|b| timed(b, "Tune", 6))]);
                timed(b, "Strip", 4);
            });
            let mut net = yard(horizon, [beside, car], |b| {
                timed(b, "Ring", 6);
                timed(b, "Later", 7);
            });
            let summary = in_car(&mut net, 2, |car| run(car, mode, until(10)));
            let reasons: &[EndReason] = match horizon {
                ToAnyInstant => &[Waits],
                _ => &[Waits, HorizonReached],
            };
            let named = [
                said("fire", "Ring", None, 6, &[], &["around"]),
                said("fire", "Polish", None, 6, &["Cars"], &["around"]),
                said("fire", "Tune", None, 6, &["Cars", "Radios"], &["driven"]),
            ];
            assert_told(&net, &summary, reasons, &named);
            for (number, each) in [1, 2].into_iter().zip(&summary.waits_for[1..]) {
                let PathStep::Token { token: at, .. } = each.path[0] else {
                    panic!("{each:?}");
                };
                assert_eq!(at, token(&net, "Cars", number).1);
            }
            assert_eq!(
                summary.waits_for[1].words,
                "waits for the clock: transition \"Polish\" has been due to fire since \
                 2027-01-15T09:06:00.000Z (in the net of token 0 of place \"Cars\")"
            );
            // The one answer names the net, since no way down leads there.
            let Some(Waiting::Clock(clock)) = &summary.waiting else {
                panic!("{summary:?}");
            };
            assert!(clock.path.is_empty() && clock.at == at(6));
            assert_eq!(
                clock.words,
                format!(
                    "waits for the clock: transition \"Ring\" of net {:?} has been due to fire \
                     since 2027-01-15T09:06:00.000Z",
                    format!("{:?}", net.id())
                )
            );
        }
    }
}

/// No horizon ahead, and something is due around at the clock's reading: the
/// run could not do that either.
#[test]
fn r27_what_is_due_around_at_the_reading_is_named_though_the_horizon_is_not_ahead() {
    for mode in MODES {
        let mut net = yard(HorizonForRunsInside::NotAtAll, [inner(|_| {})], |b| {
            timed(b, "Ring", 0);
        });
        let summary = in_car(&mut net, 1, |car| run(car, mode, until(10)));
        let named = [said("fire", "Ring", None, 0, &[], &["around"])];
        assert_told(&net, &summary, &[Waits, HorizonReached], &named);
    }
}

/// The run does nothing around it, so a try, a deadline and a recheck there are
/// named so too.
#[test]
fn a_try_a_deadline_and_a_recheck_around_are_named() {
    for mode in MODES {
        for deadline in [false, true] {
            let mut net = yard(HorizonForRunsInside::default(), [inner(|_| {})], |b| {
                let mut charge = declining(b, "Charge", 5);
                if deadline {
                    charge.net_time_deadline(after(5));
                }
                fire(b, "Look")
                    .guard(Guard::function("refuses", ("x",), |_: &u32| false))
                    .reads_external_state(ExternalState::new().recheck_every(MINUTE * 5));
            });
            begin(&mut net, "Charge");
            // Asked once, `Look` is asked again five minutes on.
            assert_eq!(net.waiting().map(|waiting| waiting.path().len()), Some(0));
            let summary = in_car(&mut net, 1, |car| run(car, mode, until(10)));
            let mut named = vec![
                said("recheck", "Look", None, 5, &[], &["around"]),
                said("try", "Charge", 1, 5, &[], &["around"]),
            ];
            if deadline {
                named.insert(1, said("deadline", "Charge", 1, 5, &[], &["around"]));
            }
            assert_told(&net, &summary, &[Waits], &named);
        }
    }
}

/// A net around that a firing holds is told with that firing, and when it is
/// tried again: `Look` reads the first car alone.
#[test]
fn what_is_due_around_in_a_net_that_a_firing_holds_names_the_firing() {
    for mode in MODES {
        let mut net = still(|b| {
            let cars = b.place_nested::<Net>("Cars");
            b.seed(cars, [inner(|_| {})]);
            let vans = b.place_nested::<Net>("Vans");
            b.seed(vans, [inner(|b| timed(b, "Strip", 3))]);
            let looks = b.place::<u32>("Looks");
            b.seed(looks, [1]);
            let arcs = (
                ReadArc::new(vans).named("van"),
                TakeArc::new(looks).named("x"),
            );
            b.transition("Look", arcs, (), |_: &Net, _: Lent<u32>| {
                Err::<(), _>(std::io::Error::other("declined"))
            })
            .inline()
            .tries(2)
            .wait_between_tries(after(8));
        });
        assert!(begin(&mut net, "Look").is_between_tries());
        let summary = in_car(&mut net, 1, |car| run(car, mode, until(10)));
        let named = [said(
            "fire",
            "Strip",
            None,
            3,
            &["Vans"],
            &["held_net", "around"],
        )];
        assert_told(&net, &summary, &[Waits], &named);
        let HeldBackBy::HeldNet {
            holder,
            next_try_at,
            ..
        } = &summary.waits_for[0].held_back_by[0]
        else {
            panic!("{summary:?}");
        };
        assert_eq!(
            (holder.name.as_str(), holder.state),
            ("Look", HolderState::Reads)
        );
        assert_eq!(holder.path.as_deref(), Some(&[][..]));
        assert_eq!(*next_try_at, Some(at(8)));
        let words = &summary.waits_for[0].words;
        assert!(
            words.contains("its net held by firing 1 of transition \"Look\" of net")
                && words.ends_with(
                    ", until it lands, fails for good or is cancelled (in the net of token 1 of \
                     place \"Vans\")"
                ),
            "{words}"
        );
    }
}

/// It keeps the run from moving the clock, and the run neither lands it nor
/// waits for it. It is named too where the run has come to its instant.
#[test]
fn a_firing_in_flight_around_that_holds_the_clock_is_named() {
    for mode in MODES {
        let (mut net, gate, returns) = one_thread(0.0, |b| timed(b, "Strip", 4));
        let summary = in_car(&mut net, 1, |car| run(car, mode, until(10)));
        let named = [said("in_flight", "Mix", 1, None, &[], &["around"])];
        assert_told(&net, &summary, &[Waits], &named);
        assert_eq!(
            summary.waits_for[0].words,
            "firing 1 of transition \"Mix\" is in flight"
        );
        assert_eq!(net.now(), at(0));
        let summary = in_car(&mut net, 1, |car| run(car, mode, until(0)));
        assert_told(&net, &summary, &[InstantReached, Waits], &named);
        gate.open();
        returns.next();
    }
}

/// Whatever else kept the run from moving the clock, the firing in flight
/// around it is named (`in-rust.md` 19): something due around, or of its own
/// that it does not fire, the horizon, and its limit on launches.
#[test]
fn a_firing_in_flight_around_is_named_whatever_else_kept_the_clock() {
    let mix = || said("in_flight", "Mix", 1, None, &[], &["around"]);
    // A net on one thread, `Mix` of which is in flight.
    let in_flight = |horizon, car: Net, declare: &dyn Fn(&mut NetBuilder)| {
        let gate = Gate::new();
        let held = gate.clone();
        let mut net = yard(horizon, [car], |b| {
            on_a_thread_at(b, "Mix", held);
            declare(b);
        });
        let returns = Returns::of(&mut net);
        begin(&mut net, "Mix");
        gate.arrivals(1);
        (net, gate, returns)
    };
    let any = HorizonForRunsInside::ToAnyInstant;
    let turns = |b: &mut NetBuilder| {
        fire(b, "Turn");
    };
    let tunes = |b: &mut NetBuilder| {
        let radios = b.place_nested::<Net>("Radios");
        b.autonomous(radios, false);
        b.seed(radios, [inner(|b| timed(b, "Tune", 0))]);
    };
    let once = Limits {
        stop_after_n_firings: Some(1),
        ..until(10)
    };
    let ring = said("fire", "Ring", None, 0, &[], &["around"]);
    let tune = said("fire", "Tune", None, 0, &["Cars", "Radios"], &["driven"]);
    for mode in MODES {
        type Case<'a> = (
            HorizonForRunsInside,
            Net,
            &'a dyn Fn(&mut NetBuilder),
            Limits,
            Vec<EndReason>,
            Vec<Said>,
        );
        let cases: [Case<'_>; 4] = [
            (
                any,
                inner(|_| {}),
                &|b| timed(b, "Ring", 0),
                until(10),
                vec![Waits],
                vec![ring.clone(), mix()],
            ),
            (
                any,
                inner(tunes),
                &|_| {},
                until(10),
                vec![Waits],
                vec![tune.clone(), mix()],
            ),
            (
                HorizonForRunsInside::NotAtAll,
                inner(|_| {}),
                &|_| {},
                until(10),
                vec![Waits, HorizonReached],
                vec![mix()],
            ),
            (
                any,
                inner(turns),
                &|_| {},
                once,
                vec![LaunchLimitReached, Waits],
                vec![mix()],
            ),
        ];
        for (horizon, car, declare, limits, reasons, named) in cases {
            let (mut net, gate, returns) = in_flight(horizon, car, declare);
            let summary = in_car(&mut net, 1, |car| run(car, mode, limits));
            assert_told(&net, &summary, &reasons, &named);
            assert_eq!(net.now(), at(0));
            gate.open();
            returns.next();
        }
    }
}

/// So is every one, of the net around and of the net beside, each by its net.
#[test]
fn every_firing_in_flight_around_is_named_net_by_net() {
    for mode in MODES {
        let gates = [Gate::new(), Gate::new(), Gate::new()];
        let beside = inner(|b| on_a_thread_at(b, "Polish", gates[2].clone()));
        let mut net = yard(
            HorizonForRunsInside::ToAnyInstant,
            [beside, inner(|_| {})],
            |b| {
                on_a_thread_at(b, "Mix", gates[0].clone());
                on_a_thread_at(b, "Sweep", gates[1].clone());
                timed(b, "Ring", 0);
            },
        );
        let returns = Returns::of(&mut net);
        begin(&mut net, "Sweep");
        begin(&mut net, "Mix");
        in_car(&mut net, 1, |car| drop(begin(car, "Polish")));
        gates.iter().for_each(|gate| gate.arrivals(1));
        for (minute, reasons) in [(10, &[Waits][..]), (0, &[InstantReached, Waits])] {
            let summary = in_car(&mut net, 2, |car| run(car, mode, until(minute)));
            let named = [
                said("fire", "Ring", None, 0, &[], &["around"]),
                said("in_flight", "Mix", 2, None, &[], &["around"]),
                said("in_flight", "Sweep", 1, None, &[], &["around"]),
                said("in_flight", "Polish", 1, None, &["Cars"], &["around"]),
            ];
            assert_told(&net, &summary, reasons, &named);
        }
        gates.iter().for_each(Gate::open);
        returns.take(3);
    }
}

/// One token carries a cab and a trailer, which a scope lends together.
struct Rig(Net, Net);

impl petritype::Nested for Rig {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("cab", &self.0), ("trailer", &self.1)]
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("cab", &mut self.0), ("trailer", &mut self.1)]
    }
}

impl std::fmt::Debug for Rig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Rig")
    }
}

/// So is what is due in a net of the same token, as the last change there left
/// it.
#[test]
fn what_is_due_in_a_net_lent_beside_the_run_s_is_named() {
    for mode in MODES {
        for changes in [false, true] {
            let mut net = still(|b| {
                let rigs = b.place_nested::<Rig>("Rigs");
                let trailer = inner(|b| {
                    timed(b, "Ring", 6);
                    timed(b, "Chime", 6);
                });
                b.seed(rigs, [Rig(inner(|_| {}), trailer)]);
            });
            let (rigs, rig) = token(&net, "Rigs", 1);
            let summary = net.nested_scope(rigs, rig, |nets| {
                if changes {
                    let trailer = &mut nets[1].1;
                    let bells = trailer.place_named("Bells of Chime").unwrap();
                    let (bell, _) = trailer.tokens(bells).next().unwrap();
                    trailer.remove(bells, bell).unwrap();
                }
                run(nets[0].1, mode, until(10))
            });
            let summary = summary.unwrap();
            let mut named = vec![said("fire", "Ring", None, 6, &["Rigs"], &["around"])];
            if !changes {
                named.push(said("fire", "Chime", None, 6, &["Rigs"], &["around"]));
            }
            assert_told(&net, &summary, &[Waits], &named);
            assert!(
                summary.waits_for[0]
                    .words
                    .ends_with(" (in the net \"trailer\" of token 0 of place \"Rigs\")"),
                "{summary:?}"
            );
        }
    }
}

/// A token that a firing moved to another place: what is due beside the run is
/// named where the net stands now.
#[test]
fn what_is_due_in_a_net_lent_beside_the_run_s_is_named_where_the_net_stands_now() {
    for mode in MODES {
        let mut net = still(|b| {
            let yard = b.place_nested::<Rig>("Yard");
            let road = b.place_nested::<Rig>("Road");
            b.seed(yard, [Rig(inner(|_| {}), inner(|b| timed(b, "Ring", 6)))]);
            let rig = (TakeArc::new(yard).named("rig"),);
            let out = (road.named("out").passing_on("rig"),);
            b.transition("Leave", rig, out, |rig: Lent<Rig>| (rig.pass_on(),))
                .inline();
        });
        for place in ["Yard", "Road"] {
            if place == "Road" {
                begin(&mut net, "Leave");
            }
            let (at, rig) = token(&net, place, 1);
            let summary = net.nested_scope(at, rig, |nets| run(nets[0].1, mode, until(5)));
            let summary = summary.expect("a scope");
            let summary = match place {
                // Nothing is due by then, and the clock goes on.
                "Yard" => {
                    assert_told(&net, &summary, &[InstantReached, AtRest], &[]);
                    continue;
                }
                _ => net.nested_scope(at, rig, |nets| run(nets[0].1, mode, until(10))),
            };
            let named = [said("fire", "Ring", None, 6, &["Road"], &["around"])];
            assert_told(&net, &summary.expect("a scope"), &[Waits], &named);
        }
    }
}

/// Everything that came due there by the clock's reading is named, not the first
/// alone: the clock moved past both, and was then brought to a stand.
#[test]
fn everything_due_by_the_reading_in_a_net_lent_beside_the_run_s_is_named() {
    for mode in MODES {
        let hand = ManualTime::new(at(0));
        let mut net = net_of(1.0, &hand, |b| {
            let rigs = b.place_nested::<Rig>("Rigs");
            let trailer = inner(|b| {
                timed(b, "Ring", 6);
                timed(b, "Chime", 3);
                timed(b, "Later", 9);
            });
            b.seed(rigs, [Rig(inner(|_| {}), trailer)]);
        });
        hand.move_on(MINUTE * 7);
        net.set_clock_rate(0.0).expect("it stands still");
        let (rigs, rig) = token(&net, "Rigs", 1);
        let summary = net.nested_scope(rigs, rig, |nets| run(nets[0].1, mode, until(10)));
        let named = [
            said("fire", "Chime", None, 3, &["Rigs"], &["around"]),
            said("fire", "Ring", None, 6, &["Rigs"], &["around"]),
        ];
        assert_told(&net, &summary.expect("a scope"), &[Waits], &named);
    }
}

/// A run of the car's engine, a subnet that two scopes lend, names its own way
/// and that of each net around from the outermost net.
#[test]
fn a_net_that_two_scopes_lend_names_every_way_from_the_outermost_net() {
    for mode in MODES {
        let car = inner(|b| {
            b.subnet_place("Engine", inner(|b| timed(b, "Tick", 6)));
            timed(b, "Strip", 6);
        });
        let mut net = yard(HorizonForRunsInside::default(), [car], |b| {
            timed(b, "Ring", 6);
        });
        let ran = |net: &mut Net, limits| {
            in_car(net, 1, |car| {
                let engine = car.place_named("Engine").unwrap();
                car.subnet_scope(engine, |engine| run(engine, mode, limits))
                    .unwrap()
            })
        };
        let summary = ran(&mut net, Limits::default());
        let named = [said("fire", "Tick", None, 6, &["Cars", "Engine"], &[])];
        assert_told(&net, &summary, &[Waits], &named);
        let summary = ran(&mut net, until(10));
        let named = [
            said("fire", "Ring", None, 6, &[], &["around"]),
            said("fire", "Strip", None, 6, &["Cars"], &["around"]),
        ];
        assert_told(&net, &summary, &[Waits], &named);
    }
}

/// A car taken out of its place is an outermost net: the way to its engine
/// begins at the car, wherever that stood as a scope lent it.
#[test]
fn a_net_taken_out_of_its_tree_names_every_way_from_itself() {
    let car = inner(|b| {
        b.subnet_place("Engine", inner(|b| timed(b, "Tick", 6)));
    });
    let mut cars = None;
    let mut net = still(|b| {
        let place = b.place_nested::<Net>("Cars");
        b.seed(place, [car]);
        cars = Some(place);
    });
    in_car(&mut net, 1, |car| run(car, Mode::Sequential, until(0)));
    let mut car = net.take(cars.unwrap(), 1).pop().unwrap();
    let engine = car.place_named("Engine").unwrap();
    let ran = |engine: &mut Net| run(engine, Mode::Sequential, Limits::default());
    let summary = car.subnet_scope(engine, ran).unwrap();
    let named = [said("fire", "Tick", None, 6, &["Engine"], &[])];
    assert_told(&car, &summary, &[Waits], &named);
}

/// A token at a port of a subnet is of the subnet: what is due around its net
/// is told of each once.
#[test]
fn a_run_of_a_net_at_a_port_names_what_is_around_it() {
    for mode in MODES {
        let mut net = still(|b| {
            let shed = inner(|b| {
                let door = b.place_nested::<Net>("Door");
                b.port(door);
                b.seed(door, [inner(|_| {}), inner(|b| timed(b, "Strip", 6))]);
                timed(b, "Creak", 6);
            });
            let shed = b.subnet_place("Shed", shed);
            b.port_of::<Net>(shed, "Door");
            timed(b, "Ring", 6);
        });
        let mut places = net.places();
        let (door, _) = places.find(|(_, place)| place.name == "Door").unwrap();
        drop(places);
        let (car, _) = net.tokens(door).next().unwrap();
        let summary = net
            .nested_scope(door, car, |nets| run(nets[0].1, mode, until(10)))
            .unwrap();
        let named = [
            said("fire", "Ring", None, 6, &[], &["around"]),
            said("fire", "Creak", None, 6, &["Shed"], &["around"]),
            said("fire", "Strip", None, 6, &["Shed", "Door"], &["around"]),
        ];
        assert_told(&net, &summary, &[Waits], &named);
    }
}

#[test]
fn r28_an_instant_that_is_the_reading_is_reached() {
    for mode in MODES {
        let mut net = still(|b| {
            timed(b, "Now", 0);
            timed(b, "Late", 1);
        });
        let summary = run(&mut net, mode, until(0));
        assert_told(&net, &summary, &[InstantReached], &[]);
    }
}

/// The clock comes to the instant, rounded up to a whole millisecond.
#[test]
fn an_instant_between_two_milliseconds_is_reached() {
    for mode in MODES {
        let mut net = still(|b| timed(b, "Late", 1));
        let limits = Limits {
            until: Some(at(0) + Duration::from_micros(500)),
            ..Limits::default()
        };
        let summary = run(&mut net, mode, limits);
        assert_told(&net, &summary, &[InstantReached], &[]);
        assert_eq!(net.now(), at(0) + Duration::from_millis(1));
    }
}

/// `Tune`, in a driven place of the car's: the car itself has nothing to tell
/// the yard.
#[test]
fn what_is_due_in_a_driven_net_deeper_down_is_named() {
    for mode in MODES {
        let car = inner(|b| {
            let radios = b.place_nested::<Net>("Radios");
            b.autonomous(radios, false);
            b.seed(radios, [inner(|b| timed(b, "Tune", 6))]);
        });
        let mut net = yard(HorizonForRunsInside::default(), [car], |_| {});
        let summary = run(&mut net, mode, until(10));
        let named = [said(
            "fire",
            "Tune",
            None,
            6,
            &["Cars", "Radios"],
            &["driven"],
        )];
        assert_told(&net, &summary, &[Waits], &named);
    }
}

/// `Check` of the yard, between tries, reads the key at a port of its subnet,
/// where `Turn` would take it. It holds the subnet, so that `Grind` there, which
/// waits for the tool that `Inspect` reads, is not looked at.
#[test]
fn a_token_that_a_firing_around_a_subnet_reads_at_a_port_names_that_firing() {
    for mode in MODES {
        let mut net = still(|b| {
            let shed = inner(|b| {
                let keys = b.place::<u32>("Keys");
                b.port(keys);
                b.seed(keys, [1]);
                let key = (TakeArc::new(keys).named("key"),);
                b.transition("Turn", key, (), |_: Lent<u32>| {})
                    .inline()
                    .timing(after(0));
                shared_tool(b, &["Grind"], |_| {});
            });
            let shed = b.subnet_place("Shed", shed);
            let keys = b.port_of::<u32>(shed, "Keys");
            let checks = b.place::<u32>("Checks");
            b.seed(checks, [1]);
            let arcs = (
                ReadArc::new(keys).named("key"),
                TakeArc::new(checks).named("x"),
            );
            b.transition("Check", arcs, (), |_: &u32, _: Lent<u32>| {
                Err::<(), _>(std::io::Error::other("declined"))
            })
            .inline()
            .tries(2)
            .wait_between_tries(after(5));
        });
        let shed = net.place_named("Shed").unwrap();
        net.subnet_scope(shed, |shed| begin(shed, "Inspect"))
            .unwrap();
        assert!(begin(&mut net, "Check").is_between_tries());
        let summary = run(&mut net, mode, until(0));
        let named = [
            said("fire", "Turn", None, 0, &["Shed"], &["held_net", "token"]),
            said("launch", "Inspect", 1, None, &["Shed"], &["held_net"]),
        ];
        assert_told(&net, &summary, &[InstantReached, Waits], &named);
        for by in &summary.waits_for[0].held_back_by {
            let (HeldBackBy::HeldNet {
                holder,
                next_try_at,
                ..
            }
            | HeldBackBy::Token {
                holder: Some(holder),
                next_try_at,
                ..
            }) = by
            else {
                panic!("{by:?}");
            };
            assert_eq!(holder.name, "Check");
            assert_eq!(holder.path.as_deref(), Some(&[][..]));
            assert_eq!(*next_try_at, Some(at(5)));
        }
    }
}

/// The car holds a box in which `Wash` is in flight, and `Shift` of the car,
/// abandoned, keeps the box. `Weigh` waits for the car meanwhile and holds it
/// still, so that `Strip`, due there, is not fired.
#[test]
fn a_net_held_still_for_a_transition_says_so() {
    for mode in MODES {
        let (gate, source) = (Gate::new(), ManualTime::new(at(0)));
        let [washing, shifting] = [gate.clone(), gate.clone()];
        let carton = inner(|b| {
            let buckets = b.place::<u32>("Buckets");
            b.seed(buckets, [1]);
            let bucket = (TakeArc::new(buckets).named("x"),);
            b.transition("Wash", bucket, (), move |_: Lent<u32>| washing.pass())
                .real_time_limit(MINUTE * 600);
        });
        let car = inner(|b| {
            timed(b, "Strip", 1);
            let boxes = b.place_nested::<Net>("Boxes");
            let shelf = b.place_nested::<Net>("Shelf");
            b.seed(boxes, [carton]);
            let taken = (TakeArc::new(boxes).named("box"),);
            let out = (shelf.named("shelf").passing_on("box"),);
            b.transition("Shift", taken, out, move |taken: Lent<Net>| {
                shifting.pass();
                (taken.pass_on(),) as (PassOn<Net>,)
            })
            .real_time_limit(Duration::from_secs(1))
            .switched_off_when_failed(true);
        });
        let mut net = net_of(1.0, &source, |b| {
            let cars = b.place_nested::<Net>("Cars");
            b.seed(cars, [car]);
            let car = (TakeArc::new(cars).named("car"),);
            b.transition("Weigh", car, (), |_: Lent<Net>| {}).inline();
        });
        let returns = Returns::of(&mut net);
        in_car(&mut net, 1, |car| {
            let (boxes, first) = token(car, "Boxes", 1);
            car.nested_scope(boxes, first, |nets| begin(nets[0].1, "Wash"))
                .unwrap();
            gate.arrivals(1);
            begin(car, "Shift");
            gate.arrivals(2);
        });
        net.step().expect("Weigh waits for the car");
        source.move_on(MINUTE);
        net.catch_up().unwrap();
        let summary = patiently("the run", &mut net, move |net| run(net, mode, until(1)));
        let strip = &names(&net, &summary)[0];
        let by = &["held_still", "abandoned_function"];
        assert_eq!(
            *strip,
            said("fire", "Strip", None, 1, &["Cars"], by),
            "{summary:#?}"
        );
        gate.open();
        returns.take(2);
    }
}

/// `Cut`, async, was handed a loan of the tool and failed; the program keeps the
/// loan, and `Grind` would take the tool. Nothing else is under way in the net.
#[test]
fn a_token_that_a_kept_loan_holds_is_named() {
    for mode in MODES {
        for limits in [Limits::default(), until(0)] {
            let (keep, kept) = std::sync::mpsc::channel();
            let keep = Mutex::new(keep);
            let mut net = still(|b| {
                let tools = b.place::<u32>("Tools");
                b.seed(tools, [1]);
                let tool = (TakeArc::new(tools).named("tool"),);
                b.transition_async("Cut", tool, (), move |tool: Loan<u32>| {
                    keep.lock().unwrap().send(tool).unwrap();
                    async { Err::<(), _>(std::io::Error::other("slipped")) }
                })
                .switched_off_when_failed(true);
                let tool = (TakeArc::new(tools).named("tool"),);
                b.transition("Grind", tool, (), |_: Lent<u32>| {}).inline();
            });
            let pool = Pool::new(1);
            net.set_spawner(pool.spawner()).unwrap();
            let returns = Returns::of(&mut net);
            begin(&mut net, "Cut");
            returns.next();
            net.catch_up().unwrap();
            let loan = kept.recv().unwrap();
            let summary = run(&mut net, mode, limits);
            let reasons: &[EndReason] = match limits.until {
                Some(_) => &[InstantReached, Waits],
                None => &[Waits],
            };
            let named = [said("free_token", "Grind", None, None, &[], &["token"])];
            assert_told(&net, &summary, reasons, &named);
            let HeldBackBy::Token {
                holder: Some(holder),
                ..
            } = &summary.waits_for[0].held_back_by[0]
            else {
                panic!("{summary:?}");
            };
            assert_eq!(
                (holder.name.as_str(), holder.state),
                ("Cut", HolderState::Keeps)
            );
            drop(loan);
        }
    }
}

/// `Tow`, reserved, has taken the car: what is reserved there is named, and
/// `Grind`, which waits for the tool, is not looked at.
#[test]
fn what_is_enabled_in_a_net_whose_token_a_firing_took_is_not_named() {
    for mode in MODES {
        let mut net = still(|b| {
            let cars = b.place_nested::<Net>("Cars");
            let away = b.place_nested::<Net>("Away");
            let car = inner(|b| {
                shared_tool(b, &["Grind"], |_| {});
            });
            b.seed(cars, [car]);
            let car = (TakeArc::new(cars).named("car"),);
            let out = (away.named("away").passing_on("car"),);
            b.transition("Tow", car, out, |car: Lent<Net>| (car.pass_on(),))
                .waits_for_launch();
        });
        in_car(&mut net, 1, |car| begin(car, "Inspect"));
        begin(&mut net, "Tow");
        let summary = run(&mut net, mode, Limits::default());
        let named = [
            said("launch", "Tow", 1, None, &[], &[]),
            said("launch", "Inspect", 1, None, &["Cars"], &["held_net"]),
        ];
        assert_told(&net, &summary, &[Waits], &named);
    }
}

// ----- the order of the names -----------------------------------------------

/// Token 1 carries A, which has B inside; token 2 carries C. In one net a timer
/// comes before a deadline and that before a try, whatever was declared first.
#[test]
fn the_order_things_at_one_instant_come_net_by_net_and_a_net_with_all_inside_it() {
    for mode in MODES {
        let a = inner(|b| {
            b.subnet_place("Inside", inner(|b| timed(b, "in B", 5)));
            timed(b, "in A", 5);
        });
        let c = inner(|b| timed(b, "in C", 5));
        let mut net = still(|b| {
            declining(b, "Charge", 5).net_time_deadline(after(5));
            let cars = b.place_nested::<Net>("Cars");
            b.seed(cars, [a, c]);
            timed(b, "in the net", 5);
            timed(b, "and in the net", 5);
        });
        let summary = run(&mut net, mode, Limits::default());
        let named = [
            said("fire", "in the net", None, 5, &[], &[]),
            said("fire", "and in the net", None, 5, &[], &[]),
            said("deadline", "Charge", 1, 5, &[], &[]),
            said("try", "Charge", 1, 5, &[], &[]),
            said("fire", "in A", None, 5, &["Cars"], &[]),
            said("fire", "in B", None, 5, &["Cars", "Inside"], &[]),
            said("fire", "in C", None, 5, &["Cars"], &[]),
        ];
        assert_told(&net, &summary, &[Waits], &named);
    }
}

#[test]
fn the_order_a_thing_with_an_instant_comes_before_one_with_none() {
    for mode in MODES {
        let mut net = still(|b| {
            reserving(b, "Hold");
            b.subnet_place("Till", inner(|b| timed(b, "Late", 50)));
        });
        begin(&mut net, "Hold");
        let summary = run(&mut net, mode, Limits::default());
        let named = [
            said("fire", "Late", None, 50, &["Till"], &[]),
            said("launch", "Hold", 1, None, &[], &[]),
        ];
        assert_told(&net, &summary, &[Waits], &named);
    }
}

/// `Tow`, reserved, has taken the first car, in which `Wash` is reserved.
#[test]
fn the_order_a_net_whose_token_a_firing_took_comes_after_the_tokens_still_there() {
    for mode in MODES {
        let mut net = still(|b| {
            let cars = b.place_nested::<Net>("Cars");
            let away = b.place_nested::<Net>("Away");
            b.seed(cars, [0, 1].map(|_| inner(|b| reserving(b, "Wash"))));
            let car = (TakeArc::new(cars).named("car"),);
            let out = (away.named("away").passing_on("car"),);
            b.transition("Tow", car, out, |car: Lent<Net>| (car.pass_on(),))
                .waits_for_launch();
        });
        let [first, second] = [1, 2].map(|number| token(&net, "Cars", number).1);
        for number in [1, 2] {
            in_car(&mut net, number, |car| begin(car, "Wash"));
        }
        begin(&mut net, "Tow");
        let summary = run(&mut net, mode, Limits::default());
        let told: Vec<_> = summary
            .waits_for
            .iter()
            .map(|each| {
                let tokens = each.path.iter().map(|step| match step {
                    PathStep::Token { token, .. } => *token,
                    _ => panic!("{each:?}"),
                });
                (each.name.as_deref(), tokens.collect::<Vec<_>>())
            })
            .collect();
        let wash = Some("Wash");
        assert_eq!(
            told,
            [
                (Some("Tow"), vec![]),
                (wash, vec![second]),
                (wash, vec![first])
            ]
        );
        assert!(
            summary
                .waits_for
                .iter()
                .all(|each| each.kind == WaitedForKind::Launch)
        );
    }
}

// ----- what a run asks as it ends -------------------------------------------

/// `Pack`'s guard panics when asked about what `Work` left: the run ends
/// cleanly, and the next run meets the panic.
#[test]
fn a_run_that_ends_at_its_limit_or_stopped_asks_nothing_to_say_why() {
    for mode in MODES {
        for stops in [false, true] {
            let asked = Arc::new(AtomicUsize::new(0));
            let signal = RunSignal::new();
            let mut net = still(|b| {
                let [from, mid] = ["In", "Mid"].map(|name| b.place::<u32>(name));
                b.seed(from, [7]);
                let work = (TakeArc::new(from).named("x"),);
                let out = (mid.named("y").passing_on("x"),);
                let stop = signal.clone();
                b.transition("Work", work, out, move |x: Lent<u32>| {
                    stop.stop();
                    (x.pass_on(),)
                })
                .inline();
                let counts = Arc::clone(&asked);
                let pack = (TakeArc::new(mid).named("x"),);
                b.transition("Pack", pack, (), |_: Lent<u32>| {})
                    .inline()
                    .guard(Guard::function("broken", ("x",), move |_: &u32| {
                        counts.fetch_add(1, Ordering::SeqCst);
                        panic!("the guard is broken")
                    }));
            });
            let summary = match stops {
                true => drivers::run_indefinitely(&mut net, mode, None, &signal, |_| {}).unwrap(),
                false => {
                    let limits = Limits {
                        stop_after_n_firings: Some(1),
                        ..Limits::default()
                    };
                    run(&mut net, mode, limits)
                }
            };
            assert_eq!(asked.load(Ordering::SeqCst), 0);
            let reason = if stops { Stopped } else { LaunchLimitReached };
            assert_told(&net, &summary, &[reason], &[]);
            let next = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run(&mut net, mode, Limits::default())
            }));
            assert!(next.is_err());
            assert_eq!(asked.load(Ordering::SeqCst), 1);
        }
    }
}

type Asked = Arc<Mutex<Vec<(String, u32)>>>;

fn counted(asked: &Asked, name: &str, answers: fn(u32) -> bool) -> Guard {
    let (asked, name) = (Arc::clone(asked), name.to_owned());
    Guard::function(name.clone(), ("x",), move |x: &u32| {
        asked.lock().unwrap().push((name.clone(), *x));
        answers(*x)
    })
}

/// Two free tokens, a guard that takes the first alone and is asked once for
/// each.
#[test]
fn a_run_at_rest_asks_a_guard_no_more_than_its_rounds_did() {
    for mode in MODES {
        for (rate, limits) in [0.0, 1.0]
            .into_iter()
            .flat_map(|rate| [until(0), Limits::default()].map(|limits| (rate, limits)))
        {
            let asked = Asked::default();
            let mut net = net_of(rate, &ManualTime::new(at(0)), |b| {
                let from = b.place::<u32>("In");
                b.seed(from, [1, 2]);
                let x = (TakeArc::new(from).named("x"),);
                b.transition("Work", x, (), |_: Lent<u32>| {})
                    .inline()
                    .guard(counted(&asked, "first", |x| x == 1));
            });
            // The calls are counted, so none is made to check an answer.
            net.check_kept_answers(false);
            let summary = run(&mut net, mode, limits);
            let reasons: &[EndReason] = match limits.until {
                Some(_) => &[InstantReached, AtRest],
                None => &[AtRest],
            };
            assert_told(&net, &summary, reasons, &[]);
            let asked: Vec<u32> = asked.lock().unwrap().iter().map(|(_, x)| *x).collect();
            assert_eq!(asked, [1, 2]);
        }
    }
}

/// The run's rounds enter no held net, so what is enabled there is asked as it
/// ends.
#[test]
fn naming_every_held_net_asks_each_guard_there_once_and_a_net_with_none_nothing_more() {
    for mode in MODES {
        for held in [false, true] {
            let asked = Asked::default();
            let cars = [1, 2].map(|car| {
                let mut car_net = inner(|b| {
                    for name in ["wash", "wax"] {
                        let guard = counted(&asked, &format!("{name} {car}"), |_| true);
                        fire(b, name).guard(guard);
                    }
                });
                car_net.check_kept_answers(false);
                car_net
            });
            let mut net = still(|b| looks_at(b, cars.into()));
            net.check_kept_answers(false);
            if held {
                begin(&mut net, "Look");
            } else {
                // The cars are washed and waxed before `Look` is chosen.
                let look = net.transition_named("Look").unwrap();
                net.switch_off(look).unwrap();
                run(&mut net, mode, Limits::default());
                net.switch_on(look).unwrap();
            }
            let summary = run(&mut net, mode, Limits::default());
            let mut asked: Vec<String> = asked
                .lock()
                .unwrap()
                .iter()
                .map(|(name, _)| name.clone())
                .collect();
            asked.sort();
            assert_eq!(asked, ["wash 1", "wash 2", "wax 1", "wax 2"]);
            let kinds: Vec<_> = summary.waits_for.iter().map(|each| each.kind).collect();
            let held_net = WaitedForKind::Held;
            match held {
                true => assert_eq!(kinds, [WaitedForKind::Launch, held_net, held_net]),
                false => assert_eq!(kinds, [WaitedForKind::Launch]),
            }
        }
    }
}

/// `Look`, reserved, reads the first token of each place, and one of `Left` is
/// free: to name the token that is in the way, each transition's guard is asked
/// once of the free one. One that panics then ends no run.
#[test]
fn naming_every_token_in_use_searches_again_once_for_each_transition_with_two() {
    type Pairs = Arc<Mutex<Vec<(&'static str, u32, u32)>>>;
    for mode in MODES {
        for broken in [false, true] {
            let asked = Pairs::default();
            let mut net = still(|b| {
                let [left, right, looks] =
                    ["Left", "Right", "Looks"].map(|name| b.place::<u32>(name));
                b.seed(left, [1, 7]);
                b.seed(right, [2]);
                b.seed(looks, [1]);
                let arcs = (
                    ReadArc::new(left).named("a"),
                    ReadArc::new(right).named("b"),
                    TakeArc::new(looks).named("x"),
                );
                b.transition("Look", arcs, (), |_: &u32, _: &u32, _: Lent<u32>| {})
                    .waits_for_launch();
                for name in ["Glue", "Screw"] {
                    let arcs = (
                        TakeArc::new(left).named("a"),
                        TakeArc::new(right).named("b"),
                    );
                    let asked = Arc::clone(&asked);
                    let guard = move |a: &u32, b: &u32| {
                        asked.lock().unwrap().push((name, *a, *b));
                        assert!(!broken || name == "Glue" || *a == 1, "it is broken");
                        true
                    };
                    b.transition(name, arcs, (), |_: Lent<u32>, _: Lent<u32>| {})
                        .inline()
                        .guard(Guard::function(name, ("a", "b"), guard));
                }
            });
            net.check_kept_answers(false);
            begin(&mut net, "Look");
            let summary = run(&mut net, mode, Limits::default());
            let named = [
                said("launch", "Look", 1, None, &[], &[]),
                said("free_token", "Glue", None, None, &[], &["token"]),
                said("free_token", "Screw", None, None, &[], &["token"]),
            ];
            assert_told(&net, &summary, &[Waits], &named);
            for each in &summary.waits_for[1..] {
                let HeldBackBy::Token {
                    token: Some(token), ..
                } = &each.held_back_by[0]
                else {
                    panic!("{each:?}");
                };
                assert!(broken || token.name == "Right", "{each:?}");
            }
            let mut asked = std::mem::take(&mut *asked.lock().unwrap());
            asked.sort_unstable();
            assert_eq!(
                asked,
                [
                    ("Glue", 1, 2),
                    ("Glue", 7, 2),
                    ("Screw", 1, 2),
                    ("Screw", 7, 2)
                ]
            );
        }
    }
}

/// Every name of an enum, as the protocol writes it.
#[test]
fn a_kind_and_a_reason_are_told_by_name() {
    let reasons = [
        InstantReached,
        Stopped,
        LaunchLimitReached,
        Waits,
        HorizonReached,
        AtRest,
    ];
    assert!(reasons.is_sorted());
    assert_eq!(
        reasons.map(EndReason::name),
        [
            "instant_reached",
            "stopped",
            "launch_limit_reached",
            "waiting",
            "horizon_reached",
            "at_rest"
        ]
    );
    let whys = [
        NotFiredHere::Around,
        NotFiredHere::Driven,
        NotFiredHere::HeldStill,
    ];
    assert_eq!(
        whys.map(NotFiredHere::name),
        ["around", "driven", "held_still"]
    );
}
