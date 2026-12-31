//! Completion criteria and the key `completed` (`rules/nets-inside-nets.md` 25): the
//! tests that Python and Rust write under the same names. The nets are the van and
//! its depot (`support::van`). A firing "under way" is reserved, in flight and
//! between tries in turn. What the topology gives on the wire and what a drawing
//! shows are tested beside the runner and the drawings.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    BuildError, ExternalState, Filter, FilterRefusal, Firing, Guard, GuardRefusal, KeyInfo,
    KeyKind, Lent, Nested, Net, NetBuilder, NetError, NotEnabledReason, OutputArc, Parameter,
    PathStep, PlaceRef, QuantityRef, Reach, ReadArc, TakeArc, Unjudged,
};

use crate::support;
use support::van::{
    Held, NobodyAtHome, Parcel, Places, WAYS, Way, depot, depot_with, fire, goal, ids, in_van,
    is_completed, keys, may_park, parcel, parked, place, put, status, still, van, van_completed,
    van_in, van_with, within,
};

const MODES: [Mode; 2] = [Mode::Sequential, Mode::Concurrent];

fn lost() -> Filter {
    Filter::equal("mark", "lost")
}

/// A transition of a van that takes along `input`, passes `held` and hands on what
/// it took.
fn moves(
    b: &mut NetBuilder,
    (name, held): (&str, &Held),
    input: TakeArc<Parcel>,
    output: PlaceRef<Parcel>,
) {
    let kept = held.clone();
    held.declare(b.transition(
        name,
        (input.named("parcel"),),
        (output.named("moved").passing_on("parcel"),),
        move |parcel: Lent<Parcel>| {
            kept.pass()?;
            Ok::<_, NobodyAtHome>((parcel.pass_on(),))
        },
    ));
}

/// A transition of a van that takes an order, passes `held` and puts a new parcel,
/// marked `mark`, along `output`.
fn brings(
    b: &mut NetBuilder,
    (name, held): (&str, &Held),
    mark: &'static str,
    output: OutputArc<Parcel>,
) {
    let orders = b.place::<u32>("Orders");
    #[cfg(feature = "serde")]
    b.serializable(orders);
    b.seed(orders, [1]);
    let kept = held.clone();
    held.declare(b.transition(
        name,
        (TakeArc::new(orders).named("order"),),
        (output,),
        move |_: Lent<u32>| {
            kept.pass()?;
            Ok::<_, NobodyAtHome>((parcel(mark),))
        },
    ));
}

/// What `seen` of a depot is while a firing of `transition` of its van is under way.
fn while_under_way(
    depot: &mut Net,
    (transition, held): (&str, &Held),
    seen: impl FnOnce(&mut Net),
) {
    let mut firing: Option<Firing> = None;
    in_van(depot, &mut |van| firing = Some(held.begin(van, transition)));
    seen(depot);
    held.end(depot, in_van, &firing.unwrap());
}

/// Whether the first van is completed, asked of it and read from its key.
fn both(depot: &Net) -> Option<bool> {
    let completed = van_completed(depot);
    assert_eq!(keys(depot, "Vans")[0], completed, "the key says the same");
    completed
}

#[test]
fn a_net_is_completed_while_all_its_criteria_are_met() {
    let mut depot = depot([van(1, 3)]);
    assert_eq!(both(&depot), Some(false));
    in_van(&mut depot, &mut |van| {
        fire(van, "Deliver");
    });
    assert_eq!(both(&depot), Some(true));
    for (to_deliver, delivered) in [(0, 3), (1, 4)] {
        let one_unmet = van(to_deliver, delivered);
        assert_eq!(
            one_unmet.completed(),
            Some(false),
            "{to_deliver} {delivered}"
        );
    }
}

#[test]
fn a_net_that_declares_no_criteria_says_so() {
    let plain = van_with(0, 4, 0, |_, _| {});
    assert_eq!(plain.completed(), None);
    assert!(plain.completion_criteria().is_empty());
    assert_eq!(van(0, 4).completion_criteria().len(), 2);
}

#[test]
fn completion_does_not_last() {
    let mut depot = depot([van(0, 4)]);
    assert_eq!(both(&depot), Some(true));
    within(&mut depot, "Vans", |van| put(van, "To deliver", ""));
    assert_eq!(both(&depot), Some(false));
    in_van(&mut depot, &mut |van| {
        fire(van, "Deliver");
    });
    assert_eq!(both(&depot), Some(true));
}

#[test]
fn a_token_that_a_firing_took_counts_for_at_most_and_not_for_at_least() {
    for way in WAYS {
        for from_delivered in [false, true] {
            let held = Held::new(way);
            let van = van_with(usize::from(!from_delivered), 4, 0, |b, places| {
                goal(b, places);
                let truck = b.place::<Parcel>("Truck");
                let source = if from_delivered {
                    places.delivered
                } else {
                    places.to_deliver
                };
                moves(b, ("Unload", &held), TakeArc::new(source), truck);
            });
            let mut depot = depot([van]);
            assert_eq!(both(&depot), Some(from_delivered), "{way:?}");
            while_under_way(&mut depot, ("Unload", &held), |depot| {
                assert_eq!(both(depot), Some(false), "{way:?} {from_delivered}");
            });
            assert_eq!(both(&depot), Some(!from_delivered), "{way:?}");
        }
    }
}

#[test]
fn a_criterion_with_both_limits_counts_a_token_taken_for_one_of_them() {
    for way in WAYS {
        for filter in [None, Some(Filter::equal("mark", ""))] {
            let held = Held::new(way);
            let van = van_with(0, 4, 0, |b, places| {
                let criterion = b.completion_criterion(places.delivered);
                let criterion = criterion.at_least(4).at_most(9);
                if let Some(filter) = filter.clone() {
                    criterion.filter(filter);
                }
                let truck = b.place::<Parcel>("Truck");
                moves(b, ("Unload", &held), TakeArc::new(places.delivered), truck);
            });
            let mut depot = depot([van]);
            assert_eq!(both(&depot), Some(true));
            while_under_way(&mut depot, ("Unload", &held), |depot| {
                assert_eq!(both(depot), Some(false), "{way:?} {filter:?}");
            });
        }
    }
}

#[test]
fn a_token_that_is_coming_counts_for_at_most_and_not_for_at_least() {
    for way in WAYS {
        for (empty, capacity) in [
            (true, None),
            (true, Some(9)),
            (false, None),
            (false, Some(9)),
        ] {
            let held = Held::new(way);
            let van = van_with(0, 4, 0, |b, places| {
                goal(b, places);
                let bin = b.place::<Parcel>("Bin");
                if let Some(capacity) = capacity {
                    b.capacity(bin, capacity);
                }
                if empty {
                    b.completion_criterion(bin).at_most(0);
                } else {
                    b.seed(bin, vec![parcel(""); 3]);
                    b.completion_criterion(bin).at_least(4);
                }
                brings(b, ("Collect", &held), "", bin.named("bin"));
            });
            let mut depot = depot([van]);
            assert_eq!(both(&depot), Some(empty));
            while_under_way(&mut depot, ("Collect", &held), |depot| {
                assert_eq!(both(depot), Some(false), "{way:?} {empty} {capacity:?}");
            });
            assert_eq!(both(&depot), Some(!empty));
        }
    }
}

#[test]
fn what_is_coming_is_the_most_that_a_firing_may_put() {
    type Declares = fn(OutputArc<Parcel>) -> OutputArc<Parcel>;
    let cases: [(&str, Declares, bool); 4] = [
        ("any number", |arc| arc.at_least(0).at_most_any(), false),
        ("as many as allowed", |arc| arc.at_least(0).at_most(2), true),
        ("one more", |arc| arc.at_least(0).at_most(3), false),
        (
            "as many as were taken",
            |arc| arc.as_many_as("parcel"),
            true,
        ),
    ];
    for way in WAYS {
        for (what, declares, during) in cases {
            let held = Held::new(way);
            // Of the two that it may hold at most, one is there; the firing takes it and
            // gives the room of its own token back.
            let van = van_with(0, 0, 1, |b, places| {
                b.completion_criterion(places.returned).at_most(2);
                let kept = held.clone();
                held.declare(b.transition(
                    "Sort",
                    (TakeArc::new(places.returned).named("parcel"),),
                    (declares(places.returned.named("returned")),),
                    move |_: Lent<Parcel>| {
                        kept.pass()?;
                        Ok::<_, NobodyAtHome>((vec![parcel("")],))
                    },
                ));
            });
            let mut depot = depot([van]);
            while_under_way(&mut depot, ("Sort", &held), |depot| {
                assert_eq!(both(depot), Some(during), "{way:?} {what}");
            });
            assert_eq!(both(&depot), Some(true));
        }
    }
}

/// The numbers that an output arc of a batch transition declares are for one time.
#[test]
fn a_batch_firing_brings_what_each_of_its_times_may_put() {
    for way in WAYS {
        for (orders, during) in [(2, true), (3, false)] {
            let held = Held::new(way);
            let van = van_with(0, 0, 0, |b, places| {
                b.completion_criterion(places.returned).at_most(5);
                let from = b.place::<u32>("Orders");
                b.seed(from, 0..orders);
                let kept = held.clone();
                let mut collect = b.transition(
                    "Collect",
                    (TakeArc::new(from).list_of(1).named("orders"),),
                    (places.returned.named("returned").count(2),),
                    move |orders: Vec<Lent<u32>>| {
                        kept.pass()?;
                        Ok::<_, NobodyAtHome>((vec![parcel(""); 2 * orders.len()],))
                    },
                );
                collect.batch();
                held.declare(collect);
            });
            let mut depot = depot([van]);
            while_under_way(&mut depot, ("Collect", &held), |depot| {
                assert_eq!(both(depot), Some(during), "{way:?} {orders}");
            });
            assert_eq!(both(&depot), Some(during));
        }
    }
}

