//! A run given an instant to run until ends there saying what it waits for,
//! as one answer on a clock that stands still and on one that moves
//! (`time.md` 20, 21; `firing.md` 4). On a clock that stands still it goes
//! round by round until a round changes nothing; on one that moves, its
//! round at the instant is its last, and it then asks whether a round more
//! would launch something: counting priority and the order things came
//! due, a hold the next step of the net around ends (`nets-inside-nets.md`
//! 21), a try due now in the nets it fires in and in those of passive
//! places, and a timed transition due. Where one would, it ends as a limit
//! ends it; where none would, it says what it waits for, naming what came
//! due by its instant that it could not bring about, the instant at or
//! before the clock's reading; and what a guard, a priority or a timing
//! fails with there is the run's.
//!
//! Each run starts at nine and goes until nine: on a clock that moves its
//! source stands still, so its first round is its last. No test sleeps or
//! polls: a transition function that must still run as the run's round
//! ends waits at a gate, which the round opens once nothing lands before
//! the run's last landing ([`Hook`]).

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, DriverError, Limits, Mode, RunSummary};
use petritype::{
    Clock, DueKind, Event, ExternalState, Guard, Lent, ManualTime, Net, NetBuilder, PassOn,
    PlaceRef, Priority, ReadArc, SelectionFault, Stepping, TakeArc, Timing, TransitionId, Waiting,
};

mod support;
use support::gate::Gate;

const MODES: [Mode; 2] = [Mode::Sequential, Mode::Concurrent];
const CLOCKS: [bool; 2] = [false, true];

/// 2026-12-12T09:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_797_066_000)
}

/// A clock at nine: one that stands still, or one that moves with a source
/// of real time that stands still too.
fn clock_of(moving: bool) -> Clock {
    if moving {
        Clock::simulated(nine())
            .rate(1.0)
            .source(ManualTime::new(nine()))
    } else {
        Clock::simulated(nine())
    }
}

/// A builder whose places are open to the test.
fn open() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    b
}

/// Where the net the test acts on is: the net run, the subnet of its place
/// `Till`, or the net of the one token of its passive place `Tills`.
#[derive(Debug, Clone, Copy)]
enum Where {
    Own,
    Subnet,
    Passive,
}

const WHERE: [Where; 3] = [Where::Own, Where::Subnet, Where::Passive];

/// The net a run goes through, on a clock at nine: `inner` itself, or a net
/// holding it where `at` says.
fn placed(mut inner: NetBuilder, at: Where, moving: bool) -> Net {
    if let Where::Own = at {
        inner.clock(clock_of(moving));
        return inner.build().unwrap();
    }
    let mut b = open();
    b.clock(clock_of(moving));
    if let Where::Subnet = at {
        b.subnet_place("Till", inner.build().unwrap());
    } else {
        let tills = b.place_nested::<Net>("Tills");
        b.seed(tills, [inner.build().unwrap()]);
        b.stepping(tills, Stepping::Passive);
    }
    b.build().unwrap()
}

/// `act` on the net `at` names, inside `net`.
fn inside<R>(net: &mut Net, at: Where, act: impl FnOnce(&mut Net) -> R) -> R {
    match at {
        Where::Own => act(net),
        Where::Subnet => {
            let till = net.place_named("Till").expect("a subnet place");
            net.subnet_scope(till, act).expect("the subnet")
        }
        Where::Passive => {
            let tills = net.place_named("Tills").expect("a passive place");
            let (token, _) = net.tokens(tills).next().expect("a net there");
            net.nested_scope(tills, token, |nets| act(&mut *nets[0].1))
                .expect("its net")
        }
    }
}

/// How many tokens the place `name` of the net `at` names holds.
fn count(net: &mut Net, at: Where, name: &str) -> usize {
    inside(net, at, |inner| {
        let place = inner.place_named(name).expect("a place of that name");
        inner.count(place)
    })
}

