//! A net notes, for each timed transition, whether it is enabled, once each
//! change of the net is whole and when it is made, loaded or given a clock.
//! The transition's start is the clock's reading when it is noted enabled
//! with none, set again each time it is chosen to fire while it stays
//! enabled, and cleared when it is noted not enabled; its due instant is
//! the timing's answer for the start, kept until the start or a parameter
//! the timing reads changes. Only what holds after a whole change is noted,
//! and a reading in the middle of one tells what was last noted.

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::{
    Clock, Guard, Launch, Lent, ManualTime, Net, NetBuilder, NetError, PassOn, ReadArc, Stepping,
    TakeArc, Timing, TransitionId,
};

use crate::support;
use support::gate::{Gate, InTurn};

/// 2027-01-15T09:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_799_971_200 + 9 * 3_600)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// A builder whose clock stands still at nine.
fn still() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    b.exposed();
    b
}

/// A net whose `Ping`, with no input, is due ten seconds after its start,
/// going by `clock`.
fn pinger(clock: Clock) -> (Net, TransitionId) {
    let mut b = NetBuilder::new();
    b.clock(clock);
    let ping = b
        .transition("Ping", (), (), || ())
        .inline()
        .timing(Timing::after(secs(10)))
        .id();
    (b.build().unwrap(), ping)
}

// ----- noted after each change ----------------------------------------------------

/// On a clock that moves, the start is the reading at the event after
/// which the transition was noted enabled, not at a later reading; a net
/// made with the transition enabled starts it as it is made. Noted not
/// enabled, it loses its start, and starts again when enabled again.
#[test]
fn the_start_is_the_reading_at_the_event() {
    let hand = ManualTime::new(nine());
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
    b.exposed();
    let mail = b.place::<u32>("Mail");
    let sacks = b.place::<u32>("Sacks");
    b.seed(sacks, [1]);
    let send = b
        .transition(
            "Send",
            (TakeArc::new(mail).named("mail"),),
            (),
            |_: Lent<u32>| {},
        )
        .timing(Timing::after(secs(30)))
        .id();
    let carry = b
        .transition(
            "Carry",
            (TakeArc::new(sacks).named("sacks"),),
            (),
            |_: Lent<u32>| {},
        )
        .timing(Timing::after(secs(30)))
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(
        net.transition_status(carry).unwrap().enabled_since,
        Some(nine()),
        "as the net is made"
    );
    assert_eq!(net.transition_status(send).unwrap().enabled_since, None);
    hand.move_on(secs(2));
    let letter = net.put(mail, 1);
    hand.move_on(secs(3));
    assert_eq!(net.now(), nine() + secs(5));
    let status = net.transition_status(send).unwrap();
    assert_eq!(
        status.enabled_since,
        Some(nine() + secs(2)),
        "the reading at the put"
    );
    assert_eq!(status.due, Some(nine() + secs(32)));
    net.remove(mail.id(), letter).unwrap();
    hand.move_on(secs(1));
    let status = net.transition_status(send).unwrap();
    assert_eq!((status.enabled_since, status.due), (None, None));
    net.put(mail, 2);
    hand.move_on(secs(1));
    assert_eq!(
        net.transition_status(send).unwrap().enabled_since,
        Some(nine() + secs(6))
    );
    assert_eq!(
        net.transition_status(carry).unwrap().enabled_since,
        Some(nine()),
        "no event reached it"
    );
}

/// A change the net makes through a window, at a port of its subnet, is
/// an event of the net: a timed transition of the subnet it reaches is
/// noted with it, at the reading then.
#[test]
fn a_subnet_reached_through_a_window_is_noted_with_the_event() {
    let hand = ManualTime::new(nine());
    let mut inner = NetBuilder::new();
    let inbox = inner.place::<u32>("Inbox");
    inner.port(inbox);
    let answer = inner
        .transition(
            "Answer",
            (TakeArc::new(inbox).named("inbox"),),
            (),
            |_: Lent<u32>| {},
        )
        .timing(Timing::after(secs(30)))
        .id();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
    b.exposed();
    let desk = b.subnet_place("Desk", inner.build().unwrap());
    let window = b.port_of::<u32>(desk, "Inbox");
    let mut net = b.build().unwrap();
    hand.move_on(secs(2));
    net.put(window, 1);
    hand.move_on(secs(3));
    let inside = net.subnet(desk.id()).unwrap();
    assert_eq!(
        inside.transition_status(answer).unwrap().enabled_since,
        Some(nine() + secs(2))
    );
    assert_eq!(net.next_due(), Some(nine() + secs(32)));
}

