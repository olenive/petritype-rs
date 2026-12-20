//! The wildlife net: species across habitats, with keys to ask for them by.
//!
//! This is the conformance net `wildlife` of the shared protocol
//! (`../petritype/PROTOCOL.md` §11): its places, keys, transitions, guards,
//! parameters, seed and JSON match its Python twin's,
//! `../petritype/examples/token_view_filtering/wildlife.py`, so that both
//! runners replay the transcript over it. It depends on `petritype`, `serde` and `serde_json` only, so
//! that a runner's example binary can include this file as it is.
//!
//! A place is a habitat, and a token is one species occurring in one
//! habitat: the same species in two habitats is two tokens with the same
//! `name`. A token carries its own category, `class`, so "every bird" is a
//! question about keys the tokens carry, never something worked out from
//! names. Every place declares the same four keys: `species` (the name),
//! `class`, `diet` and `population`.
//!
//! Every transition but `Settle` takes from its habitat through one keyed
//! arc, whose filter says which species it is about (and, for a
//! spread or a decline, how many there must be), whoever stands in front of
//! it. Birds migrate to `Wetland` from `Forest` and from `Tundra` in autumn
//! (`TakeArc` with a filter, `class = Bird`, and the guard `autumn` asking
//! the parameter `season`); the egret of
//! `Savanna`, above `spread_threshold`, spreads to `Wetland`, half going
//! back to the savanna as a new token and a new token with the rest to the
//! wetland; the deer of `Forest` thin while there are more than ten, and the
//! lemmings of `Tundra` crash while there are more than a hundred, half
//! going back to the habitat as a new token (each a `TakeArc` with a filter
//! and an output arc back to its place). A decline is a halving with a
//! floor and never takes a species to zero. Crowded egrets, more than ten
//! times the threshold, spread before anything else: the priority function
//! `crowding` reads the egrets and the parameter, so lowering the threshold
//! holds the rest back. Left alone, in autumn, the net fires nineteen times
//! and stops.
//!
//! New species are brought in at any habitat: the five habitats are the
//! net's ports, and `Migrating`, where a bird is between two of them, is its
//! own. The net is encapsulated, as every net not declared exposed is, so from
//! outside it takes tokens only at the habitats.

use std::error::Error;
use std::fmt;

use petritype::{
    BuildError, Filter, Guard, KeyValue, Lent, Net, NetBuilder, Parameter, PlaceRef, Placement,
    PlacementFunction, Priority, TakeArc, TransitionId,
};
use serde::{Deserialize, Serialize};

/// What a species is, carried by the token itself. Written as its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Class {
    Bird,
    Mammal,
    Reptile,
    Fish,
}

/// What a species eats. Written as its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Diet {
    Herbivore,
    Carnivore,
    Insectivore,
    Omnivore,
}

/// A class as a key value: its name, as its JSON form writes it.
impl From<Class> for KeyValue {
    fn from(class: Class) -> Self {
        KeyValue::Str(format!("{class:?}"))
    }
}

/// A diet as a key value: its name, as its JSON form writes it.
impl From<Diet> for KeyValue {
    fn from(diet: Diet) -> Self {
        KeyValue::Str(format!("{diet:?}"))
    }
}

/// One species occurring in one habitat.
///
/// Its JSON form is `{"name", "class", "diet", "population",
/// "destination"}`, `destination` a habitat's name while the species is
/// migrating and `null` otherwise (it may be left out when a token is
/// injected).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Species {
    pub name: String,
    pub class: Class,
    pub diet: Diet,
    pub population: u32,
    #[serde(default)]
    pub destination: Option<String>,
}

impl Species {
    /// A species settled where it is, going nowhere.
    pub fn new(name: &str, class: Class, diet: Diet, population: u32) -> Species {
        Species {
            name: name.to_owned(),
            class,
            diet,
            population,
            destination: None,
        }
    }
}

