//! A parcel distribution centre: receive, sort, stage, dispatch.
//!
//! Built as the conformance net `parcel-distribution` of the shared protocol
//! (`PROTOCOL.md` §11), which lives in [`net`] so that a runner can carry the
//! same file. It is finite and deterministic, because an example that is
//! also a test has to say what it expects.
//!
//! What it demonstrates: [`ResetArc`] with a least for a truck that loads
//! everything on the platform at once, once there are two parcels;
//! [`InhibitorArc`]s that let the last truck go once nothing more is
//! coming; and an output arc that points back at an input place (the parcels
//! left behind for the next truck).
//!
//! `main` draws the net, runs it to the end and prints what each truck
//! carried and where every parcel is. The tests below hold the run, the
//! net's shape, what the inhibitor arcs hold back, the
//! parcels' JSON, and the drawing.
//!
//! [`ResetArc`]: petritype::ResetArc
//! [`InhibitorArc`]: petritype::InhibitorArc

// A crate root's `mod` looks beside it, so the path is spelled out: the net
// lives in `parcel_distribution/net.rs`, the file a runner's example includes
// too.
#[path = "parcel_distribution/net.rs"]
mod net;

use std::error::Error;

use petritype::drivers::{self, Limits, Mode};
use petritype::{Event, Net, PlaceRef};

use net::{Parcel, ParcelDistribution, build_parcel_distribution};

/// The parcel ids held by a place, oldest first.
fn ids(net: &Net, place: PlaceRef<Parcel>) -> Vec<i64> {
    net.tokens(place.id())
        .filter_map(|(token, _)| net.token::<Parcel>(place.id(), token))
        .map(|parcel| parcel.id)
        .collect()
}

