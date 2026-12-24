//! A reach entry states what its transition function removes from a place
//! of a carried net as well as what it puts there. A removal the entry does
//! not allow is refused as it is made; one short of its least fails the
//! firing as it lands; the tokens to remove must be there at the firing's
//! first moment; the room a firing reserves is the most put less the least
//! removed; and a most of 0 for what is put is refused when the net is
//! built.
//!
//! One test per example of the rules being built, by row: a taxi, whose
//! ports are `Driver` (capacity 1), `Log` and `Seats` (capacity 4), stands
//! on the `Rank`; `Change shift` takes a taxi, passing it on to the rank,
//! and a driver from the `Depot`.

use std::sync::{Arc, Mutex};

use petritype::{
    BuildError, FailureKind, Firing, FiringFailed, Launch, LeftBehind, Lent, Limit, Net,
    NetBuilder, NetError, NetId, NotEnabledReason, Outcome, OutputFault, PassOn, PlaceRef, Reach,
    ReachRefused, ResetArc, Stepping, TakeArc, TransitionId,
};

/// A taxi: `Driver` holding `drivers`, of capacity 1 and minimum
/// `minimum`; `Log` holding `log` trips; `Seats` holding `seats`
/// passengers, of capacity 4. All three are ports. With `rest`, `Rest`,
/// which waits for its launch, takes the driver off duty.
fn taxi(drivers: &[&str], log: usize, seats: usize, minimum: u32, rest: bool) -> Net {
    let mut b = NetBuilder::new();
    let driver = b.place::<String>("Driver");
    let trips = b.place::<String>("Log");
    let seated = b.place::<String>("Seats");
    let off = b.place::<String>("Off Duty");
    for port in [driver, trips, seated] {
        b.port(port);
    }
    b.capacity(driver, 1);
    b.minimum(driver, minimum);
    b.capacity(seated, 4);
    b.seed(driver, drivers.iter().map(|name| (*name).to_owned()));
    b.seed(trips, (1..=log).map(|trip| format!("trip {trip}")));
    b.seed(seated, (1..=seats).map(|seat| format!("passenger {seat}")));
    if rest {
        b.transition(
            "Rest",
            (TakeArc::new(driver).named("driver"),),
            (off.named("off").passing_on("driver"),),
            |driver: Lent<String>| (driver.pass_on(),),
        )
        .waits_for_launch();
    }
    b.build().expect("a taxi")
}

/// One write of the transition function, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Act {
    /// Removes the oldest token of the place named that the transition
    /// function has not removed already.
    Remove(&'static str),
    /// Removes from the first place named the oldest token of the second:
    /// a token the first does not hold, so that what refuses the removal
    /// is seen to come before the token is looked for.
    RemoveOf(&'static str, &'static str),
    /// Puts the driver taken from the depot into `Driver`.
    PutDriver,
    /// Puts a new passenger into `Seats`.
    Seat,
}

/// The rank: `Rank` holding `taxis`, stepped by the program alone, `Depot`
/// holding `"Bo"`, and `Change shift`, its taxi arc reaching `entries`,
/// whose transition function makes `acts` in the taxi it takes and keeps
/// what each was told, an `Err` in words.
struct Rank {
    net: Net,
    rank: PlaceRef<Net>,
    change: TransitionId,
    told: Arc<Mutex<Vec<Result<(), String>>>>,
}

