//! `Net::net_in_tree` and `Net::net_in_tree_scope`: after any firings, puts and
//! takes at any depth of a town of vans, each net that a walk of the tree by its
//! places comes to is found by its id where the walk found it, and lent or
//! refused as the scopes on that way lend or refuse it; and no net that has left
//! is found. Every function is inline, and a firing holds what it holds while it
//! waits for its launch.

use std::collections::{BTreeSet, HashSet};

use petritype::control::Value;
use petritype::{
    Does, Lent, Nested, Net, NetBuilder, NetError, NetId, PathStep, PlaceId, ReadArc, Reservation,
    TakeArc, TokenId,
};
use proptest::prelude::*;

use super::common::config;

/// A van, with two nets of its own.
#[derive(Debug)]
struct Van {
    cab: Net,
    trailer: Net,
}

impl Nested for Van {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("cab", &self.cab), ("trailer", &self.trailer)]
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("cab", &mut self.cab), ("trailer", &mut self.trailer)]
    }
}

/// `name`, which takes the token at `from` and passes it on to `to`.
macro_rules! moves {
    ($b:expr, $name:literal, $token:ty, $from:expr => $to:expr) => {
        $b.transition(
            $name,
            (TakeArc::new($from).named("taken"),),
            ($to.named("moved").passing_on("taken"),),
            |token: Lent<$token>| (token.pass_on(),),
        )
        .inline()
        .waits_for_launch();
    };
}

/// `name`, which reads the token at `from`.
macro_rules! reads {
    ($b:expr, $name:literal, $token:ty, $from:expr) => {
        $b.transition(
            $name,
            (ReadArc::new($from).named("read"),),
            (),
            |_: &$token| (),
        )
        .inline()
        .waits_for_launch();
    };
}

/// The transitions of a trailer, of the depot and of the town.
const NAMES: [&str; 9] = [
    "Shift", "Inspect", "Store", "Service", "Drive", "Watch", "Collect", "Deliver", "Tour",
];

fn crate_of_straw() -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    b.build().unwrap()
}

fn van() -> Van {
    let mut b = NetBuilder::new();
    b.exposed();
    let front = b.place_nested::<Net>("Front");
    let back = b.place_nested::<Net>("Back");
    b.seed(front, [crate_of_straw(), crate_of_straw()]);
    moves!(b, "Shift", Net, front => back);
    reads!(b, "Inspect", Net, front);
    Van {
        cab: crate_of_straw(),
        trailer: b.build().unwrap(),
    }
}

fn town() -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let dock = b.place_nested::<Van>("Dock");
    let shed = b.place_nested::<Van>("Shed");
    b.port(dock);
    b.seed(dock, [van()]);
    moves!(b, "Store", Van, dock => shed);
    reads!(b, "Service", Van, dock);
    let depot = b.build().unwrap();

    let mut b = NetBuilder::new();
    b.exposed();
    let yard = b.place_nested::<Van>("Yard");
    let depot = b.subnet_place("Depot", depot);
    let dock = b.port_of::<Van>(depot, "Dock");
    let road = b.place_nested::<Van>("Road");
    b.seed(yard, [van()]);
    moves!(b, "Drive", Van, yard => road);
    reads!(b, "Watch", Van, yard);
    moves!(b, "Collect", Van, dock => yard);
    moves!(b, "Deliver", Van, road => dock);
    reads!(b, "Tour", Net, depot);
    b.build().unwrap()
}

#[derive(Debug, Clone)]
enum Op {
    /// The firing of the transition of [`NAMES`] this many on, in the first net
    /// that has it, or that net's place in the walk: reserved, launched or
    /// cancelled.
    Reserve(usize, usize),
    Launch(usize, usize),
    Cancel(usize, usize),
    PutVan,
    TakeVan,
}

fn arb_op() -> impl Strategy<Value = Op> {
    let which = || (0..NAMES.len(), 0..4_usize);
    prop_oneof![
        8 => which().prop_map(|(name, net)| Op::Reserve(name, net)),
        3 => which().prop_map(|(name, net)| Op::Launch(name, net)),
        2 => which().prop_map(|(name, net)| Op::Cancel(name, net)),
        1 => Just(Op::PutVan),
        1 => Just(Op::TakeVan),
    ]
}

