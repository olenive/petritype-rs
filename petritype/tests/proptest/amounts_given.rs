//! Any story of firings whose amounts a binding function gives, a designer's,
//! one cut to the arcs' limits or "as much as fits", between two quantitative
//! places, against a plain reckoning: what may start starts and
//! nothing else, what holds a transition back is told, no firing ever moves an
//! amount outside a limit of its arcs, and the number at rest never passes a
//! place's.

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};

use proptest::prelude::*;
use proptest::test_runner::TestCaseError;

use petritype::control::Value;
use petritype::{
    AmountArc, AskFiring, BindingFunction, Event, FiringInfo, NetBuilder, NotEnabledReason, Outcome,
};

use crate::common::seeded;

/// The least of an arc, and its most.
type Limits = (i64, Option<i64>);

/// Who gives the amounts of a transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gives {
    /// A designer's function, which answers what the parameters say.
    Designer,
    /// The same, cut to the limits.
    Cut,
    /// "As much as fits", which gives `x` alone.
    Fits,
}

/// What a transition moves: the limits of the arc that takes `x` from `Vat`, of
/// the one that puts it into `Tank`, and of one that puts `y` back into `Vat`;
/// and what it reads in `Vat`, 0 for no such arc.
#[derive(Debug, Clone, Copy)]
struct Move {
    takes: Limits,
    puts: Limits,
    backs: Option<Limits>,
    read: i64,
    gives: Gives,
}

fn limits() -> impl Strategy<Value = Limits> {
    (0..=4_i64, prop::option::of(4..=9_i64))
}

fn moves() -> impl Strategy<Value = Vec<Move>> {
    let gives = prop::sample::select(vec![Gives::Designer, Gives::Cut, Gives::Fits]);
    let one = (
        limits(),
        limits(),
        prop::option::of(limits()),
        0..=6_i64,
        gives,
    );
    let one = one.prop_map(|(takes, puts, backs, read, gives)| Move {
        takes,
        puts,
        backs: backs.filter(|_| gives != Gives::Fits),
        read,
        gives,
    });
    prop::collection::vec(one, 1..=3)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    Fire,
    Land,
    Fail,
    /// Sets what is asked for `x`.
    Want,
    /// Sets what is asked for `y`.
    Back,
}

fn acts() -> impl Strategy<Value = Vec<(Act, i64)>> {
    use Act::{Back, Fail, Fire, Land, Want};
    let act = prop::sample::select(vec![Fire, Fire, Fire, Land, Land, Fail, Want, Back]);
    prop::collection::vec((act, 0..=12_i64), 6..=18)
}

/// What holds a transition back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Limit {
    AtMost,
    Minimum,
    Read,
    Room,
}

/// A firing under way: what it took from `Vat`, puts into `Tank` too and back,
/// what it reads and which transition it is of.
#[derive(Debug, Clone, Copy)]
struct Running {
    take: i64,
    back: i64,
    read: i64,
    of: usize,
}

/// The two places as a reckoning keeps them.
#[derive(Debug, Clone)]
struct Plain {
    vat: i64,
    tank: i64,
    minimum: i64,
    capacities: [Option<i64>; 2],
    under_way: BTreeMap<u64, Running>,
}

impl Plain {
    /// The room in each place, `None` for no capacity.
    fn room(&self) -> [Option<i64>; 2] {
        let firings = || self.under_way.values();
        let in_vat: i64 = firings()
            .map(|it| it.take + (it.back - it.take).max(0))
            .sum();
        let in_tank: i64 = firings().map(|it| it.take).sum();
        let held = [self.vat + in_vat, self.tank + in_tank];
        [0, 1].map(|at| Some((self.capacities[at]? - held[at]).max(0)))
    }

    /// The most a firing under way reads, `None` where none does.
    fn reading(&self) -> Option<i64> {
        let reads = self.under_way.values().map(|it| it.read);
        reads.filter(|read| *read > 0).max()
    }

