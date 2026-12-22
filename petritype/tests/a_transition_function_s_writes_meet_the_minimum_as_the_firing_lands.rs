//! A transition function's writes into a net its token carries meet a
//! place's limits at two moments. A put that would take a place over its
//! capacity, the function's earlier writes there counted, is refused as it
//! is made and fails the firing as the function's failure. A removal is not
//! judged as it is made: as the firing lands, before anything lands, each
//! place the function wrote to is judged on the whole of its writes there,
//! and where they would leave it with fewer tokens present than before and
//! fewer than its minimum, the firing fails as a result that could not be
//! placed, as one whose function put fewer than a reach entry's least,
//! nothing landed and its tokens back. So a function that removes puts
//! others there before it returns.

use petritype::{
    FailureKind, Firing, FiringFailed, Launch, Lent, Net, NetBuilder, NetError, NetId, Outcome,
    PassOn, PlaceRef, Reach, Stepping, TakeArc, TransitionId,
};

/// One write of the transition function, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    /// Removes the oldest token of the place named that the transition
    /// function has not removed already.
    Remove(&'static str),
    /// Puts this number into the place named.
    Put(&'static str, u32),
}

/// A truck: the ports `Driver`, holding `drivers`, and `Mate`, holding 9,
/// each keeping 1, `Driver` of capacity `capacity` where given. With
/// `resting`, `Rest`, which waits for its launch, takes a driver out to
/// `Bunk`.
fn truck(drivers: &[u32], capacity: Option<u32>, resting: bool) -> Net {
    let mut b = NetBuilder::new();
    let driver = b.place::<u32>("Driver");
    let mate = b.place::<u32>("Mate");
    let bunk = b.place::<u32>("Bunk");
    b.port(driver);
    b.port(mate);
    b.minimum(driver, 1);
    b.minimum(mate, 1);
    if let Some(capacity) = capacity {
        b.capacity(driver, capacity);
    }
    b.seed(driver, drivers.iter().copied());
    b.seed(mate, [9]);
    if resting {
        b.transition(
            "Rest",
            (TakeArc::new(driver).named("driver"),),
            (bunk.named("bunk").passing_on("driver"),),
            |driver: Lent<u32>| (driver.pass_on(),),
        )
        .waits_for_launch()
        .inline();
    }
    b.build().unwrap()
}

/// The yard around a carrier `carried`: `Shift` takes it, reaching `Driver`
/// and `Mate` with at most `most` each put and any number removed, makes
/// `acts` in the net `inner` finds in the carried net, the carried net
/// itself unless given, and passes it on back to `Yard`; with `cancels`, its
/// arc cancels what is reserved.
struct Yard {
    net: Net,
    yard: PlaceRef<Net>,
    shift: TransitionId,
}

fn yard(carried: Net, acts: &'static [Act], most: u32, cancels: bool) -> Yard {
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    b.stepping(yard, Stepping::Passive);
    b.seed(yard, [carried]);
    let reach = [
        Reach::new("Driver").at_most(most).removes_at_most_any(),
        Reach::new("Mate").at_most(most).removes_at_most_any(),
    ];
    let arc = TakeArc::new(yard).reaching(reach);
    let arc = if cancels { arc.cancels_reserved() } else { arc };
    let shift = b
        .transition(
            "Shift",
            (arc.named("truck"),),
            (yard.named("yard").passing_on("truck"),),
            move |truck: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
                let mut removed = Vec::new();
                for act in acts {
                    match *act {
                        Act::Remove(place) => {
                            let at = truck.place_ref::<u32>(place).unwrap();
                            let token = truck
                                .tokens(at.id())
                                .map(|(token, _)| token)
                                .find(|token| !removed.contains(token))
                                .expect("a token to remove");
                            removed.push(token);
                            truck
                                .net()
                                .remove(at, token)
                                .expect("a removal is not refused as it is made");
                        }
                        Act::Put(place, n) => {
                            truck.net().put(truck.place_ref::<u32>(place).unwrap(), n)?;
                        }
                    }
                }
                Ok((truck.pass_on(),))
            },
        )
        .inline()
        .id();
    Yard {
        net: b.build().unwrap(),
        yard,
        shift,
    }
}

/// The numbers in the place named of the truck in `Yard`.
fn numbers(yard: &Yard, place: &str) -> Vec<u32> {
    let (token, _) = yard.net.tokens(yard.yard.id()).next().expect("the truck");
    let truck = yard.net.token::<Net>(yard.yard.id(), token).unwrap();
    let at = truck.place_named(place).unwrap();
    truck
        .tokens(at)
        .map(|(_, value)| *value.downcast_ref::<u32>().unwrap())
        .collect()
}

