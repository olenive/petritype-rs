//! The key `quiescent` of a token that carries nets
//! (`rules/nets-inside-nets.md` 24): what it means, who reads it, how an
//! answer that read it follows every change, and what a failure inside makes
//! of it. The net is a scrapyard, whose `Crush` takes a car whose net is
//! quiescent. The clock is simulated and stands still, and functions wait at
//! gates: nothing here waits by time.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use petritype::drivers::{self, Limits, Mode};
use petritype::timing::Timing;
use petritype::{
    BuildError, Clock, ExternalState, Filter, Firing, Guard, GuardRefusal, InhibitorArc, KeyInfo,
    KeyKind, KeyValue, Lent, Net, NetBuilder, NetError, NotEnabledReason, Outcome, Parameter,
    PathStep, PlaceId, PlaceRef, Query, ReadArc, ResetArc, Stepping, SurveyArc, TakeArc, TokenId,
    TransitionBuilder,
};

use crate::support;
use support::gate::{Gate, Returns};

fn nine() -> std::time::SystemTime {
    std::time::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

/// A builder of a net on a clock that stands still.
fn still() -> NetBuilder {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()).rate(0.0));
    b
}

/// A car: `Oil` with `oil` tokens, and `Drain oil`, which takes one, passes
/// `gate` and is declared further by `declare`.
fn car_with(oil: u32, gate: &Gate, declare: impl FnOnce(&mut TransitionBuilder<'_>)) -> Net {
    let mut b = still();
    let tank = b.place::<u32>("Oil");
    b.port(tank);
    b.seed(tank, 0..oil);
    let gate = gate.clone();
    let mut drain = b.transition(
        "Drain oil",
        (TakeArc::new(tank).named("oil"),),
        (),
        move |_: Lent<u32>| gate.pass(),
    );
    declare(&mut drain);
    b.build().unwrap()
}

/// A car whose `Drain oil` runs inline.
fn car(oil: u32) -> Net {
    car_with(oil, &Gate::opened(), |drain| {
        drain.inline();
    })
}

fn quiescent() -> Filter {
    Filter::equal("quiescent", true)
}

/// The scrapyard: `Cars`, whose nets take turns, and `Crush`, whose arc has
/// `filter`.
fn yard_with(
    cars: Vec<Net>,
    filter: Option<Filter>,
    declare: impl FnOnce(&mut NetBuilder, PlaceRef<Net>),
) -> Net {
    let mut b = still();
    b.exposed();
    let place = b.place_nested::<Net>("Cars");
    b.stepping(place, Stepping::TakeTurns);
    b.seed(place, cars);
    let mut arc = TakeArc::new(place);
    if let Some(filter) = filter {
        arc = arc.filter(filter);
    }
    b.transition("Crush", (arc.named("car"),), (), |_: Lent<Net>| ())
        .inline();
    declare(&mut b, place);
    b.build().unwrap()
}

fn yard(cars: Vec<Net>) -> Net {
    yard_with(cars, Some(quiescent()), |_, _| {})
}

fn place(net: &Net, name: &str) -> PlaceId {
    net.place_named(name).unwrap()
}

fn ids(net: &Net, name: &str) -> Vec<TokenId> {
    net.tokens(place(net, name)).map(|(id, _)| id).collect()
}

/// Calls `f` with the net that token `nth` of `name` carries.
fn at<R>(net: &mut Net, (name, nth): (&str, usize), f: impl FnOnce(&mut Net) -> R) -> R {
    let token = ids(net, name)[nth];
    let on = place(net, name);
    net.nested_scope(on, token, |nets| f(nets[0].1)).unwrap()
}

/// The key of each token of `name`, oldest first, by a query.
fn keys(net: &Net, name: &str) -> Vec<bool> {
    let on = place(net, name);
    let truly = Query::new().in_places([on]).with_filter(quiescent());
    let found = net.query_ids(&truly).unwrap();
    ids(net, name)
        .into_iter()
        .map(|id| found.contains(&(on, id)))
        .collect()
}

fn try_fire(net: &mut Net, name: &str) -> Result<Firing, NetError> {
    let transition = net.transition_named(name).unwrap();
    net.fire(transition).map(|fired| fired.expect("named"))
}

fn fire(net: &mut Net, name: &str) -> Firing {
    try_fire(net, name).unwrap()
}

/// Whether `Crush` can fire, by the answer the net keeps.
fn crushes(net: &Net) -> bool {
    net.firable()
        .unwrap()
        .contains(&net.transition_named("Crush").unwrap())
}

fn run(net: &mut Net) -> drivers::RunSummary {
    drivers::run(net, Mode::Sequential, Limits::default()).unwrap()
}

/// `Drain oil` of the first car, abandoned at `gate` while its failure at its
/// deadline switched it off: the clock stands at the deadline after.
fn abandon(gate: &Gate) -> Net {
    let held = car_with(1, gate, |drain| {
        drain
            .net_time_deadline(Timing::after(Duration::from_secs(60)))
            .switched_off_when_failed(true);
    });
    let mut net = yard(vec![held]);
    let firing = at(&mut net, ("Cars", 0), |car| fire(car, "Drain oil"));
    gate.arrivals(1);
    net.advance().unwrap();
    net.catch_up().unwrap();
    assert!(matches!(firing.outcome(), Some(Outcome::Failed { .. })));
    let car = net
        .nested(place(&net, "Cars"), ids(&net, "Cars")[0])
        .unwrap();
    assert_eq!(car[0].1.abandoned().len(), 1);
    assert!(car[0].1.enabled().is_empty(), "switched off by its failure");
    net
}

#[test]
fn a_net_with_an_enabled_transition_is_not_quiescent() {
    let net = yard(vec![car(1), car(0)]);
    assert_eq!(keys(&net, "Cars"), [false, true]);
    assert!(!car(1).is_quiescent_deep());
    assert!(car(0).is_quiescent_deep());
}

#[test]
fn a_firing_under_way_keeps_its_net_from_being_quiescent() {
    let gate = Gate::new();
    // In flight at a gate.
    let mut net = yard(vec![car_with(1, &gate, |_| {})]);
    let firing = at(&mut net, ("Cars", 0), |car| fire(car, "Drain oil"));
    assert_eq!(keys(&net, "Cars"), [false], "in flight");
    gate.open();
    net.wait(&[firing]).unwrap();
    assert_eq!(keys(&net, "Cars"), [true]);

    // Reserved.
    let waits = car_with(1, &gate, |drain| {
        drain.waits_for_launch();
    });
    let mut net = yard(vec![waits]);
    at(&mut net, ("Cars", 0), |car| {
        assert!(fire(car, "Drain oil").is_reserved());
        assert!(car.enabled().is_empty());
        assert!(!car.is_quiescent_deep());
    });
    assert_eq!(keys(&net, "Cars"), [false], "reserved");

    // Between tries.
    let mut b = still();
    let tank = b.place::<u32>("Oil");
    b.seed(tank, [1]);
    b.transition(
        "Drain oil",
        (TakeArc::new(tank).named("oil"),),
        (),
        |_: Lent<u32>| -> () { panic!("the plug is stuck") },
    )
    .inline()
    .tries(2)
    .wait_between_tries(Timing::after(Duration::from_secs(60)));
    let mut net = yard(vec![b.build().unwrap()]);
    at(&mut net, ("Cars", 0), |car| {
        assert!(fire(car, "Drain oil").outcome().is_none());
        assert_eq!(car.in_flight_summary().between_tries, 1);
        assert!(!car.is_quiescent_deep());
    });
    assert_eq!(keys(&net, "Cars"), [false], "between tries");

    // Its function abandoned.
    let gate = Gate::new();
    let net = abandon(&gate);
    assert_eq!(keys(&net, "Cars"), [false], "abandoned");
    assert!(!net.is_quiescent_deep());
    gate.open();
}

#[test]
fn the_key_turns_true_as_an_abandoned_function_returns() {
    let gate = Gate::new();
    let mut net = abandon(&gate);
    let returns = Returns::of(&mut net);
    assert!(!crushes(&net));
    gate.open();
    returns.next();
    assert_eq!(keys(&net, "Cars"), [false], "the net has not heard it yet");
    net.catch_up().unwrap();
    assert_eq!(keys(&net, "Cars"), [true]);
    assert!(crushes(&net));
    assert_eq!(run(&mut net).counts.landed, 1);
    assert_eq!(net.count(place(&net, "Cars")), 0);
}

#[test]
fn an_enabled_timed_transition_keeps_its_net_from_being_quiescent() {
    let timed = |oil| {
        car_with(oil, &Gate::opened(), |drain| {
            drain
                .inline()
                .timing(Timing::after(Duration::from_secs(600)));
        })
    };
    let net = yard(vec![timed(1), timed(0)]);
    assert_eq!(keys(&net, "Cars"), [false, true]);
    assert!(!timed(1).is_quiescent_deep());
}

#[test]
fn a_transition_that_is_switched_off_does_not_count() {
    let mut net = yard(vec![car(1)]);
    let mut switch = |on: bool| {
        at(&mut net, ("Cars", 0), |car| {
            let drain = car.transition_named("Drain oil").unwrap();
            match on {
                true => car.switch_on(drain).unwrap(),
                false => car.switch_off(drain).unwrap(),
            }
        });
        (keys(&net, "Cars"), crushes(&net))
    };
    assert_eq!(switch(false), (vec![true], true));
    assert_eq!(switch(true), (vec![false], false));
    assert_eq!(switch(false), (vec![true], true));
}

/// A net that carries `inner` in the place `Trailers`, with the rule
/// `stepping`, and nothing of its own to do.
fn towing(inner: Net, stepping: Stepping) -> Net {
    let mut b = still();
    b.exposed();
    let trailers = b.place_nested::<Net>("Trailers");
    b.stepping(trailers, stepping);
    b.seed(trailers, [inner]);
    b.build().unwrap()
}

#[test]
fn an_enabled_transition_in_a_driven_place_does_not_count() {
    let gate = Gate::new();
    let mut net = yard(vec![car_with(1, &gate, |_| {})]);
    net.set_stepping(place(&net, "Cars"), Stepping::Passive)
        .unwrap();
    assert_eq!(keys(&net, "Cars"), [true]);
    assert!(crushes(&net));
    let firing = at(&mut net, ("Cars", 0), |car| fire(car, "Drain oil"));
    assert_eq!(keys(&net, "Cars"), [false]);
    assert!(!crushes(&net));
    gate.open();
    net.wait(&[firing]).unwrap();
    assert_eq!(keys(&net, "Cars"), [true]);

    // The same for a trailer in a passive place of the car.
    let gate = Gate::new();
    let trailer = car_with(1, &gate, |_| {});
    let mut net = yard(vec![towing(trailer, Stepping::Passive)]);
    assert_eq!(keys(&net, "Cars"), [true]);
    let firing = at(&mut net, ("Cars", 0), |car| {
        assert!(car.is_quiescent_deep());
        let firing = at(car, ("Trailers", 0), |trailer| fire(trailer, "Drain oil"));
        assert!(!car.is_quiescent_deep(), "what the program launched counts");
        firing
    });
    assert_eq!(keys(&net, "Cars"), [false]);
    gate.open();
    net.wait(&[firing]).unwrap();
    assert_eq!(keys(&net, "Cars"), [true]);
}

/// The key is judged from the place in which the token stands and the places
/// deeper down, so a passive place further out changes nothing for a token
/// inside, and counts for the token that stands in it.
#[test]
fn a_passive_place_further_out_does_not_change_the_key() {
    let mut b = still();
    b.exposed();
    let yards = b.place_nested::<Net>("Yards");
    b.stepping(yards, Stepping::Passive);
    // `Crush` finds no quiescent car, and a gate is enabled in the yard.
    let inner = yard_with(vec![car(1)], Some(quiescent()), |b, _| {
        b.transition("Open the gate", (), (), || ()).inline();
    });
    b.seed(yards, [inner]);
    let mut town = b.build().unwrap();
    assert_eq!(keys(&town, "Yards"), [true]);
    assert!(town.is_quiescent_deep());
    at(&mut town, ("Yards", 0), |yard| {
        assert_eq!(keys(yard, "Cars"), [false]);
        assert!(!crushes(yard));
        assert!(!yard.is_quiescent_deep(), "judged from the yard inward");
    });
    // The same read without a scope, through the town.
    let inside = town.nested(yards.id(), ids(&town, "Yards")[0]).unwrap();
    assert_eq!(keys(inside[0].1, "Cars"), [false]);
}

#[test]
fn the_key_follows_a_place_that_changes_its_stepping_rule() {
    let mut net = yard(vec![car(1)]);
    let cars = place(&net, "Cars");
    for _ in 0..2 {
        assert_eq!((keys(&net, "Cars"), crushes(&net)), (vec![false], false));
        net.set_stepping(cars, Stepping::Passive).unwrap();
        assert_eq!((keys(&net, "Cars"), crushes(&net)), (vec![true], true));
        net.set_stepping(cars, Stepping::TakeTurns).unwrap();
    }

    let mut net = yard(vec![towing(car(1), Stepping::TakeTurns)]);
    let set = |net: &mut Net, stepping| {
        at(net, ("Cars", 0), |car| {
            let trailers = place(car, "Trailers");
            car.set_stepping(trailers, stepping).unwrap();
        });
    };
    for _ in 0..2 {
        assert_eq!((keys(&net, "Cars"), crushes(&net)), (vec![false], false));
        set(&mut net, Stepping::Passive);
        assert_eq!((keys(&net, "Cars"), crushes(&net)), (vec![true], true));
        set(&mut net, Stepping::OuterFirst);
    }
}

#[test]
fn a_net_deeper_down_counts() {
    let net = yard(vec![
        towing(car(1), Stepping::InnerFirst),
        towing(car(0), Stepping::InnerFirst),
    ]);
    assert_eq!(keys(&net, "Cars"), [false, true]);

    let with_subnet = |oil| {
        let mut b = still();
        b.subnet_place("Engine", car(oil));
        b.build().unwrap()
    };
    let mut net = yard(vec![with_subnet(1), with_subnet(0)]);
    assert_eq!(keys(&net, "Cars"), [false, true]);
    // A subnet's stepping rule that changes is heard two nets up.
    assert!(crushes(&net), "the younger");
    fire(&mut net, "Crush");
    assert!(!crushes(&net));
    at(&mut net, ("Cars", 0), |car| {
        let engine = place(car, "Engine");
        car.set_stepping(engine, Stepping::Passive).unwrap();
    });
    assert!(crushes(&net));
}

/// A token of the test's own that carries as many nets as it holds.
#[derive(Debug)]
struct Convoy(Vec<(&'static str, Net)>);

impl petritype::Nested for Convoy {
    fn nets(&self) -> Vec<(&str, &Net)> {
        self.0.iter().map(|(name, net)| (*name, net)).collect()
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        self.0.iter_mut().map(|(name, net)| (*name, net)).collect()
    }
}

#[test]
fn a_token_that_carries_several_nets_is_quiescent_when_all_are() {
    let mut b = still();
    let cars = b.place_nested::<Convoy>("Cars");
    b.stepping(cars, Stepping::TakeTurns);
    b.seed(
        cars,
        [
            Convoy(vec![("first", car(0)), ("second", car(1))]),
            Convoy(vec![("first", car(0)), ("second", car(0))]),
            Convoy(Vec::new()),
            Convoy(vec![("first", broken(false)), ("second", car(0))]),
        ],
    );
    let net = b.build().unwrap();
    assert_eq!(keys(&net, "Cars"), [false, true, true, false]);
}

#[test]
fn a_transition_takes_the_oldest_quiescent_token() {
    type Way = fn(&mut Net);
    let ways: [(&str, Way); 5] = [
        ("a fire that leaves the choice to the net", |net| {
            assert!(net.fire(None).unwrap().is_some());
        }),
        ("a fire by name", |net| {
            fire(net, "Crush");
        }),
        ("a step", |net| {
            assert_eq!(net.step().unwrap().len(), 1);
        }),
        ("a sequential run", |net| {
            let limits = Limits {
                stop_after_n_firings: Some(1),
                ..Limits::default()
            };
            drivers::run(net, Mode::Sequential, limits).unwrap();
        }),
        ("a concurrent run", |net| {
            let limits = Limits {
                stop_after_n_firings: Some(1),
                ..Limits::default()
            };
            drivers::run(net, Mode::Concurrent, limits).unwrap();
        }),
    ];
    for (what, crush) in ways {
        let gate = Gate::new();
        let mut net = yard(vec![car_with(1, &gate, |_| {}), car(0)]);
        let [older, younger] = ids(&net, "Cars")[..] else {
            panic!("two cars")
        };
        let firing = at(&mut net, ("Cars", 0), |car| fire(car, "Drain oil"));
        gate.arrivals(1);
        assert_eq!(ids(&net, "Cars"), [older, younger]);
        // A run waits for the function of the older car as it ends, so the
        // gate opens once `Crush` has taken the younger.
        let opens = gate.clone();
        let took = Arc::new(AtomicU32::new(0));
        let told = Arc::clone(&took);
        net.observe(move |event, _, _| {
            if matches!(event, petritype::Event::Launched { .. })
                && told.fetch_add(1, Ordering::SeqCst) == 0
            {
                opens.open();
            }
        });
        crush(&mut net);
        assert_eq!(ids(&net, "Cars"), [older], "{what}");
        gate.open();
        net.wait(&[firing]).unwrap();
        crush(&mut net);
        assert!(ids(&net, "Cars").is_empty(), "{what}");
    }
}

/// A car whose guard of `Drain oil` counts its calls and answers `says`.
fn counted(calls: &Arc<AtomicU32>, says: &Arc<AtomicBool>, external: bool) -> Net {
    let (calls, says) = (Arc::clone(calls), Arc::clone(says));
    car_with(1, &Gate::opened(), |drain| {
        drain
            .inline()
            .guard(Guard::function("warm", ("oil",), move |_: &u32| {
                calls.fetch_add(1, Ordering::SeqCst);
                says.load(Ordering::SeqCst)
            }));
        if external {
            drain.reads_external_state(ExternalState::new());
        }
    })
}

#[test]
fn the_key_is_not_worked_out_where_nothing_reads_it() {
    // Outside the turns of the yard, only the key would ask the guard.
    let calls = Arc::new(AtomicU32::new(0));
    let says = Arc::new(AtomicBool::new(false));
    let mut net = yard_with(vec![counted(&calls, &says, false)], None, |b, cars| {
        b.stepping(cars, Stepping::OuterFirst);
        b.key(cars, "plate", |_: &Net| 7_i64);
    });
    net.check_kept_answers(false);
    calls.store(0, Ordering::SeqCst);
    let query = Query::new().with_filter(Filter::equal("plate", 7));
    assert_eq!(net.query(&query).unwrap().len(), 1);
    let cars = place(&net, "Cars");
    let id = ids(&net, "Cars")[0];
    assert_eq!(
        net.keys(cars, id).unwrap().names().collect::<Vec<_>>(),
        ["plate"]
    );
    net.transition_statuses();
    assert_eq!(net.enabled().len(), 1);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    net.set_stepping(cars, Stepping::Passive).unwrap();
    assert_eq!(net.step().unwrap().len(), 1);
    assert_eq!(calls.load(Ordering::SeqCst), 0);
}

#[test]
fn a_state_shows_the_key_only_where_an_arc_filters_on_it() {
    let net = yard_with(vec![car(1)], Some(quiescent()), |b, cars| {
        b.key(cars, "plate", |_: &Net| 7_i64);
        let sold = b.place_nested::<Net>("Sold");
        b.seed(sold, [car(1)]);
    });
    let names = |name: &str| {
        let (_, info) = net.places().find(|(_, info)| info.name == name).unwrap();
        info.keys
            .iter()
            .map(|key: &KeyInfo| (key.name, key.kind, key.optional))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        names("Cars"),
        [
            ("plate", KeyKind::Int, false),
            ("quiescent", KeyKind::Bool, false)
        ]
    );
    assert!(names("Sold").is_empty());
    let read = |name: &str| net.keys(place(&net, name), ids(&net, name)[0]);
    let shown = read("Cars").unwrap();
    assert_eq!(
        shown.iter().collect::<Vec<_>>(),
        [
            ("plate", &KeyValue::from(7)),
            ("quiescent", &KeyValue::from(false))
        ]
    );
    assert_eq!(read("Sold"), None);
    let everywhere = net.query(&Query::new()).unwrap();
    assert_eq!(everywhere[0].keys, shown);
    assert!(everywhere[1].keys.is_empty());
}

#[test]
fn a_query_reads_the_key_at_any_place_that_holds_nets() {
    let net = yard_with(vec![car(1), car(0)], None, |b, _| {
        let sold = b.place_nested::<Net>("Sold");
        b.seed(sold, [car(0)]);
        let tyres = b.place::<u32>("Tyres");
        b.seed(tyres, [1]);
        // A place that holds no nets may have a key of that name of its own.
        let radios = b.place::<u32>("Radios");
        b.key(radios, "quiescent", |radio: &u32| i64::from(*radio));
        b.seed(radios, [3]);
    });
    let cars = ids(&net, "Cars");
    let asked = |query: Query| net.query_ids(&query).unwrap();
    assert_eq!(
        asked(
            Query::new()
                .in_places([place(&net, "Cars")])
                .with_filter(quiescent())
        ),
        [(place(&net, "Cars"), cars[1])]
    );
    let places = Query::new().in_places([place(&net, "Cars"), place(&net, "Sold")]);
    let sold = ids(&net, "Sold")[0];
    assert_eq!(
        asked(places.with_filter(Filter::present("quiescent"))).len(),
        3
    );
    assert!(asked(Query::new().with_filter(Filter::absent("quiescent"))).is_empty());
    let radio = net.query_ids(
        &Query::new()
            .in_places([place(&net, "Radios")])
            .with_filter(Filter::equal("quiescent", 3)),
    );
    assert_eq!(radio.unwrap().len(), 1);
    assert_eq!(
        net.first_match(place(&net, "Cars"), &quiescent()).unwrap(),
        Some(cars[1])
    );
    let one = Query::new().with_filter(quiescent());
    let one = one.in_places([
        place(&net, "Cars"),
        place(&net, "Sold"),
        place(&net, "Tyres"),
    ]);
    assert!(!net.matches(&one, place(&net, "Cars"), cars[0]).unwrap());
    assert!(net.matches(&one, place(&net, "Sold"), sold).unwrap());
    assert!(
        !net.matches(&one, place(&net, "Tyres"), ids(&net, "Tyres")[0])
            .unwrap()
    );
    let nested = [place(&net, "Cars"), place(&net, "Sold")];
    assert_eq!(
        net.distinct_values("quiescent", Some(&nested)),
        [KeyValue::from(false), KeyValue::from(true)]
    );
    assert_eq!(
        net.distinct_values("quiescent", None),
        [
            KeyValue::from(false),
            KeyValue::from(true),
            KeyValue::from(3)
        ]
    );
}

#[test]
fn a_key_that_rests_on_external_state_is_asked_again_in_each_piece_of_work() {
    let calls = Arc::new(AtomicU32::new(0));
    let says = Arc::new(AtomicBool::new(true));
    let mut net = yard(vec![counted(&calls, &says, true)]);
    net.check_kept_answers(false);
    assert!(!crushes(&net));
    says.store(false, Ordering::SeqCst);
    calls.store(0, Ordering::SeqCst);
    assert!(crushes(&net), "the next piece of work hears it");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    calls.store(0, Ordering::SeqCst);
    {
        let _work = net.piece_of_work();
        assert!(crushes(&net));
        assert_eq!(keys(&net, "Cars"), [true]);

        assert_eq!(calls.load(Ordering::SeqCst), 1, "once in one piece of work");
    }
    let token = ids(&net, "Cars")[0];
    for quiescent in [true, false, true] {
        says.store(!quiescent, Ordering::SeqCst);
        let shown = net.keys(place(&net, "Cars"), token).unwrap();
        assert_eq!(shown.get("quiescent"), Some(&quiescent.into()));
    }
    says.store(true, Ordering::SeqCst);
    assert!(try_fire(&mut net, "Crush").is_err());
    says.store(false, Ordering::SeqCst);
    fire(&mut net, "Crush");
}

/// The round that finds nothing to launch, and the end that reads it, ask the
/// guard of a car once, whichever of the car and the yard comes first: the
/// yard's filter needs the answer, and so does the car's own choice.
#[test]
fn a_round_asks_a_function_that_reads_external_state_once() {
    for rule in [
        Stepping::InnerFirst,
        Stepping::TakeTurns,
        Stepping::OuterFirst,
    ] {
        for mode in [Mode::Sequential, Mode::Concurrent] {
            let calls = Arc::new(AtomicU32::new(0));
            let says = Arc::new(AtomicBool::new(false));
            let never = Filter::function("never", |_: &Net| false);
            let filter = Filter::all_of([quiescent(), never]);
            let cars = vec![counted(&calls, &says, true)];
            let mut net = yard_with(cars, Some(filter), |b, cars| {
                b.stepping(cars, rule);
            });
            net.check_kept_answers(false);
            calls.store(0, Ordering::SeqCst);
            let summary = drivers::run(&mut net, mode, Limits::default()).unwrap();
            assert_eq!(summary.counts.launched, 0);
            assert_eq!(calls.load(Ordering::SeqCst), 1, "{rule:?}, {mode:?}");
        }
    }
}

/// A timed `Crush` is noted enabled, and no longer, as the answer of a guard
/// inside that reads external state turns.
#[test]
fn a_timed_transition_follows_a_key_that_rests_on_external_state() {
    let calls = Arc::new(AtomicU32::new(0));
    let says = Arc::new(AtomicBool::new(true));
    let mut b = still();
    let cars = b.place_nested::<Net>("Cars");
    b.stepping(cars, Stepping::TakeTurns);
    b.seed(cars, [counted(&calls, &says, true)]);
    let crush = b
        .transition(
            "Crush",
            (TakeArc::new(cars).filter(quiescent()).named("car"),),
            (),
            |_: Lent<Net>| (),
        )
        .inline()
        .timing(Timing::after(Duration::from_secs(60)))
        .id();
    let net = b.build().unwrap();
    let due = |net: &Net| net.transition_status(crush).unwrap().due;
    assert_eq!(due(&net), None);
    says.store(false, Ordering::SeqCst);
    assert_eq!(due(&net), Some(nine() + Duration::from_secs(60)));
    assert!(net.waiting().is_some());
    says.store(true, Ordering::SeqCst);
    assert_eq!(due(&net), None);
}

const BROKEN: &str = "the clock on the wall is broken";

/// A car whose guard of `Drain oil` panics, with a second transition that is
/// enabled where `more`.
fn broken(more: bool) -> Net {
    let mut b = still();
    let tank = b.place::<u32>("Oil");
    b.seed(tank, [1]);
    b.transition(
        "Drain oil",
        (TakeArc::new(tank).named("oil"),),
        (),
        |_: Lent<u32>| (),
    )
    .inline()
    .guard(Guard::function("warm", ("oil",), |_: &u32| -> bool {
        panic!("{BROKEN}")
    }));
    if more {
        let seats = b.place::<u32>("Seats");
        b.seed(seats, [1]);
        b.transition(
            "Strip",
            (TakeArc::new(seats).named("seat"),),
            (),
            |_: Lent<u32>| (),
        )
        .inline();
    }
    b.build().unwrap()
}

#[test]
fn a_function_that_fails_inside_makes_the_key_false() {
    let mut net = yard(vec![broken(false), broken(true)]);
    assert_eq!(keys(&net, "Cars"), [false, false]);
    assert!(!broken(false).is_quiescent_deep());
    let crush = net.transition_named("Crush").unwrap();
    assert!(!net.transition_status(crush).unwrap().enabled);
    let shown = net.keys(place(&net, "Cars"), ids(&net, "Cars")[0]).unwrap();
    assert_eq!(shown.get("quiescent"), Some(&KeyValue::from(false)));
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&mut net)));
    let panic = panic.expect_err("the run meets the guard's own error");
    assert!(panic.downcast_ref::<String>().unwrap().contains(BROKEN));
}