fn rank(taxis: Vec<Net>, entries: Vec<Reach>, acts: &'static [Act]) -> Rank {
    let mut b = NetBuilder::new();
    let rank = b.place_nested::<Net>("Rank");
    let depot = b.place::<String>("Depot");
    b.stepping(rank, Stepping::Passive);
    b.seed(rank, taxis);
    b.seed(depot, ["Bo".to_owned()]);
    let told = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&told);
    let change = b
        .transition(
            "Change shift",
            (
                TakeArc::new(rank).reaching(entries).named("taxi"),
                TakeArc::new(depot).named("driver"),
            ),
            (rank.named("taxi").passing_on("taxi"),),
            move |taxi: Lent<Net>, driver: Lent<String>| -> Result<(PassOn<Net>,), NetError> {
                let mut removed = Vec::new();
                let place = |name: &str| taxi.place_ref::<String>(name).expect("a place of a taxi");
                for act in acts {
                    let result = match *act {
                        Act::Remove(name) => {
                            let at = place(name);
                            let token = taxi
                                .tokens(at.id())
                                .map(|(token, _)| token)
                                .find(|token| !removed.contains(token))
                                .expect("a token to remove");
                            removed.push(token);
                            taxi.net().remove(at, token).map(drop)
                        }
                        Act::RemoveOf(name, of) => {
                            let (token, _) =
                                taxi.tokens(place(of).id()).next().expect("a token there");
                            taxi.net().remove(place(name), token).map(drop)
                        }
                        Act::PutDriver => taxi.net().put(place("Driver"), (*driver).clone()),
                        Act::Seat => taxi.net().put(place("Seats"), "new passenger".to_owned()),
                    };
                    kept.lock()
                        .unwrap()
                        .push(result.map_err(|refused| refused.to_string()));
                }
                Ok((taxi.pass_on(),))
            },
        )
        .id();
    Rank {
        net: b.build().expect("the rank"),
        rank,
        change,
        told,
    }
}

impl Rank {
    /// Fires `Change shift` by name, waiting for it.
    fn fire(&mut self) -> Firing {
        self.net
            .fire_with(self.change, Launch::WAIT)
            .expect("enabled")
            .expect("named")
    }

    /// The strings in the place named of the taxi whose net is `taxi`.
    fn strings(&self, taxi: NetId, place: &str) -> Vec<String> {
        let (token, _) = self
            .net
            .tokens(self.rank.id())
            .find(|(token, _)| {
                self.net
                    .token::<Net>(self.rank.id(), *token)
                    .is_some_and(|net| net.id() == taxi)
            })
            .expect("the taxi is on the rank");
        let net = self.net.token::<Net>(self.rank.id(), token).unwrap();
        let at = net.place_named(place).expect("a place of a taxi");
        net.tokens(at)
            .map(|(_, value)| value.downcast_ref::<String>().unwrap().clone())
            .collect()
    }

    /// What each of the transition function's writes was told.
    fn told(&self) -> Vec<Result<(), String>> {
        self.told.lock().unwrap().clone()
    }
}

fn landed(firing: &Firing) {
    assert!(
        matches!(firing.outcome(), Some(Outcome::Landed { .. })),
        "{:?}",
        firing.outcome()
    );
}

fn failure(firing: &Firing) -> &FiringFailed {
    match firing.outcome() {
        Some(Outcome::Failed(failed)) => failed,
        other => panic!("failed, not {other:?}"),
    }
}

/// The library's error a failed firing carries.
fn net_error(failed: &FiringFailed) -> &NetError {
    failed
        .error
        .downcast_ref::<NetError>()
        .unwrap_or_else(|| panic!("a library error, not {}", failed.error))
}

/// The entry of rows 1 to 3, 8, 11 and 12: `Driver` puts 1 and removes 1.
fn swap() -> Vec<Reach> {
    vec![Reach::new("Driver").count(1).removes(1)]
}

/// Row 1. The driver at a full `Driver` of capacity 1 is swapped in one
/// firing: it needs no room, since it removes as many as it puts, and the
/// transition function removes first. Before, the entry reserved room for
/// one more and the transition was never enabled.
#[test]
fn a_full_place_s_token_is_swapped_in_one_firing() {
    let ann = taxi(&["Ann"], 0, 0, 0, false);
    let id = ann.id();
    let mut rank = rank(vec![ann], swap(), &[Act::Remove("Driver"), Act::PutDriver]);
    assert!(rank.net.transition_status(rank.change).unwrap().enabled);
    landed(&rank.fire());
    assert_eq!(rank.told(), [Ok(()), Ok(())]);
    assert_eq!(rank.strings(id, "Driver"), ["Bo"]);
}

