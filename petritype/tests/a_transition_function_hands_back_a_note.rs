//! A transition function hands back a note, what its firing meant, by
//! calling `FiringInfo::note` with a text, on a thread or inline alike: one
//! note for a firing, a later text replacing an earlier one and an empty
//! text clearing it. It is told only with the firing's landing, on its
//! `Event::Landed` and in its `Outcome::Landed`, which `fire`, `step` and
//! `launch` hand back; a firing that fails tells none, and a note set once
//! the function has returned or the firing is abandoned is dropped. It is
//! no part of the marking.

use std::sync::{Arc, Mutex, mpsc};

use petritype::control::Value;
use petritype::{
    AskFiring, Event, FailureKind, Firing, FiringInfo, Launch, Lent, Net, NetBuilder, Outcome,
    PassOn, Placement, PlacementFunction, TakeArc,
};

use crate::support;
use support::gate::{Gate, PATIENCE, Returns};

/// The note of each landing the net told, in order.
fn landed_notes(net: &mut Net) -> Vec<Option<String>> {
    net.drain_events()
        .filter_map(|event| match event {
            Event::Landed { note, .. } => Some(note),
            _ => None,
        })
        .collect()
}

/// The note of a firing that landed.
fn note_of(firing: &Firing) -> Option<&str> {
    match firing.outcome() {
        Some(Outcome::Landed { note, .. }) => note.as_deref(),
        other => panic!("the firing did not land: {other:?}"),
    }
}

/// How a firing that failed failed.
fn failure_of(firing: &Firing) -> FailureKind {
    match firing.outcome() {
        Some(Outcome::Failed(failed)) => failed.kind,
        other => panic!("the firing did not fail: {other:?}"),
    }
}

#[test]
fn a_transition_function_on_a_thread_or_inline_sets_the_note_its_landing_tells() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [2, 3]);
    let threaded = b
        .transition(
            "Threaded",
            (TakeArc::new(inbox).named("inbox"), AskFiring),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>, firing: FiringInfo| {
                firing.note(&format!("a casualty at hub {}", *n));
                (n.pass_on(),)
            },
        )
        .id();
    let inline = b
        .transition(
            "Inline",
            (TakeArc::new(inbox).named("inbox"), AskFiring),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>, firing: FiringInfo| {
                firing.note(&format!("inline at hub {}", *n));
                (n.pass_on(),)
            },
        )
        .inline()
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);

    let on_a_thread = net.fire_with(threaded, Launch::WAIT).unwrap().unwrap();
    let here = net.fire_with(inline, Launch::WAIT).unwrap().unwrap();

    assert_eq!(note_of(&on_a_thread), Some("a casualty at hub 2"));
    assert_eq!(note_of(&here), Some("inline at hub 3"));
    assert_eq!(
        landed_notes(&mut net),
        [
            Some("a casualty at hub 2".to_owned()),
            Some("inline at hub 3".to_owned())
        ]
    );
}

#[test]
fn step_and_launch_hand_back_the_note_of_a_firing_that_landed() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    let held = b.place::<u32>("Held");
    b.seed(inbox, [4]);
    b.seed(held, [5]);
    b.transition(
        "Count",
        (TakeArc::new(inbox).named("inbox"), AskFiring),
        (out.named("out").passing_on("inbox"),),
        |n: Lent<u32>, firing: FiringInfo| {
            firing.note("counted");
            (n.pass_on(),)
        },
    );
    let release = b
        .transition(
            "Release",
            (TakeArc::new(held).named("held"), AskFiring),
            (out.named("out").passing_on("held"),),
            |n: Lent<u32>, firing: FiringInfo| {
                if let Value::Text(reason) = firing.launch_value() {
                    firing.note(&format!("held for the {reason}"));
                }
                (n.pass_on(),)
            },
        )
        .waits_for_launch()
        .id();
    let mut net = b.build().unwrap();

    let stepped = net.step_with(Launch::WAIT).unwrap();
    let [counted, reserved] = &stepped[..] else {
        panic!("a step launches Count and reserves Release: {stepped:?}");
    };
    assert_eq!(note_of(counted), Some("counted"));
    assert!(reserved.is_reserved(), "no note before a landing");
    assert_eq!(reserved.transition(), release);

    let launched = net
        .launch_with(release, Value::Text("parade".into()), Launch::WAIT)
        .unwrap();
    assert_eq!(note_of(&launched), Some("held for the parade"));
}