/// Gives a place of species the keys every place declares, in this order:
/// the species' name, its class and its diet, the two by their names as
/// their JSON form writes them, and its population.
pub fn key_species(b: &mut NetBuilder, place: PlaceRef<Species>) {
    b.key(place, "species", |s: &Species| s.name.clone());
    b.key(place, "class", |s: &Species| format!("{:?}", s.class));
    b.key(place, "diet", |s: &Species| format!("{:?}", s.diet));
    b.key(place, "population", |s: &Species| s.population);
}

/// The five habitats, in place order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Habitat {
    Forest,
    Wetland,
    Savanna,
    Reef,
    Tundra,
}

impl Habitat {
    pub const ALL: [Habitat; 5] = [
        Habitat::Forest,
        Habitat::Wetland,
        Habitat::Savanna,
        Habitat::Reef,
        Habitat::Tundra,
    ];

    /// The habitat with this name, as a destination names it.
    pub fn named(name: &str) -> Option<Habitat> {
        Habitat::ALL
            .into_iter()
            .find(|habitat| habitat.to_string() == name)
    }
}

impl fmt::Display for Habitat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// What a transition function can find wrong.
#[derive(Debug)]
pub enum WildlifeError {
    /// A species settling with nowhere to go.
    NowhereToGo { species: String },
    /// A species settling in a habitat that is not one.
    UnknownHabitat { species: String, habitat: String },
}

impl fmt::Display for WildlifeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            WildlifeError::NowhereToGo { species } => {
                write!(f, "{species} is migrating with no destination")
            }
            WildlifeError::UnknownHabitat { species, habitat } => {
                write!(
                    f,
                    "{species} is migrating to {habitat:?}, which is no habitat"
                )
            }
        }
    }
}

impl Error for WildlifeError {}

/// The net, its places and its transitions.
pub struct Wildlife {
    pub net: Net,
    pub habitats: [PlaceRef<Species>; 5],
    pub migrating: PlaceRef<Species>,
    /// `Migrate Forest Wetland`: the oldest bird of `Forest` sets off.
    pub migrate_forest: TransitionId,
    /// `Migrate Tundra Wetland`: the oldest bird of `Tundra` sets off.
    pub migrate_tundra: TransitionId,
    /// `Settle`: the species at the front of `Migrating` arrives.
    pub settle: TransitionId,
    /// `Spread Savanna Wetland`: the egret of `Savanna` spreads to
    /// `Wetland`.
    pub spread: TransitionId,
    /// `Decline Forest`: the deer of `Forest` thin.
    pub decline_forest: TransitionId,
    /// `Decline Tundra`: the lemmings of `Tundra` crash.
    pub decline_tundra: TransitionId,
}

impl Wildlife {
    /// The place of one habitat.
    pub fn at(&self, habitat: Habitat) -> PlaceRef<Species> {
        self.habitats[habitat as usize]
    }
}

/// `class = Bird`: what migrates, and what spreads.
pub fn birds() -> Filter {
    Filter::equal("class", Class::Bird)
}

/// The savanna's birds while there are more than the net parameter
/// `spread_threshold` (`200`): a `u32`, since a filter compares a key only
/// with a parameter of a key type.
pub fn birds_above_threshold() -> Filter {
    Filter::all_of([
        birds(),
        Filter::greater_than("population", Parameter::named("spread_threshold")),
    ])
}

/// The forest's herbivores above ten.
pub fn herbivores_above_ten() -> Filter {
    Filter::all_of([
        Filter::equal("diet", Diet::Herbivore),
        Filter::greater_than("population", 10),
    ])
}

/// The tundra's lemmings above a hundred.
pub fn lemmings_above_a_hundred() -> Filter {
    Filter::all_of([
        Filter::equal("species", "Lemming"),
        Filter::greater_than("population", 100),
    ])
}

