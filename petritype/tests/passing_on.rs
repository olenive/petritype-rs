//! A token passed on keeps its id while it stays in its net, keeps its
//! position when it goes back to the place it was taken from, and arrives
//! as the newest in any other (`dev-docs/API_MODEL.md`, "Firing"): so a
//! place keeps its tokens in order of arrival, apart from their ids, and
//! everything that reads a place in order does so too.

use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};

use petritype::{
    Does, Event, FailureKind, Filter, FiringId, Guard, InputToken, Launch, Lent, Net, NetBuilder,
    NetError, Out, OutputArc, OutputFault, OutputRefused, Outputs, PassOn, PassOnAll, PlaceRef,
    PlacedToken, Placement, PlacementFunction, Query, ResetArc, TakeArc, TokenId,
};

use crate::support;
use support::gate::{Gate, InTurn};
use support::{UNTIMED, Waiting, timeless};

/// Room for every transition function a test here holds in flight at once:
/// no test here is about the thread limit.
const ROOM: Launch = Launch {
    threads: NonZeroUsize::new(8),
    wait: false,
};

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Car {
    colour: String,
    weight: u32,
}

fn car(colour: &str, weight: u32) -> Car {
    Car {
        colour: colour.to_owned(),
        weight,
    }
}

fn t(n: u64) -> TokenId {
    TokenId::new(n)
}

/// The ids in a place, in order.
fn ids<T>(net: &Net, place: PlaceRef<T>) -> Vec<TokenId> {
    net.tokens(place.id()).map(|(id, _)| id).collect()
}

/// The colours in a place, in order.
fn colours(net: &Net, place: PlaceRef<Car>) -> Vec<String> {
    net.tokens(place.id())
        .map(|(_, value)| value.downcast_ref::<Car>().unwrap().colour.clone())
        .collect()
}

/// `Lane` holding red 1 and blue 2 (ids 0 and 1), `Quay` holding green 3
/// (id 2) and open to a `put`, both keyed by `colour` and `weight`, and
/// `Board`, which passes
/// the oldest car in `Lane` on to `Quay`. A test declares more before it
/// builds.
fn ferry(b: &mut NetBuilder) -> (PlaceRef<Car>, PlaceRef<Car>) {
    let lane = b.place::<Car>("Lane");
    let quay = b.place::<Car>("Quay");
    for place in [lane, quay] {
        b.key(place, "colour", |c: &Car| c.colour.clone());
        b.key(place, "weight", |c: &Car| c.weight);
    }
    b.seed(lane, [car("red", 1), car("blue", 2)]);
    b.seed(quay, [car("green", 3)]);
    b.port(quay);
    b.transition(
        "Board",
        (TakeArc::new(lane).named("car"),),
        (quay.named("quay").passing_on("car"),),
        |car: Lent<Car>| (car.pass_on(),),
    );
    (lane, quay)
}

/// Fires `Board` twice and puts white 4 on the quay: `Quay` then holds
/// green 3, red 1, blue 2 and white 4 under ids 2, 0, 1 and the next, 3 in
/// a net with no other seeds, out of the order they arrived in. Gives
/// white's id.
fn board_both(net: &mut Net, quay: PlaceRef<Car>) -> TokenId {
    let board = net.transition_named("Board").unwrap();
    net.fire_and_wait(board).unwrap();
    net.fire_and_wait(board).unwrap();
    let white = net.put(quay, car("white", 4));
    assert_eq!(ids(net, quay), [t(2), t(0), t(1), white]);
    white
}

// ----- back to its own place, where it stood ------------------------------------

/// How a transition function passes the token, or the tokens, it took from
/// `Yard` on.
#[derive(Debug, Clone, Copy)]
enum Form {
    Alone,
    Optional,
    BesideNew,
    Wiring,
    Placed,
    AllOfAList,
    PartOfAList,
}

/// A wiring of outputs that passes a token on.
#[derive(Outputs)]
struct Back {
    yard: PassOn<u32>,
}