#[test]
fn a_later_note_replaces_the_earlier_and_an_empty_text_clears_it() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 2, 3]);
    b.transition(
        "Note",
        (TakeArc::new(inbox).named("inbox"), AskFiring),
        (out.named("out").passing_on("inbox"),),
        |n: Lent<u32>, firing: FiringInfo| {
            match *n {
                1 => {
                    firing.note("first");
                    firing.note("second");
                }
                2 => {
                    firing.note("first");
                    firing.note("");
                }
                _ => {}
            }
            (n.pass_on(),)
        },
    );
    let mut net = b.build().unwrap();
    net.record_events(true);

    for _ in 0..3 {
        net.fire_with(None, Launch::WAIT).unwrap().unwrap();
    }

    assert_eq!(
        landed_notes(&mut net),
        [Some("second".to_owned()), None, None]
    );
}

#[derive(Debug)]
struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("refused")
    }
}

impl std::error::Error for Refused {}

/// A transition function that fails, panics, or returns what cannot be
/// placed tells no note, though it set one.
#[test]
fn a_firing_that_fails_tells_no_note() {
    let mut b = NetBuilder::new();
    let out = b.place::<u32>("Out");
    // An arc of no transition's.
    let elsewhere = b.place::<u32>("Elsewhere").named("elsewhere").arc_ref();
    let inboxes = [
        b.place::<u32>("Refusing"),
        b.place::<u32>("Panicking"),
        b.place::<u32>("Misplacing"),
    ];
    for inbox in inboxes {
        b.seed(inbox, [1]);
    }
    let refuse = b
        .transition(
            "Refuse",
            (TakeArc::new(inboxes[0]).named("inbox"), AskFiring),
            (out.named("out"),),
            |_: Lent<u32>, firing: FiringInfo| -> Result<(u32,), Refused> {
                firing.note("refused");
                Err(Refused)
            },
        )
        .id();
    let panic = b
        .transition(
            "Panic",
            (TakeArc::new(inboxes[1]).named("inbox"), AskFiring),
            (out.named("out"),),
            |_: Lent<u32>, firing: FiringInfo| -> (u32,) {
                firing.note("panicked");
                panic!("the function gives up")
            },
        )
        .id();
    let misplace = b
        .transition(
            "Misplace",
            (TakeArc::new(inboxes[2]).named("inbox"), AskFiring),
            (out.named("out"),),
            (|n: Lent<u32>, firing: FiringInfo| {
                firing.note("misplaced");
                n.pass_on()
            })
            .placement_function("astray", move |n: PassOn<u32>| {
                Placement::new().along(&elsewhere, n)
            }),
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);

    let failed: Vec<FailureKind> = [refuse, panic, misplace]
        .into_iter()
        .map(|transition| {
            let firing = net.fire_with(transition, Launch::WAIT).unwrap().unwrap();
            failure_of(&firing)
        })
        .collect();

    assert_eq!(
        failed,
        [
            FailureKind::TransitionFunction,
            FailureKind::TransitionFunction,
            FailureKind::Unplaced
        ]
    );
    let events: Vec<Event> = net.drain_events().collect();
    let failures = events
        .iter()
        .filter(|event| matches!(event, Event::Failed { .. }))
        .count();
    assert_eq!(failures, 3);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, Event::Landed { .. })),
        "nothing landed: {events:?}"
    );
}

