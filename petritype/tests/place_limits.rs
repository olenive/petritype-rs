//! A place's limits: its capacity and its minimum, what a place holds over
//! the firings in flight, room reserved from a firing's first moment, an arc
//! of every token held to what may leave and what there is room for, and
//! the refusal of a write that would break a limit.

use std::num::NonZeroUsize;

use petritype::control::{Control, Value};
use petritype::{
    BuildError, Command, CommandError, Event, Filter, Firing, FiringFailed, Holding, InhibitorArc,
    Launch, LeftBehind, Lent, Limit, Net, NetBuilder, NetError, NotEnabledReason, Outcome,
    OutputArc, PlaceId, PlaceRef, PressError, Reach, ReadArc, ResetArc, RoomReserved, SurveyArc,
    TakeArc, TransitionId,
};

use crate::support;
use support::gate::Gate;

/// Room for every transition function a test here holds in flight at once.
const ROOM: Launch = Launch {
    threads: NonZeroUsize::new(8),
    wait: false,
};

#[derive(Debug)]
struct Broken;

impl std::fmt::Display for Broken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("broken")
    }
}

impl std::error::Error for Broken {}

fn values(net: &Net, place: PlaceRef<u32>) -> Vec<u32> {
    net.tokens(place.id())
        .map(|(_, value)| *value.downcast_ref::<u32>().unwrap())
        .collect()
}

/// `(present, out, coming, held, room)`.
fn held(net: &Net, place: PlaceRef<u32>) -> (u32, u32, u32, u32, Option<u32>) {
    let Holding {
        present,
        out,
        coming,
        held,
        room,
        ..
    } = net.holding(place.id());
    (present, out, coming, held, room)
}

/// Why `transition` is not enabled, as a named fire is refused.
fn refusal(net: &mut Net, transition: TransitionId) -> (NotEnabledReason, String) {
    match net.fire(transition) {
        Err(error @ NetError::NotEnabled { .. }) => {
            let NetError::NotEnabled { reason, .. } = &error else {
                unreachable!()
            };
            ((**reason).clone(), error.to_string())
        }
        other => panic!("not enabled, not {other:?}"),
    }
}

/// `(arc, left, place, limit)` of each arc that left tokens behind.
fn left(told: &[LeftBehind]) -> Vec<(String, u32, PlaceId, Limit)> {
    told.iter()
        .map(|each| (each.arc.clone(), each.left, each.place, each.limit))
        .collect()
}

/// `(place, room)` of each place a firing holds room in.
fn room(reserved: &[RoomReserved]) -> Vec<(PlaceId, u32)> {
    reserved
        .iter()
        .map(|each| (each.place, each.room))
        .collect()
}

fn failed(firing: &Firing) -> &FiringFailed {
    match firing.outcome() {
        Some(Outcome::Failed(failed)) => failed,
        other => panic!("failed, not {other:?}"),
    }
}

/// A transition that moves one token from `from` to `to`, passing it on.
fn mover(b: &mut NetBuilder, name: &str, from: PlaceRef<u32>, to: PlaceRef<u32>) -> TransitionId {
    b.transition(
        name,
        (TakeArc::new(from).named("n"),),
        (to.named("out").passing_on("n"),),
        |n: Lent<u32>| (n.pass_on(),),
    )
    .id()
}

// ----- declaring ---------------------------------------------------------------

#[test]
fn a_place_declares_its_limits_and_the_read_api_tells_them() {
    let mut b = NetBuilder::new();
    let shelf = b.place::<u32>("Shelf");
    let float = b.place::<u32>("Float");
    let plain = b.place::<u32>("Plain");
    b.capacity(shelf, 3);
    b.minimum(float, 2);
    b.capacity(float, 4);
    let net = b.build().unwrap();
    let limits: Vec<(Option<u32>, u32)> = net
        .places()
        .map(|(_, info)| (info.capacity, info.minimum))
        .collect();
    assert_eq!(limits, [(Some(3), 0), (Some(4), 2), (None, 0)]);
    let topology = net.topology();
    assert_eq!(topology.places[0].capacity, Some(3));
    assert_eq!(topology.places[1].minimum, 2);
    assert_eq!(net.holding(plain.id()).room, None, "no capacity, no room");
    assert_eq!(net.holding(shelf.id()).room, Some(3));
    let mut other = NetBuilder::new();
    let unknown = ["A", "B", "C", "D"].map(|name| other.place::<u32>(name))[3];
    assert_eq!(
        net.holding(unknown.id()),
        Holding::default(),
        "an unknown place"
    );
}

#[test]
fn a_limit_no_net_can_keep_to_is_refused_at_build() {
    let refused = |declare: &dyn Fn(&mut NetBuilder, PlaceRef<u32>)| {
        let mut b = NetBuilder::new();
        let shelf = b.place::<u32>("Shelf");
        declare(&mut b, shelf);
        b.build().map(drop).unwrap_err()
    };
    assert_eq!(
        refused(&|b, shelf| b.capacity(shelf, 0)).to_string(),
        "place \"Shelf\" declares a capacity of 0: a capacity is 1 or more"
    );
    assert_eq!(
        refused(&|b, shelf| {
            b.minimum(shelf, 3);
            b.capacity(shelf, 2);
        })
        .to_string(),
        "place \"Shelf\" declares a minimum of 3, above its capacity of 2"
    );
    assert_eq!(
        refused(&|b, shelf| {
            b.capacity(shelf, 2);
            b.seed(shelf, [1, 2, 3]);
        }),
        BuildError::InitialMarkingOverCapacity {
            place: "Shelf".into(),
            capacity: 2,
            tokens: 3,
            also: Box::default()
        }
    );
    // Below its minimum it may start.
    let mut b = NetBuilder::new();
    let float = b.place::<u32>("Float");
    b.minimum(float, 3);
    b.seed(float, [1]);
    assert!(b.build().is_ok());
}

/// A subnet place holds its one net for good, and a port declares its
/// limits in its own net, not in the net around.
#[test]
fn a_subnet_place_and_a_port_seen_from_outside_declare_no_limit() {
    let level = || {
        let mut b = NetBuilder::new();
        let lobby = b.place::<u32>("Lobby");
        b.port(lobby);
        b.capacity(lobby, 2);
        b.seed(lobby, [1]);
        b.build().unwrap()
    };
    let mut b = NetBuilder::new();
    let subnet = b.subnet_place("Level", level());
    b.capacity(subnet, 2);
    assert!(matches!(
        b.build(),
        Err(BuildError::InvalidPlaceLimit { place, .. }) if place == "Level"
    ));
    let mut b = NetBuilder::new();
    let subnet = b.subnet_place("Level", level());
    let lobby = b.port_of::<u32>(subnet, "Lobby");
    b.minimum(lobby, 1);
    assert!(matches!(
        b.build(),
        Err(BuildError::PortOption {
            method: "minimum",
            ..
        })
    ));
    // The port's own limits, seen from outside; its seeds and the net
    // around's together within them.
    let mut b = NetBuilder::new();
    let subnet = b.subnet_place("Level", level());
    let lobby = b.port_of::<u32>(subnet, "Lobby");
    b.seed(lobby, [2, 3]);
    assert_eq!(
        b.build().map(drop).unwrap_err(),
        BuildError::InitialMarkingOverCapacity {
            place: "Lobby".into(),
            capacity: 2,
            tokens: 3,
            also: Box::default()
        }
    );
    let mut b = NetBuilder::new();
    let subnet = b.subnet_place("Level", level());
    let lobby = b.port_of::<u32>(subnet, "Lobby");
    let net = b.build().unwrap();
    let info = net.places().find(|(id, _)| *id == lobby.id()).unwrap().1;
    assert_eq!((info.capacity, info.minimum), (Some(2), 0));
}

/// Room is reserved for an output arc's most, so an arc into a place with
/// a capacity must have one, a port of a subnet included.
#[test]
fn an_arc_of_any_number_into_a_place_with_a_capacity_is_refused() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let shelf = b.place::<u32>("Shelf");
    b.capacity(shelf, 4);
    b.transition(
        "Split",
        (TakeArc::new(inbox).named("n"),),
        (shelf.named("parts").at_least(1).at_most_any(),),
        |n: Lent<u32>| (vec![*n, *n],),
    );
    assert_eq!(
        b.build().map(drop).unwrap_err().to_string(),
        "output arc \"parts\" of transition \"Split\" carries 1 or more tokens into place \
         \"Shelf\", which has a capacity of 4: declare a most, a number or as many as an input \
         arc took, so that each firing can reserve room there"
    );
    let mut level = NetBuilder::new();
    let lobby = level.place::<u32>("Lobby");
    level.port(lobby);
    level.capacity(lobby, 2);
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let subnet = b.subnet_place("Level", level.build().unwrap());
    let lobby = b.port_of::<u32>(subnet, "Lobby");
    b.transition(
        "Split",
        (TakeArc::new(inbox).named("n"),),
        (lobby.named("parts").at_most_any(),),
        |n: Lent<u32>| (vec![*n, *n],),
    );
    assert!(matches!(
        b.build(),
        Err(BuildError::InvalidOutputCount { arc, .. }) if arc == "parts"
    ));
}