/// `Yard` holding 1 to 5 under ids 0 to 4, keyed by whether a number is
/// even, `Other` holding 9 under id 5, and `Back`, which takes 2 (or, for a
/// list, 2 and 4) and passes it on to `to`, `Yard` or `Other`, in `form`.
/// Beside a new token, along one arc, it fails its firing.
fn yard(form: Form, to_yard: bool) -> (Net, PlaceRef<u32>, PlaceRef<u32>) {
    let mut b = NetBuilder::new();
    let yard = b.place::<u32>("Yard");
    let other = b.place::<u32>("Other");
    b.key(yard, "even", |n: &u32| n.is_multiple_of(2));
    b.seed(yard, 1..=5);
    b.seed(other, [9]);
    let to = if to_yard { yard } else { other };
    let two = || TakeArc::new(yard).filter(Filter::function("two", |n: &u32| *n == 2));
    let evens = || ResetArc::new(yard).filter(Filter::equal("even", true));
    let output = (to.named("to").passing_on("n"),);
    let evens_out = (to.named("to").passing_on("evens"),);
    match form {
        Form::Alone => b.transition("Back", (two().named("n"),), output, |n: Lent<u32>| {
            (n.pass_on(),)
        }),
        Form::Optional => b.transition(
            "Back",
            (two().named("n"),),
            (to.named("to").passing_on("n").at_least(0),),
            |n: Lent<u32>| (Some(n.pass_on()),),
        ),
        Form::BesideNew => b.transition("Back", (two().named("n"),), output, |n: Lent<u32>| {
            (vec![Out::from(10), n.pass_on().into()],)
        }),
        Form::Wiring => b.transition(
            "Back",
            (two().named("n"),),
            BackArcs {
                yard: OutputArc::new(to).passing_on("n"),
            },
            |n: Lent<u32>| Back { yard: n.pass_on() },
        ),
        Form::Placed => {
            let along = output.0.arc_ref();
            b.transition(
                "Back",
                (two().named("n"),),
                output,
                (|n: Lent<u32>| n.pass_on()).placement_function("back", move |n: PassOn<u32>| {
                    Placement::new().along(&along, n)
                }),
            )
        }
        Form::AllOfAList => b.transition(
            "Back",
            (evens().named("evens"),),
            evens_out,
            |evens: Vec<Lent<u32>>| (evens.pass_on(),),
        ),
        Form::PartOfAList => b.transition(
            "Back",
            (evens().named("evens"),),
            (to.named("to").passing_on("evens").at_least(0),),
            |evens: Vec<Lent<u32>>| {
                (evens
                    .into_iter()
                    .skip(1)
                    .map(Lent::pass_on)
                    .collect::<Vec<_>>(),)
            },
        ),
    };
    (b.build().unwrap(), yard, other)
}

/// A token passed on back to the place it was taken from keeps the
/// position it had, in every form a pass-on takes, and the key index finds
/// it there: it never left. Passed on to another place it is the newest
/// there.
#[test]
fn a_token_passed_on_to_its_own_place_keeps_its_position_in_every_form() {
    for form in [
        Form::Alone,
        Form::Optional,
        Form::Wiring,
        Form::Placed,
        Form::AllOfAList,
        Form::PartOfAList,
    ] {
        let (mut net, yard, _) = self::yard(form, true);
        net.step_one().unwrap().expect("Back");
        let (kept, values) = match form {
            Form::PartOfAList => (vec![t(0), t(2), t(3), t(4)], vec![1, 3, 4, 5]),
            _ => (vec![t(0), t(1), t(2), t(3), t(4)], vec![1, 2, 3, 4, 5]),
        };
        assert_eq!(ids(&net, yard), kept, "{form:?}: where each stood");
        assert_eq!(numbers(&net, yard), values, "{form:?}");
        // The oldest even by arrival is still the first an arc takes.
        let query = Query::new()
            .in_places([yard.id()])
            .with_filter(Filter::equal("even", true));
        let first_even = net.query_ids(&query).unwrap();
        let expected = if matches!(form, Form::PartOfAList) {
            t(3)
        } else {
            t(1)
        };
        assert_eq!(
            first_even.first(),
            Some(&(yard.id(), expected)),
            "{form:?}: indexed where it stands"
        );

        let (mut net, _, other) = self::yard(form, false);
        net.step_one().unwrap().expect("Back");
        let moved: Vec<u32> = numbers(&net, other);
        let expected: Vec<u32> = match form {
            Form::AllOfAList => vec![9, 2, 4],
            Form::PartOfAList => vec![9, 4],
            _ => vec![9, 2],
        };
        assert_eq!(moved, expected, "{form:?}: the newest elsewhere");
    }
}