/// Enabled is the model's word: switched on, its guard passing, fewer
/// firings unended than its auto-concurrency. A transition switched off,
/// whose guard says no, or with as many firings in flight as it may have,
/// is not enabled and has no start; enabled again, it starts at the reading
/// then.
#[test]
fn switched_off_guarded_or_full_it_is_not_enabled() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = still();
    b.param("open", true);
    let ping = b
        .transition("Ping", (), (), move || held.pass())
        .guard(Guard::function("open", ("open",), |open: &bool| *open))
        .timing(Timing::after(secs(10)))
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(
        net.transition_status(ping).unwrap().enabled_since,
        Some(nine())
    );
    net.switch_off(ping).unwrap();
    assert_eq!(
        net.transition_status(ping).unwrap().enabled_since,
        None,
        "switched off"
    );
    net.advance_to(nine() + secs(1)).unwrap();
    net.switch_on(ping).unwrap();
    assert_eq!(
        net.transition_status(ping).unwrap().enabled_since,
        Some(nine() + secs(1))
    );
    net.set_param("open", false).unwrap();
    assert_eq!(
        net.transition_status(ping).unwrap().enabled_since,
        None,
        "its guard says no"
    );
    net.advance_to(nine() + secs(2)).unwrap();
    net.set_param("open", true).unwrap();
    assert_eq!(
        net.transition_status(ping).unwrap().enabled_since,
        Some(nine() + secs(2))
    );
    assert_eq!(net.advance().unwrap(), nine() + secs(12));
    let firing = net.fire(ping).unwrap().unwrap();
    assert_eq!(
        net.transition_status(ping).unwrap().enabled_since,
        None,
        "its one firing in flight"
    );
    gate.open();
    net.wait(&[firing]).unwrap();
    let status = net.transition_status(ping).unwrap();
    assert_eq!(status.enabled_since, Some(nine() + secs(12)));
    assert_eq!(status.due, Some(nine() + secs(22)));
}

