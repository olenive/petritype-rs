//! A transition function puts into a net it took a token whose key cannot be
//! read: its key function panics, or answers a number that is not finite. The
//! put is refused as it is made, and the firing's try fails whatever the
//! function makes of the refusal, as for every other refused write
//! (`rules/nets-inside-nets.md` 15): it is tried again where tries are left,
//! and lands nothing. A token not of the place's type cannot be put: a
//! `PlaceRef` names the type, and a transition function is handed no way to
//! give the net a command. No test waits by time.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::{
    Clock, Event, FailureKind, Firing, KeyFault, KeyRefused, Lent, ManualTime, Net, NetBuilder,
    NetError, PassOnFault, PassOnRefused, PlaceRef, Reach, Stepping, TakeArc, Timing,
};

/// How a function writes.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Write {
    /// A new token, put in.
    Put,
    /// A token the firing took, moved in.
    PutLent,
}

const WRITES: [Write; 2] = [Write::Put, Write::PutLent];

/// A weight whose key is not finite, and one whose key function panics.
const BAD: [f64; 2] = [f64::NAN, -1.0];

/// Nothing on the scales.
const NONE: [f64; 0] = [];

fn weighed(weight: &f64) -> f64 {
    assert!(*weight >= 0.0 || weight.is_nan(), "no weight is below 0");
    *weight
}

/// What the scales take: no more than two, by their capacity or by the most
/// of the reach.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Most {
    None,
    Capacity,
    Reach,
}

struct Making {
    write: Write,
    /// The weights a bad try writes, after a lawful one where it puts.
    weights: Vec<f64>,
    most: Most,
    /// Whether the function hands the refusal back as its error.
    lets_go_on: bool,
    tries: u32,
    /// How many tries write them; one after them writes the lawful alone.
    bad: u32,
}

impl Making {
    fn of(write: Write, weights: &[f64]) -> Making {
        Making {
            write,
            weights: weights.to_vec(),
            most: Most::None,
            lets_go_on: false,
            tries: 1,
            bad: 1,
        }
    }
}

/// `Weigh` takes the shed and the weights, writes on its tries up to the
/// `bad`th, and passes the shed on; and what it met, what its net told of
/// failed tries, and how often each key was asked.
struct Yard {
    net: Net,
    met: Arc<Mutex<Vec<String>>>,
    told: Arc<Mutex<Vec<(FailureKind, u32, String)>>>,
    asked: Arc<AtomicU32>,
}