/// A function that failed is asked again in the next piece of work, though
/// its transition does not declare that it reads external state.
#[test]
fn a_function_that_failed_inside_is_asked_again_in_the_next_piece_of_work() {
    let fails = Arc::new(AtomicBool::new(true));
    let broken = Arc::clone(&fails);
    let car = car_with(1, &Gate::opened(), |drain| {
        drain.inline().guard(Guard::function(
            "warm",
            ("oil",),
            move |_: &u32| match broken.load(Ordering::SeqCst) {
                true => panic!("{BROKEN}"),
                false => false,
            },
        ));
    });
    let mut net = yard(vec![car]);
    assert!(!crushes(&net));
    fails.store(false, Ordering::SeqCst);
    assert!(crushes(&net));
    fire(&mut net, "Crush");
}

#[test]
fn why_a_transition_is_not_enabled_names_a_failure_inside() {
    let told = |mut net: Net, depth: usize| {
        let crush = net.transition_named("Crush").unwrap();
        let cars = place(&net, "Cars");
        let token = *ids(&net, "Cars").last().unwrap();
        let status = net.transition_status(crush).unwrap();
        assert_eq!(net.transition_statuses()[crush.index() as usize], status);
        let failure = status.failure_inside.unwrap();
        assert_eq!((failure.token.place, failure.token.id), (cars, token));
        assert_eq!(failure.path.len(), depth);
        let own = PathStep::Token {
            place: cars,
            token,
            net: String::new(),
        };
        assert_eq!(failure.path[0], own);
        assert_eq!(failure.name, "Drain oil");
        assert_eq!(failure.error.message, BROKEN);
        let refused = try_fire(&mut net, "Crush").unwrap_err();
        let words = format!(
            "; key \"quiescent\" of token {token} at place \"Cars\" is false because transition \
             \"Drain oil\" in its net could not be judged: panicked: {BROKEN}"
        );
        assert!(refused.to_string().ends_with(&words), "{refused}");
        let NetError::NotEnabled { reason, .. } = refused else {
            panic!("not enabled")
        };
        let NotEnabledReason::FailureInside {
            reason,
            failure: said,
        } = *reason
        else {
            panic!("the failure inside")
        };
        assert_eq!((*reason, *said), (NotEnabledReason::NoBinding, failure));
    };
    // The first such token, behind a car refused for another cause.
    told(yard(vec![car(1), broken(false)]), 1);
    told(yard(vec![towing(broken(false), Stepping::InnerFirst)]), 2);

    // Another enabled transition keeps the car from being quiescent whatever
    // the guard says, so the failure is no reason.
    let net = yard(vec![broken(true)]);
    let crush = net.transition_named("Crush").unwrap();
    assert_eq!(net.transition_status(crush).unwrap().failure_inside, None);
    // A token refused by another part of the filter was not refused for it.
    let wanted = Filter::all_of([
        Filter::not_equal("quiescent", true),
        Filter::not_equal("plate", 7),
    ]);
    let net = yard_with(vec![broken(false)], Some(wanted), |b, cars| {
        b.key(cars, "plate", |_: &Net| 7_i64);
    });
    assert_eq!(net.transition_status(crush).unwrap().failure_inside, None);
}

