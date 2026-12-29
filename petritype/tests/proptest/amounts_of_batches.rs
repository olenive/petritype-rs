//! Any story of batch firings and single ones at one quantitative place,
//! against a plain reckoning that tries each number of times: a batch firing
//! does its transition the most times that fit, with the tokens there are, and
//! moves that many times each amount at once; the number is what landed work
//! and writes come to, and at rest it never passes a limit.

use std::collections::BTreeMap;

use proptest::prelude::*;
use proptest::test_runner::TestCaseError;

use petritype::control::Value;
use petritype::{
    AnyAmount, Event, FiringId, Lent, Net, NetBuilder, Outcome, PlaceRef, QuantityRef, TakeArc,
    TransitionBuilder, TransitionId,
};

use crate::common::seeded;

/// What a transition does at the place: what one time takes, puts and reads, 0
/// for no such arc; the least of its survey and the amount of its inhibitor
/// arc; whether each time takes an order; and the least and the most of its
/// batch, `None` for one that does not fire in batches.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Move {
    pub(crate) take: i64,
    pub(crate) put: i64,
    pub(crate) read: i64,
    pub(crate) at_least: Option<i64>,
    pub(crate) full: Option<i64>,
    pub(crate) order: bool,
    pub(crate) batch: Option<(i64, Option<i64>)>,
}

impl Move {
    fn least(&self) -> i64 {
        self.batch.map_or(1, |(least, _)| least)
    }

    /// Whether the net builds with it: it takes something to count its times
    /// by, and its least could be done at a place of these limits.
    pub(crate) fn builds(&self, minimum: i64, capacity: Option<i64>) -> bool {
        let take = self.least() * self.take;
        let least = self.at_least.unwrap_or(0).max(0);
        (self.take > 0 || self.order)
            && capacity.is_none_or(|capacity| {
                self.read <= capacity
                    && take + self.read + least <= capacity
                    && take.max(self.least() * self.put) <= capacity - minimum
            })
    }
}

pub(crate) fn moves() -> impl Strategy<Value = Vec<Move>> {
    let one = (
        (0..=4_i64, 0..=4_i64, 0..=6_i64),
        prop::option::of(-9..=9_i64),
        prop::option::of(1..=20_i64),
        any::<bool>(),
        prop::option::of((1..=3_i64, prop::option::of(3..=6_i64))),
    );
    let one = one.prop_map(|((take, put, read), at_least, full, order, batch)| Move {
        take,
        put,
        read,
        at_least,
        full,
        order,
        batch,
    });
    prop::collection::vec(one, 1..=3)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Act {
    Reserve,
    Land,
    Cancel,
    Add,
    Order,
}

pub(crate) fn acts() -> impl Strategy<Value = Vec<(Act, i64)>> {
    use Act::{Add, Cancel, Land, Order, Reserve};
    let act = prop::sample::select(vec![Reserve, Reserve, Land, Cancel, Add, Order]);
    prop::collection::vec((act, 0..=20_i64), 0..=14)
}

/// What one firing under way does, all its times together, with its transition.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Running {
    pub(crate) at: usize,
    pub(crate) take: i64,
    pub(crate) put: i64,
    pub(crate) read: i64,
    pub(crate) orders: i64,
}

/// The place and the orders as a reckoning keeps them.
#[derive(Debug, Clone)]
pub(crate) struct Plain {
    pub(crate) present: i64,
    pub(crate) minimum: i64,
    pub(crate) capacity: Option<i64>,
    pub(crate) orders: i64,
    pub(crate) under_way: BTreeMap<u64, Running>,
}

impl Plain {
    /// The room the firings under way keep, with what they took.
    pub(crate) fn held(&self) -> i64 {
        self.under_way.values().map(|it| it.take.max(it.put)).sum()
    }

    pub(crate) fn running(&self, at: usize) -> usize {
        self.under_way.values().filter(|it| it.at == at).count()
    }