impl Yard {
    fn new(making: Making) -> Yard {
        let asked = Arc::new(AtomicU32::new(0));
        let asks = Arc::clone(&asked);
        let mut b = NetBuilder::new();
        let scales = b.place::<f64>("Scales");
        b.port(scales);
        b.key(scales, "weight", move |weight: &f64| {
            asks.fetch_add(1, Ordering::SeqCst);
            weighed(weight)
        });
        if making.most == Most::Capacity {
            b.capacity(scales, 2);
        }
        let shed = b.build().unwrap();

        let mut b = NetBuilder::new();
        b.exposed();
        let sheds = b.place_nested::<Net>("Sheds");
        b.stepping(sheds, Stepping::Passive);
        b.seed(sheds, [shed]);
        let weights = b.place::<f64>("Weights");
        b.seed(weights, making.weights.iter().copied());
        let (met, tries) = (Arc::<Mutex<Vec<String>>>::default(), AtomicU32::new(0));
        let count = u32::try_from(making.weights.len()).unwrap();
        let mut reach = Reach::new("Scales");
        if making.write == Write::PutLent {
            // Any number of them, so that a try may move none in.
            reach = reach.passing_on("weights").at_least(0).at_most(count);
        }
        if making.most != Most::None {
            let taken = making.write == Write::PutLent;
            reach = reach.at_most(if taken { count.min(2) } else { 2 });
        }
        let meets = Arc::clone(&met);
        let (write, bad) = (making.write, making.bad);
        let weigh = move |shed: Lent<Net>, weights: Vec<Lent<f64>>| {
            let scales: PlaceRef<f64> = shed.net().place_ref("Scales").expect("a port");
            let is_bad = tries.fetch_add(1, Ordering::SeqCst) < bad;
            if write == Write::Put {
                shed.net().put(scales, 0.5).expect("a lawful weight");
            }
            for weight in weights {
                if !is_bad {
                    continue;
                }
                let written = match write {
                    Write::Put => shed.net().put(scales, *weight),
                    Write::PutLent => shed.net().put_lent(scales, weight),
                };
                if let Err(refused) = written {
                    meets.lock().unwrap().push(refused.to_string());
                    if making.lets_go_on {
                        return Err(refused);
                    }
                }
            }
            Ok((shed.pass_on(),))
        };
        let mut weigh = b.transition(
            "Weigh",
            (
                TakeArc::new(sheds).reaching([reach]).named("shed"),
                TakeArc::new(weights).list_of(count).named("weights"),
            ),
            (sheds.named("out").passing_on("shed"),),
            weigh,
        );
        weigh.inline();
        if making.tries > 1 {
            weigh
                .tries(making.tries)
                .wait_between_tries(Timing::after(Duration::ZERO));
        }
        let mut net = b.build().unwrap();
        let told = Arc::<Mutex<Vec<_>>>::default();
        let hears = Arc::clone(&told);
        net.observe(move |event, _, _| {
            if let Event::TryFailed {
                kind,
                try_number,
                error,
                ..
            } = event
            {
                let failed = (*kind, *try_number, error.to_string());
                hears.lock().unwrap().push(failed);
            }
        });
        Yard {
            net,
            met,
            told,
            asked,
        }
    }

    fn fire(&mut self) -> Firing {
        let weigh = self.net.transition_named("Weigh").unwrap();
        self.net.fire(weigh).unwrap().expect("named")
    }

    /// What rests on the scales of the shed, back in its place or landed there.
    fn scales(&self) -> Vec<f64> {
        let sheds = self.net.place_named("Sheds").unwrap();
        let (token, _) = self.net.tokens(sheds).next().expect("the shed");
        let shed = self.net.nested(sheds, token).unwrap()[0].1;
        let scales = shed.place_named("Scales").unwrap();
        let weights = shed.tokens(scales);
        weights.map(|(_, it)| *it.downcast_ref().unwrap()).collect()
    }
}

/// Checks that `refused` is of the key, for the fault `weight` has.
fn is_of_the_key(refused: &KeyRefused, weight: f64, case: &str) {
    assert_eq!((refused.name.as_str(), refused.key), ("Scales", "weight"));
    match &refused.why {
        KeyFault::NotFinite(_) => assert!(weight.is_nan(), "{case}"),
        KeyFault::Panicked(said) => assert_eq!(said, "no weight is below 0", "{case}"),
        other => panic!("{case}: {other:?}"),
    }
}

/// Caught or let go on, alone, after a lawful one, or past what the place or
/// the reach takes, where the key's refusal is the one met.
#[test]
fn the_try_fails_and_lands_nothing() {
    for write in WRITES {
        for bad in BAD {
            let sets = [vec![bad], vec![1.0, bad], vec![bad; 3]];
            for (weights, most) in sets.into_iter().zip([Most::None, Most::None, Most::Reach]) {
                for most in [most, Most::Capacity] {
                    for lets_go_on in [false, true] {
                        let case = format!("{write:?} {weights:?}, {most:?}, {lets_go_on}");
                        let mut yard = Yard::new(Making {
                            most,
                            lets_go_on,
                            ..Making::of(write, &weights)
                        });
                        let fired = yard.fire();
                        let failed = fired.outcome().and_then(|it| it.failure()).expect(&case);
                        assert_eq!(failed.kind, FailureKind::TransitionFunction, "{case}");
                        let Some(NetError::KeyRefused { refused, .. }) =
                            failed.error.downcast_ref()
                        else {
                            panic!("{case}: {}", failed.error);
                        };
                        is_of_the_key(refused, bad, &case);
                        assert_eq!(yard.met.lock().unwrap()[0], failed.error.to_string());
                        assert_eq!(yard.scales(), NONE, "{case}");
                    }
                }
            }
        }
    }
}

