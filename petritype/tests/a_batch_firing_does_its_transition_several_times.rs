//! A transition may fire in batches: one firing does it `times` times, as
//! many as its tokens, filters, guard, tokens in use and places' limits
//! allow, each time searched with what the times before it take set aside
//! and their room reserved, from its least up to its most. It is one
//! firing: one id, one call of its function, one landing or failure. An arc
//! that takes hands a list of `times` times its weight, the first time's
//! tokens first; a read arc reads once; an inhibitor arc is judged once; an
//! output arc's numbers are for one time. `times` is fixed at the firing's
//! first moment and told there, in the firings listed and to a function
//! that asks for its firing.
//!
//! One test per example of the rules being built, by row: `H2`, `O2`,
//! `Water` (capacity 10) and `Enzyme`; `React` takes `h` 2 from `H2` (a
//! list of 2) and `o` 1 from `O2` (a list of 1), puts `w` 2 into `Water`,
//! and declares `batch`. Rows 21 and 22, the drawing and the wire, are
//! tested by `petritype-dot` and `petritype-runner`.

use crate::support;

use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::{
    AskFiring, Batch, BuildError, Clock, Event, Filter, FiringInfo, Guard, GuardRefusal,
    InhibitorArc, Launch, Lent, Net, NetBuilder, NetError, NotEnabledReason, Outcome, OutputFault,
    PassOn, PlaceId, PlaceRef, Reach, ReadArc, ResetArc, SurveyArc, TakeArc, Timing, TokenId,
    TransitionId,
};

use support::gate::Gate;

/// The places of the net, each a port so that a test may put tokens in.
struct Places {
    h2: PlaceRef<u32>,
    o2: PlaceRef<u32>,
    water: PlaceRef<u32>,
    enzyme: PlaceRef<String>,
}

/// `H2` holding `h2` tokens, numbered from 0, `O2` holding `o2`, numbered
/// from 100, `Water` of capacity 10 holding `water`, and `Enzyme` holding
/// `"enzyme"`.
fn lab_places(b: &mut NetBuilder, h2: u32, o2: u32, water: u32) -> Places {
    let places = Places {
        h2: b.place::<u32>("H2"),
        o2: b.place::<u32>("O2"),
        water: b.place::<u32>("Water"),
        enzyme: b.place::<String>("Enzyme"),
    };
    b.port(places.h2);
    b.port(places.o2);
    b.port(places.water);
    b.port(places.enzyme);
    b.capacity(places.water, 10);
    b.seed(places.h2, 0..h2);
    b.seed(places.o2, (0..o2).map(|n| 100 + n));
    b.seed(places.water, (0..water).map(|n| 1000 + n));
    b.seed(places.enzyme, ["enzyme".to_owned()]);
    places
}

/// What the function of `React` was handed, call by call: the values of
/// `h` and of `o`.
type Calls = Arc<Mutex<Vec<(Vec<u32>, Vec<u32>)>>>;

/// The net of the examples, its places as `lab_places` makes them and `React`
/// declared by `declare` beyond `batch`, its function giving `w` 2 water a
/// time and keeping what it was handed in `calls`.
fn lab(
    (h2, o2, water): (u32, u32, u32),
    declare: impl FnOnce(&mut petritype::TransitionBuilder<'_>),
) -> (Net, Places, TransitionId, Calls) {
    let mut b = NetBuilder::new();
    let places = lab_places(&mut b, h2, o2, water);
    let calls: Calls = Arc::default();
    let kept = Arc::clone(&calls);
    let mut react = b.transition(
        "React",
        (
            TakeArc::new(places.h2).list_of(2).named("h"),
            TakeArc::new(places.o2).list_of(1).named("o"),
        ),
        (places.water.named("w").count(2),),
        move |h: Vec<Lent<u32>>, o: Vec<Lent<u32>>| {
            kept.lock().unwrap().push((
                h.iter().map(|h| **h).collect(),
                o.iter().map(|o| **o).collect(),
            ));
            (vec![0u32; 2 * o.len()],)
        },
    );
    react.batch();
    declare(&mut react);
    let react = react.id();
    let mut net = b.build().expect("the lab builds");
    net.record_events(true);
    (net, places, react, calls)
}

/// `React` of the examples in a net built by `b`, declaring nothing beyond
/// its arcs: its function gives `w` 2 water a time.
fn react_in<'b>(b: &'b mut NetBuilder, places: &Places) -> petritype::TransitionBuilder<'b> {
    b.transition(
        "React",
        (
            TakeArc::new(places.h2).list_of(2).named("h"),
            TakeArc::new(places.o2).list_of(1).named("o"),
        ),
        (places.water.named("w").count(2),),
        |_: Vec<Lent<u32>>, o: Vec<Lent<u32>>| (vec![0u32; 2 * o.len()],),
    )
}

/// The `times` each firing told at its first moment, in order.
fn times_told(net: &mut Net) -> Vec<Option<u64>> {
    net.drain_events()
        .filter_map(|event| match event {
            Event::Launched {
                tokens: Some(_),
                times,
                ..
            }
            | Event::Reserved { times, .. } => Some(times),
            _ => None,
        })
        .collect()
}

/// The values a place holds, oldest first.
fn values<T: Clone + 'static>(net: &Net, place: PlaceRef<T>) -> Vec<T> {
    net.tokens(place.id())
        .map(|(_, value)| value.downcast_ref::<T>().expect("its type").clone())
        .collect()
}

/// The ids a place holds, oldest first.
fn ids(net: &Net, place: PlaceId) -> Vec<TokenId> {
    net.tokens(place).map(|(id, _)| id).collect()
}

/// Why `transition` was refused, for a refusal of a transition not
/// enabled.
fn not_enabled(net: &mut Net, transition: TransitionId) -> NotEnabledReason {
    match net.fire(transition) {
        Err(NetError::NotEnabled { reason, .. }) => *reason,
        other => panic!("refused as not enabled, not {other:?}"),
    }
}

/// Row 1. With `H2` 100, `O2` 3 and `Water` holding 6, the room for 4 more
/// lets 2 times fit: the firing takes 4 and 2 and puts 4, `H2` 96, `O2` 1,
/// `Water` 10, and the function is called once.
#[test]
fn a_batch_firing_takes_and_puts_what_its_times_would() {
    let (mut net, places, react, calls) = lab((100, 3, 6), |_| {});
    let firing = net
        .fire_with(react, Launch::WAIT)
        .unwrap()
        .expect("React is enabled");
    assert!(matches!(firing.outcome(), Some(Outcome::Landed { .. })));
    assert_eq!(times_told(&mut net), [Some(2)]);
    assert_eq!(*calls.lock().unwrap(), [(vec![0, 1, 2, 3], vec![100, 101])]);
    assert_eq!(net.count(places.h2.id()), 96);
    assert_eq!(net.count(places.o2.id()), 1);
    assert_eq!(net.count(places.water.id()), 10);
}

/// Row 2. With `Water` holding 9, the room for 1 fits not one time: React
/// is not enabled, and the refusal names `Water` and its room.
#[test]
fn a_batch_transition_no_time_of_which_fits_is_not_enabled() {
    let (mut net, _, react, _) = lab((100, 3, 9), |_| {});
    assert!(!net.transition_status(react).unwrap().enabled);
    let reason = not_enabled(&mut net, react);
    assert!(
        matches!(
            &reason,
            NotEnabledReason::NoRoom { name, room: 1, needs: 2, .. } if name == "Water"
        ),
        "{reason:?}"
    );
    assert_eq!(
        reason.to_string(),
        "no room in place \"Water\": it has room for 1 and the firing needs 2"
    );
}

/// Row 3. `H2` keeping a minimum of 98 lets one time take 2 of its 100:
/// `times` 1.
#[test]
fn a_place_s_minimum_holds_the_count() {
    let mut b = NetBuilder::new();
    let places = lab_places(&mut b, 100, 3, 6);
    b.minimum(places.h2, 98);
    let react = b
        .transition(
            "React",
            (
                TakeArc::new(places.h2).list_of(2).named("h"),
                TakeArc::new(places.o2).list_of(1).named("o"),
            ),
            (places.water.named("w").count(2),),
            |_: Vec<Lent<u32>>, o: Vec<Lent<u32>>| (vec![0u32; 2 * o.len()],),
        )
        .batch()
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    net.fire_with(react, Launch::WAIT).unwrap();
    assert_eq!(times_told(&mut net), [Some(1)]);
    assert_eq!(net.count(places.h2.id()), 98);
}

