//! Any story of reservations, landings, failures and writes at a quantitative
//! place, against a plain reckoning: what may start starts and nothing else, no
//! take and no write leaves less than a firing reads, the number is what landed
//! work and writes come to, and at rest it never passes a limit.

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};

use proptest::prelude::*;
use proptest::test_runner::TestCaseError;

use petritype::control::Value;
use petritype::{AskFiring, FiringId, FiringInfo, NetBuilder, NetError};

use crate::common::seeded;

/// What a story does next, by a number that says to which.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    Reserve,
    Land,
    Cancel,
    Fail,
    Add,
    Remove,
    Set,
}

fn acts() -> impl Strategy<Value = Vec<(Act, i64)>> {
    use Act::{Add, Cancel, Fail, Land, Remove, Reserve, Set};
    let act = prop::sample::select(vec![Reserve, Reserve, Land, Cancel, Fail, Add, Remove, Set]);
    prop::collection::vec((act, 0..=20_i64), 0..=16)
}

/// What a transition does at the place: what it takes, puts and reads, 0 for no
/// such arc, the least of its survey and the amount of its inhibitor arc.
#[derive(Debug, Clone, Copy)]
struct Move {
    take: i64,
    put: i64,
    read: i64,
    at_least: Option<i64>,
    full: Option<i64>,
}

impl Move {
    /// Whether some firing could do it at a place of this capacity: the build
    /// refuses what none could.
    fn could_fit(&self, capacity: i64) -> bool {
        let least = self.at_least.unwrap_or(0).max(0);
        self.read <= capacity && self.take + self.read + least <= capacity
    }
}

fn moves() -> impl Strategy<Value = Vec<Move>> {
    let amounts = (0..=9_i64, 0..=9_i64, 0..=9_i64);
    let one = (
        amounts,
        prop::option::of(-9..=9_i64),
        prop::option::of(1..=20_i64),
    );
    let one = one.prop_map(|((take, put, read), at_least, full)| Move {
        take,
        put,
        read,
        at_least,
        full,
    });
    prop::collection::vec(one, 1..=3)
}

/// The place as a reckoning keeps it: what is present, and what each firing
/// under way does there, with its transition, by its id.
#[derive(Debug, Clone)]
struct Plain {
    present: i64,
    minimum: i64,
    capacity: Option<i64>,
    under_way: BTreeMap<u64, (Move, usize)>,
}

impl Plain {
    fn out(&self) -> i64 {
        self.under_way.values().map(|(each, _)| each.take).sum()
    }

    fn coming(&self) -> i64 {
        let coming = |(each, _): &(Move, usize)| (each.put - each.take).max(0);
        self.under_way.values().map(coming).sum()
    }

    /// The most a firing under way reads, 0 for none: no arc reads 0.
    fn reading(&self) -> i64 {
        let reads = self.under_way.values().map(|(each, _)| each.read);
        reads.max().unwrap_or(0)
    }

    /// The firing that reads the most, the lowest id of several.
    fn reads_most(&self) -> Option<u64> {
        let most = self.reading();
        let mut firings = self.under_way.iter();
        firings.find_map(|(id, (each, _))| (each.read == most).then_some(*id))
    }

    /// Whether the arcs that move nothing are met, and the take leaves its own
    /// firing's read.
    fn met(&self, each: Move) -> bool {
        let left = self.present - each.take;
        (each.read == 0 || left >= each.read)
            && each.at_least.is_none_or(|least| left - each.read >= least)
            && each.full.is_none_or(|full| self.present < full)
    }

    fn leaves_what_is_read(&self, take: i64) -> bool {
        take == 0 || self.reading() == 0 || self.present - take >= self.reading()
    }

    fn fits(&self, Move { take, put, .. }: Move) -> bool {
        if take > 0 && self.present - take < self.minimum {
            return false;
        }
        let held = self.present + self.out() + self.coming();
        put == 0 || self.capacity.is_none_or(|most| held - take + put <= most)
    }

    fn running(&self, at: usize) -> usize {
        self.under_way.values().filter(|each| each.1 == at).count()
    }

    fn start(&mut self, id: u64, each: Move, at: usize) {
        self.present -= each.take;
        self.under_way.insert(id, (each, at));
    }

    /// The enabling degree of the transition at `at`, counted one by one.
    fn degree(&self, each: Move, at: usize) -> usize {
        let mut ahead = self.clone();
        let room = 4 - self.running(at);
        (0..room)
            .take_while(|&more| {
                let fits =
                    ahead.met(each) && ahead.fits(each) && ahead.leaves_what_is_read(each.take);
                if fits {
                    ahead.start(u64::MAX - more as u64, each, at);
                }
                fits
            })
            .count()
    }
}

/// Which reason a write is refused for.
fn reason(refused: &NetError) -> &'static str {
    match refused {
        NetError::AmountPastCapacity { .. } => "full",
        NetError::AmountBelowMinimum { .. } => "low",
        NetError::AmountBeingRead { .. } => "read",
        other => panic!("another refusal: {other}"),
    }
}