    /// The most times `each` may be done as one firing, each number of times
    /// tried, 0 for none.
    pub(crate) fn most_times(&self, each: Move) -> i64 {
        let met = each.full.is_none_or(|full| self.present < full);
        if !met || each.read > 0 && self.present < each.read {
            return 0;
        }
        // Nothing reads less than 1, so 0 is for no read.
        let reading = self.under_way.values().map(|it| it.read).max().unwrap_or(0);
        let floors = [reading, each.read].into_iter().filter(|read| *read > 0);
        let floor = floors.fold(self.minimum, i64::max);
        let fits = |times: i64| {
            let left = self.present - times * each.take;
            let room = |most| left + self.held() + times * each.put <= most;
            (each.take == 0 || left >= floor)
                && each.at_least.is_none_or(|least| left - each.read >= least)
                && (each.put == 0 || self.capacity.is_none_or(room))
                && (!each.order || times <= self.orders)
        };
        let most = each.batch.map_or(1, |(_, most)| most.unwrap_or(400));
        let mut times = (each.least()..=most).rev();
        times.find(|&times| fits(times)).unwrap_or(0)
    }

    pub(crate) fn start(&mut self, id: u64, each: Move, at: usize, times: i64) {
        let running = Running {
            at,
            take: times * each.take,
            put: times * each.put,
            read: each.read,
            orders: times * i64::from(each.order),
        };
        self.present -= running.take;
        self.orders -= running.orders;
        self.under_way.insert(id, running);
    }

    /// The enabling degree of the transition at `at`, counted one by one.
    pub(crate) fn degree(&self, each: Move, at: usize) -> usize {
        let mut ahead = self.clone();
        let more = 0..3 - self.running(at);
        more.take_while(|&more| {
            let times = ahead.most_times(each);
            if times > 0 {
                ahead.start(u64::MAX - more as u64, each, at, times);
            }
            times > 0
        })
        .count()
    }
}

/// The times and the amounts that the one event since the last call, a
/// reservation, tells, with how many tokens.
pub(crate) fn reserved(net: &mut Net) -> (Option<u64>, Vec<AnyAmount>, usize) {
    let told: Vec<Event> = net.drain_events().collect();
    let [
        Event::Reserved {
            times,
            amounts,
            tokens,
            ..
        },
    ] = &told[..]
    else {
        panic!("other events: {told:?}");
    };
    let amounts = amounts.iter().map(|each| each.amount).collect();
    (*times, amounts, tokens.len())
}