/// Row 4. A most of 1 holds the count to 1 time, and React, still
/// enabled after, fires again.
#[test]
fn a_most_holds_the_count_and_the_transition_fires_again() {
    let (mut net, places, react, calls) = lab((100, 3, 6), |react| {
        react.batch_at_most(1);
    });
    net.fire_with(react, Launch::WAIT).unwrap();
    assert!(
        net.transition_status(react).unwrap().enabled,
        "room for 2 more and 2 O2 left"
    );
    net.fire_with(react, Launch::WAIT).unwrap();
    assert_eq!(times_told(&mut net), [Some(1), Some(1)]);
    assert_eq!(calls.lock().unwrap().len(), 2);
    assert_eq!(net.count(places.water.id()), 10);
}

/// Row 5. A least of 3 where the room in `Water` fits 2 times: not enabled.
/// With `Water` empty, the 3 `O2` give `times` 3.
#[test]
fn a_least_that_does_not_fit_leaves_the_transition_not_enabled() {
    let (mut net, _, react, calls) = lab((100, 3, 6), |react| {
        react.batch_at_least(3);
    });
    let status = net.transition_status(react).unwrap();
    assert!(!status.enabled);
    assert_eq!(status.enabling_degree, 0);
    // A limit stopped the count below the least: the refusal names it, for
    // the whole firing of the least.
    let reason = not_enabled(&mut net, react);
    assert!(
        matches!(
            &reason,
            NotEnabledReason::NoRoom { name, room: 4, needs: 6, .. } if name == "Water"
        ),
        "{reason:?}"
    );
    assert!(calls.lock().unwrap().is_empty());

    let (mut net, places, react, _) = lab((100, 3, 0), |react| {
        react.batch_at_least(3);
    });
    net.fire_with(react, Launch::WAIT).unwrap();
    assert_eq!(times_told(&mut net), [Some(3)]);
    assert_eq!(net.count(places.water.id()), 6);
}

/// Row 5, the refusal where tokens alone stop the count below the least:
/// no binding, as for any transition a shortage of tokens holds back.
#[test]
fn a_shortage_of_tokens_below_the_least_is_no_binding() {
    let (mut net, _, react, _) = lab((100, 2, 0), |react| {
        react.batch_at_least(3);
    });
    assert_eq!(not_enabled(&mut net, react), NotEnabledReason::NoBinding);
    // One time's tokens, below the least of 2, where the room in `Water`
    // fits not even that one: no binding still, and no limit is told.
    let (mut net, _, react, _) = lab((100, 1, 9), |react| {
        react.batch_at_least(2);
    });
    assert_eq!(net.why_held_back(react), Some(NotEnabledReason::NoBinding));
    assert_eq!(not_enabled(&mut net, react), NotEnabledReason::NoBinding);
}

/// Row 5, the numbers where a limit stops the count below the least: both
/// are for the whole firing at its least, what the place had and one
/// time's need times the least. With room for 2 times in `Water` and a
/// least of 5, it has room for 4 and the firing needs 10, the arc `w`
/// named; with `H2` keeping 95 of its 100 and a least of 3, the firing
/// would take 6. Nothing is taken.
#[test]
fn the_refusal_below_the_least_tells_the_whole_firing_at_its_least() {
    let (mut net, places, react, _) = lab((100, 5, 6), |react| {
        react.batch_at_least(5);
    });
    let reason = not_enabled(&mut net, react);
    assert!(
        matches!(
            &reason,
            NotEnabledReason::NoRoom { arc, name, room: 4, needs: 10, .. }
                if arc == "w" && name == "Water"
        ),
        "{reason:?}"
    );
    assert_eq!(
        reason.to_string(),
        "no room in place \"Water\": it has room for 4 and the firing needs 10"
    );
    assert_eq!(net.why_held_back(react), Some(reason));
    assert_eq!(
        [places.h2, places.o2, places.water].map(|place| net.count(place.id())),
        [100, 5, 6],
        "nothing taken"
    );

    let mut b = NetBuilder::new();
    let places = lab_places(&mut b, 100, 3, 0);
    b.minimum(places.h2, 95);
    let react = react_in(&mut b, &places).batch_at_least(3).id();
    let mut net = b.build().unwrap();
    let reason = not_enabled(&mut net, react);
    assert!(
        matches!(
            &reason,
            NotEnabledReason::KeepsMinimum { arc, name, minimum: 95, present: 100, taking: 6, .. }
                if arc == "h" && name == "H2"
        ),
        "{reason:?}"
    );
    assert_eq!(
        reason.to_string(),
        "place \"H2\" keeps 95: 100 are present and the firing would take 6"
    );
    assert_eq!(net.count(places.h2.id()), 100, "nothing taken");
}

/// Where its least fits only by counting a token in use, the transition is
/// enabled with an enabling degree of 0, waiting for a free token
/// (`enabling.md` 8): a fire is refused as for a token being read, not as
/// for no binding. Once the token is free its degree is 1.
#[test]
fn where_its_least_fits_only_counting_tokens_in_use_it_waits_for_a_free_token() {
    let gate = Gate::new();
    let mut b = NetBuilder::new();
    let places = lab_places(&mut b, 100, 3, 0);
    let samples = b.place::<u32>("Samples");
    let held = gate.clone();
    let inspect = b
        .transition(
            "Inspect",
            (ReadArc::new(places.o2).named("o"),),
            (samples.named("sample"),),
            move |o: &u32| {
                held.pass();
                (*o,)
            },
        )
        .id();
    let react = react_in(&mut b, &places).batch_at_least(3).id();
    let mut net = b.build().unwrap();
    let reading = net
        .fire_with(
            inspect,
            Launch {
                threads: None,
                wait: false,
            },
        )
        .unwrap()
        .expect("Inspect is enabled");
    let status = net.transition_status(react).unwrap();
    assert!(status.enabled);
    assert!(status.waiting_for_free_token);
    assert_eq!(status.enabling_degree, 0);
    assert_eq!(net.why_held_back(react), None);
    match net.fire(react) {
        Err(NetError::TokensBeingRead { .. }) => {}
        other => panic!("refused for a token being read, not {other:?}"),
    }
    gate.open();
    net.wait(&[reading]).unwrap();
    let status = net.transition_status(react).unwrap();
    assert!(!status.waiting_for_free_token);
    assert_eq!(status.enabling_degree, 1);
}

/// Row 6. A least of 3 and a delay of 10 s: with 2 `O2` React is not
/// enabled and is due at no instant; the delay starts when the third `O2`
/// arrives, 5 s on.
#[test]
fn a_delay_starts_when_the_least_first_fits() {
    let nine = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine));
    let places = lab_places(&mut b, 100, 2, 0);
    let react = b
        .transition(
            "React",
            (
                TakeArc::new(places.h2).list_of(2).named("h"),
                TakeArc::new(places.o2).list_of(1).named("o"),
            ),
            (places.water.named("w").count(2),),
            |_: Vec<Lent<u32>>, o: Vec<Lent<u32>>| (vec![0u32; 2 * o.len()],),
        )
        .batch_at_least(3)
        .timing(Timing::after(Duration::from_secs(10)))
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(
        net.transition_status(react).unwrap().due,
        None,
        "2 times fit, below the least"
    );
    net.advance_by(Duration::from_secs(5)).unwrap();
    assert_eq!(net.transition_status(react).unwrap().due, None);
    net.put(places.o2, 102);
    assert_eq!(
        net.transition_status(react).unwrap().due,
        Some(nine + Duration::from_secs(15))
    );
}

/// The tokens a transition function was handed, by their values.
type Pairs = Arc<Mutex<Vec<(Vec<String>, Vec<String>)>>>;

/// The parcels a transition function was handed and the van it read, by
/// their values.
type Loaded = (Vec<String>, String);

/// What one try was handed: the values of `h` and of `o`, and its `times`.
type Try = (Vec<u32>, Vec<u32>, Option<u64>);

/// Places keyed by `zone`, the part of a value before its `-`.
fn zoned(b: &mut NetBuilder, name: &str, values: &[&str]) -> PlaceRef<String> {
    let place = b.place::<String>(name);
    b.key(place, "zone", |value: &String| {
        value.split('-').next().unwrap_or_default().to_owned()
    });
    b.seed(place, values.iter().map(|value| (*value).to_owned()));
    place
}