/// The id of the truck in `Yard`.
fn truck_id(yard: &Yard) -> NetId {
    let (token, _) = yard.net.tokens(yard.yard.id()).next().expect("the truck");
    yard.net.token::<Net>(yard.yard.id(), token).unwrap().id()
}

/// `Shift` fired and waited for.
fn shift(yard: &mut Yard) -> Firing {
    yard.net
        .fire_with(yard.shift, Launch::WAIT)
        .unwrap()
        .expect("named")
}

fn failure(firing: &Firing) -> &FiringFailed {
    match firing.outcome() {
        Some(Outcome::Failed(failed)) => failed,
        other => panic!("failed, not {other:?}"),
    }
}

fn landed(firing: &Firing) -> bool {
    matches!(firing.outcome(), Some(Outcome::Landed { .. }))
}

/// The words of a failure as the firing lands, for place `place` of the
/// net `net`, which keeps 1 and would be left with `left` of `present`.
fn short_words(net: NetId, place: &str, present: u32, left: u32) -> String {
    format!(
        "landing the transition function's writes into net \"{net:?}\" is refused: place \
         \"{place}\" keeps 1, and it would be left with {left} of the {present} present. A \
         transition function's removal is checked against the minimum as its firing lands, so a \
         function that removes puts others there before it returns"
    )
}

/// Asserts that `firing` failed as it landed for `place`, as a result that
/// could not be placed, the truck back in `Yard` as it was.
fn fails_as_it_lands(yard: &Yard, firing: &Firing, place: &str, present: u32, left: u32) {
    let failed = failure(firing);
    assert_eq!(failed.kind, FailureKind::Unplaced, "{}", failed.error);
    assert!(
        matches!(
            failed.error.downcast_ref::<NetError>(),
            Some(NetError::BelowMinimum {
                minimum: 1,
                landing: Some(_),
                ..
            })
        ),
        "{}",
        failed.error
    );
    assert_eq!(
        failed.error.to_string(),
        short_words(truck_id(yard), place, present, left)
    );
}

/// Row by row, at a driver's seat that keeps 1 and holds 1, of capacity 2:
/// removing the old driver then putting the new one lands, and so does
/// putting first; removing alone fails as the firing lands, the transition
/// function told nothing at its removal, and nothing changes.
#[test]
fn a_removal_is_judged_with_the_transition_function_s_later_puts_as_the_firing_lands() {
    let mut swap = yard(
        truck(&[1], Some(2), false),
        &[Act::Remove("Driver"), Act::Put("Driver", 2)],
        1,
        false,
    );
    assert!(landed(&shift(&mut swap)), "removed, then put");
    assert_eq!(numbers(&swap, "Driver"), [2]);

    let mut put_first = yard(
        truck(&[1], Some(2), false),
        &[Act::Put("Driver", 2), Act::Remove("Driver")],
        1,
        false,
    );
    assert!(landed(&shift(&mut put_first)), "put, then removed");
    assert_eq!(numbers(&put_first, "Driver"), [2]);

    let mut alone = yard(
        truck(&[1], Some(2), false),
        &[Act::Remove("Driver")],
        1,
        false,
    );
    let firing = shift(&mut alone);
    fails_as_it_lands(&alone, &firing, "Driver", 1, 0);
    assert_eq!(numbers(&alone, "Driver"), [1], "nothing landed");
    assert_eq!(alone.net.count(alone.yard.id()), 1, "the truck is back");
}

/// With no capacity the same: a removal made good by a later put lands,
/// and so does a removal of two made good by one put that leaves the
/// minimum.
#[test]
fn a_removal_made_good_by_a_later_put_lands() {
    let mut swap = yard(
        truck(&[1], None, false),
        &[Act::Remove("Driver"), Act::Put("Driver", 2)],
        1,
        false,
    );
    assert!(landed(&shift(&mut swap)));
    assert_eq!(numbers(&swap, "Driver"), [2]);

    let mut two_for_one = yard(
        truck(&[1, 2], None, false),
        &[
            Act::Remove("Driver"),
            Act::Remove("Driver"),
            Act::Put("Driver", 3),
        ],
        1,
        false,
    );
    assert!(landed(&shift(&mut two_for_one)), "left with 1, its minimum");
    assert_eq!(numbers(&two_for_one, "Driver"), [3]);

    let mut two_for_none = yard(
        truck(&[1, 2], None, false),
        &[Act::Remove("Driver"), Act::Remove("Driver")],
        1,
        false,
    );
    let firing = shift(&mut two_for_none);
    fails_as_it_lands(&two_for_none, &firing, "Driver", 2, 0);
    assert_eq!(numbers(&two_for_none, "Driver"), [1, 2]);
}

