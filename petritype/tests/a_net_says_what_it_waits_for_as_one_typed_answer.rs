//! What a net waits for is one typed answer, `Waiting`, or none: a firing
//! reserved waits for its launch, with the clock beside it; the clock; a
//! firing between tries waits for its switch; a transition waits for a
//! free token, and what holds it; a net a firing holds still has
//! something enabled. A guard that says no and would say yes holds nothing
//! waiting. Each kind
//! carries its words and, as fields, every value they name, each net named
//! by its path from the net asked, the net of a token by its name among the
//! token's nets. Every kind is read here by its fields, in the net asked
//! and in the nets inside it: a subnet, a token that is a net, and the
//! second named net of a token. No test sleeps: clocks stand still, and
//! functions wait at gates.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    Clock, DueKind, ExternalState, Filter, Guard, HolderState, Lent, Nested, Net, NetBuilder,
    PathStep, PlaceId, ReadArc, ResetArc, Stepping, TakeArc, Timing, TokenId, TokenUse,
    TransitionBuilder, TransitionId, Waiting,
};

use crate::support;
use support::gate::Gate;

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

/// Where the net that waits is, from the net asked.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Shape {
    /// The net asked.
    Own,
    /// The subnet of `Desk`.
    Subnet,
    /// A token of `Tills` that is a net.
    Token,
    /// The net `cabin` of a token of `Depot`, the second of its nets.
    Named,
}

const SHAPES: [Shape; 4] = [Shape::Own, Shape::Subnet, Shape::Token, Shape::Named];

/// A token that carries two nets, `front` and `cabin`.
#[derive(Debug)]
struct Bus {
    front: Net,
    cabin: Net,
}

impl Nested for Bus {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("front", &self.front), ("cabin", &self.cabin)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("front", &mut self.front), ("cabin", &mut self.cabin)]
    }
}

/// A net that holds the net a test declares where its shape says.
struct Placed {
    net: Net,
    shape: Shape,
}

impl Placed {
    /// The net asked, on a clock that stands still at nine, holding the
    /// net `inner` declares, `inner` handing back what the test needs.
    fn new<T>(shape: Shape, inner: impl FnOnce(&mut NetBuilder) -> T) -> (Placed, T) {
        Placed::around(shape, inner, |_| {})
    }

    /// As [`new`](Placed::new), the net asked declaring what `around`
    /// declares too.
    fn around<T>(
        shape: Shape,
        inner: impl FnOnce(&mut NetBuilder) -> T,
        around: impl FnOnce(&mut NetBuilder),
    ) -> (Placed, T) {
        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(nine()));
        if shape == Shape::Own {
            let declared = inner(&mut b);
            around(&mut b);
            let net = b.build().unwrap();
            return (Placed { net, shape }, declared);
        }
        let mut held = NetBuilder::new();
        let declared = inner(&mut held);
        let held = held.build().unwrap();
        match shape {
            Shape::Subnet => {
                b.subnet_place("Desk", held);
            }
            Shape::Token => {
                let tills = b.place_nested::<Net>("Tills");
                b.seed(tills, [held]);
            }
            Shape::Named => {
                let depot = b.place_nested::<Bus>("Depot");
                let front = NetBuilder::new().build().unwrap();
                b.seed(depot, [Bus { front, cabin: held }]);
            }
            Shape::Own => unreachable!(),
        }
        around(&mut b);
        (
            Placed {
                net: b.build().unwrap(),
                shape,
            },
            declared,
        )
    }

    /// The place of the net asked that holds the net inside, with its
    /// token.
    fn holder(&self) -> Option<(PlaceId, Option<TokenId>)> {
        let first = |name: &str| {
            let place = self.net.place_named(name).unwrap();
            (place, Some(self.net.tokens(place).next().unwrap().0))
        };
        match self.shape {
            Shape::Own => None,
            Shape::Subnet => Some((self.net.place_named("Desk").unwrap(), None)),
            Shape::Token => Some(first("Tills")),
            Shape::Named => Some(first("Depot")),
        }
    }

    /// The path from the net asked to the net inside.
    fn path(&self) -> Vec<PathStep> {
        let Some((place, token)) = self.holder() else {
            return Vec::new();
        };
        vec![match (self.shape, token) {
            (Shape::Subnet, _) => PathStep::Subnet { place },
            (Shape::Token, Some(token)) => PathStep::Token {
                place,
                token,
                net: String::new(),
            },
            (Shape::Named, Some(token)) => PathStep::Token {
                place,
                token,
                net: "cabin".to_owned(),
            },
            _ => unreachable!(),
        }]
    }

    /// Where the net inside is, as the words end.
    fn said_where(&self) -> String {
        let token = || self.holder().and_then(|(_, token)| token).unwrap();
        match self.shape {
            Shape::Own => String::new(),
            Shape::Subnet => " (in the net of the subnet place \"Desk\")".to_owned(),
            Shape::Token => format!(" (in the net of token {} of place \"Tills\")", token()),
            Shape::Named => format!(
                " (in the net \"cabin\" of token {} of place \"Depot\")",
                token()
            ),
        }
    }

    /// `f` with the net inside, mutably.
    fn within<R>(&mut self, f: impl FnOnce(&mut Net) -> R) -> R {
        match (self.shape, self.holder()) {
            (Shape::Own, _) => f(&mut self.net),
            (Shape::Subnet, Some((place, _))) => self.net.subnet_scope(place, f).unwrap(),
            (Shape::Token, Some((place, Some(token)))) => self
                .net
                .nested_scope(place, token, |nets| f(&mut *nets[0].1))
                .unwrap(),
            (Shape::Named, Some((place, Some(token)))) => self
                .net
                .nested_scope(place, token, |nets| f(&mut *nets[1].1))
                .unwrap(),
            _ => unreachable!(),
        }
    }

    /// The net inside, to read.
    fn inner(&self) -> &Net {
        match (self.shape, self.holder()) {
            (Shape::Own, _) => &self.net,
            (Shape::Subnet, Some((place, _))) => self.net.subnet(place).unwrap(),
            (Shape::Token, Some((place, Some(token)))) => {
                self.net.nested(place, token).unwrap()[0].1
            }
            (Shape::Named, Some((place, Some(token)))) => {
                self.net.nested(place, token).unwrap()[1].1
            }
            _ => unreachable!(),
        }
    }
}

/// `name`, which takes from a place of its own, `{name} in`, seeded with one
/// token, inline.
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

// ----- launch ------------------------------------------------------------------------------

/// A firing reserved, here or in a net inside, is told with its firing,
/// its transition and where it is, and with nothing on the clock beside it
/// where nothing is due later.
#[test]
fn a_firing_reserved_is_told_with_its_firing_transition_and_where() {
    for shape in SHAPES {
        let (mut placed, hold) =
            Placed::new(shape, |b| with_token(b, "Hold").waits_for_launch().id());
        let firing = placed.within(|net| net.fire(hold).unwrap().expect("reserved"));
        let Some(Waiting::Launch(launch)) = placed.net.waiting() else {
            panic!("{shape:?}: a launch")
        };
        assert_eq!(launch.firing, firing.id(), "{shape:?}");
        assert_eq!(
            (launch.transition, launch.name.as_str()),
            (hold, "Hold"),
            "{shape:?}"
        );
        assert_eq!(launch.path, placed.path(), "{shape:?}");
        assert_eq!(launch.clock, None, "{shape:?}: nothing due later");
        assert_eq!(
            launch.words,
            format!(
                "firing {} of transition \"Hold\" waits for a launch{}",
                firing.id(),
                placed.said_where()
            ),
            "{shape:?}"
        );
    }
}