/// What a firing of the depot that took the van may put into it, or remove, is
/// counted while the van is out with it.
#[test]
fn what_a_firing_around_may_put_into_the_net_it_took_is_coming() {
    let cases = [
        ("any number", Reach::new("Returned"), None, false),
        (
            "one",
            Reach::new("Returned").at_least(0).at_most(1),
            None,
            false,
        ),
        (
            "a removal alone",
            Reach::new("Returned").removes_at_most(1),
            None,
            true,
        ),
        (
            "another place",
            Reach::new("Delivered").at_least(0).at_most(1),
            None,
            true,
        ),
        (
            "one, with a filter",
            Reach::new("Returned").at_least(0).at_most(1),
            Some(lost()),
            false,
        ),
    ];
    for way in WAYS {
        for (what, reach, filter, during) in &cases {
            let held = Held::new(way);
            let van = van_with(0, 4, 0, |b, places| {
                goal(b, places);
                let criterion = b.completion_criterion(places.returned).at_most(0);
                if let Some(filter) = filter {
                    criterion.filter(filter.clone());
                }
            });
            let mut depot = depot_with(vec![van], None, |b, vans, _| {
                let loaded = b.place_nested::<Net>("Loaded");
                let kept = held.clone();
                held.declare(b.transition(
                    "Load",
                    (TakeArc::new(vans).reaching([reach.clone()]).named("van"),),
                    (loaded.named("van").passing_on("van"),),
                    move |van: Lent<Net>| {
                        kept.pass()?;
                        Ok::<_, NobodyAtHome>((van.pass_on(),))
                    },
                ));
            });
            assert_eq!(both(&depot), Some(true));
            let (vans, token) = (place(&depot, "Vans"), ids(&depot, "Vans")[0]);
            let firing = held.begin(&mut depot, "Load");
            let taken = depot.taken_token(vans, token).unwrap();
            let seen = taken.nested().unwrap()[0].1.completed();
            assert_eq!(seen, Some(*during), "{way:?} {what}");
            held.end(&mut depot, |net, f| f(net), &firing);
            assert_eq!(keys(&depot, "Loaded"), [Some(true)], "nothing was put");
        }
    }
}

/// A firing of the depot that must remove a parcel from `Returned` and may put one
/// there leaves no more than there were. For a filter it may exchange one that is not
/// lost for one that is.
#[test]
fn what_a_firing_around_must_remove_makes_up_for_what_it_may_put_but_for_a_filter() {
    for way in WAYS {
        for (most, filter, during) in [
            (1, None, true),
            (1, Some(lost()), true),
            (0, Some(lost()), false),
        ] {
            let held = Held::new(way);
            let van = van_with(0, 0, &["refused"], |b, places| {
                let criterion = b.completion_criterion(places.returned).at_most(most);
                if let Some(filter) = filter.clone() {
                    criterion.filter(filter);
                }
            });
            let mut depot = depot_with(vec![van], None, |b, vans, _| {
                let sorted = b.place_nested::<Net>("Sorted");
                let kept = held.clone();
                let reach = Reach::new("Returned").at_least(0).at_most(1).removes(1);
                held.declare(b.transition(
                    "Sort",
                    (TakeArc::new(vans).reaching([reach]).named("van"),),
                    (sorted.named("van").passing_on("van"),),
                    move |van: Lent<Net>| {
                        kept.pass()?;
                        let returned = van.place_ref::<Parcel>("Returned").unwrap();
                        let (first, _) = van.tokens(returned.id()).next().unwrap();
                        van.net().remove(returned, first).unwrap();
                        Ok::<_, NobodyAtHome>((van.pass_on(),))
                    },
                ));
            });
            assert_eq!(both(&depot), Some(true));
            let (vans, token) = (place(&depot, "Vans"), ids(&depot, "Vans")[0]);
            let firing = held.begin(&mut depot, "Sort");
            let taken = depot.taken_token(vans, token).unwrap();
            let seen = taken.nested().unwrap()[0].1.completed();
            assert_eq!(seen, Some(during), "{way:?} {most} {filter:?}");
            held.end(&mut depot, |net, f| f(net), &firing);
            assert_eq!(keys(&depot, "Sorted"), [Some(true)]);
        }
    }
}

#[test]
fn a_token_that_a_firing_only_reads_is_present() {
    for way in WAYS {
        let held = Held::new(way);
        let van = van_with(0, 4, 0, |b, places| {
            goal(b, places);
            let log = b.place::<u32>("Log");
            let kept = held.clone();
            held.declare(b.transition(
                "Check",
                (ReadArc::new(places.delivered).named("parcel"),),
                (log.named("log"),),
                move |_: &Parcel| {
                    kept.pass()?;
                    Ok::<_, NobodyAtHome>((1_u32,))
                },
            ));
        });
        let mut depot = depot([van]);
        while_under_way(&mut depot, ("Check", &held), |depot| {
            assert_eq!(both(depot), Some(true), "{way:?}");
        });
    }
}

/// `Unload`, which can take a delivered parcel and which nothing launches.
fn unloads(b: &mut NetBuilder, places: Places) {
    let truck = b.place::<Parcel>("Truck");
    let held = Held::new(Way::Reserved);
    moves(b, ("Unload", &held), TakeArc::new(places.delivered), truck);
}

#[test]
fn an_enabled_transition_changes_no_count() {
    let van = van_with(0, 4, 0, |b, places| {
        goal(b, places);
        unloads(b, places);
    });
    assert!(status(&van, "Unload").enabled);
    assert_eq!(both(&depot([van])), Some(true));
}

fn none_lost(b: &mut NetBuilder, places: Places) {
    goal(b, places);
    b.completion_criterion(places.returned)
        .at_most(0)
        .filter(lost());
}

#[test]
fn a_criterion_with_a_filter_counts_only_the_tokens_it_accepts() {
    let filters = [
        lost(),
        Filter::function("is lost", |parcel: &Parcel| parcel.mark == "lost"),
        Filter::equal("mark", Parameter::named("sought")),
    ];
    for filter in filters {
        let mut van = van_with(0, 4, &["refused"], |b, places| {
            goal(b, places);
            b.param("sought", "lost".to_owned());
            b.completion_criterion(places.returned)
                .at_most(0)
                .filter(filter.clone());
        });
        assert_eq!(van.completed(), Some(true), "{filter:?}");
        put(&mut van, "Returned", "lost");
        assert_eq!(van.completed(), Some(false), "{filter:?}");
    }
}

#[test]
fn a_coming_token_counts_as_if_the_filter_accepted_it() {
    for way in WAYS {
        for mark in ["refused", "lost"] {
            let held = Held::new(way);
            let van = van_with(0, 4, 0, |b, places| {
                none_lost(b, places);
                brings(
                    b,
                    ("Collect", &held),
                    mark,
                    places.returned.named("returned"),
                );
            });
            let mut depot = depot([van]);
            while_under_way(&mut depot, ("Collect", &held), |depot| {
                assert_eq!(both(depot), Some(false), "{way:?} {mark}");
            });
            assert_eq!(both(&depot), Some(mark == "refused"));
        }
    }
}

#[test]
fn a_token_that_a_firing_took_is_shown_to_the_filter() {
    for way in WAYS {
        for mark in ["refused", "lost"] {
            let held = Held::new(way);
            let van = van_with(0, 4, &[mark], |b, places| {
                none_lost(b, places);
                let shelf = b.place::<Parcel>("Shelf");
                moves(b, ("Store", &held), TakeArc::new(places.returned), shelf);
            });
            let mut depot = depot([van]);
            while_under_way(&mut depot, ("Store", &held), |depot| {
                assert_eq!(both(depot), Some(mark == "refused"), "{way:?} {mark}");
            });
            assert_eq!(both(&depot), Some(true));
        }
    }
}

/// `Sort` took a parcel that is not lost. It may put another back, which may be
/// lost: the van is not completed while it is under way. Where it passes the parcel
/// on to the place it came from, that same parcel comes back.
#[test]
fn a_parcel_that_a_firing_may_exchange_counts_as_if_the_filter_accepted_it() {
    for way in WAYS {
        for (mark, passes, during) in [
            ("refused", false, false),
            ("refused", true, true),
            ("lost", false, false),
            ("lost", true, false),
        ] {
            let held = Held::new(way);
            let van = van_with(0, 4, &[mark], |b, places| {
                none_lost(b, places);
                let returned = places.returned;
                if passes {
                    moves(b, ("Sort", &held), TakeArc::new(returned), returned);
                    return;
                }
                let kept = held.clone();
                held.declare(b.transition(
                    "Sort",
                    (TakeArc::new(returned).named("parcel"),),
                    (returned.named("returned"),),
                    move |_: Lent<Parcel>| {
                        kept.pass()?;
                        Ok::<_, NobodyAtHome>((parcel("refused"),))
                    },
                ));
            });
            let mut depot = depot([van]);
            while_under_way(&mut depot, ("Sort", &held), |depot| {
                assert_eq!(both(depot), Some(during), "{way:?} {mark} {passes}");
            });
            assert_eq!(both(&depot), Some(mark == "refused" || !passes));
        }
    }
}