/// The arc through which `Crush` of [`crushing`] meets its cars.
#[derive(Debug, Clone, Copy)]
enum Meets {
    /// Every car, and at least so many.
    Every(u32),
    /// Every car, and at least the parameter `least`, this many.
    EveryByParameter(u32),
    /// Every car, read, and at least so many.
    Reads(u32),
    /// None: a car the filter accepts holds `Crush` back.
    Inhibited,
}

/// A yard whose `Crush` takes a permit, and meets the cars through the arc
/// `meets` with a filter on `quiescent`. The first of its two arcs of tokens
/// is that of the cars.
fn crushing(meets: Meets, permits: usize) -> Net {
    let mut b = still();
    let cars = b.place_nested::<Net>("Cars");
    let permit = b.place_nested::<Net>("Permits");
    b.stepping(cars, Stepping::TakeTurns);
    b.seed(cars, [broken(false)]);
    b.seed(permit, (0..permits).map(|_| broken(false)));
    let permit = TakeArc::new(permit).filter(quiescent()).named("permit");
    let every = ResetArc::new(cars).filter(quiescent());
    match meets {
        Meets::Every(least) => {
            let every = every.at_least(least).named("cars");
            b.transition(
                "Crush",
                (every, permit),
                (),
                |_: Vec<Lent<Net>>, _: Lent<Net>| (),
            )
            .inline();
        }
        Meets::EveryByParameter(least) => {
            b.param("least", least);
            let every = every.at_least(Parameter::named("least")).named("cars");
            b.transition(
                "Crush",
                (every, permit),
                (),
                |_: Vec<Lent<Net>>, _: Lent<Net>| (),
            )
            .inline();
        }
        Meets::Reads(least) => {
            let every = SurveyArc::new(cars).filter(quiescent()).at_least(least);
            let every = every.named("cars");
            b.transition(
                "Crush",
                (every, permit),
                (),
                |_: Vec<&Net>, _: Lent<Net>| (),
            )
            .inline();
        }
        Meets::Inhibited => {
            b.transition("Crush", (permit,), (), |_: Lent<Net>| ())
                .inhibitor(InhibitorArc::new(cars).filter(quiescent()).named("cars"))
                .inline();
        }
    }
    b.build().unwrap()
}