/// The story at a place of `$number`, `$n` making its number of a whole one.
macro_rules! story {
    ($number:ty, $any:expr, $n:expr, $minimum:expr, $span:expr, $start:expr, $moves:expr, $acts:expr) => {{
        let n: fn(i64) -> $number = $n;
        let capacity: Option<i64> = $span.map(|span: i64| $minimum + span);
        let all: &[Move] = $moves;
        let builds = |each: &&Move| each.builds($minimum, capacity);
        let moves: Vec<Move> = all.iter().filter(builds).copied().collect();
        let mut plain = Plain {
            present: capacity.map_or($start, |capacity| capacity.min($start)),
            minimum: $minimum,
            capacity,
            orders: 6,
            under_way: BTreeMap::new(),
        };
        let mut b = NetBuilder::new();
        b.exposed();
        let vat = b.quantitative_place::<$number>("Vat");
        b.seed_amount(vat, n(plain.present));
        b.minimum(vat, n($minimum));
        if let Some(capacity) = capacity {
            b.capacity(vat, n(capacity));
        }
        let orders: PlaceRef<u32> = b.place("Orders");
        b.seed(orders, 0..6);
        fn arcs(
            pump: &mut TransitionBuilder<'_>,
            vat: QuantityRef<$number>,
            each: &Move,
            n: fn(i64) -> $number,
        ) -> TransitionId {
            pump.waits_for_launch().auto_concurrency(3).inline();
            if each.take > 0 {
                pump.amount_arc(vat.take(n(each.take)).named("take"));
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
            if each.put > 0 {
                pump.amount_arc(vat.put(n(each.put)).named("put"));
            }
            if let Some((least, most)) = each.batch {
                pump.batch_at_least(least as u64);
                most.map(|most| pump.batch_at_most(most as u64));
            }
            pump.id()
        }
        let mut pumps = Vec::new();
        for (at, each) in moves.iter().enumerate() {
            let name = format!("T{at}");
            pumps.push(if each.order {
                let order = TakeArc::new(orders).list_of(1).named("order");
                let mut ship = b.transition(name, (order,), (), |_: Vec<Lent<u32>>| ());
                arcs(&mut ship, vat, each, n)
            } else {
                arcs(&mut b.transition(name, (), (), || ()), vat, each, n)
            });
        }
        let mut net = b.build().expect("every amount could fit");
        net.record_events(true);
        for &(act, which) in $acts {
            match act {
                Act::Reserve => {
                    let Some(at) = (which as usize).checked_rem(moves.len()) else {
                        continue;
                    };
                    let each = moves[at];
                    let times = if plain.running(at) < 3 {
                        plain.most_times(each)
                    } else {
                        0
                    };
                    let degree = net.transition_status(pumps[at]).unwrap().enabling_degree;
                    prop_assert_eq!(degree > 0, times > 0);
                    if times == 0 {
                        continue;
                    }
                    let _ = net.drain_events().count();
                    let firing = net.fire(pumps[at]).expect("it fits").expect("a named fire");
                    let (told, amounts, _) = reserved(&mut net);
                    prop_assert_eq!(told, each.batch.map(|_| times as u64));
                    let whole = [times * each.take, each.read, times * each.put];
                    let whole = whole.into_iter().filter(|amount| *amount > 0);
                    let whole: Vec<AnyAmount> = whole.map(|amount| $any(n(amount))).collect();
                    prop_assert_eq!(amounts, whole);
                    plain.start(firing.id().get(), each, at, times);
                }
                Act::Land | Act::Cancel => {
                    let ids: Vec<u64> = plain.under_way.keys().copied().collect();
                    let Some(&id) = ids.get(which as usize % ids.len().max(1)) else {
                        continue;
                    };
                    let running = plain.under_way.remove(&id).expect("it is under way");
                    let firing = FiringId::new(id);
                    if act == Act::Cancel {
                        net.cancel(firing).expect("it is reserved");
                        plain.present += running.take;
                        plain.orders += running.orders;
                    } else {
                        let launched = net.launch(firing, Value::None).expect("it is reserved");
                        let landed = matches!(launched.outcome(), Some(Outcome::Landed { .. }));
                        prop_assert!(landed);
                        plain.present += running.put;
                    }
                }
                Act::Add => {
                    let after = plain.present + plain.held() + which + 1;
                    if capacity.is_none_or(|capacity| after <= capacity) {
                        net.add_amount(vat, n(which + 1)).expect("it has room");
                        plain.present += which + 1;
                    }
                }
                Act::Order => {
                    net.put(orders, 9);
                    plain.orders += 1;
                }
            }
            let level = net.level(vat);
            let out: i64 = plain.under_way.values().map(|it| it.take).sum();
            prop_assert_eq!((level.amount, level.out), (n(plain.present), n(out)));
            let coming = capacity.map_or(0, |_| plain.held() - out);
            prop_assert_eq!(level.coming, n(coming));
            for (at, &pump) in pumps.iter().enumerate() {
                let degree = net.transition_status(pump).unwrap().enabling_degree;
                prop_assert_eq!(degree as usize, plain.degree(moves[at], at));
            }
        }
    }};
}

/// A batch of real amounts, against each number of times tried.
fn at_rest(
    (take, put): (f64, f64),
    tolerance: Option<f64>,
    least: u32,
) -> Result<(), TestCaseError> {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    b.seed_amount(vat, 4.2);
    b.minimum(vat, 0.1);
    let tank = b.quantitative_place::<f64>("Tank");
    b.seed_amount(tank, 0.3);
    b.capacity(tank, 5.1);
    if let Some(tolerance) = tolerance {
        b.absolute_tolerance(vat, tolerance);
        b.absolute_tolerance(tank, tolerance);
    }
    let pour = b
        .transition_no_function("Pour")
        .amount_arc(vat.take(take).named("take"))
        .amount_arc(tank.put(put).named("put"))
        .batch_at_least(least.into())
        .id();
    let mut net = b.build().expect("its least could fit");
    // One part in a thousand million of the largest number that is compared, and
    // one time's amount is more than that and the tolerance.
    let near = |largest: f64| tolerance.unwrap_or(0.0) + 1e-9 * largest;
    let (available, room) = (4.2 - 0.1, 5.1 - 0.3);
    let fits = |times: &u32| {
        let (takes, puts) = (f64::from(*times) * take, f64::from(*times) * put);
        takes - available <= near(takes.max(4.2)) && puts - room <= near(puts.max(5.1))
    };
    let times = (0..200).filter(fits).max().expect("0 fits");
    if times < least {
        prop_assert!(!net.transition_status(pour).unwrap().enabled);
        return Ok(());
    }
    net.record_events(true);
    net.fire(pour).expect("it fits");
    let told = net.drain_events().next();
    let is_it =
        matches!(told, Some(Event::Launched { times: Some(told), .. }) if told == u64::from(times));
    prop_assert!(is_it, "{} times, and it told {:?}", times, told);
    let (vat, tank) = (net.level(vat).amount, net.level(tank).amount);
    prop_assert!(0.1 <= vat && tank <= 5.1);
    let (times, near) = (f64::from(times), near(6.0));
    prop_assert!((vat - (4.2 - times * take)).abs() <= near + 1e-12);
    prop_assert!((tank - (0.3 + times * put)).abs() <= near + 1e-12);
    Ok(())
}

/// `Stir` takes an order and `take` of the full `Mix` a time, and puts `put`
/// there: its enabling degree is the number of firings that start.
fn stirred(
    (take, put, full): (f64, f64, f64),
    waiting: u32,
    least: u32,
) -> Result<(), TestCaseError> {
    if f64::from(least) * take.max(put) > full {
        return Ok(());
    }
    let mut b = NetBuilder::new();
    let mix = b.quantitative_place::<f64>("Mix");
    b.seed_amount(mix, full);
    b.capacity(mix, full);
    let orders = b.place::<u32>("Orders");
    b.seed(orders, 0..waiting);
    let order = TakeArc::new(orders).list_of(1).named("order");
    let stir = b
        .transition("Stir", (order,), (), |_: Vec<Lent<u32>>| ())
        .amount_arc(mix.take(take).named("old"))
        .amount_arc(mix.put(put).named("new"))
        .inline()
        .waits_for_launch()
        .auto_concurrency(9)
        .batch_at_least(least.into())
        .id();
    let mut net = b.build().expect("its least could fit");
    net.record_events(true);
    let degree = net.transition_status(stir).unwrap().enabling_degree;
    let mut started = Vec::new();
    while net.transition_status(stir).unwrap().enabling_degree > 0 {
        let _ = net.drain_events().count();
        started.push(net.fire(stir).unwrap().unwrap().id());
        let (times, _, tokens) = reserved(&mut net);
        prop_assert_eq!(times, Some(tokens as u64));
        prop_assert!(times >= Some(u64::from(least)));
        prop_assert!(net.level(mix).amount >= 0.0);
        prop_assert!(started.len() <= 9);
    }
    prop_assert_eq!(started.len(), degree as usize);
    for firing in started {
        let launched = net.launch(firing, Value::None).unwrap();
        let landed = matches!(launched.outcome(), Some(Outcome::Landed { .. }));
        prop_assert!(landed);
        prop_assert!((0.0..=full).contains(&net.level(mix).amount));
    }
    Ok(())
}

proptest! {
    #![proptest_config(seeded(256))]

    #[test]
    fn any_story_of_batch_firings_is_that_of_a_plain_reckoning(
        real in any::<bool>(),
        minimum in -20..=5_i64,
        span in prop::option::of(9..=30_i64),
        start in -20..=25_i64,
        moves in moves(),
        acts in acts(),
    ) {
        if real {
            // Eighths, which an `f64` holds exactly.
            let eighths = |units| units as f64 / 8.0;
            story!(f64, AnyAmount::Real, eighths, minimum, span, start, &moves, &acts);
        } else {
            story!(i64, AnyAmount::Whole, |units| units, minimum, span, start, &moves, &acts);
        }
    }

    #[test]
    fn a_batch_of_real_amounts_never_passes_a_limit_and_fits_no_more_times(
        take in 0.05..=1.0_f64,
        put in 0.05..=1.0_f64,
        tolerance in prop::option::of(1e-9..1e-3_f64),
        least in 1..=3_u32,
    ) {
        at_rest((take, put), tolerance, least)?;
    }

    #[test]
    fn where_rounding_lets_more_times_fit_and_not_fewer_the_degree_is_the_firings_that_start(
        take in prop::sample::select(vec![0.1, 0.2, 0.3, 0.7]),
        put in prop::sample::select(vec![0.1, 0.2, 0.3]),
        waiting in 1..=9_u32,
        least in 1..=2_u32,
        full in prop::sample::select(vec![0.9, 2.1, 2.3, 4.7]),
    ) {
        stirred((take, put, full), waiting, least)?;
    }
}