/// A launch carries what the net waits for on the clock beside it, as if
/// nothing were reserved, wherever each is.
#[test]
fn a_launch_carries_the_clock_beside_it() {
    for shape in SHAPES {
        let (mut placed, (hold, ring)) = Placed::new(shape, |b| {
            let hold = with_token(b, "Hold").waits_for_launch().id();
            let ring = with_token(b, "Ring").timing(Timing::after(secs(10))).id();
            (hold, ring)
        });
        placed.within(|net| net.fire(hold).unwrap().expect("reserved"));
        let Some(Waiting::Launch(launch)) = placed.net.waiting() else {
            panic!("{shape:?}: a launch")
        };
        assert_eq!(launch.transition, hold, "{shape:?}");
        let clock = launch.clock.expect("Ring is due later");
        assert_eq!(
            (clock.at, clock.what, clock.transition, clock.name.as_str()),
            (nine() + secs(10), DueKind::Fire, ring, "Ring"),
            "{shape:?}"
        );
        assert_eq!(clock.path, placed.path(), "{shape:?}");
        assert!(!clock.switched_off, "{shape:?}");
    }
}

// ----- clock -------------------------------------------------------------------------------

/// Each kind of thing due on the clock.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Due {
    /// `Ring`, timed ten seconds on.
    Fire,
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

/// What declines its first call: `Charge`'s transition function.
#[derive(Debug)]
struct Declined;

impl std::fmt::Display for Declined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("declined")
    }
}

impl std::error::Error for Declined {}

/// Declares `Charge`: it takes the order in `Orders`, inline, two tries
/// `wait` seconds apart, its net-time deadline `deadline` seconds after its
/// launch where given, its function declining the first call.
fn till(b: &mut NetBuilder, wait: u64, deadline: Option<u64>) -> TransitionId {
    let orders = b.place::<u32>("Orders");
    b.seed(orders, [7]);
    let calls = Arc::new(Mutex::new(0));
    let mut charge = b.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (),
        move |_: Lent<u32>| {
            let mut calls = calls.lock().unwrap();
            *calls += 1;
            if *calls == 1 { Err(Declined) } else { Ok(()) }
        },
    );
    charge
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(secs(wait)));
    if let Some(deadline) = deadline {
        charge.net_time_deadline(Timing::after(secs(deadline)));
    }
    charge.id()
}

/// The clock is told with its instant, what is due, of which transition,
/// the firing for a try or a deadline, where, and whether the firing's
/// transition is switched off.
#[test]
fn the_clock_is_told_with_its_instant_what_is_due_and_where() {
    for due in [
        Due::Fire,
        Due::Recheck,
        Due::Try,
        Due::Deadline,
        Due::SwitchedOff,
    ] {
        for shape in SHAPES {
            let case = format!("{due:?}, {shape:?}");
            let (mut placed, named) = Placed::new(shape, |b| match due {
                Due::Fire => with_token(b, "Ring").timing(Timing::after(secs(10))).id(),
                Due::Recheck => {
                    let sky = b.place::<u32>("Sky");
                    b.seed(sky, [1]);
                    let look = b
                        .transition(
                            "Look",
                            (TakeArc::new(sky).named("sky"),),
                            (),
                            |_: Lent<u32>| {},
                        )
                        .inline()
                        .guard(Guard::function("clear", ("sky",), |_: &u32| false))
                        .reads_external_state(ExternalState::new().recheck_every(secs(5)))
                        .id();
                    with_token(b, "Slow").timing(Timing::after(secs(20)));
                    look
                }
                Due::Try => till(b, 20, None),
                Due::Deadline | Due::SwitchedOff => till(b, 20, Some(10)),
            });
            let firing = matches!(due, Due::Try | Due::Deadline | Due::SwitchedOff).then(|| {
                placed.within(|net| {
                    let firing = net.fire(named).unwrap().expect("named");
                    assert!(firing.is_between_tries());
                    if due == Due::SwitchedOff {
                        net.switch_off(named).unwrap();
                    }
                    firing.id()
                })
            });
            let Some(Waiting::Clock(clock)) = placed.net.waiting() else {
                panic!("{case}: the clock")
            };
            let (seconds, kind, name, what) = match due {
                Due::Fire => (
                    10,
                    DueKind::Fire,
                    "Ring",
                    "transition \"Ring\" is due to fire at",
                ),
                Due::Recheck => (
                    5,
                    DueKind::Recheck,
                    "Look",
                    "transition \"Look\" is due to be asked again at",
                ),
                Due::Try => (
                    20,
                    DueKind::Try(firing.unwrap()),
                    "Charge",
                    "the next try of firing 1 of transition \"Charge\" is due at",
                ),
                Due::Deadline => (
                    10,
                    DueKind::Deadline(firing.unwrap()),
                    "Charge",
                    "firing 1 of transition \"Charge\" reaches its net_time_deadline at",
                ),
                Due::SwitchedOff => (
                    10,
                    DueKind::Deadline(firing.unwrap()),
                    "Charge",
                    "firing 1 of transition \"Charge\" waits between tries for its transition to \
                     be switched on, and reaches its net_time_deadline at",
                ),
            };
            assert_eq!(clock.at, nine() + secs(seconds), "{case}");
            assert_eq!(clock.what, kind, "{case}");
            assert_eq!(clock.what.firing(), firing, "{case}");
            assert_eq!(
                (clock.transition, clock.name.as_str()),
                (named, name),
                "{case}"
            );
            assert_eq!(clock.path, placed.path(), "{case}");
            assert_eq!(clock.switched_off, due == Due::SwitchedOff, "{case}");
            assert_eq!(
                clock.words,
                format!(
                    "waits for the clock: {what} {}{}",
                    at(seconds),
                    placed.said_where()
                ),
                "{case}"
            );
        }
    }
}

// ----- switch ------------------------------------------------------------------------------

/// A firing between tries whose transition is switched off, with no
/// deadline, is told with its firing, its transition and where.
#[test]
fn a_firing_that_waits_for_its_switch_is_told_with_its_firing() {
    for shape in SHAPES {
        let (mut placed, charge) = Placed::new(shape, |b| till(b, 20, None));
        let firing = placed.within(|net| {
            let firing = net.fire(charge).unwrap().expect("named");
            net.switch_off(charge).unwrap();
            firing.id()
        });
        let Some(Waiting::Switch(switch)) = placed.net.waiting() else {
            panic!("{shape:?}: a switch")
        };
        assert_eq!(
            (switch.firing, switch.transition, switch.name.as_str()),
            (firing, charge, "Charge"),
            "{shape:?}"
        );
        assert_eq!(switch.path, placed.path(), "{shape:?}");
        assert_eq!(
            switch.words,
            format!(
                "firing 1 of transition \"Charge\" waits between tries for its transition to be \
                 switched on{}",
                placed.said_where()
            ),
            "{shape:?}"
        );
    }
}

// ----- free token --------------------------------------------------------------------------

/// What a test of a token in use holds: `Look`, which reads `Light`'s token
/// and waits at `gate`, and `Change`, which would take it.
struct Light {
    light: PlaceId,
    look: TransitionId,
    change: TransitionId,
    gate: Gate,
}

/// Declares `Look` and `Change` on `b` ([`Light`]).
fn light(b: &mut NetBuilder) -> Light {
    let gate = Gate::new();
    let held = gate.clone();
    let light = b.place::<u32>("Light");
    let looks = b.place::<()>("Looks");
    b.seed(light, [1]);
    b.seed(looks, [()]);
    let look = b
        .transition(
            "Look",
            (
                TakeArc::new(looks).named("look"),
                ReadArc::new(light).named("light"),
            ),
            (),
            move |_: Lent<()>, _: &u32| held.pass(),
        )
        .id();
    let change = b
        .transition(
            "Change",
            (TakeArc::new(light).named("light"),),
            (),
            |_: Lent<u32>| {},
        )
        .id();
    Light {
        light: light.id(),
        look,
        change,
        gate,
    }
}