/// A token passed on and a new token along one arc fail the firing: an
/// arc that passes on carries only tokens its input arc took, and the
/// token is back where it stood.
#[test]
fn a_token_passed_on_beside_a_new_one_along_one_arc_fails_its_firing() {
    for to_yard in [true, false] {
        let (mut net, yard, other) = self::yard(Form::BesideNew, to_yard);
        let Err(NetError::FiringFailed(failed)) = net.step_one() else {
            panic!("a new token along an arc that passes on")
        };
        assert_eq!(failed.kind, FailureKind::Unplaced);
        assert_eq!(
            failed.error.downcast_ref::<OutputRefused>().map(|r| &r.why),
            Some(&OutputFault::New {
                passes_on: "n".to_owned()
            })
        );
        assert_eq!(ids(&net, yard), [t(0), t(1), t(2), t(3), t(4)]);
        assert_eq!(numbers(&net, yard), [1, 2, 3, 4, 5]);
        assert_eq!(numbers(&net, other), [9]);
    }
}

/// The numbers in a place, in order.
fn numbers(net: &Net, place: PlaceRef<u32>) -> Vec<u32> {
    net.tokens(place.id())
        .map(|(_, value)| *value.downcast_ref::<u32>().unwrap())
        .collect()
}

// ----- the id kept, the newest in its place ---------------------------------------

/// A token passed on lands with the id it had, behind the token already
/// there, and the firing names it among what it took and what it
/// produced under that one id.
#[test]
fn a_token_passed_on_keeps_its_id_and_arrives_as_the_newest() {
    let mut b = NetBuilder::new();
    let (lane, quay) = ferry(&mut b);
    let mut net = b.build().unwrap();
    net.record_events(true);
    let board = net.transition_named("Board").unwrap();
    net.drain_events().for_each(drop);

    net.fire_and_wait(board).unwrap();

    assert_eq!(ids(&net, lane), [t(1)]);
    assert_eq!(
        ids(&net, quay),
        [t(2), t(0)],
        "red, the newest, under its id"
    );
    assert_eq!(colours(&net, quay), ["green", "red"]);
    let events: Vec<Event> = timeless(net.drain_events());
    let firing = FiringId::new(1);
    let fired = [
        Event::Launched {
            firing,
            transition: board,
            launched_at: UNTIMED,
            tokens: Some(vec![InputToken {
                arc: 0,
                place: lane.id(),
                id: t(0),
                does: Does::Take,
            }]),
            launch_value: petritype::control::Value::None,
            due_at: None,
            deadline_at: None,
            room_reserved: Vec::new(),
            left_behind: Vec::new(),
            times: None,
            amounts: vec![],
        },
        Event::Landed {
            firing,
            transition: board,
            produced: vec![PlacedToken {
                arc: 0,
                place: quay.id(),
                id: t(0),
            }],
            note: None,
            amounts: vec![],
        },
    ];
    assert!(events.windows(2).any(|pair| pair == fired), "{events:?}");
}

