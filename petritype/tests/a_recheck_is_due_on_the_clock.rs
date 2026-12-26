//! The answer about a transition that reads external state with
//! `recheck_every` holds until an instant on the net's clock: the reading
//! when it was given, plus the interval. That instant is what is due. On a
//! clock that moves, a run that goes on wakes for it, after the interval
//! left divided by the rate; on one that stands still nothing wakes for it,
//! and it holds `advance` back until the transition is asked again. A run
//! that ends does not wait for it.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, Limits, Mode, RunSignal};
use petritype::{
    Clock, ExternalState, Guard, Lent, ManualTime, Net, NetBuilder, NetError, Parameter, Stepping,
    TakeArc, Timing,
};

use crate::support;
use support::gate::{Deadline, PATIENCE};

fn start() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// A net going by `clock` whose one transition, `Look`, reads external
/// state and is asked again every `every`, its guard false and telling
/// each ask on `asked`.
fn lookout<T: Send + Default + 'static>(
    clock: Clock,
    every: Duration,
    asked: mpsc::Sender<T>,
) -> Net {
    let mut b = NetBuilder::new();
    b.clock(clock);
    lookout_into(&mut b, every, asked);
    b.build().unwrap()
}

fn lookout_into<T: Send + Default + 'static>(
    b: &mut NetBuilder,
    every: Duration,
    asked: mpsc::Sender<T>,
) {
    watch(b, "Look", every, asked);
}

/// `{name}`, which takes from its own lamp, reads external state and is
/// asked again every `every`, its guard false and telling each ask on
/// `asked`.
fn watch<T: Send + Default + 'static>(
    b: &mut NetBuilder,
    name: &str,
    every: Duration,
    asked: mpsc::Sender<T>,
) {
    let asked = std::sync::Mutex::new(asked);
    let lamp = b.place::<u32>(format!("{name} lamp"));
    b.seed(lamp, [1]);
    b.transition(
        name,
        (TakeArc::new(lamp).named("lamp"),),
        (),
        |_: Lent<u32>| {},
    )
    .guard(Guard::function(
        format!("dark to {name}"),
        ("lamp",),
        move |_: &u32| {
            let _ = asked.lock().unwrap().send(T::default());
            false
        },
    ))
    .reads_external_state(ExternalState::new().recheck_every(every));
}

/// A net with no clock of its own whose `Look` is asked again every ten
/// seconds.
fn tower() -> Net {
    let (asked, _) = mpsc::channel::<()>();
    let mut b = NetBuilder::new();
    lookout_into(&mut b, secs(10), asked);
    b.build().unwrap()
}

/// On a clock that stands still, the recheck is due the interval after the
/// answer: `advance` goes there and no further, and is refused while it
/// has not happened; asked again, the next is due an interval on.
#[test]
fn a_recheck_on_a_still_clock_is_what_advance_goes_to() {
    let (asked, _) = mpsc::channel::<()>();
    let mut net = lookout(Clock::simulated(start()), secs(10), asked);
    assert!(
        matches!(net.advance(), Err(NetError::NothingDue)),
        "never asked"
    );
    assert!(net.fire(None).unwrap().is_none(), "asked, and dark");
    assert!(matches!(
        net.advance_to(start() + secs(11)),
        Err(NetError::DueFirst(due)) if due.due == start() + secs(10)
    ));
    assert_eq!(net.advance().unwrap(), start() + secs(10));
    let look = net.transition_named("Look").unwrap();
    match net.advance_by(Duration::from_millis(1)) {
        Err(NetError::DueFirst(due)) => {
            assert_eq!(
                (due.transition, due.net, due.due),
                (look, net.id(), start() + secs(10))
            );
            let said = due.to_string();
            assert!(
                said.contains("\"Look\" is due")
                    && said.contains("2027-01-15T08:00:10.000Z, the clock's reading"),
                "{said}"
            );
        }
        other => panic!("due first, not {other:?}"),
    }
    assert!(matches!(net.advance(), Err(NetError::DueFirst(_))));
    assert_eq!(net.now(), start() + secs(10), "nothing moved");
    assert!(net.fire(None).unwrap().is_none(), "asked again");
    assert_eq!(
        net.advance_to(start() + secs(20)).unwrap(),
        start() + secs(20)
    );
}