/// Why a firing that would take a token another reads waits, as the words
/// end it.
const TAKER_WHY: &str = "a firing that takes a token needs it alone, and one being read is held, \
                         shared, until its firing lands. Fire it again once that firing has landed";

/// A token a firing reads, which a transition would take, is told with the
/// token, its use and its holder: the firing, its transition, where, and
/// that it reads it.
#[test]
fn a_token_a_firing_reads_is_told_with_its_holder() {
    for shape in SHAPES {
        let (mut placed, light) = Placed::new(shape, light);
        let reading = placed.within(|net| net.fire(light.look).unwrap().expect("named"));
        let token = placed.inner().tokens(light.light).next().unwrap().0;
        let Some(Waiting::FreeToken(free)) = placed.net.waiting() else {
            panic!("{shape:?}: a free token")
        };
        assert_eq!(
            (free.transition, free.name.as_str(), free.token_use),
            (light.change, "Change", TokenUse::Take),
            "{shape:?}"
        );
        assert_eq!(free.path, placed.path(), "{shape:?}");
        assert_eq!(
            (
                free.token.as_ref().unwrap().place,
                free.token.as_ref().unwrap().name.as_str(),
                free.token.as_ref().unwrap().subnet.as_deref(),
                free.token.as_ref().unwrap().id
            ),
            (light.light, "Light", None, token),
            "{shape:?}"
        );
        let holder = free.holder.expect("Look holds it");
        assert_eq!(
            (
                holder.firing,
                holder.transition,
                holder.name.as_str(),
                holder.state
            ),
            (reading.id(), light.look, "Look", HolderState::Reads),
            "{shape:?}"
        );
        assert_eq!(holder.path, Some(placed.path()), "{shape:?}");
        assert_eq!(
            free.words,
            format!(
                "transition \"Change\" waits for a free token: firing 1 of transition \"Look\" \
                 reads a token it would take, until it lands, and {TAKER_WHY}{}",
                placed.said_where()
            ),
            "{shape:?}"
        );
        light.gate.open();
        placed.within(|net| net.wait(&[reading]).unwrap());
        assert_eq!(placed.net.waiting(), None, "{shape:?}: Change can launch");
    }
}

/// A token an abandoned function keeps is told so: its holder keeps it,
/// and the words say why it was abandoned.
#[test]
fn a_token_an_abandoned_function_keeps_is_told_so() {
    for shape in SHAPES {
        let (mut placed, light) = Placed::new(shape, light);
        let reading = placed.within(|net| net.fire(light.look).unwrap().expect("named"));
        light.gate.arrivals(1);
        // Its ticket back and the light kept, Look is switched off, so that
        // nothing can launch.
        placed.within(|net| {
            assert_eq!(net.cancel_in_flight(), std::slice::from_ref(&reading));
            net.switch_off(light.look).unwrap();
        });
        let Some(Waiting::FreeToken(free)) = placed.net.waiting() else {
            panic!("{shape:?}: a free token")
        };
        assert_eq!(free.transition, light.change, "{shape:?}");
        let holder = free.holder.expect("Look's function keeps it");
        assert_eq!(
            (holder.firing, holder.transition, holder.state),
            (reading.id(), light.look, HolderState::Keeps),
            "{shape:?}"
        );
        assert_eq!(holder.path, Some(placed.path()), "{shape:?}");
        assert_eq!(
            free.words,
            format!(
                "transition \"Change\" waits for a free token: the function of firing 1 of \
                 transition \"Look\", abandoned when its firing was cancelled, was handed a token \
                 it would take, until it returns, and a firing that ran out of time, passed its \
                 deadline or was cancelled keeps every token it was handed in use, those put back \
                 included, while its function, abandoned, has not returned. Make the change once \
                 the function has returned{}",
                placed.said_where()
            ),
            "{shape:?}"
        );
        light.gate.open();
    }
}

/// What a test of two holders holds: `Look` and then `Peek`, declared in
/// that order, each of which takes a ticket of its own, reads `Light`'s
/// token and waits at `gate`, `Look` within a real-time limit of a second
/// on `hand`; and `Change`, which would take the light. The net is exposed,
/// so that a removal of the light is refused only for its readers.
struct Readers {
    net: Net,
    light: PlaceId,
    look: TransitionId,
    peek: TransitionId,
    change: TransitionId,
    gate: Gate,
    hand: petritype::ManualTime,
}

/// Declares the [`Readers`], on a clock that stands still, its source of
/// real time moved by hand.
fn readers() -> Readers {
    let gate = Gate::new();
    let hand = petritype::ManualTime::new(nine());
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()).source(hand.clone()));
    b.exposed();
    let light = b.place::<u32>("Light");
    b.seed(light, [1]);
    let look = reader(&mut b, "Look", light, &gate)
        .real_time_limit(secs(1))
        .id();
    let peek = reader(&mut b, "Peek", light, &gate).id();
    let change = b
        .transition(
            "Change",
            (TakeArc::new(light).named("light"),),
            (),
            |_: Lent<u32>| {},
        )
        .id();
    Readers {
        net: b.build().unwrap(),
        light: light.id(),
        look,
        peek,
        change,
        gate,
        hand,
    }
}

/// Declares `name` on `b`, a [`Readers`] reader of `light`.
fn reader<'b>(
    b: &'b mut NetBuilder,
    name: &str,
    light: petritype::PlaceRef<u32>,
    gate: &Gate,
) -> TransitionBuilder<'b> {
    let tickets = b.place::<()>(format!("{name} tickets"));
    b.seed(tickets, [()]);
    let held = gate.clone();
    b.transition(
        name,
        (
            TakeArc::new(tickets).named("ticket"),
            ReadArc::new(light).named("light"),
        ),
        (),
        move |_: Lent<()>, _: &u32| held.pass(),
    )
}

/// Of two firings that read a token a transition would take, the holder
/// named is the one launched first, whatever the order their transitions
/// are declared in: `Peek`'s, launched before `Look`'s. A refusal to fire
/// the transition, and to remove the token, names the same.
#[test]
fn the_holder_named_is_the_firing_launched_first() {
    let mut readers = readers();
    let net = &mut readers.net;
    let peeking = net.fire(readers.peek).unwrap().expect("named");
    let looking = net.fire(readers.look).unwrap().expect("named");
    readers.gate.arrivals(2);
    let Some(Waiting::FreeToken(free)) = net.waiting() else {
        panic!("a free token")
    };
    assert_eq!(free.transition, readers.change);
    let holder = free.holder.expect("a firing reads the light");
    assert_eq!(
        (holder.firing, holder.transition, holder.state),
        (peeking.id(), readers.peek, HolderState::Reads),
        "the first launched, not the first declared"
    );
    assert!(
        free.words.starts_with(
            "transition \"Change\" waits for a free token: firing 1 of transition \"Peek\" reads"
        ),
        "{}",
        free.words
    );
    let refused = net.fire(readers.change).unwrap_err();
    assert!(
        matches!(&refused, petritype::NetError::TokensBeingRead { reader: Some((reader, _)), .. }
            if *reader == readers.peek),
        "{refused}"
    );
    let token = net.tokens(readers.light).next().unwrap().0;
    let refused = net.remove(readers.light, token).unwrap_err();
    assert!(
        matches!(&refused, petritype::NetError::BeingRead { reader: Some((reader, _)), .. }
            if *reader == readers.peek),
        "{refused}"
    );
    readers.gate.open();
    net.wait(&[peeking, looking]).unwrap();
}