/// Past the most a place or the reach takes, a put is still refused, for its
/// key where that cannot be read, and else for the most.
#[test]
fn one_past_the_most_whose_key_fails_is_refused_for_the_key() {
    for (most, bad) in [(Most::Reach, true), (Most::Reach, false)]
        .into_iter()
        .chain([(Most::Capacity, true), (Most::Capacity, false)])
    {
        let last = if bad { f64::NAN } else { 3.0 };
        // The lawful one fills the first room, and 1 the second.
        let mut yard = Yard::new(Making {
            most,
            ..Making::of(Write::Put, &[1.0, last])
        });
        let fired = yard.fire();
        let failed = fired.outcome().and_then(|it| it.failure()).expect("fails");
        assert_eq!(failed.kind, FailureKind::TransitionFunction);
        let refused = failed.error.downcast_ref::<NetError>();
        assert_eq!(
            matches!(refused, Some(NetError::KeyRefused { .. })),
            bad,
            "{most:?}: {refused:?}"
        );
        assert_eq!(yard.scales(), NONE);
    }
}

/// The first try is refused, and the second writes the lawful weight alone.
#[test]
fn it_is_tried_again_where_tries_are_left() {
    for write in WRITES {
        for bad in BAD {
            let mut yard = Yard::new(Making {
                tries: 2,
                ..Making::of(write, &[bad])
            });
            let fired = yard.fire();
            let failure = fired.outcome().and_then(|it| it.failure());
            let told = yard.told.lock().unwrap().clone();
            let [(kind, number, error)] = &told[..] else {
                panic!("{write:?}: {told:?}, {failure:?}");
            };
            assert_eq!((*kind, *number), (FailureKind::TransitionFunction, 1));
            assert!(error.contains("weight"), "{error}");
            assert!(failure.is_none(), "{failure:?}");
            // A second try of `PutLent` moves no weight in, as it may.
            let lawful = [0.5];
            assert_eq!(
                yard.scales(),
                lawful[usize::from(write == Write::PutLent)..]
            );
        }
    }
}

#[test]
fn its_last_try_fails_the_firing() {
    let mut yard = Yard::new(Making {
        tries: 2,
        bad: 2,
        ..Making::of(Write::Put, &[f64::NAN])
    });
    let fired = yard.fire();
    assert!(fired.outcome().is_some_and(|it| it.failure().is_some()));
    assert_eq!(yard.scales(), NONE);
    assert_eq!(yard.told.lock().unwrap().len(), 1);
}

/// Each key once, as the token is written, and not again as it lands.
#[test]
fn a_lawful_write_asks_each_key_once() {
    for write in WRITES {
        let mut yard = Yard::new(Making::of(write, &[1.0, 2.0]));
        assert!(
            yard.fire()
                .outcome()
                .is_some_and(petritype::Outcome::landed)
        );
        let (landed, times) = match write {
            Write::Put => (vec![0.5, 1.0, 2.0], 3),
            Write::PutLent => (vec![1.0, 2.0], 2),
        };
        assert_eq!(yard.scales(), landed, "{write:?}");
        assert_eq!(yard.asked.load(Ordering::SeqCst), times, "{write:?}");
    }
}