    /// What is present in `Vat` above `floor`.
    fn above(&self, floor: i64) -> i64 {
        (self.vat - floor).max(0)
    }

    /// What a firing of `of` started now would move, `want` and `back` being
    /// asked, and what limit holds it back.
    fn judged(&self, of: &Move, want: i64, back: i64) -> (Option<(i64, i64)>, Option<Limit>) {
        let most = |limits: Limits| limits.1.unwrap_or(99);
        let shared = most(of.takes).min(most(of.puts));
        let (want, back) = match of.gives {
            Gives::Designer => (want, back),
            Gives::Cut => (want.min(shared), back.min(of.backs.map_or(99, most))),
            Gives::Fits => {
                let read =
                    self.reading()
                        .unwrap_or(-99)
                        .max(if of.read > 0 { of.read } else { -99 });
                let available = self.above(self.minimum.max(read));
                let room = self.room()[1].unwrap_or(99);
                let (fits, least) = (available.min(room).min(shared), of.takes.0.max(of.puts.0));
                if fits < least {
                    // What the least lacks holds it back.
                    let lacking = Move {
                        gives: Gives::Designer,
                        ..*of
                    };
                    return (None, self.judged(&lacking, least, back).1);
                }
                (fits, back)
            }
        };
        let back = of.backs.map_or(0, |_| back);
        let mut arcs = vec![(want, of.takes), (want, of.puts)];
        arcs.extend(of.backs.map(|limits| (back, limits)));
        let unread = of.read > 0 && self.vat < of.read;
        if unread || arcs.iter().any(|(amount, (least, _))| amount < least) || want + back == 0 {
            return (None, None);
        }
        let past = |(amount, (_, most)): &(i64, Limits)| most.is_some_and(|most| *amount > most);
        if arcs.iter().any(past) {
            return (None, Some(Limit::AtMost));
        }
        if want > self.above(self.minimum) {
            return (None, Some(Limit::Minimum));
        }
        if of.read > 0 && want > self.above(of.read) {
            return (None, None);
        }
        if self.reading().is_some_and(|read| want > self.above(read)) {
            return (None, Some(Limit::Read));
        }
        let [vat, tank] = self.room();
        if tank.is_some_and(|room| want > room) || vat.is_some_and(|room| back - want > room) {
            return (None, Some(Limit::Room));
        }
        (Some((want, back)), None)
    }
}

fn limit_of(reason: &NotEnabledReason) -> Option<Limit> {
    Some(match reason {
        NotEnabledReason::AmountAtMost { .. } => Limit::AtMost,
        NotEnabledReason::AmountKeepsMinimum { .. } => Limit::Minimum,
        NotEnabledReason::AmountRead { .. } => Limit::Read,
        NotEnabledReason::NoRoomForAmount { .. } => Limit::Room,
        _ => return None,
    })
}

/// The moves a net may declare with these limits of `Vat`.
fn lawful(moves: &[Move], minimum: i64, capacity: Option<i64>) -> Vec<Move> {
    let most = |limits: Limits| limits.1.unwrap_or(99);
    let lawful = |of: &&Move| {
        let shared = of.takes.0.max(of.puts.0) <= most(of.takes).min(most(of.puts));
        let largest = of
            .takes
            .1
            .max(of.backs.and_then(|back| back.1))
            .unwrap_or(0);
        shared && capacity.is_none_or(|most| of.read <= most && largest <= most - minimum)
    };
    moves.iter().filter(lawful).copied().collect()
}