/// Of a function abandoned that keeps a token and a firing that reads it,
/// the holder named is the one launched first: `Look`'s, launched before
/// `Peek`'s and abandoned at its real-time limit, before the firing that
/// reads.
#[test]
fn an_abandoned_function_launched_first_is_named_before_a_firing_that_reads() {
    let mut readers = readers();
    let net = &mut readers.net;
    let looking = net.fire(readers.look).unwrap().expect("named");
    let peeking = net.fire(readers.peek).unwrap().expect("named");
    readers.gate.arrivals(2);
    readers.hand.move_on(secs(2));
    net.catch_up().unwrap();
    assert!(looking.outcome().is_some(), "Look ran out of time");
    // Its ticket back, Look is switched off, so that nothing can launch.
    net.switch_off(readers.look).unwrap();
    let Some(Waiting::FreeToken(free)) = net.waiting() else {
        panic!("a free token")
    };
    let holder = free.holder.expect("Look's function keeps the light");
    assert_eq!(
        (holder.firing, holder.transition, holder.state),
        (looking.id(), readers.look, HolderState::Keeps),
        "the first launched, not a firing that reads first"
    );
    readers.gate.open();
    net.wait(&[peeking]).unwrap();
}

/// A token a reset arc's filter over all would be handed, read by a
/// firing, is told as one its filter would be handed.
#[test]
fn a_token_a_filter_over_all_would_be_handed_is_told_so() {
    for shape in SHAPES {
        let gate = Gate::new();
        let held = gate.clone();
        let (mut placed, (p, hold, t)) = Placed::new(shape, |b| {
            let p = b.place::<u32>("P");
            b.seed(p, [1, 2, 3]);
            let hold = b
                .transition(
                    "Hold",
                    (ReadArc::new(p)
                        .filter(Filter::function("two", |n: &u32| *n == 2))
                        .named("two"),),
                    (),
                    move |_: &u32| held.pass(),
                )
                .id();
            let t = b
                .transition(
                    "T",
                    (ResetArc::new(p)
                        .filter_all("odd", |tokens: &[&u32]| {
                            tokens.iter().copied().filter(|n| *n % 2 == 1).collect()
                        })
                        .named("rest"),),
                    (),
                    |_: Vec<Lent<u32>>| {},
                )
                .id();
            (p.id(), hold, t)
        });
        let reading = placed.within(|net| net.fire(hold).unwrap().expect("named"));
        let two = placed.inner().tokens(p).nth(1).unwrap().0;
        let Some(Waiting::FreeToken(free)) = placed.net.waiting() else {
            panic!("{shape:?}: a free token")
        };
        assert_eq!(
            (
                free.transition,
                free.token_use,
                free.token.as_ref().unwrap().place,
                free.token.as_ref().unwrap().id
            ),
            (t, TokenUse::Handed, p, two),
            "{shape:?}"
        );
        let holder = free.holder.expect("Hold holds it");
        assert_eq!(
            (holder.transition, holder.state, holder.path),
            (hold, HolderState::Reads, Some(placed.path())),
            "{shape:?}"
        );
        assert_eq!(
            free.words,
            format!(
                "transition \"T\" waits for a free token: firing 1 of transition \"Hold\" reads a \
                 token its filter would be handed, until it lands, and its filter is handed every \
                 token the other arcs leave, none in use, so it waits while one is. Fire it again \
                 once that firing has landed{}",
                placed.said_where()
            ),
            "{shape:?}"
        );
        gate.open();
        placed.within(|net| net.wait(&[reading]).unwrap());
    }
}

/// What a test of a busy carrier holds: `Yard`, with a ship whose `Inspect`
/// waits at `gate`, and `Unload`, which would take the ship, or `Count`,
/// which would read it.
struct Harbour {
    yard: PlaceId,
    inspect: TransitionId,
    waits: TransitionId,
    gate: Gate,
}

/// Declares the [`Harbour`] on `b`, its waiting transition one that takes
/// the ship, or reads it where `reads`.
fn harbour(b: &mut NetBuilder, reads: bool) -> Harbour {
    let gate = Gate::new();
    let held = gate.clone();
    let mut ship = NetBuilder::new();
    let hold = ship.place::<u32>("Hold");
    ship.seed(hold, [1]);
    let inspect = ship
        .transition(
            "Inspect",
            (ReadArc::new(hold).named("hold"),),
            (),
            move |_: &u32| held.pass(),
        )
        .id();
    let yard = b.place_nested::<Net>("Yard");
    b.stepping(yard, Stepping::Passive);
    b.seed(yard, [ship.build().unwrap()]);
    let waits = if reads {
        b.transition(
            "Count",
            (ReadArc::new(yard).named("ship"),),
            (),
            |_: &Net| {},
        )
        .id()
    } else {
        b.transition(
            "Unload",
            (TakeArc::new(yard).named("ship"),),
            (),
            |_: Lent<Net>| {},
        )
        .id()
    };
    Harbour {
        yard: yard.id(),
        inspect,
        waits,
        gate,
    }
}

/// Why an arc passes over a carrier whose net has a firing in flight, as
/// the words end it.
const BUSY_WHY: &str = "a token whose net, at any depth, has a firing in flight is taken only by \
                        an arc that only passes its tokens on, of a transition that has one try \
                        and does not wait for its launch. Fire it again once that firing has \
                        landed";

/// A token whose net has a firing in flight is told with the firing in
/// it, the way down to that firing through the token, and that it is in
/// flight; the transition would take it, or read it.
#[test]
fn a_carrier_whose_net_has_a_firing_in_flight_is_told_with_that_firing() {
    for reads in [false, true] {
        for shape in SHAPES {
            let case = format!("{shape:?}, reads {reads}");
            let (mut placed, harbour) = Placed::new(shape, |b| harbour(b, reads));
            let ship = placed.inner().tokens(harbour.yard).next().unwrap().0;
            let inspecting = placed.within(|net| {
                net.nested_scope(harbour.yard, ship, |nets| nets[0].1.fire(harbour.inspect))
                    .unwrap()
                    .unwrap()
                    .expect("named")
            });
            let Some(Waiting::FreeToken(free)) = placed.net.waiting() else {
                panic!("{case}: a free token")
            };
            let (token_use, name, what) = if reads {
                (TokenUse::Read, "Count", "a token it would read")
            } else {
                (TokenUse::Take, "Unload", "a token it would take")
            };
            assert_eq!(
                (free.transition, free.name.as_str(), free.token_use),
                (harbour.waits, name, token_use),
                "{case}"
            );
            assert_eq!(
                (
                    free.token.as_ref().unwrap().place,
                    free.token.as_ref().unwrap().id
                ),
                (harbour.yard, ship),
                "{case}"
            );
            let holder = free.holder.expect("Inspect holds it");
            assert_eq!(
                (
                    holder.firing,
                    holder.transition,
                    holder.name.as_str(),
                    holder.state
                ),
                (
                    inspecting.id(),
                    harbour.inspect,
                    "Inspect",
                    HolderState::InFlight
                ),
                "{case}"
            );
            let mut way = placed.path();
            way.push(PathStep::Token {
                place: harbour.yard,
                token: ship,
                net: String::new(),
            });
            assert_eq!(holder.path, Some(way), "{case}: through the ship");
            let ship_net = placed.inner().nested(harbour.yard, ship).unwrap()[0].1.id();
            assert_eq!(
                free.words,
                format!(
                    "transition \"{name}\" waits for a free token: a firing of transition \
                     \"Inspect\" is in flight in net \"{ship_net:?}\", which {what} at place \
                     \"Yard\" carries, until it lands, and {BUSY_WHY}{}",
                    placed.said_where()
                ),
                "{case}"
            );
            harbour.gate.open();
            placed.within(|net| net.catch_up_deep().unwrap());
        }
    }
}

