//! A hike: one hiker's energy, shared by three concerns, each a group.
//!
//! What it demonstrates: groups, a label on parts of a net that only
//! drawings read. Walking, eating and resting all take and put back one
//! place, the hiker's `Energy`, each through an arc whose filter reads it:
//! `Walk` spends it on the next leg of the trail while there is enough for
//! one, `Eat` tops it up from the pack once there is not, and `Rest` gains a
//! little on a bench once the pack is empty too (an inhibitor arc on
//! `Pack`). A net whose parts all take one shared place cannot be split
//! into subnets without moving those parts out to the net around them, so
//! it stays flat and is read by its parts instead: `Walk`, `Eat` and `Rest`
//! are groups, which a drawing frames under their names, and `Energy` is in
//! none.
//!
//! The net is in [`net`], the file the viewer includes too, and is the same
//! net as the Python library's hike example: the tests below hold both to
//! one stated run. The filters and the inhibitor arc leave one transition
//! enabled at a time, so the day goes the same way whatever the selector:
//! walk, eat the apple, walk twice, rest on both benches, walk the last
//! leg, and then nothing can fire.
//!
//! The engine never reads a group. The net fires here exactly as it would
//! with no groups declared, and its ids, its events and its saved form are
//! the same.

// A crate root's `mod` looks beside it, so the path is spelled out: the net
// lives in `hike/net.rs`, the file the viewer includes too.
#[path = "hike/net.rs"]
mod net;

use petritype::{Launch, Net, Outcome, PlaceId};

use net::{Energy, build_hike};

/// How much energy the hiker has: the one token in `place`.
fn level(net: &Net, place: PlaceId) -> u32 {
    net.tokens(place)
        .find_map(|(_, value)| value.downcast_ref::<Energy>())
        .map_or(0, |energy| energy.level)
}