/// Row 7. Parcels north, north, south and labels south, north, paired by
/// a "same key" on two arcs of a list of 1: 2 times, the parcels handed
/// (north, south) and the labels (north, south), in the order of the times.
#[test]
fn the_lists_come_in_the_order_of_the_times() {
    let mut b = NetBuilder::new();
    let parcels = zoned(&mut b, "Parcels", &["north-1", "north-2", "south-1"]);
    let labels = zoned(&mut b, "Labels", &["south-L", "north-L"]);
    let labelled = b.place::<String>("Labelled");
    let seen: Pairs = Arc::default();
    let kept = Arc::clone(&seen);
    let label = b
        .transition(
            "Label",
            (
                TakeArc::new(parcels).list_of(1).named("parcel"),
                TakeArc::new(labels).list_of(1).named("label"),
            ),
            (labelled.named("labelled"),),
            move |parcels: Vec<Lent<String>>, labels: Vec<Lent<String>>| {
                let values = |list: &[Lent<String>]| list.iter().map(|v| (**v).clone()).collect();
                kept.lock()
                    .unwrap()
                    .push((values(&parcels), values(&labels)));
                let out: Vec<String> = parcels
                    .iter()
                    .zip(&labels)
                    .map(|(p, l)| format!("{} {}", **p, **l))
                    .collect();
                (out,)
            },
        )
        .guard(Guard::same_key(("parcel", "zone"), ("label", "zone")))
        .batch()
        .id();
    let mut net = b.build().unwrap();
    net.fire_with(label, Launch::WAIT).unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [(
            vec!["north-1".to_owned(), "south-1".to_owned()],
            vec!["north-L".to_owned(), "south-L".to_owned()]
        )]
    );
    assert_eq!(values(&net, parcels), ["north-2"]);
}

/// Row 8. A guard that refuses a pairing lowers `times`, and so does a
/// filter: of `O2` 100, 0 and 0 only the first passes, so 1 time where 2
/// would fit.
#[test]
fn a_guard_or_a_filter_that_refuses_lowers_times() {
    for with_guard in [true, false] {
        let mut b = NetBuilder::new();
        let places = lab_places(&mut b, 100, 0, 6);
        b.seed(places.o2, [100, 0, 0]);
        let o = TakeArc::new(places.o2);
        let o = if with_guard {
            o
        } else {
            o.filter(Filter::function("fresh", |o: &u32| *o != 0))
        };
        let mut react = b.transition(
            "React",
            (
                TakeArc::new(places.h2).list_of(2).named("h"),
                o.list_of(1).named("o"),
            ),
            (places.water.named("w").count(2),),
            |_: Vec<Lent<u32>>, o: Vec<Lent<u32>>| (vec![0u32; 2 * o.len()],),
        );
        react.batch();
        if with_guard {
            react.guard(Guard::function("fresh", ("o",), |o: &[&u32]| *o[0] != 0));
        }
        let react = react.id();
        let mut net = b.build().unwrap();
        net.record_events(true);
        net.fire_with(react, Launch::WAIT).unwrap();
        assert_eq!(times_told(&mut net), [Some(1)], "guard: {with_guard}");
        assert_eq!(values(&net, places.o2), [0, 0]);
    }
}

/// Row 9. A read arc of 1 on `Enzyme` hands the function one enzyme for 2
/// times; the enzyme is held, shared, until the firing ends: read once,
/// still read by another firing meanwhile, and waited for by one that
/// would take it. The firing reserves the room of its 2 times.
#[test]
fn a_read_arc_reads_once_for_the_whole_firing() {
    let mut b = NetBuilder::new();
    let places = lab_places(&mut b, 100, 3, 6);
    let handed: Arc<Mutex<Vec<String>>> = Arc::default();
    let kept = Arc::clone(&handed);
    let react = b
        .transition(
            "React",
            (
                TakeArc::new(places.h2).list_of(2).named("h"),
                TakeArc::new(places.o2).list_of(1).named("o"),
                ReadArc::new(places.enzyme).named("enzyme"),
            ),
            (places.water.named("w").count(2),),
            move |_: Vec<Lent<u32>>, o: Vec<Lent<u32>>, enzyme: &String| {
                kept.lock().unwrap().push(enzyme.clone());
                (vec![0u32; 2 * o.len()],)
            },
        )
        .batch()
        .waits_for_launch()
        .id();
    let inspected = b.place::<u32>("Inspected");
    let inspect = b
        .transition(
            "Inspect",
            (ReadArc::new(places.enzyme).named("enzyme"),),
            (inspected.named("seen"),),
            |_: &String| (1u32,),
        )
        .id();
    let spoilt = b.place::<String>("Spoilt");
    let spoil = b
        .transition(
            "Spoil",
            (TakeArc::new(places.enzyme).named("enzyme"),),
            (spoilt.named("spoilt").passing_on("enzyme"),),
            |enzyme: Lent<String>| (enzyme.pass_on(),),
        )
        .id();
    let mut net = b.build().unwrap();
    net.fire(react).unwrap().expect("reserved");
    let reserved = net.firings_reserved();
    assert_eq!(reserved[0].times, Some(2));
    assert_eq!(
        reserved[0]
            .room_reserved
            .iter()
            .map(|room| (room.place, room.room))
            .collect::<Vec<_>>(),
        [(places.water.id(), 4)],
        "the room of 2 times"
    );
    assert_eq!(net.holding(places.water.id()).coming, 4);
    let status = net.transition_status(spoil).unwrap();
    // Held: a transition that would take it waits for a free token.
    assert!(status.waiting_for_free_token);
    assert_eq!(status.enabling_degree, 0);
    let read: Vec<_> = reserved[0]
        .tokens
        .iter()
        .filter(|token| token.place == places.enzyme.id())
        .collect();
    assert_eq!(read.len(), 1, "the enzyme is read once");
    let enzyme = read[0].id;
    assert_eq!(net.token_held_by(places.enzyme.id(), enzyme).len(), 1);
    // Shared: another firing reads it meanwhile.
    net.fire_with(inspect, Launch::WAIT).unwrap();
    assert_eq!(net.count(inspected.id()), 1);
    let firing = net
        .launch_with(react, petritype::control::Value::None, Launch::WAIT)
        .unwrap();
    assert!(matches!(firing.outcome(), Some(Outcome::Landed { .. })));
    assert_eq!(*handed.lock().unwrap(), ["enzyme"]);
    assert!(net.token_held_by(places.enzyme.id(), enzyme).is_empty());
    assert_eq!(
        net.transition_status(spoil).unwrap().enabling_degree,
        1,
        "free once the firing ended"
    );
}

/// Row 10. A read arc paired by a guard: parcels north, north, south, vans
/// north, south. The first firing has 2 times, both with the north van;
/// the next 1 time, with the south van.
#[test]
fn a_read_arc_holds_every_time_to_the_first_time_s_token() {
    let mut b = NetBuilder::new();
    let parcels = zoned(&mut b, "Parcels", &["north-1", "north-2", "south-1"]);
    let vans = zoned(&mut b, "Vans", &["north-van", "south-van"]);
    let loaded = b.place::<String>("Loaded");
    let seen: Arc<Mutex<Vec<Loaded>>> = Arc::default();
    let kept = Arc::clone(&seen);
    let load = b
        .transition(
            "Load",
            (
                TakeArc::new(parcels).list_of(1).named("parcel"),
                ReadArc::new(vans).named("van"),
            ),
            (loaded.named("loaded").passing_on("parcel"),),
            move |parcels: Vec<Lent<String>>, van: &String| {
                kept.lock()
                    .unwrap()
                    .push((parcels.iter().map(|p| (**p).clone()).collect(), van.clone()));
                (parcels
                    .into_iter()
                    .map(Lent::pass_on)
                    .collect::<Vec<PassOn<String>>>(),)
            },
        )
        .guard(Guard::same_key(("parcel", "zone"), ("van", "zone")))
        .batch()
        .id();
    let mut net = b.build().unwrap();
    net.fire_with(load, Launch::WAIT).unwrap();
    net.fire_with(load, Launch::WAIT).unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        [
            (
                vec!["north-1".to_owned(), "north-2".to_owned()],
                "north-van".to_owned()
            ),
            (vec!["south-1".to_owned()], "south-van".to_owned()),
        ]
    );
}

/// Row 11. An inhibitor arc is judged once, at the firing's first moment:
/// one on `O2` with a count of 3 lets React fire with 2 `O2`, and the
/// firing that empties `O2` has its 2 times. With 3 `O2` it holds React
/// back.
#[test]
fn an_inhibitor_arc_is_judged_once() {
    for (o2, enabled) in [(2, true), (3, false)] {
        let mut b = NetBuilder::new();
        let places = lab_places(&mut b, 100, o2, 0);
        let react = b
            .transition(
                "React",
                (
                    TakeArc::new(places.h2).list_of(2).named("h"),
                    TakeArc::new(places.o2).list_of(1).named("o"),
                ),
                (places.water.named("w").count(2),),
                |_: Vec<Lent<u32>>, o: Vec<Lent<u32>>| (vec![0u32; 2 * o.len()],),
            )
            .inhibitor(InhibitorArc::new(places.o2).count(3).named("few"))
            .batch()
            .id();
        let mut net = b.build().unwrap();
        net.record_events(true);
        assert_eq!(net.transition_status(react).unwrap().enabled, enabled);
        if enabled {
            net.fire_with(react, Launch::WAIT).unwrap();
            assert_eq!(times_told(&mut net), [Some(2)]);
            assert_eq!(net.count(places.o2.id()), 0);
        }
    }
}