/// Neither priority nor a token being read by another firing is part of
/// enabled: a transition outranked keeps its start, and so does one whose
/// token a firing in flight reads, which cannot launch until it lands.
#[test]
fn priority_and_a_token_being_read_are_no_part_of_enabled() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = still();
    let paper = b.place::<u32>("Paper");
    let urgent = b.place::<u32>("Urgent");
    b.seed(paper, [1]);
    b.seed(urgent, [1]);
    let read = b
        .transition(
            "Read",
            (ReadArc::new(paper).named("paper"),),
            (),
            move |_: &u32| held.pass(),
        )
        .id();
    let shred = b
        .transition(
            "Shred",
            (TakeArc::new(paper).named("paper"),),
            (),
            |_: Lent<u32>| {},
        )
        .timing(Timing::after(secs(10)))
        .id();
    let rush = b
        .transition(
            "Rush",
            (TakeArc::new(urgent).named("urgent"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .priority(2.0)
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(net.firable().unwrap(), [rush]);
    let status = net.transition_status(shred).unwrap();
    assert!(status.enabled);
    assert_eq!(
        status.enabled_since,
        Some(nine()),
        "below Rush, and enabled"
    );
    net.fire(rush).unwrap().unwrap();
    let reading = net.fire(read).unwrap().unwrap();
    net.advance_to(nine() + secs(5)).unwrap();
    let status = net.transition_status(shred).unwrap();
    assert!(status.enabled);
    assert_eq!(status.enabling_degree, 0, "its token is being read");
    assert_eq!(status.enabled_since, Some(nine()));
    gate.open();
    net.wait(&[reading]).unwrap();
    let status = net.transition_status(shred).unwrap();
    assert_eq!(status.enabled_since, Some(nine()), "the same start");
    assert_eq!(status.due, Some(nine() + secs(10)));
}

/// A transition that reads a place whose only token a firing in flight has
/// taken is not enabled while that firing is in flight: the token left the
/// place at the launch. So a timed reader loses its start at the launch,
/// and its wait starts over at the landing that puts a token there again.
#[test]
fn a_reader_of_a_place_whose_only_token_a_firing_took_waits_anew() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = still();
    let paper = b.place::<u32>("Paper");
    b.seed(paper, [1]);
    let take = b
        .transition(
            "Take",
            (TakeArc::new(paper).named("paper"),),
            (paper.named("back").passing_on("paper"),),
            move |paper: Lent<u32>| {
                held.pass();
                (paper.pass_on(),)
            },
        )
        .id();
    let read = b
        .transition(
            "Read",
            (ReadArc::new(paper).named("paper"),),
            (),
            |_: &u32| {},
        )
        .inline()
        .timing(Timing::after(secs(10)))
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(
        net.transition_status(read).unwrap().enabled_since,
        Some(nine())
    );
    let taking = net.fire(take).unwrap().unwrap();
    let status = net.transition_status(read).unwrap();
    assert!(!status.enabled, "its only token was taken at the launch");
    assert_eq!(status.enabled_since, None);
    assert_eq!(status.due, None);
    net.advance_to(nine() + secs(4)).unwrap();
    gate.open();
    net.wait(&[taking]).unwrap();
    let status = net.transition_status(read).unwrap();
    assert_eq!(
        status.enabled_since,
        Some(nine() + secs(4)),
        "its wait starts over at the landing"
    );
    assert_eq!(status.due, Some(nine() + secs(14)));
}

// ----- set again when chosen --------------------------------------------------------

/// Chosen to fire and still enabled, a transition starts again at the
/// reading then: one firing each time it comes due, whatever its
/// auto-concurrency. Launched as chosen or reserved alike. Two threads,
/// for two functions of `Ping` in flight at once.
#[test]
fn chosen_and_still_enabled_it_starts_again() {
    let two = Launch {
        threads: NonZeroUsize::new(2),
        wait: false,
    };
    let gates: Vec<Gate> = (0..2).map(|_| Gate::new()).collect();
    let turn = InTurn::new(&gates);
    let mut b = still();
    let ping = b
        .transition("Ping", (), (), move || turn.pass())
        .auto_concurrency(2)
        .timing(Timing::after(secs(10)))
        .id();
    let hold = b
        .transition("Hold", (), (), || ())
        .inline()
        .waits_for_launch()
        .auto_concurrency(2)
        .timing(Timing::after(secs(10)))
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(net.advance().unwrap(), nine() + secs(10));
    let first = net.fire_with(ping, two).unwrap().unwrap();
    assert_eq!(first.due_at(), Some(nine() + secs(10)));
    let status = net.transition_status(ping).unwrap();
    assert_eq!(
        status.enabled_since,
        Some(nine() + secs(10)),
        "started again"
    );
    assert_eq!(status.due, Some(nine() + secs(20)));
    assert!(matches!(
        net.fire_with(ping, two),
        Err(petritype::NetError::NotDue(_))
    ));
    let reserved = net.fire_with(hold, two).unwrap().unwrap();
    assert!(reserved.is_reserved());
    assert_eq!(
        net.transition_status(hold).unwrap().enabled_since,
        Some(nine() + secs(10)),
        "reserved"
    );
    assert_eq!(
        net.fire_with(None, two).unwrap(),
        None,
        "one firing each time it comes due"
    );

    assert_eq!(net.advance().unwrap(), nine() + secs(20));
    let second = net.fire_with(ping, two).unwrap().unwrap();
    assert_eq!(
        net.transition_status(ping).unwrap().enabled_since,
        None,
        "two in flight: not enabled"
    );
    for gate in &gates {
        gate.open();
    }
    net.wait(&[first, second]).unwrap();
    assert_eq!(
        net.transition_status(ping).unwrap().enabled_since,
        Some(nine() + secs(20)),
        "landed then"
    );
}

/// Only what holds after a change is noted: a transition emptied of its
/// token and given one again within one change, an import of the marking,
/// keeps its start; in two, a removal and a put, it starts again.
#[cfg(feature = "serde")]
#[test]
fn disabled_and_enabled_again_within_one_event_it_keeps_its_start() {
    let mut b = still();
    let mail = b.place::<u32>("Mail");
    b.serializable(mail);
    b.seed(mail, [1]);
    let send = b
        .transition(
            "Send",
            (TakeArc::new(mail).named("mail"),),
            (),
            |_: Lent<u32>| {},
        )
        .timing(Timing::after(secs(30)))
        .id();
    let mut net = b.build().unwrap();
    let marking = net.export_marking().unwrap();
    net.advance_to(nine() + secs(5)).unwrap();
    let before = net.tokens(mail.id()).next().unwrap().0;
    net.record_events(true);
    net.import_marking(&marking).unwrap();
    assert_eq!(net.drain_events().count(), 1, "one event");
    let after = net.tokens(mail.id()).next().unwrap().0;
    assert_ne!(before, after, "the place was emptied and filled again");
    assert_eq!(
        net.transition_status(send).unwrap().enabled_since,
        Some(nine())
    );
    net.remove(mail.id(), after).unwrap();
    net.put(mail, 1);
    assert_eq!(
        net.transition_status(send).unwrap().enabled_since,
        Some(nine() + secs(5))
    );
}

// ----- noted when a change is whole -------------------------------------------------

/// What `read` reads at each event an observer of `net` is told, from now
/// on, in order.
fn read_at_each_event(
    net: &mut Net,
    read: impl Fn(&Net) -> Option<SystemTime> + Send + 'static,
) -> Arc<Mutex<Vec<Option<SystemTime>>>> {
    let seen: Arc<Mutex<Vec<Option<SystemTime>>>> = Arc::default();
    let kept = Arc::clone(&seen);
    net.observe(move |_, _, net| kept.lock().unwrap().push(read(net)));
    seen
}

/// The tokens one call puts or takes are one change, noted once whole: a
/// transition whose place one call empties and fills again keeps its
/// start, and an observer told of each event of it reads what was last
/// noted, a net that checks what it keeps included. A removal and a put
/// are two changes, each noted before it is told.
#[test]
fn the_tokens_one_call_puts_or_takes_are_one_change() {
    let mut b = still();
    let mail = b.place::<u32>("Mail");
    b.seed(mail, [1]);
    let send = b
        .transition(
            "Send",
            (TakeArc::new(mail).named("mail"),),
            (),
            |_: Lent<u32>| {},
        )
        .timing(Timing::after(secs(30)))
        .id();
    let mut net = b.build().unwrap();
    net.check_kept_answers(true);
    net.advance_to(nine() + secs(5)).unwrap();
    let seen = read_at_each_event(&mut net, move |net| {
        net.transition_status(send).unwrap().enabled_since
    });
    net.set_tokens(mail, [2]);
    assert_eq!(
        *seen.lock().unwrap(),
        [Some(nine()), Some(nine())],
        "what was last noted, at the removal and at the put"
    );
    assert_eq!(
        net.transition_status(send).unwrap().enabled_since,
        Some(nine()),
        "the same start"
    );

    seen.lock().unwrap().clear();
    let token = net.tokens(mail.id()).next().unwrap().0;
    net.remove(mail.id(), token).unwrap();
    net.put(mail, 3);
    assert_eq!(*seen.lock().unwrap(), [None, Some(nine() + secs(5))]);
    assert_eq!(
        net.transition_status(send).unwrap().enabled_since,
        Some(nine() + secs(5))
    );
}

/// A change through a window holds the subnet's noting until it is whole:
/// an observer that reads the subnet in the middle of it reads what was
/// last noted, and the subnet's transition keeps its start.
#[test]
fn a_subnet_reached_through_a_window_is_noted_once_the_change_is_whole() {
    let mut inner = NetBuilder::new();
    let inbox = inner.place::<u32>("Inbox");
    inner.port(inbox);
    inner.seed(inbox, [1]);
    let answer = inner
        .transition(
            "Answer",
            (TakeArc::new(inbox).named("inbox"),),
            (),
            |_: Lent<u32>| {},
        )
        .timing(Timing::after(secs(30)))
        .id();
    let mut b = still();
    let desk = b.subnet_place("Desk", inner.build().unwrap());
    let window = b.port_of::<u32>(desk, "Inbox");
    let desk = desk.id();
    let mut net = b.build().unwrap();
    net.advance_to(nine() + secs(5)).unwrap();
    let seen = read_at_each_event(&mut net, move |net| {
        net.subnet(desk)
            .unwrap()
            .transition_status(answer)
            .unwrap()
            .enabled_since
    });
    net.set_tokens(window, [2]);
    assert_eq!(*seen.lock().unwrap(), [Some(nine()), Some(nine())]);
    assert_eq!(
        net.subnet(desk)
            .unwrap()
            .transition_status(answer)
            .unwrap()
            .enabled_since,
        Some(nine())
    );
}

/// An import is one change, the markings, parameters and switches of the
/// subnets with it: a subnet's transition that the import switches on
/// again starts at the reading as the import is made.
#[cfg(feature = "serde")]
#[test]
fn an_import_is_one_change_its_subnets_with_it() {
    use petritype::{Params, Templates};
    let mut templates = Templates::new();
    templates.register("Ping", |_: &Params| {
        Ok::<Net, String>(pinger(Clock::simulated(nine())).0)
    });
    let hand = ManualTime::new(nine());
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
    let inner = templates.build("Ping", &Params::new()).unwrap();
    let ping = inner.transition_named("Ping").unwrap();
    let bay = b.subnet_place("Bay", inner).id();
    b.templates(&templates);
    let mut net = b.build().unwrap();
    let marking = net.export_marking().unwrap();
    net.subnet_scope(bay, |inner| inner.switch_off(ping))
        .unwrap()
        .unwrap();
    hand.move_on(secs(2));
    net.import_marking(&marking).unwrap();
    hand.move_on(secs(3));
    assert_eq!(
        net.subnet(bay)
            .unwrap()
            .transition_status(ping)
            .unwrap()
            .enabled_since,
        Some(nine() + secs(2)),
        "switched on by the import, as it was made"
    );
}

/// The firings one call cancels are one change: an observer told of each
/// failure reads what was last noted, and the transition their tokens
/// enable starts once, as the change is whole.
#[test]
fn the_firings_one_call_cancels_are_one_change() {
    let mut b = still();
    let mail = b.place::<u32>("Mail");
    b.seed(mail, [1, 2]);
    let hold = b
        .transition(
            "Hold",
            (TakeArc::new(mail).named("mail"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .waits_for_launch()
        .auto_concurrency(2)
        .id();
    let send = b
        .transition(
            "Send",
            (TakeArc::new(mail).named("mail"),),
            (),
            |_: Lent<u32>| {},
        )
        .timing(Timing::after(secs(30)))
        .id();
    let mut net = b.build().unwrap();
    for _ in 0..2 {
        assert!(net.fire(hold).unwrap().unwrap().is_reserved());
    }
    assert_eq!(
        net.transition_status(send).unwrap().enabled_since,
        None,
        "both tokens taken"
    );
    net.advance_to(nine() + secs(5)).unwrap();
    let seen = read_at_each_event(&mut net, move |net| {
        net.transition_status(send).unwrap().enabled_since
    });
    assert_eq!(net.cancel_in_flight().len(), 2);
    assert_eq!(*seen.lock().unwrap(), [None, None]);
    assert_eq!(
        net.transition_status(send).unwrap().enabled_since,
        Some(nine() + secs(5))
    );
}

/// A landing is one change, noted before its `Landed` is told: a transition
/// function that takes a token from a place of a net its token carries and
/// puts it back there does not start over the wait of a transition of that
/// net that reads the place; nor does a firing that passes a token back to
/// the place it took it from, for a transition that reads another token
/// there.
#[test]
fn a_landing_that_puts_a_token_back_keeps_the_start() {
    let mut garage = NetBuilder::new();
    let bay = garage.place::<String>("Bay");
    garage.port(bay);
    garage.seed(bay, ["a car".to_owned()]);
    let tow = garage
        .transition(
            "Tow",
            (ReadArc::new(bay).named("bay"),),
            (),
            |_: &String| {},
        )
        .timing(Timing::after(secs(30)))
        .id();
    let mut b = still();
    let garages = b.place_nested::<Net>("Garages");
    b.seed(garages, [garage.build().unwrap()]);
    let work = b
        .transition(
            "Work",
            (TakeArc::new(garages).reaching(["Bay"]).named("garage"),),
            (garages.named("garages").passing_on("garage"),),
            |garage: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
                let bay = garage.place_ref::<String>("Bay").unwrap();
                let (car, _) = garage.tokens(bay.id()).next().unwrap();
                let inside = garage.net();
                let car = inside.remove(bay, car)?.clone();
                inside.put(bay, car)?;
                Ok((garage.pass_on(),))
            },
        )
        .inline()
        .id();
    let paper = b.place::<u32>("Paper");
    b.seed(paper, [1, 2]);
    let watch = b
        .transition(
            "Watch",
            (ReadArc::new(paper).named("paper"),),
            (),
            |_: &u32| {},
        )
        .timing(Timing::after(secs(30)))
        .id();
    let pass = b
        .transition(
            "Pass",
            (TakeArc::new(paper).named("paper"),),
            (paper.named("back").passing_on("paper"),),
            |paper: Lent<u32>| (paper.pass_on(),),
        )
        .inline()
        .id();
    let mut net = b.build().unwrap();
    let in_garage = |net: &Net| {
        let (token, _) = net.tokens(garages.id()).next().unwrap();
        net.token::<Net>(garages.id(), token)
            .unwrap()
            .transition_status(tow)
            .unwrap()
            .enabled_since
    };
    assert_eq!(in_garage(&net), Some(nine()));
    net.advance_to(nine() + secs(5)).unwrap();
    let landed = net.fire(work).unwrap().unwrap();
    net.wait(&[landed]).unwrap();
    assert_eq!(in_garage(&net), Some(nine()), "the same start");

    let passed = net.fire(pass).unwrap().unwrap();
    net.wait(&[passed]).unwrap();
    assert_eq!(
        net.transition_status(watch).unwrap().enabled_since,
        Some(nine()),
        "the same start"
    );
}

/// A guard that fails as its transition is noted leaves it noted not
/// enabled, its start cleared. The noting does not tell the failure: the
/// change goes through, and a choice or a reading that asks the guard next
/// meets it. Enabled again, the transition starts at the reading then.
#[test]
fn a_guard_that_fails_as_it_is_noted_clears_the_start() {
    let mut b = still();
    b.param("broken", false);
    let ping = b
        .transition("Ping", (), (), || ())
        .inline()
        .guard(Guard::function("sound", ("broken",), |broken: &bool| {
            assert!(!*broken, "a broken guard");
            true
        }))
        .timing(Timing::after(secs(10)))
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(
        net.transition_status(ping).unwrap().enabled_since,
        Some(nine())
    );
    net.advance_to(nine() + secs(5)).unwrap();
    net.set_param("broken", true).unwrap();
    let status = net.transition_status(ping).unwrap();
    assert_eq!(
        (status.enabled_since, status.due),
        (None, None),
        "noted not enabled"
    );
    let asked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| net.enabled()));
    assert!(asked.is_err(), "asked, the guard fails");
    net.set_param("broken", false).unwrap();
    assert_eq!(
        net.transition_status(ping).unwrap().enabled_since,
        Some(nine() + secs(5))
    );
}

// ----- the due instant, kept ------------------------------------------------------

/// The due instant is the timing's answer for the start, kept: the timing
/// is not asked again for a reading, nor for an event that leaves the start
/// as it was, nor for a parameter it does not read; it is asked again when
/// a parameter it reads changes, and when the start does.
#[test]
fn the_due_instant_is_kept_until_the_start_or_a_parameter_changes() {
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&calls);
    let mut b = still();
    b.param("wait", secs(10));
    b.param("other", 1_u32);
    let mail = b.place::<u32>("Mail");
    let other = b.place::<u32>("Other");
    b.seed(mail, [1, 2]);
    let send = b
        .transition(
            "Send",
            (TakeArc::new(mail).named("mail"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .timing(Timing::function(
            "after the wait",
            ("wait",),
            move |start: SystemTime, wait: &Duration| {
                counted.fetch_add(1, Ordering::SeqCst);
                start.checked_add(*wait)
            },
        ))
        .id();
    let mut net = b.build().unwrap();
    let asked = || calls.load(Ordering::SeqCst);
    assert_eq!(asked(), 1, "as the net is made");
    for _ in 0..3 {
        assert_eq!(
            net.transition_status(send).unwrap().due,
            Some(nine() + secs(10))
        );
        assert_eq!(net.next_due(), Some(nine() + secs(10)));
        net.transition_statuses();
        net.firable().unwrap();
    }
    net.put(mail, 3);
    net.put(other, 1);
    net.set_param("other", 2_u32).unwrap();
    assert_eq!(asked(), 1, "nothing changed its start or its parameter");
    net.set_param("wait", secs(20)).unwrap();
    assert_eq!(
        net.transition_status(send).unwrap().due,
        Some(nine() + secs(20))
    );
    assert_eq!(asked(), 2);
    assert_eq!(net.advance().unwrap(), nine() + secs(20));
    net.fire(None).unwrap().unwrap();
    assert_eq!(
        net.transition_status(send).unwrap().due,
        Some(nine() + secs(40)),
        "started again"
    );
    assert_eq!(asked(), 3);
}

// ----- the readings ---------------------------------------------------------------

/// `enabled_since` and `due`, in one transition's status and in the
/// listing, are none for an untimed transition and for a timed one not
/// enabled, and an unknown id has no status; a net with no timed
/// transition reads none of them, nor anything due.
#[test]
fn the_readings_are_none_where_nothing_is_timed_or_enabled() {
    let mut b = still();
    let mail = b.place::<u32>("Mail");
    b.seed(mail, [1]);
    let post = b
        .transition(
            "Post",
            (TakeArc::new(mail).named("mail"),),
            (),
            |_: Lent<u32>| {},
        )
        .id();
    let untimed = b.build().unwrap();
    let status = untimed.transition_status(post).unwrap();
    assert_eq!((status.enabled_since, status.due), (None, None));
    assert!(!status.timing_failed);
    assert_eq!(untimed.next_due(), None);
    let stood = untimed.transition_statuses()[0].clone();
    assert!(stood.firable);
    assert_eq!((stood.enabled_since, stood.due), (None, None));
    assert!(!stood.timing_failed);

    let mut b = still();
    let mail = b.place::<u32>("Mail");
    let send = b
        .transition(
            "Send",
            (TakeArc::new(mail).named("mail"),),
            (),
            |_: Lent<u32>| {},
        )
        .timing(Timing::after(secs(30)))
        .id();
    let mut timed = b.build().unwrap();
    let status = timed.transition_status(send).unwrap();
    assert_eq!((status.enabled_since, status.due), (None, None));
    assert_eq!(timed.transition_status(TransitionId::new(7)), None);
    timed.put(mail, 1);
    let stood = timed.transition_statuses()[0].clone();
    assert_eq!(stood.enabled_since, Some(nine()));
    assert_eq!(stood.due, Some(nine() + secs(30)));
    assert!(!stood.firable && !stood.timing_failed);
    assert_eq!(stood.priority, Some(0.0), "its priority is told");
    assert_eq!(
        stood.outranked_by, None,
        "nothing outranks it: nothing else is firable"
    );
}

/// Noting asks only the timed transitions an event reached: an event in a
/// place no timed transition takes from asks no guard, and a net with no
/// timed transition asks none at an event.
#[test]
fn noting_asks_only_the_timed_transitions_an_event_reached() {
    let counter = || Arc::new(AtomicUsize::new(0));
    let counting = |name: &'static str, count: &Arc<AtomicUsize>, arc: &'static str| {
        let count = Arc::clone(count);
        Guard::function(name, (arc,), move |_: &u32| {
            count.fetch_add(1, Ordering::SeqCst);
            true
        })
    };
    let build = |timed: bool, on_timed: &Arc<AtomicUsize>, on_untimed: &Arc<AtomicUsize>| {
        let mut b = still();
        let watched = b.place::<u32>("Watched");
        let other = b.place::<u32>("Other");
        let mut send = b.transition(
            "Send",
            (TakeArc::new(watched).named("watched"),),
            (),
            |_: Lent<u32>| {},
        );
        send.guard(counting("watched", on_timed, "watched"));
        if timed {
            send.timing(Timing::after(secs(30)));
        }
        b.transition(
            "Post",
            (TakeArc::new(other).named("other"),),
            (),
            |_: Lent<u32>| {},
        )
        .guard(counting("other", on_untimed, "other"));
        (b.build().unwrap(), watched, other)
    };
    let (on_timed, on_untimed) = (counter(), counter());
    let (mut net, watched, other) = build(true, &on_timed, &on_untimed);
    let count = |c: &Arc<AtomicUsize>| c.load(Ordering::SeqCst);
    net.put(other, 1);
    assert_eq!(count(&on_timed), 0, "no event reached it");
    assert_eq!(count(&on_untimed), 0, "untimed: not noted");
    net.put(watched, 1);
    assert!(count(&on_timed) >= 1, "noted at the event");
    assert_eq!(count(&on_untimed), 0);
    assert_eq!(
        net.transition_status(net.transition_named("Send").unwrap())
            .unwrap()
            .enabled_since,
        Some(nine())
    );

    let (on_send, on_post) = (counter(), counter());
    let (mut net, watched, other) = build(false, &on_send, &on_post);
    net.put(watched, 1);
    net.put(other, 1);
    assert_eq!((count(&on_send), count(&on_post)), (0, 0), "nothing noted");
}

// ----- another clock ------------------------------------------------------------------

/// A net that enters a tree whose clock is another starts every start over
/// at the reading of the tree's clock then: as a subnet when the tree is
/// made, and as a token put in later, at any depth.
#[test]
fn a_net_entering_a_tree_with_another_clock_starts_over() {
    let long_ago = SystemTime::UNIX_EPOCH + secs(1_000_000_000);
    let (inner, ping) = pinger(Clock::simulated(long_ago));
    assert_eq!(
        inner.transition_status(ping).unwrap().enabled_since,
        Some(long_ago)
    );
    let mut b = still();
    let bay = b.subnet_place("Bay", inner).id();
    let shelf = b.place_nested::<Net>("Shelf");
    b.stepping(shelf, Stepping::Passive);
    let mut net = b.build().unwrap();
    let in_the_bay = net.subnet(bay).unwrap();
    let status = in_the_bay.transition_status(ping).unwrap();
    assert_eq!(status.enabled_since, Some(nine()));
    assert_eq!(status.due, Some(nine() + secs(10)));

    net.advance_to(nine() + secs(3)).unwrap();
    let (carried, _) = pinger(Clock::simulated(long_ago));
    let token = net.put(shelf, carried);
    let (since, due) = net
        .nested_scope(shelf.id(), token, |nets| {
            let carried = &nets[0].1;
            let status = carried.transition_status(ping).unwrap();
            (status.enabled_since, status.due)
        })
        .unwrap();
    assert_eq!(since, Some(nine() + secs(3)));
    assert_eq!(due, Some(nine() + secs(13)));
    assert_eq!(
        net.next_due(),
        Some(nine() + secs(10)),
        "the subnet's first"
    );
}

/// A net given a new clock starts every start over at its reading, the
/// nets inside it too.
#[test]
fn a_net_given_a_new_clock_starts_over() {
    let (inner, ping) = pinger(Clock::simulated(nine()));
    let mut b = still();
    let send = b
        .transition("Send", (), (), || ())
        .inline()
        .timing(Timing::after(secs(30)))
        .id();
    let bay = b.subnet_place("Bay", inner).id();
    let mut net = b.build().unwrap();
    let later = nine() + secs(3_600);
    net.set_clock(Clock::simulated(later)).unwrap();
    let status = net.transition_status(send).unwrap();
    assert_eq!(status.enabled_since, Some(later));
    assert_eq!(status.due, Some(later + secs(30)));
    assert_eq!(
        net.subnet(bay)
            .unwrap()
            .transition_status(ping)
            .unwrap()
            .enabled_since,
        Some(later)
    );
}

/// A duplicate goes by a copy of its original's clock, and starts every
/// start over at its reading.
#[cfg(feature = "serde")]
#[test]
fn a_duplicate_starts_over_on_its_copy_of_the_clock() {
    use petritype::{Params, Templates};
    let mut templates = Templates::new();
    templates.register("Ping", |_: &Params| {
        Ok::<Net, String>(pinger(Clock::simulated(nine())).0)
    });
    let mut net = templates.build("Ping", &Params::new()).unwrap();
    let ping = net.transition_named("Ping").unwrap();
    net.advance_to(nine() + secs(5)).unwrap();
    let copy = net.duplicate().unwrap();
    assert_eq!(copy.now(), nine() + secs(5));
    assert_eq!(
        copy.transition_status(ping).unwrap().enabled_since,
        Some(nine() + secs(5))
    );
    assert_eq!(
        net.transition_status(ping).unwrap().enabled_since,
        Some(nine()),
        "the original keeps its own"
    );
}

/// A save keeps no start: a restored net starts every start at the reading
/// of its clock as it is restored.
#[cfg(feature = "serde")]
#[test]
fn a_restored_net_starts_at_the_reading_at_the_restore() {
    use petritype::{Parameter, Params, Templates};
    let hand = ManualTime::new(nine());
    let source = hand.clone();
    let mut templates = Templates::new();
    templates.register("Post", move |_: &Params| {
        let mut b = NetBuilder::new();
        b.clock(Clock::real().source(source.clone()));
        b.exposed();
        let mail = b.place::<u32>("Mail");
        b.serializable(mail);
        b.transition(
            "Send",
            (TakeArc::new(mail).named("mail"),),
            (),
            |_: Lent<u32>| {},
        )
        .timing(Timing::after(Parameter::named("wait")));
        b.param("wait", secs(30));
        b.build()
    });
    let mut net = templates.build("Post", &Params::new()).unwrap();
    let send = net.transition_named("Send").unwrap();
    let mail = net.place_ref::<u32>("Mail").unwrap();
    net.put(mail, 1);
    assert_eq!(
        net.transition_status(send).unwrap().enabled_since,
        Some(nine())
    );
    hand.move_on(secs(3_600));
    let saved = net.to_json().unwrap();
    let restored = templates.restore(saved).unwrap();
    let status = restored.transition_status(send).unwrap();
    assert_eq!(status.enabled_since, Some(nine() + secs(3_600)));
    assert_eq!(status.due, Some(nine() + secs(3_630)));
    assert_eq!(
        net.transition_status(send).unwrap().enabled_since,
        Some(nine())
    );
}
