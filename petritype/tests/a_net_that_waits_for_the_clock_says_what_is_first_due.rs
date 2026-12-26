//! A net that waits for the clock says what is first due, and when, after
//! the head `waits for the clock: `, in the words a `DueFirst` uses for the
//! same things, and
//! where it is, innermost first: a timed transition due to fire, a
//! transition that reads external state due to be asked again, the next try
//! of a firing between tries, and the net-time deadline such a firing
//! reaches, which says first that the firing waits for its transition to be
//! switched on where it is switched off. Exactly one thing is named: what a
//! run wakes for first, and of things due at the same instant, the one it
//! comes to first. Its round fails the firings past their deadline and
//! launches the tries due before anything is chosen, net by net down the
//! tree; then its choice fires a timed transition, in the nets in the order
//! a step comes to them, and of a net's own the one the net's choice takes.
//! A run that ends says the same, at rest on a clock that stands still or at
//! its `until` on one that moves; so does a launch waited for, of the clock
//! beside it, and a run beside a reservation sleeps for what is due later as
//! it says. No test sleeps: clocks stand still, or read a source moved by
//! hand.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, mpsc};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    Clock, Event, ExternalState, FailureKind, Guard, Lent, ManualTime, Net, NetBuilder, Stepping,
    TakeArc, TieBreak, Timing, TransitionBuilder, TransitionId, Waiting,
};

use crate::support;
use support::gate::{PATIENCE, within_patience};

/// 2027-01-15T08:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// The instant `seconds` after nine, as the words write it.
fn at(seconds: u64) -> String {
    format!("2027-01-15T08:00:{seconds:02}.000Z")
}

const MODES: [Mode; 2] = [Mode::Sequential, Mode::Concurrent];

/// What a net that waits for the clock says, `what` first due.
fn due(what: &str) -> String {
    format!("waits for the clock: {what}")
}

/// What a net waits for, in words.
fn said(waiting: &Option<Waiting>) -> Option<String> {
    waiting.as_ref().map(Waiting::to_string)
}

/// What a net waits for on the clock beside a reservation, in words, or
/// what it waits for, the clock or another, where nothing is reserved.
fn on_the_clock(waiting: &Option<Waiting>) -> Option<String> {
    match waiting {
        Some(Waiting::Launch(launch)) => launch.clock.as_ref().map(|clock| clock.words.clone()),
        other => said(other),
    }
}

/// What declines its first call: `Charge`'s transition function.
#[derive(Debug)]
struct Declined;

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("declined")
    }
}

impl std::error::Error for Declined {}

/// Declares `Charge` on `b`: it takes the order in `Orders` and puts it in
/// `Paid`, inline, two tries `wait` seconds apart, its net-time deadline
/// `deadline` seconds after its launch where given, its function declining
/// the first call.
fn till(b: &mut NetBuilder, wait: u64, deadline: Option<u64>) {
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    b.seed(orders, [7]);
    let calls = AtomicU32::new(0);
    let mut charge = b.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (paid.named("paid"),),
        move |order: Lent<u32>| {
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                Err(Declined)
            } else {
                Ok((*order,))
            }
        },
    );
    charge
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(secs(wait)));
    if let Some(deadline) = deadline {
        charge.net_time_deadline(Timing::after(secs(deadline)));
    }
}

/// Declares `name` on `b`: every `every` seconds it takes its own place's
/// token, `{name}s`, and puts it back, inline.
fn ping<'b>(b: &'b mut NetBuilder, name: &str, every: u64) -> TransitionBuilder<'b> {
    let place = b.place::<u32>(format!("{name}s"));
    b.seed(place, [1]);
    let mut transition = b.transition(
        name,
        (TakeArc::new(place).named("x"),),
        (place.named("y"),),
        |x: Lent<u32>| (*x,),
    );
    transition.inline().timing(Timing::every(secs(every)));
    transition
}