/// A firing needs room for an output arc's most and leaves its place's
/// minimum, so an arc whose fixed count or most is above its place's
/// capacity, as many as an arc that takes more included, or a take arc of
/// more than its place's capacity less its minimum, could never have its
/// transition enabled, and is refused; at the bound it is not.
#[test]
fn a_limit_no_firing_could_meet_is_refused_at_build() {
    let into_shelf = |arc: fn(PlaceRef<u32>) -> OutputArc<u32>| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let shelf = b.place::<u32>("Shelf");
        b.capacity(shelf, 2);
        b.transition(
            "Split",
            (TakeArc::new(inbox).list_of(3).named("n"),),
            (arc(shelf),),
            |n: Vec<Lent<u32>>| (n.iter().map(|n| **n).collect::<Vec<_>>(),),
        );
        b.build().map(drop)
    };
    assert_eq!(
        into_shelf(|shelf| shelf.named("parts").count(3))
            .unwrap_err()
            .to_string(),
        "output arc \"parts\" of transition \"Split\" carries exactly 3 tokens into place \
         \"Shelf\", which has a capacity of 2: a firing needs room there for 3, so the \
         transition could never be enabled"
    );
    assert_eq!(
        into_shelf(|shelf| shelf.named("parts").at_least(1).at_most(3))
            .unwrap_err()
            .to_string(),
        "output arc \"parts\" of transition \"Split\" carries 1 to 3 tokens into place \
         \"Shelf\", which has a capacity of 2: a firing needs room there for 3, so the \
         transition could never be enabled"
    );
    assert!(into_shelf(|shelf| shelf.named("parts").count(2)).is_ok());
    assert!(into_shelf(|shelf| shelf.named("parts").at_most(2)).is_ok());
    // As many as an arc that takes a number is that number.
    assert_eq!(
        into_shelf(|shelf| shelf.named("parts").as_many_as("n"))
            .unwrap_err()
            .to_string(),
        "output arc \"parts\" of transition \"Split\" carries as many tokens as n took into place \
         \"Shelf\", which has a capacity of 2: n takes 3, so a firing needs room there for 3, and \
         the transition could never be enabled"
    );
    assert!(matches!(
        into_shelf(|shelf| shelf.named("parts").at_most_as_many_as("n")),
        Err(BuildError::InvalidOutputCount { arc, .. }) if arc == "parts"
    ));
    // As many as an arc of every token is at least its least: refused
    // above the capacity, passed on or new, and built at it. A most of its
    // own, a number, is the room a firing needs.
    let reset_into_shelf = |at_least: u32, arc: fn(OutputArc<u32>) -> OutputArc<u32>| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let shelf = b.place::<u32>("Shelf");
        b.capacity(shelf, 2);
        b.transition(
            "Split",
            (ResetArc::new(inbox).at_least(at_least).named("n"),),
            (arc(shelf.named("parts")),),
            |n: Vec<Lent<u32>>| (n.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        );
        b.build().map(drop)
    };
    let new_into_shelf = |at_least: u32, arc: fn(OutputArc<u32>) -> OutputArc<u32>| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let shelf = b.place::<u32>("Shelf");
        b.capacity(shelf, 2);
        b.transition(
            "Split",
            (ResetArc::new(inbox).at_least(at_least).named("n"),),
            (arc(shelf.named("parts")),),
            |n: Vec<Lent<u32>>| (n.iter().map(|n| **n).collect::<Vec<_>>(),),
        );
        b.build().map(drop)
    };
    assert_eq!(
        reset_into_shelf(3, |parts| parts.passing_on("n"))
            .unwrap_err()
            .to_string(),
        "output arc \"parts\" of transition \"Split\" carries as many tokens as n took, passing \
         on what n took into place \"Shelf\", which has a capacity of 2: n takes at least 3, so \
         a firing needs room there for at least 3, and the transition could never be enabled"
    );
    assert_eq!(
        new_into_shelf(3, |parts| parts.as_many_as("n"))
            .unwrap_err()
            .to_string(),
        "output arc \"parts\" of transition \"Split\" carries as many tokens as n took into place \
         \"Shelf\", which has a capacity of 2: n takes at least 3, so a firing needs room there \
         for at least 3, and the transition could never be enabled"
    );
    for refused in [
        reset_into_shelf(3, |parts| parts.passing_on("n").at_least(1)),
        new_into_shelf(3, |parts| parts.at_most_as_many_as("n")),
    ] {
        assert!(matches!(
            refused,
            Err(BuildError::InvalidOutputCount { arc, .. }) if arc == "parts"
        ));
    }
    for at_least in [0, 2] {
        assert!(reset_into_shelf(at_least, |parts| parts.passing_on("n")).is_ok());
        assert!(new_into_shelf(at_least, |parts| parts.as_many_as("n")).is_ok());
    }
    assert!(reset_into_shelf(3, |parts| parts.passing_on("n").at_most(2)).is_ok());

    // A port seen from the net around, with its subnet's capacity.
    let mut level = NetBuilder::new();
    let lobby = level.place::<u32>("Lobby");
    level.port(lobby);
    level.capacity(lobby, 2);
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let subnet = b.subnet_place("Level", level.build().unwrap());
    let lobby = b.port_of::<u32>(subnet, "Lobby");
    b.transition(
        "Split",
        (TakeArc::new(inbox).named("n"),),
        (lobby.named("parts").count(3),),
        |n: Lent<u32>| (vec![*n, *n, *n],),
    );
    assert!(matches!(
        b.build(),
        Err(BuildError::InvalidOutputCount { arc, .. }) if arc == "parts"
    ));

    let from_shelf = |capacity: u32, minimum: u32, count: u32| {
        let mut b = NetBuilder::new();
        let shelf = b.place::<u32>("Shelf");
        let out = b.place::<u32>("Out");
        b.capacity(shelf, capacity);
        b.minimum(shelf, minimum);
        if count == 1 {
            b.transition(
                "Pick",
                (TakeArc::new(shelf).named("n"),),
                (out.named("out").passing_on("n"),),
                |n: Lent<u32>| (n.pass_on(),),
            );
        } else {
            b.transition(
                "Pick",
                (TakeArc::new(shelf).list_of(count).named("n"),),
                (out.named("out").passing_on("n"),),
                |n: Vec<Lent<u32>>| (n.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
            );
        }
        b.build().map(drop)
    };
    assert_eq!(
        from_shelf(4, 2, 3).unwrap_err().to_string(),
        "arc \"n\" of transition \"Pick\" has a weight of 3: place \"Shelf\" has a capacity of 4 \
         and keeps 2, so it never has 3 tokens to give, and the transition could never be \
         enabled"
    );
    assert_eq!(
        from_shelf(2, 0, 3).unwrap_err().to_string(),
        "arc \"n\" of transition \"Pick\" has a weight of 3: place \"Shelf\" has a capacity of 2, \
         so it never has 3 tokens to give, and the transition could never be enabled"
    );
    assert!(matches!(
        from_shelf(2, 2, 1),
        Err(BuildError::InvalidCount { arc, count: 1, .. }) if arc == "n"
    ));
    assert!(from_shelf(4, 2, 2).is_ok());
    assert!(from_shelf(2, 1, 1).is_ok());
    // A list of 1 is held to the limits as the arc of one token is.
    let listed = |capacity: u32, minimum: u32| {
        let (mut b, shelf, out) = shelf_and_out(Some(capacity), minimum);
        b.transition(
            "Pick",
            (TakeArc::new(shelf).list_of(1).named("n"),),
            (out.named("out").passing_on("n"),),
            |n: Vec<Lent<u32>>| (n.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        );
        b.build().map(drop)
    };
    assert!(matches!(
        listed(2, 2),
        Err(BuildError::InvalidCount { arc, count: 1, .. }) if arc == "n"
    ));
    assert!(listed(2, 1).is_ok());
}

/// A builder with `Shelf`, of a capacity where given and a minimum, and
/// `Out`.
fn shelf_and_out(
    capacity: Option<u32>,
    minimum: u32,
) -> (NetBuilder, PlaceRef<u32>, PlaceRef<u32>) {
    let mut b = NetBuilder::new();
    let shelf = b.place::<u32>("Shelf");
    let out = b.place::<u32>("Out");
    if let Some(capacity) = capacity {
        b.capacity(shelf, capacity);
    }
    b.minimum(shelf, minimum);
    (b, shelf, out)
}

/// An input arc that needs more present than its place can ever hold could
/// never have its transition enabled, and is refused, naming the arc, the
/// place and the numbers: a read arc of more than the capacity, a survey
/// arc whose least is above it, a reset arc whose least is above the
/// capacity less the minimum, which it leaves, and take arcs on one place
/// that take more together than the capacity less the minimum. At the
/// bound, an inhibitor arc of any count, and a minimum with no capacity,
/// the net builds.
#[test]
fn an_input_arc_its_place_can_never_satisfy_is_refused_at_build() {
    let read = |capacity: u32, count: u32| {
        let (mut b, shelf, out) = shelf_and_out(Some(capacity), 0);
        b.transition(
            "Count",
            (ReadArc::new(shelf).list_of(count).named("seen"),),
            (out.named("out"),),
            |seen: Vec<&u32>| (seen.len() as u32,),
        );
        b.build().map(drop)
    };
    assert_eq!(
        read(2, 3).unwrap_err().to_string(),
        "arc \"seen\" of transition \"Count\" has a weight of 3: place \"Shelf\" has a capacity \
         of 2, so it never holds 3 tokens to read, and the transition could never be enabled"
    );
    assert!(read(2, 2).is_ok());

    let survey = |capacity: u32, minimum: u32, at_least: u32| {
        let (mut b, shelf, out) = shelf_and_out(Some(capacity), minimum);
        b.transition(
            "Count",
            (SurveyArc::new(shelf).at_least(at_least).named("seen"),),
            (out.named("out"),),
            |seen: Vec<&u32>| (seen.len() as u32,),
        );
        b.build().map(drop)
    };
    let refused = survey(2, 0, 3).unwrap_err();
    assert!(
        matches!(&refused, BuildError::InvalidAtLeast { transition, arc, at_least: 3, .. }
            if transition == "Count" && arc == "seen"),
        "{refused:?}"
    );
    assert_eq!(
        refused.to_string(),
        "arc \"seen\" of transition \"Count\" has a least of 3: place \"Shelf\" has a capacity \
         of 2, so it never holds 3 tokens to read, and the transition could never be enabled"
    );
    assert!(
        survey(2, 2, 2).is_ok(),
        "a survey leaves the minimum where it is"
    );

    let reset = |capacity: u32, minimum: u32, at_least: u32| {
        let (mut b, shelf, out) = shelf_and_out(Some(capacity), minimum);
        b.transition(
            "Clear",
            (ResetArc::new(shelf).at_least(at_least).named("all"),),
            (out.named("out").passing_on("all"),),
            |all: Vec<Lent<u32>>| (all.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        );
        b.build().map(drop)
    };
    assert_eq!(
        reset(4, 2, 3).unwrap_err().to_string(),
        "arc \"all\" of transition \"Clear\" has a least of 3: place \"Shelf\" has a capacity \
         of 4 and keeps 2, so it never has 3 tokens to give, and the transition could never be \
         enabled"
    );
    assert!(matches!(
        reset(2, 0, 3),
        Err(BuildError::InvalidAtLeast { arc, at_least: 3, .. }) if arc == "all"
    ));
    assert!(reset(4, 2, 2).is_ok());
    assert!(reset(2, 2, 0).is_ok(), "no least, nothing needed");

    // Two take arcs on one place, each within the limits alone.
    let two = |capacity: u32, minimum: u32| {
        let (mut b, shelf, out) = shelf_and_out(Some(capacity), minimum);
        b.transition(
            "Pair",
            (
                TakeArc::new(shelf).list_of(2).named("left"),
                TakeArc::new(shelf).list_of(2).named("right"),
            ),
            (out.named("out"),),
            |left: Vec<Lent<u32>>, right: Vec<Lent<u32>>| (*left[0] + *right[0],),
        );
        b.build().map(drop)
    };
    assert_eq!(
        two(5, 2).unwrap_err().to_string(),
        "arc \"right\" of transition \"Pair\" has a weight of 2: together with arc \"left\", \
         which takes 2, the transition takes 4 tokens from place \"Shelf\", which has a capacity \
         of 5 and keeps 2, so it never has 4 to give, and the transition could never be enabled"
    );
    assert!(matches!(
        two(3, 0),
        Err(BuildError::InvalidCount { arc, count: 2, .. }) if arc == "right"
    ));
    assert!(two(6, 2).is_ok());
    assert!(two(4, 0).is_ok());
    // Three, the last bringing the sum over.
    let (mut b, shelf, out) = shelf_and_out(Some(3), 0);
    b.transition(
        "Trio",
        (
            TakeArc::new(shelf).named("a"),
            TakeArc::new(shelf).named("b"),
            TakeArc::new(shelf).list_of(2).named("c"),
        ),
        (out.named("out"),),
        |a: Lent<u32>, b: Lent<u32>, c: Vec<Lent<u32>>| (*a + *b + *c[0],),
    );
    assert_eq!(
        b.build().map(drop).unwrap_err().to_string(),
        "arc \"c\" of transition \"Trio\" has a weight of 2: together with arcs \"a\" and \"b\", \
         which take 2 between them, the transition takes 4 tokens from place \"Shelf\", which \
         has a capacity of 3, so it never has 4 to give, and the transition could never be \
         enabled"
    );

    // An inhibitor arc asks for nothing present: it is not judged.
    let (mut b, shelf, out) = shelf_and_out(Some(2), 0);
    let inbox = b.place::<u32>("Inbox");
    b.transition(
        "Ship",
        (TakeArc::new(inbox).named("order"),),
        (out.named("out").passing_on("order"),),
        |order: Lent<u32>| (order.pass_on(),),
    )
    .inhibitor(InhibitorArc::new(shelf).count(5).named("full"));
    assert!(b.build().is_ok());

    // A minimum with no capacity limits only taking.
    let (mut b, shelf, out) = shelf_and_out(None, 5);
    b.transition(
        "Pick",
        (TakeArc::new(shelf).list_of(3).named("n"),),
        (out.named("out"),),
        |n: Vec<Lent<u32>>| (*n[0],),
    );
    assert!(b.build().is_ok());
}

// ----- what a place holds, and room --------------------------------------------

/// Where a firing takes from a place and produces into it, it holds its
/// tokens out there and, coming, only the room beyond them, so that what
/// the place holds is present, out and coming together; its room reserved
/// lists, in output arc order, the places where it holds room beyond its
/// tokens out, and no other.
#[test]
fn a_firing_reserves_only_the_room_beyond_its_own_tokens_out() {
    let mut b = NetBuilder::new();
    let bin = b.place::<u32>("Bin");
    let rack = b.place::<u32>("Rack");
    let shelf = b.place::<u32>("Shelf");
    b.capacity(bin, 2);
    b.capacity(rack, 1);
    b.capacity(shelf, 5);
    b.seed(rack, [7]);
    b.seed(shelf, [1, 2, 3]);
    let rework = b
        .transition(
            "Rework",
            (
                TakeArc::new(shelf).list_of(2).named("n"),
                TakeArc::new(rack).named("r"),
            ),
            (
                shelf.named("back").at_most(3),
                rack.named("rack").passing_on("r"),
                bin.named("scrap").at_most(1),
            ),
            |n: Vec<Lent<u32>>, r: Lent<u32>| (vec![*n[0], *n[1], 9], r.pass_on(), None::<u32>),
        )
        .id();
    let mut net = b.build().unwrap();
    let firing = net.fire(rework).unwrap().expect("named");
    assert_eq!(
        held(&net, shelf),
        (1, 2, 1, 4, Some(1)),
        "two out, one coming"
    );
    assert_eq!(held(&net, rack), (0, 1, 0, 1, Some(0)));
    assert_eq!(held(&net, bin), (0, 0, 1, 1, Some(1)));
    assert_eq!(
        room(&net.firings_in_flight()[0].room_reserved),
        [(shelf.id(), 1), (bin.id(), 1)]
    );
    net.wait(&[firing]).unwrap();
    assert_eq!(values(&net, shelf), [3, 1, 2, 9]);
    assert_eq!(held(&net, shelf), (4, 0, 0, 4, Some(1)));
    assert_eq!(values(&net, rack), [7]);
    assert_eq!(held(&net, bin), (0, 0, 0, 0, Some(2)));
}

/// The second of two transitions that fill one place waits while the first
/// is in flight, and is told why; the place refuses a token while it looks
/// empty, saying the firing holds what it holds. `First`'s function waits
/// at a gate, so that no call lands it before the test opens it.
#[test]
fn two_transitions_fill_one_place_in_turn() {
    let gate = Gate::new();
    let passes = gate.clone();
    let mut b = NetBuilder::new();
    b.exposed();
    let left = b.place::<u32>("Left");
    let right = b.place::<u32>("Right");
    let shelf = b.place::<u32>("Shelf");
    b.capacity(shelf, 1);
    b.seed(left, [1]);
    b.seed(right, [2]);
    let first = b
        .transition(
            "First",
            (TakeArc::new(left).named("n"),),
            (shelf.named("out").passing_on("n"),),
            move |n: Lent<u32>| {
                passes.pass();
                (n.pass_on(),)
            },
        )
        .id();
    let second = mover(&mut b, "Second", right, shelf);
    let mut net = b.build().unwrap();
    assert!(
        net.transition_status(first).unwrap().enabled
            && net.transition_status(second).unwrap().enabled
    );

    let firing = net.fire(first).unwrap().expect("named");
    assert_eq!(held(&net, shelf), (0, 0, 1, 1, Some(0)));
    assert_eq!(net.count(shelf.id()), 0, "it looks empty");
    let status = net.transition_status(second).unwrap();
    assert!(!status.enabled);
    assert_eq!(status.enabling_degree, 0);
    let (reason, message) = refusal(&mut net, second);
    assert_eq!(
        reason,
        NotEnabledReason::NoRoom {
            arc: "out".into(),
            place: shelf.id(),
            name: "Shelf".into(),
            room: 0,
            needs: 1,
        }
    );
    assert_eq!(
        message,
        "transition \"Second\" is not enabled: no room in place \"Shelf\": it has room for 0 and \
         the firing needs 1"
    );
    let refused = net.try_put(shelf, 9).unwrap_err();
    assert_eq!(
        refused.to_string(),
        format!(
            "place \"Shelf\" ({:?}) has a capacity of 1 and holds 1, 1 of them held by firings \
             reserved, in flight or between tries, so it has room for 0 and not for 1",
            shelf.id()
        )
    );
    assert!(matches!(
        refused,
        NetError::PlaceFull {
            capacity: 1,
            held: 1,
            present: 0,
            adding: 1,
            ..
        }
    ));
    gate.open();
    assert!(net.wait(&[firing]).unwrap()[0].landed());
    assert_eq!(held(&net, shelf), (1, 0, 0, 1, Some(0)));
    assert!(!net.transition_status(second).unwrap().enabled, "full now");
}

/// A firing that fails puts its tokens back, and they fit: the room they
/// kept was held for them while they were out.
#[test]
fn a_failed_firing_s_tokens_fit_back() {
    let mut b = NetBuilder::new();
    b.exposed();
    let shelf = b.place::<u32>("Shelf");
    let gone = b.place::<u32>("Gone");
    b.capacity(shelf, 2);
    b.seed(shelf, [1, 2]);
    let ship = b
        .transition(
            "Ship",
            (TakeArc::new(shelf).named("n"),),
            (gone.named("gone").passing_on("n"),),
            |_: Lent<u32>| -> Result<(petritype::PassOn<u32>,), Broken> { Err(Broken) },
        )
        .id();
    let mut net = b.build().unwrap();
    let firing = net.fire(ship).unwrap().expect("named");
    assert_eq!(held(&net, shelf), (1, 1, 0, 2, Some(0)));
    assert!(matches!(
        net.try_put(shelf, 3),
        Err(NetError::PlaceFull { held: 2, .. })
    ));
    let waited = net.wait(&[firing]).unwrap();
    assert!(!waited[0].landed());
    assert_eq!(values(&net, shelf), [1, 2], "back where it stood");
    assert_eq!(held(&net, shelf), (2, 0, 0, 2, Some(0)));
}

/// A firing that takes from a place and produces into it holds the larger
/// of the two there, not the sum.
#[test]
fn a_firing_that_takes_from_and_produces_into_one_place_holds_the_larger() {
    let mut b = NetBuilder::new();
    b.exposed();
    let shelf = b.place::<u32>("Shelf");
    b.capacity(shelf, 2);
    b.seed(shelf, [1, 2]);
    let turn = b
        .transition(
            "Turn",
            (TakeArc::new(shelf).named("n"),),
            (shelf.named("back").passing_on("n"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let split = b
        .transition(
            "Split",
            (TakeArc::new(shelf).named("n"),),
            (shelf.named("halves").count(2),),
            |n: Lent<u32>| (vec![*n, *n],),
        )
        .id();
    let mut net = b.build().unwrap();
    assert!(
        net.transition_status(turn).unwrap().enabled,
        "full, and it needs no room more"
    );
    let (reason, _) = refusal(&mut net, split);
    assert!(
        matches!(
            reason,
            NotEnabledReason::NoRoom {
                room: 0,
                needs: 1,
                ..
            }
        ),
        "{reason:?}"
    );
    let firing = net.fire(turn).unwrap().expect("named");
    assert_eq!(held(&net, shelf), (1, 1, 0, 2, Some(0)));
    assert_eq!(room(&net.firings_in_flight()[0].room_reserved), []);
    net.wait(&[firing]).unwrap();
    assert_eq!(values(&net, shelf), [1, 2]);
    // With one out of the place, the split fits: one present, two coming
    // for the one it took.
    let (oldest, _) = net.tokens(shelf.id()).next().unwrap();
    net.remove(shelf.id(), oldest).unwrap();
    let firing = net.fire(split).unwrap().expect("named");
    assert_eq!(held(&net, shelf), (0, 1, 1, 2, Some(0)));
    assert_eq!(
        room(&net.firings_in_flight()[0].room_reserved),
        [(shelf.id(), 1)]
    );
    net.wait(&[firing]).unwrap();
    assert_eq!(values(&net, shelf), [2, 2]);
}

/// Room is held from a firing's first moment: a reserved firing holds it,
/// launched it keeps it, and cancelled it gives it back.
#[test]
fn a_reserved_firing_holds_room() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let shelf = b.place::<u32>("Shelf");
    b.capacity(shelf, 1);
    b.seed(inbox, [1, 2]);
    let stock = b
        .transition(
            "Stock",
            (TakeArc::new(inbox).named("n"),),
            (shelf.named("out").passing_on("n"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .waits_for_launch()
        .auto_concurrency(2)
        .id();
    let mut net = b.build().unwrap();
    let reserved = net.fire(stock).unwrap().expect("named");
    assert!(reserved.is_reserved());
    let holds = [(shelf.id(), 1)];
    assert_eq!(room(&net.firings_reserved()[0].room_reserved), holds);
    assert_eq!(held(&net, shelf), (0, 0, 1, 1, Some(0)));
    assert!(
        !net.transition_status(stock).unwrap().enabled,
        "no room for a second"
    );
    assert!(net.firings_in_flight().is_empty());

    net.cancel_in_flight();
    assert_eq!(held(&net, shelf), (0, 0, 0, 0, Some(1)), "given back");
    assert!(net.transition_status(stock).unwrap().enabled);

    let reserved = net.fire(stock).unwrap().expect("named");
    let launched = net.launch(reserved.id(), Value::None).unwrap();
    assert_eq!(room(&net.firings_in_flight()[0].room_reserved), holds);
    assert_eq!(held(&net, shelf), (0, 0, 1, 1, Some(0)));
    net.wait(&[launched]).unwrap();
    assert_eq!(held(&net, shelf), (1, 0, 0, 1, Some(0)));
}

/// What a landing does not use is free again at once.
#[test]
fn room_a_landing_does_not_use_is_free_again() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let shelf = b.place::<u32>("Shelf");
    b.capacity(shelf, 2);
    b.seed(inbox, [1, 2]);
    let maybe = b
        .transition(
            "Maybe",
            (TakeArc::new(inbox).named("n"),),
            (shelf.named("out").at_most(2),),
            |n: Lent<u32>| (if *n == 1 { vec![] } else { vec![*n] },),
        )
        .id();
    let mut net = b.build().unwrap();
    let firing = net.fire(maybe).unwrap().expect("named");
    assert_eq!(held(&net, shelf), (0, 0, 2, 2, Some(0)));
    net.wait(&[firing]).unwrap();
    assert_eq!(held(&net, shelf), (0, 0, 0, 0, Some(2)));
    assert_eq!(net.transition_status(maybe).unwrap().enabling_degree, 1);
}

/// The enabling degree counts room and the minimum as it counts tokens.
#[test]
fn the_enabling_degree_counts_room_and_the_minimum() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let shelf = b.place::<u32>("Shelf");
    let float = b.place::<u32>("Float");
    let spent = b.place::<u32>("Spent");
    b.capacity(shelf, 3);
    b.minimum(float, 2);
    b.seed(inbox, [1, 2, 3, 4, 5]);
    b.seed(shelf, [9]);
    b.seed(float, [1, 2, 3, 4, 5]);
    let stock = b
        .transition(
            "Stock",
            (TakeArc::new(inbox).named("n"),),
            (shelf.named("out").passing_on("n"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .auto_concurrency(5)
        .id();
    let spend = b
        .transition(
            "Spend",
            (TakeArc::new(float).list_of(2).named("coins"),),
            (spent.named("out").passing_on("coins"),),
            |coins: Vec<Lent<u32>>| (coins.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        )
        .auto_concurrency(5)
        .id();
    let net = b.build().unwrap();
    assert_eq!(
        net.transition_status(stock).unwrap().enabling_degree,
        2,
        "room for two"
    );
    assert_eq!(
        net.transition_status(spend).unwrap().enabling_degree,
        1,
        "three may leave: one pair"
    );
}

// ----- the minimum ---------------------------------------------------------------

/// A place that starts below its minimum only fills; once it has reached
/// it, no token leaves below it, whoever takes it.
#[test]
fn a_place_that_starts_below_its_minimum_only_fills() {
    let mut b = NetBuilder::new();
    b.exposed();
    let source = b.place::<u32>("Source");
    let float = b.place::<u32>("Float");
    let spent = b.place::<u32>("Spent");
    b.minimum(float, 2);
    b.seed(source, [2, 3]);
    b.seed(float, [1]);
    let fill = mover(&mut b, "Fill", source, float);
    let spend = mover(&mut b, "Spend", float, spent);
    let mut net = b.build().unwrap();
    let (reason, message) = refusal(&mut net, spend);
    assert_eq!(
        reason,
        NotEnabledReason::KeepsMinimum {
            arc: "n".into(),
            place: float.id(),
            name: "Float".into(),
            minimum: 2,
            present: 1,
            taking: 1,
        }
    );
    assert_eq!(
        message,
        "transition \"Spend\" is not enabled: place \"Float\" keeps 2: 1 is present and the \
         firing would take 1"
    );
    let (only, _) = net.tokens(float.id()).next().unwrap();
    let first = net.remove(float.id(), only);
    assert_eq!(
        first.unwrap_err().to_string(),
        format!(
            "place \"Float\" ({:?}) keeps 2, and it would be left with 0 of the 1 present",
            float.id()
        )
    );
    net.fire_with(fill, Launch::WAIT).unwrap();
    assert!(
        !net.transition_status(spend).unwrap().enabled,
        "at its minimum"
    );
    net.fire_with(fill, Launch::WAIT).unwrap();
    assert!(net.transition_status(spend).unwrap().enabled);
    net.fire_with(spend, Launch::WAIT).unwrap();
    assert_eq!(values(&net, float), [2, 3], "the oldest left");
    assert!(!net.transition_status(spend).unwrap().enabled);
    // A caller's write that leaves no fewer is let be, below the minimum
    // or not.
    assert!(net.try_set_tokens(float, [7, 8, 9]).is_ok());
}

/// A token out with a firing does not count as remaining: a transition that
/// takes a token and passes it back waits like any other.
#[test]
fn a_token_out_with_a_firing_does_not_count_as_remaining() {
    let mut b = NetBuilder::new();
    let float = b.place::<u32>("Float");
    b.minimum(float, 1);
    b.seed(float, [1]);
    let turn = b
        .transition(
            "Turn",
            (TakeArc::new(float).named("n"),),
            (float.named("back").passing_on("n"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let mut net = b.build().unwrap();
    let (reason, _) = refusal(&mut net, turn);
    assert!(
        matches!(
            reason,
            NotEnabledReason::KeepsMinimum {
                minimum: 1,
                present: 1,
                taking: 1,
                ..
            }
        ),
        "{reason:?}"
    );
}

/// The minimum counts every token present, whatever an arc's filter
/// accepts.
#[test]
fn the_minimum_counts_every_token_whatever_the_filter_accepts() {
    let mut b = NetBuilder::new();
    let float = b.place::<u32>("Float");
    let spent = b.place::<u32>("Spent");
    b.minimum(float, 2);
    b.seed(float, [2, 4, 5]);
    let odd = b
        .transition(
            "Odd",
            (TakeArc::new(float)
                .filter(petritype::Filter::function("odd", |n: &u32| n % 2 == 1))
                .named("n"),),
            (spent.named("out").passing_on("n"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let mut net = b.build().unwrap();
    net.fire_with(odd, Launch::WAIT).unwrap();
    assert_eq!(values(&net, float), [2, 4]);
}

// ----- an arc of every token -------------------------------------------------------

/// A take of all with no least, at a place at or below its minimum, takes
/// none and does not hold its transition back (`rules/places.md` 9).
#[test]
fn a_take_all_with_no_least_takes_none_at_or_below_the_minimum() {
    for held in [0, 1, 2] {
        let mut b = NetBuilder::new();
        let shelf = b.place::<u32>("Shelf");
        b.minimum(shelf, 2);
        b.seed(shelf, 0..held);
        let sold = b.place::<usize>("Sold");
        let sell = b
            .transition(
                "Sell",
                (ResetArc::new(shelf).named("all"),),
                (sold.named("sold"),),
                |all: Vec<Lent<u32>>| (all.len(),),
            )
            .inline()
            .id();
        let mut net = b.build().unwrap();
        assert!(net.transition_status(sell).unwrap().enabled, "{held}");
        let firing = net.fire(sell).unwrap().expect("it fires");
        assert!(firing.outcome().is_some_and(|outcome| outcome.landed()));
        assert_eq!(net.count(shelf.id()), held as usize, "none taken");
        let (_, taken) = net.tokens(sold.id()).next().unwrap();
        assert_eq!(taken.downcast_ref(), Some(&0_usize));
    }
}

/// An output arc back into the place a take of all is from bounds the take
/// at nothing: where the firing would put back more than the room its take
/// leaves, the transition is not enabled, and no shorter take is tried
/// (`rules/places.md` 11).
#[test]
fn a_take_all_that_puts_back_more_than_the_room_is_not_cut_down() {
    for (held, enabled) in [(2, true), (3, false)] {
        let mut b = NetBuilder::new();
        let ring = b.place::<u32>("Ring");
        b.capacity(ring, 3);
        b.seed(ring, 0..held);
        let took = b.place::<usize>("Took");
        let grow = b
            .transition(
                "Grow",
                (ResetArc::new(ring).named("all"),),
                (
                    ring.named("back").passing_on("all"),
                    ring.named("new"),
                    took.named("took"),
                ),
                |all: Vec<Lent<u32>>| {
                    let took = all.len();
                    let back: Vec<_> = all.into_iter().map(Lent::pass_on).collect();
                    (back, 9, took)
                },
            )
            .inline()
            .id();
        let mut net = b.build().unwrap();
        assert_eq!(net.transition_status(grow).unwrap().enabled, enabled);
        if enabled {
            net.fire(grow).unwrap().expect("it fires");
            assert_eq!(net.count(ring.id()), 3);
            let (_, took) = net.tokens(took.id()).next().unwrap();
            assert_eq!(took.downcast_ref(), Some(&2_usize), "every token");
        } else {
            assert!(net.fire(grow).is_err());
        }
    }
}

/// An arc of every token that feeds a place with a capacity fills it, takes
/// the oldest and leaves the rest, and the firing says so.
#[test]
fn a_take_all_fills_a_place_with_a_capacity_and_leaves_the_rest() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let shelf = b.place::<u32>("Shelf");
    b.capacity(shelf, 3);
    b.seed(inbox, [1, 2, 3, 4, 5]);
    b.seed(shelf, [9]);
    let stock = b
        .transition(
            "Stock",
            (ResetArc::new(inbox).named("all"),),
            (shelf.named("out").passing_on("all"),),
            |all: Vec<Lent<u32>>| (all.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        )
        .waits_for_launch()
        .id();
    let insist = b
        .transition(
            "Insist",
            (ResetArc::new(inbox).at_least(1).named("all"),),
            (shelf.named("out").passing_on("all"),),
            |all: Vec<Lent<u32>>| (all.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let reserved = net.fire(stock).unwrap().expect("named");
    let expected = vec![("all".to_owned(), 3, shelf.id(), Limit::Room)];
    assert_eq!(left(&net.firings_reserved()[0].left_behind), expected);
    let told: Vec<_> = net
        .drain_events()
        .filter_map(|event| match event {
            Event::Reserved { left_behind, .. } => Some(left(&left_behind)),
            _ => None,
        })
        .collect();
    assert_eq!(told, std::slice::from_ref(&expected));
    let launched = net.launch(reserved.id(), Value::None).unwrap();
    assert_eq!(left(&net.firings_in_flight()[0].left_behind), expected);
    let none_told: Vec<_> = net
        .drain_events()
        .filter_map(|event| match event {
            Event::Launched { left_behind, .. } => Some(left(&left_behind)),
            _ => None,
        })
        .collect();
    assert_eq!(none_told, [vec![]], "told at its reservation");
    net.wait(&[launched]).unwrap();
    assert_eq!(values(&net, inbox), [3, 4, 5], "the newest stay");
    assert_eq!(values(&net, shelf), [9, 1, 2]);
    // Full: with no least it takes none, and with one it waits.
    assert!(net.transition_status(stock).unwrap().enabled);
    let (reason, _) = refusal(&mut net, insist);
    assert_eq!(
        reason,
        NotEnabledReason::NoRoom {
            arc: "out".into(),
            place: shelf.id(),
            name: "Shelf".into(),
            room: 0,
            needs: 1,
        }
    );
}

/// An arc of every token takes all above its place's minimum; where the
/// minimum and the room give the same bound, the minimum is named.
#[test]
fn a_take_all_takes_all_above_a_minimum() {
    let build = |tokens: &[u32]| {
        let mut b = NetBuilder::new();
        let float = b.place::<u32>("Float");
        let shelf = b.place::<u32>("Shelf");
        b.minimum(float, 2);
        b.capacity(shelf, 2);
        b.seed(float, tokens.to_vec());
        let sweep = b
            .transition(
                "Sweep",
                (ResetArc::new(float).named("all"),),
                (shelf.named("out").passing_on("all"),),
                |all: Vec<Lent<u32>>| (all.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
            )
            .id();
        let insist = b
            .transition(
                "Insist",
                (ResetArc::new(float).at_least(1).named("all"),),
                (),
                |_: Vec<Lent<u32>>| {},
            )
            .id();
        (b.build().unwrap(), float, shelf, sweep, insist)
    };
    let (mut net, float, shelf, sweep, insist) = build(&[1, 2, 3, 4]);
    let firing = net.fire(sweep).unwrap().expect("named");
    assert_eq!(
        left(&net.firings_in_flight()[0].left_behind),
        [("all".to_owned(), 2, float.id(), Limit::Minimum)],
        "two may leave, and there is room for two: the minimum is named"
    );
    let told = &net.firings_in_flight()[0].left_behind[0];
    assert_eq!(
        (told.name.as_str(), told.net),
        ("Float", None),
        "a place of its own net, by its name"
    );
    net.wait(&[firing]).unwrap();
    assert_eq!(values(&net, float), [3, 4]);
    assert_eq!(values(&net, shelf), [1, 2]);
    let (reason, message) = refusal(&mut net, insist);
    assert!(matches!(
        reason,
        NotEnabledReason::KeepsMinimum {
            minimum: 2,
            present: 2,
            taking: 1,
            ..
        }
    ));
    assert!(
        message.ends_with("place \"Float\" keeps 2: 2 are present and the firing would take 1")
    );

    let (mut net, _, shelf, sweep, _) = build(&[1, 2, 3, 4, 5]);
    net.fire(sweep).unwrap().expect("named");
    assert_eq!(
        left(&net.firings_in_flight()[0].left_behind),
        [("all".to_owned(), 3, shelf.id(), Limit::Room)],
        "three may leave, and there is room for two"
    );
}

/// An arc of every token that a limit bounds waits only while a token it
/// would take is being read, not one it would leave behind; one that no
/// limit bounds takes every token, so it waits while any is being read.
#[test]
fn a_take_all_a_limit_bounds_waits_only_for_a_token_it_would_take() {
    // Float holds 1, 2 and 3; Look reads the one numbered `read` until its
    // gate opens; Sweep takes every token Float lets go.
    let build = |minimum: u32, read: u32| {
        let gate = Gate::new();
        let held = gate.clone();
        let mut b = NetBuilder::new();
        let float = b.place::<u32>("Float");
        let looks = b.place::<()>("Looks");
        let out = b.place::<u32>("Out");
        b.minimum(float, minimum);
        b.seed(float, [1, 2, 3]);
        b.seed(looks, [()]);
        let this_one = Filter::function("this one", move |n: &u32| *n == read);
        let look = b
            .transition(
                "Look",
                (
                    TakeArc::new(looks).named("look"),
                    ReadArc::new(float).filter(this_one).named("float"),
                ),
                (),
                move |_: Lent<()>, _: &u32| held.pass(),
            )
            .id();
        let sweep = b
            .transition(
                "Sweep",
                (ResetArc::new(float).named("all"),),
                (out.named("out").passing_on("all"),),
                |all: Vec<Lent<u32>>| (all.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
            )
            .id();
        let mut net = b.build().unwrap();
        let reading = net.fire_with(look, ROOM).unwrap().expect("named");
        (net, gate, reading, look, sweep, float, out)
    };
    let waits_for_look = |net: &mut Net, sweep: TransitionId, look: TransitionId| {
        assert!(net.transition_status(sweep).unwrap().enabled);
        matches!(
            net.fire_with(sweep, ROOM).map(drop),
            Err(NetError::TokensBeingRead { transition, reader: Some((reader, _)), .. })
                if transition == sweep && reader == look
        )
    };

    // Float keeps 1, so Sweep takes 1 and 2 and leaves 3, which Look reads.
    let (mut net, gate, reading, _, sweep, float, out) = build(1, 3);
    let swept = net.fire_with(sweep, ROOM).unwrap().expect("3 is left");
    net.wait(&[swept]).unwrap();
    assert_eq!(values(&net, out), [1, 2]);
    assert_eq!(values(&net, float), [3]);
    gate.open();
    net.wait(&[reading]).unwrap();

    // Look reads 1, which Sweep would take.
    let (mut net, gate, reading, look, sweep, _, out) = build(1, 1);
    assert!(waits_for_look(&mut net, sweep, look));
    gate.open();
    net.wait(&[reading]).unwrap();
    let swept = net.fire_with(sweep, ROOM).unwrap().expect("1 is free");
    net.wait(&[swept]).unwrap();
    assert_eq!(values(&net, out), [1, 2]);

    // With no minimum Sweep would take 3 too.
    let (mut net, gate, reading, look, sweep, _, _) = build(0, 3);
    assert!(waits_for_look(&mut net, sweep, look));
    gate.open();
    net.wait(&[reading]).unwrap();
}

// ----- nets inside nets -----------------------------------------------------------

/// A port is one place: the net around and its subnet fill it together.
#[test]
fn a_port_with_a_capacity_is_fed_from_both_nets() {
    let mut level = NetBuilder::new();
    let hall = level.place::<u32>("Hall");
    let lobby = level.place::<u32>("Lobby");
    level.port(lobby);
    level.capacity(lobby, 2);
    level.seed(hall, [1, 2]);
    let enter = mover(&mut level, "Enter", hall, lobby);
    let mut b = NetBuilder::new();
    let street = b.place::<u32>("Street");
    b.seed(street, [7, 8]);
    let subnet = b.subnet_place("Level", level.build().unwrap());
    let door = b.port_of::<u32>(subnet, "Lobby");
    let arrive = mover(&mut b, "Arrive", street, door);
    let mut net = b.build().unwrap();

    let firing = net.fire(arrive).unwrap().expect("named");
    assert_eq!(net.holding(door.id()).coming, 1);
    let inner = net.subnet(subnet.id()).unwrap();
    assert_eq!(
        inner.holding(lobby.id()),
        net.holding(door.id()),
        "one place"
    );
    assert!(
        inner.transition_status(enter).unwrap().enabled,
        "room for one more"
    );
    net.wait(&[firing]).unwrap();
    // The subnet takes its turn and fills the port.
    net.had_its_turn();
    let walked = net.fire(None).unwrap().expect("Enter");
    net.wait(&[walked]).unwrap();
    assert_eq!(net.count(door.id()), 2);
    let (reason, _) = refusal(&mut net, arrive);
    assert!(
        matches!(reason, NotEnabledReason::NoRoom { place, room: 0, needs: 1, .. } if place == door.id()),
        "{reason:?}"
    );
    assert!(
        !net.subnet(subnet.id())
            .unwrap()
            .transition_status(enter)
            .unwrap()
            .enabled
    );
}

// ----- writes from outside a firing -------------------------------------------------

#[test]
fn a_caller_s_write_over_the_capacity_is_refused_whole() {
    let mut b = NetBuilder::new();
    b.exposed();
    let shelf = b.place::<u32>("Shelf");
    b.capacity(shelf, 3);
    b.seed(shelf, [1]);
    let mut net = b.build().unwrap();
    net.record_events(true);
    assert!(matches!(
        net.try_extend(shelf, [2, 3, 4]),
        Err(NetError::PlaceFull {
            held: 1,
            adding: 3,
            ..
        })
    ));
    assert!(matches!(
        net.try_set_tokens(shelf, [2, 3, 4, 5]),
        Err(NetError::PlaceFull {
            held: 1,
            adding: 3,
            ..
        })
    ));
    assert!(matches!(
        net.apply(Command::extend(shelf, [2, 3, 4])),
        Err(CommandError::Net(NetError::PlaceFull { .. }))
    ));
    assert!(matches!(
        net.apply(Command::set_tokens(shelf, [2, 3, 4, 5])),
        Err(CommandError::Net(NetError::PlaceFull { .. }))
    ));
    assert_eq!(values(&net, shelf), [1], "nothing changed");
    assert_eq!(net.drain_events().count(), 0, "nothing told");
    net.try_extend(shelf, [2, 3]).unwrap();
    net.try_set_tokens(shelf, [4, 5, 6]).unwrap();
    assert_eq!(values(&net, shelf), [4, 5, 6]);
    assert!(matches!(
        net.try_put(shelf, 7),
        Err(NetError::PlaceFull { .. })
    ));
}

#[test]
#[should_panic(expected = "has a capacity of 1 and holds 1, so it has room for 0 and not for 1")]
fn a_put_over_the_capacity_panics_with_the_refusal() {
    let mut b = NetBuilder::new();
    b.exposed();
    let shelf = b.place::<u32>("Shelf");
    b.capacity(shelf, 1);
    b.seed(shelf, [1]);
    let mut net = b.build().unwrap();
    net.put(shelf, 2);
}

#[test]
fn a_caller_s_write_below_the_minimum_is_refused_whole() {
    let mut b = NetBuilder::new();
    b.exposed();
    let float = b.place::<u32>("Float");
    b.minimum(float, 2);
    b.seed(float, [1, 2, 3]);
    let mut net = b.build().unwrap();
    let (first, _) = net.tokens(float.id()).next().unwrap();
    net.remove(float.id(), first).unwrap();
    let (second, _) = net.tokens(float.id()).next().unwrap();
    assert!(matches!(
        net.remove(float.id(), second),
        Err(NetError::BelowMinimum {
            minimum: 2,
            present: 2,
            left: 1,
            ..
        })
    ));
    assert!(matches!(
        net.apply(Command::remove(float, second)),
        Err(CommandError::Net(NetError::BelowMinimum { .. }))
    ));
    assert!(matches!(
        net.try_set_tokens(float, [7]),
        Err(NetError::BelowMinimum { left: 1, .. })
    ));
    assert!(matches!(
        net.apply(Command::set_tokens(float, Vec::<u32>::new())),
        Err(CommandError::Net(NetError::BelowMinimum { left: 0, .. }))
    ));
    assert_eq!(values(&net, float), [2, 3], "nothing changed");
    // A token it does not hold is no such token, whatever the minimum.
    assert!(matches!(
        net.remove(float.id(), first),
        Err(NetError::NoSuchToken { .. })
    ));
}

/// A control's inject into a full place is a refused press, with the
/// net's refusal and its message.
#[test]
fn an_inject_into_a_full_place_is_refused() {
    let mut b = NetBuilder::new();
    b.exposed();
    let shelf = b.place::<u32>("Shelf");
    b.capacity(shelf, 1);
    b.control(Control::inject("add", "Add", shelf, |_, _| 1));
    let mut net = b.build().unwrap();
    net.press("add", Value::None).unwrap();
    match net.press("add", Value::None) {
        Err(refused @ PressError::Write(NetError::PlaceFull { .. })) => {
            let message = refused.to_string();
            assert!(
                message.contains(
                    "has a capacity of 1 and holds 1, so it has room for 0 and not for 1"
                ),
                "{message}"
            )
        }
        other => panic!("refused, not {other:?}"),
    }
    assert_eq!(net.count(shelf.id()), 1);
}

/// A marking loaded is restored as it was saved, below a minimum or not;
/// one over a capacity is refused whole.
#[cfg(feature = "serde")]
#[test]
fn a_marking_loaded_keeps_to_the_capacity_and_not_the_minimum() {
    let mut b = NetBuilder::new();
    b.exposed();
    let shelf = b.place::<u32>("Shelf");
    let float = b.place::<u32>("Float");
    b.serializable(shelf);
    b.serializable(float);
    b.capacity(shelf, 2);
    b.minimum(float, 2);
    b.seed(float, [1, 2]);
    let mut net = b.build().unwrap();
    let mut marking = net.export_marking().unwrap();
    marking.insert("Float", vec![serde_json::json!(5)]);
    net.import_marking(&marking).unwrap();
    assert_eq!(values(&net, float), [5], "below its minimum, as saved");
    marking.insert(
        "Shelf",
        vec![
            serde_json::json!(1),
            serde_json::json!(2),
            serde_json::json!(3),
        ],
    );
    marking.insert("Float", vec![]);
    assert!(matches!(
        net.import_marking(&marking),
        Err(CommandError::Net(NetError::PlaceFull {
            capacity: 2,
            adding: 3,
            ..
        }))
    ));
    assert_eq!(values(&net, float), [5], "nothing changed");
}

/// A transition function's put into a net its token carries is checked as
/// it is made, its earlier writes counted, against the most its arc's reach
/// declares, for which the room is reserved, and a refused one fails the
/// firing as a function's failure. A removal is judged against the place's
/// minimum as the firing lands, on the whole of the function's writes
/// there, and fails it as a result that could not be placed, naming the
/// net. Under its old name it pinned the removal's refusal as made.
#[test]
fn a_function_s_put_keeps_to_its_reach_as_made_and_its_removal_to_the_minimum_as_it_lands() {
    #[derive(Clone, Copy, Debug)]
    enum Work {
        PutTwo,
        Remove,
        Swap,
    }
    let garage = || {
        let mut b = NetBuilder::new();
        let bay = b.place::<u32>("Bay");
        b.port(bay);
        b.capacity(bay, 2);
        b.minimum(bay, 1);
        b.seed(bay, [1]);
        b.build().unwrap()
    };
    let build = |work: Work, most: u32| {
        let mut b = NetBuilder::new();
        let garages = b.place_nested::<Net>("Garages");
        b.seed(garages, [garage()]);
        let id = b
            .transition(
                "Work",
                (TakeArc::new(garages)
                    .reaching([Reach::new("Bay").at_most(most).removes_at_most_any()])
                    .named("garage"),),
                (garages.named("garages").passing_on("garage"),),
                move |garage: Lent<Net>| -> Result<(petritype::PassOn<Net>,), NetError> {
                    let bay = garage.place_ref::<u32>("Bay").unwrap();
                    let (old, _) = garage.tokens(bay.id()).next().unwrap();
                    match work {
                        Work::PutTwo => {
                            garage.net().put(bay, 2)?;
                            garage.net().put(bay, 3)?;
                        }
                        Work::Remove => garage.net().remove(bay, old).map(drop)?,
                        Work::Swap => {
                            garage.net().put(bay, 2)?;
                            garage.net().remove(bay, old).map(drop)?;
                        }
                    }
                    Ok((garage.pass_on(),))
                },
            )
            .id();
        (b.build().unwrap(), id, garages)
    };
    let run = |work: Work| {
        let (mut net, id, garages) = build(work, 1);
        let firing = net.fire_with(id, Launch::WAIT).unwrap().expect("named");
        let inner = net.tokens(garages.id()).next().unwrap().0;
        let inner = net.token::<Net>(garages.id(), inner).unwrap();
        let bay = inner.place_named("Bay").unwrap();
        let tokens: Vec<u32> = inner
            .tokens(bay)
            .map(|(_, value)| *value.downcast_ref::<u32>().unwrap())
            .collect();
        (firing, tokens, inner.id())
    };
    // The reach reserves room for its most, so a transition function that
    // would put two where there is room for one declares a most of 2 and is
    // held back, or a most of 1 and is refused its second put.
    let (net, id, _) = build(Work::PutTwo, 2);
    assert!(matches!(
        net.why_held_back(id),
        Some(NotEnabledReason::NoRoomInCarriedNet {
            room: 1,
            needs: 2,
            ..
        })
    ));
    let (firing, tokens, _) = run(Work::PutTwo);
    let failed = failed(&firing);
    assert_eq!(failed.kind, petritype::FailureKind::TransitionFunction);
    assert!(
        failed.error.to_string().contains(
            "reaches it with at most 1 token, and the transition function has put 1 there already"
        ),
        "{}",
        failed.error
    );
    assert_eq!(tokens, [1], "nothing written");
    let (firing, tokens, garage) = run(Work::Remove);
    let failure = self::failed(&firing);
    assert_eq!(failure.kind, petritype::FailureKind::Unplaced);
    assert!(matches!(
        failure.error.downcast_ref::<NetError>(),
        Some(NetError::BelowMinimum {
            minimum: 1,
            present: 1,
            left: 0,
            landing: Some(_),
            ..
        })
    ));
    assert_eq!(
        failure.error.to_string(),
        format!(
            "landing the transition function's writes into net \"{garage:?}\" is refused: place \
             \"Bay\" keeps 1, and it would be left with 0 of the 1 present. A transition \
             function's removal is checked against the minimum as its firing lands, so a function \
             that removes puts others there before it returns"
        )
    );
    assert_eq!(tokens, [1]);
    let (firing, tokens, _) = run(Work::Swap);
    assert!(
        matches!(firing.outcome(), Some(Outcome::Landed { .. })),
        "{:?}",
        firing.outcome()
    );
    assert_eq!(tokens, [2], "the writes land together");
}

// ----- the two panics a refused write had -----------------------------------------

/// A net with a firing reserved in it: as a token, it cannot come under
/// another net's clock.
fn busy_net() -> Net {
    let mut b = NetBuilder::new();
    let ready = b.place::<u32>("Ready");
    b.seed(ready, [1]);
    b.transition(
        "Sail",
        (TakeArc::new(ready).named("ready"),),
        (),
        |_: Lent<u32>| {},
    )
    .waits_for_launch();
    let mut net = b.build().unwrap();
    assert!(net.fire(None).unwrap().unwrap().is_reserved());
    net
}

/// A batch refused at its second token changes nothing and does not panic:
/// the whole batch is checked before any of it is written.
#[test]
fn a_batch_refused_in_the_middle_changes_nothing() {
    let mut b = NetBuilder::new();
    b.exposed();
    let ships = b.place_nested::<Net>("Ships");
    let mut net = b.build().unwrap();
    let free = NetBuilder::new().build().unwrap();
    let refused = net.try_extend(ships, [free, busy_net()]);
    assert!(
        matches!(refused, Err(NetError::InFlight { .. })),
        "{refused:?}"
    );
    assert_eq!(net.count(ships.id()), 0, "not even the first");
}

/// A control's inject that its place refuses is a refused press, not a
/// panic, and changes nothing.
#[test]
fn a_refused_inject_is_a_refused_press() {
    let mut b = NetBuilder::new();
    b.exposed();
    let ships = b.place_nested::<Net>("Ships");
    b.control(Control::inject("launch", "Launch", ships, |_, _| {
        busy_net()
    }));
    let mut net = b.build().unwrap();
    let refused = net.press("launch", Value::None);
    assert!(
        matches!(refused, Err(PressError::Write(NetError::InFlight { .. }))),
        "{refused:?}"
    );
    assert_eq!(net.count(ships.id()), 0);
}

// ----- held back -------------------------------------------------------------------

/// Where a shortage of tokens and a limit both hold a transition back, the
/// shortage is told.
#[test]
fn a_shortage_of_tokens_is_told_before_a_limit() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let shelf = b.place::<u32>("Shelf");
    b.capacity(shelf, 1);
    b.seed(shelf, [1]);
    let stock = mover(&mut b, "Stock", inbox, shelf);
    let mut net = b.build().unwrap();
    assert_eq!(refusal(&mut net, stock).0, NotEnabledReason::NoBinding);
}

/// `why_held_back` tells, without firing, the reason a refused fire gives:
/// each kind of it, `None` for an enabled transition and an unknown id, and
/// nothing in the net changes for the asking.
#[test]
fn why_a_transition_is_held_back_is_told_without_firing_it() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let shelf = b.place::<u32>("Shelf");
    let float = b.place::<u32>("Float");
    let out = b.place::<u32>("Out");
    let spare = b.place::<u32>("Spare");
    b.capacity(shelf, 1);
    b.minimum(float, 1);
    b.seed(inbox, [1, 2, 3]);
    b.seed(shelf, [9]);
    b.seed(float, [7]);
    let stock = mover(&mut b, "Stock", inbox, shelf);
    let spend = mover(&mut b, "Spend", float, out);
    let empty = mover(&mut b, "Empty", spare, inbox);
    let move_on = b
        .transition(
            "Move On",
            (TakeArc::new(inbox).named("n"),),
            (out.named("out").passing_on("n"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .waits_for_launch()
        .id();
    let off = mover(&mut b, "Off", inbox, out);
    let mut net = b.build().unwrap();
    net.switch_off(off).unwrap();
    let _reserved = net.fire(move_on).unwrap().expect("reserved");
    let counter = net.state_counter();
    net.drain_events().for_each(drop);

    let asked = [stock, spend, empty, move_on, off];
    let told: Vec<Option<NotEnabledReason>> = asked
        .into_iter()
        .map(|transition| net.why_held_back(transition))
        .collect();
    assert_eq!(net.state_counter(), counter, "asking changes nothing");
    assert_eq!(net.drain_events().count(), 0, "and tells nothing");
    assert_eq!(
        told,
        [
            Some(NotEnabledReason::NoRoom {
                arc: "out".into(),
                place: shelf.id(),
                name: "Shelf".into(),
                room: 0,
                needs: 1,
            }),
            Some(NotEnabledReason::KeepsMinimum {
                arc: "n".into(),
                place: float.id(),
                name: "Float".into(),
                minimum: 1,
                present: 1,
                taking: 1,
            }),
            Some(NotEnabledReason::NoBinding),
            Some(NotEnabledReason::AutoConcurrencyReached {
                auto_concurrency: 1
            }),
            Some(NotEnabledReason::SwitchedOff { firing: None }),
        ]
    );
    // Each is the reason the refused fire gives.
    for (transition, told) in asked.into_iter().zip(told) {
        assert_eq!(Some(refusal(&mut net, transition).0), told);
    }
    assert_eq!(
        net.why_held_back(TransitionId::new(99)),
        None,
        "an unknown id"
    );

    // An enabled transition is held back by nothing.
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let go = mover(&mut b, "Go", inbox, out);
    let net = b.build().unwrap();
    assert!(net.transition_status(go).unwrap().enabled);
    assert_eq!(net.why_held_back(go), None);
}

/// A transition a limit holds back is not enabled in every sense: it holds
/// back nothing of lower priority.
#[test]
fn a_transition_held_back_by_a_limit_holds_back_nothing() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let shelf = b.place::<u32>("Shelf");
    let floor = b.place::<u32>("Floor");
    b.capacity(shelf, 1);
    b.seed(inbox, [1]);
    b.seed(shelf, [9]);
    let high = b
        .transition(
            "High",
            (TakeArc::new(inbox).named("n"),),
            (shelf.named("out").passing_on("n"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .priority(5.0)
        .id();
    let low = mover(&mut b, "Low", inbox, floor);
    let net = b.build().unwrap();
    assert!(!net.transition_status(high).unwrap().enabled);
    assert_eq!(net.firable().unwrap(), [low]);
    assert_eq!(net.transition_status(low).unwrap().outranked_by, None);
}

/// With serde, a topology writes a place's limits only where declared, so
/// that the shape of a net without them is what it always was.
#[cfg(feature = "serde")]
#[test]
fn a_topology_writes_a_place_s_limits_only_where_declared() {
    let mut b = NetBuilder::new();
    let shelf = b.place::<u32>("Shelf");
    let float = b.place::<u32>("Float");
    b.place::<u32>("Plain");
    b.capacity(shelf, 3);
    b.minimum(float, 2);
    let net = b.build().unwrap();
    let topology = serde_json::to_value(net.topology()).unwrap();
    let places = topology["places"].as_array().unwrap();
    assert_eq!(places[0]["capacity"], 3);
    assert!(places[0].get("minimum").is_none());
    assert_eq!(places[1]["minimum"], 2);
    assert!(places[1].get("capacity").is_none());
    assert!(places[2].get("capacity").is_none() && places[2].get("minimum").is_none());
    let holding = serde_json::to_value(net.holding(shelf.id())).unwrap();
    assert_eq!(
        holding,
        serde_json::json!({"present": 0, "out": 0, "coming": 0, "held": 0, "room": 3})
    );
}

/// A timed transition a limit holds back is not enabled, so it has no
/// enabling instant and its wait does not run until there is room.
#[test]
fn a_timed_transition_held_back_by_a_limit_waits_for_nothing() {
    let start = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000);
    let mut b = NetBuilder::new();
    b.clock(petritype::Clock::simulated(start));
    b.exposed();
    let inbox = b.place::<u32>("Inbox");
    let shelf = b.place::<u32>("Shelf");
    b.capacity(shelf, 1);
    b.seed(inbox, [1]);
    b.seed(shelf, [9]);
    let stock = b
        .transition(
            "Stock",
            (TakeArc::new(inbox).named("n"),),
            (shelf.named("out").passing_on("n"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .timing(petritype::Timing::after(std::time::Duration::from_secs(10)))
        .id();
    let mut net = b.build().unwrap();
    let status = net.transition_status(stock).unwrap();
    assert!(!status.enabled);
    assert_eq!(status.enabled_since, None, "no enabling instant");
    let (full, _) = net.tokens(shelf.id()).next().unwrap();
    net.remove(shelf.id(), full).unwrap();
    let status = net.transition_status(stock).unwrap();
    assert!(status.enabled);
    assert_eq!(status.enabled_since, Some(start));
}

/// Each reason a limit gives names the arc whose limit it is: the input arc
/// for a minimum, an arc of every token's own for one held below its least,
/// and the output arc for room, the one that takes its number from such an
/// arc where that is what is short.
#[test]
fn a_reason_names_the_arc_whose_limit_it_is() {
    let mut b = NetBuilder::new();
    let float = b.place::<u32>("Float");
    let spare = b.place::<u32>("Spare");
    let shelf = b.place::<u32>("Shelf");
    let rack = b.place::<u32>("Rack");
    b.minimum(float, 2);
    b.capacity(shelf, 1);
    b.capacity(rack, 1);
    b.seed(float, [1, 2]);
    b.seed(spare, [5, 6]);
    b.seed(shelf, [9]);
    b.seed(rack, [8]);
    // Two arcs take from the float: the first is named.
    let spend = b
        .transition(
            "Spend",
            (
                TakeArc::new(spare).named("other"),
                TakeArc::new(float).named("first"),
                TakeArc::new(float).named("second"),
            ),
            (),
            |_: Lent<u32>, _: Lent<u32>, _: Lent<u32>| {},
        )
        .id();
    // Held below its least by the minimum: the arc itself.
    let sweep = b
        .transition(
            "Sweep",
            (ResetArc::new(float).at_least(1).named("all"),),
            (),
            |_: Vec<Lent<u32>>| {},
        )
        .id();
    // Two output arcs short of room: the first in output order.
    let stock = b
        .transition(
            "Stock",
            (TakeArc::new(spare).named("n"),),
            (
                rack.named("to rack").at_most(1),
                shelf.named("to shelf").passing_on("n"),
            ),
            |n: Lent<u32>| (None::<u32>, n.pass_on()),
        )
        .id();
    // An arc of every token held below its least by the room of the output
    // arc that takes its number from it.
    let pack = b
        .transition(
            "Pack",
            (ResetArc::new(spare).at_least(1).named("all"),),
            (rack.named("packed").passing_on("all"),),
            |all: Vec<Lent<u32>>| (all.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        )
        .id();
    let net = b.build().unwrap();
    let arc = |transition| match net.why_held_back(transition) {
        Some(
            NotEnabledReason::KeepsMinimum { arc, .. }
            | NotEnabledReason::NoRoom { arc, .. }
            | NotEnabledReason::NoRoomInCarriedNet { arc, .. },
        ) => arc,
        other => panic!("held back by a limit, not {other:?}"),
    };
    assert_eq!(arc(spend), "first");
    assert_eq!(arc(sweep), "all");
    assert_eq!(arc(stock), "to rack");
    assert_eq!(arc(pack), "packed");
}

/// The room a firing reserves is told by its `Reserved`, or by its
/// `Launched` when it launched as it was chosen, as the listings give it,
/// each place of its own net by its name and with no net; a launch of a
/// firing reserved tells none again.
#[test]
fn the_room_a_firing_reserves_is_told_as_it_is_listed() {
    let mut b = NetBuilder::new();
    b.exposed();
    let inbox = b.place::<u32>("Inbox");
    let shelf = b.place::<u32>("Shelf");
    let bin = b.place::<u32>("Bin");
    b.capacity(shelf, 2);
    b.capacity(bin, 3);
    b.seed(inbox, [1, 2]);
    let stock = b
        .transition(
            "Stock",
            (TakeArc::new(inbox).named("n"),),
            (
                bin.named("waste").at_most(2),
                shelf.named("out").passing_on("n"),
            ),
            |n: Lent<u32>| (Vec::<u32>::new(), n.pass_on()),
        )
        .waits_for_launch()
        .id();
    let move_on = b
        .transition(
            "Move On",
            (TakeArc::new(inbox).named("n"),),
            (shelf.named("out").passing_on("n"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let mut net = b.build().unwrap();
    net.switch_off(move_on).unwrap();
    net.record_events(true);
    let told = |reserved: &[RoomReserved]| -> Vec<(PlaceId, u32, String, Option<petritype::NetId>, usize)> {
        reserved
            .iter()
            .map(|each| (each.place, each.room, each.name.clone(), each.net, each.path.len()))
            .collect()
    };
    let expected = vec![
        (bin.id(), 2, "Bin".to_owned(), None, 0),
        (shelf.id(), 1, "Shelf".to_owned(), None, 0),
    ];

    let reserved = net.fire(stock).unwrap().expect("named");
    assert_eq!(told(&net.firings_reserved()[0].room_reserved), expected);
    let events: Vec<Event> = net.drain_events().collect();
    let reserved_told: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            Event::Reserved { room_reserved, .. } => Some(told(room_reserved)),
            _ => None,
        })
        .collect();
    assert_eq!(reserved_told, std::slice::from_ref(&expected));

    let launched = net.launch(reserved.id(), Value::None).unwrap();
    assert_eq!(told(&net.firings_in_flight()[0].room_reserved), expected);
    let launched_told: Vec<_> = net
        .drain_events()
        .filter_map(|event| match event {
            Event::Launched { room_reserved, .. } => Some(told(&room_reserved)),
            _ => None,
        })
        .collect();
    assert_eq!(launched_told, [vec![]], "told at its reservation");
    net.wait(&[launched]).unwrap();
    net.drain_events().for_each(drop);

    net.switch_on(move_on).unwrap();
    let firing = net.fire(move_on).unwrap().expect("named");
    let launched_told: Vec<_> = net
        .drain_events()
        .filter_map(|event| match event {
            Event::Launched { room_reserved, .. } => Some(told(&room_reserved)),
            _ => None,
        })
        .collect();
    assert_eq!(
        launched_told,
        [vec![(shelf.id(), 1, "Shelf".to_owned(), None, 0)]]
    );
    net.wait(&[firing]).unwrap();
}

/// `places.md` 11. `Move` takes 2 from `Out` and puts there as many as it
/// takes from `In`: the 2 it takes out are room for 2 more, so its arc of
/// every token takes 4 where the room is 2, and tells the 6 it left.
#[test]
fn a_take_all_counts_the_room_its_firing_frees_in_the_place_it_feeds() {
    let mut b = NetBuilder::new();
    let source = b.place::<u32>("In");
    let out = b.place::<u32>("Out");
    b.capacity(out, 5);
    b.seed(source, 1..=10);
    b.seed(out, [101, 102, 103]);
    let moving = b
        .transition(
            "Move",
            (
                ResetArc::new(source).named("moved"),
                TakeArc::new(out).list_of(2).named("cleared"),
            ),
            (out.named("out").as_many_as("moved"),),
            |moved: Vec<Lent<u32>>, _cleared: Vec<Lent<u32>>| {
                (moved.iter().map(|each| **each).collect::<Vec<u32>>(),)
            },
        )
        .inline()
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    net.fire(moving).unwrap().expect("named");
    let told: Vec<_> = net
        .drain_events()
        .filter_map(|event| match event {
            Event::Launched { left_behind, .. } => Some(left(&left_behind)),
            _ => None,
        })
        .collect();
    assert_eq!(told, [vec![("moved".to_owned(), 6, out.id(), Limit::Room)]]);
    assert_eq!(values(&net, out), [103, 1, 2, 3, 4]);
    assert_eq!(values(&net, source), [5, 6, 7, 8, 9, 10]);
}