/// A run of `net` in `mode` until nine.
fn at_nine(net: &mut Net, mode: Mode) -> Result<RunSummary, DriverError> {
    let until = Limits {
        until: Some(nine()),
        ..Limits::default()
    };
    drivers::run(net, mode, until)
}

/// Whether the run quiesced, and the kind of what it waits for.
fn ended(summary: &RunSummary) -> (bool, Option<&'static str>) {
    let kind = summary.waiting.as_ref().map(|waiting| match waiting {
        Waiting::Launch(_) => "launch",
        Waiting::Clock(_) => "clock",
        Waiting::Switch(_) => "switch",
        Waiting::FreeToken(_) => "free token",
        Waiting::Held(_) => "held",
        _ => "another kind",
    });
    (summary.quiesced, kind)
}

/// What a run that waits for a launch names: the transition, the firing's
/// number, and the clock beside it.
fn launch_of(summary: &RunSummary) -> (String, u64, Option<petritype::ClockWaiting>) {
    let Some(Waiting::Launch(waiting)) = &summary.waiting else {
        panic!("waits for a launch, not {:?}", summary.waiting);
    };
    (
        waiting.name.clone(),
        waiting.firing.get(),
        waiting.clock.clone(),
    )
}

/// `Orders`, holding one order, and `Check`, of priority 2, inline, which
/// waits for its launch and reads it: once reserved, nothing that takes the
/// order can launch until `Check` is launched from outside.
fn checked(b: &mut NetBuilder) -> (PlaceRef<u32>, TransitionId) {
    let orders = b.place::<u32>("Orders");
    b.seed(orders, [7]);
    let check = b
        .transition(
            "Check",
            (ReadArc::new(orders).named("order"),),
            (),
            |_: &u32| {},
        )
        .inline()
        .waits_for_launch()
        .priority(2.0)
        .id();
    (orders, check)
}

/// `Charge`, of priority 1, inline, which takes the order into `Paid`.
fn charged(b: &mut NetBuilder, orders: PlaceRef<u32>) {
    let paid = b.place::<u32>("Paid");
    b.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (paid.named("paid").passing_on("order"),),
        |order: Lent<u32>| (order.pass_on(),),
    )
    .inline()
    .priority(1.0);
}

/// `Note`, inline, which takes a note from `Notes`, seeded with `notes`,
/// into `Noted`; `Notes` handed back.
fn noting(b: &mut NetBuilder, notes: &[u32]) -> PlaceRef<u32> {
    let from = b.place::<u32>("Notes");
    let to = b.place::<u32>("Noted");
    b.seed(from, notes.iter().copied());
    b.transition(
        "Note",
        (TakeArc::new(from).named("note"),),
        (to.named("noted").passing_on("note"),),
        |note: Lent<u32>| (note.pass_on(),),
    )
    .inline();
    from
}

/// `Ring`, inline and due at once, which takes a bell from `bells` into
/// `Rung`: due at nine.
fn ringing(b: &mut NetBuilder, bells: PlaceRef<u32>) {
    let rung = b.place::<u32>("Rung");
    b.transition(
        "Ring",
        (TakeArc::new(bells).named("bell"),),
        (rung.named("rung").passing_on("bell"),),
        |bell: Lent<u32>| (bell.pass_on(),),
    )
    .inline()
    .timing(Timing::after(Duration::ZERO));
}

/// `Kick`, inline, which takes the one token of `Start` and does nothing
/// else, in the net of the one token of the inner-first place `Kicker` of
/// the net run, so that a round takes its turn before any other; and an
/// observer of the net run that opens a gate as `Kick` lands, in the round
/// that launches it. Seeded with no token: [`arm`](Kick::arm) puts it in.
struct Kick {
    kicker: PlaceRef<Net>,
    start: PlaceRef<u32>,
}

impl Kick {
    fn declare(b: &mut NetBuilder) -> Kick {
        let mut kicker = open();
        let start = kicker.place::<u32>("Start");
        kicker
            .transition(
                "Kick",
                (TakeArc::new(start).named("start"),),
                (),
                |_: Lent<u32>| {},
            )
            .inline();
        let place = b.place_nested::<Net>("Kicker");
        b.seed(place, [kicker.build().unwrap()]);
        Kick {
            kicker: place,
            start,
        }
    }