/// A net the function built is its own, and so is what that refuses.
#[test]
fn a_refused_put_into_a_net_the_function_built_is_its_own_to_handle() {
    let mut b = NetBuilder::new();
    let turns = b.place::<u32>("Turns");
    b.seed(turns, [1]);
    let made = b.place_nested::<Net>("Made");
    b.stepping(made, Stepping::Passive);
    b.transition(
        "Make",
        (TakeArc::new(turns).named("turn"),),
        (made.named("shed"),),
        |_: Lent<u32>| {
            let mut b = NetBuilder::new();
            let scales = b.place::<f64>("Scales");
            b.port(scales);
            b.key(scales, "weight", weighed);
            let mut shed = b.build().unwrap();
            for bad in BAD {
                let refused = shed.try_put(scales, bad);
                assert!(matches!(refused, Err(NetError::KeyRefused { .. })));
            }
            shed.try_put(scales, 2.0).unwrap();
            (shed,)
        },
    )
    .inline();
    let mut net = b.build().unwrap();
    let make = net.transition_named("Make").unwrap();
    let fired = net.fire(make).unwrap().expect("named");
    assert!(fired.outcome().is_some_and(petritype::Outcome::landed));
    let (token, _) = net.tokens(made.id()).next().expect("the shed made");
    let shed = net.nested(made.id(), token).unwrap()[0].1;
    assert_eq!(shed.count(shed.place_named("Scales").unwrap()), 1);
}

/// The function goes on past its firing's deadline, which no call has
/// noticed: the firing fails by the deadline alone.
#[test]
fn one_past_its_deadline_is_told_by_that_alone() {
    let nine = SystemTime::UNIX_EPOCH + Duration::from_secs(1_797_066_000);
    let hand = ManualTime::new(nine);
    let mut b = NetBuilder::new();
    let scales = b.place::<f64>("Scales");
    b.port(scales);
    b.key(scales, "weight", weighed);
    let shed = b.build().unwrap();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine).rate(1.0).source(hand.clone()));
    let sheds = b.place_nested::<Net>("Sheds");
    b.stepping(sheds, Stepping::Passive);
    b.seed(sheds, [shed]);
    b.transition(
        "Weigh",
        (TakeArc::new(sheds).reaching(["Scales"]).named("shed"),),
        (),
        move |shed: Lent<Net>| {
            hand.move_on(Duration::from_secs(120));
            let scales: PlaceRef<f64> = shed.net().place_ref("Scales").unwrap();
            assert!(shed.net().put(scales, f64::NAN).is_err());
        },
    )
    .inline()
    .net_time_deadline(Timing::after(Duration::from_secs(60)));
    let mut net = b.build().unwrap();
    let weigh = net.transition_named("Weigh").unwrap();
    let fired = net.fire(weigh).unwrap().expect("named");
    let failed = fired.outcome().and_then(|it| it.failure()).expect("late");
    assert_eq!(failed.kind, FailureKind::DeadlinePassed);
    assert!(failed.later.is_none(), "{:?}", failed.later);
}

/// A stand-in is no net to ask a key of: put into a port, it fails the firing
/// as it lands, for what it is, its key asked nothing.
#[test]
fn a_stand_in_is_asked_no_key() {
    let mut b = NetBuilder::new();
    let lot = b.place_nested::<Net>("Lot");
    b.port(lot);
    b.key(lot, "cars", |car: &Net| -> i64 {
        panic!("asked of {:?}", car.id())
    });
    let garage = b.build().unwrap();
    let mut b = NetBuilder::new();
    let garages = b.place_nested::<Net>("Garages");
    b.stepping(garages, Stepping::Passive);
    b.seed(garages, [garage]);
    b.transition(
        "Park",
        (TakeArc::new(garages).reaching(["Lot"]).named("garage"),),
        (garages.named("out").passing_on("garage"),),
        |garage: Lent<Net>| {
            let lot: PlaceRef<Net> = garage.net().place_ref("Lot").unwrap();
            assert!(garage.net().put(lot, Net::stand_in()).is_ok());
            (garage.pass_on(),)
        },
    )
    .inline();
    let mut net = b.build().unwrap();
    let park = net.transition_named("Park").unwrap();
    let fired = net.fire(park).unwrap().expect("named");
    let failed = fired.outcome().and_then(|it| it.failure()).expect("fails");
    assert_eq!(failed.kind, FailureKind::Unplaced);
    let refused = failed.error.downcast_ref::<PassOnRefused>();
    assert_eq!(refused.map(|it| &it.why), Some(&PassOnFault::StandIn));
}
