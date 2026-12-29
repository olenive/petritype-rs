//! A timed transition is firable when it is enabled, the clock reads its
//! due instant or later, and nothing of higher priority in its net is
//! firable or in flight. Not yet due, it holds nothing back, and being
//! outranked does not stop its delay. Everything that chooses asks firable;
//! a named fire of one not yet due is refused, `NotDue`. Among timed
//! transitions firable together, the earliest due is offered first, and a
//! step launches them in that order.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::control::{Control, Value};
use petritype::drivers::{self, DriverError, Limits, Mode};
use petritype::{
    Clock, Lent, ManualTime, Net, NetBuilder, NetError, NotEnabledReason, Offered, PressError,
    ReadArc, Selector, TakeArc, Timing, TransitionBuilder, TransitionId,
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

/// A builder whose clock stands still at nine.
fn still() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    b.exposed();
    b
}

/// `name`, which takes from a place of its own, `{name} in`, seeded with
/// one token, inline.
fn with_token<'b>(b: &'b mut NetBuilder, name: &str) -> TransitionBuilder<'b> {
    let place = b.place::<u32>(format!("{name} in"));
    b.seed(place, [1]);
    let mut transition = b.transition(
        name,
        (TakeArc::new(place).named("in"),),
        (),
        |_: Lent<u32>| {},
    );
    transition.inline();
    transition
}

/// The name of `transition` in `net`.
fn name_of(net: &Net, transition: TransitionId) -> String {
    net.transitions()
        .find(|(id, _)| *id == transition)
        .map(|(_, info)| info.name.to_owned())
        .unwrap()
}

// ----- firable once due ----------------------------------------------------------

/// Enabled and not yet due, a timed transition is not firable; from its
/// due instant it is.
#[test]
fn a_timed_transition_is_firable_from_its_due_instant() {
    let mut b = still();
    let send = with_token(&mut b, "Send")
        .timing(Timing::after(secs(30)))
        .id();
    let mut net = b.build().unwrap();
    assert!(net.transition_status(send).unwrap().enabled);
    assert!(!net.transition_status(send).unwrap().firable);
    assert!(net.firable().unwrap().is_empty());
    assert!(!net.transition_statuses()[0].firable);
    net.advance_to(nine() + secs(29)).unwrap();
    assert!(
        !net.transition_status(send).unwrap().firable,
        "a second early"
    );
    assert_eq!(net.advance().unwrap(), nine() + secs(30));
    assert!(net.transition_status(send).unwrap().firable);
    assert!(net.transition_statuses()[0].firable);
    let firing = net.fire(None).unwrap().expect("due");
    assert_eq!(firing.transition(), send);
}

/// A timed transition not yet due holds no lower priority back; one
/// outranked is told so before it is due, waits out its delay all the same,
/// and once nothing outranks it it is firable at once, for the instant it
/// came due.
#[test]
fn not_yet_due_it_holds_nothing_back_and_outranked_it_waits_all_the_same() {
    let mut b = still();
    let high = with_token(&mut b, "High")
        .timing(Timing::after(secs(10)))
        .priority(2.0)
        .id();
    let low = with_token(&mut b, "Low").id();
    let mut net = b.build().unwrap();
    assert_eq!(net.firable().unwrap(), [low]);
    let stood = net.transition_statuses()[high.index() as usize].clone();
    assert_eq!(stood.priority, Some(2.0), "its priority is told");
    assert!(!stood.firable);
    assert_eq!(stood.outranked_by, None, "nothing firable is above it");
    assert_eq!(
        net.transition_statuses()[low.index() as usize].outranked_by,
        None
    );
    assert_eq!(net.fire(None).unwrap().unwrap().transition(), low);

    let mut b = still();
    let urgent = with_token(&mut b, "Urgent").priority(2.0).id();
    let later = with_token(&mut b, "Later")
        .timing(Timing::after(secs(10)))
        .id();
    let mut net = b.build().unwrap();
    let status = net.transition_status(later).unwrap();
    assert_eq!(status.enabled_since, Some(nine()), "outranked, and started");
    assert_eq!(
        status.outranked_by.map(|by| by.transition),
        Some(urgent),
        "outranked before it is due, as it will be once due"
    );
    assert_eq!(net.advance().unwrap(), nine() + secs(10));
    let stood = net.transition_statuses()[later.index() as usize].clone();
    assert!(!stood.firable);
    assert_eq!(stood.outranked_by.map(|by| by.transition), Some(urgent));
    assert_eq!(net.fire(None).unwrap().unwrap().transition(), urgent);
    let firing = net.fire(None).unwrap().expect("due since its own instant");
    assert_eq!(firing.transition(), later);
    assert_eq!(firing.due_at(), Some(nine() + secs(10)));
}

