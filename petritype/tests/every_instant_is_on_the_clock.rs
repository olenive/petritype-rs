//! Every instant a net tells is on the clock of its tree: when a firing was
//! reserved and launched, in its events, the firings in flight and
//! reserved, the outcome of a `fire`, the holders and the summary, and the
//! firing information a transition function asks for. On a clock that
//! stands still many firings share an instant, so nothing orders by instant
//! alone: among equal instants, firing ids order within a net and the walk
//! of the tree across nets.

use std::time::{Duration, SystemTime};

use petritype::control::Value;
use petritype::{
    AskFiring, Clock, Event, FiringInfo, Launch, Lent, ManualTime, Net, NetBuilder, ReadArc,
    TakeArc,
};

use crate::support;
use support::gate::{Gate, PATIENCE};

const ROOM: Launch = Launch {
    threads: std::num::NonZeroUsize::new(8),
    wait: false,
};

fn start() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

/// Every place a firing's instants are told, on a simulated clock that
/// stands still: each the clock's reading at that moment, which advancing
/// it moves.
#[test]
fn a_firing_s_instants_are_the_clock_s_readings() {
    let gate = Gate::new();
    let (seen, heard) = std::sync::mpsc::channel();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()));
    let job = b.place::<u32>("Job");
    let done = b.place::<u32>("Done");
    b.seed(job, [1, 2]);
    let held = gate.clone();
    let work = b
        .transition(
            "Work",
            (TakeArc::new(job).named("job"), AskFiring),
            (done.named("done").passing_on("job"),),
            move |n: Lent<u32>, firing: FiringInfo| {
                let _ = seen.send(firing.launched_at());
                held.pass();
                (n.pass_on(),)
            },
        )
        .auto_concurrency(2)
        .waits_for_launch()
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);

    let first = net.fire_with(work, ROOM).unwrap().expect("named");
    net.advance_by(Duration::from_secs(5)).unwrap();
    let second = net.fire_with(work, ROOM).unwrap().expect("named");
    let reserved = net.firings_reserved();
    assert_eq!(
        reserved
            .iter()
            .map(|each| each.reserved_at)
            .collect::<Vec<_>>(),
        [start(), start() + Duration::from_secs(5)]
    );
    assert_eq!(first.reserved_at(), Some(start()));

    net.advance_by(Duration::from_secs(5)).unwrap();
    let first = net.launch_with(first.id(), Value::None, ROOM).unwrap();
    let second = net.launch_with(second.id(), Value::None, ROOM).unwrap();
    let ten = start() + Duration::from_secs(10);
    let told: Vec<SystemTime> = (0..2)
        .map(|_| heard.recv_timeout(PATIENCE).expect("each function starts"))
        .collect();
    assert_eq!(
        told,
        [ten, ten],
        "the function is told its launch on the clock"
    );
    assert_eq!(
        (first.launched_at(), second.launched_at()),
        (Some(ten), Some(ten))
    );
    assert!(
        net.firings_in_flight()
            .iter()
            .all(|each| each.launched_at == ten)
    );
    let summary = net.in_flight_summary();
    let longest = summary.longest.expect("two in flight");
    assert_eq!(
        (longest.firing, longest.launched_at),
        (first.id(), ten),
        "at the same instant, the lower id"
    );
    let events: Vec<Event> = net.drain_events().collect();
    let instants: Vec<SystemTime> = events
        .iter()
        .filter_map(|event| match event {
            Event::Reserved { reserved_at, .. } => Some(*reserved_at),
            Event::Launched { launched_at, .. } => Some(*launched_at),
            _ => None,
        })
        .collect();
    assert_eq!(
        instants,
        [start(), start() + Duration::from_secs(5), ten, ten]
    );
    gate.open();
    net.wait(&[first, second]).unwrap();
}

/// The real clock's readings are its source's time of day, a whole
/// millisecond.
#[test]
fn a_real_clock_stamps_its_source_s_time_of_day() {
    let hand = ManualTime::new(start() + Duration::from_micros(2_500));
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let job = b.place::<u32>("Job");
    b.seed(job, [1]);
    let work = b
        .transition(
            "Work",
            (TakeArc::new(job).named("job"),),
            (),
            |_: Lent<u32>| {},
        )
        .id();
    let mut net = b.build().unwrap();
    hand.move_on(Duration::from_secs(7));
    let firing = net.fire_with(work, Launch::WAIT).unwrap().expect("named");
    assert_eq!(
        firing.launched_at(),
        Some(start() + Duration::from_secs(7) + Duration::from_millis(2))
    );
}

/// A token read by a firing of the net around and by one of its subnet at
/// the same instant is held by both: the net asked first, as the walk of
/// the tree meets it, whatever the ids; and the firing in the subnet,
/// launched at that instant first, is not the longest in flight, since
/// only a firing launched strictly earlier is longer than one met before
/// it.
#[test]
fn at_one_instant_the_walk_orders_the_nets() {
    let gate = Gate::new();
    let (checking, looking) = (gate.clone(), gate.clone());
    let mut b = NetBuilder::new();
    let bay = b.place::<u32>("Bay");
    b.port(bay);
    b.seed(bay, [5]);
    let check = b
        .transition(
            "Check",
            (ReadArc::new(bay).named("bay"),),
            (),
            move |_: &u32| checking.pass(),
        )
        .id();
    let dock = b.build().unwrap();
    let dock_id = dock.id();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()));
    let harbour = b.subnet_place("Harbour", dock);
    let window = b.port_of::<u32>(harbour, "Bay");
    let look = b
        .transition(
            "Look",
            (ReadArc::new(window).named("bay"),),
            (),
            move |_: &u32| looking.pass(),
        )
        .id();
    let mut net = b.build().unwrap();
    let checked = net
        .subnet_scope(harbour.id(), |dock| dock.fire_with(check, ROOM))
        .unwrap()
        .unwrap()
        .expect("named");
    let looked = net.fire_with(look, ROOM).unwrap().expect("named");
    gate.arrivals(2);
    assert_eq!(checked.id(), looked.id(), "both the first of their nets");

    let (token, _) = net.tokens(window.id()).next().unwrap();
    let held: Vec<_> = net
        .token_held_by(window.id(), token)
        .into_iter()
        .map(|each| (each.firing, each.net))
        .collect();
    assert_eq!(held, [(looked.id(), net.id()), (checked.id(), dock_id)]);
    let longest = net.in_flight_summary().longest.expect("in flight");
    assert_eq!(
        (longest.firing, longest.path.is_empty()),
        (looked.id(), true),
        "the net's own, met first"
    );
    gate.open();
    net.wait(&[looked]).unwrap();
    net.subnet_scope(harbour.id(), |dock| dock.wait(&[checked]).map(drop))
        .unwrap()
        .unwrap();
    let _: &Net = &net;
}