/// Declares `Look` on `b`, which takes `Sky`'s token once the sky is clear,
/// which it never is, asked again every `recheck` seconds, and `Slow`,
/// timed `slow` seconds after its start, which makes the net wait for the
/// clock.
fn looking(b: &mut NetBuilder, recheck: u64, slow: u64) {
    let sky = b.place::<u32>("Sky");
    b.seed(sky, [1]);
    b.transition(
        "Look",
        (TakeArc::new(sky).named("sky"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline()
    .guard(Guard::function("clear", ("sky",), |_: &u32| false))
    .reads_external_state(ExternalState::new().recheck_every(secs(recheck)));
    let q = b.place::<u32>("Q");
    b.seed(q, [1]);
    b.transition("Slow", (TakeArc::new(q).named("q"),), (), |_: Lent<u32>| {})
        .inline()
        .timing(Timing::after(secs(slow)));
}

/// Where the net that holds what is due is.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Where {
    /// The net run itself.
    Own,
    /// The subnet of `Desk`, a subnet place a step enters.
    Subnet,
    /// The net of a token at rest in `Tills`, a place a step enters.
    Token,
    /// The net of a token at rest in `Shelf`, a passive place.
    Passive,
}

const WHERE: [Where; 4] = [Where::Own, Where::Subnet, Where::Token, Where::Passive];

impl Where {
    /// Where, in the words, innermost first.
    fn words(self) -> &'static str {
        match self {
            Where::Own => "",
            Where::Subnet => " (in the net of the subnet place \"Desk\")",
            Where::Token => " (in the net of token 0 of place \"Tills\")",
            Where::Passive => " (in the net of token 0 of place \"Shelf\")",
        }
    }
}

/// The net a run goes through, on `clock`: one that `inner` declares
/// itself, or one holding that net where `place` says, with what `around`
/// declares of its own.
fn placed(
    place: Where,
    clock: Clock,
    inner: impl FnOnce(&mut NetBuilder),
    around: impl FnOnce(&mut NetBuilder),
) -> Net {
    let mut b = NetBuilder::new();
    b.clock(clock);
    if place == Where::Own {
        inner(&mut b);
        around(&mut b);
        return b.build().unwrap();
    }
    let mut held = NetBuilder::new();
    inner(&mut held);
    let held = held.build().unwrap();
    match place {
        Where::Subnet => {
            b.subnet_place("Desk", held);
        }
        Where::Token | Where::Passive => {
            let name = if place == Where::Token {
                "Tills"
            } else {
                "Shelf"
            };
            let tokens = b.place_nested::<Net>(name);
            if place == Where::Passive {
                b.stepping(tokens, Stepping::Passive);
            }
            b.seed(tokens, [held]);
        }
        Where::Own => unreachable!(),
    }
    around(&mut b);
    b.build().unwrap()
}

/// `f` with the net that holds what is due, of a net [`placed`] there.
fn inside<R>(net: &mut Net, place: Where, f: impl FnOnce(&mut Net) -> R) -> R {
    let first = |net: &Net, name: &str| {
        let place = net.place_named(name).unwrap();
        (place, net.tokens(place).next().unwrap().0)
    };
    match place {
        Where::Own => f(net),
        Where::Subnet => {
            let desk = net.place_named("Desk").unwrap();
            net.subnet_scope(desk, f).unwrap()
        }
        Where::Token | Where::Passive => {
            let (place, token) = first(
                net,
                if place == Where::Token {
                    "Tills"
                } else {
                    "Shelf"
                },
            );
            net.nested_scope(place, token, |nets| f(&mut *nets[0].1))
                .unwrap()
        }
    }
}

/// `Charge`, of a net [`placed`], fired once, its first try declined, and
/// switched off where `off`.
fn fire_charge(net: &mut Net, place: Where, off: bool) {
    inside(net, place, |till| {
        let charge = till.transition_named("Charge").unwrap();
        let firing = till.fire(charge).unwrap().expect("named");
        assert!(firing.is_between_tries());
        if off {
            till.switch_off(charge).unwrap();
        }
    });
}

/// Each kind of thing due a run wakes for.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    /// `Ping`, timed every ten seconds.
    Timed,
    /// `Look`, asked again every five seconds, and `Slow`, timed after
    /// twenty.
    Recheck,
    /// `Charge`'s next try, twenty seconds on.
    Try,
    /// `Charge`'s deadline, ten seconds on, before its next try.
    Deadline,
    /// As `Deadline`, `Charge` switched off.
    SwitchedOff,
}