/// The holder of a carrier is the firing of its net in flight, not one of
/// the same transition between tries before it: `Inspect`'s first firing
/// fails its first try and waits for its next, and its second is in flight.
#[test]
fn a_carrier_s_holder_is_the_firing_in_flight() {
    let gate = Gate::new();
    let held = gate.clone();
    let calls = Arc::new(Mutex::new(0));
    let mut ship = NetBuilder::new();
    let hold = ship.place::<u32>("Hold");
    ship.seed(hold, [1]);
    let inspect = ship
        .transition(
            "Inspect",
            (ReadArc::new(hold).named("hold"),),
            (),
            move |_: &u32| {
                let first = {
                    let mut calls = calls.lock().unwrap();
                    *calls += 1;
                    *calls == 1
                };
                if first {
                    return Err(Declined);
                }
                held.pass();
                Ok(())
            },
        )
        .auto_concurrency(2)
        .tries(2)
        .wait_between_tries(Timing::after(secs(20)))
        .id();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let yard = b.place_nested::<Net>("Yard");
    b.stepping(yard, Stepping::Passive);
    b.seed(yard, [ship.build().unwrap()]);
    let unload = b
        .transition(
            "Unload",
            (TakeArc::new(yard).named("ship"),),
            (),
            |_: Lent<Net>| {},
        )
        .id();
    let mut net = b.build().unwrap();
    let carrier = net.tokens(yard.id()).next().unwrap().0;
    let second = net
        .nested_scope(yard.id(), carrier, |nets| {
            let first = nets[0].1.fire(inspect).unwrap().expect("named");
            let waited = nets[0].1.wait(std::slice::from_ref(&first)).unwrap();
            assert!(matches!(&waited[..], [petritype::Waited::BetweenTries(_)]));
            nets[0].1.fire(inspect).unwrap().expect("named")
        })
        .unwrap();
    let Some(Waiting::FreeToken(free)) = net.waiting() else {
        panic!("a free token: {:?}", net.waiting())
    };
    assert_eq!(free.transition, unload);
    let holder = free.holder.expect("Inspect holds it");
    assert_eq!(
        (holder.firing, holder.state),
        (second.id(), HolderState::InFlight)
    );
    gate.open();
    net.catch_up_deep().unwrap();
}

/// A carrier at a port of a subnet place, whose net has a firing in flight,
/// is told with the port's pair, and with the way down to that firing
/// through the subnet and then the port, as a path goes.
#[test]
fn a_carrier_at_a_port_is_told_with_the_way_through_the_subnet() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut ship = NetBuilder::new();
    let hold = ship.place::<u32>("Hold");
    ship.seed(hold, [1]);
    let inspect = ship
        .transition(
            "Inspect",
            (ReadArc::new(hold).named("hold"),),
            (),
            move |_: &u32| held.pass(),
        )
        .id();
    let mut dock = NetBuilder::new();
    let yard = dock.place_nested::<Net>("Yard");
    dock.port(yard);
    dock.stepping(yard, Stepping::Passive);
    dock.seed(yard, [ship.build().unwrap()]);
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let desk = b.subnet_place("Desk", dock.build().unwrap());
    let window = b.port_of::<Net>(desk, "Yard");
    let unload = b
        .transition(
            "Unload",
            (TakeArc::new(window).named("ship"),),
            (),
            |_: Lent<Net>| {},
        )
        .id();
    let mut net = b.build().unwrap();
    let carrier = net.tokens(window.id()).next().unwrap().0;
    let inspecting = net
        .subnet_scope(desk.id(), |dock| {
            dock.nested_scope(yard.id(), carrier, |nets| nets[0].1.fire(inspect))
        })
        .unwrap()
        .unwrap()
        .unwrap()
        .expect("named");
    let Some(Waiting::FreeToken(free)) = net.waiting() else {
        panic!("a free token: {:?}", net.waiting())
    };
    assert_eq!((free.transition, free.token_use), (unload, TokenUse::Take));
    assert_eq!(
        (
            free.token.as_ref().unwrap().place,
            free.token.as_ref().unwrap().name.as_str(),
            free.token.as_ref().unwrap().subnet.as_deref(),
            free.token.as_ref().unwrap().id
        ),
        (window.id(), "Yard", Some("Desk"), carrier)
    );
    let holder = free.holder.expect("Inspect holds it");
    assert_eq!(
        (holder.firing, holder.transition, holder.state),
        (inspecting.id(), inspect, HolderState::InFlight)
    );
    assert_eq!(
        holder.path,
        Some(vec![
            PathStep::Subnet { place: desk.id() },
            PathStep::Token {
                place: yard.id(),
                token: carrier,
                net: String::new()
            }
        ])
    );
    let ship_net = net
        .subnet(desk.id())
        .unwrap()
        .nested(yard.id(), carrier)
        .unwrap()[0]
        .1
        .id();
    assert_eq!(
        free.words,
        format!(
            "transition \"Unload\" waits for a free token: a firing of transition \"Inspect\" is \
             in flight in net \"{ship_net:?}\", which a token it would take at port \"Yard\" of \
             subnet place \"Desk\" carries, until it lands, and {BUSY_WHY}"
        )
    );
    gate.open();
    net.catch_up_deep().unwrap();
}

/// A token at a port two subnets down, at the window a subnet has for a
/// port of its own subnet, read by a firing of that inner subnet, is told
/// with that firing and that subnet, whether asked of the outer net, whose
/// deep step enters both, or of the subnet whose transition waits. A window
/// is never a port, so a holder across a port is always one border away:
/// the builder refuses a window marked as a port of the net it is in.
#[test]
fn a_holder_across_a_port_two_subnets_down_is_named_with_its_own_subnet() {
    let desk = |held: Option<Gate>| {
        let mut desk = NetBuilder::new();
        let inbox = desk.place::<u32>("Inbox");
        desk.port(inbox);
        desk.seed(inbox, [1]);
        let peek = desk
            .transition(
                "Peek",
                (ReadArc::new(inbox).named("inbox"),),
                (),
                move |_: &u32| {
                    if let Some(held) = &held {
                        held.pass();
                    }
                },
            )
            .id();
        (desk.build().unwrap(), peek)
    };

    // A window marked as a port is refused.
    let mut floor = NetBuilder::new();
    let desk_place = floor.subnet_place("Desk", desk(None).0);
    let window = floor.port_of::<u32>(desk_place, "Inbox");
    floor.port(window);
    assert!(matches!(
        floor.build(),
        Err(petritype::BuildError::PortIsSubnetPlace { .. })
    ));

    let gate = Gate::new();
    let (desk, peek) = desk(Some(gate.clone()));
    let mut floor = NetBuilder::new();
    let desk_place = floor.subnet_place("Desk", desk);
    let window = floor.port_of::<u32>(desk_place, "Inbox");
    let grab = floor
        .transition(
            "Grab",
            (TakeArc::new(window).named("letter"),),
            (),
            |_: Lent<u32>| {},
        )
        .id();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let floor_place = b.subnet_place("Floor", floor.build().unwrap());
    let mut net = b.build().unwrap();
    let reading = net
        .subnet_scope(floor_place.id(), |floor| {
            floor.subnet_scope(desk_place.id(), |desk| desk.fire(peek))
        })
        .unwrap()
        .unwrap()
        .unwrap()
        .expect("named");
    let desk_net = net
        .subnet_scope(floor_place.id(), |floor| {
            floor.subnet(desk_place.id()).unwrap().id()
        })
        .unwrap();
    let floor_step = PathStep::Subnet {
        place: floor_place.id(),
    };
    let desk_step = PathStep::Subnet {
        place: desk_place.id(),
    };
    let who = format!(
        "transition \"Grab\" waits for a free token: firing 1 of transition \"Peek\" of net \
         \"{desk_net:?}\" reads a token it would take, until it lands, and {TAKER_WHY}"
    );

    // Asked of the outer net, whose deep step enters the floor.
    let Some(Waiting::FreeToken(free)) = net.waiting() else {
        panic!("a free token")
    };
    assert_eq!(
        (free.transition, free.path.as_slice()),
        (grab, std::slice::from_ref(&floor_step))
    );
    let holder = free.holder.expect("Peek holds it");
    assert_eq!(
        (holder.firing, holder.transition, holder.state),
        (reading.id(), peek, HolderState::Reads)
    );
    assert_eq!(
        holder.path,
        Some(vec![floor_step.clone(), desk_step.clone()])
    );
    assert_eq!(
        free.words,
        format!("{who} (in the net of the subnet place \"Floor\")")
    );

    // Asked of the floor, lent by a scope.
    let Some(Waiting::FreeToken(free)) = net
        .subnet_scope(floor_place.id(), |floor| floor.waiting())
        .unwrap()
    else {
        panic!("a free token")
    };
    assert!(free.path.is_empty());
    let holder = free.holder.expect("Peek holds it");
    assert_eq!(holder.path, Some(vec![desk_step]));
    assert_eq!(free.words, who);

    gate.open();
    net.subnet_scope(floor_place.id(), |floor| {
        floor.subnet_scope(desk_place.id(), |desk| desk.wait(&[reading]).unwrap())
    })
    .unwrap()
    .unwrap();
}