/// Row 2. Put before the removal, the new driver would take `Driver` over
/// its capacity as the put is made: refused then, and the firing fails with
/// nothing written.
#[test]
fn a_put_before_the_removal_is_refused_over_capacity() {
    let ann = taxi(&["Ann"], 0, 0, 0, false);
    let id = ann.id();
    let mut rank = rank(vec![ann], swap(), &[Act::PutDriver, Act::Remove("Driver")]);
    let firing = rank.fire();
    let failed = failure(&firing);
    assert_eq!(failed.kind, FailureKind::TransitionFunction);
    assert!(
        matches!(
            net_error(failed),
            NetError::PlaceFull {
                capacity: 1,
                held: 1,
                adding: 1,
                ..
            }
        ),
        "{}",
        failed.error
    );
    assert!(rank.told()[0].is_err(), "{:?}", rank.told());
    assert_eq!(rank.strings(id, "Driver"), ["Ann"]);
}

/// Row 3. A transition function that removes nothing where the entry
/// removes exactly 1, and puts nothing, fails its firing as it lands, the
/// removal named.
#[test]
fn a_transition_function_that_removes_fewer_than_the_exact_number_fails_as_it_lands() {
    let ann = taxi(&["Ann"], 0, 0, 0, false);
    let id = ann.id();
    let mut rank = rank(vec![ann], swap(), &[]);
    let firing = rank.fire();
    let failed = failure(&firing);
    assert_eq!(failed.kind, FailureKind::Unplaced);
    let refused = failed
        .error
        .downcast_ref::<ReachRefused>()
        .unwrap_or_else(|| panic!("a reach refused, not {}", failed.error));
    assert_eq!(
        (refused.arc.as_str(), refused.place.as_str()),
        ("taxi", "Driver")
    );
    assert_eq!(
        refused.why,
        OutputFault::Removed {
            removes: petritype::Removal::Exactly(1),
            removed: 0
        }
    );
    assert_eq!(
        failed.error.to_string(),
        "arc \"taxi\" of transition \"Change shift\" reaches \"Driver\" removing exactly 1 token, \
         and the transition function removed 0 there: remove as many as the reach states, or state \
         the number it removes on the reach, removes, or a range from removes_at_least to \
         removes_at_most or removes_at_most_any"
    );
    assert_eq!(rank.strings(id, "Driver"), ["Ann"]);
}

/// Row 4. An entry that puts 1 with no removal needs room for 1: a full
/// `Driver` holds the transition back, as before.
#[test]
fn a_put_with_no_removal_needs_room_as_before() {
    let ann = taxi(&["Ann"], 0, 0, 0, false);
    let rank = rank(vec![ann], vec![Reach::new("Driver").count(1)], &[]);
    assert!(!rank.net.transition_status(rank.change).unwrap().enabled);
    assert!(matches!(
        rank.net.why_held_back(rank.change),
        Some(NotEnabledReason::NoRoomInCarriedNet {
            room: 0,
            needs: 1,
            ..
        })
    ));
}