/// A recheck is counted from the clock's reading as the answer is asked
/// for, never from a later one: here the clock moves three seconds each
/// time `Look` is asked, and the next recheck is due ten seconds after the
/// reading before the asks, sooner than ten seconds after the reading once
/// they are done. So a run that works out its wake while the clock moves
/// does not sleep past an answer that changed.
#[test]
fn a_recheck_counts_from_the_reading_as_the_answer_is_asked_for() {
    let hand = ManualTime::new(start());
    let moved = hand.clone();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()).rate(1.0).source(hand.clone()));
    let lamp = b.place::<u32>("Lamp");
    b.seed(lamp, [1]);
    b.transition(
        "Look",
        (TakeArc::new(lamp).named("lamp"),),
        (),
        |_: Lent<u32>| {},
    )
    .guard(Guard::function("slow", ("lamp",), move |_: &u32| {
        moved.move_on(secs(3));
        false
    }))
    .reads_external_state(ExternalState::new().recheck_every(secs(10)));
    let mut net = b.build().unwrap();
    assert!(net.fire(None).unwrap().is_none(), "asked, and dark");
    let (due, now) = (net.next_due().unwrap(), net.now());
    assert!(now >= start() + secs(3), "the clock moved as it was asked");
    assert!(
        due + secs(3) <= now + secs(10),
        "due {due:?}, the clock at {now:?}"
    );
}

/// A recheck that would fall after 9999-12-31T23:59:59.999Z, the last
/// instant a clock keeps, is never due: the answer holds for good, and
/// `advance` has nothing to go to.
#[test]
fn a_recheck_past_the_last_instant_is_never_due() {
    let last = SystemTime::UNIX_EPOCH + Duration::from_millis(253_402_300_799_999);
    let (asked, _) = mpsc::channel::<()>();
    let mut net = lookout(Clock::simulated(last - secs(10)), secs(11), asked);
    assert!(net.fire(None).unwrap().is_none(), "asked, and dark");
    assert_eq!(net.next_due(), None);
    assert!(matches!(net.advance(), Err(NetError::NothingDue)));
    let (asked, _) = mpsc::channel::<()>();
    let mut net = lookout(Clock::simulated(last - secs(10)), secs(10), asked);
    assert!(net.fire(None).unwrap().is_none(), "asked, and dark");
    assert_eq!(net.next_due(), Some(last), "the last instant itself is due");
}

/// A move that moves nothing, to the reading itself or by no length, is
/// allowed and changes nothing, also while something due has not
/// happened: the refusal is for moving the clock. An `advance` to the next
/// time anything is due is still refused then.
#[test]
fn a_move_of_nothing_is_allowed_whatever_is_due() {
    let (asked, _) = mpsc::channel::<()>();
    let mut net = lookout(Clock::simulated(start()), secs(10), asked);
    assert!(net.fire(None).unwrap().is_none(), "asked");
    assert_eq!(net.advance().unwrap(), start() + secs(10));
    assert_eq!(
        net.advance_to(start() + secs(10)).unwrap(),
        start() + secs(10),
        "to the reading itself"
    );
    assert_eq!(
        net.advance_by(Duration::ZERO).unwrap(),
        start() + secs(10),
        "by nothing"
    );
    assert!(matches!(net.advance(), Err(NetError::DueFirst(_))));
    assert!(matches!(
        net.advance_by(Duration::from_nanos(1)),
        Err(NetError::DueFirst(_))
    ));
}

