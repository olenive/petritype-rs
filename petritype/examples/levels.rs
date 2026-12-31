//! A world of two levels, each a subnet place built from one template.
//!
//! What it demonstrates: a place that holds a net of its own. `Level 1` and
//! `Level 2` are subnet places of the world, each holding a net that the
//! registered template `Level` builds, with a net parameter, `reward`, of
//! its own. The world reaches a level only through its ports: a hero enters
//! by the `Lobby` and leaves by the `Exit Hall`, the `Gate` holds one token
//! while the level can let a hero in, and the `Arena` is out of
//! the world's reach. The world's arcs on a port are ordinary arcs, so
//! `Climb` takes a hero from one level's exit hall and puts it into the next
//! level's lobby.
//!
//! The net is in [`net`], the file the runner and the viewer include too,
//! and is the same net as the Python library's levels example: the tests
//! below hold both to one stated run. One unnamed `fire`, the net's own
//! choice, fires one transition somewhere in the whole world, the world and
//! its levels in turn, and the gates let each hero clear a level before the
//! next one enters it. Part of the way, the
//! world's marking is saved, each level written inside it as a list of one
//! under its place, and loaded into a world built afresh, which carries on
//! to the same end.

// A crate root's `mod` looks beside it, so the path is spelled out: the net
// lives in `levels/net.rs`, the file the runner and the viewer include too.
#[path = "levels/net.rs"]
mod net;

use petritype::serde_json;
use petritype::{Event, Firing, Launch, Net, Outcome, PathStep, PlaceId};

use net::{BoxedError, Hero, build_levels};

/// Where a firing was, as the subnet places its path goes through and the
/// transition: `"Level 1 / Fight"`.
fn firing(net: &Net, fired: &Firing) -> String {
    let mut names = Vec::new();
    let mut inner = net;
    for step in fired.path() {
        let PathStep::Subnet { place } = step else {
            unreachable!("the world holds nets in subnet places only: {step:?}");
        };
        names.push(place_name(inner, *place).to_owned());
        inner = inner.subnet(*place).expect("a subnet place");
    }
    names.push(
        inner
            .transitions()
            .find(|(id, _)| *id == fired.transition())
            .map(|(_, info)| info.name.to_owned())
            .expect("a transition of this net"),
    );
    names.join(" / ")
}

fn place_name(net: &Net, place: PlaceId) -> &str {
    net.places()
        .find(|(id, _)| *id == place)
        .map(|(_, info)| info.name)
        .expect("a place of this net")
}

/// Who a firing moved: the hero it produced, read in the net that fired,
/// down through the subnet places its event was lifted through.
fn moved(net: &Net, event: &Event) -> Option<Hero> {
    match event {
        Event::Landed { produced, .. } => {
            let first = produced.first()?;
            net.token::<Hero>(first.place, first.id).cloned()
        }
        Event::Subnet { place, event, .. } => moved(net.subnet(*place)?, event),
        _ => None,
    }
}

/// Fires one transition somewhere in the world, the world and its levels in
/// turn, waits for it to land and prints it; `false` once the whole world
/// is at rest.
fn fire_one(world: &mut Net, count: &mut usize) -> Result<bool, BoxedError> {
    let Some(fired) = world.fire_with(None, Launch::WAIT)? else {
        return Ok(false);
    };
    if let Some(failed) = fired.outcome().and_then(Outcome::failure) {
        return Err(failed.clone().into());
    }
    *count += 1;
    let events: Vec<Event> = world.drain_events().collect();
    let who = events
        .iter()
        .find_map(|event| moved(world, event))
        .map(|hero| format!("{} ({} xp)", hero.name, hero.xp));
    println!(
        "{count:>2}  {:<20} {}",
        firing(world, &fired),
        who.unwrap_or_default()
    );
    Ok(true)
}

/// The heroes in a place, oldest first.
fn heroes(net: &Net, place: PlaceId) -> Vec<Hero> {
    net.tokens(place)
        .filter_map(|(_, value)| value.downcast_ref::<Hero>().cloned())
        .collect()
}