/// The story at a place of `$number`, `$n` making its number of a whole one.
macro_rules! story {
    ($number:ty, $n:expr, $minimum:expr, $span:expr, $start:expr, $moves:expr, $acts:expr) => {{
        let n: fn(i64) -> $number = $n;
        let (moves, minimum): (&[Move], i64) = ($moves, $minimum);
        let capacity: Option<i64> = $span.map(|span: i64| minimum + span);
        let could = |each: &&Move| capacity.is_none_or(|capacity| each.could_fit(capacity));
        let moves: Vec<Move> = moves.iter().filter(could).copied().collect();
        let mut plain = Plain {
            present: capacity.map_or($start, |capacity| capacity.min($start)),
            minimum,
            capacity,
            under_way: BTreeMap::new(),
        };
        let fails: Arc<Mutex<HashSet<FiringId>>> = Arc::default();
        let mut b = NetBuilder::new();
        b.exposed();
        let vat = b.quantitative_place::<$number>("Vat");
        b.seed_amount(vat, n(plain.present));
        b.minimum(vat, n(minimum));
        if let Some(capacity) = capacity {
            b.capacity(vat, n(capacity));
        }
        let mut pumps = Vec::new();
        for (at, each) in moves.iter().enumerate() {
            let fails = Arc::clone(&fails);
            let pump = move |firing: FiringInfo| {
                if fails.lock().unwrap().contains(&firing.id()) {
                    return Err(std::io::Error::other("the pump is blocked"));
                }
                Ok(())
            };
            let mut pump = b.transition(format!("T{at}"), (AskFiring,), (), pump);
            pump.waits_for_launch().auto_concurrency(4).inline();
            if each.take > 0 {
                pump.amount_arc(vat.take(n(each.take)).named("take"));
            }
            if each.put > 0 {
                pump.amount_arc(vat.put(n(each.put)).named("put"));
            }
            if each.read > 0 {
                pump.amount_arc(vat.read(n(each.read)).named("read"));
            }
            if let Some(at_least) = each.at_least {
                pump.amount_arc(vat.survey().at_least(n(at_least)).named("rest"));
            }
            if let Some(full) = each.full {
                pump.amount_arc(vat.inhibit_from(n(full)).named("full"));
            }
            pumps.push(pump.id());
        }
        let mut net = b.build().expect("every amount could fit");
        for &(act, which) in $acts {
            match act {
                Act::Reserve => {
                    let Some(at) = (which as usize).checked_rem(moves.len()) else {
                        continue;
                    };
                    let each = moves[at];
                    let status = net.transition_status(pumps[at]).unwrap();
                    let fired = net.fire(pumps[at]);
                    let may = plain.met(each) && plain.fits(each) && plain.running(at) < 4;
                    prop_assert_eq!(status.enabled, may);
                    if may && !plain.leaves_what_is_read(each.take) {
                        prop_assert_eq!(status.enabling_degree, 0, "it waits");
                        let Err(NetError::AmountBeingRead { read_by, .. }) = fired else {
                            panic!("a take that waits for a read is refused so");
                        };
                        prop_assert_eq!(read_by.firing.map(FiringId::get), plain.reads_most());
                    } else if may {
                        let firing = fired.expect("it fits").expect("a named fire");
                        plain.start(firing.id().get(), each, at);
                        prop_assert!(
                            each.take == 0
                                || plain.reading() == 0
                                || plain.present >= plain.reading()
                        );
                    } else {
                        let refused = matches!(fired, Err(NetError::NotEnabled { .. }));
                        prop_assert!(refused, "it does not fit");
                    }
                }
                Act::Land | Act::Cancel | Act::Fail => {
                    let ids: Vec<u64> = plain.under_way.keys().copied().collect();
                    let Some(&id) = ids.get(which as usize % ids.len().max(1)) else {
                        continue;
                    };
                    let (Move { take, put, .. }, _) =
                        plain.under_way.remove(&id).expect("it is under way");
                    let firing = FiringId::new(id);
                    if act == Act::Cancel {
                        net.cancel(firing).expect("it is reserved");
                    } else {
                        if act == Act::Fail {
                            fails.lock().unwrap().insert(firing);
                        }
                        net.launch(firing, Value::None).expect("it is reserved");
                    }
                    plain.present += if act == Act::Land { put } else { take };
                }
                Act::Add | Act::Remove | Act::Set => {
                    let value = if act == Act::Set {
                        which - 5
                    } else {
                        which + 1
                    };
                    let (before, held) = (plain.present, plain.out() + plain.coming());
                    let (after, written) = match act {
                        Act::Add => (before + value, net.add_amount(vat, n(value))),
                        Act::Remove => (before - value, net.remove_amount(vat, n(value))),
                        _ => (value, net.set_amount(vat, n(value))),
                    };
                    let passes = capacity.is_some_and(|capacity| after + held > capacity);
                    let full = act != Act::Remove && passes;
                    let low = after < minimum && after < before;
                    let reading = plain.reading();
                    let read =
                        reading > 0 && (act == Act::Set || act == Act::Remove && after < reading);
                    let told: Vec<&str> = written.as_ref().err().map_or(Vec::new(), |refused| {
                        refused.reasons().map(reason).collect()
                    });
                    let reasons = [("full", full), ("low", low), ("read", read)];
                    let reasons = reasons.into_iter().filter(|(_, holds)| *holds);
                    let reasons: Vec<&str> = reasons.map(|(reason, _)| reason).collect();
                    prop_assert_eq!(told, reasons, "every reason");
                    if written.is_ok() {
                        plain.present = after;
                    }
                }
            }
            let level = net.level(vat);
            prop_assert_eq!(
                (level.amount, level.out),
                (n(plain.present), n(plain.out()))
            );
            let coming = capacity.map_or(0, |_| plain.coming());
            prop_assert_eq!(level.coming, n(coming));
            let reading = Some(plain.reading()).filter(|reading| *reading > 0);
            prop_assert_eq!(level.reading, reading.map(n));
            for (at, &pump) in pumps.iter().enumerate() {
                let degree = net.transition_status(pump).unwrap().enabling_degree;
                prop_assert_eq!(degree as usize, plain.degree(moves[at], at));
            }
        }
        // What is left ends, and the number at rest is within its limits but
        // where it began or was set below the minimum.
        let _ = net.cancel_in_flight();
        plain.present += plain.out();
        let level = net.level(vat);
        prop_assert_eq!(
            (level.amount, level.out, level.coming),
            (n(plain.present), n(0), n(0))
        );
        prop_assert!(
            level
                .capacity
                .is_none_or(|capacity| level.amount <= capacity)
        );
    }};
}