/// A net as the walk comes to it.
struct Seen<'a> {
    net: &'a Net,
    path: Vec<PathStep>,
    nested_ids: Vec<NetId>,
}

/// The tokens that the firings of `net` and of the nets that are in their places
/// or taken inside it took, by their ids alone.
fn taken_ids(net: &Net) -> BTreeSet<TokenId> {
    let firings = net.firings_reserved();
    let tokens = firings.iter().flat_map(|firing| &firing.tokens);
    tokens
        .filter(|token| token.does == Does::Take)
        .map(|token| token.id)
        .collect()
}

/// Every net inside `net`, by its places: a token that a firing took is looked
/// for in the place that keeps it, by the ids `around` its net's firings and
/// those of the net around took.
fn walk<'a>(
    net: &'a Net,
    around: &BTreeSet<TokenId>,
    (path, ids): (&[PathStep], &[NetId]),
    seen: &mut Vec<Seen<'a>>,
) {
    let taken: BTreeSet<TokenId> = taken_ids(net).union(around).copied().collect();
    let mut come_to = |step: PathStep, inner: &'a Net| {
        let path = [path, &[step]].concat();
        let nested_ids = [ids, &[inner.id()]].concat();
        seen.push(Seen {
            net: inner,
            path: path.clone(),
            nested_ids: nested_ids.clone(),
        });
        walk(inner, &taken, (&path, &nested_ids), seen);
    };
    for (place, info) in net.places() {
        if info.port_of.is_some() {
            continue;
        }
        if let Some(subnet) = net.subnet(place) {
            come_to(PathStep::Subnet { place }, subnet);
            continue;
        }
        let resting = net
            .tokens(place)
            .map(|(token, _)| (token, net.nested(place, token)));
        let held = taken
            .iter()
            .map(|&token| (token, net.taken_token(place, token)))
            .map(|(token, taken)| (token, taken.and_then(|taken| taken.nested())));
        for (token, nets) in resting.chain(held) {
            for (name, inner) in nets.into_iter().flatten() {
                let step = PathStep::Token {
                    place,
                    token,
                    net: name.to_owned(),
                };
                come_to(step, inner);
            }
        }
    }
}

/// `f` with the net `path` leads to, a scope at every level.
fn by_hand<R>(
    net: &mut Net,
    path: &[PathStep],
    f: impl FnOnce(&mut Net) -> R,
) -> Result<R, NetError> {
    let Some((step, rest)) = path.split_first() else {
        return Ok(f(net));
    };
    match step {
        PathStep::Subnet { place } => net.subnet_scope(*place, |inner| by_hand(inner, rest, f))?,
        PathStep::Token {
            place,
            token,
            net: name,
        } => net.nested_scope(*place, *token, |nets| {
            let (_, inner) = nets
                .iter_mut()
                .find(|(each, _)| each == name)
                .expect("the walk came through it");
            by_hand(inner, rest, f)
        })?,
        _ => unreachable!("no other step"),
    }
}

/// What a net was found as, and what a scope gave: its id, or its refusal in
/// full.
type Told = (NetId, Vec<PathStep>, Vec<NetId>);

fn lent(given: Result<NetId, NetError>) -> Result<NetId, String> {
    given.map_err(|refused| format!("{refused}: {refused:?}"))
}