/// A list passed on, with a new token along an arc of its own: each
/// passed on keeps its id and they arrive in the order of the result,
/// behind what the place held, and the new one takes a new id.
/// `PassOnAll` passes on a whole list at once.
#[test]
fn a_list_passed_on_keeps_its_ids_and_a_new_token_takes_a_new_one() {
    let mut b = NetBuilder::new();
    let (_, quay) = ferry(&mut b);
    let shore = b.place::<Car>("Shore");
    let spare = b.place::<Car>("Spare");
    let hold = b.place::<Car>("Hold");
    b.seed(shore, [car("grey", 7)]);
    b.transition(
        "Unload",
        (ResetArc::new(quay).at_least(1).named("cars"),),
        (
            shore.named("shore").passing_on("cars"),
            spare.named("spare"),
        ),
        |cars: Vec<Lent<Car>>| (cars.pass_on(), self::car("new", 9)),
    );
    b.transition(
        "Stow",
        (ResetArc::new(shore).at_least(1).named("cars"),),
        (hold.named("hold").passing_on("cars"),),
        |cars: Vec<Lent<Car>>| (cars.pass_on(),),
    );
    let mut net = b.build().unwrap();
    let white = board_both(&mut net, quay);
    let grey = ids(&net, shore)[0];

    net.fire_and_wait(net.transition_named("Unload").unwrap())
        .unwrap();
    let shore_ids = ids(&net, shore);
    assert_eq!(
        colours(&net, shore),
        ["grey", "green", "red", "blue", "white"]
    );
    assert_eq!(
        shore_ids,
        [grey, t(2), t(0), t(1), white],
        "each passed on under its id"
    );
    assert_eq!(colours(&net, spare), ["new"]);
    let new = ids(&net, spare)[0];
    assert!(![grey, t(0), t(1), t(2), white].contains(&new), "a new id");

    net.fire_and_wait(net.transition_named("Stow").unwrap())
        .unwrap();
    assert_eq!(ids(&net, hold), shore_ids, "the whole list, ids and order");
}

/// Through a subnet place's port a token takes an id of the net it enters,
/// in and out, since ids are per net; between two ports of one subnet it
/// stays in its net and keeps its id.
#[test]
fn through_a_port_a_token_takes_an_id_of_the_net_it_enters() {
    let mut inner = NetBuilder::new();
    let dock = inner.place::<Car>("Dock");
    let berth = inner.place::<Car>("Berth");
    inner.port(dock);
    inner.port(berth);
    inner.seed(berth, [car("grey", 7)]);
    let inner = inner.build().unwrap();

    let mut b = NetBuilder::new();
    let pier = b.place::<Car>("Pier");
    b.seed(pier, [car("red", 1)]);
    let harbour = b.subnet_place("Harbour", inner);
    let dock = b.port_of::<Car>(harbour, "Dock");
    let berth = b.port_of::<Car>(harbour, "Berth");
    let pass = |car: Lent<Car>| (car.pass_on(),);
    b.transition(
        "Enter",
        (TakeArc::new(pier).named("car"),),
        (dock.named("dock").passing_on("car"),),
        pass,
    );
    b.transition(
        "Shift",
        (TakeArc::new(dock).named("car"),),
        (berth.named("berth").passing_on("car"),),
        pass,
    );
    b.transition(
        "Leave",
        (TakeArc::new(berth).named("car"),),
        (pier.named("pier").passing_on("car"),),
        pass,
    );
    let mut net = b.build().unwrap();
    let fire = |net: &mut Net, name: &str| {
        net.fire_and_wait(net.transition_named(name).unwrap())
            .unwrap()
    };
    let [red] = ids(&net, pier)[..] else {
        panic!("one car on the pier")
    };
    let [grey] = ids(&net, berth)[..] else {
        panic!("one car at the berth")
    };

    fire(&mut net, "Enter");
    let [entered] = ids(&net, dock)[..] else {
        panic!("one car in the dock")
    };
    assert_eq!(
        entered,
        TokenId::new(grey.get() + 1),
        "the subnet's next id"
    );

    fire(&mut net, "Shift");
    assert_eq!(ids(&net, berth), [grey, entered], "its id kept, the newest");

    fire(&mut net, "Leave");
    assert_eq!(colours(&net, pier), ["grey"]);
    assert_eq!(
        ids(&net, pier),
        [TokenId::new(red.get() + 1)],
        "the outer net's next id"
    );
}

// ----- a failed firing leaves each token where it stood --------------------------------