/// A token at a port of a subnet place that a firing of the subnet reads
/// is told, asked of the net around, with the port's pair, and with the
/// way down to its holder; asked of the subnet, a firing of the net around
/// that reads a token at its port is not named, since a net does not see
/// the net around it.
#[test]
fn a_token_at_a_port_is_told_from_either_side() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut desk = NetBuilder::new();
    let inbox = desk.place::<u32>("Inbox");
    desk.port(inbox);
    desk.seed(inbox, [1]);
    let peek = desk
        .transition(
            "Peek",
            (ReadArc::new(inbox).named("inbox"),),
            (),
            move |_: &u32| held.pass(),
        )
        .id();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let desk_place = b.subnet_place("Desk", desk.build().unwrap());
    let window = b.port_of::<u32>(desk_place, "Inbox");
    let grab = b
        .transition(
            "Grab",
            (TakeArc::new(window).named("letter"),),
            (),
            |_: Lent<u32>| {},
        )
        .id();
    let mut net = b.build().unwrap();
    let reading = net
        .subnet_scope(desk_place.id(), |desk| desk.fire(peek))
        .unwrap()
        .unwrap()
        .expect("named");
    let letter = net.tokens(window.id()).next().unwrap().0;
    let Some(Waiting::FreeToken(free)) = net.waiting() else {
        panic!("a free token")
    };
    assert_eq!(free.transition, grab);
    assert!(free.path.is_empty());
    assert_eq!(
        (
            free.token.as_ref().unwrap().place,
            free.token.as_ref().unwrap().name.as_str(),
            free.token.as_ref().unwrap().subnet.as_deref(),
            free.token.as_ref().unwrap().id
        ),
        (window.id(), "Inbox", Some("Desk"), letter)
    );
    let holder = free.holder.expect("Peek holds it");
    assert_eq!(
        (holder.firing, holder.transition, holder.state),
        (reading.id(), peek, HolderState::Reads)
    );
    assert_eq!(
        holder.path,
        Some(vec![PathStep::Subnet {
            place: desk_place.id()
        }])
    );
    let desk_net = net.subnet(desk_place.id()).unwrap().id();
    assert_eq!(
        free.words,
        format!(
            "transition \"Grab\" waits for a free token: firing 1 of transition \"Peek\" of net \
             \"{desk_net:?}\" reads a token it would take, until it lands, and {TAKER_WHY}"
        )
    );
    gate.open();
    net.subnet_scope(desk_place.id(), |desk| desk.wait(&[reading]).unwrap())
        .unwrap();

    // The other way round: the net around reads, the subnet would take.
    let gate = Gate::new();
    let held = gate.clone();
    let mut desk = NetBuilder::new();
    let inbox = desk.place::<u32>("Inbox");
    desk.port(inbox);
    desk.seed(inbox, [1]);
    let take = desk
        .transition(
            "Take",
            (TakeArc::new(inbox).named("inbox"),),
            (),
            |_: Lent<u32>| {},
        )
        .id();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let desk_place = b.subnet_place("Desk", desk.build().unwrap());
    let window = b.port_of::<u32>(desk_place, "Inbox");
    let look = b
        .transition(
            "Look",
            (ReadArc::new(window).named("letter"),),
            (),
            move |_: &u32| held.pass(),
        )
        .id();
    let mut net = b.build().unwrap();
    let reading = net.fire(look).unwrap().expect("named");
    let subnet = net.subnet(desk_place.id()).unwrap();
    let Some(Waiting::FreeToken(free)) = subnet.waiting() else {
        panic!("asked of the subnet, a free token")
    };
    assert_eq!(
        (free.transition, free.token.as_ref().unwrap().place),
        (take, inbox.id())
    );
    assert_eq!(free.holder, None, "the net around is not seen");
    assert_eq!(
        free.words,
        format!(
            "transition \"Take\" waits for a free token: a firing of a net around this one reads \
             a token it would take, until it lands, and {TAKER_WHY}"
        )
    );
    gate.open();
    net.wait(&[reading]).unwrap();
}

// ----- a function's one answer stands ------------------------------------------------

/// How `Grab`'s function that answers by turns no and yes is declared.
#[derive(Debug, Clone, Copy)]
struct Flip {
    /// Its guard answers so, else its filter.
    guard: bool,
    /// It declares that it reads external state.
    external: bool,
    /// It fires in batches.
    batch: bool,
}

const FLIPS: [Flip; 5] = [
    Flip {
        guard: true,
        external: true,
        batch: false,
    },
    Flip {
        guard: true,
        external: false,
        batch: false,
    },
    Flip {
        guard: false,
        external: true,
        batch: false,
    },
    Flip {
        guard: false,
        external: false,
        batch: false,
    },
    Flip {
        guard: false,
        external: true,
        batch: true,
    },
];

/// Declares `Grab`, which takes a post, and whose guard or filter answers,
/// by turns, no and yes, as a function that reads what the net does not
/// hold may: asked again, it would say yes.
fn grab(b: &mut NetBuilder, flip: Flip) -> TransitionId {
    let posts = b.place::<u32>("Posts");
    b.seed(posts, [1]);
    let asked = Arc::new(Mutex::new(false));
    let turns = move || {
        let mut asked = asked.lock().unwrap();
        *asked = !*asked;
        !*asked
    };
    let mut arc = TakeArc::new(posts);
    if !flip.guard {
        let turns = turns.clone();
        arc = arc.filter(Filter::function("door", move |_: &u32| turns()));
    }
    let mut grab = if flip.batch {
        b.transition(
            "Grab",
            (arc.list_of(1).named("post"),),
            (),
            |_: Vec<Lent<u32>>| {},
        )
    } else {
        b.transition("Grab", (arc.named("post"),), (), |_: Lent<u32>| {})
    };
    if flip.guard {
        grab.guard(Guard::function("door", ("post",), move |_: &u32| turns()));
    }
    if flip.external {
        grab.reads_external_state(ExternalState::new());
    }
    if flip.batch {
        grab.batch();
    }
    grab.id()
}

