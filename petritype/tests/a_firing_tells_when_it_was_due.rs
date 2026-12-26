//! The firing of a timed transition tells `due_at`, the due instant it was
//! chosen for, wherever it tells when it was reserved or launched: its
//! events, the firings reserved and in flight, what a `fire` hands back and
//! what a transition function may ask for. An untimed transition's firing
//! tells none. On a clock that stands still `due_at` is the instant it was
//! chosen; on one that moves, earlier by as much as the firing was late. A
//! late firing is chosen once, and its transition starts again at the
//! reading then.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::control::Value;
use petritype::{
    AskFiring, Clock, Event, Firing, FiringInfo, ManualTime, Net, NetBuilder, Timing, TransitionId,
};

use crate::support;
use support::gate::Gate;

/// 2027-01-15T09:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_799_971_200 + 9 * 3_600)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// What the functions of a net saw of their firings: the due instant each
/// was handed, by the name of its transition.
type Seen = Arc<Mutex<Vec<(&'static str, Option<SystemTime>)>>>;

/// A net going by `clock`: `Send`, due ten seconds after its start, its
/// transition function held at `gate`; `Hold`, due ten seconds after its
/// start, which waits for its launch; and `Post`, untimed. Each function
/// tells what its firing says of its due instant.
fn post_office(clock: Clock, gate: &Gate) -> (Net, [TransitionId; 3], Seen) {
    let seen: Seen = Arc::default();
    let mut b = NetBuilder::new();
    b.clock(clock);
    let tell = |seen: &Seen, name: &'static str, held: Option<Gate>| {
        let seen = Arc::clone(seen);
        move |firing: FiringInfo| {
            seen.lock().unwrap().push((name, firing.due_at()));
            if let Some(gate) = &held {
                gate.pass();
            }
        }
    };
    let send = b
        .transition(
            "Send",
            (AskFiring,),
            (),
            tell(&seen, "Send", Some(gate.clone())),
        )
        .timing(Timing::after(secs(10)))
        .id();
    let hold = b
        .transition("Hold", (AskFiring,), (), tell(&seen, "Hold", None))
        .inline()
        .waits_for_launch()
        .timing(Timing::after(secs(10)))
        .id();
    let post = b
        .transition("Post", (AskFiring,), (), tell(&seen, "Post", None))
        .inline()
        .id();
    (b.build().unwrap(), [send, hold, post], seen)
}

/// `(firing, due_at, at)` of each `Reserved` and `Launched` in `events`.
fn told(
    events: impl IntoIterator<Item = Event>,
) -> Vec<(&'static str, Option<SystemTime>, SystemTime)> {
    events
        .into_iter()
        .filter_map(|event| match event {
            Event::Reserved {
                due_at,
                reserved_at,
                ..
            } => Some(("reserved", due_at, reserved_at)),
            Event::Launched {
                due_at,
                launched_at,
                ..
            } => Some(("launched", due_at, launched_at)),
            _ => None,
        })
        .collect()
}

/// On a clock that stands still, a timed transition's firing tells the
/// instant it was chosen as its due instant, everywhere it tells when it
/// was reserved or launched; an untimed one's tells none.
#[test]
fn a_firing_tells_its_due_instant_wherever_it_tells_its_launch() {
    let gate = Gate::new();
    let (mut net, [send, hold, post], seen) = post_office(Clock::simulated(nine()), &gate);
    net.record_events(true);
    let posted = net.fire(post).unwrap().unwrap();
    net.wait(std::slice::from_ref(&posted)).unwrap();
    assert_eq!(posted.due_at(), None);
    assert_eq!(net.advance().unwrap(), nine() + secs(10));
    let due = Some(nine() + secs(10));

    let sent = net.fire(send).unwrap().unwrap();
    assert_eq!(
        (sent.due_at(), sent.launched_at()),
        (due, Some(nine() + secs(10)))
    );
    let flying = net.firings_in_flight();
    assert_eq!(flying.len(), 1);
    assert_eq!(
        (flying[0].due_at, flying[0].launched_at),
        (due, nine() + secs(10))
    );

    let reserved = net.fire(hold).unwrap().unwrap();
    assert!(reserved.is_reserved());
    assert_eq!(reserved.due_at(), due);
    let waiting = net.firings_reserved();
    assert_eq!(
        (waiting[0].due_at, waiting[0].reserved_at),
        (due, nine() + secs(10))
    );
    let launched = net.launch(hold, Value::None).unwrap();
    assert_eq!(
        launched.due_at(),
        due,
        "the instant it was chosen for, at its reservation"
    );
    net.wait(&[launched]).unwrap();

    gate.open();
    net.wait(&[sent]).unwrap();
    assert_eq!(
        told(net.drain_events()),
        [
            ("launched", None, nine()),
            ("launched", due, nine() + secs(10)),
            ("reserved", due, nine() + secs(10)),
            ("launched", due, nine() + secs(10)),
        ]
    );
    let mut seen = seen.lock().unwrap().clone();
    seen.sort();
    assert_eq!(
        seen,
        [("Hold", due), ("Post", None), ("Send", due)],
        "what each function was handed"
    );
}