/// With ids out of order, a failed firing puts what it took back where it
/// stood, not where its id would put it: a firing that fails at once, and
/// two in flight that fail in the opposite order to their launches with a
/// token put in meanwhile. Each transition function waits at a gate of its
/// own, so that the test chooses the order.
#[test]
fn a_failed_firing_leaves_a_token_where_it_stood_whatever_its_id() {
    let mut b = NetBuilder::new();
    let (_, quay) = ferry(&mut b);
    let (inspecting, inspecting_again, weighing) = (Gate::new(), Gate::new(), Gate::new());
    for (name, colour, gate) in [
        (
            "Inspect",
            "red",
            InTurn::new(&[inspecting.clone(), inspecting_again.clone()]),
        ),
        (
            "Weigh",
            "blue",
            InTurn::new(std::slice::from_ref(&weighing)),
        ),
    ] {
        b.transition(
            name,
            (TakeArc::new(quay)
                .filter(Filter::equal("colour", colour))
                .named("car"),),
            (),
            move |_: Lent<Car>| -> Result<(), std::fmt::Error> {
                gate.pass();
                Err(std::fmt::Error)
            },
        );
    }
    let mut net = b.build().unwrap();
    board_both(&mut net, quay);
    let (inspect, weigh) = (
        net.transition_named("Inspect").unwrap(),
        net.transition_named("Weigh").unwrap(),
    );

    inspecting.open();
    net.fire_and_wait(inspect).unwrap_err();
    assert_eq!(ids(&net, quay), [t(2), t(0), t(1), t(3)]);

    let one = net.fire_with(inspect, ROOM).unwrap().expect("named");
    let two = net.fire_with(weigh, ROOM).unwrap().expect("named");
    assert_eq!(ids(&net, quay), [t(2), t(3)]);
    let late = net.put(quay, car("black", 5));
    weighing.open();
    let outcomes = net.wait(&[two]).unwrap();
    assert!(outcomes[0].failure().is_some(), "{outcomes:?}");
    assert_eq!(ids(&net, quay), [t(2), t(1), t(3), late]);
    inspecting_again.open();
    let outcomes = net.wait(&[one]).unwrap();
    assert!(outcomes[0].failure().is_some(), "{outcomes:?}");
    assert_eq!(ids(&net, quay), [t(2), t(0), t(1), t(3), late]);
    assert_eq!(
        colours(&net, quay),
        ["green", "red", "blue", "white", "black"]
    );
}

// ----- what reads a place in order -----------------------------------------------------

/// Queries by key, from the index or by reading the place, and the values a
/// key holds, come in place order with ids out of order.
#[test]
fn queries_and_distinct_values_keep_place_order() {
    let mut b = NetBuilder::new();
    let (_, quay) = ferry(&mut b);
    let mut net = b.build().unwrap();
    board_both(&mut net, quay);
    let found = |filter: Filter| -> Vec<TokenId> {
        net.query(&Query::from(filter))
            .unwrap()
            .iter()
            .map(|found| found.token)
            .collect()
    };

    assert_eq!(
        found(Filter::one_of("colour", ["red", "green"])),
        [t(2), t(0)],
        "equalities, from the index"
    );
    assert_eq!(
        found(Filter::greater_than("weight", 1_u32)),
        [t(2), t(1), t(3)],
        "an order alone, by reading the place"
    );
    assert_eq!(
        found(Filter::all_of([
            Filter::one_of("colour", ["red", "green", "white"]),
            Filter::less_than("weight", 4_u32),
        ])),
        [t(2), t(0)],
        "an order among the index's candidates"
    );
    assert_eq!(
        net.distinct_values("colour", Some(&[quay.id()])),
        ["green", "red", "blue", "white"].map(petritype::KeyValue::from)
    );
}