/// `Migrate`'s guard, asking only the net parameter `season`, a `String`
/// (`"Autumn"`) as the protocol's parameter is, not an enum of four: birds
/// migrate in `"Autumn"`, and in any other season stay where they are.
pub fn autumn(season: &String) -> bool {
    season == "Autumn"
}

/// `Spread`'s priority, handed the egrets its arc would take and the net
/// parameter `spread_threshold`: 1, above the others' 0, while they are more
/// than ten times the threshold, else 0. So lowering the threshold holds
/// the rest of the net back.
pub fn crowding(species: &Species, spread_threshold: &u32) -> f64 {
    if u64::from(species.population) > 10 * u64::from(*spread_threshold) {
        1.0
    } else {
        0.0
    }
}

/// `Migrate <from> Wetland`: one keyed arc taking the oldest bird of
/// `from`, whoever stands in front of it, into `Migrating` with `Wetland`
/// for a destination. Enabled only while `from` holds a bird; the guard
/// waits for autumn, and `season` is a parameter, not a key of the token,
/// so the guard asks for it and the filter does not.
fn migrate(
    b: &mut NetBuilder,
    from: Habitat,
    place: PlaceRef<Species>,
    migrating: PlaceRef<Species>,
) -> TransitionId {
    b.transition(
        format!("Migrate {from} {}", Habitat::Wetland),
        (TakeArc::new(place).filter(birds()).named("species"),),
        (migrating.named("migrating"),),
        |bird: Lent<Species>| {
            // A changed token is a new token, built from a copy.
            let mut bird = (*bird).clone();
            bird.destination = Some(Habitat::Wetland.to_string());
            (bird,)
        },
    )
    .guard(Guard::function("autumn", ("season",), autumn))
    .id()
}

/// `Decline <habitat>`: one keyed arc taking the oldest species of `place`
/// that `filter` accepts and putting it back halved, a new token, the
/// filter holding a floor, so that none ever reaches zero.
fn decline(
    b: &mut NetBuilder,
    habitat: Habitat,
    place: PlaceRef<Species>,
    filter: Filter,
) -> TransitionId {
    b.transition(
        format!("Decline {habitat}"),
        (TakeArc::new(place).filter(filter).named("species"),),
        (place.named("species"),),
        |species: Lent<Species>| {
            (Species {
                population: species.population / 2,
                ..(*species).clone()
            },)
        },
    )
    .id()
}