macro_rules! story {
    ($number:ty, $units:expr, $minimum:expr, $start:expr, $capacities:expr, $moves:expr, $acts:expr) => {{
        // Exact in a float.
        let units = |of: i64| -> $number { $units(of) };
        let capacities: [Option<i64>; 2] = $capacities;
        let start = capacities[0].map_or($start, |most: i64| most.min($start));
        let moves: Vec<Move> = lawful($moves, $minimum, capacities[0]);
        let fails: Arc<Mutex<HashSet<u64>>> = Arc::default();
        let mut b = NetBuilder::new();
        b.exposed();
        let vat = b.quantitative_place::<$number>("Vat");
        b.seed_amount(vat, units(start));
        b.minimum(vat, units($minimum));
        let tank = b.quantitative_place::<$number>("Tank");
        for (place, capacity) in [vat, tank].into_iter().zip(capacities) {
            if let Some(capacity) = capacity {
                b.capacity(place, units(capacity));
            }
        }
        b.param("want", units(1));
        b.param("returns", units(0));
        let mut transitions = Vec::new();
        for (at, of) in moves.iter().enumerate() {
            let failing = Arc::clone(&fails);
            let pump = move |firing: FiringInfo| {
                if failing.lock().unwrap().contains(&firing.id().get()) {
                    return Err(std::io::Error::other("the pump is blocked"));
                }
                Ok(())
            };
            // The limits, on whichever arc.
            macro_rules! limited {
                ($arc:expr, $limits:expr) => {{
                    let (least, most): Limits = $limits;
                    let arc = $arc.at_least(units(least));
                    match most {
                        Some(most) => arc.at_most(units(most)),
                        None => arc,
                    }
                }};
            }
            let mut pour = b.transition(format!("T{at}"), (AskFiring,), (), pump);
            pour.inline()
                .waits_for_launch()
                .auto_concurrency(3)
                .amount_arc(limited!(vat.take_named("x"), of.takes).named("vat"))
                .amount_arc(limited!(tank.put_named("x"), of.puts).named("tank"));
            if of.read > 0 {
                pour.amount_arc(vat.read(units(of.read)).named("read"));
            }
            let name = format!("gives_{at}");
            let asks = ("vat", "want", "returns");
            let one = |_: &AmountArc<$number>, want: &$number, _: &$number| Some((*want,));
            let both =
                |_: &AmountArc<$number>, want: &$number, back: &$number| Some((*want, *back));
            let function = match (of.gives, of.backs) {
                (Gives::Designer, None) => BindingFunction::function(name, asks, ("x",), one),
                (Gives::Designer, Some(_)) => {
                    BindingFunction::function(name, asks, ("x", "y"), both)
                }
                (Gives::Cut, None) => BindingFunction::cut_to_limits(name, asks, ("x",), one),
                (Gives::Cut, Some(_)) => {
                    BindingFunction::cut_to_limits(name, asks, ("x", "y"), both)
                }
                (Gives::Fits, _) => BindingFunction::as_much_as_fits("x"),
            };
            if let Some(limits) = of.backs {
                pour.amount_arc(limited!(vat.put_named("y"), limits).named("back"));
            }
            pour.binding_function(function);
            transitions.push(pour.id());
        }
        let mut net = b.build().expect("each limit may be declared");
        net.record_events(true);
        let mut plain = Plain {
            vat: start,
            tank: 0,
            minimum: $minimum,
            capacities,
            under_way: BTreeMap::new(),
        };
        let (mut want, mut back) = (1_i64, 0_i64);
        let running =
            |plain: &Plain, of: usize| plain.under_way.values().filter(|it| it.of == of).count();
        for &(act, which) in $acts {
            let which_of = usize::try_from(which).unwrap();
            match act {
                Act::Want => {
                    net.set_param("want", units(which)).unwrap();
                    want = which;
                }
                Act::Back => {
                    net.set_param("returns", units(which)).unwrap();
                    back = which;
                }
                Act::Fire if moves.is_empty() => {}
                Act::Fire => {
                    let of = which_of % moves.len();
                    let (found, _) = plain.judged(&moves[of], want, back);
                    let Some((take, put)) = found.filter(|_| running(&plain, of) < 3) else {
                        let status = net.transition_status(transitions[of]).unwrap();
                        prop_assert!(!status.enabled);
                        continue;
                    };
                    let firing = net.fire(transitions[of]).unwrap().expect("reserved");
                    let read = moves[of].read;
                    let one = Running {
                        take,
                        back: put,
                        read,
                        of,
                    };
                    plain.under_way.insert(firing.id().get(), one);
                    plain.vat -= take;
                }
                Act::Land | Act::Fail => {
                    let ids: Vec<u64> = plain.under_way.keys().copied().collect();
                    let Some(&id) = ids.get(which_of % ids.len().max(1)) else {
                        continue;
                    };
                    let one = plain.under_way.remove(&id).unwrap();
                    if act == Act::Fail {
                        fails.lock().unwrap().insert(id);
                    }
                    let id = petritype::FiringId::new(id);
                    let launched = net.launch(id, Value::None).unwrap();
                    let landed = matches!(launched.outcome(), Some(Outcome::Landed { .. }));
                    prop_assert_eq!(landed, act == Act::Land);
                    plain.vat += if landed { one.back } else { one.take };
                    plain.tank += if landed { one.take } else { 0 };
                }
            }
            let out: i64 = plain.under_way.values().map(|it| it.take).sum();
            let (level, other) = (net.level(vat), net.level(tank));
            prop_assert_eq!((level.amount, level.out), (units(plain.vat), units(out)));
            prop_assert_eq!((other.amount, other.out), (units(plain.tank), units(0)));
            for (rest, capacity) in [plain.vat + out, plain.tank].into_iter().zip(capacities) {
                prop_assert!(capacity.is_none_or(|capacity| rest <= capacity));
            }
            prop_assert!(plain.vat >= start.min($minimum));
            for (of, each) in moves.iter().enumerate() {
                let already = running(&plain, of);
                let mut ahead = plain.clone();
                let (mut found, first) = ahead.judged(each, want, back);
                let mut degree = 0_u32;
                while let Some((take, put)) = found
                    && already + (degree as usize) < 3
                {
                    let one = Running {
                        take,
                        back: put,
                        read: each.read,
                        of,
                    };
                    ahead.under_way.insert(1_000_000 + u64::from(degree), one);
                    ahead.vat -= take;
                    degree += 1;
                    found = ahead.judged(each, want, back).0;
                }
                let status = net.transition_status(transitions[of]).unwrap();
                prop_assert_eq!(
                    (status.enabling_degree, status.enabled),
                    (degree, degree > 0)
                );
                let told = status.held_back.as_ref().and_then(limit_of);
                prop_assert_eq!(
                    told,
                    first.filter(|_| already < 3),
                    "{:?}",
                    status.held_back
                );
            }
        }
        for event in net.drain_events() {
            let (Event::Reserved {
                transition,
                amounts,
                ..
            }
            | Event::Landed {
                transition,
                amounts,
                ..
            }) = event
            else {
                continue;
            };
            let of = transitions.iter().position(|it| *it == transition).unwrap();
            for moved in amounts {
                let limits = match &*moved.arc {
                    "vat" => moves[of].takes,
                    "tank" => moves[of].puts,
                    "back" => moves[of].backs.unwrap(),
                    _ => continue,
                };
                let amount = moved.amount.to_string();
                let mut lawful = limits.0..=limits.1.unwrap_or(99);
                let within = lawful.any(|lawful| format!("{:?}", units(lawful)) == amount);
                prop_assert!(within, "{} moved {amount}, of {limits:?}", moved.arc);
            }
        }
        Ok::<(), TestCaseError>(())
    }};
}

#[allow(clippy::cast_precision_loss)]
fn eighths(units: i64) -> f64 {
    units as f64 / 8.0
}

proptest! {
    #![proptest_config(seeded(256))]

    #[test]
    fn any_story_is_that_of_a_plain_reckoning(
        real in any::<bool>(),
        minimum in -3..=3_i64,
        start in 0..=20_i64,
        vat in prop::option::of(12..=24_i64),
        tank in prop::option::of(9..=24_i64),
        moves in moves(),
        acts in acts(),
    ) {
        if real {
            story!(f64, eighths, minimum, start, [vat, tank], &moves, &acts)?;
        } else {
            story!(i64, std::convert::identity, minimum, start, [vat, tank], &moves, &acts)?;
        }
    }
}