/// Row 5. With an entry that puts 1 into an empty `Driver` and states no
/// removal, a removal from `Log`, which the reach does not name, and one
/// from `Driver`, where it states none, are each refused as made.
#[test]
fn a_removal_where_no_entry_states_one_is_refused_as_made() {
    let entries = || vec![Reach::new("Driver").count(1)];
    // At a place the reach does not name.
    let mut not_named = rank(
        vec![taxi(&[], 1, 0, 0, false)],
        entries(),
        &[Act::Remove("Log"), Act::PutDriver],
    );
    let firing = not_named.fire();
    let failed = failure(&firing);
    assert_eq!(failed.kind, FailureKind::TransitionFunction);
    assert!(
        matches!(
            net_error(failed),
            NetError::EncapsulatedNet {
                place: Some(place),
                act: "remove a token from",
                why: petritype::EncapsulatedRefusal::Undeclared,
                ..
            } if place == "Log"
        ),
        "{}",
        failed.error
    );
    assert!(not_named.told()[0].is_err());
    // At a place whose entry states no removal, of a token `Driver` does not
    // hold, which is told after it.
    let empty = taxi(&[], 1, 0, 0, false);
    let id = empty.id();
    let mut no_removal = rank(
        vec![empty],
        entries(),
        &[Act::RemoveOf("Driver", "Log"), Act::PutDriver],
    );
    let firing = no_removal.fire();
    let failed = failure(&firing);
    assert_eq!(failed.kind, FailureKind::TransitionFunction);
    assert!(
        matches!(
            net_error(failed),
            NetError::RemovalBeyondReach { place, transition, arc, most: 0, removed: 0, .. }
                if place == "Driver" && transition == "Change shift" && arc == "taxi"
        ),
        "{}",
        failed.error
    );
    assert!(
        failed.error.to_string().contains(
            "from a transition function: arc \"taxi\" of transition \"Change shift\" reaches it \
             stating no removal, so the transition function may remove none there: state what it \
             removes on the reach, with removes, removes_at_least or removes_at_most; also, \
             place \"Driver\" (PlaceId(0)) holds no token "
        ),
        "{}",
        failed.error
    );
    assert_eq!(no_removal.told()[0], Err(failed.error.to_string()));
    assert!(no_removal.strings(id, "Driver").is_empty());
    assert_eq!(no_removal.strings(id, "Log"), ["trip 1"]);
}

/// Row 6. An entry that removes at most 2 from `Log`: the third removal is
/// refused as it is made, the first two counted, and the firing fails with
/// nothing removed.
#[test]
fn a_removal_beyond_the_most_is_refused_as_made() {
    let three = taxi(&[], 3, 0, 0, false);
    let id = three.id();
    let mut rank = rank(
        vec![three],
        vec![Reach::new("Log").removes_at_most(2)],
        &[Act::Remove("Log"), Act::Remove("Log"), Act::Remove("Log")],
    );
    let firing = rank.fire();
    let failed = failure(&firing);
    assert_eq!(failed.kind, FailureKind::TransitionFunction);
    assert!(
        matches!(
            net_error(failed),
            NetError::RemovalBeyondReach {
                most: 2,
                removed: 2,
                ..
            }
        ),
        "{}",
        failed.error
    );
    assert!(
        failed.error.to_string().ends_with(
            "reaches it removing at most 2 tokens, and the transition function has removed 2 there \
             already"
        ),
        "{}",
        failed.error
    );
    let told = rank.told();
    assert_eq!(
        (told[0].is_ok(), told[1].is_ok(), told[2].is_err()),
        (true, true, true)
    );
    assert_eq!(rank.strings(id, "Log"), ["trip 1", "trip 2", "trip 3"]);
}

/// Row 7. An entry that removes at least 1 from `Log` passes over a taxi
/// whose `Log` is empty, as one its filter refuses: alone on the rank it
/// leaves the transition with no binding; behind it, a taxi whose `Log`
/// holds a trip is taken.
#[test]
fn a_token_whose_net_has_too_few_to_remove_is_passed_over() {
    let entries = || vec![Reach::new("Log").removes_at_least(1)];
    let alone = rank(vec![taxi(&[], 0, 0, 0, false)], entries(), &[]);
    assert!(!alone.net.transition_status(alone.change).unwrap().enabled);
    assert_eq!(
        alone.net.why_held_back(alone.change),
        Some(NotEnabledReason::NoBinding)
    );

    let empty = taxi(&[], 0, 0, 0, false);
    let logged = taxi(&[], 1, 0, 0, false);
    let (empty_id, logged_id) = (empty.id(), logged.id());
    let mut rank = rank(vec![empty, logged], entries(), &[Act::Remove("Log")]);
    assert!(rank.net.transition_status(rank.change).unwrap().enabled);
    landed(&rank.fire());
    assert!(
        rank.strings(logged_id, "Log").is_empty(),
        "the second taxi taken"
    );
    assert!(rank.strings(empty_id, "Log").is_empty());
    assert!(
        !rank.net.transition_status(rank.change).unwrap().enabled,
        "neither has a trip now"
    );
}