/// Even when a due instant lies strictly before the current reading (for
/// instance after a parameter change shortens a timed transition's wait),
/// moving by nothing or to the reading itself is still allowed, while any
/// move forward or unnamed `advance` is refused with `DueFirst`.
#[test]
fn a_move_of_nothing_is_allowed_when_what_is_due_lies_before_now() {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()));
    b.param("delay", Duration::from_millis(500));
    let inbox = b.place::<u32>("Inbox");
    b.seed(inbox, [1]);
    b.transition(
        "Send",
        (TakeArc::new(inbox).named("x"),),
        (),
        |_: Lent<u32>| {},
    )
    .timing(Timing::after(Parameter::named("delay")));
    let mut net = b.build().unwrap();

    let now = net.advance().unwrap();
    assert_eq!(now, start() + Duration::from_millis(500));
    net.set_param("delay", Duration::ZERO).unwrap();
    assert_eq!(
        net.next_due(),
        Some(start()),
        "due now lies strictly before now"
    );

    assert_eq!(net.advance_by(Duration::ZERO).unwrap(), now);
    assert_eq!(net.advance_to(now).unwrap(), now);
    assert!(matches!(net.advance(), Err(NetError::DueFirst(_))));
    assert!(matches!(
        net.advance_by(Duration::from_nanos(1)),
        Err(NetError::DueFirst(_))
    ));
}

/// An `advance` is refused, of all that is wrong with it, first for a net
/// inside another, then for the real clock, then for an instant before the
/// reading, then because something is due first; nothing due comes last.
/// `DueFirst` compares the instant asked, fractions of a millisecond kept,
/// with the due instant, and its message says whether the clock reads that
/// instant already.
#[test]
fn the_refusals_of_an_advance_come_in_order() {
    let long_ago = SystemTime::UNIX_EPOCH;
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(ManualTime::new(start())));
    let harbour = b.subnet_place("Harbour", tower());
    let mut real = b.build().unwrap();
    let inside = real
        .subnet_scope(harbour.id(), |dock| dock.advance_to(long_ago).err())
        .unwrap();
    assert!(matches!(inside, Some(NetError::NotOutermost { .. })));
    assert!(matches!(
        real.advance_to(long_ago),
        Err(NetError::ClockNotSimulated)
    ));

    let (asked, _) = mpsc::channel::<()>();
    let mut net = lookout(Clock::simulated(start()), secs(10), asked);
    assert!(net.fire(None).unwrap().is_none(), "asked");
    let ahead = |net: &mut Net, by: Duration| match net.advance_by(by) {
        Err(NetError::DueFirst(due)) => due.to_string(),
        other => panic!("due first, not {other:?}"),
    };
    let said = ahead(&mut net, secs(10) + Duration::from_micros(500));
    assert!(
        said.contains("2027-01-15T08:00:10.000Z, before the instant asked"),
        "half a millisecond past what is due: {said}"
    );
    assert_eq!(net.advance().unwrap(), start() + secs(10));
    assert!(matches!(
        net.advance_to(long_ago),
        Err(NetError::BeforeNow { .. })
    ));
    let said = ahead(&mut net, Duration::from_millis(1));
    assert!(
        said.contains("2027-01-15T08:00:10.000Z, the clock's reading"),
        "{said}"
    );
    assert_eq!(net.now(), start() + secs(10), "nothing moved");
}

/// The real time until a recheck is the time left on the clock divided by
/// its rate; on a clock that stands still no real time brings it.
#[test]
fn the_real_time_until_a_recheck_goes_by_the_rate() {
    let hand = ManualTime::new(start());
    let (asked, _) = mpsc::channel::<()>();
    let mut net = lookout(
        Clock::simulated(start()).rate(2.0).source(hand.clone()),
        secs(3_600),
        asked,
    );
    assert_eq!(net.recheck_in(), Some(secs(1_800)));
    hand.move_on(secs(600));
    assert_eq!(
        net.recheck_in(),
        Some(secs(1_800)),
        "asked again as it is read"
    );
    net.set_clock_rate(0.0).unwrap();
    assert_eq!(
        net.recheck_in(),
        None,
        "standing still, nothing wakes for it"
    );
    let (asked, _) = mpsc::channel::<()>();
    let real = lookout(Clock::real().source(hand.clone()), secs(60), asked);
    assert_eq!(real.recheck_in(), Some(secs(60)));
}

