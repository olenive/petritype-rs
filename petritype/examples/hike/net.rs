//! The hike net: one hiker's energy, which three concerns take and put
//! back, each concern a group.
//!
//! The same net as the Python library's hike example, held to one stated
//! run by a test in each library (the example's tests here). It depends on
//! `petritype` only, so that another crate's example or test, the viewer's
//! among them, can include this file as it is.
//!
//! The hiker has one store of energy, the place `Energy`, holding one
//! token. Three concerns use it, and each is a group, a label on its places
//! and transitions that only drawings read:
//!
//! - **Walk**: `Walk` takes the next leg from `Trail`, spends two energy
//!   and puts the leg into `Walked`. It needs two energy to set off.
//! - **Eat**: `Eat` takes a snack from `Pack`, gains three energy and puts
//!   the snack into `Eaten`. The hiker eats only when too tired to walk.
//! - **Rest**: `Rest` takes a bench from `Benches`, gains one energy and
//!   puts the bench into `Rested At`. The hiker rests only when too tired
//!   to walk and with nothing left to eat: an inhibitor arc on `Pack`.
//!
//! Each takes the energy through an arc whose filter says when it may, and
//! puts back a new energy token with the new level; the leg, the snack and
//! the bench are passed on, keeping their ids. `Energy` is in no group:
//! every concern takes and puts it, so the concerns cannot be split into
//! subnets without moving their rules into the net around them. The net
//! stays flat, and the groups gather its parts under names for a drawing.
//! The engine never reads a group.

use petritype::{BuildError, Filter, InhibitorArc, Lent, Net, NetBuilder, TakeArc};

/// How much the hiker has left to spend: the one token of `Energy`.
#[derive(Debug, Clone, PartialEq)]
pub struct Energy {
    /// The level.
    pub level: u32,
}

/// What a leg costs.
pub const WALK_COST: u32 = 2;

/// What a snack gives back.
pub const SNACK_GAIN: u32 = 3;

/// What a rest gives back.
pub const REST_GAIN: u32 = 1;

/// The trail's legs, as seeded.
pub const LEGS: [&str; 4] = ["Leg 1", "Leg 2", "Leg 3", "Leg 4"];

/// The snacks in the pack, as seeded.
pub const SNACKS: [&str; 1] = ["Apple"];

/// The benches along the way, as seeded.
pub const BENCHES: [&str; 2] = ["Bench 1", "Bench 2"];

/// `Walk`'s filter on the energy: enough for a leg.
pub fn can_walk(energy: &Energy) -> bool {
    energy.level >= WALK_COST
}

/// `Eat`'s and `Rest`'s filter on the energy: not enough for a leg. `Rest`
/// waits for the pack to be empty too, through an inhibitor arc.
pub fn too_tired(energy: &Energy) -> bool {
    energy.level < WALK_COST
}

/// The hiker at the start of the day, with three energy. The places in the
/// order `Energy`, `Trail`, `Walked`, `Pack`, `Eaten`, `Benches`,
/// `Rested At`; the groups in the order `Walk`, `Eat`, `Rest`. It is
/// declared resettable: its transition functions touch nothing outside the
/// net, so building it again is a true reset.
pub fn build_hike() -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    b.resettable();
    let walk = b.group("Walk");
    let eat = b.group("Eat");
    let rest = b.group("Rest");
    let strings = |b: &mut NetBuilder, name: &str, seed: &[&str]| {
        let place = b.place::<String>(name);
        b.seed(place, seed.iter().map(|&thing| thing.to_owned()));
        place
    };

    let energy = b.place::<Energy>("Energy");
    b.seed(energy, [Energy { level: 3 }]);
    let trail = strings(&mut b, "Trail", &LEGS);
    let walked = strings(&mut b, "Walked", &[]);
    let pack = strings(&mut b, "Pack", &SNACKS);
    let eaten = strings(&mut b, "Eaten", &[]);
    let benches = strings(&mut b, "Benches", &BENCHES);
    let rested_at = strings(&mut b, "Rested At", &[]);
    for (group, places) in [
        (walk, [trail, walked]),
        (eat, [pack, eaten]),
        (rest, [benches, rested_at]),
    ] {
        for place in places {
            b.in_group(group, place);
        }
    }
    let can_walk = || Filter::function("can_walk", can_walk);
    let too_tired = || Filter::function("too_tired", too_tired);

    b.transition(
        "Walk",
        (
            TakeArc::new(trail).named("leg"),
            TakeArc::new(energy).filter(can_walk()).named("energy"),
        ),
        (
            walked.named("walked").passing_on("leg"),
            energy.named("energy"),
        ),
        |leg: Lent<String>, energy: Lent<Energy>| {
            let level = energy.level - WALK_COST;
            (leg.pass_on(), Energy { level })
        },
    )
    .group(walk);
    b.transition(
        "Eat",
        (
            TakeArc::new(pack).named("snack"),
            TakeArc::new(energy).filter(too_tired()).named("energy"),
        ),
        (
            eaten.named("eaten").passing_on("snack"),
            energy.named("energy"),
        ),
        |snack: Lent<String>, energy: Lent<Energy>| {
            let level = energy.level + SNACK_GAIN;
            (snack.pass_on(), Energy { level })
        },
    )
    .group(eat);
    b.transition(
        "Rest",
        (
            TakeArc::new(benches).named("bench"),
            TakeArc::new(energy).filter(too_tired()).named("energy"),
        ),
        (
            rested_at.named("rested_at").passing_on("bench"),
            energy.named("energy"),
        ),
        |bench: Lent<String>, energy: Lent<Energy>| {
            let level = energy.level + REST_GAIN;
            (bench.pass_on(), Energy { level })
        },
    )
    .inhibitor(InhibitorArc::new(pack).named("pack"))
    .group(rest);
    b.build()
}