fn main() -> Result<(), BoxedError> {
    let mut world = build_levels()?;
    world.record_events(true);
    let mut count = 0;
    while count < 14 && fire_one(&mut world, &mut count)? {}

    // Part of the way: Ada is in level 2's arena, a place the world cannot
    // see, so the level's entry in the saved marking holds her and the
    // world's own entries do not.
    let saved = world.export_marking()?;
    println!(
        "saved after {count} firings, Level 2 as {}",
        serde_json::to_string(&serde_json::to_value(&saved)?["Level 2"])?
    );
    let mut world = build_levels()?;
    world.record_events(true);
    world.import_marking(&saved)?;
    println!("loaded into a world built afresh; on from there");
    while fire_one(&mut world, &mut count)? {}

    let outside = world.place_named("Outside").expect("a place");
    for hero in heroes(&world, outside) {
        println!("Outside: {} with {} xp", hero.name, hero.xp);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::net::{Hero, LEVEL, build_levels, templates};
    use super::{firing, heroes};
    use petritype::serde_json::{self, json};
    use petritype::{Launch, Net, Outcome, PathStep, PlaceId, TokenId};

    fn world() -> Net {
        build_levels().expect("the world builds")
    }

    /// Fires one transition somewhere in the world, its own choice, and
    /// waits for it to land; `None` once the whole world is at rest.
    fn fire_choice(world: &mut Net) -> Option<petritype::Firing> {
        let fired = world
            .fire_with(None, Launch::WAIT)
            .expect("nothing stops the world")?;
        assert!(fired.outcome().is_some_and(Outcome::landed), "{fired:?}");
        Some(fired)
    }

    /// Fires the transition called `name` in `net` and waits for it to land.
    fn fire_named(net: &mut Net, name: &str) {
        let transition = net.transition_named(name).expect("a transition");
        let fired = net
            .fire_with(transition, Launch::WAIT)
            .expect("it fires")
            .expect("a named fire launches or is refused");
        assert!(fired.outcome().is_some_and(Outcome::landed), "{fired:?}");
    }

    /// Every firing to the end, by where it fired.
    fn journey(world: &mut Net) -> Vec<String> {
        std::iter::from_fn(|| {
            let fired = fire_choice(world)?;
            Some(firing(world, &fired))
        })
        .collect()
    }

    fn place(net: &Net, name: &str) -> PlaceId {
        net.place_named(name).expect("a place of that name")
    }

    fn subnet<'a>(net: &'a Net, name: &str) -> &'a Net {
        net.subnet(place(net, name)).expect("a subnet place")
    }

    // ----- the stated run ---------------------------------------------------------

    /// A hero as the stated run writes it: name, xp, fought.
    type Written = (&'static str, i64, bool);

    const ADA: Written = ("Ada", 0, false);
    const BRAM: Written = ("Bram", 0, false);
    const CATO: Written = ("Cato", 0, false);

    /// The places the stated run follows, in its order: the world's by
    /// name, a level's as the level and the place.
    const PLACES: [(Option<&str>, &str); 8] = [
        (None, "Door"),
        (Some("Level 1"), "Lobby"),
        (Some("Level 1"), "Arena"),
        (Some("Level 1"), "Exit Hall"),
        (Some("Level 2"), "Lobby"),
        (Some("Level 2"), "Arena"),
        (Some("Level 2"), "Exit Hall"),
        (None, "Outside"),
    ];
    const DOOR: usize = 0;
    const L1_LOBBY: usize = 1;
    const L1_ARENA: usize = 2;
    const L1_HALL: usize = 3;
    const L2_LOBBY: usize = 4;
    const L2_ARENA: usize = 5;
    const L2_HALL: usize = 6;
    const OUTSIDE: usize = 7;

    /// One firing of the stated run: the net that fires (`None` for the
    /// world), the transition, the transitions enabled before it (the
    /// world's, then level 1's, then level 2's), whether the hero it moves
    /// keeps its id, and the places it changes, as they are after it.
    type Firing = (
        Option<&'static str>,
        &'static str,
        &'static [&'static str],
        bool,
        &'static [(usize, &'static [Written])],
    );

    /// The stated run, which the Python library holds its levels to as
    /// well: the engine's own order, the world and its two levels in turn, the
    /// world trying its transitions in declared order.
    const RUN: [Firing; 27] = [
        (
            None,
            "Enter",
            &["Enter"],
            false,
            &[(DOOR, &[BRAM, CATO]), (L1_LOBBY, &[ADA])],
        ),
        (
            Some("Level 1"),
            "Walk In",
            &["Level 1: Walk In"],
            true,
            &[(L1_LOBBY, &[]), (L1_ARENA, &[ADA])],
        ),
        (
            Some("Level 1"),
            "Fight",
            &["Level 1: Fight"],
            false,
            &[(L1_ARENA, &[("Ada", 1, true)])],
        ),
        (
            Some("Level 1"),
            "Win",
            &["Level 1: Win"],
            true,
            &[(L1_ARENA, &[]), (L1_HALL, &[("Ada", 1, true)])],
        ),
        (
            None,
            "Enter",
            &["Enter"],
            false,
            &[(DOOR, &[CATO]), (L1_LOBBY, &[BRAM])],
        ),
        (
            Some("Level 1"),
            "Walk In",
            &["Level 1: Walk In"],
            true,
            &[(L1_LOBBY, &[]), (L1_ARENA, &[BRAM])],
        ),
        (
            Some("Level 1"),
            "Fight",
            &["Level 1: Fight"],
            false,
            &[(L1_ARENA, &[("Bram", 1, true)])],
        ),
        (
            Some("Level 1"),
            "Win",
            &["Level 1: Win"],
            true,
            &[
                (L1_ARENA, &[]),
                (L1_HALL, &[("Ada", 1, true), ("Bram", 1, true)]),
            ],
        ),
        (
            None,
            "Enter",
            &["Enter"],
            false,
            &[(DOOR, &[]), (L1_LOBBY, &[CATO])],
        ),
        (
            Some("Level 1"),
            "Walk In",
            &["Level 1: Walk In"],
            true,
            &[(L1_LOBBY, &[]), (L1_ARENA, &[CATO])],
        ),
        (
            Some("Level 1"),
            "Fight",
            &["Level 1: Fight"],
            false,
            &[(L1_ARENA, &[("Cato", 1, true)])],
        ),
        (
            Some("Level 1"),
            "Win",
            &["Level 1: Win"],
            true,
            &[
                (L1_ARENA, &[]),
                (
                    L1_HALL,
                    &[("Ada", 1, true), ("Bram", 1, true), ("Cato", 1, true)],
                ),
            ],
        ),
        (
            None,
            "Climb",
            &["Climb"],
            false,
            &[
                (L1_HALL, &[("Bram", 1, true), ("Cato", 1, true)]),
                (L2_LOBBY, &[("Ada", 1, false)]),
            ],
        ),
        (
            Some("Level 2"),
            "Walk In",
            &["Level 2: Walk In"],
            true,
            &[(L2_LOBBY, &[]), (L2_ARENA, &[("Ada", 1, false)])],
        ),
        (
            Some("Level 2"),
            "Fight",
            &["Level 2: Fight"],
            false,
            &[(L2_ARENA, &[("Ada", 3, true)])],
        ),
        (
            Some("Level 2"),
            "Win",
            &["Level 2: Win"],
            true,
            &[(L2_ARENA, &[]), (L2_HALL, &[("Ada", 3, true)])],
        ),
        (
            None,
            "Climb",
            &["Climb", "Leave"],
            false,
            &[
                (L1_HALL, &[("Cato", 1, true)]),
                (L2_LOBBY, &[("Bram", 1, false)]),
            ],
        ),
        (
            Some("Level 2"),
            "Walk In",
            &["Leave", "Level 2: Walk In"],
            true,
            &[(L2_LOBBY, &[]), (L2_ARENA, &[("Bram", 1, false)])],
        ),
        (
            None,
            "Leave",
            &["Leave", "Level 2: Fight"],
            false,
            &[(L2_HALL, &[]), (OUTSIDE, &[("Ada", 3, true)])],
        ),
        (
            Some("Level 2"),
            "Fight",
            &["Level 2: Fight"],
            false,
            &[(L2_ARENA, &[("Bram", 3, true)])],
        ),
        (
            Some("Level 2"),
            "Win",
            &["Level 2: Win"],
            true,
            &[(L2_ARENA, &[]), (L2_HALL, &[("Bram", 3, true)])],
        ),
        (
            None,
            "Climb",
            &["Climb", "Leave"],
            false,
            &[(L1_HALL, &[]), (L2_LOBBY, &[("Cato", 1, false)])],
        ),
        (
            Some("Level 2"),
            "Walk In",
            &["Leave", "Level 2: Walk In"],
            true,
            &[(L2_LOBBY, &[]), (L2_ARENA, &[("Cato", 1, false)])],
        ),
        (
            None,
            "Leave",
            &["Leave", "Level 2: Fight"],
            false,
            &[
                (L2_HALL, &[]),
                (OUTSIDE, &[("Ada", 3, true), ("Bram", 3, true)]),
            ],
        ),
        (
            Some("Level 2"),
            "Fight",
            &["Level 2: Fight"],
            false,
            &[(L2_ARENA, &[("Cato", 3, true)])],
        ),
        (
            Some("Level 2"),
            "Win",
            &["Level 2: Win"],
            true,
            &[(L2_ARENA, &[]), (L2_HALL, &[("Cato", 3, true)])],
        ),
        (
            None,
            "Leave",
            &["Leave"],
            false,
            &[
                (L2_HALL, &[]),
                (
                    OUTSIDE,
                    &[("Ada", 3, true), ("Bram", 3, true), ("Cato", 3, true)],
                ),
            ],
        ),
    ];

    /// Where each transition takes its hero from and puts it, by its place
    /// in [`PLACES`]; a level's transitions by level 1's, shifted for
    /// level 2.
    fn moves(level: Option<&str>, name: &str) -> (usize, usize) {
        let shift = if level == Some("Level 2") { 3 } else { 0 };
        match name {
            "Enter" => (DOOR, L1_LOBBY),
            "Climb" => (L1_HALL, L2_LOBBY),
            "Leave" => (L2_HALL, OUTSIDE),
            "Walk In" => (L1_LOBBY + shift, L1_ARENA + shift),
            "Fight" => (L1_ARENA + shift, L1_ARENA + shift),
            "Win" => (L1_ARENA + shift, L1_HALL + shift),
            other => unreachable!("no transition {other:?}"),
        }
    }

    /// The net a place of [`PLACES`] is in, and the place there.
    fn located(world: &Net, index: usize) -> (&Net, PlaceId) {
        let (level, name) = PLACES[index];
        let net = level.map_or(world, |level| subnet(world, level));
        (net, place(net, name))
    }

    /// The marking, place by place in [`PLACES`]' order.
    fn marking(world: &Net) -> Vec<Vec<Written>> {
        (0..PLACES.len())
            .map(|index| {
                let (net, place) = located(world, index);
                heroes(net, place)
                    .into_iter()
                    .map(|hero| {
                        let name = super::net::HEROES
                            .into_iter()
                            .find(|name| *name == hero.name)
                            .expect("a hero of the seed");
                        (name, hero.xp, hero.fought)
                    })
                    .collect()
            })
            .collect()
    }

    /// The ids in a place of [`PLACES`], oldest first.
    fn ids(world: &Net, index: usize) -> Vec<TokenId> {
        let (net, place) = located(world, index);
        net.tokens(place).map(|(id, _)| id).collect()
    }

    /// The newest id the net that holds a place of [`PLACES`] holds
    /// anywhere: a level's over its places, the world's over its own.
    fn newest(world: &Net, index: usize) -> Option<TokenId> {
        (0..PLACES.len())
            .filter(|other| PLACES[*other].0 == PLACES[index].0)
            .flat_map(|other| ids(world, other))
            .max()
    }

    /// The transitions enabled now: the world's in declared order, then
    /// level 1's and level 2's, each named with its level.
    fn enabled(world: &Net) -> Vec<String> {
        let names = |net: &Net, level: Option<&str>| -> Vec<String> {
            net.enabled()
                .into_iter()
                .map(|id| {
                    let (_, info) = net
                        .transitions()
                        .find(|(each, _)| *each == id)
                        .expect("a transition");
                    level.map_or(info.name.to_owned(), |level| {
                        format!("{level}: {}", info.name)
                    })
                })
                .collect()
        };
        let mut all = names(world, None);
        for level in ["Level 1", "Level 2"] {
            all.extend(names(subnet(world, level), Some(level)));
        }
        all
    }

    /// What the gate of `level` holds.
    fn gate<'a>(world: &'a Net, level: &str) -> Option<&'a str> {
        let level = subnet(world, level);
        let gate = level.place_ref::<String>("Gate").expect("a level's gate");
        let (token, _) = level.tokens(gate.id()).next()?;
        level.token(gate.id(), token).map(String::as_str)
    }

    /// The marking at the start of the stated run.
    fn start() -> Vec<Vec<Written>> {
        let mut start = vec![Vec::new(); PLACES.len()];
        start[DOOR] = vec![ADA, BRAM, CATO];
        start
    }

    /// Each transition of the stated run, fired by name in its own net,
    /// leaves the stated marking. At some markings more than one transition
    /// is enabled, the world's `Leave` beside its `Climb` or a level's: the run
    /// fires them in the engine's own order, and the test checks which are
    /// enabled before each firing. The gate of a level is open while nobody is
    /// in its lobby or its arena. A hero passed on within its net keeps
    /// its id; a new hero, or one passed on into another net, takes an id
    /// newer than any that net holds. Then nothing is enabled.
    #[test]
    fn the_levels_follow_their_stated_run() {
        let mut world = world();
        let mut expected = start();
        assert_eq!(marking(&world), expected);
        for (number, (level, name, enabled_before, keeps_id, changed)) in
            RUN.into_iter().enumerate()
        {
            let number = number + 1;
            assert_eq!(enabled(&world), enabled_before, "before firing {number}");
            let (from, to) = moves(level, name);
            let taken = ids(&world, from)[0];
            let before = newest(&world, to);
            match level {
                None => fire_named(&mut world, name),
                Some(level) => {
                    let level = place(&world, level);
                    world
                        .subnet_scope(level, |level| fire_named(level, name))
                        .expect("a level");
                }
            }
            for (index, heroes) in changed {
                expected[*index] = heroes.to_vec();
            }
            assert_eq!(marking(&world), expected, "after firing {number}, {name}");
            for (level, lobby) in [("Level 1", L1_LOBBY), ("Level 2", L2_LOBBY)] {
                let nobody = expected[lobby].is_empty() && expected[lobby + 1].is_empty();
                assert_eq!(
                    gate(&world, level),
                    nobody.then_some("open"),
                    "after {name}"
                );
            }
            let landed = *ids(&world, to).last().expect("the hero it moved");
            if keeps_id {
                assert_eq!(landed, taken, "{name} passes the hero on under its id");
            } else {
                assert!(
                    before.is_none_or(|before| landed > before),
                    "{name} gives the hero an id newer than any its net held"
                );
            }
        }
        assert!(enabled(&world).is_empty(), "nothing is enabled at the end");
        assert_eq!(world.fire(None).expect("nothing stops the world"), None);
    }

    /// The engine's own choice, an unnamed fire at a time, fires the stated
    /// run's order.
    #[test]
    fn the_engine_fires_the_levels_through_the_stated_run() {
        let mut world = world();
        let fired: Vec<(Option<String>, String)> = std::iter::from_fn(|| {
            let fired = fire_choice(&mut world)?;
            let level = match fired.path().first() {
                Some(PathStep::Subnet { place }) => {
                    Some(super::place_name(&world, *place).to_owned())
                }
                _ => None,
            };
            let name = firing(&world, &fired);
            let name = name.rsplit(" / ").next().expect("a name").to_owned();
            Some((level, name))
        })
        .collect();
        let stated: Vec<(Option<String>, String)> = RUN
            .iter()
            .map(|(level, name, ..)| (level.map(str::to_owned), (*name).to_owned()))
            .collect();
        assert_eq!(fired, stated);
        assert!(world.is_quiescent_deep());
    }

    // ----- the journey, saving and loading ----------------------------------------

    #[test]
    fn every_hero_clears_both_levels_and_comes_out_with_three_xp() {
        let mut world = world();
        assert_eq!(journey(&mut world).len(), 27);
        let outside = place(&world, "Outside");
        assert_eq!(
            heroes(&world, outside),
            super::net::HEROES.map(|name| Hero {
                name: name.to_owned(),
                xp: 3,
                fought: true,
            }),
            "1 xp from level 1 and 2 from level 2"
        );
        assert_eq!(world.count(place(&world, "Door")), 0);
        for level in ["Level 1", "Level 2"] {
            assert_eq!(gate(&world, level), Some("open"));
            let level = subnet(&world, level);
            let tokens: usize = level.places().map(|(_, place)| place.count).sum();
            assert_eq!(tokens, 1, "nobody is left inside");
            assert_eq!(level.counts().landed, 9, "three transitions for each hero");
        }
    }

    #[test]
    fn a_level_is_saved_inside_the_world_as_a_list_of_one() {
        let mut world = world();
        fire_choice(&mut world).expect("Ada enters");
        let hero = |name: &str| json!({"name": name, "xp": 0, "fought": false});
        let level = |lobby: Vec<serde_json::Value>, gate: &[&str], reward: i64| {
            json!([{
                "template": "Level",
                "marking": {"Arena": [], "Exit Hall": [], "Gate": gate, "Lobby": lobby},
                "params": {"reward": reward},
                "switched_on": {"Fight": true, "Walk In": true, "Win": true},
                "autonomous": {},
                "counts": {},
                "highest_firing": 0,
            }])
        };
        assert_eq!(
            serde_json::to_value(world.export_marking().unwrap()).unwrap(),
            json!({
                "Door": [hero("Bram"), hero("Cato")],
                "Outside": [],
                "Level 1": level(vec![hero("Ada")], &[], 1),
                "Level 2": level(vec![], &["open"], 2),
            })
        );
    }

    /// The world is built by a plain function and its levels by the
    /// registered template: its marking loads into a world built the same
    /// way, which ends as a run straight through does, and a level saved on
    /// its own is rebuilt by its template's name, its reward with it.
    #[test]
    fn a_world_saved_part_of_the_way_ends_as_a_run_straight_through_does() {
        let mut straight = world();
        let mut saved = world();
        let first: Vec<String> = (0..14)
            .map(|_| {
                let fired = fire_choice(&mut saved).expect("something to fire");
                firing(&saved, &fired)
            })
            .collect();
        let level_2 = subnet(&saved, "Level 2");
        let rebuilt = templates().restore(level_2.to_json().unwrap()).unwrap();
        assert_eq!(rebuilt.template(), Some(LEVEL));
        assert_eq!(rebuilt.param::<i64>("reward"), Some(&2));
        assert_eq!(
            rebuilt.export_marking().unwrap(),
            level_2.export_marking().unwrap()
        );

        let mut loaded = world();
        loaded
            .import_marking(&saved.export_marking().unwrap())
            .unwrap();
        assert_eq!(subnet(&loaded, "Level 2").param::<i64>("reward"), Some(&2));
        let rest = journey(&mut loaded);
        assert_eq!([first, rest].concat(), journey(&mut straight));
        assert_eq!(
            loaded.export_marking().unwrap(),
            straight.export_marking().unwrap()
        );
    }
}