/// An arc that needs no token, one of every token with no least or an
/// inhibitor arc, keeps its transition waiting for none that its filter
/// refuses, so the failure that makes the key of such a token false is not
/// why the transition is not enabled, and is not named: where another arc
/// waits for a token it refused for a failure, that one is, and otherwise
/// none. An arc of every token with a least waits for its tokens.
#[test]
fn an_arc_that_needs_no_token_names_no_failure_inside() {
    let named = |meets: Meets, permits: usize| {
        let net = crushing(meets, permits);
        let crush = net.transition_named("Crush").unwrap();
        let status = net.transition_status(crush).unwrap();
        assert!(!status.enabled, "{meets:?}");
        let failure = status.failure_inside;
        failure.map(|failure| failure.token.name)
    };
    for meets in [
        Meets::Every(0),
        Meets::EveryByParameter(0),
        Meets::Reads(0),
        Meets::Inhibited,
    ] {
        assert_eq!(named(meets, 0), None, "{meets:?}");
        assert_eq!(named(meets, 1).as_deref(), Some("Permits"), "{meets:?}");
    }
    for meets in [Meets::Every(1), Meets::EveryByParameter(1), Meets::Reads(1)] {
        assert_eq!(named(meets, 0).as_deref(), Some("Cars"), "{meets:?}");
        assert_eq!(named(meets, 1).as_deref(), Some("Cars"), "{meets:?}");
    }
}

/// The arc through which `Crush` of [`needing`] meets its cars.
#[derive(Debug, Clone, Copy)]
enum Needs {
    One,
    Two,
    /// Every car, and at least two.
    AtLeastTwo,
    /// One for each time of a batch firing, of two times at least.
    OneEachTime,
    /// One, read once for every time of such a firing.
    OneForAllTimes,
}

/// A yard whose `Crush` needs quiescent cars, and a permit for each time, a number.
fn needing(needs: Needs, cars: Vec<Net>, permits: u32) -> Net {
    let mut b = still();
    let yard = b.place_nested::<Net>("Cars");
    let permit = b.place::<u32>("Permits");
    b.stepping(yard, Stepping::TakeTurns);
    b.seed(yard, cars);
    b.seed(permit, 0..permits);
    let permit = TakeArc::new(permit);
    let car = TakeArc::new(yard).filter(quiescent());
    match needs {
        Needs::OneEachTime => {
            let arcs = (
                car.list_of(1).named("car"),
                permit.list_of(1).named("permit"),
            );
            b.transition("Crush", arcs, (), |_: Vec<Lent<Net>>, _: Vec<Lent<u32>>| ())
                .batch()
                .batch_at_least(2)
                .inline();
        }
        Needs::OneForAllTimes => {
            let arcs = (
                ReadArc::new(yard).filter(quiescent()).named("car"),
                permit.list_of(1).named("permit"),
            );
            b.transition("Crush", arcs, (), |_: &Net, _: Vec<Lent<u32>>| ())
                .batch()
                .batch_at_least(2)
                .inline();
        }
        Needs::One => {
            let arcs = (car.named("car"), permit.named("permit"));
            b.transition("Crush", arcs, (), |_: Lent<Net>, _: Lent<u32>| ())
                .inline();
        }
        Needs::Two => {
            let arcs = (car.list_of(2).named("cars"), permit.named("permit"));
            b.transition("Crush", arcs, (), |_: Vec<Lent<Net>>, _: Lent<u32>| ())
                .inline();
        }
        Needs::AtLeastTwo => {
            let every = ResetArc::new(yard).filter(quiescent()).at_least(2);
            let arcs = (every.named("cars"), permit.named("permit"));
            b.transition("Crush", arcs, (), |_: Vec<Lent<Net>>, _: Lent<u32>| ())
                .inline();
        }
    }
    b.build().unwrap()
}

/// `Crush` needs quiescent cars and a permit. Where its arc at the cars has found as
/// many as it needs, the permit is what is missing, and the failure in another car is
/// not named, whether that car stands before the quiescent ones or after them. Where
/// the permits are there and one car more is needed, the failure is why it is not.
#[test]
fn an_arc_that_found_its_tokens_names_no_failure_inside() {
    for (arc, needs) in [
        (Needs::One, 1),
        (Needs::Two, 2),
        (Needs::AtLeastTwo, 2),
        (Needs::OneEachTime, 2),
        (Needs::OneForAllTimes, 1),
    ] {
        for failing_first in [true, false] {
            for found in [needs - 1, needs] {
                let what = format!("{arc:?}, {failing_first}, {found}");
                let at = if failing_first { 0 } else { found };
                let mut cars: Vec<Net> = (0..found).map(|_| car(0)).collect();
                cars.insert(at, broken(false));
                let mut net = needing(arc, cars, if found < needs { 2 } else { 0 });
                let failing = ids(&net, "Cars")[at];
                let crush = net.transition_named("Crush").unwrap();
                let status = net.transition_status(crush).unwrap();
                assert!(!status.enabled, "{what}");
                assert_eq!(net.transition_statuses()[crush.index() as usize], status);
                let named = status.failure_inside.map(|failure| failure.token.id);
                let expected = (found < needs).then_some(failing);
                assert_eq!(named, expected, "{what}");
                let refused = try_fire(&mut net, "Crush").unwrap_err();
                let NetError::NotEnabled { reason, .. } = refused else {
                    panic!("{what}: {refused}")
                };
                match *reason {
                    NotEnabledReason::NoBinding => assert_eq!(expected, None, "{what}"),
                    NotEnabledReason::FailureInside { failure, .. } => {
                        assert_eq!(expected, Some(failure.token.id), "{what}");
                    }
                    other => panic!("{what}: {other}"),
                }
            }
        }
    }
}