/// The net as seeded: twenty species-in-a-habitat in five habitats, nothing
/// migrating, `season` `"Autumn"`, `spread_threshold` 200, every transition
/// switched on. Every habitat is a port.
pub fn build_wildlife() -> Result<Wildlife, BuildError> {
    let mut b = NetBuilder::new();
    let habitats = Habitat::ALL.map(|habitat| b.place::<Species>(habitat.to_string()));
    let migrating = b.place::<Species>("Migrating");
    for place in habitats.into_iter().chain([migrating]) {
        b.serializable(place);
        key_species(&mut b, place);
    }
    for habitat in habitats {
        b.port(habitat);
    }
    b.serializable_param("season", "Autumn".to_owned());
    b.serializable_param("spread_threshold", 200_u32);

    let [forest, wetland, savanna, reef, tundra] = habitats;
    use {Class::*, Diet::*};
    b.seed(
        forest,
        [
            Species::new("Robin", Bird, Insectivore, 120),
            Species::new("Fox", Mammal, Omnivore, 60),
            Species::new("Deer", Mammal, Herbivore, 300),
            Species::new("Woodpecker", Bird, Insectivore, 45),
        ],
    );
    b.seed(
        wetland,
        [
            Species::new("Robin", Bird, Insectivore, 80),
            Species::new("Heron", Bird, Carnivore, 40),
            Species::new("Pike", Fish, Carnivore, 150),
            Species::new("Otter", Mammal, Carnivore, 25),
        ],
    );
    b.seed(
        savanna,
        [
            Species::new("Zebra", Mammal, Herbivore, 5000),
            Species::new("Gecko", Reptile, Insectivore, 200),
            Species::new("Lion", Mammal, Carnivore, 40),
            Species::new("Egret", Bird, Insectivore, 1500),
        ],
    );
    b.seed(
        reef,
        [
            Species::new("Clownfish", Fish, Omnivore, 300),
            Species::new("Parrotfish", Fish, Herbivore, 400),
            Species::new("Reef Shark", Fish, Carnivore, 20),
            Species::new("Sea Turtle", Reptile, Herbivore, 80),
        ],
    );
    b.seed(
        tundra,
        [
            Species::new("Fox", Mammal, Omnivore, 30),
            Species::new("Arctic Hare", Mammal, Herbivore, 90),
            Species::new("Lemming", Mammal, Herbivore, 2000),
            Species::new("Snowy Owl", Bird, Carnivore, 15),
        ],
    );

    let migrate_forest = migrate(&mut b, Habitat::Forest, forest, migrating);
    let migrate_tundra = migrate(&mut b, Habitat::Tundra, tundra, migrating);

    // One output arc into each habitat, a species settling along the one
    // for its destination: the transition function says where it settles,
    // and the placement function `route_settlement` puts it along that arc.
    let settling = (
        forest.named("forest").at_most(1),
        wetland.named("wetland").at_most(1),
        savanna.named("savanna").at_most(1),
        reef.named("reef").at_most(1),
        tundra.named("tundra").at_most(1),
    );
    let settles = [
        settling.0.arc_ref(),
        settling.1.arc_ref(),
        settling.2.arc_ref(),
        settling.3.arc_ref(),
        settling.4.arc_ref(),
    ];
    let settle = b
        .transition(
            "Settle",
            (TakeArc::new(migrating).named("species"),),
            settling,
            (|species: Lent<Species>| -> Result<(Habitat, Species), WildlifeError> {
                // Settled, it goes nowhere: a new token, built from a copy.
                let mut settled = (*species).clone();
                let destination =
                    settled
                        .destination
                        .take()
                        .ok_or_else(|| WildlifeError::NowhereToGo {
                            species: species.name.clone(),
                        })?;
                let habitat =
                    Habitat::named(&destination).ok_or_else(|| WildlifeError::UnknownHabitat {
                        species: species.name.clone(),
                        habitat: destination,
                    })?;
                Ok((habitat, settled))
            })
            .placement_function(
                "route_settlement",
                move |(habitat, settled): (Habitat, Species)| {
                    Placement::new().along(&settles[habitat as usize], settled)
                },
            ),
        )
        .id();

    // Cattle egrets follow the herds and roost in wetlands: the oldest bird
    // of Savanna, whoever stands in front of it, keeps half its population,
    // rounded down, and a copy with the rest lands in Wetland. The egret
    // keeps its id and its place. Before anything else while they are
    // crowded (`crowding`).
    let spread = b
        .transition(
            "Spread Savanna Wetland",
            (TakeArc::new(savanna)
                .filter(birds_above_threshold())
                .named("species"),),
            (wetland.named("wetland"), savanna.named("species")),
            |species: Lent<Species>| {
                let kept = species.population / 2;
                let moved = species.population - kept;
                let with = |population| Species {
                    population,
                    ..(*species).clone()
                };
                (with(moved), with(kept))
            },
        )
        .priority(Priority::function(
            "crowding",
            ("species", "spread_threshold"),
            crowding,
        ))
        .id();

    let decline_forest = decline(&mut b, Habitat::Forest, forest, herbivores_above_ten());
    let decline_tundra = decline(&mut b, Habitat::Tundra, tundra, lemmings_above_a_hundred());

    Ok(Wildlife {
        net: b.build()?,
        habitats,
        migrating,
        migrate_forest,
        migrate_tundra,
        settle,
        spread,
        decline_forest,
        decline_tundra,
    })
}