/// Row 8. An entry that puts 1 and removes 1 passes over a taxi whose
/// `Driver` is empty: there is nothing to remove.
#[test]
fn a_swap_passes_over_a_taxi_with_nothing_to_remove() {
    let rank = rank(vec![taxi(&[], 0, 0, 0, false)], swap(), &[]);
    assert!(!rank.net.transition_status(rank.change).unwrap().enabled);
    assert_eq!(
        rank.net.why_held_back(rank.change),
        Some(NotEnabledReason::NoBinding)
    );
}

/// Row 9. An entry that removes 1 and states no put sends the driver home:
/// it lands with `Driver` empty. It puts nothing, so a transition function
/// that also puts is refused as the put is made.
#[test]
fn a_removal_alone_puts_nothing() {
    let entries = || vec![Reach::new("Driver").removes(1)];
    assert_eq!(entries()[0].allows(1), (0, Some(0)));
    let ann = taxi(&["Ann"], 0, 0, 0, false);
    let id = ann.id();
    let mut home = rank(vec![ann], entries(), &[Act::Remove("Driver")]);
    landed(&home.fire());
    assert!(home.strings(id, "Driver").is_empty());

    let ann = taxi(&["Ann"], 0, 0, 0, false);
    let id = ann.id();
    let mut puts = rank(
        vec![ann],
        entries(),
        &[Act::Remove("Driver"), Act::PutDriver],
    );
    let firing = puts.fire();
    let failed = failure(&firing);
    assert_eq!(failed.kind, FailureKind::TransitionFunction);
    assert!(
        matches!(
            net_error(failed),
            NetError::BeyondReach {
                most: 0,
                put: 0,
                ..
            }
        ),
        "{}",
        failed.error
    );
    assert!(
        failed.error.to_string().ends_with(
            "reaches it stating only a removal, so the transition function may put none there: \
             state what it puts on the reach"
        ),
        "{}",
        failed.error
    );
    assert_eq!(puts.told()[0], Ok(()));
    assert_eq!(puts.strings(id, "Driver"), ["Ann"]);
}

/// Row 10. An entry that puts at most 2 into `Seats` and removes at least 1
/// needs room for 1: a full taxi is passed over for want of it, and one
/// holding 3 is taken with 1 reserved. A transition function that removes 1
/// and then puts 2 lands; one that puts 2 first is refused at the second
/// put.
#[test]
fn the_room_reserved_is_the_most_put_less_the_least_removed() {
    let entries = || vec![Reach::new("Seats").at_most(2).removes_at_least(1)];
    let full = rank(vec![taxi(&[], 0, 4, 0, false)], entries(), &[]);
    assert!(matches!(
        full.net.why_held_back(full.change),
        Some(NotEnabledReason::NoRoomInCarriedNet {
            room: 0,
            needs: 1,
            ..
        })
    ));

    let three = taxi(&[], 0, 3, 0, false);
    let id = three.id();
    let mut lands = rank(
        vec![three],
        entries(),
        &[Act::Remove("Seats"), Act::Seat, Act::Seat],
    );
    assert!(lands.net.transition_status(lands.change).unwrap().enabled);
    let reserved = lands.net.fire(lands.change).unwrap().expect("named");
    let room = lands.net.firings_in_flight();
    assert_eq!(room.len(), 1);
    assert_eq!(
        room[0]
            .room_reserved
            .iter()
            .map(|each| (each.name.as_str(), each.room))
            .collect::<Vec<_>>(),
        [("Seats", 1)]
    );
    lands.net.wait(std::slice::from_ref(&reserved)).unwrap();
    landed(&reserved);
    assert_eq!(
        lands.strings(id, "Seats"),
        [
            "passenger 2",
            "passenger 3",
            "new passenger",
            "new passenger"
        ]
    );

    let three = taxi(&[], 0, 3, 0, false);
    let id = three.id();
    let mut refused = rank(
        vec![three],
        entries(),
        &[Act::Seat, Act::Seat, Act::Remove("Seats")],
    );
    let firing = refused.fire();
    let failed = failure(&firing);
    assert!(
        matches!(
            net_error(failed),
            NetError::PlaceFull {
                capacity: 4,
                held: 4,
                present: 4,
                adding: 1,
                ..
            }
        ),
        "{}",
        failed.error
    );
    let told = refused.told();
    assert_eq!(
        (told[0].is_ok(), told[1].is_err()),
        (true, true),
        "{told:?}"
    );
    assert_eq!(refused.strings(id, "Seats").len(), 3);
}