/// Row 12. An output arc's numbers are for one time: of 2 times, an exact
/// 2 carries 4, a range 0..1 carries 0 to 2, as many as `h` carries the 4
/// `h` took, and an arc that passes on `h` carries every token `h` took,
/// its ids kept.
#[test]
fn an_output_arc_s_numbers_are_for_one_time() {
    for notes in [0usize, 2, 3] {
        let mut b = NetBuilder::new();
        let places = lab_places(&mut b, 4, 2, 0);
        let note = b.place::<u32>("Notes");
        let steam = b.place::<u32>("Steam");
        let spent = b.place::<u32>("Spent");
        let react = b
            .transition(
                "React",
                (
                    TakeArc::new(places.h2).list_of(2).named("h"),
                    TakeArc::new(places.o2).list_of(1).named("o"),
                ),
                (
                    places.water.named("w").count(2),
                    note.named("note").at_least(0).at_most(1),
                    steam.named("steam").as_many_as("h"),
                    spent.named("spent").passing_on("h"),
                ),
                move |h: Vec<Lent<u32>>, o: Vec<Lent<u32>>| {
                    let steam: Vec<u32> = h.iter().map(|h| **h + 50).collect();
                    (
                        vec![0u32; 2 * o.len()],
                        vec![7u32; notes],
                        steam,
                        h.into_iter()
                            .map(Lent::pass_on)
                            .collect::<Vec<PassOn<u32>>>(),
                    )
                },
            )
            .batch()
            .id();
        let mut net = b.build().unwrap();
        let taken = ids(&net, places.h2.id());
        let firing = net.fire_with(react, Launch::WAIT).unwrap().unwrap();
        if notes > 2 {
            assert!(
                matches!(firing.outcome(), Some(Outcome::Failed(_))),
                "3 notes in 2 times"
            );
            continue;
        }
        assert!(
            matches!(firing.outcome(), Some(Outcome::Landed { .. })),
            "{:?}",
            firing.outcome()
        );
        assert_eq!(net.count(places.water.id()), 4);
        assert_eq!(net.count(note.id()), notes);
        assert_eq!(values(&net, steam), [50, 51, 52, 53]);
        assert_eq!(ids(&net, spent.id()), taken, "passed on, ids kept");
    }
}

/// Row 13. A function that gives 3 water where 2 times carry 4 fails its
/// firing as it lands, and every token is back where it stood.
#[test]
fn a_number_the_arc_does_not_allow_fails_the_firing_as_it_lands() {
    let mut b = NetBuilder::new();
    let places = lab_places(&mut b, 100, 3, 6);
    let react = b
        .transition(
            "React",
            (
                TakeArc::new(places.h2).list_of(2).named("h"),
                TakeArc::new(places.o2).list_of(1).named("o"),
            ),
            (places.water.named("w").count(2),),
            |_: Vec<Lent<u32>>, _: Vec<Lent<u32>>| (vec![0u32; 3],),
        )
        .batch()
        .id();
    let mut net = b.build().unwrap();
    let (h2, o2) = (ids(&net, places.h2.id()), ids(&net, places.o2.id()));
    let firing = net.fire_with(react, Launch::WAIT).unwrap().unwrap();
    let Some(Outcome::Failed(failed)) = firing.outcome() else {
        panic!("failed, not {:?}", firing.outcome());
    };
    let refusal = failed
        .error
        .downcast_ref::<petritype::OutputRefused>()
        .unwrap_or_else(|| panic!("an output refused, not {}", failed.error));
    assert!(
        matches!(
            refusal.why,
            OutputFault::Count {
                produced: 3,
                times: Some(2),
                ..
            }
        ),
        "{:?}",
        refusal.why
    );
    assert_eq!(
        refusal.to_string(),
        "output arc \"w\" of transition \"React\" carries exactly 2 tokens a time, and a batch \
         firing of 2 times carries it that many times over, and the firing produced 3: declare \
         the number it produces on the arc, a count, as_many_as, or a range from at_least to \
         at_most, at_most_any or at_most_as_many_as"
    );
    assert_eq!(ids(&net, places.h2.id()), h2);
    assert_eq!(ids(&net, places.o2.id()), o2);
    assert_eq!(net.count(places.water.id()), 6);
}

/// Row 14. An `O2` a reserved firing of `Sample` reads is in use: React
/// passes over it, 2 times where 3 would fit.
#[test]
fn a_token_in_use_is_passed_over_and_lowers_times() {
    let mut b = NetBuilder::new();
    let places = lab_places(&mut b, 100, 3, 0);
    let samples = b.place::<u32>("Samples");
    let sample = b
        .transition(
            "Sample",
            (ReadArc::new(places.o2).named("o"),),
            (samples.named("sample"),),
            |o: &u32| (*o,),
        )
        .waits_for_launch()
        .id();
    let react = b
        .transition(
            "React",
            (
                TakeArc::new(places.h2).list_of(2).named("h"),
                TakeArc::new(places.o2).list_of(1).named("o"),
            ),
            (places.water.named("w").count(2),),
            |_: Vec<Lent<u32>>, o: Vec<Lent<u32>>| (vec![0u32; 2 * o.len()],),
        )
        .batch()
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    net.fire(sample).unwrap().expect("reserved");
    net.fire_with(react, Launch::WAIT).unwrap();
    assert_eq!(times_told(&mut net), [None, Some(2)]);
    assert_eq!(values(&net, places.o2), [100], "the O2 being read stays");
}

/// Row 15. A firing that waits for its launch has its `times` fixed at its
/// reservation: `O2` that arrive before the launch are not added.
#[test]
fn times_is_fixed_at_the_reservation() {
    let (mut net, places, react, calls) = lab((100, 2, 0), |react| {
        react.waits_for_launch();
    });
    net.fire(react).unwrap().expect("reserved");
    assert_eq!(net.firings_reserved()[0].times, Some(2));
    net.put(places.o2, 102);
    net.put(places.o2, 103);
    let firing = net
        .launch_with(react, petritype::control::Value::None, Launch::WAIT)
        .unwrap();
    assert!(matches!(firing.outcome(), Some(Outcome::Landed { .. })));
    assert_eq!(times_told(&mut net), [Some(2)]);
    assert_eq!(calls.lock().unwrap()[0].1, [100, 101]);
    assert_eq!(values(&net, places.o2), [102, 103]);
}

/// Row 16. A try that fails tries the whole again: the second try is
/// handed the same tokens and the same `times`.
#[test]
fn a_second_try_is_handed_the_same_tokens_and_times() {
    let nine = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine));
    let places = lab_places(&mut b, 100, 3, 6);
    let tries: Arc<Mutex<Vec<Try>>> = Arc::default();
    let kept = Arc::clone(&tries);
    let react = b
        .transition(
            "React",
            (
                TakeArc::new(places.h2).list_of(2).named("h"),
                TakeArc::new(places.o2).list_of(1).named("o"),
                AskFiring,
            ),
            (places.water.named("w").count(2),),
            move |h: Vec<Lent<u32>>, o: Vec<Lent<u32>>, firing: FiringInfo| {
                let mut tries = kept.lock().unwrap();
                tries.push((
                    h.iter().map(|h| **h).collect(),
                    o.iter().map(|o| **o).collect(),
                    firing.times(),
                ));
                if tries.len() == 1 {
                    return Err(std::fmt::Error);
                }
                Ok((vec![0u32; 2 * o.len()],))
            },
        )
        .batch()
        .inline()
        .tries(2)
        .id();
    let mut net = b.build().unwrap();
    let firing = net.fire(react).unwrap().expect("launched");
    assert!(firing.is_between_tries());
    assert_eq!(net.firings_between_tries()[0].times, Some(2));
    net.advance().unwrap();
    net.catch_up().unwrap();
    assert!(matches!(firing.outcome(), Some(Outcome::Landed { .. })));
    let tries = tries.lock().unwrap();
    assert_eq!(tries.len(), 2);
    assert_eq!(tries[0], (vec![0, 1, 2, 3], vec![100, 101], Some(2)));
    assert_eq!(tries[1], tries[0]);
}

