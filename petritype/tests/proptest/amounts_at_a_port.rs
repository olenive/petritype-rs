//! Any story of single and batch firings at a quantitative place that is a
//! port, some of its own net and some of the net around, against the plain
//! reckoning of one place for both: each firing is counted once whichever net
//! asks, and one of the net around holds the net inside still.

use std::collections::BTreeMap;

use proptest::prelude::*;

use petritype::control::Value;
use petritype::{
    FiringId, Lent, NetBuilder, NetError, Outcome, PlaceRef, QuantityRef, TakeArc,
    TransitionBuilder, TransitionId,
};

use crate::amounts_of_batches::{Act, Move, Plain, acts, moves, reserved};
use crate::common::seeded;

/// What tells a firing of the net around from one of the net inside in the
/// reckoning, whose ids each net numbers from 1.
const AROUND: u64 = 1 << 32;

/// The story at a port `Vat` of `$number`, `$n` making its number of a whole one;
/// `$around` says of each transition whether it is one of the net around.
macro_rules! story {
    ($number:ty, $n:expr, ($minimum:expr, $span:expr, $start:expr), $moves:expr, $acts:expr, $around:expr) => {{
        let n: fn(i64) -> $number = $n;
        let capacity: Option<i64> = $span.map(|span: i64| $minimum + span);
        let (all, around): (&[Move], &[bool]) = ($moves, $around);
        let sides = all.iter().copied().zip(around.iter().copied());
        let builds = |(each, _): &(Move, bool)| each.builds($minimum, capacity);
        let moves: Vec<(Move, bool)> = sides.filter(builds).collect();
        let mut plain = Plain {
            present: capacity.map_or($start, |capacity| capacity.min($start)),
            minimum: $minimum,
            capacity,
            orders: 0, // those of the net whose transition is asked about
            under_way: BTreeMap::new(),
        };
        let mut stocks = [6_i64; 2];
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
        // The transitions of one side, each with its index in `moves`.
        let side = |b: &mut NetBuilder, vat, orders: PlaceRef<u32>, outside: bool| {
            let mine = moves
                .iter()
                .enumerate()
                .filter(|(_, each)| each.1 == outside);
            let pumps: Vec<(usize, TransitionId)> = mine
                .map(|(at, (each, _))| {
                    let name = format!("T{at}");
                    let id = if each.order {
                        let order = (TakeArc::new(orders).list_of(1).named("order"),);
                        arcs(
                            &mut b.transition(name, order, (), |_: Vec<Lent<u32>>| ()),
                            vat,
                            each,
                            n,
                        )
                    } else {
                        arcs(&mut b.transition(name, (), (), || ()), vat, each, n)
                    };
                    (at, id)
                })
                .collect();
            pumps
        };
        let mut b = NetBuilder::new();
        b.exposed();
        let own = b.quantitative_place::<$number>("Vat");
        b.seed_amount(own, n(plain.present));
        b.minimum(own, n($minimum));
        if let Some(capacity) = capacity {
            b.capacity(own, n(capacity));
        }
        b.port(own);
        let orders = b.place::<u32>("Orders");
        b.seed(orders, 0..6);
        let mut pumps = side(&mut b, own, orders, false);
        let inner = b.build().expect("every amount could fit");
        let mut b = NetBuilder::new();
        b.exposed();
        let cellar = b.subnet_place("Cellar", inner);
        let vat = b.quantitative_port_of::<$number>(cellar, "Vat");
        let orders = b.place::<u32>("Orders");
        b.seed(orders, 0..6);
        pumps.extend(side(&mut b, vat, orders, true));
        let pumps: BTreeMap<usize, TransitionId> = pumps.into_iter().collect();
        let mut net = b.build().expect("every amount could fit");
        net.record_events(true);
        let cellar = cellar.id();
        // What `$does` does in the net that a transition is of; refused inside
        // while a firing of the net around holds it.
        macro_rules! on_its_side {
            ($outside:expr, |$net:ident| $does:expr) => {
                if $outside {
                    let $net = &mut net;
                    Ok($does)
                } else {
                    net.subnet_scope(cellar, |$net| {
                        $net.record_events(true);
                        $does
                    })
                }
            };
        }
        let holds = |at: usize| {
            let (each, outside) = moves[at];
            outside && (each.take + each.put + each.read > 0 || each.at_least.is_some())
        };
        for &(act, which) in $acts {
            let held = plain.under_way.values().any(|it| holds(it.at));
            match act {
                Act::Reserve => {
                    let Some(at) = (which as usize).checked_rem(moves.len()) else {
                        continue;
                    };
                    let ((each, outside), pump) = (moves[at], pumps[&at]);
                    if held && !outside {
                        let refused = net.subnet_scope(cellar, |_| ());
                        let refused = matches!(refused, Err(NetError::SubnetHeld { .. }));
                        prop_assert!(refused);
                        continue;
                    }
                    plain.orders = stocks[usize::from(outside)];
                    let room = plain.running(at) < 3;
                    let times = if room { plain.most_times(each) } else { 0 };
                    if times == 0 {
                        continue; // the degree after each act says so
                    }
                    let fired = on_its_side!(outside, |net| {
                        let _ = net.drain_events().count();
                        let firing = net.fire(pump).expect("it fits").expect("a named fire");
                        (firing.id().get(), reserved(net).0)
                    });
                    let (id, told) = fired.expect("nothing holds it");
                    prop_assert_eq!(told, each.batch.map(|_| times as u64));
                    let id = if outside { AROUND + id } else { id };
                    plain.start(id, each, at, times);
                    stocks[usize::from(outside)] = plain.orders;
                }
                Act::Land | Act::Cancel => {
                    let free = plain.under_way.keys().filter(|id| !held || **id > AROUND);
                    let free: Vec<u64> = free.copied().collect();
                    let Some(&id) = free.get(which as usize % free.len().max(1)) else {
                        continue;
                    };
                    let running = plain.under_way.remove(&id).expect("it is under way");
                    let (outside, firing) = (id > AROUND, FiringId::new(id % AROUND));
                    let landed = on_its_side!(outside, |net| if act == Act::Cancel {
                        net.cancel(firing).expect("it is reserved");
                        false
                    } else {
                        let launched = net.launch(firing, Value::None).expect("it is reserved");
                        matches!(launched.outcome(), Some(Outcome::Landed { .. }))
                    });
                    prop_assert_eq!(landed.expect("nothing holds it"), act == Act::Land);
                    if act == Act::Cancel {
                        plain.present += running.take;
                        stocks[usize::from(outside)] += running.orders;
                    } else {
                        plain.present += running.put;
                    }
                }
                Act::Add => {
                    let after = plain.present + plain.held() + which + 1;
                    let fits = capacity.is_none_or(|capacity| after <= capacity);
                    let added = net.add_amount(vat, n(which + 1));
                    prop_assert_eq!(added.is_ok(), fits && !held);
                    if added.is_ok() {
                        plain.present += which + 1;
                    }
                }
                Act::Order => {
                    net.put(orders, 9);
                    stocks[1] += 1;
                }
            }
            let inner = net.subnet(cellar).expect("the cellar");
            let level = net.level(vat);
            prop_assert_eq!(level, inner.level(own));
            let out: i64 = plain.under_way.values().map(|it| it.take).sum();
            prop_assert_eq!((level.amount, level.out), (n(plain.present), n(out)));
            let coming = capacity.map_or(0, |_| plain.held() - out);
            prop_assert_eq!(level.coming, n(coming));
            for (at, &(each, outside)) in moves.iter().enumerate() {
                let of = if outside { &net } else { inner };
                let degree = of.transition_status(pumps[&at]).unwrap().enabling_degree;
                plain.orders = stocks[usize::from(outside)];
                prop_assert_eq!(degree as usize, plain.degree(each, at));
            }
        }
    }};
}

proptest! {
    #![proptest_config(seeded(256))]

    #[test]
    fn any_story_at_a_port_is_that_of_one_place_for_both_nets(
        real in any::<bool>(),
        minimum in -20..=5_i64,
        span in prop::option::of(9..=30_i64),
        start in -20..=25_i64,
        moves in moves(),
        acts in acts(),
        around in prop::collection::vec(any::<bool>(), 3),
    ) {
        if real {
            // Eighths, which an `f64` holds exactly.
            story!(f64, |units| units as f64 / 8.0, (minimum, span, start), &moves, &acts, &around);
        } else {
            story!(i64, |units| units, (minimum, span, start), &moves, &acts, &around);
        }
    }
}