    /// Puts in the token that lets `Kick` launch, and opens `gate` as it
    /// lands.
    fn arm(&self, net: &mut Net, gate: &Gate) {
        let gate = gate.clone();
        net.observe(move |event, _, at| {
            if let Event::Landed { transition, .. } = event
                && at.transition_named("Kick") == Some(*transition)
            {
                gate.open();
            }
        });
        let (token, _) = net.tokens(self.kicker.id()).next().expect("a kicker");
        let start = self.start;
        net.nested_scope(self.kicker.id(), token, |nets| nets[0].1.put(start, 1))
            .expect("the kicker's net");
    }
}

/// What opens a gate in a run's round at nine once nothing lands before
/// the run's last landing. In a concurrent run, `Kick` landing in the
/// round's land phase: what else has come home was collected before it,
/// and the tries the round launches after that are those due then. In a
/// sequential run, which waits for what its fire launched and so lands what
/// has returned anywhere in its tree, the guard of `Look`, of the net run,
/// which reads external state, so that the round asks it, as it chooses,
/// and says no, so that the round fires nothing and waits for nothing.
enum Hook {
    Kick(Kick),
    Look(Arc<AtomicBool>),
}

impl Hook {
    fn declare(b: &mut NetBuilder, mode: Mode, gate: &Gate) -> Hook {
        if mode != Mode::Sequential {
            return Hook::Kick(Kick::declare(b));
        }
        let armed = Arc::new(AtomicBool::new(false));
        let lamp = b.place::<u32>("Lamp");
        b.seed(lamp, [1]);
        let (asked, gate) = (Arc::clone(&armed), gate.clone());
        b.transition(
            "Look",
            (TakeArc::new(lamp).named("lamp"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .reads_external_state(ExternalState::new().what("the test's gate"))
        .guard(Guard::function("looked", ("lamp",), move |_: &u32| {
            if asked.load(Ordering::SeqCst) {
                gate.open();
            }
            false
        }));
        Hook::Look(armed)
    }

    /// Lets the round open `gate`.
    fn arm(&self, net: &mut Net, gate: &Gate) {
        match self {
            Hook::Kick(kick) => kick.arm(net, gate),
            Hook::Look(armed) => armed.store(true, Ordering::SeqCst),
        }
    }
}

// ----- 1: outranked by a transition that waits for a free token --------------------

/// `Charge`, of priority 1, waits for the order `Check`, reserved, reads,
/// and outranks `Note`, which could launch: nothing can, on either clock,
/// and the run waits for `Check`'s launch, with nothing on the clock.
#[test]
fn a_transition_outranked_by_one_that_waits_for_a_free_token_launches_nothing_at_the_instant() {
    for mode in MODES {
        for moving in CLOCKS {
            for at in WHERE {
                let case = format!("{mode:?}, moving {moving}, {at:?}");
                let mut inner = open();
                let (orders, check) = checked(&mut inner);
                charged(&mut inner, orders);
                noting(&mut inner, &[1]);
                let mut net = placed(inner, at, moving);
                let reserved = inside(&mut net, at, |inner| inner.fire(check))
                    .unwrap()
                    .expect("named");
                assert!(reserved.is_reserved(), "{case}");

                let summary = at_nine(&mut net, mode).expect(&case);
                assert_eq!(ended(&summary), (false, Some("launch")), "{case}");
                assert_eq!(launch_of(&summary), ("Check".to_owned(), 1, None), "{case}");
                assert_eq!(count(&mut net, at, "Noted"), 0, "{case}");
                assert_eq!(count(&mut net, at, "Paid"), 0, "{case}");
            }
        }
    }
}

// ----- 2: a net held by a firing reserved that reads its token -----------------------

/// `Look`, reserved, reads the token that carries the box, whose `Note`
/// could launch: the run fires nothing in the box, and waits for `Look`'s
/// launch.
#[test]
fn a_net_a_reserved_firing_reads_launches_nothing_at_the_instant() {
    for mode in MODES {
        for moving in CLOCKS {
            let case = format!("{mode:?}, moving {moving}");
            let mut inside_box = open();
            noting(&mut inside_box, &[1]);
            let mut b = open();
            b.clock(clock_of(moving));
            let boxes = b.place_nested::<Net>("Boxes");
            b.seed(boxes, [inside_box.build().unwrap()]);
            let look = b
                .transition(
                    "Look",
                    (ReadArc::new(boxes).named("box"),),
                    (),
                    |_: &Net| {},
                )
                .inline()
                .waits_for_launch()
                .id();
            let mut net = b.build().unwrap();
            assert!(net.fire(look).unwrap().expect("named").is_reserved());

            let summary = at_nine(&mut net, mode).expect(&case);
            assert_eq!(ended(&summary), (false, Some("launch")), "{case}");
            assert_eq!(launch_of(&summary).0, "Look", "{case}");
            let (token, _) = net.tokens(boxes.id()).next().unwrap();
            let nets = net.nested(boxes.id(), token).unwrap();
            let noted = nets[0].1.place_named("Noted").unwrap();
            assert_eq!(nets[0].1.count(noted), 0, "{case}");
        }
    }
}

// ----- 3: a net held by a waiting transition, a hold the next step ends ---------------

/// `Ship` takes a box and the order. The box's `Work`, on a thread, waits
/// at `gate`; once it is in flight `Ship` waits for the box and for the
/// order `Check`, reserved, reads, and holds the box still. Its `Note` is
/// enabled once held.
struct HeldBox {
    net: Net,
    boxes: PlaceRef<Net>,
    kick: Kick,
    check: TransitionId,
    work: TransitionId,
    notes: PlaceRef<u32>,
    gate: Gate,
}

fn held_box(stepping: Stepping, moving: bool) -> HeldBox {
    let gate = Gate::new();
    let held = gate.clone();
    let mut inside_box = open();
    let jobs = inside_box.place::<u32>("Jobs");
    let worked = inside_box.place::<u32>("Worked");
    inside_box.seed(jobs, [1]);
    let work = inside_box
        .transition(
            "Work",
            (TakeArc::new(jobs).named("job"),),
            (worked.named("worked").passing_on("job"),),
            move |job: Lent<u32>| {
                held.pass();
                (job.pass_on(),)
            },
        )
        .real_time_limit(Duration::from_secs(600))
        .id();
    let notes = noting(&mut inside_box, &[]);
    let mut b = open();
    b.clock(clock_of(moving));
    let (orders, check) = checked(&mut b);
    let boxes = b.place_nested::<Net>("Boxes");
    b.seed(boxes, [inside_box.build().unwrap()]);
    b.stepping(boxes, stepping);
    let shipped = b.place::<u32>("Shipped");
    b.transition(
        "Ship",
        (
            TakeArc::new(boxes).named("box"),
            TakeArc::new(orders).named("order"),
        ),
        (shipped.named("shipped").passing_on("order"),),
        |_: Lent<Net>, order: Lent<u32>| (order.pass_on(),),
    )
    .inline();
    let kick = Kick::declare(&mut b);
    HeldBox {
        net: b.build().unwrap(),
        boxes,
        kick,
        check,
        work,
        notes,
        gate,
    }
}

impl HeldBox {
    /// `act` on the box.
    fn in_box<R>(&mut self, act: impl FnOnce(&mut Net) -> R) -> R {
        let (token, _) = self.net.tokens(self.boxes.id()).next().expect("a box");
        self.net
            .nested_scope(self.boxes.id(), token, |nets| act(&mut *nets[0].1))
            .expect("the box")
    }

    fn count_in_box(&mut self, name: &str) -> usize {
        self.in_box(|inner| {
            let place = inner.place_named(name).unwrap();
            inner.count(place)
        })
    }
}

/// `Work` lands only after the run's round has chosen, as `Kick` lands.
/// `Ship` then waits only for the reservation, so the next step of the net
/// around ends its hold on the box, whose `Note` then launches: on a clock
/// that stands still the run goes on and fires it, and waits for `Check`'s
/// launch; on one that moves it ends as a limit ends it, the next call to
/// fire `Note`, and never says it is at rest.
#[test]
fn a_hold_the_next_step_of_the_net_around_ends_counts_as_a_launch_to_come() {
    for mode in MODES {
        for moving in CLOCKS {
            for stepping in [
                Stepping::InnerFirst,
                Stepping::TakeTurns,
                Stepping::OuterFirst,
            ] {
                let case = format!("{mode:?}, moving {moving}, {stepping:?}");
                let mut held = held_box(stepping, moving);
                assert!(held.net.fire(held.check).unwrap().unwrap().is_reserved());
                let work = held.work;
                let working = held.in_box(|inner| inner.fire(work)).unwrap().unwrap();
                assert!(!working.is_reserved(), "{case}");
                assert_eq!(
                    held.net.fire(None).unwrap(),
                    None,
                    "{case}: the choice holds the box"
                );
                let notes = held.notes;
                held.in_box(|inner| inner.put(notes, 1));
                held.kick.arm(&mut held.net, &held.gate);

                let summary = at_nine(&mut held.net, mode).expect(&case);
                assert_eq!(held.count_in_box("Worked"), 1, "{case}");
                if moving {
                    assert_eq!(ended(&summary), (false, None), "{case}");
                    assert_eq!(held.count_in_box("Noted"), 0, "{case}");
                } else {
                    assert_eq!(ended(&summary), (false, Some("launch")), "{case}");
                    assert_eq!(launch_of(&summary).0, "Check", "{case}");
                    assert_eq!(held.count_in_box("Noted"), 1, "{case}");
                }
            }
        }
    }
}

// ----- 4: a try due now -----------------------------------------------------------------

/// What a declined call fails with.
#[derive(Debug)]
struct Declined;

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("declined")
    }
}

impl std::error::Error for Declined {}

/// `Charge`, of two tries, the next due at once, which takes the order
/// from `Orders` into `Paid`, inline where `inline` says and else on a
/// thread: its first call passes `gate` and declines, its second charges.
fn declining(b: &mut NetBuilder, gate: Gate, inline: bool) -> TransitionId {
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    b.seed(orders, [7]);
    let called = AtomicBool::new(false);
    let mut charge = b.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (paid.named("paid").passing_on("order"),),
        move |order: Lent<u32>| -> Result<(PassOn<u32>,), Declined> {
            if called.swap(true, Ordering::SeqCst) {
                Ok((order.pass_on(),))
            } else {
                gate.pass();
                Err(Declined)
            }
        },
    );
    charge
        .tries(2)
        .wait_between_tries(Timing::after(Duration::ZERO))
        .real_time_limit(Duration::from_secs(600));
    if inline {
        charge.inline();
    }
    charge.id()
}