/// Row 17. Auto-concurrency 2 with a most of 2, and 5 times fitting by the
/// room in `Water`: the enabling degree counts batch firings, 2, and a step
/// launches two batch firings, each of 2, in flight together.
#[test]
fn the_enabling_degree_counts_batch_firings() {
    let gate = Gate::new();
    let mut b = NetBuilder::new();
    let places = lab_places(&mut b, 100, 6, 0);
    let held = gate.clone();
    let react = b
        .transition(
            "React",
            (
                TakeArc::new(places.h2).list_of(2).named("h"),
                TakeArc::new(places.o2).list_of(1).named("o"),
            ),
            (places.water.named("w").count(2),),
            move |_: Vec<Lent<u32>>, o: Vec<Lent<u32>>| {
                held.pass();
                (vec![0u32; 2 * o.len()],)
            },
        )
        .batch_at_most(2)
        .auto_concurrency(2)
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(net.transition_status(react).unwrap().enabling_degree, 2);
    let firings = net
        .step_with(Launch {
            threads: NonZeroUsize::new(2),
            wait: false,
        })
        .unwrap();
    assert_eq!(firings.len(), 2);
    let in_flight = net.firings_in_flight();
    assert_eq!(
        in_flight.iter().map(|each| each.times).collect::<Vec<_>>(),
        [Some(2), Some(2)]
    );
    assert_eq!(
        net.transition_status(react).unwrap().enabling_degree,
        0,
        "its auto-concurrency is reached"
    );
    gate.open();
    net.wait(&firings).unwrap();
    assert_eq!(net.count(places.water.id()), 8);
    assert_eq!(net.count(places.o2.id()), 2);
}