/// On a clock that moves, an endless run that waits with nothing to do
/// wakes when the clock reaches the recheck, the interval divided by the
/// rate later in real time, and asks again.
#[test]
fn a_run_on_a_moving_clock_wakes_for_its_recheck() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let hand = ManualTime::new(start());
        let (asked, asks) = mpsc::channel::<()>();
        let mut net = lookout(
            Clock::simulated(start()).rate(2.0).source(hand.clone()),
            secs(3_600),
            asked,
        );
        let signal = RunSignal::new();
        let run_signal = signal.clone();
        let running = thread::spawn(move || {
            let _deadline = Deadline::on(&run_signal);
            drivers::run_indefinitely(&mut net, mode, None, &run_signal, |_| {})
        });
        asks.recv_timeout(PATIENCE)
            .expect("asked as the run starts");
        while asks.try_recv().is_ok() {}
        hand.move_on(secs(1_800));
        asks.recv_timeout(PATIENCE)
            .expect("asked again once the clock reached the recheck");
        signal.stop();
        running.join().unwrap().unwrap();
    }
}

/// On a clock that stands still, a run that goes on wakes for nothing: the
/// real time it would wait for the recheck is none at all. The program
/// advances the clock, here from `each_round` as input comes, and the
/// transition is asked again at the run's next choice, on the clock's new
/// reading.
#[test]
fn a_run_on_a_still_clock_asks_again_once_advanced() {
    /// What the run tells the test, in the order it happens.
    #[derive(Debug, Default, PartialEq)]
    enum Told {
        #[default]
        Asked,
        Advanced,
    }
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let (told, heard) = mpsc::channel::<Told>();
        let mut net = lookout(Clock::simulated(start()), secs(10), told.clone());
        assert!(net.fire(None).unwrap().is_none());
        assert_eq!(net.recheck_in(), None, "{mode:?}: no real time brings it");
        while heard.try_recv().is_ok() {}
        let signal = RunSignal::new();
        let run_signal = signal.clone();
        let running = thread::spawn(move || {
            let _deadline = Deadline::on(&run_signal);
            let mut calls = 0;
            let summary = drivers::run_indefinitely(&mut net, mode, None, &run_signal, |net| {
                calls += 1;
                if calls == 2 {
                    assert_eq!(net.advance().unwrap(), start() + secs(10));
                    let _ = told.send(Told::Advanced);
                }
            });
            (summary, net)
        });
        let next = || heard.recv_timeout(PATIENCE).expect("the run goes on");
        assert_eq!(next(), Told::Asked, "as the run starts");
        signal.wake();
        while next() != Told::Advanced {}
        assert_eq!(next(), Told::Asked, "asked again at the next choice");
        signal.stop();
        let (summary, net) = running.join().unwrap();
        summary.unwrap();
        assert_eq!(net.now(), start() + secs(10));
    }
}

/// A run that ends does not wait for a recheck, on either kind of clock.
#[test]
fn a_run_that_ends_does_not_wait_for_a_recheck() {
    let hand = ManualTime::new(start());
    for clock in [
        Clock::simulated(start()),
        Clock::simulated(start()).rate(1.0).source(hand.clone()),
        Clock::real().source(hand.clone()),
    ] {
        let (asked, _) = mpsc::channel::<()>();
        let mut net = lookout(clock, secs(3_600), asked);
        let summary = drivers::run(&mut net, Mode::Sequential, Limits::default()).unwrap();
        assert_eq!(summary.counts.launched, 0);
    }
}

/// What is due is looked for across the net and the nets inside it: a
/// recheck in a subnet holds `advance` back, named with the way to its net.
#[test]
fn a_recheck_inside_is_due_too() {
    let (asked, _) = mpsc::channel::<()>();
    let mut b = NetBuilder::new();
    lookout_into(&mut b, secs(10), asked);
    let tower = b.build().unwrap();
    let tower_id = tower.id();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()));
    b.subnet_place("Tower", tower);
    let mut net = b.build().unwrap();
    assert!(net.fire(None).unwrap().is_none(), "the tower asked");
    assert_eq!(net.advance().unwrap(), start() + secs(10));
    match net.advance() {
        Err(NetError::DueFirst(due)) => {
            assert_eq!((due.net, due.due), (tower_id, start() + secs(10)));
            let said = due.to_string();
            assert!(
                said.contains(&format!(
                    "\"Look\" in net \"{tower_id:?}\", the subnet of place \"Tower\", is due"
                )),
                "the way to its net, by name: {said}"
            );
        }
        other => panic!("due first, not {other:?}"),
    }
}

