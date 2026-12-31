//! The levels net: a world whose places hold nets of their own (subnet
//! places).
//!
//! The same net as its Python twin,
//! `../petritype/examples/subnet_places/levels.py`, and the
//! conformance net `levels` of the shared protocol
//! (`../petritype/PROTOCOL.md` §11, §12.7), held to one stated run by a test
//! in each library (the example's tests here). It depends on `petritype`
//! and `serde` only, so that another crate's example or test, the runner's
//! and the viewer's among them, can include this file as it is.
//!
//! The world has a `Door`, where Ada, Bram and Cato wait, and `Outside`,
//! where they end up; between them stand two subnet places, `Level 1` and
//! `Level 2`, each holding a net built by the registered template `Level`.
//! A level has three ports, `Lobby`, `Exit Hall` and `Gate`, through which the
//! world reaches it, and a place of its own, `Arena`, which the world cannot see:
//!
//! - the world's `Enter` takes a hero from `Door` into level 1's lobby,
//!   `Climb` from level 1's exit hall into level 2's lobby, clearing
//!   `fought`, and `Leave` from level 2's exit hall to `Outside`;
//! - inside a level, `Walk In` takes a hero from the lobby into the arena;
//!   `Fight`, an arc from the arena back to it, takes a hero who has not
//!   fought, adds the level's `reward` to their `xp` and marks them as
//!   having fought; `Win` takes a hero who has fought on to the exit hall;
//! - `Gate` holds one token, `open`, while a level can let a hero in. `Enter`
//!   and `Climb` take it, and the level's `Win` puts it back.
//!
//! The reward is the level's net parameter, 1 at level 1 and 2 at level 2,
//! fixed when the template builds the level; the world declares no
//! parameter, so nothing over the wire sets it. `Fight` and `Climb` change
//! the hero, so each gives a new token; every other transition passes the
//! hero on. Every place is serializable.
//!
//! The world is encapsulated: it marks no port, so a token from outside
//! reaches a level only through the world's own transitions.
//!
//! The world and its levels launch in turn, and the arcs say who waits for
//! whom. The gate of a level lets each hero clear it before the next comes in.
//! An inhibitor arc on `Door` and a read arc on level 1's gate keep `Climb`
//! waiting until every hero has cleared level 1. It takes 27 firings, and every
//! hero ends outside with 3 xp.

use std::error::Error;

use petritype::serde_json;
use petritype::{
    Filter, InhibitorArc, Lent, Net, NetBuilder, Param, Params, PassOn, ReadArc, TakeArc, Templates,
};
use serde::{Deserialize, Serialize};

/// An error of any kind that can cross a thread: what a template's factory
/// and the world, which builds its levels through one, may return.
pub type BoxedError = Box<dyn Error + Send + Sync>;

/// A hero, the experience gained so far, and whether they have fought in
/// the level they are in. No field has a default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hero {
    /// Who.
    pub name: String,
    /// The experience gained so far.
    pub xp: i64,
    /// Whether they have fought in the level they are in.
    pub fought: bool,
}

/// The heroes at the door, as seeded, in the order they arrived.
pub const HEROES: [&str; 3] = ["Ada", "Bram", "Cato"];

/// The name the level's template is registered under, which a saved level
/// names.
pub const LEVEL: &str = "Level";

/// The token of a level's `Gate`: the level can let a hero in.
pub const OPEN: &str = "open";

/// A hero moves on unchanged, passed on: `Walk In`, `Win`, `Enter` and
/// `Leave`.
pub fn moves(hero: Lent<Hero>) -> PassOn<Hero> {
    hero.pass_on()
}

/// `Climb`: up to the next level, not having fought there yet: a new hero.
pub fn climb(hero: &Hero) -> Hero {
    Hero {
        fought: false,
        ..hero.clone()
    }
}

/// `Fight`: the hero gains the level's `reward`, its net parameter, and has
/// fought: a new hero.
pub fn fight(hero: &Hero, reward: i64) -> Hero {
    Hero {
        xp: hero.xp + reward,
        fought: true,
        ..hero.clone()
    }
}

/// `Fight`'s filter.
pub fn has_not_fought(hero: &Hero) -> bool {
    !hero.fought
}

/// `Win`'s filter.
pub fn has_fought(hero: &Hero) -> bool {
    hero.fought
}