/// Row 11. A `Driver` with a minimum of 1 is swapped all the same: the
/// minimum is judged as the firing lands, on the whole of the transition
/// function's writes there.
#[test]
fn a_swap_keeps_the_minimum_judged_as_it_lands() {
    let ann = taxi(&["Ann"], 0, 0, 1, false);
    let id = ann.id();
    let mut rank = rank(vec![ann], swap(), &[Act::Remove("Driver"), Act::PutDriver]);
    landed(&rank.fire());
    assert_eq!(rank.strings(id, "Driver"), ["Bo"]);
}

/// Row 12. An inner firing reserved in the taxi has taken "Ann" out of
/// `Driver`. The taxi is not in use to `Change shift`, which passes every
/// taxi it takes on; what holds it back is the take: the taxi is passed
/// over, since a token a firing of its net took is not there to remove.
/// Were the least 0, the taxi would be taken and the transition function's
/// removal of Ann refused as it is made, Ann being out with the inner
/// firing.
#[test]
fn a_token_out_with_an_inner_firing_is_not_there_to_remove() {
    let reserve = |rank: &mut Rank| {
        let (token, _) = rank.net.tokens(rank.rank.id()).next().unwrap();
        rank.net
            .nested_scope(rank.rank.id(), token, |nets| {
                let rest = nets[0].1.transition_named("Rest").unwrap();
                assert!(nets[0].1.fire(rest).unwrap().unwrap().is_reserved());
            })
            .unwrap();
    };
    let mut passed_over = rank(vec![taxi(&["Ann"], 0, 0, 0, true)], swap(), &[]);
    reserve(&mut passed_over);
    assert!(
        !passed_over
            .net
            .transition_status(passed_over.change)
            .unwrap()
            .enabled
    );
    assert_eq!(
        passed_over.net.why_held_back(passed_over.change),
        Some(NotEnabledReason::NoBinding)
    );

    // With a least of 0 the taxi is taken, and the transition function's
    // removal of Ann, by the id she had in `Driver`, is refused as it is
    // made.
    let ann = taxi(&["Ann"], 0, 0, 0, true);
    let id = ann.id();
    let driver = ann.place_named("Driver").unwrap();
    let (ann_id, _) = ann.tokens(driver).next().unwrap();
    let mut b = NetBuilder::new();
    let rank = b.place_nested::<Net>("Rank");
    b.stepping(rank, Stepping::Passive);
    b.seed(rank, [ann]);
    let told = Arc::new(Mutex::new(None));
    let kept = Arc::clone(&told);
    let change = b
        .transition(
            "Change shift",
            (TakeArc::new(rank)
                .reaching([Reach::new("Driver").removes_at_most(1)])
                .named("taxi"),),
            (rank.named("taxi").passing_on("taxi"),),
            move |taxi: Lent<Net>| -> Result<(PassOn<Net>,), NetError> {
                let driver = taxi.place_ref::<String>("Driver").unwrap();
                *kept.lock().unwrap() = Some(taxi.net().remove(driver, ann_id).map(drop));
                Ok((taxi.pass_on(),))
            },
        )
        .id();
    let mut taken = Rank {
        net: b.build().unwrap(),
        rank,
        change,
        told: Arc::new(Mutex::new(Vec::new())),
    };
    reserve(&mut taken);
    let firing = taken.fire();
    let failed = failure(&firing);
    assert_eq!(failed.kind, FailureKind::TransitionFunction);
    assert!(
        matches!(net_error(failed), NetError::NoSuchToken { token, .. } if *token == ann_id),
        "{}",
        failed.error
    );
    assert!(matches!(*told.lock().unwrap(), Some(Err(_))));
    assert!(
        taken.strings(id, "Driver").is_empty(),
        "Ann is out with Rest"
    );
}