// ----- what chooses asks firable ----------------------------------------------------

/// An unnamed fire, a step, a run, a deep step into a net inside, a fire
/// control and the selector each ask firable: none takes a timed
/// transition before it is due.
#[test]
fn everything_that_chooses_asks_firable() {
    let offered: Arc<Mutex<Vec<Vec<String>>>> = Arc::default();
    let seen = Arc::clone(&offered);
    let mut b = still();
    let send = with_token(&mut b, "Send")
        .timing(Timing::after(secs(10)))
        .id();
    b.control(Control::fire("send", "Send", send));
    b.selector(Selector::function(
        "seen",
        (),
        move |offered: &[Offered]| {
            seen.lock()
                .unwrap()
                .push(offered.iter().map(|o| o.name.to_owned()).collect());
            offered.first().map(|o| o.transition)
        },
    ));
    let mut inner = NetBuilder::new();
    let inside = with_token(&mut inner, "Inside")
        .timing(Timing::after(secs(10)))
        .id();
    let bay = b.subnet_place("Bay", inner.build().unwrap()).id();
    let mut net = b.build().unwrap();

    assert_eq!(net.fire(None).unwrap(), None, "an unnamed fire, deep");
    assert!(net.step().unwrap().is_empty(), "a step");
    assert!(matches!(
        net.press("send", Value::None),
        Err(PressError::Fire(NetError::NotDue(_)))
    ));
    let summary = drivers::run(&mut net, Mode::Sequential, Limits::default()).unwrap();
    assert_eq!(summary.counts.launched, 0, "a run");
    assert_eq!(
        summary.waiting.as_ref().map(petritype::Waiting::words),
        Some(
            "waits for the clock: transition \"Inside\" is due to fire at \
             2027-01-15T09:00:10.000Z (in the net of the subnet place \"Bay\")"
        ),
        "of the two due together, the one a step comes to first"
    );
    assert!(offered.lock().unwrap().is_empty(), "nothing offered");

    assert_eq!(net.advance().unwrap(), nine() + secs(10));
    let fired = [net.fire(None).unwrap(), net.fire(None).unwrap()];
    assert_eq!(
        fired[0].as_ref().map(|firing| firing.transition()),
        Some(inside),
        "the net inside first, its place's nets stepped before the net around"
    );
    let (own, deep): (Vec<_>, Vec<_>) = fired
        .into_iter()
        .map(|firing| firing.expect("both due"))
        .partition(|firing| firing.path().is_empty());
    assert_eq!(own[0].transition(), send);
    assert_eq!(*offered.lock().unwrap(), [vec!["Send".to_owned()]]);
    assert_eq!(deep[0].transition(), inside, "the net inside, due");
    assert_eq!(deep[0].nested_ids(), [net.subnet(bay).unwrap().id()]);
}