/// The factory of the template `Level`: `Lobby`, `Exit Hall` and `Gate` its
/// ports, `Arena` its own, all empty but `Gate`, which is open. Its one parameter,
/// `reward`, a whole number,
/// is the level's net parameter of that name; 1 when not given.
///
/// # Errors
///
/// A `reward` that is not a whole number.
pub fn level(params: &Params) -> Result<Net, BoxedError> {
    let reward: i64 = match params.get("reward") {
        Some(reward) => serde_json::from_value(reward.clone())?,
        None => 1,
    };
    let mut b = NetBuilder::new();
    let lobby = b.place::<Hero>("Lobby");
    let arena = b.place::<Hero>("Arena");
    let exit_hall = b.place::<Hero>("Exit Hall");
    for place in [lobby, arena, exit_hall] {
        b.serializable(place);
    }
    b.port(lobby);
    b.port(exit_hall);
    let gate = b.place::<String>("Gate");
    b.serializable(gate);
    b.port(gate);
    b.seed(gate, [OPEN.to_owned()]);
    b.param("reward", reward);
    b.transition(
        "Walk In",
        (TakeArc::new(lobby).named("hero"),),
        (arena.named("hero").passing_on("hero"),),
        |hero: Lent<Hero>| (moves(hero),),
    );
    b.transition(
        "Fight",
        (
            TakeArc::new(arena)
                .filter(Filter::function("has_not_fought", has_not_fought))
                .named("hero"),
            Param::<i64>::named("reward"),
        ),
        (arena.named("hero"),),
        |hero: Lent<Hero>, reward: i64| (fight(&hero, reward),),
    );
    b.transition(
        "Win",
        (TakeArc::new(arena)
            .filter(Filter::function("has_fought", has_fought))
            .named("hero"),),
        (
            exit_hall.named("hero").passing_on("hero"),
            gate.named("gate"),
        ),
        |hero: Lent<Hero>| (moves(hero), OPEN.to_owned()),
    );
    Ok(b.build()?)
}

/// A registry holding the template `Level`, which builds both levels and
/// rebuilds a saved one.
pub fn templates() -> Templates {
    let mut templates = Templates::new();
    templates.register(LEVEL, level);
    templates
}

/// The world, not yet built: what [`build_levels`] builds, for a caller
/// that declares something more first. A built net's exposure cannot be
/// changed, so a host that wants the world exposed calls
/// [`NetBuilder::exposed`] on this.
///
/// # Errors
///
/// A level that did not build.
pub fn levels_builder() -> Result<NetBuilder, BoxedError> {
    let templates = templates();
    let level = |reward: i64| -> Result<Net, BoxedError> {
        let mut params = Params::new();
        params.insert("reward".into(), reward.into());
        Ok(templates.build(LEVEL, &params)?)
    };
    let mut b = NetBuilder::new();
    // Its transition functions touch nothing outside the net, so building
    // it again is a true reset.
    b.resettable();
    let door = b.place::<Hero>("Door");
    let level_1 = b.subnet_place("Level 1", level(1)?);
    let level_2 = b.subnet_place("Level 2", level(2)?);
    let outside = b.place::<Hero>("Outside");
    b.serializable(door);
    b.serializable(outside);
    let lobby_1 = b.port_of::<Hero>(level_1, "Lobby");
    let exit_hall_1 = b.port_of::<Hero>(level_1, "Exit Hall");
    let lobby_2 = b.port_of::<Hero>(level_2, "Lobby");
    let exit_hall_2 = b.port_of::<Hero>(level_2, "Exit Hall");
    let gate_1 = b.port_of::<String>(level_1, "Gate");
    let gate_2 = b.port_of::<String>(level_2, "Gate");
    b.seed(
        door,
        HEROES.map(|name| Hero {
            name: name.to_owned(),
            xp: 0,
            fought: false,
        }),
    );
    b.transition(
        "Enter",
        (
            TakeArc::new(door).named("hero"),
            TakeArc::new(gate_1).named("gate"),
        ),
        (lobby_1.named("hero").passing_on("hero"),),
        // The gate closes behind the hero.
        |hero: Lent<Hero>, _gate: Lent<String>| (moves(hero),),
    );
    b.transition(
        "Climb",
        (
            TakeArc::new(exit_hall_1).named("hero"),
            TakeArc::new(gate_2).named("gate"),
            ReadArc::new(gate_1).named("cleared"),
        ),
        (lobby_2.named("hero"),),
        // Level 1's gate is open: nobody is inside.
        |hero: Lent<Hero>, _gate: Lent<String>, _cleared: &String| (climb(&hero),),
    )
    .inhibitor(InhibitorArc::new(door).named("waiting"));
    b.transition(
        "Leave",
        (TakeArc::new(exit_hall_2).named("hero"),),
        (outside.named("hero").passing_on("hero"),),
        |hero: Lent<Hero>| (moves(hero),),
    );
    Ok(b)
}

/// The world as seeded: Ada, Bram and Cato at the door, two levels from
/// one template, level 2 giving twice level 1's reward, and nobody outside
/// yet. The places in the order `Door`, `Level 1`, `Level 2`, `Outside`;
/// the transitions `Enter`, `Climb`, `Leave`.
///
/// # Errors
///
/// A level or the world that did not build.
pub fn build_levels() -> Result<Net, BoxedError> {
    Ok(levels_builder()?.build()?)
}