/// Over the capacity is refused as the put is made, the transition
/// function's earlier writes counted, and fails the firing as the
/// function's failure: putting the new driver first at a seat of capacity
/// 1.
#[test]
fn a_put_over_the_capacity_is_refused_as_it_is_made() {
    let put_first = yard(
        truck(&[1], Some(1), false),
        &[Act::Put("Driver", 2), Act::Remove("Driver")],
        1,
        false,
    );
    // A full seat of capacity 1 has no room for the reach's most.
    assert!(
        !put_first
            .net
            .transition_status(put_first.shift)
            .unwrap()
            .enabled
    );
    let put_first = yard(
        truck(&[1], Some(2), false),
        &[
            Act::Put("Driver", 2),
            Act::Put("Driver", 3),
            Act::Remove("Driver"),
        ],
        2,
        false,
    );
    assert!(
        !put_first
            .net
            .transition_status(put_first.shift)
            .unwrap()
            .enabled,
        "room for one"
    );
    let mut put_first = yard(
        truck(&[1], Some(2), false),
        &[Act::Put("Driver", 2), Act::Put("Driver", 3)],
        1,
        false,
    );
    let firing = shift(&mut put_first);
    let failed = failure(&firing);
    assert_eq!(failed.kind, FailureKind::TransitionFunction);
    assert!(
        failed
            .error
            .to_string()
            .contains("at most 1 token, and the transition function has put 1 there already"),
        "{}",
        failed.error
    );
    assert_eq!(numbers(&put_first, "Driver"), [1]);
}

/// The swap at a place of exactly one, minimum 1 and capacity 1, full: the
/// reach into a place with a capacity declares a most, the firing reserves
/// room for it from its first moment, and a full place has none, so the
/// transition is not enabled and its transition function never runs,
/// whichever order it would write in.
#[test]
fn a_swap_at_a_place_of_exactly_one_waits_for_the_room_its_reach_needs() {
    for acts in [
        &[Act::Remove("Driver"), Act::Put("Driver", 2)][..],
        &[Act::Put("Driver", 2), Act::Remove("Driver")][..],
    ] {
        let mut exactly_one = yard(truck(&[1], Some(1), false), acts, 1, false);
        assert!(
            !exactly_one
                .net
                .transition_status(exactly_one.shift)
                .unwrap()
                .enabled,
            "{acts:?}"
        );
        assert!(
            matches!(
                exactly_one.net.fire(exactly_one.shift),
                Err(NetError::NotEnabled { .. })
            ),
            "{acts:?}"
        );
        assert_eq!(numbers(&exactly_one, "Driver"), [1]);
    }
}

/// Each place is judged on its own writes, and the first short, in the
/// order of the transition function's first write to each, is named.
#[test]
fn each_place_is_judged_on_its_own_writes_and_the_first_short_is_named() {
    let mut both = yard(
        truck(&[1], None, false),
        &[
            Act::Remove("Driver"),
            Act::Remove("Mate"),
            Act::Put("Mate", 8),
            Act::Put("Driver", 2),
        ],
        1,
        false,
    );
    assert!(landed(&shift(&mut both)), "both made good");
    assert_eq!(
        (numbers(&both, "Driver"), numbers(&both, "Mate")),
        (vec![2], vec![8])
    );

    let mut mate_short = yard(
        truck(&[1], None, false),
        &[
            Act::Remove("Driver"),
            Act::Remove("Mate"),
            Act::Put("Driver", 2),
        ],
        1,
        false,
    );
    let firing = shift(&mut mate_short);
    fails_as_it_lands(&mate_short, &firing, "Mate", 1, 0);
    assert_eq!(numbers(&mate_short, "Driver"), [1], "nothing landed");

    for (acts, first) in [
        (&[Act::Remove("Mate"), Act::Remove("Driver")][..], "Mate"),
        (&[Act::Remove("Driver"), Act::Remove("Mate")][..], "Driver"),
    ] {
        let mut both_short = yard(truck(&[1], None, false), acts, 1, false);
        let firing = shift(&mut both_short);
        fails_as_it_lands(&both_short, &firing, first, 1, 0);
    }
}