/// `Charge`, in a subnet and inline, declines its first try, its next due
/// at once. A sequential round tries it again as it lands, on either clock,
/// and a concurrent run on a clock that stands still goes on and launches
/// it: the try lands, and the run is at rest. A concurrent run on a clock
/// that moves is left out: the Python library's round lands the firing
/// after the tries it launches and ends as a limit ends it, the try due,
/// where this library's launches the tries due once its land phase is over
/// and the try lands within the round.
#[test]
fn a_try_due_at_once_after_an_inline_landing_lands_before_the_run_ends() {
    for mode in MODES {
        for moving in CLOCKS {
            if moving && mode != Mode::Sequential {
                continue;
            }
            let case = format!("{mode:?}, moving {moving}");
            let mut inner = open();
            declining(&mut inner, Gate::opened(), true);
            let mut net = placed(inner, Where::Subnet, moving);

            let summary = at_nine(&mut net, mode).expect(&case);
            assert_eq!(ended(&summary), (true, None), "{case}");
            assert_eq!(count(&mut net, Where::Subnet, "Paid"), 1, "{case}");
        }
    }
}

/// `Charge`, in a passive place's net and on a thread, declines its first
/// try as the run lands it at its end ([`Hook`]), its next try due at
/// once. On a clock that stands still the run launches that try
/// and it lands; on one that moves the run ends naming the try, due by its
/// instant, though a round more would launch it.
#[test]
fn a_try_due_at_once_in_a_passive_net_counts_as_a_launch_to_come() {
    for mode in MODES {
        for moving in CLOCKS {
            let case = format!("{mode:?}, moving {moving}");
            let gate = Gate::new();
            let mut inner = open();
            let charge = declining(&mut inner, gate.clone(), false);
            let mut b = open();
            b.clock(clock_of(moving));
            let tills = b.place_nested::<Net>("Tills");
            b.seed(tills, [inner.build().unwrap()]);
            b.stepping(tills, Stepping::Passive);
            let hook = Hook::declare(&mut b, mode, &gate);
            let mut net = b.build().unwrap();
            let charging = inside(&mut net, Where::Passive, |inner| inner.fire(charge))
                .unwrap()
                .expect("named");
            assert!(!charging.is_reserved(), "{case}");
            hook.arm(&mut net, &gate);

            let summary = at_nine(&mut net, mode).expect(&case);
            if moving {
                assert_eq!(ended(&summary), (false, Some("clock")), "{case}");
                assert_eq!(count(&mut net, Where::Passive, "Paid"), 0, "{case}");
                let between = inside(&mut net, Where::Passive, |inner| {
                    inner.in_flight_summary().between_tries
                });
                assert_eq!(between, 1, "{case}");
            } else {
                assert_eq!(ended(&summary), (true, None), "{case}");
                assert_eq!(count(&mut net, Where::Passive, "Paid"), 1, "{case}");
            }
        }
    }
}