/// A named fire is refused, of all that is wrong, first for an unknown
/// transition, then for one not enabled, then for one not yet due, naming
/// the net, the transition and its due instant, and then for one
/// outranked.
#[test]
fn a_named_fire_is_refused_not_due_in_its_order() {
    let mut b = still();
    let urgent = with_token(&mut b, "Urgent").priority(2.0).id();
    let send = with_token(&mut b, "Send")
        .timing(Timing::after(secs(10)))
        .id();
    let empty = b.place::<u32>("Empty");
    let idle = b
        .transition(
            "Idle",
            (TakeArc::new(empty).named("empty"),),
            (),
            |_: Lent<u32>| {},
        )
        .timing(Timing::after(secs(1)))
        .id();
    let mut net = b.build().unwrap();
    assert!(matches!(
        net.fire(TransitionId::new(9)),
        Err(NetError::UnknownTransition { .. })
    ));
    assert!(matches!(
        net.fire(idle),
        Err(NetError::NotEnabled {
            reason,
            ..
        }) if *reason == NotEnabledReason::NoBinding
    ));
    // Urgent, firable, outranks Send as well: not due is said first.
    assert_eq!(net.firable().unwrap(), [urgent]);
    match net.fire(send) {
        Err(NetError::NotDue(not_due)) => {
            assert_eq!(
                (not_due.net, not_due.transition, not_due.due, not_due.now),
                (net.id(), send, nine() + secs(10), nine())
            );
            // The name is the message's.
            let said = not_due.to_string();
            assert!(
                said.contains("\"Send\"")
                    && said.contains("not due until 2027-01-15T09:00:10.000Z")
                    && said.contains("the clock reads 2027-01-15T09:00:00.000Z"),
                "{said}"
            );
        }
        other => panic!("not due, not {other:?}"),
    }
    assert_eq!(net.advance().unwrap(), nine() + secs(10));
    assert!(matches!(
        net.fire(send),
        Err(NetError::Outranked(outranked)) if outranked.outranked_by.transition == urgent
    ));
    net.fire(urgent).unwrap().unwrap();
    assert_eq!(
        net.fire(send).unwrap().unwrap().due_at(),
        Some(nine() + secs(10))
    );
}

// ----- due order --------------------------------------------------------------------

/// Among timed transitions firable together at one priority, only those
/// with the earliest due instant are offered, beside the untimed ones: to
/// the selector, and to the tie-break, whatever the order of declaration.
/// A step that launches several launches them in due order.
#[test]
fn the_earliest_due_is_offered_first_and_a_step_launches_in_due_order() {
    let build = |selector: Option<Arc<Mutex<Vec<Vec<String>>>>>| {
        let hand = ManualTime::new(nine());
        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
        let a = with_token(&mut b, "A").timing(Timing::after(secs(30))).id();
        let bee = with_token(&mut b, "B").timing(Timing::after(secs(10))).id();
        let c = with_token(&mut b, "C").timing(Timing::after(secs(20))).id();
        let d = with_token(&mut b, "D").timing(Timing::after(secs(20))).id();
        let u = with_token(&mut b, "U").id();
        if let Some(seen) = selector {
            b.selector(Selector::function(
                "first",
                (),
                move |offered: &[Offered]| {
                    seen.lock()
                        .unwrap()
                        .push(offered.iter().map(|o| o.name.to_owned()).collect());
                    offered.first().map(|o| o.transition)
                },
            ));
        }
        let net = b.build().unwrap();
        hand.move_on(secs(45));
        (net, hand, [a, bee, c, d, u])
    };
    let names = |net: &Net, firings: &[petritype::Firing]| -> Vec<String> {
        firings
            .iter()
            .map(|f| name_of(net, f.transition()))
            .collect()
    };

    let offered: Arc<Mutex<Vec<Vec<String>>>> = Arc::default();
    let (mut net, _hand, _) = build(Some(Arc::clone(&offered)));
    let firings = net.step().unwrap();
    assert_eq!(names(&net, &firings), ["B", "C", "D", "A", "U"]);
    let dues: Vec<Option<SystemTime>> = firings.iter().map(|f| f.due_at()).collect();
    assert_eq!(
        dues,
        [
            Some(nine() + secs(10)),
            Some(nine() + secs(20)),
            Some(nine() + secs(20)),
            Some(nine() + secs(30)),
            None
        ]
    );
    let offered = offered.lock().unwrap();
    assert_eq!(
        offered[0],
        ["B", "U"],
        "the earliest due beside the untimed"
    );
    assert_eq!(offered[1], ["C", "D", "U"], "two due together");
    assert_eq!(offered[2], ["D", "U"]);
    assert_eq!(offered[3], ["A", "U"]);
    assert_eq!(offered[4], ["U"]);

    let (mut net, _hand, [a, bee, c, d, _]) = build(None);
    let mut fired = Vec::new();
    while let Some(firing) = net.fire(None).unwrap() {
        fired.push(firing.transition());
    }
    assert_eq!(
        fired[..4],
        [bee, c, d, a],
        "the tie-break among the earliest due"
    );
}