/// What is due is looked for across the whole tree: a net a step does not
/// enter, in a passive place, and a net a firing holds, taken by a firing
/// reserved, hold `advance` back as any other.
#[test]
fn a_recheck_where_no_step_goes_is_due_too() {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()));
    b.exposed();
    let shelf = b.place_nested::<Net>("Shelf");
    b.stepping(shelf, Stepping::Passive);
    let desk = b.place_nested::<Net>("Desk");
    let study = b
        .transition(
            "Study",
            (TakeArc::new(desk).named("desk"),),
            (),
            |_: Lent<Net>| {},
        )
        .waits_for_launch()
        .id();
    let mut net = b.build().unwrap();
    net.put(shelf, tower());
    net.put(desk, tower());
    let ask = |net: &mut Net, place: petritype::PlaceId| {
        let (token, _) = net.tokens(place).next().unwrap();
        net.nested_scope(place, token, |nets| {
            assert!(nets[0].1.fire(None).unwrap().is_none(), "asked, and dark");
            nets[0].1.id()
        })
        .unwrap()
    };
    let on_the_desk = ask(&mut net, desk.id());
    net.advance_by(secs(1)).unwrap();
    let on_the_shelf = ask(&mut net, shelf.id());
    assert!(net.fire(study).unwrap().unwrap().is_reserved());
    let refused = |net: &mut Net| match net.advance() {
        Err(NetError::DueFirst(due)) => due.net,
        other => panic!("due first, not {other:?}"),
    };
    assert_eq!(net.advance().unwrap(), start() + secs(10));
    assert_eq!(refused(&mut net), on_the_desk, "taken by a reservation");
    net.cancel_in_flight();
    ask(&mut net, desk.id());
    assert_eq!(net.advance().unwrap(), start() + secs(11));
    assert_eq!(refused(&mut net), on_the_shelf, "in a passive place");
}

/// Among things due at one instant, the net's own comes first, then those
/// inside in the order the tree is walked; within a net the transition
/// declared first.
#[test]
fn among_equal_instants_the_walk_decides() {
    let (asked, _) = mpsc::channel::<()>();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()));
    b.subnet_place("First", tower());
    watch(&mut b, "Look", secs(10), asked.clone());
    watch(&mut b, "Peek", secs(10), asked);
    b.subnet_place("Second", tower());
    let mut net = b.build().unwrap();
    assert!(net.fire(None).unwrap().is_none(), "all asked at the start");
    assert_eq!(net.advance().unwrap(), start() + secs(10));
    let look = net.transition_named("Look").unwrap();
    assert!(matches!(
        net.advance(),
        Err(NetError::DueFirst(due)) if due.net == net.id() && due.transition == look
    ));

    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()));
    let first = b.subnet_place("First", tower()).id();
    b.subnet_place("Second", tower());
    let mut net = b.build().unwrap();
    assert!(net.fire(None).unwrap().is_none());
    assert_eq!(net.advance().unwrap(), start() + secs(10));
    let first = net.subnet(first).unwrap().id();
    assert!(matches!(
        net.advance(),
        Err(NetError::DueFirst(due)) if due.net == first
    ));
}

/// The walk is depth first: a net inside the first place, with everything
/// inside it, comes before the net of the next place, however deep it
/// lies. So of two rechecks due together, the one two levels down in the
/// first place is named before the one a level down in the second.
#[test]
fn among_equal_instants_the_walk_goes_deep_first() {
    let mut b = NetBuilder::new();
    let deep = b.subnet_place("Deep", tower()).id();
    let around = b.build().unwrap();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()));
    let first = b.subnet_place("First", around).id();
    b.subnet_place("Second", tower());
    let mut net = b.build().unwrap();
    assert!(net.fire(None).unwrap().is_none(), "all asked at the start");
    assert_eq!(net.advance().unwrap(), start() + secs(10));
    let deepest = net.subnet(first).unwrap().subnet(deep).unwrap().id();
    assert!(matches!(
        net.advance(),
        Err(NetError::DueFirst(due)) if due.net == deepest
    ));
}