/// On a clock that moves, a firing looked at late tells the instant it
/// came due, before the instant it was chosen by as much as it was late;
/// one reserved and launched later still tells the instant it was chosen
/// for, which is never after its reservation.
#[test]
fn on_a_moving_clock_due_at_is_earlier_by_the_lateness() {
    let hand = ManualTime::new(nine());
    let gate = Gate::opened();
    let (mut net, [send, hold, _], seen) = post_office(
        Clock::simulated(nine()).rate(1.0).source(hand.clone()),
        &gate,
    );
    hand.move_on(secs(15));
    let sent = net.fire(send).unwrap().unwrap();
    net.wait(std::slice::from_ref(&sent)).unwrap();
    assert_eq!(sent.due_at(), Some(nine() + secs(10)));
    assert_eq!(
        sent.launched_at(),
        Some(nine() + secs(15)),
        "five seconds late"
    );
    let reserved = net.fire(hold).unwrap().unwrap();
    assert_eq!(reserved.reserved_at(), Some(nine() + secs(15)));
    hand.move_on(secs(5));
    let launched = net.launch(hold, Value::None).unwrap();
    net.wait(std::slice::from_ref(&launched)).unwrap();
    assert_eq!(launched.due_at(), Some(nine() + secs(10)));
    assert_eq!(launched.launched_at(), Some(nine() + secs(20)));
    assert!(launched.due_at() <= launched.reserved_at());
    assert_eq!(
        *seen.lock().unwrap(),
        [
            ("Send", Some(nine() + secs(10))),
            ("Hold", Some(nine() + secs(10)))
        ]
    );
}

/// Late, on a clock that moves: a timed transition is chosen once, not
/// once for each due instant it missed, its firing tells the due instant
/// and the instant of its launch, and it starts again at the reading when
/// it was chosen: nothing is made up and nothing piles up.
#[test]
fn a_late_firing_is_chosen_once_and_starts_again_when_chosen() {
    let hand = ManualTime::new(nine());
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
    let ping = b
        .transition("Ping", (), (), || ())
        .inline()
        .auto_concurrency(2)
        .timing(Timing::every(secs(10)))
        .id();
    let mut net = b.build().unwrap();
    hand.move_on(secs(35));
    let firings: Vec<Firing> = net.step().unwrap();
    assert_eq!(firings.len(), 1, "chosen once for three grid points missed");
    assert_eq!(firings[0].due_at(), Some(nine() + secs(10)));
    assert_eq!(firings[0].launched_at(), Some(nine() + secs(35)));
    assert_eq!(net.fire(None).unwrap(), None, "nothing is made up");
    let status = net.transition_status(ping).unwrap();
    assert_eq!(status.enabled_since, Some(nine() + secs(35)));
    assert_eq!(
        status.due,
        Some(nine() + secs(40)),
        "the next point on the grid"
    );
    assert_eq!(net.next_due(), Some(nine() + secs(40)));
}

/// A firing of a timed transition in a subnet, which an unnamed `fire` of
/// the net around launches and lands within the call, is handed back
/// telling its due instant and its launch, as the net inside kept them.
#[test]
fn a_firing_inside_a_subnet_tells_its_due_instant_to_the_fire_around() {
    let mut inner = NetBuilder::new();
    inner
        .transition("Chime", (), (), || ())
        .inline()
        .timing(Timing::after(secs(10)));
    let inner = inner.build().unwrap();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    b.subnet_place("Tower", inner);
    let mut net = b.build().unwrap();
    assert_eq!(net.fire(None).unwrap(), None, "not due yet");
    assert_eq!(net.advance().unwrap(), nine() + secs(10));
    let firing = net.fire(None).unwrap().expect("the subnet's Chime");
    assert_eq!(firing.path().len(), 1);
    assert_eq!(firing.due_at(), Some(nine() + secs(10)));
    assert_eq!(firing.launched_at(), Some(nine() + secs(10)));
}