const KINDS: [Kind; 5] = [
    Kind::Timed,
    Kind::Recheck,
    Kind::Try,
    Kind::Deadline,
    Kind::SwitchedOff,
];

impl Kind {
    /// Declares it on `b`.
    fn declare(self, b: &mut NetBuilder) {
        match self {
            Kind::Timed => {
                ping(b, "Ping", 10);
            }
            Kind::Recheck => looking(b, 5, 20),
            Kind::Try => till(b, 20, None),
            Kind::Deadline | Kind::SwitchedOff => till(b, 20, Some(10)),
        }
    }

    /// What is first due, in the words, and when, in seconds after nine.
    fn first_due(self) -> (String, u64) {
        let (what, seconds) = match self {
            Kind::Timed => ("transition \"Ping\" is due to fire at", 10),
            Kind::Recheck => ("transition \"Look\" is due to be asked again at", 5),
            Kind::Try => (
                "the next try of firing 1 of transition \"Charge\" is due at",
                20,
            ),
            Kind::Deadline => (
                "firing 1 of transition \"Charge\" reaches its net_time_deadline at",
                10,
            ),
            Kind::SwitchedOff => (
                "firing 1 of transition \"Charge\" waits between tries for its transition to be \
                 switched on, and reaches its net_time_deadline at",
                10,
            ),
        };
        (format!("{what} {}", at(seconds)), seconds)
    }

    /// Whether a run wakes for it in a passive place's net: a run launches
    /// the tries and fails the firings past their deadline there, though it
    /// fires nothing and asks nothing again there.
    fn wakes_a_run_in_a_passive_net(self) -> bool {
        !matches!(self, Kind::Timed | Kind::Recheck)
    }
}

/// A net with `kind` due `place`, on `clock`, `Charge` fired.
fn net_with(kind: Kind, place: Where, clock: Clock) -> Net {
    let mut net = placed(place, clock, |b| kind.declare(b), |_| {});
    if matches!(kind, Kind::Try | Kind::Deadline | Kind::SwitchedOff) {
        fire_charge(&mut net, place, kind == Kind::SwitchedOff);
    }
    net
}

/// For each kind of thing due, in the net run, a subnet, a token's net
/// and a passive place's net: the net says it waits for the clock for it,
/// when, and where, and `next_due` is that instant; a run that ends says
/// the same, at rest on a clock that stands still and at its `until` on
/// one that moves, in either mode. In a
/// passive place's net, a timed transition or a recheck wakes no run, and
/// the net does not wait.
#[test]
fn a_net_names_what_is_first_due_and_when_and_where() {
    for kind in KINDS {
        for place in WHERE {
            for mode in MODES {
                for moving in [false, true] {
                    names_what_is_first_due(kind, place, mode, moving);
                }
            }
        }
    }
}

/// One case of [`a_net_names_what_is_first_due_and_when_and_where`].
fn names_what_is_first_due(kind: Kind, place: Where, mode: Mode, moving: bool) {
    let case = format!("{kind:?}, {place:?}, {mode:?}, moving {moving}");
    let clock = if moving {
        Clock::simulated(nine())
            .rate(1.0)
            .source(ManualTime::new(nine()))
    } else {
        Clock::simulated(nine())
    };
    let mut net = net_with(kind, place, clock);
    let (what, seconds) = kind.first_due();
    let words = (place != Where::Passive || kind.wakes_a_run_in_a_passive_net())
        .then(|| due(&format!("{what}{}", place.words())));
    let waiting = net.waiting();
    assert_eq!(said(&waiting), words, "{case}");
    assert_eq!(
        waiting.is_some(),
        matches!(waiting, Some(Waiting::Clock(_))),
        "{case}: the clock"
    );
    assert_eq!(net.next_due(), Some(nine() + secs(seconds)), "{case}");
    let limits = Limits {
        until: moving.then(nine),
        ..Limits::default()
    };
    let summary = drivers::run(&mut net, mode, limits).unwrap();
    assert_eq!(
        (summary.quiesced, said(&summary.waiting)),
        (words.is_none(), words),
        "{case}: a run that ends"
    );
    assert_eq!(net.now(), nine(), "{case}");
}