// ----- 5: a reservation to come ----------------------------------------------------------

/// `Check` waits for its launch, two at a time, with two orders. A
/// concurrent round reserves both, and the run waits for the first's
/// launch. A sequential round reserves one: on a clock that stands still
/// the run goes on and reserves the other; on one that moves it ends as a
/// limit ends it, the next call to reserve it.
#[test]
fn a_reservation_to_come_counts_as_a_launch_to_come() {
    for mode in MODES {
        for moving in CLOCKS {
            let case = format!("{mode:?}, moving {moving}");
            let mut b = open();
            b.clock(clock_of(moving));
            let orders = b.place::<u32>("Orders");
            b.seed(orders, [7, 8]);
            b.transition(
                "Check",
                (TakeArc::new(orders).named("order"),),
                (),
                |_: Lent<u32>| {},
            )
            .inline()
            .waits_for_launch()
            .auto_concurrency(2);
            let mut net = b.build().unwrap();

            let summary = at_nine(&mut net, mode).expect(&case);
            if moving && mode == Mode::Sequential {
                assert_eq!(ended(&summary), (false, None), "{case}");
                assert_eq!(net.firings_reserved().len(), 1, "{case}");
            } else {
                assert_eq!(ended(&summary), (false, Some("launch")), "{case}");
                assert_eq!(launch_of(&summary).1, 1, "{case}");
                assert_eq!(net.firings_reserved().len(), 2, "{case}");
            }
        }
    }
}