/// The places and the transitions in `group`, by name, in id order; `None`
/// for the nodes in no group.
fn members<'a>(net: &'a Net, group: Option<&str>) -> (Vec<&'a str>, Vec<&'a str>) {
    let places = net
        .places()
        .filter(|(_, info)| info.group == group)
        .map(|(_, info)| info.name)
        .collect();
    let transitions = net
        .transitions()
        .filter(|(_, info)| info.group == group)
        .map(|(_, info)| info.name)
        .collect();
    (places, transitions)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut net = build_hike()?;
    let energy = net.place_named("Energy").expect("a place");

    let groups: Vec<Option<&str>> = net.groups().map(Some).chain([None]).collect();
    for group in groups {
        let (places, transitions) = members(&net, group);
        println!(
            "{:<12} places {}; transitions {}",
            group.unwrap_or("(no group)"),
            places.join(", "),
            if transitions.is_empty() {
                "none".to_owned()
            } else {
                transitions.join(", ")
            },
        );
    }

    // One firing at a time, the net's own choice, each waited for until it
    // has landed or failed.
    let mut count = 0;
    while let Some(firing) = net.fire_with(None, Launch::WAIT)? {
        if let Some(failed) = firing.outcome().and_then(Outcome::failure) {
            return Err(failed.clone().into());
        }
        count += 1;
        let (_, info) = net
            .transitions()
            .find(|(id, _)| *id == firing.transition())
            .expect("a transition of this net");
        println!(
            "{count:>2}  {:<5} in {:<5} energy {}",
            info.name,
            info.group.unwrap_or("-"),
            level(&net, energy)
        );
    }
    let walked = net.place_named("Walked").expect("a place");
    println!(
        "walked {} legs, energy {} left",
        net.count(walked),
        level(&net, energy)
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use petritype::{Launch, Net, Outcome, TokenId};

    use super::members;
    use super::net::{Energy, build_hike};

    /// The places in declared order, as the stated run names them.
    const PLACES: [&str; 7] = [
        "Energy",
        "Trail",
        "Walked",
        "Pack",
        "Eaten",
        "Benches",
        "Rested At",
    ];

    /// One marking as the stated run writes it, places in declared order:
    /// the energy by its level, the rest by name, oldest first.
    type Written = [&'static [&'static str]; 7];

    /// The marking, place by place in declared order, each token as the
    /// stated run writes it.
    fn marking(net: &Net) -> Vec<Vec<String>> {
        PLACES
            .iter()
            .map(|name| {
                let place = net.place_named(name).expect("a place of the hike");
                net.tokens(place)
                    .map(|(_, value)| match value.downcast_ref::<Energy>() {
                        Some(energy) => energy.level.to_string(),
                        None => value.downcast_ref::<String>().expect("a string").clone(),
                    })
                    .collect()
            })
            .collect()
    }

    /// A written marking in [`marking`]'s form.
    fn written(places: Written) -> Vec<Vec<String>> {
        places
            .iter()
            .map(|tokens| tokens.iter().map(|&token| token.to_owned()).collect())
            .collect()
    }

    /// The ids in a place, oldest first.
    fn ids(net: &Net, name: &str) -> Vec<TokenId> {
        let place = net.place_named(name).expect("a place of the hike");
        net.tokens(place).map(|(id, _)| id).collect()
    }

    /// The names of the transitions enabled now.
    fn enabled(net: &Net) -> Vec<String> {
        net.enabled()
            .into_iter()
            .map(|id| {
                net.transitions()
                    .find(|(each, _)| *each == id)
                    .map(|(_, info)| info.name.to_owned())
                    .expect("a transition of the hike")
            })
            .collect()
    }

    /// The stated run: the start, then each firing with the marking after it.
    const START: Written = [
        &["3"],
        &["Leg 1", "Leg 2", "Leg 3", "Leg 4"],
        &[],
        &["Apple"],
        &[],
        &["Bench 1", "Bench 2"],
        &[],
    ];
    const RUN: [(&str, Written); 7] = [
        (
            "Walk",
            [
                &["1"],
                &["Leg 2", "Leg 3", "Leg 4"],
                &["Leg 1"],
                &["Apple"],
                &[],
                &["Bench 1", "Bench 2"],
                &[],
            ],
        ),
        (
            "Eat",
            [
                &["4"],
                &["Leg 2", "Leg 3", "Leg 4"],
                &["Leg 1"],
                &[],
                &["Apple"],
                &["Bench 1", "Bench 2"],
                &[],
            ],
        ),
        (
            "Walk",
            [
                &["2"],
                &["Leg 3", "Leg 4"],
                &["Leg 1", "Leg 2"],
                &[],
                &["Apple"],
                &["Bench 1", "Bench 2"],
                &[],
            ],
        ),
        (
            "Walk",
            [
                &["0"],
                &["Leg 4"],
                &["Leg 1", "Leg 2", "Leg 3"],
                &[],
                &["Apple"],
                &["Bench 1", "Bench 2"],
                &[],
            ],
        ),
        (
            "Rest",
            [
                &["1"],
                &["Leg 4"],
                &["Leg 1", "Leg 2", "Leg 3"],
                &[],
                &["Apple"],
                &["Bench 2"],
                &["Bench 1"],
            ],
        ),
        (
            "Rest",
            [
                &["2"],
                &["Leg 4"],
                &["Leg 1", "Leg 2", "Leg 3"],
                &[],
                &["Apple"],
                &[],
                &["Bench 1", "Bench 2"],
            ],
        ),
        (
            "Walk",
            [
                &["0"],
                &[],
                &["Leg 1", "Leg 2", "Leg 3", "Leg 4"],
                &[],
                &["Apple"],
                &[],
                &["Bench 1", "Bench 2"],
            ],
        ),
    ];

    /// The stated run, which the Python library holds its hike to as well: from the stated start, each transition fired by name
    /// while it is the only one enabled, the whole marking checked after
    /// each firing, and nothing enabled at the end. A leg, a snack and a
    /// bench keep their ids, passed on; each energy is a new token, and
    /// `Energy` holds one throughout. The engine's own stepping makes the
    /// same firings.
    #[test]
    fn the_hike_follows_its_stated_run() {
        let mut net = build_hike().expect("the hike builds");
        assert_eq!(marking(&net), written(START));
        let mut seeded: Vec<TokenId> = ["Trail", "Pack", "Benches"]
            .iter()
            .flat_map(|name| ids(&net, name))
            .collect();
        let mut energies = ids(&net, "Energy");
        for (number, (name, after)) in RUN.into_iter().enumerate() {
            let number = number + 1;
            assert_eq!(enabled(&net), [name], "before firing {number}");
            let transition = net.transition_named(name).expect("a transition");
            let firing = net
                .fire_with(transition, Launch::WAIT)
                .expect("it fires")
                .expect("a named fire launches or is refused");
            assert!(
                firing.outcome().is_some_and(Outcome::landed),
                "firing {number} lands"
            );
            assert_eq!(marking(&net), written(after), "after firing {number}");
            let energy = ids(&net, "Energy");
            assert_eq!(energy.len(), 1, "one energy token throughout");
            assert!(!energies.contains(&energy[0]), "each energy is a new token");
            energies.extend(energy);
        }
        assert!(enabled(&net).is_empty(), "nothing can fire at the end");
        let mut passed_on: Vec<TokenId> = ["Walked", "Eaten", "Rested At"]
            .iter()
            .flat_map(|name| ids(&net, name))
            .collect();
        seeded.sort();
        passed_on.sort();
        assert_eq!(passed_on, seeded, "every leg, snack and bench kept its id");

        // The engine's own steps make the same firings, with nothing to
        // choose between: one transition is enabled at a time, so each
        // maximal step launches one firing, until one launches none.
        let mut stepped = build_hike().expect("the hike builds");
        let names: Vec<String> = std::iter::from_fn(|| {
            let firings = stepped
                .step_with(Launch::WAIT)
                .expect("nothing stops the hike");
            let [firing] = &firings[..] else {
                assert!(firings.is_empty(), "one firing a step: {firings:?}");
                return None;
            };
            assert!(firing.outcome().is_some_and(Outcome::landed));
            stepped
                .transitions()
                .find(|(id, _)| *id == firing.transition())
                .map(|(_, info)| info.name.to_owned())
        })
        .collect();
        assert_eq!(names, RUN.map(|(name, _)| name));
        assert_eq!(marking(&stepped), marking(&net));
    }

    #[test]
    fn each_concern_is_a_group_and_the_shared_place_is_in_none() {
        let net = build_hike().expect("the hike builds");
        assert_eq!(net.groups().collect::<Vec<_>>(), ["Walk", "Eat", "Rest"]);
        assert_eq!(
            members(&net, Some("Walk")),
            (vec!["Trail", "Walked"], vec!["Walk"])
        );
        assert_eq!(
            members(&net, Some("Eat")),
            (vec!["Pack", "Eaten"], vec!["Eat"])
        );
        assert_eq!(
            members(&net, Some("Rest")),
            (vec!["Benches", "Rested At"], vec!["Rest"])
        );
        assert_eq!(members(&net, None), (vec!["Energy"], vec![]));
    }

    #[test]
    fn the_net_draws_each_group_as_a_dotted_frame() {
        let net = build_hike().expect("the hike builds");
        let text = petritype_dot::dot(&net);

        assert!(text.contains("\n  p0 [shape=oval"), "Energy is in no frame");
        for (cluster, (group, first)) in [("Walk", "p1"), ("Eat", "p3"), ("Rest", "p5")]
            .into_iter()
            .enumerate()
        {
            assert!(
                text.contains(&format!(
                    "  subgraph cluster_{cluster} {{\n    label=\"{group}\";\n    \
                     style=dotted;\n    {first} [shape=oval",
                )),
                "{group}: {text}"
            );
        }
        // Each transition takes two tokens and puts two back, and `Rest`
        // has its inhibitor arc too.
        assert_eq!(text.matches(" -> ").count(), 13);
    }
}