/// The refusal at build of a net whose `Change shift` reaches `entry`.
fn refusal(entry: Reach) -> String {
    let mut b = NetBuilder::new();
    let rank = b.place_nested::<Net>("Rank");
    let depot = b.place::<String>("Depot");
    b.transition(
        "Change shift",
        (
            TakeArc::new(rank).reaching([entry]).named("taxi"),
            TakeArc::new(depot).named("driver"),
        ),
        (rank.named("taxi").passing_on("taxi"),),
        |taxi: Lent<Net>, _: Lent<String>| (taxi.pass_on(),),
    );
    match b.build() {
        Err(error @ BuildError::InvalidReach { .. }) => error.to_string(),
        other => panic!("an invalid reach, not {other:?}"),
    }
}

/// Row 13. A most of 0 for what is put is refused when the net is built,
/// with what to write instead; so is a removal no firing can keep to: an
/// exact number with a least or a most, an exact number or a most below 1,
/// and a least above the most. A removal's number cannot follow an input
/// arc here: the methods take numbers alone.
#[test]
fn a_removal_no_firing_can_keep_to_and_a_most_of_0_are_refused_at_build() {
    let at = "arc \"taxi\" of transition \"Change shift\" reaches \"Driver\" and";
    let cases = [
        (
            Reach::new("Driver").at_most(0),
            format!(
                "{at} declares a most of 0 for what the transition function puts: an entry where \
                 it puts no token states only what it removes, with removes, removes_at_least or \
                 removes_at_most"
            ),
        ),
        (
            Reach::new("Driver").removes(1).removes_at_least(1),
            format!(
                "{at} states an exact removal with a least or a most: state removes alone for an \
                 exact number, or a range with removes_at_least and removes_at_most or \
                 removes_at_most_any"
            ),
        ),
        (
            Reach::new("Driver").removes(1).removes_at_most(2),
            format!(
                "{at} states an exact removal with a least or a most: state removes alone for an \
                 exact number, or a range with removes_at_least and removes_at_most or \
                 removes_at_most_any"
            ),
        ),
        (
            Reach::new("Driver").removes(0),
            format!(
                "{at} states removes(0): a removal is 1 or more, and an entry where the transition \
                 function removes no token states no removal"
            ),
        ),
        (
            Reach::new("Driver").removes_at_most(0),
            format!(
                "{at} states removes_at_most(0): a removal's most is 1 or more, or any, and an \
                 entry where the transition function removes no token states no removal"
            ),
        ),
        (
            Reach::new("Driver").removes_at_least(3).removes_at_most(2),
            format!(
                "{at} states a removal of 3..2, a least above its most: no firing can keep to it"
            ),
        ),
    ];
    for (entry, words) in cases {
        assert_eq!(refusal(entry.clone()), words, "{entry:?}");
    }
}

