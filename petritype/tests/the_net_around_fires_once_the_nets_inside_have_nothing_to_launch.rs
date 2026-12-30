//! The net around an inner-first place fires once the nets there have
//! nothing to launch (`rules/nets-inside-nets.md` 23), in either mode: a
//! firing in flight there that the program launched, before the run or as
//! it goes, holds the net around back no more than it does in an unnamed
//! fire. A firing a concurrent run launched there holds it back no more
//! either (`a_concurrent_run_goes_through_nets_inside_by_rounds.rs`).
//!
//! In each net `Work`, in the box, waits at a gate that only `Release`
//! opens, so a run that holds `Release` back until `Work` lands never ends.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, Limits, Mode, RunSignal};
use petritype::{
    Clock, Event, Launch, Lent, Net, NetBuilder, PlaceId, PlaceRef, Stepping, TakeArc, Timing,
};

use crate::support;
use support::gate::{Gate, patiently};

const MODES: [Mode; 2] = [Mode::Sequential, Mode::Concurrent];

/// The inline transitions fired, in order.
type Fired = Arc<Mutex<Vec<&'static str>>>;

/// `name`, inline, which takes the token of its own place, notes that it
/// fired and opens `opens`.
fn noting(b: &mut NetBuilder, name: &'static str, seeded: bool, fired: &Fired, opens: &Gate) {
    let from = b.place::<u32>(format!("In {name}"));
    if seeded {
        b.seed(from, [1]);
    }
    let (fired, opens) = (Arc::clone(fired), opens.clone());
    b.transition(
        name,
        (TakeArc::new(from).named("x"),),
        (),
        move |_: Lent<u32>| {
            fired.lock().unwrap().push(name);
            opens.open();
        },
    )
    .inline();
}

/// The box: `Work`, on a thread, which waits at `gate`, its first try
/// declined where it `tries` again after a wait; and `Note`, with something
/// to launch where `notes`.
fn boxed(gate: &Gate, tries: Option<Duration>, notes: bool, fired: &Fired) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let jobs = b.place::<u32>("Jobs");
    b.seed(jobs, [1]);
    let (held, declines) = (gate.clone(), AtomicBool::new(tries.is_some()));
    let mut work = b.transition(
        "Work",
        (TakeArc::new(jobs).named("job"),),
        (),
        move |_: Lent<u32>| {
            if declines.swap(false, Ordering::SeqCst) {
                return Err(std::io::Error::other("declined"));
            }
            held.pass();
            Ok(())
        },
    );
    work.real_time_limit(Duration::from_secs(600));
    if let Some(wait) = tries {
        work.tries(2).wait_between_tries(Timing::after(wait));
    }
    noting(&mut b, "Note", notes, fired, &Gate::new());
    b.build().unwrap()
}

/// The net around, on a clock that stands still, with `inner` in `Boxes`.
fn around(inner: Net, stepping: Stepping) -> (NetBuilder, PlaceRef<Net>) {
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::simulated(SystemTime::UNIX_EPOCH));
    let boxes = b.place_nested::<Net>("Boxes");
    b.stepping(boxes, stepping);
    b.seed(boxes, [inner]);
    (b, boxes)
}

/// `act` done by the program in the box on `boxes`.
fn in_the_box<R>(net: &mut Net, boxes: PlaceId, act: impl FnOnce(&mut Net) -> R) -> R {
    let token = net.tokens(boxes).next().expect("the box").0;
    net.nested_scope(boxes, token, |nets| act(&mut *nets[0].1))
        .unwrap()
}

fn work(net: &mut Net) {
    let work = net.transition_named("Work").unwrap();
    net.fire(work).unwrap().expect("named");
}

/// `Work` launched before the run, with `Note` to launch in the box or not:
/// the run fires `Note` first, then `Release`.
#[test]
fn a_firing_launched_before_the_run_does_not_hold_the_net_around_back() {
    for notes in [false, true] {
        for mode in MODES {
            let (gate, fired) = (Gate::new(), Fired::default());
            let inner = boxed(&gate, None, notes, &fired);
            let (mut b, boxes) = around(inner, Stepping::InnerFirst);
            noting(&mut b, "Release", true, &fired, &gate);
            let mut net = b.build().unwrap();
            in_the_box(&mut net, boxes.id(), work);
            gate.arrivals(1);
            let summary = patiently(&format!("{mode:?}"), &mut net, move |net| {
                drivers::run(net, mode, Limits::default())
            });
            assert!(summary.unwrap().quiesced, "{mode:?}");
            let expected: &[&str] = if notes {
                &["Note", "Release"]
            } else {
                &["Release"]
            };
            assert_eq!(*fired.lock().unwrap(), expected, "{mode:?}");
        }
    }
}

/// So where the program launches it as an endless run goes, from its
/// `each_round`; and where the box is inside another, `deeper`.
#[test]
fn nor_does_one_the_program_launches_as_a_run_goes() {
    for deeper in [false, true] {
        for mode in MODES {
            let (gate, fired) = (Gate::new(), Fired::default());
            let inner = boxed(&gate, None, false, &fired);
            let (mut b, boxes) = if deeper {
                let (yard, _) = around(inner, Stepping::InnerFirst);
                around(yard.build().unwrap(), Stepping::InnerFirst)
            } else {
                around(inner, Stepping::InnerFirst)
            };
            noting(&mut b, "Release", false, &fired, &gate);
            let mut net = b.build().unwrap();
            let asks = net.place_ref::<u32>("In Release").unwrap();
            let summary = patiently(&format!("{mode:?}"), &mut net, move |net| {
                let signal = RunSignal::new();
                let mut launched = false;
                drivers::run_indefinitely(net, mode, None, &signal, |net| {
                    if !launched {
                        launched = true;
                        in_the_box(net, boxes.id(), |inner| {
                            if deeper {
                                let boxes = inner.place_named("Boxes").unwrap();
                                in_the_box(inner, boxes, work);
                            } else {
                                work(inner);
                            }
                        });
                        net.put(asks, 1);
                    } else if net.in_flight_summary().in_flight == 0 && net.count(asks.id()) == 0 {
                        signal.stop();
                    }
                })
            });
            assert_eq!(summary.unwrap().counts.landed, 2, "{mode:?}, {deeper}");
            assert_eq!(*fired.lock().unwrap(), ["Release"], "{mode:?}, {deeper}");
        }
    }
}