/// A yard whose `Crush` takes a slip and a car of the owner that the slip names, and an
/// operator, of whom there is none. The nets of the cars are named by their owners.
fn crushing_for(slips: &[&'static str], cars: Vec<(&'static str, Net)>, cars_first: bool) -> Net {
    let mut b = still();
    let yard = b.place_nested::<Convoy>("Cars");
    let desk = b.place::<&'static str>("Slips");
    let operators = b.place::<u32>("Operators");
    b.stepping(yard, Stepping::TakeTurns);
    b.key(yard, "owner", |car: &Convoy| car.0[0].0.to_owned());
    b.key(desk, "owner", |slip: &&'static str| (*slip).to_owned());
    b.seed(yard, cars.into_iter().map(|car| Convoy(vec![car])));
    b.seed(desk, slips.iter().copied());
    let car = TakeArc::new(yard).filter(quiescent()).named("car");
    let slip = TakeArc::new(desk).named("slip");
    let operator = TakeArc::new(operators).named("operator");
    let pairs = Guard::same_key(("slip", "owner"), ("car", "owner"));
    if cars_first {
        let arcs = (car, slip, operator);
        b.transition(
            "Crush",
            arcs,
            (),
            |_: Lent<Convoy>, _: Lent<&'static str>, _: Lent<u32>| (),
        )
        .guard(pairs)
        .inline();
    } else {
        let arcs = (slip, car, operator);
        b.transition(
            "Crush",
            arcs,
            (),
            |_: Lent<&'static str>, _: Lent<Convoy>, _: Lent<u32>| (),
        )
        .guard(pairs)
        .inline();
    }
    b.build().unwrap()
}

/// The position among the cars of the one whose failure the status of `Crush` names.
fn car_named(net: &Net) -> Option<usize> {
    let crush = net.transition_named("Crush").unwrap();
    let status = net.transition_status(crush).unwrap();
    assert!(!status.enabled && !status.enabling_failed);
    assert_eq!(net.transition_statuses()[crush.index() as usize], status);
    let failure = status.failure_inside?;
    let cars = ids(net, "Cars");
    cars.iter().position(|&id| id == failure.token.id)
}

/// The slip names Ann, whose car's guard fails. Ben has a quiescent car, which is of no use
/// to `Crush`, and one whose guard fails, of which nothing is said. It makes no difference
/// which of the two arcs is declared first.
#[test]
fn an_arc_paired_by_a_key_names_the_failure_of_a_token_of_that_key() {
    for cars_first in [false, true] {
        let ann = || ("Ann", broken(false));
        let ben = || ("Ben", broken(false));
        let idle = || ("Ben", car(0));
        let named = |cars| car_named(&crushing_for(&["Ann"], cars, cars_first));
        assert_eq!(named(vec![ann(), ben(), idle()]), Some(0), "{cars_first}");
        assert_eq!(named(vec![ben(), idle(), ann()]), Some(2), "{cars_first}");
        // Ann's other car has work left.
        let cars = vec![ben(), ("Ann", car(1)), ann(), idle()];
        assert_eq!(named(cars), Some(2), "{cars_first}");
    }
}

/// Ann has a second car, which is quiescent, so that what is missing is an operator alone.
/// With a slip for each owner, a car of either is enough.
#[test]
fn an_arc_paired_by_a_key_that_found_its_token_names_no_failure_inside() {
    for cars_first in [false, true] {
        let named =
            |slips: &[&'static str], cars| car_named(&crushing_for(slips, cars, cars_first));
        let cars = || vec![("Ann", broken(false)), ("Ann", car(0)), ("Ben", car(1))];
        assert_eq!(named(&["Ann"], cars()), None, "{cars_first}");
        let cars = || vec![("Ann", broken(false)), ("Ben", car(0))];
        assert_eq!(named(&["Ann", "Ben"], cars()), None, "{cars_first}");
        assert_eq!(named(&["Ann"], cars()), Some(0), "{cars_first}");
    }
    // There is no slip, and the arc at the cars is judged by itself.
    let named = |cars| car_named(&crushing_for(&[], cars, true));
    assert_eq!(named(vec![("Ann", broken(false)), ("Ann", car(0))]), None);
    assert_eq!(
        named(vec![("Ann", broken(false)), ("Ann", car(1))]),
        Some(0)
    );
}

/// Each firing of `Crush` does its work for two slips at least, each with a car of its owner,
/// and there is no permit. Each slip has found its car, though no owner has two; and where one
/// has not, the failure in the car that it would take is named.
#[test]
fn an_arc_paired_by_a_key_needs_a_token_for_each_time_of_a_batch_firing() {
    let named = |slips: &[&'static str], cars: Vec<(&'static str, Net)>, permits: u32| {
        let mut b = still();
        let yard = b.place_nested::<Convoy>("Cars");
        let desk = b.place::<&'static str>("Slips");
        let permit = b.place::<u32>("Permits");
        b.stepping(yard, Stepping::TakeTurns);
        b.key(yard, "owner", |car: &Convoy| car.0[0].0.to_owned());
        b.key(desk, "owner", |slip: &&'static str| (*slip).to_owned());
        b.seed(yard, cars.into_iter().map(|car| Convoy(vec![car])));
        b.seed(desk, slips.iter().copied());
        b.seed(permit, 0..permits);
        let arcs = (
            TakeArc::new(desk).list_of(1).named("slip"),
            TakeArc::new(yard)
                .filter(quiescent())
                .list_of(1)
                .named("car"),
            TakeArc::new(permit).list_of(1).named("permit"),
        );
        b.transition(
            "Crush",
            arcs,
            (),
            |_: Vec<Lent<&'static str>>, _: Vec<Lent<Convoy>>, _: Vec<Lent<u32>>| (),
        )
        .guard(Guard::same_key(("slip", "owner"), ("car", "owner")))
        .batch()
        .batch_at_least(2)
        .inline();
        car_named(&b.build().unwrap())
    };
    let cars = || {
        vec![
            ("Ann", broken(false)),
            ("Ann", car(0)),
            ("Ben", car(0)),
            ("Cat", car(0)),
        ]
    };
    assert_eq!(named(&["Ann", "Ben"], cars(), 0), None);
    assert_eq!(named(&["Ann", "Ann"], cars(), 2), Some(0));
}

/// `Crush` reads one slip for all the times of a firing, which are two at least, so the cars
/// are all of the owner that this slip names. Ann has a quiescent car and one whose guard
/// fails, and Ben has a quiescent one: the failure keeps Ann short of a car, whichever arc is
/// declared first. With one more quiescent car of hers, only the permits are missing.
#[test]
fn an_arc_paired_by_a_key_with_one_that_reads_needs_every_token_of_one_key() {
    for cars_first in [false, true] {
        let named = |cars: Vec<(&'static str, Net)>, permits: u32| {
            let mut b = still();
            let yard = b.place_nested::<Convoy>("Cars");
            let desk = b.place::<&'static str>("Slips");
            let permit = b.place::<u32>("Permits");
            b.stepping(yard, Stepping::TakeTurns);
            b.key(yard, "owner", |car: &Convoy| car.0[0].0.to_owned());
            b.key(desk, "owner", |slip: &&'static str| (*slip).to_owned());
            b.seed(yard, cars.into_iter().map(|car| Convoy(vec![car])));
            b.seed(desk, ["Ann", "Ben"]);
            b.seed(permit, 0..permits);
            let car = TakeArc::new(yard)
                .filter(quiescent())
                .list_of(1)
                .named("car");
            let slip = ReadArc::new(desk).named("slip");
            let permit = TakeArc::new(permit).list_of(1).named("permit");
            let pairs = Guard::same_key(("slip", "owner"), ("car", "owner"));
            if cars_first {
                let arcs = (car, slip, permit);
                b.transition(
                    "Crush",
                    arcs,
                    (),
                    |_: Vec<Lent<Convoy>>, _: &&'static str, _: Vec<Lent<u32>>| (),
                )
                .guard(pairs)
                .batch()
                .batch_at_least(2)
                .inline();
            } else {
                let arcs = (slip, car, permit);
                b.transition(
                    "Crush",
                    arcs,
                    (),
                    |_: &&'static str, _: Vec<Lent<Convoy>>, _: Vec<Lent<u32>>| (),
                )
                .guard(pairs)
                .batch()
                .batch_at_least(2)
                .inline();
            }
            car_named(&b.build().unwrap())
        };
        let (ann, ben) = (|| ("Ann", car(0)), || ("Ben", car(0)));
        let cars = vec![("Ann", broken(false)), ann(), ben()];
        assert_eq!(named(cars, 2), Some(0), "{cars_first}");
        let cars = vec![("Ann", broken(false)), ann(), ben(), ann()];
        assert_eq!(named(cars, 0), None, "{cars_first}");
    }
}

/// `Couple` takes a front car and a back car along two arcs at one place, with the same
/// filter, and a hitch, of which there is one. Car 1's guard fails. With one quiescent car
/// beside it each arc accepts as many as it needs, but the two are one car short, and the
/// failure is why. With two, only a hitch can be missing.
#[test]
fn two_arcs_with_one_filter_at_one_place_name_the_failure_that_keeps_them_short() {
    let coupling = |cars: Vec<Net>, filters: [Filter; 2], hitches: u32| {
        let mut b = still();
        let yard = b.place_nested::<Net>("Cars");
        let hitch = b.place::<u32>("Hitches");
        b.stepping(yard, Stepping::TakeTurns);
        b.key(yard, "oil", |car: &Net| {
            car.count(car.place_named("Oil").unwrap()) as i64
        });
        b.seed(yard, cars);
        b.seed(hitch, 0..hitches);
        let [front, back] = filters;
        let arcs = (
            TakeArc::new(yard).filter(front).named("front"),
            TakeArc::new(yard).filter(back).named("back"),
            TakeArc::new(hitch).named("hitch"),
        );
        b.transition(
            "Crush",
            arcs,
            (),
            |_: Lent<Net>, _: Lent<Net>, _: Lent<u32>| (),
        )
        .inline();
        b.build().unwrap()
    };
    let same = || [quiescent(), quiescent()];
    let too_few = || vec![broken(false), car(0)];
    let enough = || vec![broken(false), car(0), car(0)];
    assert_eq!(car_named(&coupling(too_few(), same(), 1)), Some(0));
    assert_eq!(car_named(&coupling(enough(), same(), 0)), None);
    assert_eq!(
        car_named(&coupling(vec![car(0), broken(false)], same(), 1)),
        Some(1)
    );

    // A designer's filter that captures something is the same one where one is a clone of
    // the other. Two made apart may have captured different things, and each arc is judged
    // by itself, as with two filters that are written differently.
    let has_a_tank = |tanks: usize| {
        let has = Filter::function("has a tank", move |car: &Net| car.places().count() >= tanks);
        Filter::all_of([quiescent(), has])
    };
    let one = has_a_tank(1);
    let cloned = [one.clone(), one];
    assert_eq!(car_named(&coupling(too_few(), cloned, 1)), Some(0));
    let apart = [has_a_tank(1), has_a_tank(1)];
    assert_eq!(car_named(&coupling(too_few(), apart, 1)), None);
    let written_apart = [quiescent(), Filter::not_equal("quiescent", false)];
    assert_eq!(car_named(&coupling(too_few(), written_apart, 1)), None);
}

/// Two arcs at one place take one car and every car that is left, at least two; or a batch
/// firing takes one along each, two times at least. What they need is counted together.
#[test]
fn arcs_with_one_filter_at_one_place_need_the_sum_of_what_each_needs() {
    for batch in [false, true] {
        for (quiescent_cars, named) in [(0, true), (2, true), (3, batch), (4, false)] {
            let mut b = still();
            let yard = b.place_nested::<Net>("Cars");
            let hitch = b.place::<u32>("Hitches");
            b.stepping(yard, Stepping::TakeTurns);
            b.seed(yard, [broken(false)]);
            b.seed(yard, (0..quiescent_cars).map(|_| car(0)));
            b.seed(hitch, 0..if named { 2 } else { 0 });
            let car = || TakeArc::new(yard).filter(quiescent());
            let hitch = TakeArc::new(hitch);
            if batch {
                let arcs = (
                    car().list_of(1).named("front"),
                    car().list_of(1).named("back"),
                    hitch.list_of(1).named("hitch"),
                );
                b.transition(
                    "Crush",
                    arcs,
                    (),
                    |_: Vec<Lent<Net>>, _: Vec<Lent<Net>>, _: Vec<Lent<u32>>| (),
                )
                .batch()
                .batch_at_least(2)
                .inline();
            } else {
                let rest = ResetArc::new(yard).filter(quiescent()).at_least(2);
                let arcs = (
                    car().named("front"),
                    rest.named("rest"),
                    hitch.named("hitch"),
                );
                b.transition(
                    "Crush",
                    arcs,
                    (),
                    |_: Lent<Net>, _: Vec<Lent<Net>>, _: Lent<u32>| (),
                )
                .inline();
            }
            let found = car_named(&b.build().unwrap());
            let what = format!("{batch}, {quiescent_cars}");
            assert_eq!(found, named.then_some(0), "{what}");
        }
    }
}

/// `Couple` takes two cars of one owner, both with the same filter: a `same_key` pairs its
/// two arcs, which are at one place. Ann has a quiescent car and one whose guard fails, and
/// Ben has one quiescent car, which makes no pair. A slip that names the owner of both,
/// where there is one, pairs each arc with it instead.
#[test]
fn two_paired_arcs_with_one_filter_at_one_place_need_two_tokens_of_one_key() {
    for by_a_slip in [false, true] {
        let named = |cars: Vec<(&'static str, Net)>| {
            let mut b = still();
            let yard = b.place_nested::<Convoy>("Cars");
            let slips = b.place::<&'static str>("Slips");
            let hitch = b.place::<u32>("Hitches");
            b.stepping(yard, Stepping::TakeTurns);
            b.key(yard, "owner", |car: &Convoy| car.0[0].0.to_owned());
            b.key(slips, "owner", |slip: &&'static str| (*slip).to_owned());
            b.seed(yard, cars.into_iter().map(|car| Convoy(vec![car])));
            b.seed(slips, ["Ann", "Ben"]);
            let arcs = (
                TakeArc::new(slips).named("slip"),
                TakeArc::new(yard).filter(quiescent()).named("front"),
                TakeArc::new(yard).filter(quiescent()).named("back"),
                TakeArc::new(hitch).named("hitch"),
            );
            let pair = |one, other| Guard::same_key((one, "owner"), (other, "owner"));
            let pairs = match by_a_slip {
                true => Guard::all_of([pair("slip", "front"), pair("slip", "back")]),
                false => pair("front", "back"),
            };
            b.transition(
                "Crush",
                arcs,
                (),
                |_: Lent<&'static str>, _: Lent<Convoy>, _: Lent<Convoy>, _: Lent<u32>| (),
            )
            .guard(pairs)
            .inline();
            car_named(&b.build().unwrap())
        };
        let (ann, ben) = (|| ("Ann", car(0)), || ("Ben", car(0)));
        let fails = || ("Ann", broken(false));
        assert_eq!(named(vec![ben(), fails(), ann()]), Some(1), "{by_a_slip}");
        let enough = vec![ben(), fails(), ann(), ann()];
        assert_eq!(named(enough), None, "{by_a_slip}");
    }
}

/// `Crush` takes a car along each of two arcs with one filter, each paired with a slip of its
/// own place. Both slips name Ann, who has one quiescent car: each arc finds it, and the two
/// are one car short. It makes no difference whether the cars or the slips are declared first.
#[test]
fn two_arcs_paired_apart_with_one_filter_at_one_place_are_short_together() {
    for cars_first in [false, true] {
        let named = |cars: Vec<(&'static str, Net)>| {
            let mut b = still();
            let yard = b.place_nested::<Convoy>("Cars");
            b.stepping(yard, Stepping::TakeTurns);
            b.key(yard, "owner", |car: &Convoy| car.0[0].0.to_owned());
            b.seed(yard, cars.into_iter().map(|car| Convoy(vec![car])));
            let mut desk = |name: &str| {
                let slips = b.place::<&'static str>(name);
                b.key(slips, "owner", |slip: &&'static str| (*slip).to_owned());
                b.seed(slips, ["Ann"]);
                TakeArc::new(slips)
            };
            let slips = (
                desk("Slips").named("one"),
                desk("More slips").named("other"),
            );
            let hitch = b.place::<u32>("Hitches");
            let car = || TakeArc::new(yard).filter(quiescent());
            let (front, back) = (car().named("front"), car().named("back"));
            let hitch = TakeArc::new(hitch).named("hitch");
            let pair = |slip, car| Guard::same_key((slip, "owner"), (car, "owner"));
            let pairs = Guard::all_of([pair("one", "front"), pair("other", "back")]);
            if cars_first {
                b.transition(
                    "Crush",
                    (front, back, slips.0, slips.1, hitch),
                    (),
                    |_: Lent<Convoy>,
                     _: Lent<Convoy>,
                     _: Lent<&'static str>,
                     _: Lent<&'static str>,
                     _: Lent<u32>| (),
                )
                .guard(pairs)
                .inline();
            } else {
                b.transition(
                    "Crush",
                    (slips.0, slips.1, front, back, hitch),
                    (),
                    |_: Lent<&'static str>,
                     _: Lent<&'static str>,
                     _: Lent<Convoy>,
                     _: Lent<Convoy>,
                     _: Lent<u32>| (),
                )
                .guard(pairs)
                .inline();
            }
            car_named(&b.build().unwrap())
        };
        let (ann, fails) = (|| ("Ann", car(0)), || ("Ann", broken(false)));
        assert_eq!(named(vec![fails(), ann()]), Some(0), "{cars_first}");
        assert_eq!(named(vec![fails(), ann(), ann()]), None, "{cars_first}");
    }
}

/// Only the arcs that take or read at the same place are counted together: neither an arc
/// at another place nor an inhibitor arc there takes a car that another arc needs.
#[test]
fn an_arc_at_another_place_or_an_inhibitor_arc_adds_nothing_to_what_an_arc_needs() {
    for inhibitor in [false, true] {
        let mut b = still();
        let yard = b.place_nested::<Net>("Cars");
        let street = b.place_nested::<Net>("Street");
        let hitch = b.place::<u32>("Hitches");
        b.stepping(yard, Stepping::TakeTurns);
        b.stepping(street, Stepping::TakeTurns);
        b.seed(yard, [broken(false), car(0)]);
        b.seed(street, [car(0)]);
        let arcs = (
            TakeArc::new(yard).filter(quiescent()).named("car"),
            TakeArc::new(street).filter(quiescent()).named("other"),
            TakeArc::new(hitch).named("hitch"),
        );
        let mut crush = b.transition(
            "Crush",
            arcs,
            (),
            |_: Lent<Net>, _: Lent<Net>, _: Lent<u32>| (),
        );
        if inhibitor {
            let two = InhibitorArc::new(yard).filter(quiescent()).count(2);
            crush.inhibitor(two.named("full"));
        }
        crush.inline();
        assert_eq!(car_named(&b.build().unwrap()), None, "{inhibitor}");
    }
}

/// Each firing of `Crush` does its work for two cars at least, and there is no permit,
/// so that the search asks for one car alone: car 1's guard fails, and car 2 is
/// quiescent. A third would do, and the designer's filter fails of it. Nothing says
/// then whether the arc lacks a car, so no failure is named, and the status and the
/// refusal stand.
#[test]
fn a_filter_that_fails_of_a_further_car_names_no_failure_inside() {
    for fails in [true, false] {
        let mut b = still();
        let yard = b.place_nested::<Net>("Cars");
        let permit = b.place::<u32>("Permits");
        b.stepping(yard, Stepping::TakeTurns);
        b.seed(yard, [broken(false), car(0), still().build().unwrap()]);
        let has_a_tank = Filter::function("has a tank", move |car: &Net| {
            let tank = car.place_named("Oil").is_some();
            assert!(tank || !fails, "no answer today");
            tank
        });
        let car = TakeArc::new(yard).filter(Filter::all_of([quiescent(), has_a_tank]));
        let arcs = (
            car.list_of(1).named("car"),
            TakeArc::new(permit).list_of(1).named("permit"),
        );
        b.transition("Crush", arcs, (), |_: Vec<Lent<Net>>, _: Vec<Lent<u32>>| ())
            .batch()
            .batch_at_least(2)
            .inline();
        let mut net = b.build().unwrap();
        let crush = net.transition_named("Crush").unwrap();
        let status = net.transition_status(crush).unwrap();
        assert!(!status.enabled && !status.enabling_failed, "{fails}");
        assert_eq!(status.failure_inside.is_none(), fails, "{fails}");
        let refused = try_fire(&mut net, "Crush").unwrap_err();
        assert!(matches!(refused, NetError::NotEnabled { .. }), "{refused}");
    }
}

/// A yard that `Close yard`, asked once, closes unless `count` cars that `unless`
/// accepts are there. An evening is what it takes, and there are `evenings`.
fn closing(cars: Vec<Net>, count: u32, unless: Filter, evenings: u32) -> Net {
    let mut b = still();
    let yard = b.place_nested::<Net>("Cars");
    let evening = b.place::<u32>("Evenings");
    b.stepping(yard, Stepping::TakeTurns);
    b.key(yard, "seats", |car: &Net| {
        car.place_named("Seats")
            .map_or(0, |seats| car.count(seats) as i64)
    });
    b.seed(yard, cars);
    b.seed(evening, 0..evenings);
    let arcs = (TakeArc::new(evening).named("evening"),);
    b.transition("Close yard", arcs, (), |_: Lent<u32>| ())
        .inhibitor(
            InhibitorArc::new(yard)
                .filter(unless)
                .count(count)
                .named("busy"),
        )
        .inline();
    b.build().unwrap()
}

fn has_work() -> Filter {
    Filter::equal("quiescent", false)
}

/// The key of a car whose guard fails is false, so an inhibitor arc whose filter asks
/// for false counts it. Where the arc would be met without such cars, the failure in
/// the first of them is why `Close yard` is not enabled. Where cars with real work
/// close the arc anyway, or it is met, no failure is.
#[test]
fn an_inhibitor_arc_that_a_failure_inside_closes_names_it() {
    #[derive(Debug, Clone, Copy)]
    enum Car {
        Fails,
        Works,
        Rests,
    }
    use Car::{Fails, Rests, Works};
    let cases: &[(u32, &[Car], Option<usize>)] = &[
        (1, &[Fails], Some(0)),
        (1, &[Rests, Fails, Fails], Some(1)),
        (1, &[Fails, Works], None),
        (1, &[Works, Fails], None),
        (2, &[Fails, Fails], Some(0)),
        (2, &[Fails, Works], Some(0)),
        (2, &[Works, Rests, Fails], Some(2)),
        (2, &[Fails, Works, Works], None),
        (2, &[Works, Fails, Works], None),
    ];
    for &(count, cars, named) in cases {
        for not_true in [false, true] {
            let what = format!("{count}, {cars:?}, {not_true}");
            let nets = cars.iter().map(|each| match each {
                Fails => broken(false),
                Works => car(1),
                Rests => car(0),
            });
            let unless = match not_true {
                true => Filter::not_equal("quiescent", true),
                false => has_work(),
            };
            let mut net = closing(nets.collect(), count, unless, 1);
            let close = net.transition_named("Close yard").unwrap();
            let token = named.map(|at| ids(&net, "Cars")[at]);
            let status = net.transition_status(close).unwrap();
            assert!(!status.enabled && !status.enabling_failed, "{what}");
            assert_eq!(net.transition_statuses()[close.index() as usize], status);
            let failure = status.failure_inside;
            assert_eq!(failure.as_ref().map(|it| it.token.id), token, "{what}");
            let refused = try_fire(&mut net, "Close yard").unwrap_err();
            let words = refused.to_string();
            let NetError::NotEnabled { reason, .. } = refused else {
                panic!("{what}: {words}")
            };
            let (Some(token), Some(failure)) = (token, failure) else {
                assert_eq!(*reason, NotEnabledReason::NoBinding, "{what}");
                continue;
            };
            let NotEnabledReason::FailureInside { failure: said, .. } = *reason else {
                panic!("{what}: {words}")
            };
            assert_eq!(*said, failure, "{what}");
            let sentence = format!(
                "; key \"quiescent\" of token {token} at place \"Cars\" is false because \
                 transition \"Drain oil\" in its net could not be judged: panicked: {BROKEN}"
            );
            assert!(words.ends_with(&sentence), "{what}: {words}");
        }
    }
}

/// The arc is met, with fewer cars than its count, and what is missing is an evening.
#[test]
fn an_inhibitor_arc_that_is_met_names_no_failure_inside() {
    let net = closing(vec![broken(false)], 2, has_work(), 0);
    let close = net.transition_named("Close yard").unwrap();
    let status = net.transition_status(close).unwrap();
    assert!(!status.enabled);
    assert_eq!(status.failure_inside, None);
}

/// The filter of the arc counts a car by a further part of it too: one that this part
/// refuses is not counted, whatever its key `quiescent` says. A designer's filter is
/// asked of the cars after the failing one, which say whether they close the arc
/// anyway, and where it fails of one of them, no failure inside is named.
#[test]
fn an_inhibitor_arc_with_a_further_filter_names_the_failure_of_a_car_that_it_counts() {
    // The car with a seat is not quiescent for its own work, and the failing one has none.
    let named = |cars: Vec<Net>, further: Filter| {
        let unless = Filter::all_of([has_work(), further]);
        let net = closing(cars, 1, unless, 1);
        let close = net.transition_named("Close yard").unwrap();
        let status = net.transition_status(close).unwrap();
        assert!(!status.enabled && !status.enabling_failed);
        let token = status.failure_inside.map(|failure| failure.token.id);
        token.map(|token| {
            ids(&net, "Cars")
                .iter()
                .position(|&id| id == token)
                .unwrap()
        })
    };
    let with_a_seat = || Filter::equal("seats", 1);
    let with_none = || Filter::equal("seats", 0);
    assert_eq!(
        named(vec![broken(false), broken(true)], with_none()),
        Some(0)
    );
    assert_eq!(
        named(vec![broken(false), broken(true)], with_a_seat()),
        None
    );
    // Two cars whose guard fails, and the filter counts the second alone.
    let two_oils = Filter::function("two oils", |car: &Net| {
        car.count(car.place_named("Oil").unwrap()) == 2
    });
    let fails_with_two = car_with(2, &Gate::opened(), |drain| {
        let warm = |_: &u32| -> bool { panic!("{BROKEN}") };
        drain
            .inline()
            .guard(Guard::function("warm", ("oil",), warm));
    });
    assert_eq!(
        named(vec![broken(false), fails_with_two], two_oils),
        Some(1)
    );
    let asked = |fails: bool| {
        Filter::function("no seat", move |car: &Net| {
            let seat = car.place_named("Seats").is_some();
            assert!(!(fails && seat), "no answer today");
            !seat
        })
    };
    assert_eq!(
        named(vec![broken(false), broken(true)], asked(false)),
        Some(0)
    );
    assert_eq!(named(vec![broken(false), broken(true)], asked(true)), None);
}

#[test]
fn a_designers_key_of_the_reserved_name_is_refused() {
    let mut b = NetBuilder::new();
    let cars = b.place_nested::<Net>("Cars");
    b.key(cars, "quiescent", |_: &Net| true);
    let tyres = b.place::<u32>("Tyres");
    b.key(tyres, "size", |tyre: &u32| i64::from(*tyre));
    b.key(tyres, "size", |tyre: &u32| i64::from(*tyre));
    let refused = b.build().unwrap_err();
    let BuildError::ReservedKeyName { place, name, also } = &refused else {
        panic!("{refused}")
    };
    assert_eq!((place.as_str(), name.as_str()), ("Cars", "quiescent"));
    assert!(matches!(&also[..], [BuildError::DuplicateKeyName { .. }]));
    assert!(
        refused.to_string().starts_with(
            "place \"Cars\" declares a key \"quiescent\", a name that the library keeps at a \
             place that holds nets; give the key another name"
        ),
        "{refused}"
    );

    let mut b = NetBuilder::new();
    let radios = b.place::<bool>("Radios");
    b.key(radios, "quiescent", |radio: &bool| *radio);
    b.seed(radios, [false, true]);
    b.transition(
        "Tune",
        (TakeArc::new(radios).filter(quiescent()).named("radio"),),
        (),
        |radio: Lent<bool>| assert!(*radio),
    )
    .inline();
    let mut net = b.build().unwrap();
    fire(&mut net, "Tune");
    assert_eq!(net.count(radios.id()), 1);
}

#[test]
fn a_pairing_guard_cannot_read_the_key() {
    let mut b = NetBuilder::new();
    let cars = b.place_nested::<Net>("Cars");
    let orders = b.place::<bool>("Orders");
    b.key(orders, "ready", |order: &bool| *order);
    b.transition(
        "Crush",
        (
            TakeArc::new(orders).named("order"),
            TakeArc::new(cars).named("car"),
        ),
        (),
        |_: Lent<bool>, _: Lent<Net>| (),
    )
    .guard(Guard::same_key(("order", "ready"), ("car", "quiescent")));
    let refused = b.build().unwrap_err();
    assert!(
        refused.to_string().contains(
            "guard \"same_key\" pairs by key \"quiescent\" of place \"Cars\", which only the \
             filter of an arc or a query reads"
        ),
        "{refused}"
    );
    assert!(matches!(
        &refused,
        BuildError::GuardRefused { refusal, .. }
            if matches!(**refusal, GuardRefusal::KeyOfFiltersAlone { .. })
    ));
}

#[test]
fn the_key_joins_with_other_filters() {
    let plates = |b: &mut NetBuilder, cars| {
        b.key(cars, "sale", |car: &Net| car.count(place(car, "Oil")) > 1);
        b.param("wanted", false);
    };
    let first = |filter: Filter| {
        let net = yard_with(vec![car(2), car(0), car(1)], Some(filter), plates);
        let all = ids(&net, "Cars");
        let chosen = net
            .transition_status(net.transition_named("Crush").unwrap())
            .unwrap()
            .enabled;
        let mut net = net;
        chosen.then(|| {
            fire(&mut net, "Crush");
            let left = ids(&net, "Cars");
            all.iter().position(|id| !left.contains(id)).unwrap()
        })
    };
    let sale = |on: bool| Filter::equal("sale", on);
    assert_eq!(first(Filter::all_of([sale(false), quiescent()])), Some(1));
    assert_eq!(first(Filter::all_of([quiescent(), sale(true)])), None);
    let busy = Filter::not_equal("quiescent", true);
    assert_eq!(first(Filter::all_of([busy.clone(), sale(false)])), Some(2));
    assert_eq!(first(busy), Some(0));
    assert_eq!(first(Filter::one_of("quiescent", [true])), Some(1));
    assert_eq!(first(Filter::present("quiescent")), Some(0));
    assert_eq!(first(Filter::absent("quiescent")), None);

    let against = Filter::equal("quiescent", Parameter::named("wanted"));
    let mut net = yard_with(vec![car(0), car(1)], Some(against), plates);
    let [quiet, busy] = ids(&net, "Cars")[..] else {
        panic!("two cars")
    };
    assert!(crushes(&net));
    net.set_param("wanted", true).unwrap();
    fire(&mut net, "Crush");
    assert_eq!(ids(&net, "Cars"), [busy], "{quiet:?} is quiescent");
    assert!(!crushes(&net));
    net.set_param("wanted", false).unwrap();
    assert!(crushes(&net));

    // The kinds are checked as those of a key that is true or false.
    let mut b = NetBuilder::new();
    let cars = b.place_nested::<Net>("Cars");
    let arc = TakeArc::new(cars).filter(Filter::equal("quiescent", 3));
    b.transition("Crush", (arc.named("car"),), (), |_: Lent<Net>| ());
    let refused = b.build().unwrap_err().to_string();
    assert!(refused.contains("quiescent"), "{refused}");
    let mut b = NetBuilder::new();
    let tyres = b.place::<u32>("Tyres");
    let arc = TakeArc::new(tyres).filter(quiescent());
    b.transition("Fit", (arc.named("tyre"),), (), |_: Lent<u32>| ());
    let refused = b.build().unwrap_err().to_string();
    assert!(
        refused.contains("place \"Tyres\" declares no key \"quiescent\""),
        "{refused}"
    );
}

#[test]
fn the_key_follows_every_change_that_moves_no_token() {
    let checked = |car: Net| {
        let mut net = yard(vec![car]);
        net.check_kept_answers(true);
        at(&mut net, ("Cars", 0), |car| car.check_kept_answers(true));
        net
    };
    // A firing is reserved, then cancelled.
    let mut net = checked(car_with(1, &Gate::opened(), |drain| {
        drain.inline().waits_for_launch();
    }));
    let mut says = Vec::new();
    says.push(crushes(&net));
    let reserved = at(&mut net, ("Cars", 0), |car| fire(car, "Drain oil"));
    says.push(crushes(&net));
    at(&mut net, ("Cars", 0), |car| {
        let drain = car.transition_named("Drain oil").unwrap();
        car.switch_off(drain).unwrap();
    });
    says.push(crushes(&net));
    at(&mut net, ("Cars", 0), |car| {
        car.cancel(reserved.id()).unwrap()
    });
    says.push(crushes(&net));
    assert_eq!(says, [false, false, false, true]);

    // A parameter is set.
    let mut b = still();
    b.param("cold", true);
    let tank = b.place::<u32>("Oil");
    b.seed(tank, [1]);
    b.transition(
        "Drain oil",
        (TakeArc::new(tank).named("oil"),),
        (),
        |_: Lent<u32>| (),
    )
    .inline()
    .guard(Guard::function("warm", ("cold",), |cold: &bool| !cold));
    let mut net = checked(b.build().unwrap());
    assert!(crushes(&net));
    at(&mut net, ("Cars", 0), |car| {
        car.set_param("cold", false).unwrap()
    });
    assert!(!crushes(&net));

    // A number of a quantitative place changes.
    let mut b = still();
    b.exposed();
    let sump = b.quantitative_place::<f64>("Sump");
    b.transition("Drain oil", (), (), || ())
        .amount_arc(sump.take(2.0).named("oil"))
        .inline();
    let mut net = checked(b.build().unwrap());
    assert!(crushes(&net));
    at(&mut net, ("Cars", 0), |car| {
        car.add_amount(sump, 5.0).unwrap();
    });
    assert!(!crushes(&net));

    // A firing goes between tries, and a call cancels it.
    let mut b = still();
    let tank = b.place::<u32>("Oil");
    b.seed(tank, [1]);
    b.transition(
        "Drain oil",
        (TakeArc::new(tank).named("oil"),),
        (),
        |_: Lent<u32>| -> () { panic!("the plug is stuck") },
    )
    .inline()
    .tries(2)
    .wait_between_tries(Timing::after(Duration::from_secs(60)));
    let mut net = checked(b.build().unwrap());
    let drain = at(&mut net, ("Cars", 0), |car| {
        fire(car, "Drain oil");
        let drain = car.transition_named("Drain oil").unwrap();
        car.switch_off(drain).unwrap();
        drain
    });
    assert!(!crushes(&net), "between tries");
    at(&mut net, ("Cars", 0), |car| car.cancel_in_flight());
    assert!(
        crushes(&net),
        "{drain:?} is switched off, and nothing is under way"
    );
}

/// A function that a net took on from inside a net it replaced counts until
/// it returns, though no list of the net names it and nothing is told.
#[test]
fn a_function_taken_on_from_a_net_replaced_counts_until_it_returns() {
    let gate = Gate::new();
    let mut before = towing(car_with(1, &gate, |_| {}), Stepping::InnerFirst);
    at(&mut before, ("Trailers", 0), |trailer| {
        fire(trailer, "Drain oil")
    });
    gate.arrivals(1);
    let mut net = yard(vec![car(0)]);
    assert!(crushes(&net));
    at(&mut net, ("Cars", 0), |car| {
        car.continue_abandoned(&before);
        assert!(!car.is_quiescent_deep());
    });
    let returns = Returns::of(&mut net);
    assert_eq!((keys(&net, "Cars"), crushes(&net)), (vec![false], false));
    // A net around looks into the yard again once the function has returned.
    let mut b = still();
    let yards = b.place_nested::<Net>("Yards");
    b.seed(yards, [net]);
    let mut town = b.build().unwrap();
    assert!(town.fire(None).unwrap().is_none());
    gate.open();
    returns.next();
    let inside = town.nested(yards.id(), ids(&town, "Yards")[0]).unwrap();
    let net = inside[0].1;
    assert_eq!((keys(net, "Cars"), crushes(net)), (vec![true], true));
    assert!(town.fire(None).unwrap().is_some());
}

/// The key at a port of a subnet: the net around filters on it there, and
/// hears a stepping rule that the subnet changes.
#[test]
fn an_arc_on_a_port_reads_the_key() {
    let mut b = still();
    let bay = b.place_nested::<Net>("Bay");
    b.port(bay);
    b.stepping(bay, Stepping::TakeTurns);
    b.seed(bay, [car(1)]);
    let garage = b.build().unwrap();
    let mut b = still();
    b.exposed();
    let garages = b.subnet_place("Garage", garage);
    let door = b.port_of::<Net>(garages, "Bay");
    b.transition(
        "Crush",
        (TakeArc::new(door).filter(quiescent()).named("car"),),
        (),
        |_: Lent<Net>| (),
    )
    .inline();
    let mut net = b.build().unwrap();
    let shown = |net: &Net| {
        let (id, _) = net.tokens(door.id()).next().unwrap();
        let inside = net.subnet(garages.id()).unwrap();
        assert_eq!(
            inside.keys(bay.id(), id),
            None,
            "no arc of the subnet reads it"
        );
        net.keys(door.id(), id).unwrap().get("quiescent").cloned()
    };
    for _ in 0..2 {
        for (stepping, quiescent) in [(Stepping::TakeTurns, false), (Stepping::Passive, true)] {
            net.subnet_scope(garages.id(), |garage| {
                garage.set_stepping(bay.id(), stepping).unwrap();
            })
            .unwrap();
            assert_eq!(shown(&net), Some(quiescent.into()));
            assert_eq!(crushes(&net), quiescent);
        }
    }
}

/// A token that a firing took keeps the key in what tells of the firing.
#[test]
fn a_token_that_a_firing_took_has_the_key() {
    let gate = Gate::new();
    let mut b = still();
    let cars = b.place_nested::<Net>("Cars");
    b.seed(cars, [car(0)]);
    let pass = gate.clone();
    b.transition(
        "Crush",
        (TakeArc::new(cars).filter(quiescent()).named("car"),),
        (),
        move |_: Lent<Net>| pass.pass(),
    );
    let mut net = b.build().unwrap();
    let token = ids(&net, "Cars")[0];
    let firing = fire(&mut net, "Crush");
    let taken = net.taken_token(cars.id(), token).unwrap();
    assert_eq!(taken.keys().unwrap().get("quiescent"), Some(&true.into()));
    gate.open();
    net.wait(&[firing]).unwrap();
}

/// A snapshot says of a token what the net said as it was taken: a copy of a
/// car carries no firing, and the key is false all the same.
#[cfg(feature = "serde")]
#[test]
fn a_snapshot_says_the_key_as_it_was() {
    let gate = Gate::new();
    let car_of = |gate: &Gate| {
        let mut b = still();
        let tank = b.place::<u32>("Oil");
        b.port(tank);
        b.serializable(tank);
        let gate = gate.clone();
        b.transition(
            "Drain oil",
            (TakeArc::new(tank).named("oil"),),
            (),
            move |_: Lent<u32>| gate.pass(),
        );
        b.build()
    };
    let recipe = gate.clone();
    let mut templates = petritype::Templates::new();
    templates.register("car", move |_: &petritype::Params| car_of(&recipe));
    let mut b = still();
    b.exposed();
    b.templates(&templates);
    let cars = b.place_nested::<Net>("Cars");
    let crush = TakeArc::new(cars).filter(quiescent()).named("car");
    b.transition("Crush", (crush,), (), |_: Lent<Net>| ())
        .inline();
    let mut net = b.build().unwrap();
    for _ in 0..2 {
        let car = templates.build("car", &petritype::Params::new()).unwrap();
        net.put(cars, car);
    }
    let firing = at(&mut net, ("Cars", 0), |car| {
        let tank = car.place_ref::<u32>("Oil").unwrap();
        car.put(tank, 1);
        let firing = fire(car, "Drain oil");
        // The copy, with the oil back in its place, has nothing enabled.
        car.switch_off(firing.transition()).unwrap();
        firing
    });
    let taken = net.snapshot().unwrap();
    let asked = Query::new().with_filter(quiescent());
    let said = (net.query_ids(&asked).unwrap(), keys(&net, "Cars"));
    assert_eq!(said.1, [false, true]);
    assert_eq!(taken.query_ids(&asked).unwrap(), said.0);
    gate.open();
    net.wait(&[firing]).unwrap();
}