/// A firing that takes two and passes on one of them, one that puts a new one in place
/// of the other, and one that takes one, passes it on and puts a new one beside it: of
/// each the larger of what it took and what it may put is counted, as the filter accepts
/// them.
#[test]
fn a_firing_that_passes_some_on_and_puts_others_counts_the_most_it_may_come_to() {
    for way in WAYS {
        for (marks, most, during) in [
            (["lost", ""], 1, true),
            (["lost", "lost"], 1, false),
            (["lost", "lost"], 2, true),
        ] {
            let held = Held::new(way);
            let van = van_with(0, 0, &marks, |b, places| {
                let returned = places.returned;
                b.completion_criterion(returned)
                    .at_most(most)
                    .filter(lost());
                let kept = held.clone();
                held.declare(b.transition(
                    "Pick",
                    (TakeArc::new(returned).list_of(2).named("parcels"),),
                    (returned.named("returned").passing_on("parcels").count(1),),
                    move |mut parcels: Vec<Lent<Parcel>>| {
                        kept.pass()?;
                        Ok::<_, NobodyAtHome>((parcels.remove(0).pass_on(),))
                    },
                ));
            });
            let mut depot = depot([van]);
            while_under_way(&mut depot, ("Pick", &held), |depot| {
                assert_eq!(both(depot), Some(during), "{way:?} {marks:?} {most}");
            });
        }
        // The third parcel, which the filter refuses, stays: with it the counts alone
        // do not decide.
        for (most, during) in [(2, true), (1, false)] {
            let held = Held::new(way);
            let van = van_with(0, 0, &["lost", "lost", ""], |b, places| {
                let returned = places.returned;
                b.completion_criterion(returned)
                    .at_most(most)
                    .filter(lost());
                let kept = held.clone();
                held.declare(b.transition(
                    "Swap one",
                    (TakeArc::new(returned).list_of(2).named("parcels"),),
                    (
                        returned.named("returned").passing_on("parcels").count(1),
                        returned.named("new"),
                    ),
                    move |mut parcels: Vec<Lent<Parcel>>| {
                        kept.pass()?;
                        Ok::<_, NobodyAtHome>((parcels.remove(0).pass_on(), parcel("")))
                    },
                ));
            });
            let mut depot = depot([van]);
            while_under_way(&mut depot, ("Swap one", &held), |depot| {
                assert_eq!(both(depot), Some(during), "{way:?} {most}");
            });
        }
        for (mark, most, during) in [("", 1, true), ("lost", 1, false), ("lost", 2, true)] {
            let held = Held::new(way);
            let van = van_with(0, 0, &[mark], |b, places| {
                let returned = places.returned;
                b.completion_criterion(returned)
                    .at_most(most)
                    .filter(lost());
                let kept = held.clone();
                held.declare(b.transition(
                    "Split",
                    (TakeArc::new(returned).named("parcel"),),
                    (
                        returned.named("returned").passing_on("parcel"),
                        returned.named("rest"),
                    ),
                    move |one: Lent<Parcel>| {
                        kept.pass()?;
                        Ok::<_, NobodyAtHome>((one.pass_on(), parcel("")))
                    },
                ));
            });
            let mut depot = depot([van]);
            while_under_way(&mut depot, ("Split", &held), |depot| {
                assert_eq!(both(depot), Some(during), "{way:?} {mark} {most}");
            });
        }
    }
}

/// `Sort` passes `first` on, and puts one parcel back that may be another than `second`.
#[test]
fn a_firing_that_passes_one_parcel_on_and_exchanges_another_counts_the_most_that_may_be_accepted() {
    for way in WAYS {
        for (marks, most, during) in [
            (["lost", "refused"], 1, false),
            (["lost", "refused"], 2, true),
            (["refused", "refused"], 1, true),
            (["refused", "refused"], 0, false),
            (["lost", "lost"], 2, true),
            (["lost", "lost"], 1, false),
        ] {
            let held = Held::new(way);
            let van = van_with(0, 0, &marks, |b, places| {
                let returned = places.returned;
                b.completion_criterion(returned)
                    .at_most(most)
                    .filter(lost());
                let kept = held.clone();
                held.declare(b.transition(
                    "Sort",
                    (
                        TakeArc::new(returned).named("first"),
                        TakeArc::new(returned).named("second"),
                    ),
                    (
                        returned.named("first").passing_on("first"),
                        returned.named("second"),
                    ),
                    move |first: Lent<Parcel>, second: Lent<Parcel>| {
                        kept.pass()?;
                        Ok::<_, NobodyAtHome>((first.pass_on(), (*second).clone()))
                    },
                ));
            });
            let mut depot = depot([van]);
            while_under_way(&mut depot, ("Sort", &held), |depot| {
                assert_eq!(both(depot), Some(during), "{way:?} {marks:?} {most}");
            });
            let lost = marks.iter().filter(|mark| **mark == "lost").count();
            assert_eq!(both(&depot), Some(lost <= most as usize));
        }
    }
}

/// Whether a parcel is lost, which fails for one that is smudged.
fn unreadable() -> Filter {
    Filter::function("is lost", |parcel: &Parcel| {
        assert!(parcel.mark != "smudged", "the label cannot be read");
        parcel.mark == "lost"
    })
}

/// At least 1 lost parcel and at most 2. With 2 parcels in all, `at_most` is met whatever
/// the filter says, also where the filter fails. `at_least` still asks it.
#[test]
fn if_all_the_tokens_there_can_be_are_no_more_than_at_most_it_is_met() {
    for (marks, answer) in [
        (&["lost", "refused"][..], true),
        (&["lost", "lost"], true),
        (&["refused", "refused"], false),
        (&["lost", "refused", "refused"], true),
        (&["lost", "lost", "lost"], false),
        (&["lost", "smudged"], true),
        (&["smudged", "refused"], false),
    ] {
        let depot = depot([van_with(0, 0, marks, |b, places| {
            b.completion_criterion(places.returned)
                .at_least(1)
                .at_most(2)
                .filter(unreadable());
        })]);
        assert_eq!(both(&depot), Some(answer), "{marks:?}");
    }
}

/// At least 1 lost parcel present, and at most `most` of those present, out and coming. A
/// firing takes the first parcel and puts one back, brings one, or takes the whole van.
#[test]
fn if_all_the_tokens_there_can_be_once_a_firing_has_ended_are_no_more_than_at_most_it_is_met() {
    for (does, marks, most, during) in [
        ("exchanges one", &["refused", "lost"][..], 2, true),
        ("exchanges one", &["refused", "lost"], 1, false),
        ("exchanges one", &["refused", "refused"], 2, false),
        ("exchanges one", &["refused", "lost", "refused"], 2, true),
        ("brings one", &["lost", "refused"], 3, true),
        ("brings one", &["lost", "refused"], 1, false),
        ("removes one and may put one", &["lost", "refused"], 2, true),
        (
            "removes one and may put one",
            &["lost", "refused"],
            1,
            false,
        ),
        ("removes one and may put one", &["lost", "lost"], 2, true),
        (
            "removes one and may put one",
            &["lost", "lost", "refused"],
            2,
            false,
        ),
    ] {
        for (way, filter) in WAYS
            .into_iter()
            .flat_map(|way| [(way, lost()), (way, unreadable())])
        {
            let case = format!("{does} {marks:?} {most} {way:?} {filter:?}");
            let held = Held::new(way);
            let van = van_with(0, 0, marks, |b, places| {
                let returned = places.returned;
                b.completion_criterion(returned)
                    .at_least(1)
                    .at_most(most)
                    .filter(filter);
                let orders = b.place::<Parcel>("Orders");
                b.seed(orders, [parcel("")]);
                let kept = held.clone();
                held.declare(
                    b.transition(
                        "Collect",
                        (TakeArc::new(if does == "exchanges one" {
                            returned
                        } else {
                            orders
                        })
                        .named("parcel"),),
                        (returned.named("returned"),),
                        move |_: Lent<Parcel>| {
                            kept.pass()?;
                            Ok::<_, NobodyAtHome>((parcel("lost"),))
                        },
                    ),
                );
            });
            if does != "removes one and may put one" {
                let mut depot = depot([van]);
                while_under_way(&mut depot, ("Collect", &held), |depot| {
                    assert_eq!(both(depot), Some(during), "{case}");
                });
                continue;
            }
            let mut depot = depot_with(vec![van], None, |b, vans, parked| {
                let kept = held.clone();
                let reach = Reach::new("Returned").removes(1).at_least(0).at_most(1);
                held.declare(b.transition(
                    "Sort",
                    (TakeArc::new(vans).reaching([reach]).named("van"),),
                    (parked.named("parked"),),
                    move |van: Lent<Net>| {
                        kept.pass()?;
                        let returned = van.place_ref::<Parcel>("Returned").unwrap();
                        let (first, _) = van.tokens(returned.id()).next().unwrap();
                        van.net().remove(returned, first).unwrap();
                        Ok::<_, NobodyAtHome>((1_u32,))
                    },
                ));
            });
            let (vans, token) = (place(&depot, "Vans"), ids(&depot, "Vans")[0]);
            let firing = held.begin(&mut depot, "Sort");
            let taken = depot.taken_token(vans, token).unwrap();
            assert_eq!(
                taken.nested().unwrap()[0].1.completed(),
                Some(during),
                "{case}"
            );
            held.end(&mut depot, |net, f| f(net), &firing);
        }
    }
}

/// A garage is completed while no van in it is loaded. `Wash` takes an empty van and
/// passes it back, and with a reach it may have loaded it.
#[test]
fn a_token_passed_back_counts_as_unchanged_only_where_no_reach_could_change_it() {
    for way in WAYS {
        for reaches in [false, true] {
            let held = Held::new(way);
            let mut b = still();
            let boxes = b.place::<u32>("Boxes");
            b.port(boxes);
            let van = b.build().unwrap();
            let mut b = still();
            let vans = b.place_nested::<Net>("Vans");
            b.seed(vans, [van]);
            let loaded = Filter::function("is loaded", |van: &Net| {
                van.count(van.place_named("Boxes").unwrap()) > 0
            });
            b.completion_criterion(vans).at_most(0).filter(loaded);
            let mut arc = TakeArc::new(vans);
            if reaches {
                arc = arc.reaching([Reach::new("Boxes").at_least(0).at_most(1)]);
            }
            let kept = held.clone();
            held.declare(b.transition(
                "Wash",
                (arc.named("van"),),
                (vans.named("washed").passing_on("van"),),
                move |van: Lent<Net>| {
                    kept.pass()?;
                    Ok::<_, NobodyAtHome>((van.pass_on(),))
                },
            ));
            let mut garage = b.build().unwrap();
            assert_eq!(garage.completed(), Some(true));
            let firing = held.begin(&mut garage, "Wash");
            assert_eq!(garage.completed(), Some(!reaches), "{way:?} {reaches}");
            held.end(&mut garage, |net, f| f(net), &firing);
            assert_eq!(garage.completed(), Some(true));
        }
    }
}