/// Checks each net of the tree and each that has ever been in it, `ever`, and
/// gives how many a scope lent and how many it refused.
fn check(town: &mut Net, ever: &mut HashSet<NetId>) -> Result<(usize, usize), TestCaseError> {
    let mut seen = Vec::new();
    walk(town, &BTreeSet::new(), (&[], &[]), &mut seen);
    let mut told: Vec<Told> = vec![(town.id(), Vec::new(), Vec::new())];
    for each in seen {
        let found = town
            .net_in_tree(each.net.id())
            .expect("the walk came to it");
        prop_assert!(std::ptr::eq(found.net, each.net));
        told.push((each.net.id(), each.path, each.nested_ids));
    }
    let mut counts = (0, 0);
    for (id, path, nested_ids) in &told {
        let found = town.net_in_tree(*id).expect("the walk came to it");
        prop_assert_eq!((&found.path, &found.nested_ids), (path, nested_ids));
        let held = found.held_by_firing;
        let walked = lent(by_hand(town, path, |net| net.id()));
        let by_id = lent(town.net_in_tree_scope(*id, |net| net.id()));
        prop_assert_eq!(&by_id, &walked);
        prop_assert_eq!(held, walked.is_err(), "{:?}", walked);
        match by_id {
            Ok(given) => {
                prop_assert_eq!(given, *id);
                counts.0 += 1;
            }
            Err(_) => counts.1 += 1,
        }
    }
    let now: HashSet<NetId> = told.iter().map(|(id, ..)| *id).collect();
    prop_assert_eq!(now.len(), told.len(), "a net is in one place");
    for id in ever.difference(&now) {
        prop_assert!(town.net_in_tree(*id).is_none());
        let refused = town.net_in_tree_scope(*id, |_| ()).unwrap_err();
        let named = matches!(refused, NetError::NoSuchNet { net } if net == *id);
        prop_assert!(named, "{refused}");
    }
    ever.extend(now);
    Ok(counts)
}

/// `act` on the net `nth` of those the walk comes to that have the transition
/// `name`, by the scopes on the way: a refusal is an outcome like any other.
fn at(
    town: &mut Net,
    (name, nth): (usize, usize),
    act: impl Fn(&mut Net, petritype::TransitionId),
) {
    let name = NAMES[name];
    let mut seen = Vec::new();
    walk(town, &BTreeSet::new(), (&[], &[]), &mut seen);
    let has = |net: &Net| net.transition_named(name).is_some();
    let ways: Vec<Vec<PathStep>> = has(town)
        .then(Vec::new)
        .into_iter()
        .chain(
            seen.into_iter()
                .filter(|each| has(each.net))
                .map(|each| each.path),
        )
        .collect();
    let Some(way) = ways.get(nth % ways.len().max(1)) else {
        return;
    };
    let _ = by_hand(town, way, |net| {
        let transition = net.transition_named(name).unwrap();
        act(net, transition);
    });
}

fn run_case(ops: &[Op], checks: bool) -> Result<(), TestCaseError> {
    let mut town = town();
    town.check_kept_answers(checks);
    let yard = town.place_ref::<Van>("Yard").unwrap();
    let yard_id: PlaceId = yard.id();
    let mut ever = HashSet::new();
    check(&mut town, &mut ever)?;
    for op in ops {
        match *op {
            Op::Reserve(name, net) => at(&mut town, (name, net), |net, transition| {
                let _ = net.fire(transition);
            }),
            Op::Launch(name, net) => at(&mut town, (name, net), |net, transition| {
                let _ = net.launch(transition, Value::None);
            }),
            Op::Cancel(name, net) => at(&mut town, (name, net), |net, transition| {
                let _ = net.cancel(Reservation::Oldest(transition));
            }),
            Op::PutVan => {
                town.put(yard, van());
            }
            Op::TakeVan => {
                let count = town.count(yard_id).min(1);
                let _ = town.try_take(yard, count);
            }
        }
        check(&mut town, &mut ever)?;
    }
    Ok(())
}

/// Each transition's firing, reserved, holds some nets, and the rest are lent.
#[test]
fn every_way_of_holding_a_net_is_met() {
    for (name, transition) in NAMES.iter().enumerate() {
        let mut town = town();
        let drive = town.transition_named("Drive").unwrap();
        town.fire(drive).unwrap().expect("reserved");
        town.launch(drive, Value::None).unwrap();
        let yard = town.place_ref::<Van>("Yard").unwrap();
        town.put(yard, van());
        let (_, refused) = check(&mut town, &mut HashSet::new()).unwrap();
        assert_eq!(refused, 0, "nothing is held yet");
        at(&mut town, (name, 0), |net, transition| {
            net.fire(transition).unwrap().expect("reserved");
        });
        let (lent, refused) = check(&mut town, &mut HashSet::new()).unwrap();
        assert!(lent > 0 && refused > 0, "{transition}: {lent}, {refused}");
    }
}

proptest! {
    #![proptest_config(config(64))]

    #[test]
    fn a_net_is_found_where_a_walk_comes_to_it(
        ops in prop::collection::vec(arb_op(), 1..24),
        checks in any::<bool>(),
    ) {
        run_case(&ops, checks)?;
    }
}