/// Row 14. An arc of every rider whose tokens the transition function moves
/// into `Seats`, the entry's number following that arc, takes no more than
/// the room there and the least the entry removes: with 3 of 4 seats taken
/// and a least of 1 removed, at most 2 riders, the rest left behind and
/// told.
#[test]
fn an_arc_of_all_an_entry_follows_takes_the_room_and_the_least_removed() {
    let three = taxi(&[], 0, 3, 0, false);
    let id = three.id();
    let mut b = NetBuilder::new();
    let rank = b.place_nested::<Net>("Rank");
    let queue = b.place::<String>("Queue");
    b.stepping(rank, Stepping::Passive);
    b.seed(rank, [three]);
    b.seed(queue, (1..=5).map(|rider| format!("rider {rider}")));
    let board = b
        .transition(
            "Board",
            (
                TakeArc::new(rank)
                    .reaching([Reach::new("Seats").passing_on("riders").removes_at_least(1)])
                    .named("taxi"),
                ResetArc::new(queue).named("riders"),
            ),
            (rank.named("taxi").passing_on("taxi"),),
            |taxi: Lent<Net>, riders: Vec<Lent<String>>| -> Result<(PassOn<Net>,), NetError> {
                let seats = taxi.place_ref::<String>("Seats").unwrap();
                let (first, _) = taxi.tokens(seats.id()).next().unwrap();
                taxi.net().remove(seats, first)?;
                for rider in riders {
                    taxi.net().put_lent(seats, rider)?;
                }
                Ok((taxi.pass_on(),))
            },
        )
        .id();
    let mut net = b.build().unwrap();
    let firing = net.fire(board).unwrap().expect("named");
    let in_flight = net.firings_in_flight();
    assert_eq!(in_flight.len(), 1);
    assert!(
        matches!(
            in_flight[0].left_behind.as_slice(),
            [LeftBehind { arc, left: 3, limit: Limit::Room, name, .. }]
                if arc == "riders" && name == "Seats"
        ),
        "{:?}",
        in_flight[0].left_behind
    );
    net.wait(std::slice::from_ref(&firing)).unwrap();
    landed(&firing);
    assert_eq!(net.count(queue.id()), 3, "two riders taken");
    let (token, _) = net.tokens(rank.id()).next().unwrap();
    let taxi = net.token::<Net>(rank.id(), token).unwrap();
    assert_eq!(taxi.id(), id);
    let seats = taxi.place_named("Seats").unwrap();
    let seated: Vec<String> = taxi
        .tokens(seats)
        .map(|(_, value)| value.downcast_ref::<String>().unwrap().clone())
        .collect();
    assert_eq!(seated, ["passenger 2", "passenger 3", "rider 1", "rider 2"]);
}

/// `places.md` 12 with `nets-inside-nets.md` 18. A taxi whose `Driver` is
/// full lacks the room the reach needs, so the arc of every taxi passes it
/// over as one its filter refuses, and it is not among those a limit left
/// behind. With a full taxi and three empty ones on a rank that keeps 2,
/// two are taken and one is left behind by the minimum; with a full taxi
/// and two empty ones on a rank that keeps 1, both are taken and nothing
/// is left behind.
#[test]
fn a_taxi_the_reach_passes_over_is_not_left_behind() {
    for (empty, minimum, left) in [(3, 2, Some(1)), (2, 1, None)] {
        let mut b = NetBuilder::new();
        let rank = b.place_nested::<Net>("Rank");
        let staffed = b.place::<u32>("Staffed");
        b.stepping(rank, Stepping::Passive);
        b.minimum(rank, minimum);
        b.seed(
            rank,
            std::iter::once(taxi(&["Ann"], 0, 0, 0, false))
                .chain((0..empty).map(|_| taxi(&[], 0, 0, 0, false))),
        );
        let staff = b
            .transition(
                "Staff",
                (ResetArc::new(rank)
                    .reaching([Reach::new("Driver").count(1)])
                    .named("taxis"),),
                (staffed.named("n"),),
                |taxis: Vec<Lent<Net>>| -> Result<(u32,), NetError> {
                    for taxi in &taxis {
                        let driver = taxi.place_ref::<String>("Driver").unwrap();
                        taxi.net().put(driver, "Bo".to_owned())?;
                    }
                    Ok((u32::try_from(taxis.len()).unwrap(),))
                },
            )
            .id();
        let mut net = b.build().unwrap();
        let firing = net.fire(staff).unwrap().expect("named");
        let in_flight = net.firings_in_flight();
        let told = in_flight[0].left_behind.as_slice();
        match left {
            Some(left) => assert!(
                matches!(
                    told,
                    [LeftBehind { arc, left: told, limit: Limit::Minimum, name, .. }]
                        if arc == "taxis" && *told == left && name == "Rank"
                ),
                "{told:?}"
            ),
            None => assert!(told.is_empty(), "{told:?}"),
        }
        net.wait(std::slice::from_ref(&firing)).unwrap();
        landed(&firing);
        assert_eq!(net.tokens(staffed.id()).count(), 1);
        assert_eq!(
            net.count(rank.id()),
            usize::try_from(minimum).unwrap(),
            "the full taxi and what the minimum keeps"
        );
    }
}