// ----- 6: a timed transition due at the instant -------------------------------------------

/// `Ring`, due at nine and alone, fires, and the run is at rest.
#[test]
fn a_timed_transition_due_at_the_instant_alone_fires_and_the_run_is_at_rest() {
    for mode in MODES {
        for moving in CLOCKS {
            let case = format!("{mode:?}, moving {moving}");
            let mut b = open();
            b.clock(clock_of(moving));
            let bells = b.place::<u32>("Bells");
            b.seed(bells, [1]);
            ringing(&mut b, bells);
            let mut net = b.build().unwrap();

            let summary = at_nine(&mut net, mode).expect(&case);
            assert_eq!(ended(&summary), (true, None), "{case}");
            assert_eq!(count(&mut net, Where::Own, "Rung"), 1, "{case}");
        }
    }
}

/// What a clock answer for `Ring`, due since nine, says.
const SINCE: &str =
    "waits for the clock: transition \"Ring\" has been due to fire since 2026-12-12T09:00:00.000Z";

/// `Ring` is due at nine and cannot launch: `Charge`, of priority 1, waits
/// for the order `Check`, reserved, reads, and outranks it; or `Ring`
/// itself takes that order. The run waits for `Check`'s launch, with
/// `Ring` beside it on the clock, due since nine, on either clock.
#[test]
fn a_timed_transition_due_at_the_instant_that_cannot_launch_is_named_beside_the_reservation() {
    for mode in MODES {
        for moving in CLOCKS {
            for outranked in [true, false] {
                let case = format!("{mode:?}, moving {moving}, outranked {outranked}");
                let mut b = open();
                b.clock(clock_of(moving));
                let (orders, check) = checked(&mut b);
                if outranked {
                    charged(&mut b, orders);
                    let bells = b.place::<u32>("Bells");
                    b.seed(bells, [1]);
                    ringing(&mut b, bells);
                } else {
                    ringing(&mut b, orders);
                }
                let mut net = b.build().unwrap();
                assert!(net.fire(check).unwrap().unwrap().is_reserved());

                let summary = at_nine(&mut net, mode).expect(&case);
                assert_eq!(ended(&summary), (false, Some("launch")), "{case}");
                let (name, firing, clock) = launch_of(&summary);
                assert_eq!((name.as_str(), firing), ("Check", 1), "{case}");
                let clock = clock.expect("the clock beside the reservation");
                assert_eq!(
                    (clock.what, clock.name.as_str(), clock.at, clock.path.len()),
                    (DueKind::Fire, "Ring", nine(), 0),
                    "{case}"
                );
                assert_eq!(clock.words, SINCE, "{case}");
                assert_eq!(count(&mut net, Where::Own, "Rung"), 0, "{case}");
            }
        }
    }
}