/// A note set once the transition function has returned, by a copy of its
/// firing it kept, is dropped: the landing tells the note the function set
/// while it ran.
#[test]
fn a_note_set_after_the_transition_function_returned_is_dropped() {
    let kept: Arc<Mutex<Option<FiringInfo>>> = Arc::default();
    let keep = Arc::clone(&kept);
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let work = b
        .transition(
            "Work",
            (TakeArc::new(inbox).named("inbox"), AskFiring),
            (out.named("out").passing_on("inbox"),),
            move |n: Lent<u32>, firing: FiringInfo| {
                firing.note("in time");
                *keep.lock().unwrap() = Some(firing);
                (n.pass_on(),)
            },
        )
        .id();
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);

    let firing = net.fire(work).unwrap().expect("named");
    returns.next();
    let late = kept
        .lock()
        .unwrap()
        .take()
        .expect("the function kept its firing");
    late.note("too late");
    net.wait(std::slice::from_ref(&firing)).unwrap();

    assert_eq!(note_of(&firing), Some("in time"));
    late.note("after the landing");
    assert_eq!(note_of(&firing), Some("in time"), "told once");
}

/// A function whose firing was cancelled runs on, abandoned: a note it sets
/// then is dropped, with no error, and the firing tells none.
#[test]
fn a_note_set_by_an_abandoned_function_is_dropped_without_an_error() {
    let gate = Gate::new();
    let held = gate.clone();
    let (told, heard) = mpsc::channel();
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let work = b
        .transition(
            "Work",
            (TakeArc::new(inbox).named("inbox"), AskFiring),
            (out.named("out").passing_on("inbox"),),
            move |n: Lent<u32>, firing: FiringInfo| {
                firing.note("before");
                held.pass();
                let abandoned = firing.abandoned();
                firing.note("after");
                told.send(abandoned).unwrap();
                (n.pass_on(),)
            },
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let returns = Returns::of(&mut net);

    let firing = net.fire(work).unwrap().expect("named");
    gate.arrivals(1);
    net.cancel_in_flight();
    gate.open();
    assert!(
        heard.recv_timeout(PATIENCE).unwrap(),
        "the note was set on an abandoned firing"
    );
    returns.next();
    net.catch_up().unwrap();

    assert_eq!(failure_of(&firing), FailureKind::Cancelled);
    assert_eq!(landed_notes(&mut net), [], "nothing landed");
    assert_eq!(net.count(out.id()), 0);
}

/// Two nets alike but for the note their transition function sets save the
/// same marking, while that function is in flight and once it has landed: a
/// save holds no note.
#[cfg(feature = "serde")]
#[test]
fn a_note_is_no_part_of_the_marking() {
    fn build(gate: &Gate, note: &'static str) -> Net {
        let gate = gate.clone();
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.serializable(inbox);
        b.serializable(out);
        b.seed(inbox, [1]);
        b.transition(
            "Work",
            (TakeArc::new(inbox).named("inbox"), AskFiring),
            (out.named("out").passing_on("inbox"),),
            move |n: Lent<u32>, firing: FiringInfo| {
                firing.note(note);
                gate.pass();
                (n.pass_on(),)
            },
        );
        b.build().unwrap()
    }
    let saved = |net: &Net| serde_json::to_string(&net.export_marking().unwrap()).unwrap();
    let gate = Gate::new();
    let mut noted = build(&gate, "a casualty at hub 2");
    let mut plain = build(&gate, "");

    let firings = [
        noted.fire(None).unwrap().expect("enabled"),
        plain.fire(None).unwrap().expect("enabled"),
    ];
    gate.arrivals(2);
    assert_eq!(saved(&noted), saved(&plain), "in flight");
    assert!(!saved(&noted).contains("casualty"));

    gate.open();
    noted.wait(&firings[..1]).unwrap();
    plain.wait(&firings[1..]).unwrap();
    assert_eq!(note_of(&firings[0]), Some("a casualty at hub 2"));
    assert_eq!(note_of(&firings[1]), None);
    assert_eq!(saved(&noted), saved(&plain), "landed");
}