/// `Load` took the van. It removes one parcel of `Returned` and puts one there. With
/// two lost, one that it removes is lost.
#[test]
fn what_a_firing_around_removes_makes_up_only_for_a_parcel_that_the_filter_accepts() {
    for way in WAYS {
        for (marks, during) in [
            (["refused", "refused"], false),
            (["lost", "refused"], false),
            (["lost", "lost"], true),
        ] {
            let held = Held::new(way);
            let most = marks.iter().filter(|mark| **mark == "lost").count() as u32;
            let van = van_with(0, 0, &marks, |b, places| {
                b.completion_criterion(places.returned)
                    .at_most(most)
                    .filter(lost());
            });
            let mut depot = depot_with(vec![van], None, |b, vans, parked| {
                let kept = held.clone();
                let reach = Reach::new("Returned").removes(1).count(1);
                held.declare(b.transition(
                    "Load",
                    (TakeArc::new(vans).reaching([reach]).named("van"),),
                    (parked.named("parked"),),
                    move |van: Lent<Net>| {
                        kept.pass()?;
                        let returned = van.place_ref::<Parcel>("Returned").unwrap();
                        let (first, _) = van.tokens(returned.id()).next().unwrap();
                        van.net().remove(returned, first).unwrap();
                        van.net().put(returned, parcel("refused")).unwrap();
                        Ok::<_, NobodyAtHome>((1_u32,))
                    },
                ));
            });
            assert_eq!(both(&depot), Some(true));
            let (vans, token) = (place(&depot, "Vans"), ids(&depot, "Vans")[0]);
            let firing = held.begin(&mut depot, "Load");
            let taken = depot.taken_token(vans, token).unwrap();
            let seen = taken.nested().unwrap()[0].1.completed();
            assert_eq!(seen, Some(during), "{way:?} {marks:?}");
            held.end(&mut depot, |net, f| f(net), &firing);
        }
    }
}

#[test]
fn several_criteria_can_name_one_place() {
    for (signed, others, answer) in [
        (2, 3, true),
        (1, 3, false),
        (2, 4, false),
        (1, 5, false),
        (5, 0, true),
    ] {
        let mut van = van_with(0, 0, 0, |b, places| {
            let signed = Filter::equal("mark", "signed");
            b.completion_criterion(places.delivered)
                .at_least(2)
                .filter(signed);
            b.completion_criterion(places.delivered).at_most(5);
        });
        for _ in 0..signed {
            put(&mut van, "Delivered", "signed");
        }
        for _ in 0..others {
            put(&mut van, "Delivered", "");
        }
        assert_eq!(van.completed(), Some(answer), "{signed} {others}");
    }
}

/// A van whose subnet place `Trailer` has the port `Hold`, with a parcel marked
/// `mark`, on which its criterion is as `declares` it. `Load` takes from the port,
/// in the trailer where `inside`, or else in the van.
fn van_with_a_hold(
    mark: &str,
    load: Option<(&Held, bool)>,
    declares: impl FnOnce(&mut NetBuilder, PlaceRef<Parcel>),
) -> Net {
    let mut t = still();
    let hold = t.place::<Parcel>("Hold");
    t.port(hold);
    t.key(hold, "mark", |parcel: &Parcel| parcel.mark.clone());
    t.seed(hold, [parcel(mark)]);
    if let Some((held, true)) = load {
        let road = t.place::<Parcel>("Road");
        moves(&mut t, ("Load", held), TakeArc::new(hold), road);
    }
    let trailer = t.build().unwrap();
    van_with(0, 4, 0, |b, places| {
        goal(b, places);
        let trailer = b.subnet_place("Trailer", trailer);
        let hold = b.port_of::<Parcel>(trailer, "Hold");
        declares(b, hold);
        if let Some((held, false)) = load {
            let road = b.place::<Parcel>("Road");
            moves(b, ("Load", held), TakeArc::new(hold), road);
        }
    })
}

/// Calls `f` with the trailer of the first van of a depot.
fn in_trailer(depot: &mut Net, f: &mut dyn FnMut(&mut Net)) {
    in_van(depot, &mut |van| {
        let trailer = place(van, "Trailer");
        van.subnet_scope(trailer, |trailer| f(trailer)).unwrap();
    });
}

/// The port `Hold` of a van's trailer.
fn hold_of(van: &Net) -> PlaceRef<Parcel> {
    van.port_ref(place(van, "Trailer"), "Hold").unwrap()
}

#[test]
fn a_criterion_can_name_a_port_of_a_subnet() {
    let mut lost_one = depot([van_with_a_hold("lost", None, |b, hold| {
        b.completion_criterion(hold).at_most(0).filter(lost());
    })]);
    assert_eq!(both(&lost_one), Some(false));
    in_van(&mut lost_one, &mut |van| {
        let hold = hold_of(van);
        van.take(hold, 1);
    });
    assert_eq!(both(&lost_one), Some(true));

    for way in WAYS {
        for inside in [false, true] {
            for (at_least, [before, during, after]) in
                [(true, [true, false, false]), (false, [false, false, true])]
            {
                let held = Held::new(way);
                let mut depot = depot([van_with_a_hold("", Some((&held, inside)), |b, hold| {
                    if at_least {
                        b.completion_criterion(hold).at_least(1);
                    } else {
                        b.completion_criterion(hold).at_most(0);
                    }
                })]);
                let owner = if inside { in_trailer } else { in_van };
                assert_eq!(both(&depot), Some(before));
                let mut firing = None;
                owner(&mut depot, &mut |net| {
                    firing = Some(held.begin(net, "Load"));
                });
                assert_eq!(both(&depot), Some(during), "{way:?} {inside}");
                held.end(&mut depot, owner, &firing.unwrap());
                assert_eq!(both(&depot), Some(after), "{way:?} {inside}");
            }
        }
    }
}

/// The port has no capacity, and the firing takes nothing there: only what is coming
/// tells of it, on either side.
#[test]
fn a_criterion_counts_what_firings_across_a_port_bring() {
    for way in WAYS {
        for of_the_trailer in [true, false] {
            for filter in [None, Some(lost())] {
                let held = Held::new(way);
                let mut t = still();
                let hold = t.place::<Parcel>("Hold");
                t.port(hold);
                t.key(hold, "mark", |parcel: &Parcel| parcel.mark.clone());
                if of_the_trailer {
                    let criterion = t.completion_criterion(hold).at_most(0);
                    if let Some(filter) = filter.clone() {
                        criterion.filter(filter);
                    }
                } else {
                    brings(&mut t, ("Load", &held), "", hold.named("hold"));
                }
                let trailer = t.build().unwrap();
                let mut van = van_with(0, 4, 0, |b, _| {
                    let trailer = b.subnet_place("Trailer", trailer);
                    let hold = b.port_of::<Parcel>(trailer, "Hold");
                    if of_the_trailer {
                        brings(b, ("Load", &held), "", hold.named("hold"));
                    } else {
                        let criterion = b.completion_criterion(hold).at_most(0);
                        if let Some(filter) = filter.clone() {
                            criterion.filter(filter);
                        }
                    }
                });
                let on = place(&van, "Trailer");
                let judged = |van: &Net| {
                    if of_the_trailer {
                        van.subnet(on).unwrap().completed()
                    } else {
                        van.completed()
                    }
                };
                let owner = |van: &mut Net, f: &mut dyn FnMut(&mut Net)| {
                    if of_the_trailer {
                        f(van);
                    } else {
                        van.subnet_scope(on, |trailer| f(trailer)).unwrap();
                    }
                };
                assert_eq!(judged(&van), Some(true));
                let mut firing = None;
                owner(&mut van, &mut |net| firing = Some(held.begin(net, "Load")));
                assert_eq!(judged(&van), Some(false), "{way:?} {of_the_trailer}");
                if way == Way::Reserved {
                    let cancelled = firing.take().unwrap();
                    owner(&mut van, &mut |net| {
                        net.cancel(cancelled.id()).unwrap();
                    });
                    assert_eq!(judged(&van), Some(true));
                    owner(&mut van, &mut |net| firing = Some(held.begin(net, "Load")));
                    assert_eq!(judged(&van), Some(false));
                }
                held.end(&mut van, owner, &firing.unwrap());
                let landed = Some(filter.is_some());
                assert_eq!(judged(&van), landed, "{way:?} {of_the_trailer}");
                let hold = hold_of(&van);
                van.take(hold, 1);
                assert_eq!(judged(&van), Some(true));
            }
        }
    }
}

/// A parcel that a firing of the net around took from the port counts for the subnet's
/// `at_most` until that firing lands.
#[test]
fn a_criterion_of_a_subnet_counts_what_firings_around_it_take() {
    for way in WAYS {
        let held = Held::new(way);
        let mut t = still();
        let hold = t.place::<Parcel>("Hold");
        t.port(hold);
        t.seed(hold, [parcel("")]);
        t.completion_criterion(hold).at_most(0);
        let trailer = t.build().unwrap();
        let mut van = van_with(0, 4, 0, |b, _| {
            let trailer = b.subnet_place("Trailer", trailer);
            let hold = b.port_of::<Parcel>(trailer, "Hold");
            let road = b.place::<Parcel>("Road");
            moves(b, ("Load", &held), TakeArc::new(hold), road);
        });
        let on = place(&van, "Trailer");
        let completed = |van: &Net| van.subnet(on).unwrap().completed();
        assert_eq!(completed(&van), Some(false));
        let firing = held.begin(&mut van, "Load");
        assert_eq!(completed(&van), Some(false), "{way:?}");
        held.end(&mut van, |net, f| f(net), &firing);
        assert_eq!(completed(&van), Some(true), "{way:?}");
    }
}

/// A tank with at least 10 and at most 50 litres, `litres` in it, and `Pump`, which
/// takes and puts as given, where given.
macro_rules! tank {
    ($number:ty, $litres:expr, $held:expr, $tolerance:expr, $take:expr, $put:expr) => {{
        let (held, take, put): (&Held, Option<$number>, Option<$number>) = ($held, $take, $put);
        let mut b = still();
        let tank = b.quantitative_place::<$number>("Tank");
        b.seed_amount(tank, $litres);
        $tolerance(&mut b, tank);
        let orders = b.place::<u32>("Orders");
        b.seed(orders, [1]);
        let kept = held.clone();
        let mut pump = b.transition(
            "Pump",
            (TakeArc::new(orders).named("order"),),
            (),
            move |_: Lent<u32>| kept.pass(),
        );
        if let Some(take) = take {
            pump.amount_arc(tank.take(take).named("out"));
        }
        if let Some(put) = put {
            pump.amount_arc(tank.put(put).named("in"));
        }
        held.declare(pump);
        b.completion_criterion(tank)
            .at_least(10 as $number)
            .at_most(50 as $number);
        b.build().unwrap()
    }};
}