/// Nor does a later try the run launches, whoever launched the firing: a try
/// due launches before anything is chosen, in whichever net, and the net
/// around then takes its turn. So too where a concurrent run launched the
/// firing. A run that fires one firing at a time waits for each try of a firing
/// it launched (`rules/firing.md` 4).
#[test]
fn nor_does_a_later_try_the_run_launches() {
    for by_the_run in [false, true] {
        for mode in MODES {
            if by_the_run && mode == Mode::Sequential {
                continue;
            }
            let (gate, fired) = (Gate::new(), Fired::default());
            let wait = Duration::from_secs(if by_the_run { 0 } else { 5 });
            let inner = boxed(&gate, Some(wait), false, &fired);
            let (mut b, boxes) = around(inner, Stepping::InnerFirst);
            noting(&mut b, "Release", true, &fired, &gate);
            let mut net = b.build().unwrap();
            if !by_the_run {
                in_the_box(&mut net, boxes.id(), |inner| {
                    let work = inner.transition_named("Work").unwrap();
                    inner.fire_with(work, Launch::WAIT).unwrap();
                });
                net.advance_by(wait).unwrap();
            }
            let case = format!("{mode:?}, by the run {by_the_run}");
            let summary = patiently(&case, &mut net, move |net| {
                drivers::run(net, mode, Limits::default())
            });
            assert!(summary.unwrap().quiesced, "{case}");
            assert_eq!(net.in_flight_summary().between_tries, 0, "{case}");
        }
    }
}

/// `Release` is in a net of an outer-first place, which fires once the net
/// around has nothing to fire and nothing in flight, whatever is in flight
/// in the box, inner first or taking turns.
#[test]
fn nor_does_it_hold_back_an_outer_first_net() {
    for stepping in [Stepping::InnerFirst, Stepping::TakeTurns] {
        for mode in MODES {
            let (gate, fired) = (Gate::new(), Fired::default());
            let inner = boxed(&gate, None, true, &fired);
            let (mut b, boxes) = around(inner, stepping);
            let mut last = NetBuilder::new();
            last.exposed();
            noting(&mut last, "Release", true, &fired, &gate);
            let lasts = b.place_nested::<Net>("Lasts");
            b.stepping(lasts, Stepping::OuterFirst);
            b.seed(lasts, [last.build().unwrap()]);
            let mut net = b.build().unwrap();
            in_the_box(&mut net, boxes.id(), work);
            gate.arrivals(1);
            let summary = patiently(&format!("{mode:?}"), &mut net, move |net| {
                drivers::run(net, mode, Limits::default())
            });
            assert!(summary.unwrap().quiesced, "{stepping:?}, {mode:?}");
            assert_eq!(
                *fired.lock().unwrap(),
                ["Note", "Release"],
                "{stepping:?}, {mode:?}"
            );
        }
    }
}

/// In the net run itself a sequential run chooses nothing while its own
/// firing's next try is in flight, and one at its limit on launches lands the
/// try, which is no new firing.
#[test]
fn a_sequential_run_lands_its_own_firing_s_next_try_before_it_chooses_again() {
    for capped in [false, true] {
        for boxed_in in [false, true] {
            let case = format!("capped {capped}, in the box {boxed_in}");
            let fired = Fired::default();
            let gate = Gate::opened();
            let inner = boxed(&gate, Some(Duration::ZERO), !boxed_in, &fired);
            let mut net = if boxed_in {
                let (b, _) = around(inner, Stepping::InnerFirst);
                b.build().unwrap()
            } else {
                inner
            };
            net.record_events(true);
            let limits = Limits {
                stop_after_n_firings: capped.then_some(1),
                ..Limits::default()
            };
            let summary = patiently(&case, &mut net, move |net| {
                drivers::run(net, Mode::Sequential, limits)
            });
            let summary = summary.unwrap();
            assert_eq!(net.in_flight_summary().between_tries, 0, "{case}");
            assert_eq!(net.in_flight_summary().in_flight, 0, "{case}");
            assert_eq!(summary.quiesced, !capped, "{case}");
            let told: Vec<&str> = net.drain_events().map(told).collect();
            let work = ["launched", "try failed", "try launched", "landed"];
            let note = &["launched", "landed"][..if capped || boxed_in { 0 } else { 2 }];
            assert_eq!(told, [&work[..], note].concat(), "{case}");
        }
    }
}

/// What `event` tells of a firing, in whichever net.
fn told(event: Event) -> &'static str {
    match event {
        Event::Nested { event, .. } => told(*event),
        Event::Launched { .. } => "launched",
        Event::TryFailed { .. } => "try failed",
        Event::TryLaunched { .. } => "try launched",
        Event::Landed { .. } => "landed",
        _ => "else",
    }
}