/// On a clock that moves, `advance` is never refused for what is due: what
/// it passes is late, and an `advance` to the next time anything is due,
/// passed already, changes nothing.
#[test]
fn a_moving_clock_advances_past_what_is_due() {
    let hand = ManualTime::new(start());
    let (asked, _) = mpsc::channel::<()>();
    let mut net = lookout(
        Clock::simulated(start()).rate(1.0).source(hand.clone()),
        secs(10),
        asked,
    );
    assert!(net.fire(None).unwrap().is_none());
    assert_eq!(net.advance_by(secs(3_600)).unwrap(), start() + secs(3_600));
    assert_eq!(
        net.advance().unwrap(),
        start() + secs(3_600),
        "late already"
    );
}

/// The recheck comes due in the round that asked, before the run works out
/// its wait, as the function asked takes longer than the interval: the run
/// looks again at once and fires on the yes it is then given, with no other
/// move of the time to wake it.
#[test]
fn a_run_acts_at_once_on_a_recheck_that_comes_due_before_it_waits() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let hand = ManualTime::new(start());
        let mut b = NetBuilder::new();
        b.clock(Clock::real().source(hand.clone()));
        let lamp = b.place::<u32>("Lamp");
        let seen = b.place::<u32>("Seen");
        b.seed(lamp, [1]);
        let asked = std::sync::atomic::AtomicU32::new(0);
        b.transition(
            "Look",
            (TakeArc::new(lamp).named("lamp"),),
            (seen.named("lamp").passing_on("lamp"),),
            |lamp: Lent<u32>| (lamp.pass_on(),),
        )
        .inline()
        .guard(Guard::function("clear", ("lamp",), move |_: &u32| {
            if asked.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                hand.move_on(secs(6));
                return false;
            }
            true
        }))
        .reads_external_state(ExternalState::new().recheck_every(secs(5)));
        let mut net = b.build().unwrap();
        let signal = RunSignal::new();
        let _deadline = Deadline::on(&signal);
        drivers::run_indefinitely(&mut net, mode, None, &signal, |net| {
            if net.count(seen.id()) == 1 {
                signal.stop();
            }
        })
        .unwrap();
        assert_eq!(net.count(seen.id()), 1, "{mode:?}");
    }
}

/// `Look` on a clock that stands still, asked again every ten seconds:
/// its guard is dark at the first asking and at every other but those
/// `fails` counts, where it panics. With the net, how many times it was
/// asked.
fn lookout_that_fails(fails: fn(u32) -> bool) -> (Net, Arc<AtomicU32>) {
    let asked = Arc::new(AtomicU32::new(0));
    let count = Arc::clone(&asked);
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start()));
    let lamp = b.place::<u32>("Lamp");
    b.seed(lamp, [1]);
    b.transition(
        "Look",
        (TakeArc::new(lamp).named("lamp"),),
        (),
        |_: Lent<u32>| {},
    )
    .guard(Guard::function("clear", ("lamp",), move |_: &u32| {
        let asking = count.fetch_add(1, Ordering::SeqCst) + 1;
        assert!(!fails(asking), "no view");
        false
    }))
    .reads_external_state(ExternalState::new().recheck_every(secs(10)));
    (b.build().unwrap(), asked)
}

/// An asking that fails ends the recheck that was due and sets none, as
/// there is no answer to hold for a time: the failure is told as any is,
/// and the clock, which stands still, may be advanced past it. The next
/// asking that succeeds sets the next recheck, counted from itself.
#[test]
fn an_asking_that_fails_ends_the_recheck() {
    let (mut net, asked) = lookout_that_fails(|asking| asking == 2 || asking == 3);
    assert!(net.fire(None).unwrap().is_none(), "asked, and dark");
    assert_eq!(net.advance().unwrap(), start() + secs(10));
    assert!(
        matches!(net.advance(), Err(NetError::DueFirst(_))),
        "due until it is asked"
    );
    let panic = catch_unwind(AssertUnwindSafe(|| net.fire(None)))
        .expect_err("the guard's failure is told by the call that asked");
    let said = panic.downcast_ref::<&str>().copied().unwrap_or_default();
    assert_eq!(said, "no view");
    assert_eq!(asked.load(Ordering::SeqCst), 2);
    assert_eq!(net.next_due(), None, "asked, and with no answer to hold");
    assert!(matches!(net.advance(), Err(NetError::NothingDue)));
    assert_eq!(net.advance_by(secs(60)).unwrap(), start() + secs(70));
    let look = net.transition_named("Look").unwrap();
    assert!(
        net.transition_status(look).unwrap().enabling_failed,
        "a reading asks too, and tells the failure"
    );
    assert_eq!(asked.load(Ordering::SeqCst), 3);
    assert_eq!(net.next_due(), None);
    assert!(net.fire(None).unwrap().is_none(), "asked, and dark again");
    assert_eq!(net.next_due(), Some(start() + secs(80)));
}