#[test]
fn a_criterion_on_a_quantitative_place_counts_amounts() {
    fn seen(net: &mut Net, held: &Held, during: bool, after: bool, what: &str) {
        let firing = held.begin(net, "Pump");
        assert_eq!(net.completed(), Some(during), "{:?} {what}", held.way);
        held.end(net, |net, f| f(net), &firing);
        assert_eq!(net.completed(), Some(after), "{:?} {what}", held.way);
    }
    for way in WAYS {
        for (litres, take, put, during) in [
            (20, Some(15), None, false),
            (45, Some(10), None, true),
            (55, Some(10), None, false),
            (45, None, Some(5), true),
            (45, None, Some(6), false),
            (5, None, Some(10), false),
            (45, Some(10), Some(12), true),
            (45, Some(10), Some(16), false),
            (60, Some(60), Some(20), false),
        ] {
            let left = litres - take.unwrap_or(0) + put.unwrap_or(0);
            let after = (10..=50).contains(&left);
            let what = format!("{litres} {take:?} {put:?}");
            let held = Held::new(way);
            let exact = |_: &mut NetBuilder, _: QuantityRef<i64>| {};
            let mut whole = tank!(i64, litres, &held, exact, take, put);
            seen(&mut whole, &held, during, after, &what);
            let held = Held::new(way);
            let real = |litres: i64| litres as f64;
            let (take, put) = (take.map(real), put.map(real));
            let exact = |_: &mut NetBuilder, _: QuantityRef<f64>| {};
            let mut tank = tank!(f64, real(litres), &held, exact, take, put);
            seen(&mut tank, &held, during, after, &what);
        }
    }

    // Judged with the tolerances, as the place's own limits are.
    for (litres, answer) in [
        (9.995, true),
        (9.98, false),
        (50.005, true),
        (50.02, false),
        (10.0, true),
        (50.0, true),
        (30.0, true),
    ] {
        let tolerant = |b: &mut NetBuilder, tank| b.absolute_tolerance(tank, 0.01);
        let held = Held::new(Way::Reserved);
        let net = tank!(f64, litres, &held, tolerant, None, None);
        assert_eq!(net.completed(), Some(answer), "{litres}");
        let none = |_: &mut NetBuilder, _: QuantityRef<f64>| {};
        let exact = tank!(f64, litres, &held, none, None, None);
        let within = (10.0..=50.0).contains(&litres);
        assert_eq!(exact.completed(), Some(within), "{litres}");
    }
}

#[test]
fn an_amount_of_any_size_that_is_coming_is_more_than_any_most() {
    for way in WAYS {
        let held = Held::new(way);
        let mut b = still();
        let tank = b.quantitative_place::<f64>("Tank");
        b.seed_amount(tank, 20.0);
        let orders = b.place::<u32>("Orders");
        b.seed(orders, [1]);
        let kept = held.clone();
        held.declare(b.transition(
            "Pump",
            (TakeArc::new(orders).named("order"),),
            (tank.put_by_function().at_most_any().named("in"),),
            move |_: Lent<u32>| {
                kept.pass()?;
                Ok::<_, NobodyAtHome>((3.0,))
            },
        ));
        b.completion_criterion(tank).at_least(10.0).at_most(50.0);
        let mut net = b.build().unwrap();
        assert_eq!(net.completed(), Some(true));
        let firing = held.begin(&mut net, "Pump");
        assert_eq!(net.completed(), Some(false), "{way:?}");
        held.end(&mut net, |net, f| f(net), &firing);
        assert_eq!(net.completed(), Some(true));
    }
}

/// A completed van that carries `inner` in its place `Hitch`, with what `declares`
/// says of that place.
fn carrying(inner: Net, declares: impl FnOnce(&mut NetBuilder, PlaceRef<Net>)) -> Net {
    van_with(0, 4, 0, |b, places| {
        goal(b, places);
        let hitch = b.place_nested::<Net>("Hitch");
        b.seed(hitch, [inner]);
        declares(b, hitch);
    })
}

/// A criterion on `Hitch` that `filter` accepts one of its nets.
fn asks(filter: Filter) -> impl FnOnce(&mut NetBuilder, PlaceRef<Net>) {
    move |b, hitch| {
        b.completion_criterion(hitch).at_least(1).filter(filter);
    }
}

#[test]
fn a_net_inside_counts_only_through_a_filter() {
    assert_eq!(carrying(van(1, 0), |_, _| {}).completed(), Some(true));
    for (inner, answer) in [(van(1, 0), false), (van(0, 4), true)] {
        let van = carrying(inner, asks(is_completed()));
        assert_eq!(van.completed(), Some(answer));
    }
    let plain = van_with(0, 4, 0, |_, _| {});
    let van = carrying(plain, asks(is_completed()));
    assert_eq!(van.completed(), Some(false), "the key is absent");
}