/// `Ring` is due at nine in a passive place's net, where the run fires
/// nothing: the run waits for the clock, `Ring` due since nine, on either
/// clock.
#[test]
fn a_timed_transition_due_at_the_instant_in_a_passive_net_is_named_as_the_clock() {
    for mode in MODES {
        for moving in CLOCKS {
            let case = format!("{mode:?}, moving {moving}");
            let mut inner = open();
            let bells = inner.place::<u32>("Bells");
            inner.seed(bells, [1]);
            ringing(&mut inner, bells);
            let mut net = placed(inner, Where::Passive, moving);

            let summary = at_nine(&mut net, mode).expect(&case);
            assert_eq!(ended(&summary), (false, Some("clock")), "{case}");
            let Some(Waiting::Clock(clock)) = &summary.waiting else {
                unreachable!("the clock");
            };
            assert_eq!(
                (clock.what, clock.name.as_str(), clock.at, clock.path.len()),
                (DueKind::Fire, "Ring", nine(), 1),
                "{case}"
            );
            assert_eq!(
                clock.words,
                format!("{SINCE} (in the net of token 0 of place \"Tills\")"),
                "{case}"
            );
            assert_eq!(count(&mut net, Where::Passive, "Rung"), 0, "{case}");
        }
    }
}

// ----- 7: what a function fails with at the instant ------------------------------------------

/// How `Judge`'s function fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Judged {
    /// Its guard panics.
    GuardPanics,
    /// Its priority panics.
    PriorityPanics,
    /// Its priority answers a number that is not finite.
    PriorityNotFinite,
    /// Its timing answers no instant.
    TimingFails,
    /// Its timing panics, which fails the timing.
    TimingPanics,
}

const JUDGED: [Judged; 5] = [
    Judged::GuardPanics,
    Judged::PriorityPanics,
    Judged::PriorityNotFinite,
    Judged::TimingFails,
    Judged::TimingPanics,
];