/// A guard or a filter that says no and would say yes if asked again,
/// declared as reading external state or not, of a transition that fires
/// in batches too, leaves its transition not enabled in that piece of
/// work: its one answer stands, so no state has an enabled transition that
/// cannot launch with no token in use, and the net waits for nothing. One
/// that reads external state is asked again in the next piece of work, and
/// may then launch.
#[test]
fn a_function_that_says_no_and_would_say_yes_leaves_nothing_waiting() {
    for shape in SHAPES {
        for flip in FLIPS {
            let (mut placed, grab) = Placed::new(shape, |b| grab(b, flip));
            // A function that answers otherwise undeclared is what the check
            // of what a net keeps finds.
            placed.net.check_kept_answers(false);
            placed.within(|net| net.check_kept_answers(false));
            let inner = placed.inner();
            assert!(
                !inner.transition_status(grab).unwrap().enabled,
                "{shape:?}, {flip:?}: no, first"
            );
            for _ in 0..4 {
                assert_eq!(placed.net.waiting(), None, "{shape:?}, {flip:?}");
                assert_eq!(inner.waiting(), None, "{shape:?}, {flip:?}");
                assert!(
                    !inner
                        .transition_status(grab)
                        .unwrap()
                        .waiting_for_free_token,
                    "{shape:?}, {flip:?}"
                );
                let statuses = inner.transition_statuses();
                assert!(
                    statuses
                        .iter()
                        .all(|each| each.priority.is_none() || each.firable),
                    "{shape:?}, {flip:?}: enabled only where it can launch"
                );
            }
            if !flip.external {
                assert!(
                    !inner.transition_status(grab).unwrap().enabled,
                    "{shape:?}, {flip:?}: kept until a change"
                );
            }
        }
    }
}

/// Nothing waits where something can launch, a try due among them, and
/// where the net is quiescent at every depth.
#[test]
fn nothing_waits_where_something_can_launch_or_nothing_is_enabled() {
    for shape in SHAPES {
        let (mut placed, ring) = Placed::new(shape, |b| with_token(b, "Ring").id());
        assert_eq!(placed.net.waiting(), None, "{shape:?}: Ring can launch");
        placed.within(|net| net.fire(ring).unwrap().expect("named"));
        assert!(placed.net.is_quiescent_deep(), "{shape:?}");
        assert_eq!(placed.net.waiting(), None, "{shape:?}: quiescent");

        let (mut placed, charge) = Placed::new(shape, |b| till(b, 20, None));
        placed.within(|net| net.fire(charge).unwrap().expect("named"));
        assert!(
            matches!(placed.net.waiting(), Some(Waiting::Clock(_))),
            "{shape:?}"
        );
        placed.net.advance().unwrap();
        assert_eq!(placed.net.waiting(), None, "{shape:?}: the try is due");
    }
}

/// The box was held still while `Work` was in flight in it; `Work` has
/// landed, and the hold lasts until the next choice of the net around ends
/// it, `Ship` waiting only for `Check`'s reservation then, which lets
/// `Note` launch: so the net waits for nothing, as a run first fires `Note`
/// (`rules/time.md` 20). The run then waits for `Check`'s launch, and so
/// does the net.
#[test]
fn a_net_whose_next_choice_ends_a_hold_waits_for_nothing_where_that_lets_a_launch() {
    for mode in MODES {
        let gate = Gate::new();
        let held = gate.clone();
        let mut inner = NetBuilder::new();
        inner.exposed();
        let jobs = inner.place::<u32>("Jobs");
        let worked = inner.place::<u32>("Worked");
        let notes = inner.place::<u32>("Notes");
        let noted = inner.place::<u32>("Noted");
        inner.seed(jobs, [1]);
        let work = inner
            .transition(
                "Work",
                (TakeArc::new(jobs).named("job"),),
                (worked.named("worked").passing_on("job"),),
                move |job: Lent<u32>| {
                    held.pass();
                    (job.pass_on(),)
                },
            )
            .id();
        let note = inner
            .transition(
                "Note",
                (TakeArc::new(notes).named("note"),),
                (noted.named("noted").passing_on("note"),),
                |note: Lent<u32>| (note.pass_on(),),
            )
            .inline()
            .id();
        let mut b = NetBuilder::new();
        b.exposed();
        let orders = b.place::<u32>("Orders");
        let boxes = b.place_nested::<Net>("Boxes");
        b.seed(orders, [7]);
        b.seed(boxes, [inner.build().unwrap()]);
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
        b.transition(
            "Ship",
            (
                TakeArc::new(boxes).named("box"),
                TakeArc::new(orders).named("order"),
            ),
            (),
            |_: Lent<Net>, _: Lent<u32>| {},
        )
        .inline();
        let mut net = b.build().unwrap();
        let token = net.tokens(boxes.id()).next().unwrap().0;
        assert!(net.fire(check).unwrap().expect("named").is_reserved());
        let working = net
            .nested_scope(boxes.id(), token, |nets| nets[0].1.fire(work))
            .unwrap()
            .unwrap()
            .expect("named");
        assert!(
            net.fire(None).unwrap().is_none(),
            "the choice holds the box"
        );
        net.nested_scope(boxes.id(), token, |nets| {
            nets[0].1.put(notes, 1);
            gate.open();
            nets[0].1.wait(&[working])
        })
        .unwrap()
        .unwrap();
        let refused = net
            .nested_scope(boxes.id(), token, |nets| nets[0].1.fire(note))
            .unwrap();
        assert!(
            matches!(refused, Err(petritype::NetError::NetHeld(_))),
            "{mode:?}: held until the next choice: {refused:?}"
        );
        assert_eq!(net.waiting(), None, "{mode:?}: a run would fire Note");

        let summary = drivers::run(&mut net, mode, Limits::default()).unwrap();
        let inside = net.nested(boxes.id(), token).unwrap()[0].1;
        assert_eq!(inside.count(noted.id()), 1, "{mode:?}: Note fired");
        assert!(
            matches!(&summary.waiting, Some(Waiting::Launch(launch)) if launch.transition == check),
            "{mode:?}: {summary:?}"
        );
        assert_eq!(net.waiting(), summary.waiting, "{mode:?}");
    }
}

/// `Charge`'s next try is due in the net of a passive place, which a run
/// launches though it fires nothing new there: the net waits for nothing,
/// `Hold` reserved beside it, until the try has landed; the run then waits
/// for `Hold`'s launch, and so does the net.
#[test]
fn a_net_with_a_try_due_in_a_passive_net_waits_for_nothing_beside_a_reservation() {
    for mode in MODES {
        let mut lot = NetBuilder::new();
        let charge = till(&mut lot, 20, None);
        let mut b = NetBuilder::new();
        b.clock(Clock::simulated(nine()));
        let lots = b.place_nested::<Net>("Lot");
        b.stepping(lots, Stepping::Passive);
        b.seed(lots, [lot.build().unwrap()]);
        let hold = with_token(&mut b, "Hold").waits_for_launch().id();
        let mut net = b.build().unwrap();
        assert!(net.fire(hold).unwrap().expect("named").is_reserved());
        let token = net.tokens(lots.id()).next().unwrap().0;
        let firing = net
            .nested_scope(lots.id(), token, |nets| nets[0].1.fire(charge))
            .unwrap()
            .unwrap()
            .expect("named");
        assert!(firing.is_between_tries(), "{mode:?}");
        net.advance().unwrap();
        assert_eq!(net.waiting(), None, "{mode:?}: the try is due");

        let summary = drivers::run(&mut net, mode, Limits::default()).unwrap();
        let inside = net.nested(lots.id(), token).unwrap()[0].1;
        assert_eq!(inside.counts().landed, 1, "{mode:?}: the try landed");
        assert!(
            matches!(&summary.waiting, Some(Waiting::Launch(launch)) if launch.transition == hold),
            "{mode:?}: {summary:?}"
        );
        assert_eq!(net.waiting(), summary.waiting, "{mode:?}");
    }
}

