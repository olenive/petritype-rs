//! A transition function may ask for its firing: `AskFiring` among a
//! transition's inputs hands the function a read-only `FiringInfo`, with
//! the firing's id, the real time it has left, and whether the engine has
//! abandoned it, read from the clock, on time. A function that does not ask
//! is written without it.

use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use petritype::{
    AskFiring, Event, FailureKind, FiringId, FiringInfo, Inputs, Lent, NetBuilder, Param, TakeArc,
};

use crate::support;
use support::Waiting;
use support::gate::PATIENCE;

const LIMIT: Duration = Duration::from_millis(80);

#[test]
fn a_transition_function_reads_its_firings_id_and_the_time_it_has_left() {
    let seen: Arc<Mutex<Vec<(FiringId, Duration, bool)>>> = Arc::default();
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 2]);
    b.param("scale", 3_u32);
    let saw = Arc::clone(&seen);
    b.transition(
        "Scale",
        (
            TakeArc::new(inbox).named("inbox"),
            AskFiring,
            Param::<u32>::named("scale"),
        ),
        (out.named("out"),),
        move |n: Lent<u32>, firing: FiringInfo, scale: u32| {
            saw.lock()
                .unwrap()
                .push((firing.id(), firing.real_time_left(), firing.abandoned()));
            (*n * scale,)
        },
    )
    .real_time_limit(Duration::from_secs(10));
    let mut net = b.build().unwrap();
    net.record_events(true);
    // Each transition function read its time left between these two
    // instants, so no more than this time had gone from its limit.
    let before = Instant::now();
    net.step_one().unwrap();
    net.step_one().unwrap();
    let took = before.elapsed();

    let launched: Vec<FiringId> = net
        .drain_events()
        .filter_map(|event| match event {
            Event::Launched { firing, .. } => Some(firing),
            _ => None,
        })
        .collect();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.iter().map(|s| s.0).collect::<Vec<_>>(), launched);
    for &(_, left, abandoned) in seen.iter() {
        assert!(
            left >= Duration::from_secs(10).saturating_sub(took) && left <= Duration::from_secs(10),
            "{left:?} left after {took:?}"
        );
        assert!(!abandoned);
    }
    // The arguments around it are where they were.
    let landed: Vec<u32> = net
        .tokens(out.id())
        .map(|(id, _)| *net.token::<u32>(out.id(), id).unwrap())
        .collect();
    assert_eq!(landed, [3, 6]);
    // No arc of the net is the firing.
    let (_, info) = net.transitions().next().unwrap();
    assert_eq!(info.input_names, ["inbox"]);
}

/// A transition function that runs out of its limit reads that it is
/// abandoned from the clock, on time, though no call has been made on the
/// net, which notices only at its next call that lands; and its time left
/// is none. The function waits out the time it has left, then reads until
/// it is abandoned, which it gives up on after [`PATIENCE`].
#[test]
fn a_transition_function_past_its_limit_reads_that_it_is_abandoned() {
    let (told, heard) = mpsc::channel();
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    b.transition(
        "Slow",
        (TakeArc::new(inbox).named("inbox"), AskFiring),
        (out.named("out").passing_on("inbox"),),
        move |n: Lent<u32>, firing: FiringInfo| {
            let before = firing.abandoned();
            thread::sleep(firing.real_time_left());
            let waited = Instant::now();
            while !firing.abandoned() {
                assert!(
                    waited.elapsed() < PATIENCE,
                    "the function never read that it was abandoned"
                );
                thread::sleep(Duration::from_millis(1));
            }
            told.send((before, firing.real_time_left(), firing.id()))
                .unwrap();
            (n.pass_on(),)
        },
    )
    .real_time_limit(LIMIT);
    let mut net = b.build().unwrap();
    let slow = net.transition_named("Slow").unwrap();
    let firing = net.fire(slow).unwrap().expect("named");
    let (before, left, asked) = heard
        .recv_timeout(PATIENCE)
        .expect("the function reads that it is abandoned");
    assert!(!before, "in time at first");
    assert_eq!((left, asked), (Duration::ZERO, firing.id()));
    assert!(
        firing.outcome().is_none(),
        "the net has noticed nothing yet"
    );
    let outcomes = net.wait(&[firing]).unwrap();
    assert_eq!(
        outcomes[0].failure().map(|failed| failed.kind),
        Some(FailureKind::TimedOut),
        "and its result is refused"
    );
    assert_eq!(net.count(out.id()), 0);
}

/// A transition function that takes its inputs as a struct asks for its
/// firing by a field.
#[derive(Inputs)]
struct Stamped<'a> {
    parcel: Lent<'a, u32>,
    firing: FiringInfo,
}

#[test]
fn a_struct_of_inputs_asks_for_its_firing_by_a_field() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<(u32, u64)>("Out");
    b.seed(inbox, [9]);
    b.transition(
        "Stamp",
        (StampedArcs {
            parcel: TakeArc::new(inbox),
            firing: AskFiring,
        },),
        (out.named("out"),),
        |inputs: Stamped<'_>| ((*inputs.parcel, inputs.firing.id().get()),),
    );
    let mut net = b.build().unwrap();
    net.step_one().unwrap();
    let (stamped, _) = net.tokens(out.id()).next().unwrap();
    assert_eq!(net.token::<(u32, u64)>(out.id(), stamped), Some(&(9, 1)));
}