/// `Move`, inline, in the subnet `Till`, puts a token in `Moved` in the
/// run's round at nine, and `Judge`, inline, enabled by it, fails as
/// `judged` says.
fn judging(judged: Judged, moving: bool) -> Net {
    let mut inner = open();
    let from = inner.place::<u32>("In");
    let moved = inner.place::<u32>("Moved");
    let judged_into = inner.place::<u32>("Judged");
    inner.seed(from, [1]);
    inner
        .transition(
            "Move",
            (TakeArc::new(from).named("token"),),
            (moved.named("moved").passing_on("token"),),
            |token: Lent<u32>| (token.pass_on(),),
        )
        .inline();
    let mut judge = inner.transition(
        "Judge",
        (TakeArc::new(moved).named("moved"),),
        (judged_into.named("judged").passing_on("moved"),),
        |moved: Lent<u32>| (moved.pass_on(),),
    );
    judge.inline();
    match judged {
        Judged::GuardPanics => {
            judge.guard(Guard::function("judged", ("moved",), |_: &u32| -> bool {
                panic!("the guard cannot read it")
            }));
        }
        Judged::PriorityPanics => {
            judge.priority(Priority::function("ranked", ("moved",), |_: &u32| -> f64 {
                panic!("the priority cannot read it")
            }));
        }
        Judged::PriorityNotFinite => {
            judge.priority(Priority::function("ranked", ("moved",), |_: &u32| f64::NAN));
        }
        Judged::TimingFails => {
            judge.timing(Timing::function("timed", (), |_: SystemTime| None));
        }
        Judged::TimingPanics => {
            judge.timing(Timing::function(
                "timed",
                (),
                |_: SystemTime| -> Option<SystemTime> { panic!("the timing cannot read it") },
            ));
        }
    }
    let mut b = open();
    b.clock(clock_of(moving));
    b.subnet_place("Till", inner.build().unwrap());
    b.build().unwrap()
}

/// `Judge`'s guard, priority or timing fails once `Move` has enabled it
/// in the run's round at nine: the run fails with it, on either clock, as a
/// step of that net does, a panic of a guard or a priority going on to the
/// caller, and a priority that is not a finite number and a timing that
/// fails, by its answer or a panic, ending the run with the choice that
/// cannot be made, which names the net.
#[test]
fn what_a_function_fails_with_at_the_instant_is_the_run_s_on_either_clock() {
    for mode in MODES {
        for moving in CLOCKS {
            for judged in JUDGED {
                let case = format!("{mode:?}, moving {moving}, {judged:?}");
                let mut net = judging(judged, moving);
                let ran = catch_unwind(AssertUnwindSafe(|| at_nine(&mut net, mode)));
                match judged {
                    Judged::GuardPanics | Judged::PriorityPanics => {
                        let Err(panic) = ran else {
                            panic!("{case}: the run panics, not {ran:?}");
                        };
                        let words = panic
                            .downcast_ref::<&str>()
                            .map(|words| (*words).to_owned())
                            .or_else(|| panic.downcast_ref::<String>().cloned())
                            .unwrap_or_default();
                        assert!(words.contains("cannot read it"), "{case}: {words}");
                    }
                    Judged::PriorityNotFinite | Judged::TimingFails | Judged::TimingPanics => {
                        let Ok(Err(DriverError::SelectionFailed { error, .. })) = ran else {
                            panic!("{case}: the choice cannot be made, not {ran:?}");
                        };
                        let fault = if judged != Judged::PriorityNotFinite {
                            matches!(error.why, SelectionFault::TimingFailed { .. })
                        } else {
                            matches!(error.why, SelectionFault::NanPriority { .. })
                        };
                        assert!(fault, "{case}: {error}");
                        assert_eq!(error.path.len(), 1, "{case}: in the subnet");
                    }
                }
                assert_eq!(count(&mut net, Where::Subnet, "Moved"), 1, "{case}");
                assert_eq!(count(&mut net, Where::Subnet, "Judged"), 0, "{case}");
            }
        }
    }
}