/// How long until a recheck is itself a reading, which asks first: it is
/// never unknown for want of asking, where what is next due asks nothing.
#[test]
fn how_long_until_a_recheck_asks_first() {
    let (asked, asks) = mpsc::channel::<()>();
    let hand = ManualTime::new(start());
    let net = lookout(Clock::real().source(hand.clone()), secs(10), asked);
    assert_eq!(net.next_due(), None);
    assert_eq!(asks.try_iter().count(), 0, "nothing asked");
    assert_eq!(net.recheck_in(), Some(secs(10)));
    assert_eq!(asks.try_iter().count(), 1);
    hand.move_on(secs(4));
    assert_eq!(net.recheck_in(), Some(secs(10)), "counted from now");
    assert_eq!(asks.try_iter().count(), 1, "asked again, once");
    assert_eq!(net.next_due(), Some(start() + secs(14)));
}

/// A recheck counts for nothing while its transition is switched off: it
/// is due nowhere, holds the clock back nowhere, and does not hide a
/// later one of another transition. Switched on, it is due as it was; a
/// reading made meanwhile asks nothing and ends it.
#[test]
fn a_transition_switched_off_has_no_recheck() {
    for read in [false, true] {
        let (asked, asks) = mpsc::channel::<()>();
        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(start()));
        watch(&mut b, "Soon", secs(10), asked.clone());
        watch(&mut b, "Late", secs(20), asked);
        let mut net = b.build().unwrap();
        assert!(net.fire(None).unwrap().is_none(), "both asked");
        assert_eq!(asks.try_iter().count(), 2);
        let soon = net.transition_named("Soon").unwrap();
        net.switch_off(soon).unwrap();
        assert_eq!(net.next_due(), Some(start() + secs(20)), "Late alone");
        if read {
            assert!(!net.transition_status(soon).unwrap().enabled);
        }
        assert_eq!(net.advance_by(secs(15)).unwrap(), start() + secs(15));
        assert_eq!(asks.try_iter().count(), 0, "none of these asks");
        net.switch_on(soon).unwrap();
        let due = if read { secs(20) } else { secs(10) };
        assert_eq!(net.next_due(), Some(start() + due), "read: {read}");
    }
}

/// Nor has a transition with no room for another firing a recheck: a
/// firing reserved fills its auto-concurrency, and the clock may pass the
/// instant it was to be asked again.
#[test]
fn a_transition_with_no_room_for_another_firing_has_no_recheck() {
    for read in [false, true] {
        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(start()));
        let lamp = b.place::<u32>("Lamp");
        b.seed(lamp, [1, 2]);
        b.transition(
            "Look",
            (TakeArc::new(lamp).named("lamp"),),
            (),
            |_: Lent<u32>| {},
        )
        .waits_for_launch()
        .reads_external_state(ExternalState::new().recheck_every(secs(10)));
        let mut net = b.build().unwrap();
        let look = net.transition_named("Look").unwrap();
        assert!(net.transition_status(look).unwrap().enabled);
        assert_eq!(net.next_due(), Some(start() + secs(10)));
        assert!(net.fire(look).unwrap().unwrap().is_reserved());
        if read {
            assert_eq!(net.transition_status(look).unwrap().enabling_degree, 0);
        }
        assert_eq!(net.next_due(), None, "read: {read}");
        assert_eq!(net.recheck_in(), None);
        assert_eq!(net.advance_by(secs(60)).unwrap(), start() + secs(60));
    }
}