/// A token that carries two nets, or none.
#[derive(Debug, Default)]
struct Convoy {
    nets: Vec<(&'static str, Net)>,
}

impl Nested for Convoy {
    fn nets(&self) -> Vec<(&str, &Net)> {
        self.nets.iter().map(|(name, net)| (*name, net)).collect()
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        self.nets
            .iter_mut()
            .map(|(name, net)| (*name, net))
            .collect()
    }
}

#[test]
fn the_key_is_true_false_or_absent_by_the_nets_of_the_token() {
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Is {
        Done,
        NotDone,
        Without,
    }
    let make = |is: Is| match is {
        Is::Done => van(0, 4),
        Is::NotDone => van(0, 0),
        Is::Without => van_with(0, 4, 0, |_, _| {}),
    };
    for left in [Is::Done, Is::NotDone, Is::Without] {
        for right in [Is::Done, Is::NotDone, Is::Without] {
            let key = if [left, right].contains(&Is::NotDone) {
                Some(false)
            } else if [left, right].contains(&Is::Done) {
                Some(true)
            } else {
                None
            };
            let mut b = still();
            let convoys = b.place_nested::<Convoy>("Convoys");
            let nets = vec![("left", make(left)), ("right", make(right))];
            b.seed(convoys, [Convoy { nets }, Convoy::default()]);
            let net = b.build().unwrap();
            assert_eq!(keys(&net, "Convoys"), [key, None], "{left:?} {right:?}");
        }
    }
}

#[test]
fn an_arc_on_completed_waits_until_the_net_is_completed() {
    // The delivered parcels of the van that was parked.
    let build = || {
        let seen = Arc::new(AtomicU32::new(0));
        let noted = Arc::clone(&seen);
        let mut b = still();
        let vans = b.place_nested::<Net>("Vans");
        b.seed(vans, [van(3, 1)]);
        b.place::<u32>("Parked");
        b.transition(
            "Park",
            (TakeArc::new(vans).filter(is_completed()).named("van"),),
            (),
            move |van: Lent<Net>| {
                let count = |name| van.count(place(&van, name)) as u32;
                noted.store(
                    10 * count("To deliver") + count("Delivered"),
                    Ordering::SeqCst,
                );
            },
        )
        .inline();
        (b.build().unwrap(), seen)
    };
    for mode in MODES {
        let (mut depot, seen) = build();
        let summary = drivers::run(&mut depot, mode, Limits::default()).unwrap();
        assert_eq!(summary.counts.launched, 4, "{mode:?}");
        assert_eq!(seen.load(Ordering::SeqCst), 4, "{mode:?}");
    }
    for how in ["left to the net", "by name", "step"] {
        let (mut depot, seen) = build();
        let park = depot.transition_named("Park").unwrap();
        for _ in 0..3 {
            assert!(!may_park(&depot), "{how}");
            match how {
                "by name" => {
                    let refused = depot.fire(park).unwrap_err();
                    assert!(matches!(refused, NetError::NotEnabled { .. }));
                }
                "step" => assert!(depot.step().unwrap().is_empty()),
                _ => {}
            }
            if how == "left to the net" {
                depot.fire(None).unwrap().expect("a parcel is delivered");
            } else {
                in_van(&mut depot, &mut |van| {
                    fire(van, "Deliver");
                });
            }
        }
        assert!(may_park(&depot), "{how}");
        assert_eq!(seen.load(Ordering::SeqCst), 0, "{how}");
        match how {
            "step" => assert_eq!(depot.step().unwrap().len(), 1),
            "by name" => drop(depot.fire(park).unwrap()),
            _ => drop(depot.fire(None).unwrap()),
        }
        assert_eq!(seen.load(Ordering::SeqCst), 4, "{how}");
    }
}

fn not_enabled(net: &mut Net, transition: &str) -> (String, NotEnabledReason) {
    let transition = net.transition_named(transition).unwrap();
    let refused = net.fire(transition).unwrap_err();
    let said = refused.to_string();
    let NetError::NotEnabled { reason, .. } = refused else {
        panic!("{refused}")
    };
    (said, *reason)
}

const ABSENT: &str = "key \"completed\" of token 0 at place \"Vans\" is absent: its nets declare \
                      no completion criteria";

#[test]
fn an_absent_key_is_told_where_the_transition_is_not_enabled() {
    let plain = || van_with(0, 4, 0, |_, _| {});
    let mut depot = depot([plain()]);
    let told = status(&depot, "Park");
    assert!(!told.enabled && told.failure_inside.is_none());
    let absent = told.no_completion_criteria.unwrap();
    assert_eq!(
        (&*absent.name, absent.id),
        ("Vans", Some(ids(&depot, "Vans")[0]))
    );
    let (said, reason) = not_enabled(&mut depot, "Park");
    assert!(said.ends_with(&format!("no binding; {ABSENT}")), "{said}");
    let NotEnabledReason::NoCompletionCriteria { reason, token } = reason else {
        panic!("{reason:?}")
    };
    assert_eq!((*reason, *token), (NotEnabledReason::NoBinding, absent));

    let unfinished = || Some(Filter::equal("completed", false));
    assert!(!may_park(&depot_with(
        vec![plain()],
        unfinished(),
        |_, _, _| {}
    )));
    assert!(may_park(&depot_with(
        vec![van(0, 0)],
        unfinished(),
        |_, _, _| {}
    )));
    for vans in [vec![van(0, 0)], vec![van(0, 0), van(0, 0)]] {
        let told = status(&support::van::depot(vans), "Park");
        assert!(!told.enabled && told.no_completion_criteria.is_none());
    }
    let told = status(&support::van::depot([van(0, 4), plain()]), "Park");
    assert!(told.enabled && told.no_completion_criteria.is_none());
    // An inhibitor arc that counts vans which are not completed is closed by one that
    // lacks the key.
    let closed = depot_with(vec![plain()], None, |b, vans, parked| {
        let arc = petritype::InhibitorArc::new(vans).filter(Filter::not_equal("completed", true));
        b.transition("Close", (), (parked.named("parked"),), || (1_u32,))
            .inhibitor(arc.named("van"))
            .inline();
    });
    let told = status(&closed, "Close");
    assert!(!told.enabled && told.no_completion_criteria.is_some());
}

#[test]
fn completed_and_quiescent_are_independent() {
    let working = van_with(0, 4, 0, |b, places| {
        goal(b, places);
        unloads(b, places);
    });
    let depot = depot([working, van(0, 2)]);
    assert_eq!(keys(&depot, "Vans"), [Some(true), Some(false)]);
    let on = place(&depot, "Vans");
    let quiescent = petritype::Query::from(Filter::equal("quiescent", true));
    let stuck = ids(&depot, "Vans")[1];
    assert_eq!(depot.query_ids(&quiescent).unwrap(), [(on, stuck)]);
}

#[test]
fn completion_stops_and_refuses_nothing() {
    for mode in MODES {
        let mut van = van_with(5, 0, 0, |b, places| {
            b.completion_criterion(places.delivered).at_least(1);
        });
        let summary = drivers::run(&mut van, mode, Limits::default()).unwrap();
        assert_eq!(summary.counts.launched, 5, "{mode:?}");
        assert_eq!(van.completed(), Some(true));

        let unfinished = support::van::van(0, 0);
        let mut depot = depot_with(vec![unfinished], None, |_, _, _| {});
        assert_eq!(keys(&depot, "Vans"), [Some(false)]);
        drivers::run(&mut depot, mode, Limits::default()).unwrap();
        assert_eq!(parked(&depot), 1, "{mode:?}");
    }
}

/// The filter of a criterion that cannot read a smudged label.
fn is_lost() -> Filter {
    Filter::function("is lost", |parcel: &Parcel| match &*parcel.mark {
        "smudged" => panic!("the label cannot be read"),
        mark => mark == "lost",
    })
}

fn none_seen_lost(b: &mut NetBuilder, places: Places) {
    b.completion_criterion(places.returned)
        .at_most(0)
        .filter(is_lost());
}

const FAILED: &str = "key \"completed\" of token 0 at place \"Vans\" is false because the \
                      completion criterion on \"Returned\" in its net could not be judged: \
                      panicked: the label cannot be read";

#[test]
fn a_criterion_whose_filter_fails_makes_the_key_false() {
    let mut depot = depot([van_with(0, 4, &["smudged"], |b, places| {
        goal(b, places);
        none_seen_lost(b, places);
    })]);
    assert_eq!(both(&depot), Some(false));
    let (on, token) = (place(&depot, "Vans"), ids(&depot, "Vans")[0]);
    let net = depot.nested(on, token).unwrap()[0].1.id();
    let told = status(&depot, "Park");
    assert!(!told.enabled && !told.enabling_failed);
    let failure = told.failure_inside.unwrap();
    assert_eq!(
        (failure.key, failure.token.id, failure.net),
        ("completed", Some(token), net)
    );
    let step = PathStep::Token {
        place: on,
        token,
        net: String::new(),
    };
    assert_eq!(failure.path, [step]);
    let Unjudged::Criterion { name, subnet, .. } = &failure.what else {
        panic!("{:?}", failure.what)
    };
    assert_eq!((&**name, subnet), ("Returned", &None));
    let (said, _) = not_enabled(&mut depot, "Park");
    assert!(said.ends_with(&format!("no binding; {FAILED}")), "{said}");

    // Not completed whatever the filter says: before the failure, after it, and by
    // another token of the same place.
    let marks: [(usize, &[&str], bool); 3] = [
        (1, &["smudged"], true),
        (1, &["smudged"], false),
        (0, &["smudged", "lost"], false),
    ];
    for (to_deliver, returned, first) in marks {
        let mut van = van_with(to_deliver, 4, 0, |b, places| {
            if first {
                none_seen_lost(b, places);
            }
            goal(b, places);
            if !first {
                none_seen_lost(b, places);
            }
        });
        for mark in returned {
            put(&mut van, "Returned", mark);
        }
        let told = status(&support::van::depot([van]), "Park");
        assert!(
            !told.enabled && told.failure_inside.is_none(),
            "{returned:?}"
        );
    }

    let enough = van_with(0, 4, &["smudged", "lost"], |b, places| {
        b.completion_criterion(places.returned)
            .at_least(1)
            .filter(is_lost());
    });
    assert!(may_park(&support::van::depot([enough])), "one is enough");
}

/// A net whose `Drain oil` is enabled as `guard` says.
fn car(guard: Guard, external: bool) -> Net {
    let mut b = still();
    let oil = b.place::<u32>("Oil");
    b.seed(oil, [1]);
    let mut drain = b.transition(
        "Drain oil",
        (TakeArc::new(oil).named("oil"),),
        (),
        |_: Lent<u32>| (),
    );
    drain.inline().guard(guard);
    if external {
        drain.reads_external_state(ExternalState::new());
    }
    b.build().unwrap()
}

fn willing(says: impl Fn() -> bool + Send + Sync + 'static) -> Guard {
    Guard::function("willing", ("oil",), move |_: &u32| says())
}

#[test]
fn a_failure_deeper_down_is_named_through_the_criterion_that_reads_it() {
    let stuck = || car(willing(|| panic!("the valve sticks")), false);
    let quiescent = || Filter::equal("quiescent", true);
    let mut depot = depot([carrying(stuck(), asks(quiescent()))]);
    let failure = status(&depot, "Park").failure_inside.unwrap();
    assert_eq!(failure.key, "completed");
    let Unjudged::Transition { name, .. } = &failure.what else {
        panic!("{:?}", failure.what)
    };
    assert_eq!(name, "Drain oil");
    assert_eq!(failure.path.len(), 2);
    let words = "in its net could not be judged: panicked: the valve sticks";
    assert!(
        failure.to_string().ends_with(&format!(
            "is false because transition \"Drain oil\" {words}"
        )),
        "{failure}"
    );
    in_van(&mut depot, &mut |van| {
        within(van, "Hitch", |car| {
            let drain = car.transition_named("Drain oil").unwrap();
            car.switch_off(drain).unwrap();
        });
    });
    assert!(may_park(&depot));

    // A filter that refuses the trailer whatever its guard would have said.
    let never = Filter::function("never", |_: &Net| false);
    let refuses = Filter::all_of([quiescent(), never]);
    let told = status(
        &support::van::depot([carrying(stuck(), asks(refuses))]),
        "Park",
    );
    assert!(!told.enabled && told.failure_inside.is_none());
}

/// The way down to a net in a port of a subnet goes into the subnet, then through the
/// port.
#[test]
fn a_failure_in_a_port_of_a_subnet_is_named_by_the_way_through_it() {
    let mut t = still();
    let bay = t.place_nested::<Net>("Bay");
    t.port(bay);
    t.seed(bay, [van_with(0, 4, &["smudged"], none_seen_lost)]);
    let trailer = t.build().unwrap();
    let mut depot = depot([van_with(0, 4, 0, |b, places| {
        goal(b, places);
        let trailer = b.subnet_place("Trailer", trailer);
        let bay = b.port_of::<Net>(trailer, "Bay");
        b.completion_criterion(bay)
            .at_least(1)
            .filter(is_completed());
    })]);
    let failure = status(&depot, "Park").failure_inside.unwrap();
    let Unjudged::Criterion { name, .. } = &failure.what else {
        panic!("{:?}", failure.what)
    };
    assert_eq!(name, "Returned");
    let mut names = Vec::new();
    in_van(&mut depot, &mut |van| {
        let on = place(van, "Trailer");
        assert_eq!(failure.path[1], PathStep::Subnet { place: on });
        let trailer = van.subnet(on).unwrap();
        let PathStep::Token { place: bay, .. } = failure.path[2] else {
            panic!("{:?}", failure.path)
        };
        let (_, info) = trailer.places().find(|(id, _)| *id == bay).unwrap();
        names.push(info.name.to_owned());
    });
    assert_eq!((names, failure.path.len()), (vec!["Bay".to_owned()], 3));
    // The filter of a criterion on a port, which fails itself, is named by the port.
    let failing = van_with_a_hold("smudged", None, |b, hold| {
        b.completion_criterion(hold).at_most(0).filter(is_lost());
    });
    let failure = status(&support::van::depot([failing]), "Park").failure_inside;
    assert!(
        failure.unwrap().to_string().contains(
            "because the completion criterion on port \"Hold\" of \"Trailer\" in its net"
        ),
    );
}

/// No place holds the trailer while a firing of the van has it, so no way down leads
/// to it.
#[test]
fn a_failure_in_a_net_that_a_firing_took_is_named_at_the_criterion() {
    let held = Held::new(Way::Reserved);
    let trailer = van_with(0, 4, &["smudged"], none_seen_lost);
    let van = carrying(trailer, |b, hitch| {
        b.completion_criterion(hitch)
            .at_most(0)
            .filter(is_completed());
        let yard = b.place_nested::<Net>("Yard");
        held.declare(b.transition(
            "Unhitch",
            (TakeArc::new(hitch).named("trailer"),),
            (yard.named("trailer").passing_on("trailer"),),
            |trailer: Lent<Net>| (trailer.pass_on(),),
        ));
    });
    let mut depot = depot([van]);
    let named = |depot: &Net| {
        let failure = status(depot, "Park").failure_inside.unwrap();
        assert_eq!(failure.error.message, "the label cannot be read");
        let Unjudged::Criterion { name, .. } = failure.what else {
            panic!("{:?}", failure.what)
        };
        (name, failure.path.len())
    };
    let mut firing = None;
    in_van(&mut depot, &mut |van| {
        firing = Some(held.begin(van, "Unhitch"))
    });
    assert_eq!(named(&depot), ("Hitch".to_owned(), 1));
    in_van(&mut depot, &mut |van| {
        van.cancel(firing.as_ref().unwrap().id()).unwrap();
    });
    assert_eq!(named(&depot), ("Returned".to_owned(), 2));
}

/// A filter that counts its calls and answers no, or fails while `fails` is not 0.
fn counted() -> (Filter, Arc<AtomicU32>, Arc<AtomicU32>) {
    let (calls, fails) = (Arc::<AtomicU32>::default(), Arc::<AtomicU32>::default());
    let (called, failing) = (Arc::clone(&calls), Arc::clone(&fails));
    let filter = Filter::function("is lost", move |_: &Parcel| {
        called.fetch_add(1, Ordering::SeqCst);
        assert_eq!(
            failing.load(Ordering::SeqCst),
            0,
            "the label cannot be read"
        );
        false
    });
    (filter, calls, fails)
}

/// Stops the net and its vans checking what they keep, which asks more.
fn unchecked(mut depot: Net) -> Net {
    depot.check_kept_answers(false);
    for at in 0..ids(&depot, "Vans").len() {
        let (on, token) = (place(&depot, "Vans"), ids(&depot, "Vans")[at]);
        let stop = |nets: &mut [(&str, &mut Net)]| nets[0].1.check_kept_answers(false);
        depot.nested_scope(on, token, stop).unwrap();
    }
    depot
}

#[test]
fn the_key_completed_is_worked_out_only_when_it_is_read() {
    let (filter, calls, fails) = counted();
    let asked = || calls.swap(0, Ordering::SeqCst);
    let twice = |returned: usize| {
        van_with(0, 4, returned, |b, places| {
            for most in [0, 1] {
                b.completion_criterion(places.returned)
                    .at_most(most)
                    .filter(filter.clone());
            }
        })
    };
    let mut plain = unchecked(depot_with(vec![twice(2)], None, |_, _, _| {}));
    plain.transition_statuses();
    plain.firable().unwrap();
    in_van(&mut plain, &mut |van| {
        drivers::run(van, Mode::Sequential, Limits::default()).unwrap();
    });
    assert_eq!(asked(), 0, "nothing reads the key");
    let there = Some(Filter::present("completed"));
    let present = unchecked(depot_with(vec![twice(1)], there, |_, _, _| {}));
    assert!(may_park(&present));
    assert_eq!(
        asked(),
        0,
        "that the key is there is told without working it out"
    );

    let mut depot = unchecked(depot_with(
        vec![twice(2)],
        Some(is_completed()),
        |b, vans, parked| {
            let arc = TakeArc::new(vans).filter(Filter::not_equal("completed", false));
            b.transition(
                "Tow",
                (arc.named("van"),),
                (parked.named("parked"),),
                |_: Lent<Net>| (1_u32,),
            )
            .inline();
        },
    ));
    let enabled = depot.transition_statuses();
    assert!(enabled.iter().all(|status| status.enabled));
    assert_eq!(asked(), 2, "once of each parcel, in one piece of work");
    assert!(may_park(&depot));
    assert_eq!(asked(), 0, "nothing has changed since");
    fails.store(1, Ordering::SeqCst);
    within(&mut depot, "Vans", |van| {
        put(van, "To deliver", "");
        put(van, "Returned", "");
    });
    asked();
    depot.transition_statuses();
    assert_eq!(
        asked(),
        3,
        "a call that failed is not made again in its piece of work"
    );
    fails.store(0, Ordering::SeqCst);
    assert!(may_park(&depot));
    assert_eq!(asked(), 3, "and is made again in the next");
}

#[test]
fn a_change_that_no_criterion_reads_has_no_filter_asked_again() {
    let (filter, calls, _) = counted();
    let mut van = van_with(0, 4, 1, |b, places| {
        b.completion_criterion(places.returned)
            .at_most(0)
            .filter(filter);
    });
    van.check_kept_answers(false);
    let asked = || calls.swap(0, Ordering::SeqCst);
    assert_eq!((van.completed(), asked()), (Some(true), 1));
    put(&mut van, "To deliver", "");
    let deliver = van.transition_named("Deliver").unwrap();
    van.switch_off(deliver).unwrap();
    assert_eq!((van.completed(), asked()), (Some(true), 0));
    put(&mut van, "Returned", "");
    assert_eq!((van.completed(), asked()), (Some(true), 2));
}

/// What is coming, more than the most by itself, leaves nothing to ask, also of a
/// firing that took as many as it may put.
#[test]
fn a_filter_is_not_asked_where_the_counts_decide() {
    let held = Held::new(Way::Reserved);
    let (filter, calls, _) = counted();
    let mut van = van_with(0, 0, 2, |b, places| {
        let returned = places.returned;
        b.completion_criterion(returned)
            .at_most(0)
            .filter(filter.clone());
        let kept = held.clone();
        held.declare(b.transition(
            "Sort",
            (TakeArc::new(returned).named("parcel"),),
            (returned.named("returned"),),
            move |_: Lent<Parcel>| {
                kept.pass()?;
                Ok::<_, NobodyAtHome>((parcel(""),))
            },
        ));
    });
    van.check_kept_answers(false);
    let asked = || calls.swap(0, Ordering::SeqCst);
    let firing = held.begin(&mut van, "Sort");
    assert_eq!((van.completed(), asked()), (Some(false), 0));
    van.cancel(firing.id()).unwrap();
    assert_eq!((van.completed(), asked()), (Some(true), 2));
}

#[test]
fn a_kept_answer_misses_no_change_of_completion() {
    // A landing.
    let mut lands = depot([van(1, 3)]);
    assert!(!may_park(&lands));
    in_van(&mut lands, &mut |van| {
        fire(van, "Deliver");
    });
    assert!(may_park(&lands));

    // A reservation, and its cancel.
    let held = Held::new(Way::Reserved);
    let mut reserved = depot([van_with(0, 4, 0, |b, places| {
        goal(b, places);
        let truck = b.place::<Parcel>("Truck");
        moves(b, ("Unload", &held), TakeArc::new(places.delivered), truck);
    })]);
    assert!(may_park(&reserved));
    let mut firing = None;
    in_van(&mut reserved, &mut |van| {
        firing = Some(held.begin(van, "Unload"));
    });
    assert!(!may_park(&reserved));
    in_van(&mut reserved, &mut |van| {
        van.cancel(firing.as_ref().unwrap().id()).unwrap();
    });
    assert!(may_park(&reserved));

    // A put from outside.
    let mut outside = depot([van(0, 3)]);
    assert!(!may_park(&outside));
    within(&mut outside, "Vans", |van| put(van, "Delivered", ""));
    assert!(may_park(&outside));
    within(&mut outside, "Vans", |van| put(van, "To deliver", ""));
    assert!(!may_park(&outside));

    // A parameter that a criterion's filter names.
    let mut named = depot([van_with(0, 4, &["lost"], |b, places| {
        b.param("sought", "lost".to_owned());
        b.completion_criterion(places.returned)
            .at_most(0)
            .filter(Filter::equal("mark", Parameter::named("sought")));
    })]);
    for (sought, answer) in [("lost", false), ("late", true), ("lost", false)] {
        within(&mut named, "Vans", |van| {
            van.set_param("sought", sought.to_owned()).unwrap();
        });
        assert_eq!(may_park(&named), answer, "{sought}");
    }

    // A change in a net further inside.
    let mut further = depot([carrying(van(1, 3), asks(is_completed()))]);
    assert!(!may_park(&further));
    in_van(&mut further, &mut |van| {
        within(van, "Hitch", |trailer| {
            fire(trailer, "Deliver");
        });
    });
    assert!(may_park(&further));

    // Whether the nets there are driven.
    let quiescent = || Filter::equal("quiescent", true);
    let mut driven = depot([carrying(car(willing(|| true), false), asks(quiescent()))]);
    for autonomous in [true, false, true] {
        within(&mut driven, "Vans", |van| {
            let hitch = place(van, "Hitch");
            van.set_autonomous(hitch, autonomous).unwrap();
        });
        assert_eq!(may_park(&driven), !autonomous);
    }

    // What a transition further inside reads outside the net.
    let valve = Arc::new(AtomicU32::new(1));
    let read = Arc::clone(&valve);
    let open = willing(move || read.load(Ordering::SeqCst) == 1);
    let external = depot([carrying(car(open, true), asks(quiescent()))]);
    for open in [1, 0, 1] {
        valve.store(open, Ordering::SeqCst);
        assert_eq!(may_park(&external), open == 0);
    }
}

/// Whether the key is there is told without working it out, and says nothing of its
/// value.
#[test]
fn a_filter_can_ask_twice_for_one_key() {
    let there = || Filter::present("completed");
    let twice = || Filter::all_of([there(), is_completed(), there()]);
    for (delivered, answer) in [(0, false), (4, true)] {
        let outer = carrying(van(0, delivered), asks(twice()));
        assert_eq!(outer.completed(), Some(answer));
        let depot = depot_with(vec![van(0, delivered)], Some(twice()), |_, _, _| {});
        assert_eq!(may_park(&depot), answer);
    }
}

#[test]
fn the_key_completed_is_reserved() {
    let mut b = NetBuilder::new();
    let vans = b.place_nested::<Net>("Vans");
    b.key(vans, "completed", |_: &Net| true);
    let refused = b.build().unwrap_err();
    assert!(matches!(&refused, BuildError::ReservedKeyName { name, .. } if name == "completed"));
    assert_eq!(
        refused.to_string(),
        "place \"Vans\" declares a key \"completed\", a name that the library keeps at a place \
         that holds nets; give the key another name"
    );

    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    b.key(orders, "completed", |_: &u32| true);
    b.build().expect("the name is free where no nets are held");

    let mut b = NetBuilder::new();
    let vans = b.place_nested::<Net>("Vans");
    let orders = b.place::<bool>("Orders");
    b.key(orders, "done", |order: &bool| *order);
    b.transition(
        "Pair",
        (
            TakeArc::new(vans).named("van"),
            TakeArc::new(orders).named("order"),
        ),
        (),
        |_: Lent<Net>, _: Lent<bool>| (),
    )
    .guard(Guard::same_key(("van", "completed"), ("order", "done")));
    let BuildError::GuardRefused { refusal, .. } = b.build().unwrap_err() else {
        panic!("the guard is refused")
    };
    assert!(matches!(*refusal, GuardRefusal::KeyOfFiltersAlone { .. }));
}

/// The refusal of a net with what `declares` says, each fault as its text.
fn faults(declares: impl FnOnce(&mut NetBuilder, Places)) -> Vec<String> {
    let mut b = still();
    let places = van_in(&mut b, 0, 0, 0);
    declares(&mut b, places);
    let refused = b.build().unwrap_err();
    let alone = |fault: &BuildError| {
        let said = fault.to_string();
        said.split("; also, ").next().unwrap().to_owned()
    };
    refused.reasons().map(alone).collect()
}

#[test]
fn a_net_with_faulty_criteria_tells_every_fault() {
    let told = faults(|b, places| {
        let hitch = b.place_nested::<Net>("Hitch");
        let tank = b.quantitative_place::<f64>("Tank");
        b.transition(
            "Deliver",
            (TakeArc::new(places.returned).named("parcel"),),
            (),
            |_: Lent<Parcel>| (),
        );
        b.completion_criterion(places.delivered);
        b.completion_criterion(places.delivered)
            .at_least(5)
            .at_most(2);
        b.completion_criterion(tank).at_least(f64::NAN).at_most(1.0);
        b.completion_criterion(tank).at_least(2.5).at_most(1.0);
        b.completion_criterion(places.delivered)
            .at_most(0)
            .filter(Filter::equal("colour", "red"));
        b.completion_criterion(hitch)
            .at_most(0)
            .filter(Filter::nothing_in_flight_inside());
        b.completion_criterion(hitch)
            .at_most(0)
            .filter(Filter::equal("completed", "yes"));
        b.completion_criterion(places.returned)
            .filter(Filter::equal("mark", Parameter::named("sought")));
    });
    let on = "completion criterion on ";
    assert_eq!(told.len(), 10, "{told:#?}");
    assert!(
        told[0].contains("Deliver"),
        "the transitions first: {told:#?}"
    );
    let expected = [
        "\"Delivered\" declares neither at_least nor at_most; declare one of them, or both",
        "\"Delivered\" has at_least 5 above its at_most 2, so no number meets it",
        "\"Tank\": its at_least is nan: a real number is finite",
        "\"Tank\" has at_least 2.5 above its at_most 1.0, so no number meets it",
        "\"Delivered\": place \"Delivered\" declares no key \"colour\"",
        "\"Hitch\" has the filter \"nothing_in_flight_inside\", which only an arc has",
        "\"Hitch\": ",
        "\"Returned\" declares neither at_least nor at_most; declare one of them, or both",
        "\"Returned\": ",
    ];
    for (told, expected) in told[1..].iter().zip(expected) {
        assert!(told.starts_with(&format!("{on}{expected}")), "{told}");
    }
}

#[test]
fn a_filter_over_all_taken_from_an_arc_is_refused_on_a_criterion() {
    let mut b = NetBuilder::new();
    let shelf = b.place::<Parcel>("Shelf");
    b.transition(
        "Sweep",
        (petritype::ResetArc::new(shelf)
            .filter_all("every one", |parcels: &[&Parcel]| parcels.to_vec())
            .named("parcels"),),
        (),
        |_: Vec<Lent<Parcel>>| (),
    );
    let net = b.build().unwrap();
    let (_, sweep) = net.transitions().next().unwrap();
    let filter = sweep.filters[0].clone().unwrap();
    let told = faults(|b, places| {
        b.completion_criterion(places.returned)
            .at_most(0)
            .filter(filter);
    });
    assert_eq!(
        told,
        [
            "completion criterion on \"Returned\" has the filter over all \"every one\"; a \
             criterion counts the tokens its filter accepts one by one. Give it a filter of one \
             token, Filter::function"
        ]
    );
}

#[test]
fn two_functions_of_one_name_are_refused_across_a_criterion_and_an_arc() {
    let told = faults(|b, places| {
        let other = Filter::function("is lost", |_: &Parcel| true);
        b.transition(
            "Store",
            (TakeArc::new(places.returned).filter(other).named("parcel"),),
            (),
            |_: Lent<Parcel>| (),
        );
        none_seen_lost(b, places);
    });
    assert_eq!(told.len(), 1, "{told:#?}");
    assert!(
        told[0].starts_with("the completion criterion on \"Returned\""),
        "{told:#?}"
    );
    assert!(told[0].contains("\"is lost\""), "{told:#?}");
}

#[test]
fn a_parameter_that_a_criterion_could_not_compare_is_refused() {
    let seeking = |sought: Option<&str>| {
        let mut b = still();
        let places = van_in(&mut b, 0, 4, &["lost"]);
        b.param("sought", sought.map(str::to_owned));
        b.completion_criterion(places.returned)
            .at_most(0)
            .filter(Filter::equal("mark", Parameter::named("sought")));
        b.build()
    };
    let refused = seeking(None).unwrap_err();
    let BuildError::CompletionCriterionRefused { refusal, .. } = &refused else {
        panic!("{refused}")
    };
    assert!(matches!(
        &**refusal,
        petritype::CriterionRefusal::Filter(FilterRefusal::ParameterHoldsNone { .. })
    ));
    let mut net = seeking(Some("lost")).unwrap();
    let why = refused.to_string();
    let set = net.set_param("sought", None::<String>).unwrap_err();
    assert!(
        matches!(&set, NetError::ParamBreaksCriterion { name, .. } if name == "sought"),
        "{set}"
    );
    assert!(set.to_string().contains(&why), "{set}");
    assert_eq!(net.completed(), Some(false), "it is as it was");
}

#[test]
fn a_state_shows_the_key_completed_only_where_an_arc_filters_on_it() {
    let plain = van_with(0, 4, 0, |_, _| {});
    let depot = depot_with(
        vec![van(0, 4), van(0, 0), plain],
        Some(is_completed()),
        |b, _, _| {
            let shed = b.place_nested::<Net>("Shed");
            b.seed(shed, [van(0, 4)]);
            b.completion_criterion(shed)
                .at_least(1)
                .filter(is_completed());
        },
    );
    let (vans, shed) = (place(&depot, "Vans"), place(&depot, "Shed"));
    let listed = |on| {
        let (_, info) = depot.places().find(|(id, _)| *id == on).unwrap();
        let each = |key: &KeyInfo| (key.name, key.kind, key.optional);
        info.keys.iter().map(each).collect::<Vec<_>>()
    };
    assert_eq!(listed(vans), [("completed", KeyKind::Bool, true)]);
    assert_eq!(listed(shed), []);
    let shown: Vec<_> = ids(&depot, "Vans")
        .into_iter()
        .map(|id| support::van::text(depot.keys(vans, id).unwrap().get("completed")))
        .collect();
    assert_eq!(
        shown,
        [Some("true".to_owned()), Some("false".to_owned()), None]
    );
    assert!(depot.keys(shed, ids(&depot, "Shed")[0]).is_none());
    assert_eq!(
        depot.distinct_values("completed", None),
        [true.into(), false.into()]
    );
    assert_eq!(depot.completed(), Some(true));
}

#[cfg(feature = "serde")]
mod saved {
    use super::*;
    use petritype::{Params, Templates};