/// Row 18. A token that carries a net is taken and passed on by a batch
/// transition with no reach: the firing lands, each crate passed on with
/// its id.
#[test]
fn a_batch_transition_passes_on_tokens_that_carry_nets() {
    let crate_net = || {
        let mut b = NetBuilder::new();
        b.place::<u32>("Slots");
        b.build().unwrap()
    };
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    let shipped = b.place_nested::<Net>("Shipped");
    b.seed(yard, [crate_net(), crate_net()]);
    let ship = b
        .transition(
            "Ship",
            (TakeArc::new(yard).list_of(1).named("crate"),),
            (shipped.named("shipped").passing_on("crate"),),
            |crates: Vec<Lent<Net>>| (crates.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
        )
        .batch()
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let crates = ids(&net, yard.id());
    let firing = net.fire_with(ship, Launch::WAIT).unwrap().unwrap();
    assert!(
        matches!(firing.outcome(), Some(Outcome::Landed { .. })),
        "{:?}",
        firing.outcome()
    );
    assert_eq!(times_told(&mut net), [Some(2)]);
    assert_eq!(ids(&net, shipped.id()), crates);
}

/// What `build` refuses of a net with `React` declared by `declare`.
fn refused(declare: impl FnOnce(&mut petritype::TransitionBuilder<'_>)) -> BuildError {
    let mut b = NetBuilder::new();
    let places = lab_places(&mut b, 0, 0, 0);
    let mut react = b.transition(
        "React",
        (
            TakeArc::new(places.h2).list_of(2).named("h"),
            TakeArc::new(places.o2).list_of(1).named("o"),
        ),
        (places.water.named("w").count(2),),
        |_: Vec<Lent<u32>>, o: Vec<Lent<u32>>| (vec![0u32; 2 * o.len()],),
    );
    declare(&mut react);
    b.build().expect_err("refused")
}

/// Row 19. Refused when the net is built: a bound of 0 or above 2^63 - 1, a
/// least above the most, an arc that takes all, a reach, an arc that takes one token with
/// no list, no arc that takes a number, and a least that no marking could
/// fit by the capacities: 6 times of 2 water into a `Water` of 10.
#[test]
fn what_a_batch_transition_cannot_declare_is_refused_when_built() {
    let bounds = |error: BuildError| match error {
        BuildError::InvalidBatch {
            at_least, at_most, ..
        } => (at_least, at_most),
        other => panic!("an invalid batch, not {other}"),
    };
    let least_0 = refused(|react| {
        react.batch_at_least(0);
    });
    assert_eq!(
        least_0.to_string(),
        "transition \"React\" declares batch_at_least(0): a bound of a batch is a whole number of \
         1 or more"
    );
    assert_eq!(bounds(least_0), (0, None));
    let most_0 = refused(|react| {
        react.batch_at_most(0);
    });
    assert_eq!(bounds(most_0), (1, Some(0)));
    let above = refused(|react| {
        react.batch_at_least(5).batch_at_most(3);
    });
    assert_eq!(
        above.to_string(),
        "transition \"React\" declares batch_at_least(5) above batch_at_most(3): no batch firing \
         can keep to both"
    );
    // Past the most times a firing may be, 2^63 - 1, the least first.
    const PAST: u64 = 1 << 63;
    let past = refused(|react| {
        react.batch_at_least(PAST).batch_at_most(PAST);
    });
    assert_eq!(
        past.to_string(),
        "transition \"React\" declares batch_at_least(9223372036854775808): a bound of a batch is \
         a whole number of 9223372036854775807 or less; also, transition \"React\" declares \
         batch_at_most(9223372036854775808): a bound of a batch is a whole number of \
         9223372036854775807 or less"
    );
    assert_eq!(bounds(past), (PAST, Some(PAST)));
    let past = refused(|react| {
        react.batch_at_least(PAST);
    });
    assert_eq!(bounds(past), (PAST, None));
    let past = refused(|react| {
        react.batch_at_least(2).batch_at_most(u64::MAX);
    });
    assert_eq!(
        past.to_string(),
        "transition \"React\" declares batch_at_most(18446744073709551615): a bound of a batch is \
         a whole number of 9223372036854775807 or less"
    );

    // Rule 11, arc by arc.
    let batch_refusal = |error: BuildError| match error {
        BuildError::BatchRefused { arc, why, .. } => (arc, why),
        other => panic!("a batch refused, not {other}"),
    };
    let mut b = NetBuilder::new();
    let places = lab_places(&mut b, 0, 0, 0);
    b.transition(
        "Flush",
        (
            TakeArc::new(places.h2).list_of(2).named("h"),
            ResetArc::new(places.o2).named("all"),
        ),
        (),
        |_: Vec<Lent<u32>>, _: Vec<Lent<u32>>| (),
    )
    .batch();
    let all = b.build().expect_err("refused");
    assert_eq!(
        all.to_string(),
        "transition \"Flush\" fires in batches, and its arc \"all\" takes every token: an arc of \
         a batch transition takes a number, declared with list_of, for each time"
    );
    assert_eq!(batch_refusal(all).0.as_deref(), Some("all"));

    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    let shipped = b.place_nested::<Net>("Shipped");
    b.transition(
        "Ship",
        (TakeArc::new(yard)
            .reaching([Reach::new("Slots")])
            .list_of(1)
            .named("crate"),),
        (shipped.named("shipped").passing_on("crate"),),
        |crates: Vec<Lent<Net>>| (crates.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
    )
    .batch();
    let reach = b.build().expect_err("refused");
    assert_eq!(
        reach.to_string(),
        "transition \"Ship\" fires in batches, and its arc \"crate\" reaches into the nets its \
         tokens carry: a batch transition declares no reach"
    );

    let mut b = NetBuilder::new();
    let places = lab_places(&mut b, 0, 0, 0);
    b.transition(
        "React",
        (
            TakeArc::new(places.h2).list_of(2).named("h"),
            TakeArc::new(places.o2).named("o"),
        ),
        (places.water.named("w").count(2),),
        |_: Vec<Lent<u32>>, _: Lent<u32>| (vec![0u32; 2],),
    )
    .batch();
    let one = b.build().expect_err("refused");
    assert_eq!(
        one.to_string(),
        "transition \"React\" fires in batches, and its arc \"o\" takes one token and declares no \
         list: declare list_of(1), so that its function is handed a list of a token for each time"
    );

    let mut b = NetBuilder::new();
    let places = lab_places(&mut b, 0, 0, 0);
    b.transition(
        "Look",
        (ReadArc::new(places.enzyme).named("enzyme"),),
        (places.water.named("w").count(2),),
        |_: &String| (vec![0u32; 2],),
    )
    .batch();
    let none = b.build().expect_err("refused");
    assert_eq!(
        none.to_string(),
        "transition \"Look\" fires in batches, and takes no number of tokens and no amount: its \
         times are counted in the tokens or the amounts each time takes, so declare an arc that \
         takes a number, a TakeArc with list_of, or a fixed amount, take(n) on the place's handle"
    );
    assert_eq!(batch_refusal(none).0, None);

    // Rule 10: 6 times of 2 water need room for 12 in a `Water` of 10.
    let least = refused(|react| {
        react.batch_at_least(6);
    });
    assert!(
        matches!(&least, BuildError::InvalidOutputCount { arc, .. } if arc == "w"),
        "{least}"
    );
    assert_eq!(
        least.to_string(),
        "output arc \"w\" of transition \"React\" carries exactly 2 tokens into place \"Water\", which has a capacity of 10: a batch firing of the \
         transition does it at least 6 times, so it needs room there for 12, and the transition \
         could never be enabled"
    );
    // And 5 times of 2 water fit exactly.
    let mut b = NetBuilder::new();
    let places = lab_places(&mut b, 0, 0, 0);
    b.transition(
        "React",
        (
            TakeArc::new(places.h2).list_of(2).named("h"),
            TakeArc::new(places.o2).list_of(1).named("o"),
        ),
        (places.water.named("w").count(2),),
        |_: Vec<Lent<u32>>, o: Vec<Lent<u32>>| (vec![0u32; 2 * o.len()],),
    )
    .batch_at_least(5);
    b.build().expect("5 times of 2 fit in 10");

    // None of these is refused of a transition that does not fire in
    // batches.
    let mut b = NetBuilder::new();
    let places = lab_places(&mut b, 0, 0, 0);
    b.transition(
        "Flush",
        (
            TakeArc::new(places.h2).list_of(2).named("h"),
            ResetArc::new(places.o2).named("all"),
        ),
        (),
        |_: Vec<Lent<u32>>, _: Vec<Lent<u32>>| (),
    );
    b.transition(
        "React",
        (
            TakeArc::new(places.h2).list_of(2).named("h"),
            TakeArc::new(places.o2).named("o"),
        ),
        (places.water.named("w").count(2),),
        |_: Vec<Lent<u32>>, _: Lent<u32>| (vec![0u32; 2],),
    );
    b.transition(
        "Look",
        (ReadArc::new(places.enzyme).named("enzyme"),),
        (places.water.named("w").count(2),),
        |_: &String| (vec![0u32; 2],),
    );
    b.build()
        .expect("none of these is refused of a transition that does not fire in batches");
}

/// The bounds are whole numbers of 64 bits: at the last of 32, one past it
/// and at the last a firing's times may be, a least is held to by a net of
/// tokens, whose room and whose tokens are reckoned with it, and by one of
/// amounts, which does it that many times.
#[test]
fn a_bound_of_a_batch_may_be_past_32_bits() {
    const LAST: u64 = i64::MAX.unsigned_abs();
    for times in [u64::from(u32::MAX), u64::from(u32::MAX) + 1, LAST] {
        // A most, over tokens, is one the tokens do not reach.
        let mut b = NetBuilder::new();
        let places = lab_places(&mut b, 0, 0, 0);
        react_in(&mut b, &places).batch_at_most(times);
        let net = b.build().expect("it builds");
        let (_, react) = net.transitions().next().expect("React");
        assert_eq!(
            react.batch,
            Some(Batch {
                at_least: 1,
                at_most: Some(times)
            })
        );

        // A least no place of 10 has room for, nor tokens.
        let refused = refused(|react| {
            react.batch_at_least(times);
        });
        let needs = u128::from(times) * 2;
        assert!(
            refused.to_string().contains(&format!(
                "does it at least {times} times, so it needs room there for {needs}, and"
            )),
            "{refused}"
        );

        // Amounts, which are moved so often.
        let amounts = |held: i64, least: u64, most: Option<u64>| {
            let mut b = NetBuilder::new();
            let vat = b.quantitative_place::<i64>("Vat");
            b.seed_amount(vat, held);
            let mut bottle = b.transition("Bottle", (AskFiring,), (), |firing: FiringInfo| {
                assert!(firing.times().is_some());
            });
            bottle.inline().amount_arc(vat.take(1).named("syrup"));
            bottle.batch_at_least(least);
            most.map(|most| bottle.batch_at_most(most));
            let mut net = b.build().expect("it builds");
            net.record_events(true);
            net.fire(None).unwrap();
            net.drain_events().find_map(|event| match event {
                Event::Launched { times, .. } => times,
                _ => None,
            })
        };
        let held = i64::try_from(times).unwrap();
        assert_eq!(amounts(held, times, None), Some(times), "the least fits");
        assert_eq!(amounts(held, times, Some(times)), Some(times));
        assert_eq!(amounts(held - 1, times, None), None, "one short of it");
        assert_eq!(amounts(i64::MAX, 1, Some(times)), Some(times), "no more");
    }
}

/// What the least needs of a place, past 64 bits for 2^63 - 1 times 4, is
/// told in full: the tokens an arc takes, and the room for a count and for as
/// many as an arc took.
#[test]
fn what_a_large_least_needs_of_a_place_is_reckoned_in_full() {
    #[derive(Clone, Copy, PartialEq)]
    enum Tight {
        None,
        Take,
        Put,
        AsMany,
    }
    let built = |tight: Tight| {
        let mut b = NetBuilder::new();
        let [vat, shelf] = ["Vat", "Shelf"].map(|name| b.place::<u32>(name));
        if tight == Tight::Take {
            b.capacity(vat, 10);
        } else if tight != Tight::None {
            b.capacity(shelf, 10);
        }
        let puts = shelf.named("w");
        b.transition(
            "Work",
            (TakeArc::new(vat).list_of(4).named("h"),),
            (match tight {
                Tight::AsMany => puts.as_many_as("h"),
                _ => puts.count(4),
            },),
            |h: Vec<Lent<u32>>| (vec![0u32; h.len()],),
        )
        .batch_at_least(i64::MAX.unsigned_abs());
        b.build().map(drop).map_err(|refused| refused.to_string())
    };
    for (tight, says) in [
        (
            Tight::Take,
            "so it takes 36893488147419103228 tokens from place \"Vat\"",
        ),
        (
            Tight::Put,
            "so it needs room there for 36893488147419103228, and",
        ),
        (
            Tight::AsMany,
            "h takes 4 a time; a batch firing of the transition does it at least \
             9223372036854775807 times, so it needs room there for 36893488147419103228, and",
        ),
    ] {
        let refused = built(tight).unwrap_err();
        assert!(refused.contains(says), "{refused}");
    }
    assert_eq!(built(Tight::None), Ok(()));
}

/// Row 19, the take arcs against a place's limits, the least times over:
/// `H2` of capacity 10 keeping 2 gives 8, and 5 times of 2 take 10.
#[test]
fn a_least_whose_takes_no_place_could_give_is_refused_when_built() {
    let mut b = NetBuilder::new();
    let places = lab_places(&mut b, 0, 0, 0);
    b.capacity(places.h2, 10);
    b.minimum(places.h2, 2);
    b.transition(
        "React",
        (
            TakeArc::new(places.h2).list_of(2).named("h"),
            TakeArc::new(places.o2).list_of(1).named("o"),
        ),
        (places.water.named("w").count(1),),
        |_: Vec<Lent<u32>>, o: Vec<Lent<u32>>| (vec![0u32; o.len()],),
    )
    .batch_at_least(5);
    let refused = b.build().expect_err("refused");
    assert!(
        matches!(&refused, BuildError::InvalidCount { arc, count: 2, .. } if arc == "h"),
        "{refused}"
    );
    assert_eq!(
        refused.to_string(),
        "arc \"h\" of transition \"React\" has a weight of 2: a batch firing of the transition \
         does it at least 5 times, so it takes 10 tokens from place \"H2\", which has a capacity \
         of 10 and keeps 2, so it never has 10 to give, and the transition could never be enabled"
    );
    // And 4 times take 8, which it has to give.
    let mut b = NetBuilder::new();
    let places = lab_places(&mut b, 0, 0, 0);
    b.capacity(places.h2, 10);
    b.minimum(places.h2, 2);
    react_in(&mut b, &places).batch_at_least(4);
    b.build()
        .expect("4 times of 2 take 8 of the 10, which keeps 2");
}

/// Row 19, two arcs that take from one place, the least times over: `h` 2
/// and `g` 1 a time from `H2` of capacity 10 take 12 at a least of 4,
/// refused; 9 at a least of 3 build.
#[test]
fn a_least_whose_takes_together_no_place_could_give_is_refused_when_built() {
    let built = |least: u64| {
        let mut b = NetBuilder::new();
        let places = lab_places(&mut b, 0, 0, 0);
        b.capacity(places.h2, 10);
        b.transition(
            "React",
            (
                TakeArc::new(places.h2).list_of(2).named("h"),
                TakeArc::new(places.h2).list_of(1).named("g"),
            ),
            (places.water.named("w").count(1),),
            |_: Vec<Lent<u32>>, g: Vec<Lent<u32>>| (vec![0u32; g.len()],),
        )
        .batch_at_least(least);
        b.build()
    };
    let refused = built(4).expect_err("refused");
    assert!(
        matches!(&refused, BuildError::InvalidCount { .. }),
        "{refused}"
    );
    assert_eq!(
        refused.to_string(),
        "arc \"g\" of transition \"React\" has a weight of 1: together with arc \"h\", which \
         takes 2 a time, a batch firing of the transition does it at least 4 times, so it takes \
         12 tokens from place \"H2\", which has a capacity of 10, so it never has 12 to give, \
         and the transition could never be enabled"
    );
    built(3).expect("3 times of 3 take 9 of the 10");
}

/// A batch whose least is one time is judged as a firing that is no batch
/// is, and refused in the same words: they count no times. One of two is told
/// by its times.
#[test]
fn a_least_of_one_time_is_refused_as_one_firing_is() {
    let refused = |declare: &dyn Fn(&mut NetBuilder)| {
        let mut b = NetBuilder::new();
        declare(&mut b);
        b.build().expect_err("refused").to_string()
    };
    let hydrogen = |h2: u32, minimum: u32, least: u64| {
        move |b: &mut NetBuilder| {
            let places = lab_places(b, 0, 0, 0);
            b.capacity(places.h2, h2);
            b.minimum(places.h2, minimum);
            react_in(b, &places).batch_at_least(least);
        }
    };
    assert_eq!(
        refused(&hydrogen(2, 1, 1)),
        "arc \"h\" of transition \"React\" has a weight of 2: place \"H2\" has a capacity of 2 and \
         keeps 1, so it never has 2 tokens to give, and the transition could never be enabled"
    );
    let twice = refused(&hydrogen(3, 0, 2));
    assert!(
        twice.contains("does it at least 2 times, so it takes 4 tokens from place \"H2\""),
        "{twice}"
    );
    assert_eq!(
        refused(&|b| {
            let places = lab_places(b, 0, 0, 0);
            b.capacity(places.h2, 2);
            b.transition(
                "React",
                (
                    TakeArc::new(places.h2).list_of(2).named("h"),
                    TakeArc::new(places.h2).list_of(1).named("g"),
                ),
                (places.water.named("w").count(1),),
                |_: Vec<Lent<u32>>, g: Vec<Lent<u32>>| (vec![0u32; g.len()],),
            )
            .batch_at_least(1);
        }),
        "arc \"g\" of transition \"React\" has a weight of 1: together with arc \"h\", which takes 2, \
         the transition takes 3 tokens from place \"H2\", which has a capacity of 2, so it never \
         has 3 to give, and the transition could never be enabled"
    );
    assert_eq!(
        refused(&|b| {
            let places = lab_places(b, 0, 0, 0);
            b.capacity(places.h2, 2);
            b.transition(
                "React",
                (
                    TakeArc::new(places.h2).list_of(2).named("h"),
                    ReadArc::new(places.h2).named("g"),
                ),
                (places.water.named("w").count(1),),
                |h: Vec<Lent<u32>>, _: &u32| (vec![0u32; h.len() / 2],),
            )
            .batch_at_least(1);
        }),
        "arc \"g\" of transition \"React\" has a weight of 1: together with arc \"h\" (takes 2) the \
         transition takes 2 from place \"H2\" and needs 1 left there to read, but the place has a \
         capacity of 2, so it never holds 3, and the transition could never be enabled"
    );
    let water = |arcs: u32| {
        move |b: &mut NetBuilder| {
            let places = lab_places(b, 0, 0, 0);
            b.capacity(places.water, 1);
            let h = TakeArc::new(places.h2).list_of(2).named("h");
            if arcs == 1 {
                b.transition(
                    "React",
                    (h,),
                    (places.water.named("w").count(2),),
                    |h: Vec<Lent<u32>>| (vec![0u32; h.len()],),
                )
                .batch_at_least(1);
            } else {
                b.transition(
                    "React",
                    (h,),
                    (
                        places.water.named("w").count(1),
                        places.water.named("v").count(1),
                    ),
                    |h: Vec<Lent<u32>>| (vec![0u32; h.len() / 2], vec![0u32; h.len() / 2]),
                )
                .batch_at_least(1);
            }
        }
    };
    assert_eq!(
        refused(&water(1)),
        "output arc \"w\" of transition \"React\" carries exactly 2 tokens into place \"Water\", which \
         has a capacity of 1: a firing needs room there for 2, so the transition could never be \
         enabled"
    );
    let both = refused(&water(2));
    assert!(
        both.contains(
            "carry up to 2 tokens in all into place \"Water\", 1 along \"w\" and 1 along"
        ),
        "{both}"
    );
}

/// Row 19, a read arc against its place's capacity: it reads once for the
/// firing, so its number is not multiplied by the least. A read of 1 from
/// an `Enzyme` of capacity 1 builds at a least of 3.
#[test]
fn a_read_arc_s_number_is_not_multiplied_by_the_least() {
    let mut b = NetBuilder::new();
    let places = lab_places(&mut b, 0, 0, 0);
    b.capacity(places.enzyme, 1);
    b.transition(
        "React",
        (
            TakeArc::new(places.h2).list_of(2).named("h"),
            TakeArc::new(places.o2).list_of(1).named("o"),
            ReadArc::new(places.enzyme).named("e"),
        ),
        (places.water.named("w").count(2),),
        |_: Vec<Lent<u32>>, o: Vec<Lent<u32>>, _: &String| (vec![0u32; 2 * o.len()],),
    )
    .batch_at_least(3);
    b.build().expect("a read of 1 from a place of capacity 1");
}

/// In Rust, every output position of a batch transition's function is a
/// `Vec`: one token, or an `Option`, along an output arc is refused when
/// the net is built.
#[test]
fn one_token_along_an_output_arc_of_a_batch_transition_is_refused() {
    let mut b = NetBuilder::new();
    let places = lab_places(&mut b, 0, 0, 0);
    b.transition(
        "React",
        (TakeArc::new(places.h2).list_of(2).named("h"),),
        (places.water.named("w"),),
        |_: Vec<Lent<u32>>| (0u32,),
    )
    .batch();
    let one = b.build().expect_err("refused");
    assert_eq!(
        one.to_string(),
        "output arc \"w\" of transition \"React\" carries exactly 1 token, and the transition \
         function's type gives exactly one token (`T`, `PassOn<T>`, `CarryOn<T>` or `Out<T>`): the \
         transition fires in batches, so its function gives a `Vec` along every output arc, the \
         tokens of every time of the firing"
    );
    let mut b = NetBuilder::new();
    let places = lab_places(&mut b, 0, 0, 0);
    b.transition(
        "React",
        (TakeArc::new(places.h2).list_of(2).named("h"),),
        (places.water.named("w").at_least(0).at_most(1),),
        |_: Vec<Lent<u32>>| (None::<u32>,),
    )
    .batch();
    assert!(matches!(
        b.build(),
        Err(BuildError::OutputDoesNotFit { .. })
    ));
    // One token passed on, along an arc that passes on a list of 1.
    let mut b = NetBuilder::new();
    let places = lab_places(&mut b, 0, 0, 0);
    b.transition(
        "React",
        (TakeArc::new(places.h2).list_of(1).named("h"),),
        (places.water.named("w").passing_on("h"),),
        |h: Vec<Lent<u32>>| (h.into_iter().next().expect("one").pass_on(),),
    )
    .batch();
    let passed = b.build().expect_err("refused");
    assert!(
        matches!(&passed, BuildError::OutputDoesNotFit { .. })
            && passed
                .to_string()
                .contains("the transition fires in batches"),
        "{passed}"
    );
    // A `Vec` along an arc that declares nothing: one new token a time.
    let mut b = NetBuilder::new();
    let places = lab_places(&mut b, 4, 0, 0);
    let react = b
        .transition(
            "React",
            (TakeArc::new(places.h2).list_of(2).named("h"),),
            (places.water.named("w"),),
            |h: Vec<Lent<u32>>| (vec![0u32; h.len() / 2],),
        )
        .batch()
        .id();
    let mut net = b.build().expect("a Vec along an arc of one token a time");
    net.fire_with(react, Launch::WAIT).unwrap();
    assert_eq!(net.count(places.water.id()), 2);
}

/// On a batch transition, "same key" pairs arcs that take and declare a
/// list of 1, or such an arc with a read arc of one token, which declares
/// no list: refused when the net is built are an arc of a list of 2, two
/// read arcs of one token, a read arc that declares a list of 1 or reads
/// all beside an arc that takes a list of 1, and two read arcs that each
/// declare a list of 1.
#[test]
fn same_key_on_a_batch_transition_pairs_one_token_a_time() {
    let mut b = NetBuilder::new();
    let parcels = zoned(&mut b, "Parcels", &[]);
    let labels = zoned(&mut b, "Labels", &[]);
    b.transition(
        "Label",
        (
            TakeArc::new(parcels).list_of(2).named("parcel"),
            TakeArc::new(labels).list_of(1).named("label"),
        ),
        (),
        |_: Vec<Lent<String>>, _: Vec<Lent<String>>| (),
    )
    .guard(Guard::same_key(("parcel", "zone"), ("label", "zone")))
    .batch();
    match b.build() {
        Err(BuildError::GuardRefused { refusal, .. }) => {
            assert_eq!(
                *refusal,
                GuardRefusal::NotOneTokenATime {
                    arc: "parcel".to_owned()
                }
            );
        }
        other => panic!("refused, not {other:?}"),
    }
    let mut b = NetBuilder::new();
    let parcels = zoned(&mut b, "Parcels", &[]);
    let vans = zoned(&mut b, "Vans", &[]);
    let pens = zoned(&mut b, "Pens", &[]);
    b.transition(
        "Look",
        (
            TakeArc::new(pens).list_of(1).named("pen"),
            ReadArc::new(parcels).named("parcel"),
            ReadArc::new(vans).named("van"),
        ),
        (),
        |_: Vec<Lent<String>>, _: &String, _: &String| (),
    )
    .guard(Guard::same_key(("parcel", "zone"), ("van", "zone")))
    .batch();
    match b.build() {
        Err(BuildError::GuardRefused { refusal, .. }) => {
            assert_eq!(
                refusal.to_string(),
                "same_key pairs arcs \"parcel\" and \"van\", neither of which takes a list of \
                 1: on a transition that fires in batches, same_key pairs an arc that takes and \
                 declares list_of(1) with another such arc, or with a read arc of one token, \
                 which declares no list"
            );
        }
        other => panic!("refused, not {other:?}"),
    }
    // A read arc that declares a list, of 1 or of all, beside an arc that
    // takes a list of 1, and two read arcs that each declare a list of 1.
    let pairing = |read: &str, both_read: bool| {
        let mut b = NetBuilder::new();
        let parcels = zoned(&mut b, "Parcels", &[]);
        let vans = zoned(&mut b, "Vans", &[]);
        let pens = zoned(&mut b, "Pens", &[]);
        let pen = TakeArc::new(pens).list_of(1).named("pen");
        let mut ship = match (read, both_read) {
            ("all", _) => b.transition(
                "Ship",
                (
                    pen,
                    TakeArc::new(parcels).list_of(1).named("parcel"),
                    SurveyArc::new(vans).named("van"),
                ),
                (),
                |_: Vec<Lent<String>>, _: Vec<Lent<String>>, _: Vec<&String>| (),
            ),
            (_, false) => b.transition(
                "Ship",
                (
                    pen,
                    TakeArc::new(parcels).list_of(1).named("parcel"),
                    ReadArc::new(vans).list_of(1).named("van"),
                ),
                (),
                |_: Vec<Lent<String>>, _: Vec<Lent<String>>, _: Vec<&String>| (),
            ),
            (_, true) => b.transition(
                "Ship",
                (
                    pen,
                    ReadArc::new(parcels).list_of(1).named("parcel"),
                    ReadArc::new(vans).list_of(1).named("van"),
                ),
                (),
                |_: Vec<Lent<String>>, _: Vec<&String>, _: Vec<&String>| (),
            ),
        };
        ship.guard(Guard::same_key(("parcel", "zone"), ("van", "zone")))
            .batch();
        match b.build() {
            Err(BuildError::GuardRefused { refusal, .. }) => *refusal,
            other => panic!("refused, not {other:?}"),
        }
    };
    let van = || "van".to_owned();
    assert_eq!(
        pairing("one", false),
        GuardRefusal::ReadArcOfAList { arc: van() }
    );
    assert_eq!(
        pairing("one", false).to_string(),
        "same_key names read arc \"van\", which declares a list: on a transition that fires in \
         batches, same_key pairs an arc that takes and declares list_of(1) with another such \
         arc, or with a read arc of one token, which declares no list"
    );
    assert_eq!(
        pairing("all", false),
        GuardRefusal::NotOneTokenATime { arc: van() }
    );
    assert_eq!(
        pairing("one", true),
        GuardRefusal::ReadArcOfAList {
            arc: "parcel".to_owned()
        },
        "two read arcs, the first named first"
    );
}

/// A priority that is a function is asked of the first time's binding:
/// handed the first time's `o`, a list of 1.
#[test]
fn a_priority_is_asked_of_the_first_time() {
    let asked: Arc<Mutex<Vec<Vec<u32>>>> = Arc::default();
    let kept = Arc::clone(&asked);
    let (net, _, react, _) = lab((100, 3, 0), move |react| {
        react.priority(petritype::Priority::function(
            "oldest",
            ("o",),
            move |o: &[&u32]| {
                kept.lock().unwrap().push(o.iter().map(|o| **o).collect());
                1.0
            },
        ));
    });
    assert_eq!(net.priority_of(react).unwrap(), Some(1.0));
    assert!(asked.lock().unwrap().iter().all(|o| *o == [100]));
    assert!(!asked.lock().unwrap().is_empty());
}

/// Row 20. A function that asks for its firing reads its `times`; a firing
/// of a transition that does not fire in batches has none.
#[test]
fn a_function_that_asks_for_its_firing_reads_times() {
    let mut b = NetBuilder::new();
    let places = lab_places(&mut b, 100, 3, 6);
    let seen: Arc<Mutex<Vec<Option<u64>>>> = Arc::default();
    let (batch, single) = (Arc::clone(&seen), Arc::clone(&seen));
    let react = b
        .transition(
            "React",
            (
                TakeArc::new(places.h2).list_of(2).named("h"),
                TakeArc::new(places.o2).list_of(1).named("o"),
                AskFiring,
            ),
            (places.water.named("w").count(2),),
            move |_: Vec<Lent<u32>>, o: Vec<Lent<u32>>, firing: FiringInfo| {
                batch.lock().unwrap().push(firing.times());
                (vec![0u32; 2 * o.len()],)
            },
        )
        .batch()
        .id();
    let bubbles = b.place::<u32>("Bubbles");
    let bubble = b
        .transition(
            "Bubble",
            (TakeArc::new(places.h2).named("h"), AskFiring),
            (bubbles.named("bubble").passing_on("h"),),
            move |h: Lent<u32>, firing: FiringInfo| {
                single.lock().unwrap().push(firing.times());
                (h.pass_on(),)
            },
        )
        .id();
    let mut net = b.build().unwrap();
    net.fire_with(react, Launch::WAIT).unwrap();
    net.fire_with(bubble, Launch::WAIT).unwrap();
    assert_eq!(*seen.lock().unwrap(), [Some(2), None]);
}

/// A batch transition reports its bounds, and a transition that does not
/// fire in batches none.
#[test]
fn a_transition_reports_its_batch() {
    let (net, _, _, _) = lab((0, 0, 0), |react| {
        react.batch_at_least(2).batch_at_most(3);
    });
    let (_, react) = net.transitions().next().unwrap();
    assert_eq!(
        react.batch,
        Some(petritype::Batch {
            at_least: 2,
            at_most: Some(3)
        })
    );
    assert_eq!(react.batch.unwrap().to_string(), "batch 2..3");
    let (net, _, _, _) = lab((0, 0, 0), |react| {
        react.batch_at_most(3).batch_at_most_any();
    });
    let (_, react) = net.transitions().next().unwrap();
    assert_eq!(react.batch, Some(petritype::Batch::ANY));
    let (net, _, _, _) = lab((0, 0, 0), |_| {});
    let (_, react) = net.transitions().next().unwrap();
    assert_eq!(
        react.batch,
        Some(petritype::Batch {
            at_least: 1,
            at_most: None
        }),
        "batch alone: a least of 1 and any most"
    );
    let mut b = NetBuilder::new();
    let places = lab_places(&mut b, 0, 0, 0);
    react_in(&mut b, &places);
    let net = b.build().unwrap();
    let (_, plain) = net.transitions().next().unwrap();
    assert_eq!(plain.batch, None);
}

/// Into a place of lists, the function of a batch transition gives a `Vec`
/// of lists, one list a token; one list along the arc is one token, and is
/// refused when the net is built.
#[test]
fn into_a_place_of_lists_the_function_gives_a_vec_of_lists() {
    let mut b = NetBuilder::new();
    let items = b.place::<u32>("Items");
    let boxes = b.place::<Vec<u32>>("Boxes");
    b.seed(items, [1, 2, 3]);
    let pack = b
        .transition(
            "Pack",
            (TakeArc::new(items).list_of(1).named("item"),),
            (boxes.named("box"),),
            |items: Vec<Lent<u32>>| {
                (items
                    .iter()
                    .map(|item| vec![**item])
                    .collect::<Vec<Vec<u32>>>(),)
            },
        )
        .batch()
        .id();
    let mut net = b.build().unwrap();
    net.fire_with(pack, Launch::WAIT).unwrap();
    assert_eq!(values(&net, boxes), [vec![1], vec![2], vec![3]]);

    let mut b = NetBuilder::new();
    let items = b.place::<u32>("Items");
    let boxes = b.place::<Vec<u32>>("Boxes");
    b.transition(
        "Pack",
        (TakeArc::new(items).list_of(1).named("item"),),
        (boxes.named("box"),),
        |items: Vec<Lent<u32>>| (items.iter().map(|item| **item).collect::<Vec<u32>>(),),
    )
    .batch();
    let one = b.build().expect_err("refused");
    assert!(matches!(&one, BuildError::OutputDoesNotFit { .. }), "{one}");
}