/// Each truck that went, in the order they went, and the parcel ids it
/// carried, read off the event log: what its firing produced in
/// `Dispatched`, where the parcels still are. Drains the log.
fn trucks(centre: &mut ParcelDistribution) -> Vec<(&'static str, Vec<i64>)> {
    let events: Vec<Event> = centre.net.drain_events().collect();
    let dispatched = centre.dispatched.id();
    events
        .iter()
        .filter_map(|event| {
            let Event::Landed {
                transition,
                produced,
                ..
            } = event
            else {
                return None;
            };
            let truck = if *transition == centre.dispatch_truck {
                "Dispatch Truck"
            } else if *transition == centre.dispatch_last_truck {
                "Dispatch Last Truck"
            } else {
                return None;
            };
            let load = produced
                .iter()
                .filter(|token| token.place == dispatched)
                .filter_map(|token| centre.net.token::<Parcel>(dispatched, token.id))
                .map(|parcel| parcel.id)
                .collect();
            Some((truck, load))
        })
        .collect()
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut centre = build_parcel_distribution()?;
    centre.net.record_events(true);
    println!("{}", petritype_dot::dot(&centre.net));

    let summary = drivers::run(&mut centre.net, Mode::Sequential, Limits::default())?;

    for (truck, load) in trucks(&mut centre) {
        println!("{truck} carried {load:?}");
    }
    println!(
        "dispatched, in order: {:?}",
        ids(&centre.net, centre.dispatched)
    );
    println!(
        "still on the platform: {:?}",
        ids(&centre.net, centre.staging)
    );
    println!(
        "still upstream: {:?} receiving, {:?} sorting",
        ids(&centre.net, centre.receiving),
        ids(&centre.net, centre.sorting),
    );
    println!(
        "{} firings, quiesced: {}",
        summary.counts.landed, summary.quiesced
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use petritype::serde_json::{self, json};
    use petritype::{
        ArcKind, CommandError, Count, Does, JsonCommand, Launch, NetError, Outcome, PlaceId,
        TransitionId,
    };

    /// A take arc of one token.
    const TAKE: ArcKind = ArcKind {
        does: Does::Take,
        count: Count::One,
    };

    /// An inhibitor arc of the default count, 1: enabled on no token at all.
    const INHIBIT: ArcKind = ArcKind {
        does: Does::Inhibit,
        count: Count::Number(1),
    };

    /// A reset arc with a least of `at_least`.
    const fn reset(at_least: u32) -> ArcKind {
        ArcKind {
            does: Does::Take,
            count: Count::All {
                at_least,
                at_most: None,
            },
        }
    }

    /// Builds the net and runs it to the end.
    fn run() -> ParcelDistribution {
        let mut centre = build_parcel_distribution().expect("the net builds");
        centre.net.record_events(true);
        let summary = drivers::run(&mut centre.net, Mode::Sequential, Limits::default())
            .expect("nothing fails");
        assert!(summary.quiesced, "the line empties itself");
        // Seven sorted, seven staged, and two trucks.
        assert_eq!(summary.counts.landed, 16);
        centre
    }

    /// A transition as the test reads it: its name, its input arcs (place,
    /// kind, name) and its output arcs (place, name), in declaration order.
    type Shape<'a> = (
        &'a str,
        Vec<(PlaceId, ArcKind, &'a str)>,
        Vec<(PlaceId, &'a str)>,
    );

    #[test]
    fn the_net_is_the_conformance_net_of_protocol_section_11() {
        let centre = build_parcel_distribution().expect("the net builds");
        let net = &centre.net;
        let places: Vec<(&str, bool)> = net
            .places()
            .map(|(_, info)| (info.name, info.serializable))
            .collect();
        assert_eq!(
            places,
            [
                ("Receiving", true),
                ("Sorting", true),
                ("Staging Area", true),
                ("Dispatched", true),
            ]
        );
        let ports: Vec<&str> = net
            .places()
            .filter(|(_, info)| info.port)
            .map(|(_, info)| info.name)
            .collect();
        assert_eq!(ports, ["Receiving"], "where parcels come in");
        assert!(net.is_encapsulated());
        let seeded: Vec<Parcel> = net
            .tokens(centre.receiving.id())
            .filter_map(|(token, _)| net.token::<Parcel>(centre.receiving.id(), token))
            .cloned()
            .collect();
        let one_to_seven: Vec<Parcel> = (1..=7).map(|id| Parcel { id, deferrals: 0 }).collect();
        assert_eq!(seeded, one_to_seven);
        for place in [centre.sorting, centre.staging, centre.dispatched] {
            assert_eq!(net.count(place.id()), 0, "empty at the start");
        }

        let (receiving, sorting, staging, dispatched) = (
            centre.receiving.id(),
            centre.sorting.id(),
            centre.staging.id(),
            centre.dispatched.id(),
        );
        let transitions: Vec<Shape> = net
            .transitions()
            .map(|(_, info)| {
                assert!(info.switched_on, "{} is switched on", info.name);
                assert!(info.params.is_empty(), "{} asks for nothing", info.name);
                (
                    info.name,
                    info.inputs
                        .iter()
                        .zip(info.input_names)
                        .map(|((place, kind), name)| (*place, *kind, name.as_str()))
                        .collect(),
                    info.outputs
                        .iter()
                        .zip(info.output_names)
                        .map(|(place, name)| (*place, name.as_str()))
                        .collect(),
                )
            })
            .collect();
        assert_eq!(
            transitions,
            [
                (
                    "Sort",
                    vec![(receiving, TAKE, "parcel")],
                    vec![(sorting, "parcel")]
                ),
                (
                    "Stage",
                    vec![(sorting, TAKE, "parcel")],
                    vec![(staging, "parcel")]
                ),
                (
                    "Dispatch Truck",
                    vec![(staging, reset(2), "parcels")],
                    vec![(dispatched, "dispatched"), (staging, "left")]
                ),
                (
                    "Dispatch Last Truck",
                    vec![
                        (staging, reset(1), "parcels"),
                        (receiving, INHIBIT, "receiving"),
                        (sorting, INHIBIT, "sorting"),
                    ],
                    vec![(dispatched, "dispatched"), (staging, "left")]
                ),
            ]
        );
        assert_eq!(
            net.transition_named("Dispatch Truck"),
            Some(centre.dispatch_truck)
        );
        assert_eq!(
            net.transition_named("Dispatch Last Truck"),
            Some(centre.dispatch_last_truck)
        );
    }

    #[test]
    fn every_parcel_is_dispatched_and_the_line_empties() {
        let centre = run();

        assert!(ids(&centre.net, centre.receiving).is_empty());
        assert!(ids(&centre.net, centre.sorting).is_empty());
        assert!(ids(&centre.net, centre.staging).is_empty());
        assert_eq!(ids(&centre.net, centre.dispatched), [1, 2, 3, 5, 6, 7, 4]);
    }

    /// Every firing in order: the parcels sorted and staged one at a time,
    /// then the first truck takes all seven and leaves parcel 4 behind
    /// alone, which the last truck takes.
    #[test]
    fn the_deferred_parcel_goes_on_the_last_truck() {
        let mut centre = run();
        let events: Vec<Event> = centre.net.drain_events().collect();
        let fired: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                Event::Landed { transition, .. } => Some(*transition),
                _ => None,
            })
            .collect();
        let named = |name: &str| centre.net.transition_named(name).expect("declared");
        let mut expected = vec![named("Sort"); 7];
        expected.extend([named("Stage"); 7]);
        expected.extend([centre.dispatch_truck, centre.dispatch_last_truck]);
        assert_eq!(fired, expected);

        let mut centre = run();
        assert_eq!(
            trucks(&mut centre),
            [
                ("Dispatch Truck", vec![1, 2, 3, 5, 6, 7]),
                ("Dispatch Last Truck", vec![4]),
            ]
        );
        let deferred: Vec<i64> = centre
            .net
            .tokens(centre.dispatched.id())
            .filter_map(|(token, _)| centre.net.token::<Parcel>(centre.dispatched.id(), token))
            .filter(|parcel| parcel.deferrals == 1)
            .map(|parcel| parcel.id)
            .collect();
        assert_eq!(deferred, [4]);
    }

    /// Fires the net's own choice and waits for it to land: the transition
    /// that fired, or `None` when nothing could.
    fn fire_choice(centre: &mut ParcelDistribution) -> Option<TransitionId> {
        let firing = centre
            .net
            .fire_with(None, Launch::WAIT)
            .expect("nothing stops the centre")?;
        assert!(
            firing.outcome().is_some_and(Outcome::landed),
            "nothing fails"
        );
        Some(firing.transition())
    }

    /// `Dispatch Last Truck` waits while `Sorting` or `Receiving` holds a
    /// parcel, however many are on the platform, and `Dispatch Truck` waits
    /// for two: the enabled sets the shared transcript `04` shows.
    #[test]
    fn the_last_truck_waits_until_nothing_more_is_coming() {
        let mut centre = build_parcel_distribution().expect("the net builds");
        let (truck, last) = (centre.dispatch_truck, centre.dispatch_last_truck);
        let fire = |centre: &mut ParcelDistribution, times: usize| {
            for _ in 0..times {
                fire_choice(centre).expect("a firing");
            }
        };

        // Seven sorted, one staged: one parcel on the platform, six upstream.
        fire(&mut centre, 8);
        assert_eq!(centre.net.count(centre.staging.id()), 1);
        assert!(
            !centre.net.transition_status(truck).unwrap().enabled,
            "one parcel is not a load"
        );
        assert!(
            !centre.net.transition_status(last).unwrap().enabled,
            "six are still in Sorting"
        );

        // Two on the platform: the first truck could go, the last may not.
        fire(&mut centre, 1);
        assert!(centre.net.transition_status(truck).unwrap().enabled);
        assert!(
            !centre.net.transition_status(last).unwrap().enabled,
            "five are still in Sorting"
        );

        // All seven staged: both could go, and the first declared does.
        fire(&mut centre, 5);
        assert_eq!(centre.net.count(centre.staging.id()), 7);
        assert_eq!(centre.net.enabled(), [truck, last]);
        assert_eq!(fire_choice(&mut centre), Some(truck));
        assert_eq!(ids(&centre.net, centre.staging), [4], "left behind alone");
        assert_eq!(centre.net.enabled(), [last]);
        assert_eq!(fire_choice(&mut centre), Some(last));
        assert_eq!(fire_choice(&mut centre), None);
    }

    /// A parcel is `{"id", "deferrals"}` in JSON, `deferrals` 0 when left
    /// out; the wire's `inject` lands at `Receiving`, the port, and nowhere
    /// else.
    #[test]
    fn the_parcels_as_json() {
        let centre = run();
        let last = centre
            .net
            .tokens(centre.dispatched.id())
            .last()
            .map(|(token, _)| token)
            .expect("seven dispatched");
        assert_eq!(
            centre.net.json(centre.dispatched.id(), last),
            Some(Ok(json!({"id": 4, "deferrals": 1})))
        );
        assert_eq!(
            serde_json::from_value::<Parcel>(json!({"id": 8})).unwrap(),
            Parcel {
                id: 8,
                deferrals: 0
            }
        );

        let mut centre = build_parcel_distribution().expect("the net builds");
        let inject = |place: &str| JsonCommand::Extend {
            place: place.to_owned(),
            tokens: vec![json!({"id": 8})],
        };
        centre
            .net
            .apply_json(inject("Receiving"))
            .expect("Receiving is the port");
        assert_eq!(ids(&centre.net, centre.receiving), [1, 2, 3, 4, 5, 6, 7, 8]);
        let refused = centre.net.apply_json(inject("Sorting")).unwrap_err();
        assert!(
            matches!(refused, CommandError::Net(NetError::EncapsulatedNet { .. })),
            "{refused:?}"
        );
        assert!(ids(&centre.net, centre.sorting).is_empty());
    }

    #[test]
    fn the_truck_loads_the_whole_platform_at_once() {
        let centre = build_parcel_distribution().expect("the net builds");
        let text = petritype_dot::dot(&centre.net);

        // A `ResetArc` with a least is drawn with a filled square at its
        // tail, a least of 2 beside it, and each truck writes back to the
        // place it empties; the last truck's inhibitor arcs end in the
        // literature's small circle.
        assert_eq!(text.matches("dir=both, arrowtail=box").count(), 2);
        assert_eq!(text.matches(r#"taillabel="2""#).count(), 1);
        assert_eq!(text.matches("arrowhead=odot").count(), 2);
        // Each output arc is labelled at its head with what it declares, not
        // with its name: `Sort` and `Stage` pass their parcel on, and each
        // truck passes on some of what it took to `Dispatched` and puts at
        // most as many new parcels back on the platform.
        let outputs: Vec<&str> = text
            .lines()
            .filter(|line| line.starts_with("  t") && line.contains(" -> p"))
            .collect();
        assert_eq!(
            outputs,
            [
                r#"  t0 -> p1 [color=black, penwidth=1, headlabel="passes on parcel"];"#,
                r#"  t1 -> p2 [color=black, penwidth=1, headlabel="passes on parcel"];"#,
                r#"  t2 -> p3 [color=black, penwidth=1, headlabel="passes on parcels\n0..as many as parcels"];"#,
                r#"  t2 -> p2 [color=black, penwidth=1, headlabel="0..as many as parcels"];"#,
                r#"  t3 -> p3 [color=black, penwidth=1, headlabel="passes on parcels\n0..as many as parcels"];"#,
                r#"  t3 -> p2 [color=black, penwidth=1, headlabel="0..as many as parcels"];"#,
            ]
        );
    }
}