/// Due order is strict: of the timed transitions enabled and due at one
/// priority, only those due earliest are offered, also when the earliest
/// cannot launch, its token being read by a firing in flight; one due later
/// waits behind it, and fires once the earliest has.
#[test]
fn one_due_later_waits_behind_the_earliest_that_cannot_launch() {
    let gate = Gate::new();
    let held = gate.clone();
    let hand = ManualTime::new(nine());
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
    let paper = b.place::<u32>("Paper");
    b.seed(paper, [1]);
    let read = b
        .transition(
            "Read",
            (ReadArc::new(paper).named("paper"),),
            (),
            move |_: &u32| held.pass(),
        )
        .id();
    let early = b
        .transition(
            "Early",
            (TakeArc::new(paper).named("paper"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .timing(Timing::after(secs(10)))
        .id();
    let later = with_token(&mut b, "Later")
        .timing(Timing::after(secs(20)))
        .id();
    let mut net = b.build().unwrap();
    let reading = net.fire(read).unwrap().unwrap();
    hand.move_on(secs(25));
    assert!(
        net.transition_status(early).unwrap().firable
            && net.transition_status(later).unwrap().firable
    );
    assert_eq!(net.fire(None).unwrap(), None, "Later waits behind Early");
    assert!(
        matches!(net.waiting(), Some(petritype::Waiting::FreeToken(free)) if free.transition == early),
        "Early waits for its token"
    );
    gate.open();
    net.wait(&[reading]).unwrap();
    net.switch_off(read).unwrap();
    let fired: Vec<TransitionId> = [net.fire(None).unwrap(), net.fire(None).unwrap()]
        .into_iter()
        .map(|firing| firing.expect("due").transition())
        .collect();
    assert_eq!(fired, [early, later]);
}

/// So where the earliest waits for a thread: the only one is another
/// function's. `Later`, which needs none, waits behind it.
#[test]
fn one_due_later_waits_behind_the_earliest_that_waits_for_a_thread() {
    let gate = Gate::new();
    let held = gate.clone();
    let hand = ManualTime::new(nine());
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()).rate(1.0).source(hand.clone()));
    let slow = b.place::<u32>("Slow in");
    b.seed(slow, [1]);
    let mix = b
        .transition(
            "Mix",
            (TakeArc::new(slow).named("n"),),
            (),
            move |_: Lent<u32>| held.pass(),
        )
        .id();
    let early = b.place::<u32>("Early in");
    b.seed(early, [1]);
    let early = b
        .transition(
            "Early",
            (TakeArc::new(early).named("n"),),
            (),
            |_: Lent<u32>| {},
        )
        .timing(Timing::after(secs(10)))
        .id();
    let later = with_token(&mut b, "Later")
        .timing(Timing::after(secs(20)))
        .id();
    let mut net = b.build().unwrap();
    net.set_thread_limit(std::num::NonZeroUsize::MIN);
    let mixing = net.fire(mix).unwrap().unwrap();
    hand.move_on(secs(25));
    let firable = [early, later].map(|t| net.transition_status(t).unwrap().firable);
    assert_eq!(firable, [true, true]);
    assert_eq!(net.fire(None).unwrap(), None, "Later waits behind Early");
    assert!(net.step().unwrap().is_empty());
    gate.open();
    net.wait(&[mixing]).unwrap();
    let first = net.fire(None).unwrap().expect("Early has its thread");
    assert_eq!(first.transition(), early);
    net.wait(&[first]).unwrap();
    let second = net.fire(None).unwrap().expect("due");
    assert_eq!(second.transition(), later);
}

/// A timed transition launches once in a step, though its timing answers
/// its own start, so that it is due again as soon as it is chosen, and its
/// auto-concurrency and its tokens allow more: a step launches it once, or
/// reserves it once where it waits for its launch, and a run launches it
/// once a round, though a concurrent run's round is pass after pass of
/// steps. A second step launches it again.
#[test]
fn a_step_launches_a_timed_transition_once() {
    let build = |reserve: bool| {
        let mut b = still();
        let inbox = b.place::<u32>("Inbox");
        b.seed(inbox, [1, 2, 3, 4, 5]);
        let mut send = b.transition(
            "Send",
            (TakeArc::new(inbox).named("in"),),
            (),
            |_: Lent<u32>| {},
        );
        send.inline()
            .auto_concurrency(3)
            .timing(Timing::after(Duration::ZERO));
        if reserve {
            send.waits_for_launch();
        }
        let send = send.id();
        (b.build().unwrap(), inbox, send)
    };

    let (mut net, inbox, send) = build(false);
    let firings = net.step().unwrap();
    assert_eq!(firings.len(), 1, "launched once in the step");
    assert_eq!(firings[0].transition(), send);
    assert_eq!(net.count(inbox.id()), 4);
    assert_eq!(net.step().unwrap().len(), 1, "and once in the next");
    assert_eq!(net.count(inbox.id()), 3);

    let (mut net, inbox, _) = build(true);
    let reserved = net.step().unwrap();
    assert_eq!(reserved.len(), 1, "reserved once in the step");
    assert!(reserved[0].is_reserved());
    assert_eq!(net.count(inbox.id()), 4);

    for mode in [Mode::Sequential, Mode::Concurrent] {
        let (mut net, inbox, _) = build(false);
        let signal = drivers::RunSignal::new();
        let mut seen = Vec::new();
        drivers::run_indefinitely(&mut net, mode, None, &signal, |net| {
            seen.push(net.count(inbox.id()));
            if net.count(inbox.id()) == 0 {
                signal.stop();
            }
        })
        .unwrap();
        assert_eq!(seen, [5, 4, 3, 2, 1, 0], "{mode:?}: once a round");
    }
}

// ----- the fuse, and a reservation -----------------------------------------------------

/// The fuse of a run asks firable: a timed transition waiting out its delay
/// is not runaway, and the run ends waiting for the clock. Once it is due,
/// a spent fuse blows on it.
#[test]
fn the_fuse_does_not_blow_on_a_transition_waiting_out_its_delay() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let mut b = still();
        let send = with_token(&mut b, "Send")
            .timing(Timing::after(secs(10)))
            .id();
        let mut net = b.build().unwrap();
        let fused = Limits {
            error_after_n_firings: Some(0),
            ..Limits::default()
        };
        let summary = drivers::run(&mut net, mode, fused).unwrap();
        assert_eq!(summary.counts.launched, 0, "{mode:?}");
        assert_eq!(
            summary.waiting.as_ref().map(petritype::Waiting::words),
            Some(
                "waits for the clock: transition \"Send\" is due to fire at \
                 2027-01-15T09:00:10.000Z"
            ),
            "{mode:?}"
        );
        assert!(!summary.quiesced, "{mode:?}");
        net.advance().unwrap();
        assert!(
            matches!(
                drivers::run(&mut net, mode, fused),
                Err(DriverError::TooManyFirings { transition, .. }) if transition == send
            ),
            "{mode:?}"
        );
    }
}

/// A timed transition that waits for its launch is reserved when it is
/// chosen, once due, as any other.
#[test]
fn a_timed_transition_that_waits_for_its_launch_is_reserved_when_chosen() {
    let mut b = still();
    let hold = with_token(&mut b, "Hold")
        .timing(Timing::after(secs(10)))
        .waits_for_launch()
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(net.fire(None).unwrap(), None);
    assert_eq!(net.advance().unwrap(), nine() + secs(10));
    let reserved = net.fire(None).unwrap().expect("due, and chosen");
    assert!(reserved.is_reserved());
    assert_eq!(reserved.transition(), hold);
    assert_eq!(net.firings_reserved().len(), 1);
    let launched = net.launch(hold, Value::None).unwrap();
    net.wait(&[launched]).unwrap();
    assert_eq!(net.counts().landed, 1);
}