// ----- beside a reservation ----------------------------------------------------------------

/// A net on `clock` with `Hold`, inline, which waits for its launch, on
/// `Desk`'s token, reserved; `Ring`, inline, timed ten seconds on; and
/// `Look`, which reads external state and is never enabled, and tells each
/// time it is asked, which a run's round does.
fn bell_desk(clock: Clock) -> (Net, mpsc::Receiver<()>) {
    let mut b = NetBuilder::new();
    b.clock(clock);
    let desk = b.place::<u32>("Desk");
    b.seed(desk, [1]);
    let hold = b
        .transition(
            "Hold",
            (TakeArc::new(desk).named("desk"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .waits_for_launch()
        .id();
    let bell = b.place::<u32>("Bell");
    b.seed(bell, [1]);
    b.transition(
        "Ring",
        (TakeArc::new(bell).named("bell"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline()
    .timing(Timing::after(secs(10)));
    let (asked, looked) = mpsc::channel::<()>();
    let asked = Mutex::new(asked);
    let lamp = b.place::<u32>("Lamp");
    b.seed(lamp, [1]);
    b.transition(
        "Look",
        (TakeArc::new(lamp).named("lamp"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline()
    .guard(Guard::function("dark", ("lamp",), move |_: &u32| {
        let _ = asked.lock().unwrap().send(());
        false
    }))
    .reads_external_state(ExternalState::new());
    let mut net = b.build().unwrap();
    assert!(net.fire(hold).unwrap().unwrap().is_reserved());
    (net, looked)
}

/// A launch carries what the net waits for on the clock beside the
/// reservation, where `waiting` tells the reservation first; with something
/// that can launch, nothing is said.
#[test]
fn waiting_for_the_clock_is_told_beside_a_reservation() {
    let (mut net, _) = bell_desk(Clock::simulated(nine()));
    let words = due(&format!("transition \"Ring\" is due to fire at {}", at(10)));
    let hold = net.transition_named("Hold").unwrap();
    let waiting = net.waiting();
    assert!(matches!(&waiting, Some(Waiting::Launch(launch)) if launch.transition == hold));
    assert_eq!(on_the_clock(&waiting), Some(words.clone()));
    net.cancel(hold).unwrap();
    assert_eq!(net.waiting(), None, "Hold can launch");
    net.switch_off(hold).unwrap();
    assert_eq!(said(&net.waiting()), Some(words));
}

/// A run beside a reservation, which it does not launch, with `Ring` due
/// later: on a clock that stands still it ends at once, saying it waits for
/// a launch and the clock beside it, or, given `until`, moves the clock to
/// `Ring`'s instant, fires it and ends at `until` saying it waits for the
/// launch alone; on one that moves it sleeps, as the launch's clock says,
/// fires `Ring` at its instant, and then ends, saying it waits for a
/// launch, the reservation still reserved.
#[test]
fn a_run_beside_a_reservation_sleeps_for_what_is_due_later() {
    for mode in MODES {
        let (mut net, _) = bell_desk(Clock::simulated(nine()));
        let summary = drivers::run(&mut net, mode, Limits::default()).unwrap();
        assert_eq!(
            (summary.quiesced, summary.counts.launched),
            (false, 0),
            "{mode:?}: a clock that stands still"
        );
        assert!(
            matches!(&summary.waiting, Some(Waiting::Launch(launch))
                if launch.clock.as_ref().is_some_and(|clock| clock.at == nine() + secs(10))),
            "{mode:?}: {summary:?}"
        );
        let (mut net, _) = bell_desk(Clock::simulated(nine()));
        let until = Limits {
            until: Some(nine() + secs(20)),
            ..Limits::default()
        };
        let summary = drivers::run(&mut net, mode, until).unwrap();
        assert_eq!(
            (summary.counts.launched, net.now()),
            (1, nine() + secs(20)),
            "{mode:?}: given until, on a clock that stands still, Ring on the way"
        );
        assert!(
            matches!(&summary.waiting, Some(Waiting::Launch(launch)) if launch.clock.is_none()),
            "{mode:?}: {summary:?}"
        );

        let hand = ManualTime::new(nine());
        let moving = Clock::simulated(nine()).rate(1.0).source(hand.clone());
        let (mut net, looked) = bell_desk(moving);
        net.record_events(true);
        // What the reservation asked, before the run.
        while looked.try_recv().is_ok() {}
        let running = std::thread::spawn(move || {
            let summary = drivers::run(&mut net, mode, Limits::default());
            (summary, net)
        });
        looked.recv_timeout(PATIENCE).expect("the run looks");
        hand.move_on(secs(10));
        let (summary, mut net) = within_patience("the run", move || running.join()).unwrap();
        let summary = summary.unwrap();
        assert_eq!(
            (summary.quiesced, summary.counts.launched),
            (false, 1),
            "{mode:?}: a clock that moves"
        );
        assert!(
            matches!(&summary.waiting, Some(Waiting::Launch(launch)) if launch.clock.is_none()),
            "{mode:?}: {summary:?}"
        );
        let launched: Vec<SystemTime> = net
            .drain_events()
            .filter_map(|event| match event {
                Event::Launched { launched_at, .. } => Some(launched_at),
                _ => None,
            })
            .collect();
        assert_eq!(
            launched,
            [nine() + secs(10)],
            "{mode:?}: Ring, at its instant"
        );
        assert_eq!(net.in_flight_summary().reserved, 1, "{mode:?}");
        assert_eq!(
            on_the_clock(&net.waiting()),
            None,
            "{mode:?}: nothing due later"
        );
    }
}

// ----- one thing named: the first due, and of equals the one the run comes to first ------

/// The transitions of a net [`placed`] `place`, with their names: of the
/// net run, and of the net inside where there is one.
type Names = [Vec<(TransitionId, String)>; 2];

/// The [`Names`] of a net [`placed`] `place`.
fn names(net: &mut Net, place: Where) -> Names {
    let of = |net: &Net| -> Vec<(TransitionId, String)> {
        net.transitions()
            .map(|(id, info)| (id, info.name.to_owned()))
            .collect()
    };
    let own = of(net);
    let inner = if place == Where::Own {
        Vec::new()
    } else {
        inside(net, place, |inner| of(inner))
    };
    [own, inner]
}

/// What a run on a clock that stands still, given `until` at `seconds` on,
/// does, in order, in short words ([`acts`]), of a net [`placed`] `place`.
fn done_at(net: &mut Net, place: Where, mode: Mode, seconds: u64) -> Vec<String> {
    let names = names(net, place);
    net.record_events(true);
    net.drain_events().for_each(drop);
    let limits = Limits {
        until: Some(nine() + secs(seconds)),
        ..Limits::default()
    };
    let _ = drivers::run(net, mode, limits);
    net.drain_events()
        .filter_map(|event| acts(&names, &event, 0))
        .collect()
}

/// A launch, a try's launch and a deadline's failure, in short words, each
/// naming its transition from `names` at `depth`, the nets around it
/// counted.
fn acts(names: &Names, event: &Event, depth: usize) -> Option<String> {
    let name = |transition: &TransitionId| {
        names[depth.min(1)]
            .iter()
            .find(|(id, _)| id == transition)
            .map(|(_, name)| name.clone())
            .unwrap_or_default()
    };
    match event {
        Event::Nested { event, .. } | Event::Subnet { event, .. } => acts(names, event, depth + 1),
        Event::Launched { transition, .. } => Some(format!("launched {}", name(transition))),
        Event::TryLaunched { transition, .. } => Some(format!("try launched {}", name(transition))),
        Event::Failed {
            transition, kind, ..
        } if *kind == FailureKind::DeadlinePassed => Some(format!("failed {}", name(transition))),
        _ => None,
    }
}

/// `Ping` and `Charge`'s next try are due ten seconds on, in one net: the
/// try is named, since the round launches it before its choice fires
/// `Ping`, and a run there does so.
#[test]
fn a_try_due_with_a_timed_transition_is_named_since_the_round_launches_it_first() {
    for mode in MODES {
        let mut net = placed(
            Where::Own,
            Clock::simulated(nine()),
            |b| {
                ping(b, "Ping", 10);
                till(b, 10, None);
            },
            |_| {},
        );
        fire_charge(&mut net, Where::Own, false);
        assert_eq!(
            said(&net.waiting()),
            Some(due(&format!(
                "the next try of firing 1 of transition \"Charge\" is due at {}",
                at(10)
            ))),
            "{mode:?}"
        );
        let done = done_at(&mut net, Where::Own, mode, 10);
        assert_eq!(done, ["try launched Charge", "launched Ping"], "{mode:?}");
    }
}

/// A try due in a net inside, at the same instant as a timed transition of
/// the net around: the round launches the tries due anywhere in the tree
/// before its choice fires anything.
#[test]
fn a_try_due_inside_with_a_timed_transition_around_is_named_and_where() {
    for place in [Where::Subnet, Where::Token, Where::Passive] {
        for mode in MODES {
            let mut net = placed(
                place,
                Clock::simulated(nine()),
                |b| till(b, 10, None),
                |b| {
                    ping(b, "Ping", 10);
                },
            );
            fire_charge(&mut net, place, false);
            assert_eq!(
                said(&net.waiting()),
                Some(due(&format!(
                    "the next try of firing 1 of transition \"Charge\" is due at {}{}",
                    at(10),
                    place.words()
                ))),
                "{place:?}, {mode:?}"
            );
            let done = done_at(&mut net, place, mode, 10);
            assert_eq!(
                done,
                ["try launched Charge", "launched Ping"],
                "{place:?}, {mode:?}"
            );
        }
    }
}

/// A firing's deadline and its next try due at the same instant: the
/// deadline is named, since the round fails the firing first, and no try
/// is launched.
#[test]
fn a_deadline_due_with_its_firings_next_try_is_named_since_the_round_fails_it_first() {
    for mode in MODES {
        let mut net = placed(
            Where::Own,
            Clock::simulated(nine()),
            |b| till(b, 10, Some(10)),
            |_| {},
        );
        fire_charge(&mut net, Where::Own, false);
        assert_eq!(
            said(&net.waiting()),
            Some(due(&format!(
                "firing 1 of transition \"Charge\" reaches its net_time_deadline at {}",
                at(10)
            ))),
            "{mode:?}"
        );
        let done = done_at(&mut net, Where::Own, mode, 10);
        assert_eq!(done, ["failed Charge"], "{mode:?}: and no try launched");
    }
}

/// What declares a net's nodes on its builder.
type Declares = fn(&mut NetBuilder);

/// Of a net's own timed transitions due at one instant, the one its choice
/// takes is named: the first declared, by default; the last declared,
/// where its tie-break says so; one of higher priority before it.
#[test]
fn of_timed_transitions_due_together_the_one_the_choice_takes_is_named() {
    let cases: [(&str, Declares); 3] = [
        ("Pong", |b| {
            ping(b, "Pong", 10);
            ping(b, "Ping", 10);
        }),
        ("Ping", |b| {
            b.tie_break(TieBreak::LastDeclared);
            ping(b, "Pong", 10);
            ping(b, "Ping", 10);
        }),
        ("Ping", |b| {
            ping(b, "Pong", 10);
            ping(b, "Ping", 10).priority(2.0);
        }),
    ];
    for (first, declare) in cases {
        for mode in MODES {
            let mut net = placed(Where::Own, Clock::simulated(nine()), declare, |_| {});
            assert_eq!(
                said(&net.waiting()),
                Some(due(&format!(
                    "transition \"{first}\" is due to fire at {}",
                    at(10)
                ))),
                "{first}, {mode:?}"
            );
            let done = done_at(&mut net, Where::Own, mode, 10);
            assert_eq!(
                done.first().map(String::as_str),
                Some(format!("launched {first}").as_str()),
                "{first}, {mode:?}: {done:?}"
            );
        }
    }
}

/// A timed transition of a net inside and one of the net around due at the
/// same instant: the one in the net a step comes to first is named. A
/// subnet place's net, by default stepped before the net around it, comes
/// first; one in an outer-first place, or a take-turns place whose ring
/// has not turned, after it.
#[test]
fn of_timed_transitions_due_together_in_two_nets_the_one_a_step_comes_to_first_is_named() {
    let inner = format!(
        "transition \"Ping\" is due to fire at {} (in the net of the subnet place \"Desk\")",
        at(10)
    );
    let outer = format!("transition \"Pong\" is due to fire at {}", at(10));
    let cases = [
        (None, &inner, "Ping"),
        (Some(Stepping::InnerFirst), &inner, "Ping"),
        (Some(Stepping::TakeTurns), &outer, "Pong"),
        (Some(Stepping::OuterFirst), &outer, "Pong"),
    ];
    for (stepping, words, first) in cases {
        for mode in MODES {
            let case = format!("{stepping:?}, {mode:?}");
            let mut b = NetBuilder::new();
            b.clock(Clock::simulated(nine()));
            let mut desk = NetBuilder::new();
            ping(&mut desk, "Ping", 10);
            let desk = b.subnet_place("Desk", desk.build().unwrap());
            if let Some(stepping) = stepping {
                b.stepping(desk, stepping);
            }
            ping(&mut b, "Pong", 10);
            let mut net = b.build().unwrap();
            assert_eq!(said(&net.waiting()), Some(due(words)), "{case}");
            let done = done_at(&mut net, Where::Subnet, mode, 10);
            assert_eq!(
                done.first().map(String::as_str),
                Some(format!("launched {first}").as_str()),
                "{case}: {done:?}"
            );
        }
    }
}

/// What is due sooner in a net inside is named before what the net around
/// has due later.
#[test]
fn what_is_due_sooner_inside_is_named_before_what_is_due_later_around() {
    let net = placed(
        Where::Subnet,
        Clock::simulated(nine()),
        |b| {
            ping(b, "Ping", 5);
        },
        |b| {
            ping(b, "Pong", 10);
        },
    );
    assert_eq!(
        said(&net.waiting()),
        Some(due(&format!(
            "transition \"Ping\" is due to fire at {}{}",
            at(5),
            Where::Subnet.words()
        )))
    );
}

/// A recheck makes no net wait for the clock on its own: one that comes
/// sooner than what is due is named, since a run wakes for it first, and
/// one due at the same instant as a timed transition is not, the timed
/// transition being what the run wakes to fire.
#[test]
fn a_recheck_is_named_only_where_it_comes_sooner() {
    for (recheck, slow, words) in [
        (
            5,
            20,
            format!("transition \"Look\" is due to be asked again at {}", at(5)),
        ),
        (
            10,
            10,
            format!("transition \"Slow\" is due to fire at {}", at(10)),
        ),
        (
            20,
            10,
            format!("transition \"Slow\" is due to fire at {}", at(10)),
        ),
    ] {
        let mut net = placed(
            Where::Own,
            Clock::simulated(nine()),
            |b| looking(b, recheck, slow),
            |_| {},
        );
        let summary = drivers::run(&mut net, Mode::Sequential, Limits::default()).unwrap();
        assert_eq!(
            said(&summary.waiting),
            Some(due(&words)),
            "{recheck}, {slow}"
        );
        assert_eq!(net.next_due(), Some(nine() + secs(recheck.min(slow))));
    }
}

/// A run given `until` on a clock that stands still that cannot advance
/// past something due in a net no step enters ends there, naming what the
/// advance refused names, due since then.
#[test]
fn what_holds_a_run_given_until_is_named() {
    for mode in MODES {
        let mut net = placed(
            Where::Passive,
            Clock::simulated(nine()),
            |b| {
                ping(b, "Ping", 4);
            },
            |_| {},
        );
        let limits = Limits {
            until: Some(nine() + secs(10)),
            ..Limits::default()
        };
        let summary = drivers::run(&mut net, mode, limits).unwrap();
        assert_eq!(net.now(), nine() + secs(4), "{mode:?}");
        assert_eq!(
            said(&summary.waiting),
            Some(due(&format!(
                "transition \"Ping\" has been due to fire since {}{}",
                at(4),
                Where::Passive.words()
            ))),
            "{mode:?}"
        );
        let refused = net.advance().unwrap_err().to_string();
        assert!(
            refused.contains("transition \"Ping\" in net ") && refused.contains(&at(4)),
            "{mode:?}: {refused}"
        );
    }
}