    fn delivery_van(_: &Params) -> Result<Net, BuildError> {
        Ok(van_with(0, 3, &["lost"], |b, places| {
            goal(b, places);
            none_seen_lost(b, places);
        }))
    }

    #[test]
    fn a_copy_and_a_loaded_net_keep_their_criteria() {
        let mut templates = Templates::new();
        templates.register("a delivery van", delivery_van);
        let mut van = templates.build("a delivery van", &Params::new()).unwrap();
        let declared = van.completion_criteria().to_vec();
        assert_eq!(declared.len(), 3);
        put(&mut van, "Delivered", "");
        let returned = van.place_ref::<Parcel>("Returned").unwrap();
        van.take(returned, 1);
        assert_eq!(van.completed(), Some(true));
        let saved = serde_json::to_value(&van).unwrap();
        assert!(!saved.to_string().contains("complet"), "{saved}");
        let mut live = templates.build("a delivery van", &Params::new()).unwrap();
        assert_eq!(live.completed(), Some(false));
        live.load_saved(&saved).unwrap();
        let restored = templates.restore(saved).unwrap();
        let unstamped = van_with(0, 4, 0, |b, places| {
            goal(b, places);
            none_seen_lost(b, places);
        });
        let copied = unstamped.duplicate().unwrap();
        for mut other in [live, restored, van.duplicate().unwrap(), copied] {
            assert_eq!(other.completion_criteria().len(), 3);
            assert_eq!(other.completed(), Some(true));
            put(&mut other, "To deliver", "");
            assert_eq!(other.completed(), Some(false));
            assert_eq!(
                van.completed(),
                Some(true),
                "each is judged by its own places"
            );
        }
    }

    /// A snapshot carries no firing, and its keys say what they said.
    #[test]
    fn a_snapshot_says_whether_its_nets_were_completed() {
        for way in WAYS {
            let held = Held::new(way);
            let mut depot = depot([van_with(0, 4, 0, |b, places| {
                goal(b, places);
                brings(b, ("Collect", &held), "", places.to_deliver.named("order"));
            })]);
            let (on, token) = (place(&depot, "Vans"), ids(&depot, "Vans")[0]);
            while_under_way(&mut depot, ("Collect", &held), |depot| {
                let snapshot = depot.snapshot().unwrap();
                let keys = snapshot.keys(on, token).unwrap();
                assert_eq!(keys.get("completed"), Some(&false.into()), "{way:?}");
            });
        }
    }
}