/// A token out with a firing reserved in the carried net is not present,
/// and the judgement comes before an arc that cancels what is reserved puts
/// it back: a removal of the one token left fails as the firing lands, the
/// reservation standing, while one made good by a put lands, and the cancel
/// then puts the reserved token back.
#[test]
fn a_token_out_with_a_reservation_counts_for_nothing_as_the_writes_are_judged() {
    let reserve = |yard: &mut Yard| {
        let (token, _) = yard.net.tokens(yard.yard.id()).next().unwrap();
        let reserved = yard
            .net
            .nested_scope(yard.yard.id(), token, |nets| {
                let rest = nets[0].1.transition_named("Rest").unwrap();
                nets[0].1.fire(rest).unwrap().expect("named")
            })
            .unwrap();
        assert!(reserved.is_reserved());
        assert_eq!(numbers(yard, "Driver"), [2], "1 is out with Rest");
        reserved
    };
    for cancels in [false, true] {
        let mut alone = yard(
            truck(&[1, 2], None, true),
            &[Act::Remove("Driver")],
            1,
            cancels,
        );
        let reserved = reserve(&mut alone);
        let firing = shift(&mut alone);
        fails_as_it_lands(&alone, &firing, "Driver", 1, 0);
        assert!(reserved.outcome().is_none(), "cancels {cancels}: it stands");
        assert_eq!(numbers(&alone, "Driver"), [2]);

        let mut made_good = yard(
            truck(&[1, 2], None, true),
            &[Act::Remove("Driver"), Act::Put("Driver", 3)],
            1,
            cancels,
        );
        let reserved = reserve(&mut made_good);
        assert!(landed(&shift(&mut made_good)), "cancels {cancels}");
        if cancels {
            assert!(
                reserved.outcome().is_some_and(|outcome| !outcome.landed()),
                "cancelled"
            );
            assert_eq!(numbers(&made_good, "Driver"), [1, 3], "1 is back");
        } else {
            assert!(reserved.outcome().is_none(), "it stands");
            assert_eq!(numbers(&made_good, "Driver"), [3]);
        }
    }
}

// ----- a net inside the carried net -----------------------------------------------

/// A cab: the exposed subnet of a truck, its port `Driver` keeping 1 and
/// holding 1.
fn cabbed_truck() -> Net {
    let mut cab = NetBuilder::new();
    let driver = cab.place::<u32>("Driver");
    cab.port(driver);
    cab.minimum(driver, 1);
    cab.seed(driver, [1]);
    cab.exposed();
    let mut b = NetBuilder::new();
    b.subnet_place("Cab", cab.build().unwrap());
    b.exposed();
    b.build().unwrap()
}

/// A transition function writes into the subnet of the net its token
/// carries through the window of its port, which its reach names, both nets
/// exposed, and a removal there is judged as the firing lands, as one in
/// the carried net is.
#[test]
fn a_removal_through_a_window_is_judged_as_the_firing_lands() {
    let window = |acts: &'static [Act]| {
        let mut b = NetBuilder::new();
        let yard = b.place_nested::<Net>("Yard");
        b.stepping(yard, Stepping::Passive);
        b.seed(yard, [cabbed_truck()]);
        let shift = b
            .transition(
                "Shift",
                (TakeArc::new(yard)
                    .reaching([Reach::new("Driver").at_most(1).removes_at_most_any()])
                    .named("truck"),),
                (yard.named("yard").passing_on("truck"),),
                move |truck: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
                    let cab = truck.place_named("Cab").unwrap();
                    let seat = truck.port_ref::<u32>(cab, "Driver").expect("a window");
                    for act in acts {
                        match *act {
                            Act::Remove(_) => {
                                let (token, _) = truck.tokens(seat.id()).next().unwrap();
                                truck
                                    .net()
                                    .remove(seat, token)
                                    .expect("not refused as it is made");
                            }
                            Act::Put(_, n) => truck.net().put(seat, n)?,
                        }
                    }
                    Ok((truck.pass_on(),))
                },
            )
            .inline()
            .id();
        (b.build().unwrap(), yard, shift)
    };
    let seat = |net: &Net, yard: PlaceRef<Net>| -> (Vec<u32>, NetId) {
        let (token, _) = net.tokens(yard.id()).next().unwrap();
        let truck = net.token::<Net>(yard.id(), token).unwrap();
        let cab = truck.subnet(truck.place_named("Cab").unwrap()).unwrap();
        let driver = cab.place_named("Driver").unwrap();
        (
            cab.tokens(driver)
                .map(|(_, value)| *value.downcast_ref::<u32>().unwrap())
                .collect(),
            truck.id(),
        )
    };

    let (mut net, yard, shift) = window(&[Act::Remove("Driver"), Act::Put("Driver", 2)]);
    let firing = net.fire_with(shift, Launch::WAIT).unwrap().unwrap();
    assert!(landed(&firing), "{:?}", firing.outcome());
    assert_eq!(seat(&net, yard).0, [2]);

    let (mut net, yard, shift) = window(&[Act::Remove("Driver")]);
    let firing = net.fire_with(shift, Launch::WAIT).unwrap().unwrap();
    let failed = failure(&firing);
    assert_eq!(failed.kind, FailureKind::Unplaced);
    let (left, truck) = seat(&net, yard);
    assert_eq!(left, [1], "nothing landed");
    assert_eq!(failed.error.to_string(), short_words(truck, "Driver", 1, 0));
}