/// An arc with a filter takes the oldest token it accepts, by arrival, from
/// the index's candidates, and `same_key` pairs by the index in the same
/// order.
#[test]
fn the_key_index_takes_the_oldest_by_arrival() {
    let mut b = NetBuilder::new();
    let lane = b.place::<Car>("Lane");
    let quay = b.place::<Car>("Quay");
    let tags = b.place::<String>("Tags");
    for place in [lane, quay] {
        b.key(place, "colour", |c: &Car| c.colour.clone());
    }
    b.key(tags, "colour", |tag: &String| tag.clone());
    b.seed(lane, [car("red", 1)]);
    b.seed(quay, [car("red", 3), car("red", 5)]);
    b.seed(tags, ["red".to_owned()]);
    let out = b.place::<Car>("Out");
    b.transition(
        "Board",
        (TakeArc::new(lane).named("car"),),
        (quay.named("quay").passing_on("car"),),
        |car: Lent<Car>| (car.pass_on(),),
    );
    b.transition(
        "Pick",
        (TakeArc::new(quay)
            .filter(Filter::equal("colour", "red"))
            .named("car"),),
        (out.named("out").passing_on("car"),),
        |car: Lent<Car>| (car.pass_on(),),
    );
    b.transition(
        "Match",
        (
            TakeArc::new(tags).named("tag"),
            TakeArc::new(quay).named("car"),
        ),
        (out.named("out").passing_on("car"),),
        |_: Lent<String>, car: Lent<Car>| (car.pass_on(),),
    )
    .guard(Guard::same_key(("tag", "colour"), ("car", "colour")));
    let mut net = b.build().unwrap();
    let fire = |net: &mut Net, name: &str| {
        net.fire_and_wait(net.transition_named(name).unwrap())
            .unwrap()
    };
    fire(&mut net, "Board");
    assert_eq!(ids(&net, quay), [t(1), t(2), t(0)]);

    fire(&mut net, "Pick");
    assert_eq!(ids(&net, out), [t(1)], "red 3, the oldest red");
    fire(&mut net, "Match");
    assert_eq!(ids(&net, out), [t(1), t(2)], "red 5, paired before red 1");
    assert_eq!(ids(&net, quay), [t(0)]);
}

/// A save writes every place in order of arrival, a token a firing in
/// flight took where it stood among them, and a load gives them back in
/// that order.
#[cfg(feature = "serde")]
#[test]
fn a_save_and_a_load_keep_place_order() {
    let declare = || {
        let mut b = NetBuilder::new();
        let (lane, quay) = ferry(&mut b);
        b.serializable(lane);
        b.serializable(quay);
        b.transition(
            "Inspect",
            (TakeArc::new(quay)
                .filter(Filter::equal("colour", "red"))
                .named("car"),),
            (),
            |_: Lent<Car>| -> Result<(), std::fmt::Error> { Err(std::fmt::Error) },
        );
        (b.build().unwrap(), quay)
    };
    let (mut net, quay) = declare();
    board_both(&mut net, quay);
    // A save lands nothing: the firing is in flight until the wait.
    let firing = net
        .fire(net.transition_named("Inspect").unwrap())
        .unwrap()
        .expect("named");

    let marking = net.export_marking().unwrap();
    let saved: Vec<&str> = marking
        .get("Quay")
        .unwrap()
        .iter()
        .map(|car| car["colour"].as_str().unwrap())
        .collect();
    assert_eq!(saved, ["green", "red", "blue", "white"]);
    let outcomes = net.wait(&[firing]).unwrap();
    assert!(outcomes[0].failure().is_some(), "{outcomes:?}");

    let (mut loaded, quay) = declare();
    loaded.import_marking(&marking).unwrap();
    assert_eq!(colours(&loaded, quay), ["green", "red", "blue", "white"]);
}

// ----- a loan compares as its token does -----------------------------------------------

/// A loan compares with a token of its type and with another loan, either
/// side, and a loan of a `String` with a `&str`, without `*`.
#[test]
fn a_loan_compares_as_its_token_does() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut b = NetBuilder::new();
    let names = b.place::<String>("Names");
    let numbers = b.place::<u32>("Numbers");
    b.seed(names, ["red".to_owned(), "red".to_owned()]);
    b.seed(numbers, [3_u32, 5]);
    let said = Arc::clone(&seen);
    b.transition(
        "Compare",
        (
            TakeArc::new(names).list_of(2).named("names"),
            TakeArc::new(numbers).list_of(2).named("numbers"),
        ),
        (),
        move |names: Vec<Lent<String>>, numbers: Vec<Lent<u32>>| {
            let (colour, other) = (&names[0], &names[1]);
            let (small, large) = (&numbers[0], &numbers[1]);
            let red = String::from("red");
            said.lock().unwrap().extend([
                *colour == "red",
                *colour != "blue",
                *colour == red,
                "red" == *colour,
                red == *colour,
                *colour == *"red",
                colour == other,
                *colour >= "red",
                *small == 3,
                3 == *small,
                small < large,
                *large > 4,
                4 < *large,
                *small != *large,
            ]);
        },
    );
    let mut net = b.build().unwrap();
    net.step_one().unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 14);
    assert!(seen.iter().all(|&held| held), "{seen:?}");
}