// ----- a run -------------------------------------------------------------------------------

/// A run that ends short of quiescence says what the net says: a launch,
/// with the clock beside it, the clock, and a switch, wherever they are.
#[test]
fn a_run_says_what_the_net_waits_for() {
    for mode in MODES {
        for shape in SHAPES {
            let case = format!("{shape:?}, {mode:?}");
            let (mut placed, (hold, ring)) = Placed::new(shape, |b| {
                let hold = with_token(b, "Hold").waits_for_launch().id();
                let ring = with_token(b, "Ring").timing(Timing::after(secs(10))).id();
                (hold, ring)
            });
            let summary = drivers::run(&mut placed.net, mode, Limits::default()).unwrap();
            let Some(Waiting::Launch(launch)) = &summary.waiting else {
                panic!("{case}: a launch: {summary:?}")
            };
            assert_eq!(
                (
                    launch.transition,
                    launch.clock.as_ref().map(|clock| clock.transition)
                ),
                (hold, Some(ring)),
                "{case}"
            );
            assert_eq!(summary.waiting, placed.net.waiting(), "{case}");
            assert!(!summary.quiesced, "{case}");

            let (mut placed, charge) = Placed::new(shape, |b| till(b, 20, None));
            placed.within(|net| {
                net.fire(charge).unwrap().expect("named");
                net.switch_off(charge).unwrap();
            });
            let summary = drivers::run(&mut placed.net, mode, Limits::default()).unwrap();
            assert!(
                matches!(&summary.waiting, Some(Waiting::Switch(switch))
                    if switch.transition == charge && switch.path == placed.path()),
                "{case}: {summary:?}"
            );
            assert_eq!(summary.waiting, placed.net.waiting(), "{case}");
        }
    }
}

/// A run given `until` on a clock that stands still that cannot bring
/// about something due, a timed transition in a passive place's net, waits
/// for the clock for that, at or before the reading, beside a reservation
/// where there is one, as `waiting_at_rest` says; `waiting` does not say
/// it, since nothing due is later.
#[test]
fn a_run_given_until_that_cannot_bring_about_what_is_due_waits_for_it() {
    for reserved in [false, true] {
        for mode in MODES {
            let case = format!("reserved {reserved}, {mode:?}");
            let mut b = NetBuilder::new();
            b.clock(Clock::simulated(nine()));
            let mut carried = NetBuilder::new();
            let carried_ring = with_token(&mut carried, "Carried")
                .timing(Timing::after(secs(20)))
                .id();
            let shelf = b.place_nested::<Net>("Shelf");
            b.stepping(shelf, Stepping::Passive);
            b.seed(shelf, [carried.build().unwrap()]);
            let hold = with_token(&mut b, "Hold").waits_for_launch().id();
            let mut net = b.build().unwrap();
            if !reserved {
                net.switch_off(hold).unwrap();
            }
            let until = nine() + secs(60);
            let summary = drivers::run(
                &mut net,
                mode,
                Limits {
                    until: Some(until),
                    ..Limits::default()
                },
            )
            .unwrap();
            assert_eq!(net.now(), nine() + secs(20), "{case}: as far as it");
            let token = net.tokens(shelf.id()).next().unwrap().0;
            let stuck = match &summary.waiting {
                Some(Waiting::Launch(launch)) if reserved => {
                    assert_eq!(launch.transition, hold, "{case}");
                    launch.clock.clone().expect("the clock beside it")
                }
                Some(Waiting::Clock(clock)) if !reserved => clock.clone(),
                other => panic!("{case}: {other:?}"),
            };
            assert_eq!(
                (stuck.at, stuck.what, stuck.transition, stuck.name.as_str()),
                (nine() + secs(20), DueKind::Fire, carried_ring, "Carried"),
                "{case}: at the reading"
            );
            assert_eq!(
                stuck.path,
                [PathStep::Token {
                    place: shelf.id(),
                    token,
                    net: String::new()
                }],
                "{case}"
            );
            assert_eq!(
                stuck.words,
                format!(
                    "waits for the clock: transition \"Carried\" has been due to fire since {} (in \
                     the net of token {token} of place \"Shelf\")",
                    at(20)
                ),
                "{case}"
            );
            assert_eq!(net.waiting_at_rest(Some(until)), summary.waiting, "{case}");
            assert_eq!(net.waiting_at_rest(None), net.waiting(), "{case}");
            assert_eq!(
                net.waiting().is_some(),
                reserved,
                "{case}: nothing due later"
            );
        }
    }
}

/// `waiting_at_rest` is for the runner crate: it is hidden from the
/// documentation, and no document of the repository names it. A program
/// reads a run's `RunSummary::waiting`, or asks `Net::waiting`.
#[test]
fn what_a_run_at_rest_waits_for_is_asked_by_the_runner_and_hidden_from_the_documentation() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let read = |path: &str| {
        std::fs::read_to_string(root.join(path)).unwrap_or_else(|e| panic!("{path}: {e}"))
    };
    let source = read("src/waiting.rs");
    let declared = source
        .find("pub fn waiting_at_rest(")
        .expect("the runner's call is declared");
    assert!(
        source[..declared].trim_end().ends_with("#[doc(hidden)]"),
        "it is hidden from the documentation"
    );
    for document in ["../README.md", "../DESIGN.md", "../CHANGELOG.md"] {
        assert!(
            !read(document).contains("waiting_at_rest"),
            "{document} names it"
        );
    }
}

/// What a net waits for leaves out what a passive place's net has enabled,
/// since no run fires it (`rules/time.md` 20): while a firing reads the token
/// that carries it, and a timed transition not yet due. Under another
/// stepping rule both are told.
#[test]
fn what_a_passive_place_s_net_has_enabled_is_waited_for_by_nobody() {
    for stepping in [Stepping::Passive, Stepping::InnerFirst] {
        for timed in [false, true] {
            let mut inner = NetBuilder::new();
            let mut work = with_token(&mut inner, "Work");
            if timed {
                work.timing(Timing::after(secs(10)));
            }
            let gate = Gate::new();
            let held = gate.clone();
            let mut b = NetBuilder::new();
            b.clock(Clock::simulated(nine()));
            let shelf = b.place_nested::<Net>("Shelf");
            b.stepping(shelf, stepping);
            b.seed(shelf, [inner.build().unwrap()]);
            let look = b
                .transition(
                    "Look",
                    (ReadArc::new(shelf).named("net"),),
                    (),
                    move |_: &Net| held.pass(),
                )
                .id();
            let mut net = b.build().unwrap();
            let looking = (!timed).then(|| net.fire(look).unwrap().expect("named"));
            net.switch_off(look).unwrap();
            let waiting = net.waiting();
            match (stepping, timed) {
                (Stepping::Passive, _) => assert!(waiting.is_none(), "{waiting:?}"),
                (_, true) => assert!(matches!(waiting, Some(Waiting::Clock(_))), "{waiting:?}"),
                (_, false) => assert!(matches!(waiting, Some(Waiting::Held(_))), "{waiting:?}"),
            }
            gate.open();
            net.wait(looking.as_slice()).unwrap();
        }
    }
}