/// A real as a whole number of `2^-70`, exactly: every one of these tests is
/// a multiple of that.
fn exact(real: f64) -> i128 {
    (real * 2_f64.powi(70)) as i128
}

/// Takes and puts of any reals, landed in any order.
fn at_rest(
    (take, put, times): (f64, f64, usize),
    tolerance: Option<f64>,
    order: &[prop::sample::Index],
) -> Result<(), TestCaseError> {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    b.seed_amount(vat, 2.0);
    b.minimum(vat, 0.1);
    b.capacity(vat, 2.3);
    if let Some(tolerance) = tolerance {
        b.tolerance(vat, tolerance);
    }
    let [drain, fill] = [vat.take(take), vat.put(put)].map(|arc| {
        let name = format!("{arc:?}");
        let mut pump = b.transition(name, (), (), || ());
        pump.waits_for_launch()
            .auto_concurrency(times as u32)
            .inline();
        pump.amount_arc(arc.named("arc")).id()
    });
    let mut net = b.build().expect("both could fit");
    let (mut sum, mut waiting) = (exact(2.0), Vec::new());
    for _ in 0..times {
        for (pump, moved) in [(drain, -exact(take)), (fill, exact(put))] {
            if net.transition_status(pump).unwrap().enabled {
                waiting.push(net.fire(pump).unwrap().unwrap().id());
                sum += moved;
            }
        }
    }
    let landed = waiting.len();
    for at in order.iter().cycle() {
        if waiting.is_empty() {
            break;
        }
        let firing = waiting.swap_remove(at.index(waiting.len()));
        net.launch(firing, Value::None).unwrap();
        let level = net.level(vat);
        prop_assert!(level.amount + level.out <= 2.3 + 1e-9);
    }
    let level = net.level(vat);
    prop_assert_eq!((level.out, level.coming), (0.0, 0.0));
    prop_assert!((0.1..=2.3).contains(&level.amount));
    let off = (exact(level.amount) - sum).unsigned_abs() as f64 / 2_f64.powi(70);
    let allowed = (tolerance.unwrap_or(0.0) + 1e-12) * (landed + 1) as f64;
    prop_assert!(off <= allowed, "{} off, {} allowed", off, allowed);
    Ok(())
}

proptest! {
    #![proptest_config(seeded(256))]

    #[test]
    fn any_story_is_that_of_a_plain_reckoning(
        real in any::<bool>(),
        minimum in -20..=5_i64,
        span in prop::option::of(9..=30_i64),
        start in -25..=20_i64,
        moves in moves(),
        acts in acts(),
    ) {
        if real {
            // Eighths, which an `f64` holds exactly.
            story!(f64, |units| units as f64 / 8.0, minimum, span, start, &moves, &acts);
        } else {
            story!(i64, |units| units, minimum, span, start, &moves, &acts);
        }
    }

    #[test]
    fn a_real_at_rest_never_passes_a_limit_and_is_what_exact_sums_give_but_for_rounding(
        (take, put, times) in (0.01..1.0_f64, 0.01..1.0_f64, 1..=12_usize),
        tolerance in prop::option::of(1e-9..1e-3_f64),
        order in prop::collection::vec(any::<prop::sample::Index>(), 1..24),
    ) {
        at_rest((take, put, times), tolerance, &order)?;
    }
}
