//! Integration tests for arcs in their declared form
//! (`rules/arcs.md`): every arc named, the names reported and
//! checked at build, a `same_key` on an arc that hands a list refused, a
//! filter on a read or a survey arc and a least on a reset or a survey arc
//! built; and for keys
//! whose kind their function's type gives, a number with a fraction among
//! them, compared by order only, and one that is not finite refused where
//! its token would land.

use std::panic::{AssertUnwindSafe, catch_unwind};

use petritype::{
    ArcInfo, BuildError, Command, CommandError, Count, Does, Event, Filter, FilterRefusal, Guard,
    GuardRefusal, Inputs, KeyFault, KeyKind, KeyRefused, KeyValue, Lent, Named, NetBuilder,
    NetError, OutputArc, Outputs, Param, Parameter, PlaceRef, Query, ReadArc, ResetArc, SurveyArc,
    TakeArc,
};

use crate::support;
use support::Waiting;

// ----- names --------------------------------------------------------------------

/// The names an author gives are what the read API, the arcs and the
/// topology report, in declaration order.
#[test]
fn every_arc_reports_its_name() {
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    let limit = b.place::<u32>("Limit");
    let notes = b.place::<String>("Notes");
    let invoices = b.place::<u32>("Invoices");
    let price = b
        .transition(
            "Price",
            (
                TakeArc::new(orders).named("order"),
                ReadArc::new(limit).named("limit"),
                ResetArc::new(notes).named("notes"),
            ),
            (invoices.named("invoice"), notes.named("receipt")),
            |order: Lent<u32>, limit: &u32, notes: Vec<Lent<String>>| {
                (order.min(*limit), format!("{} notes", notes.len()))
            },
        )
        .id();
    let net = b.build().unwrap();

    let (_, info) = net.transitions().next().unwrap();
    assert_eq!(info.input_names, ["order", "limit", "notes"]);
    assert_eq!(info.output_names, ["invoice", "receipt"]);

    let names: Vec<(bool, String)> = net
        .arcs()
        .map(|arc| match arc {
            ArcInfo::Input {
                name, transition, ..
            } => {
                assert_eq!(transition, price);
                (true, name)
            }
            ArcInfo::Output {
                name, transition, ..
            } => {
                assert_eq!(transition, price);
                (false, name)
            }
            _ => unreachable!("an arc is an input or an output"),
        })
        .collect();
    assert_eq!(
        names,
        [
            (true, "order".to_owned()),
            (true, "limit".to_owned()),
            (true, "notes".to_owned()),
            (false, "invoice".to_owned()),
            (false, "receipt".to_owned()),
        ]
    );
    let topology = net.topology();
    assert_eq!(topology.transitions[0].input_names, info.input_names);
    assert_eq!(topology.transitions[0].output_names, info.output_names);
    assert_eq!(
        net.snapshot().unwrap().arcs().collect::<Vec<_>>(),
        net.arcs().collect::<Vec<_>>()
    );
}

/// A name is unique within one direction of one transition: two inputs, or
/// two outputs, of one name are refused, and an input and an output may
/// share one.
#[test]
fn a_name_repeated_in_one_direction_is_refused() {
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let c = b.place::<u32>("C");
    b.transition(
        "Pair",
        (TakeArc::new(a).named("n"), TakeArc::new(c).named("n")),
        (),
        |_: Lent<u32>, _: Lent<u32>| {},
    );
    let error = b.build().unwrap_err();
    assert_eq!(
        error,
        BuildError::DuplicateArcName {
            transition: "Pair".to_owned(),
            direction: "input",
            name: "n".to_owned(),
            also: Box::default()
        }
    );
    assert_eq!(
        error.to_string(),
        "transition \"Pair\" has two input arcs named \"n\""
    );

    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let c = b.place::<u32>("C");
    b.transition(
        "Split",
        (TakeArc::new(a).named("n"),),
        (a.named("half"), c.named("half")),
        |n: Lent<u32>| (*n / 2, *n - *n / 2),
    );
    assert_eq!(
        b.build().unwrap_err(),
        BuildError::DuplicateArcName {
            transition: "Split".to_owned(),
            direction: "output",
            name: "half".to_owned(),
            also: Box::default()
        }
    );

    // The same name in and out is two arcs, known apart by direction.
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    b.transition(
        "Count",
        (TakeArc::new(a).named("n"),),
        (a.named("n"),),
        |n: Lent<u32>| (*n + 1,),
    );
    b.build().unwrap();
}

/// An arc named by the empty string is refused, as every other name is.
#[test]
fn an_arc_named_by_the_empty_string_is_refused() {
    for output in [false, true] {
        let mut b = NetBuilder::new();
        let a = b.place::<u32>("A");
        if output {
            b.transition("Make", (), (a.named(""),), || (1_u32,));
        } else {
            b.transition("Eat", (TakeArc::new(a).named(""),), (), |_: Lent<u32>| {});
        }
        let transition = if output { "Make" } else { "Eat" };
        let error = b.build().unwrap_err();
        assert_eq!(
            error,
            BuildError::EmptyName {
                what: Named::Arc {
                    transition: transition.to_owned()
                },
                also: Box::default()
            }
        );
        assert_eq!(
            error.to_string(),
            format!(
                "an arc of transition {transition:?} is named by the empty string: a name has at \
                 least one character"
            )
        );
    }
}

/// A transition function's inputs, wired by name.
#[derive(Inputs)]
struct Bill<'a> {
    order: Lent<'a, u32>,
    rate: &'a u32,
    scale: Scale,
}

/// A parameter, which an arc's name does not cover.
#[derive(Debug, Clone)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Scale(u32);

/// A transition function's outputs, wired by name.
#[derive(Debug, PartialEq, Outputs)]
struct Billed {
    total: u32,
    note: Option<String>,
}

/// In a wiring the field names the arc, on both sides: the arcs there
/// have no name of their own, and the transition reports the fields'
/// names. (A named arc in a wiring, and an arc without a name in a tuple,
/// do not compile: `tests/ui/fail_wiring_arc_named.rs` and
/// `fail_input_unnamed.rs`.)
#[test]
fn an_arc_in_a_wiring_is_named_by_its_field() {
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    let rates = b.place::<u32>("Rates");
    let totals = b.place::<u32>("Totals");
    let notes = b.place::<String>("Notes");
    b.param("scale", Scale(2));
    b.seed(orders, [5]);
    b.seed(rates, [3]);
    b.transition(
        "Bill",
        (BillArcs {
            order: TakeArc::new(orders),
            rate: ReadArc::new(rates),
            scale: Param::named("scale"),
        },),
        BilledArcs {
            total: totals,
            note: OutputArc::new(notes).at_most(1),
        },
        |bill: Bill<'_>| Billed {
            total: *bill.order * bill.rate * bill.scale.0,
            note: None,
        },
    );
    let mut net = b.build().unwrap();
    let (_, info) = net.transitions().next().unwrap();
    assert_eq!(info.input_names, ["order", "rate"]);
    assert_eq!(info.output_names, ["total", "note"]);
    net.step_one().unwrap();
    let (token, _) = net.tokens(totals.id()).next().unwrap();
    assert_eq!(net.token::<u32>(totals.id(), token), Some(&30));
}

// ----- what builds and what is refused at build ---------------------------------

/// A `same_key` on an arc of more than one token is refused at build,
/// naming the arc; a filter on a read or a survey arc, and a least of any
/// size on a reset or a survey arc, build.
#[test]
fn same_key_on_a_list_is_refused_and_a_filter_or_a_least_builds() {
    type Declare = fn(&mut NetBuilder, PlaceRef<u32>);
    fn built(declare: Declare) -> Result<petritype::Net, BuildError> {
        let mut b = NetBuilder::new();
        let p = b.place::<u32>("P");
        b.key(p, "n", |n: &u32| i64::from(*n));
        declare(&mut b, p);
        b.build()
    }

    // `same_key` pairs one token with one: an arc of 2 or 3 tokens, on
    // either side of the pair, is refused.
    let paired: [(Declare, &str); 3] = [
        (
            |b, p| {
                let q = b.place::<u32>("Q");
                b.key(q, "n", |n: &u32| i64::from(*n));
                b.transition(
                    "T",
                    (
                        TakeArc::new(q).named("one"),
                        TakeArc::new(p).list_of(2).named("pair"),
                    ),
                    (),
                    |_: Lent<u32>, _: Vec<Lent<u32>>| {},
                )
                .guard(Guard::same_key(("one", "n"), ("pair", "n")));
            },
            "pair",
        ),
        (
            |b, p| {
                let q = b.place::<u32>("Q");
                b.key(q, "n", |n: &u32| i64::from(*n));
                b.transition(
                    "T",
                    (
                        ReadArc::new(q).list_of(3).named("three"),
                        TakeArc::new(p).named("one"),
                    ),
                    (),
                    |_: Vec<&u32>, _: Lent<u32>| {},
                )
                .guard(Guard::same_key(("three", "n"), ("one", "n")));
            },
            "three",
        ),
        (
            |b, p| {
                let q = b.place::<u32>("Q");
                b.key(q, "n", |n: &u32| i64::from(*n));
                b.transition(
                    "T",
                    (
                        TakeArc::new(q).named("one"),
                        ReadArc::new(p).list_of(2).named("pair"),
                    ),
                    (),
                    |_: Lent<u32>, _: Vec<&u32>| {},
                )
                .guard(Guard::same_key(("one", "n"), ("pair", "n")));
            },
            "pair",
        ),
    ];
    for (declare, arc) in paired {
        assert_eq!(
            built(declare).unwrap_err(),
            BuildError::GuardRefused {
                transition: "T".to_owned(),
                refusal: Box::new(GuardRefusal::NotOneToken {
                    arc: arc.to_owned()
                }),
                also: Box::default()
            }
        );
    }

    built(|b, p| {
        let q = b.place::<u32>("Q");
        let r = b.place::<u32>("R");
        b.transition(
            "T",
            (
                ReadArc::new(p).filter(Filter::present("n")).named("one"),
                ResetArc::new(q).at_least(1).named("all"),
                ResetArc::new(r).named("any"),
            ),
            (),
            |_: &u32, _: Vec<Lent<u32>>, _: Vec<Lent<u32>>| {},
        );
    })
    .unwrap();
    // A least above 1, on a reset and on a survey arc, and a filter on
    // either.
    built(|b, p| {
        let q = b.place::<u32>("Q");
        b.key(q, "n", |n: &u32| i64::from(*n));
        b.transition(
            "T",
            (
                ResetArc::new(p).at_least(2).named("pair"),
                SurveyArc::new(q)
                    .filter(Filter::equal("n", 1_i64))
                    .at_least(3)
                    .named("ones"),
            ),
            (),
            |_: Vec<Lent<u32>>, _: Vec<&u32>| {},
        );
    })
    .unwrap();
}

// ----- keys with a fraction --------------------------------------------------------

/// A reading of a gauge, keyed by its name and its value.
#[derive(Debug, Clone, PartialEq)]
struct Reading {
    gauge: &'static str,
    value: f64,
}

fn reading(gauge: &'static str, value: f64) -> Reading {
    Reading { gauge, value }
}

/// `Readings`, keyed by `gauge` (a string) and `value` (a number with a
/// fraction), a port, seeded with `seed`.
fn gauges(seed: &[Reading]) -> (NetBuilder, PlaceRef<Reading>) {
    let mut b = NetBuilder::new();
    let readings = b.place::<Reading>("Readings");
    b.key(readings, "gauge", |r: &Reading| r.gauge);
    b.key(readings, "value", |r: &Reading| r.value);
    b.port(readings);
    b.seed(readings, seed.iter().cloned());
    (b, readings)
}

/// A key with a fraction is declared, reported with its kind beside its
/// name, shown on its token, and indexed: its distinct values are listed,
/// `-0.0` and `0.0` as one.
#[test]
fn a_key_with_a_fraction_is_reported_shown_and_indexed() {
    let (b, readings) = gauges(&[
        reading("Boiler", 1.5),
        reading("Boiler", 0.0),
        reading("Tank", -0.0),
        reading("Tank", 1.5),
        reading("Tank", -2.25),
    ]);
    let net = b.build().unwrap();

    let (_, info) = net.places().next().unwrap();
    assert_eq!(
        info.keys.iter().map(|key| key.name).collect::<Vec<_>>(),
        ["gauge", "value"]
    );
    assert_eq!(
        info.keys.iter().map(|key| key.kind).collect::<Vec<_>>(),
        [KeyKind::Str, KeyKind::Float]
    );
    assert_eq!(
        net.topology().places[0]
            .keys
            .iter()
            .map(|key| key.kind)
            .collect::<Vec<_>>(),
        [KeyKind::Str, KeyKind::Float]
    );

    let (first, _) = net.tokens(readings.id()).next().unwrap();
    let keys = net.keys(readings.id(), first).unwrap();
    assert_eq!(keys.get("value"), Some(&KeyValue::Float(1.5)));
    assert_eq!(
        net.distinct_values("value", None),
        [
            KeyValue::Float(1.5),
            KeyValue::Float(0.0),
            KeyValue::Float(-2.25)
        ],
        "in order of first appearance, the two zeros one value"
    );
    assert_eq!(
        net.snapshot().unwrap().distinct_values("value", None),
        net.distinct_values("value", None),
        "a snapshot's scan agrees with the index"
    );
}

/// Equality, hashing and order are written by hand: `-0.0` is `0.0`,
/// every `NaN` is one value, fractions order as numbers and after every
/// other kind.
#[test]
fn a_fraction_compares_hashes_and_orders_as_one_value_each() {
    use std::collections::HashSet;
    use std::hash::{BuildHasher, RandomState};

    let hasher = RandomState::new();
    let hash = |value: &KeyValue| hasher.hash_one(value);
    assert_eq!(KeyValue::Float(-0.0), KeyValue::Float(0.0));
    assert_eq!(hash(&KeyValue::Float(-0.0)), hash(&KeyValue::Float(0.0)));
    assert_eq!(KeyValue::Float(f64::NAN), KeyValue::Float(-f64::NAN));
    assert_ne!(KeyValue::Float(1.0), KeyValue::Int(1));
    let set: HashSet<KeyValue> = [0.0, -0.0, 1.5, 1.5].map(KeyValue::Float).into();
    assert_eq!(set.len(), 2);

    let mut values = vec![
        KeyValue::Float(2.5),
        KeyValue::Bool(true),
        KeyValue::Float(-1.0),
        KeyValue::Int(3),
        KeyValue::Str("a".into()),
        KeyValue::Float(0.5),
    ];
    values.sort();
    assert_eq!(
        values,
        [
            KeyValue::Str("a".into()),
            KeyValue::Int(3),
            KeyValue::Bool(true),
            KeyValue::Float(-1.0),
            KeyValue::Float(0.5),
            KeyValue::Float(2.5),
        ]
    );
    assert_eq!(KeyValue::from(2.5).kind(), KeyKind::Float);
    assert_eq!(KeyKind::Float.to_string(), "a number with a fraction");
}

/// Every way an arc's filter asks a key for equality is refused on a key
/// with a fraction: `equal` with a value or a parameter, `not_equal` and
/// `one_of`; and so is a `same_key`, whichever of its keys has the
/// fraction. An order comparison on it builds.
#[test]
fn equality_on_a_key_with_a_fraction_is_refused_at_build() {
    type Alarm = (String, f64);
    let built = |filter: fn(PlaceRef<Alarm>) -> Filter| {
        let (mut b, readings) = gauges(&[]);
        let alarms = b.place::<Alarm>("Alarms");
        b.key(alarms, "gauge", |(gauge, _): &Alarm| gauge.clone());
        b.key(alarms, "level", |(_, level): &Alarm| *level);
        b.param("threshold", 1.5_f64);
        b.transition(
            "Check",
            (
                TakeArc::new(alarms).named("alarm"),
                ReadArc::new(readings)
                    .filter(filter(alarms))
                    .named("reading"),
            ),
            (),
            |_: Lent<Alarm>, _: &Reading| {},
        );
        b.build()
    };
    let refused = |filter: fn(PlaceRef<Alarm>) -> Filter| built(filter).unwrap_err();
    let at = |place: &str, key: &str, function: &str| BuildError::FilterRefused {
        transition: "Check".to_owned(),
        arc: "reading".to_owned(),
        refusal: Box::new(FilterRefusal::EqualityOnFraction {
            place: place.to_owned(),
            key: key.to_owned(),
            function: function.to_owned(),
        }),
        also: Box::default(),
    };
    assert_eq!(
        refused(|_| Filter::equal("value", 1.5)),
        at("Readings", "value", "equal")
    );
    assert_eq!(
        refused(|_| Filter::equal("value", Parameter::named("threshold"))),
        at("Readings", "value", "equal")
    );
    assert_eq!(
        refused(|_| Filter::not_equal("value", 1.5)),
        at("Readings", "value", "not_equal")
    );
    assert_eq!(
        refused(|_| Filter::one_of("value", [1.5, 2.5])),
        at("Readings", "value", "one_of")
    );
    // `same_key`, whichever of its two keys has the fraction.
    let paired = |first: &str, second: &str| {
        let (mut b, readings) = gauges(&[]);
        let alarms = b.place::<Alarm>("Alarms");
        b.key(alarms, "gauge", |(gauge, _): &Alarm| gauge.clone());
        b.key(alarms, "level", |(_, level): &Alarm| *level);
        b.transition(
            "Check",
            (
                TakeArc::new(alarms).named("alarm"),
                ReadArc::new(readings).named("reading"),
            ),
            (),
            |_: Lent<Alarm>, _: &Reading| {},
        )
        .guard(Guard::same_key(
            ("alarm", first.to_owned()),
            ("reading", second.to_owned()),
        ));
        match b.build() {
            Err(BuildError::GuardRefused { refusal, .. }) => *refusal,
            other => panic!("a refused guard, not {other:?}"),
        }
    };
    assert_eq!(
        paired("gauge", "value"),
        GuardRefusal::EqualityOnFraction {
            place: "Readings".to_owned(),
            key: "value".to_owned()
        },
        "the reading's key"
    );
    assert_eq!(
        paired("level", "gauge"),
        GuardRefusal::EqualityOnFraction {
            place: "Alarms".to_owned(),
            key: "level".to_owned()
        },
        "the alarm's key"
    );
    assert_eq!(
        refused(|_| Filter::equal("value", 1.5)).to_string(),
        "arc \"reading\" of transition \"Check\": equal asks key \"value\" of place \"Readings\" \
         for equality, but it is a number with a fraction, compared by order only"
    );

    // An order comparison on it, and the string key beside it asked for
    // equality, build.
    built(|_| Filter::at_most("value", Parameter::named("threshold"))).unwrap();
    built(|_| Filter::equal("gauge", "Boiler")).unwrap();
}

/// A query whose filter asks a key with a fraction for equality, of a
/// place the query covers, is refused before anything is read, by the
/// net, by a snapshot and asked alone, whatever the value is compared
/// with; a query that covers no such place, or names another key, is
/// answered.
#[test]
fn a_query_on_a_key_with_a_fraction_is_refused() {
    let (mut b, _) = gauges(&[reading("Boiler", 1.5), reading("Tank", 1.5)]);
    let notes = b.place::<String>("Notes");
    b.key(notes, "value", |n: &String| n.clone());
    b.param("limit", 2.0_f64);
    let net = b.build().unwrap();
    let snapshot = net.snapshot().unwrap();
    let is_refused = |error: NetError| {
        let message = error.to_string();
        assert_eq!(refusal(error), equality_on_value());
        message
    };
    let mut message = String::new();
    for filter in [
        Filter::equal("value", 1.5),
        Filter::equal("value", 1),
        Filter::equal("value", Parameter::named("limit")),
        Filter::all_of([
            Filter::equal("gauge", "Boiler"),
            Filter::equal("value", 1.5),
        ]),
    ] {
        let query = Query::from(filter);
        message = is_refused(net.query(&query).unwrap_err());
        is_refused(net.query_ids(&query).unwrap_err());
        is_refused(snapshot.query(&query).unwrap_err());
        is_refused(snapshot.query_ids(&query).unwrap_err());
        is_refused(net.check_query(&query).unwrap_err());
    }
    assert_eq!(
        message,
        "equal asks key \"value\" of place \"Readings\" for equality, but it is a number with \
         a fraction, compared by order only"
    );

    // Notes' key of the same name is a string: covering Notes alone is no
    // refusal, nor is a filter on the string key beside it.
    let notes_only = Query::from(Filter::equal("value", "x")).in_places([notes.id()]);
    assert!(net.query(&notes_only).unwrap().is_empty());
    net.check_query(&notes_only).unwrap();
    let boilers = Query::from(Filter::equal("gauge", "Boiler"));
    assert_eq!(net.query_ids(&boilers).unwrap().len(), 1);
    assert_eq!(snapshot.query_ids(&boilers).unwrap().len(), 1);
}

/// What a refused query was refused for.
fn refusal(error: NetError) -> FilterRefusal {
    match error {
        NetError::FilterRefused(refusal) => *refusal,
        other => panic!("a refused filter, not {other:?}"),
    }
}

/// `equal` asking the key `value` of `Readings` for equality.
fn equality_on_value() -> FilterRefusal {
    FilterRefusal::EqualityOnFraction {
        place: "Readings".to_owned(),
        key: "value".to_owned(),
        function: "equal".to_owned(),
    }
}

/// One token asked of a filter that asks a key with a fraction for
/// equality is refused as a query is, by `matches` and `first_match`,
/// rather than answered with a no.
#[test]
fn one_token_asked_of_a_filter_on_a_key_with_a_fraction_is_refused() {
    let (b, readings) = gauges(&[reading("Boiler", 1.5)]);
    let net = b.build().unwrap();
    let (token, _) = net.tokens(readings.id()).next().unwrap();
    let is_refused = |error: NetError| assert_eq!(refusal(error), equality_on_value());
    let fraction = Filter::equal("value", 1.5);
    let asked = Query::from(fraction.clone());
    is_refused(net.matches(&asked, readings.id(), token).unwrap_err());
    is_refused(
        net.snapshot()
            .unwrap()
            .matches(&asked, readings.id(), token)
            .unwrap_err(),
    );
    is_refused(net.first_match(readings.id(), &fraction).unwrap_err());

    // The string key beside it answers as ever.
    let boiler = Filter::equal("gauge", "Boiler");
    assert!(
        net.matches(&Query::from(boiler.clone()), readings.id(), token)
            .unwrap()
    );
    assert_eq!(
        net.first_match(readings.id(), &boiler).unwrap(),
        Some(token)
    );
}

// ----- a fraction not finite ------------------------------------------------------

/// `In` keyed by `n`, a number with a fraction, whose function gives not a
/// number for a negative number and infinity for 9999; `Out` keyed the
/// same way; a port each, and `Move` between them adding `by` to each
/// number.
fn mixed(by: i64) -> (NetBuilder, PlaceRef<i64>, PlaceRef<i64>) {
    let key = |n: &i64| match *n {
        9999 => f64::INFINITY,
        n if n < 0 => f64::NAN,
        n => n as f64,
    };
    let mut b = NetBuilder::new();
    let input = b.place::<i64>("In");
    let output = b.place::<i64>("Out");
    b.key(input, "n", key);
    b.key(output, "n", key);
    b.port(input);
    b.transition(
        "Move",
        (TakeArc::new(input).named("n"),),
        (output.named("moved"),),
        move |n: Lent<i64>| (*n + by,),
    );
    (b, input, output)
}

/// A firing whose output's key is not a number fails, with the refusal
/// as its cause, before anything lands.
#[test]
fn a_firing_that_lands_a_key_that_is_not_a_number_fails() {
    let (mut b, input, output) = mixed(-10);
    b.seed(input, [3]);
    let mut net = b.build().unwrap();
    net.record_events(true);
    net.drain_events().for_each(drop);

    let firing = net.fire(None).unwrap().expect("Move fires");
    let outcomes = net.wait(&[firing]).unwrap();
    let refused = outcomes[0]
        .failure()
        .and_then(|failed| failed.error.downcast_ref::<KeyRefused>())
        .expect("the cause is the refused key");
    assert_eq!(
        (refused.place, refused.name.as_str(), refused.key),
        (output.id(), "Out", "n")
    );
    assert!(matches!(refused.why, KeyFault::NotFinite(KeyValue::Float(x)) if x.is_nan()));
    assert_eq!(
        refused.to_string(),
        "place \"Out\" refuses a token whose key \"n\" is NaN: a number with a fraction is finite"
    );
    assert_eq!(net.count(output.id()), 0, "nothing landed");
    assert!(
        matches!(net.drain_events().next_back(), Some(Event::Failed { .. })),
        "the firing failed"
    );
}

/// A firing whose output has a fraction that is not finite fails the same
/// way, and a restoring transition has its token back.
#[test]
fn a_firing_that_lands_a_fraction_that_is_not_finite_fails() {
    let mut b = NetBuilder::new();
    let input = b.place::<f64>("In");
    let output = b.place::<f64>("Out");
    b.key(output, "x", |x: &f64| *x);
    b.seed(input, [0.0, 2.0]);
    b.transition(
        "Divide",
        (TakeArc::new(input).named("x"),),
        (output.named("quotient"),),
        |x: Lent<f64>| (1.0 / *x,),
    );
    let mut net = b.build().unwrap();

    let firing = net.fire(None).unwrap().expect("Divide fires");
    let outcomes = net.wait(&[firing]).unwrap();
    let refused = outcomes[0]
        .failure()
        .and_then(|failed| failed.error.downcast_ref::<KeyRefused>())
        .expect("the cause is the refused key");
    assert_eq!(
        refused.why,
        KeyFault::NotFinite(KeyValue::Float(f64::INFINITY))
    );
    assert_eq!(
        refused.to_string(),
        "place \"Out\" refuses a token whose key \"x\" is inf: a number with a fraction is finite"
    );
    assert_eq!(net.count(input.id()), 2, "the zero is back");
    assert_eq!(net.count(output.id()), 0);
}

/// An inject whose token has a refused key is refused, the net unchanged:
/// a put, a batch with one such token in it, a set and a replace. The
/// infallible calls panic with the refusal's message.
#[test]
fn an_inject_with_a_refused_key_is_refused() {
    let (b, input, _) = mixed(0);
    let mut net = b.build().unwrap();
    let kept = net.put(input, 1);
    net.drain_events().for_each(drop);
    let counter = net.state_counter();

    let refused = |error: NetError| match error {
        NetError::KeyRefused { refused, .. } => (refused.place, refused.why),
        other => panic!("not a refused key: {other:?}"),
    };
    assert_eq!(
        refused(net.try_put(input, -1).unwrap_err()),
        (input.id(), KeyFault::NotFinite(KeyValue::Float(f64::NAN)))
    );
    assert_eq!(
        refused(net.try_extend(input, [2, 9999, 3]).unwrap_err()),
        (
            input.id(),
            KeyFault::NotFinite(KeyValue::Float(f64::INFINITY))
        )
    );
    assert_eq!(
        refused(net.try_put(input, 9999).unwrap_err()),
        (
            input.id(),
            KeyFault::NotFinite(KeyValue::Float(f64::INFINITY))
        )
    );
    assert_eq!(
        refused(net.try_set_tokens(input, [4, -4]).unwrap_err()),
        (input.id(), KeyFault::NotFinite(KeyValue::Float(f64::NAN)))
    );
    assert_eq!(
        refused(net.replace(input, kept, -1).unwrap_err()),
        (input.id(), KeyFault::NotFinite(KeyValue::Float(f64::NAN)))
    );
    assert_eq!(
        net.tokens(input.id()).map(|(id, _)| id).collect::<Vec<_>>(),
        [kept],
        "nothing written"
    );
    assert_eq!(net.token::<i64>(input.id(), kept), Some(&1));
    assert_eq!(net.state_counter(), counter, "nothing said");

    let panic = catch_unwind(AssertUnwindSafe(|| net.put(input, -5))).unwrap_err();
    let message = panic
        .downcast_ref::<String>()
        .expect("a formatted message")
        .clone();
    assert_eq!(
        message,
        "place \"In\" refuses a token whose key \"n\" is NaN: a number with a fraction is finite"
    );
    assert_eq!(net.count(input.id()), 1);
}

/// A token put at the place a net has for a port of its subnet is refused
/// by the port's keys, and the refusal names the place the caller named.
#[test]
fn an_inject_at_a_subnet_port_is_refused_by_the_ports_keys() {
    let mut inner = NetBuilder::new();
    let tray = inner.place::<i64>("Tray");
    inner.key(
        tray,
        "n",
        |n: &i64| if *n < 0 { f64::NAN } else { *n as f64 },
    );
    inner.port(tray);
    let mut b = NetBuilder::new();
    let desk = b.subnet_place("Desk", inner.build().unwrap());
    let window = b.port_of::<i64>(desk, "Tray");
    b.exposed();
    let mut net = b.build().unwrap();

    net.put(window, 1);
    match net.try_put(window, -1).unwrap_err() {
        NetError::KeyRefused { refused, .. } => {
            assert_eq!(refused.place, window.id());
            assert!(matches!(refused.why, KeyFault::NotFinite(KeyValue::Float(x)) if x.is_nan()));
        }
        other => panic!("not a refused key: {other:?}"),
    }
    assert_eq!(net.count(window.id()), 1);
}

/// An erased command whose token has a refused key is refused, the net
/// unchanged.
#[test]
fn a_command_with_a_refused_key_is_refused() {
    let (b, input, _) = mixed(0);
    let mut net = b.build().unwrap();
    net.record_events(true);
    let kept = net.put(input, 1);
    net.drain_events().for_each(drop);

    let commands = [
        Command::put(input, -1),
        Command::extend(input, [2, 9999]),
        Command::set_tokens(input, [5, -5]),
        Command::replace(input, kept, -1),
    ];
    for command in commands {
        let error = net.apply(command).unwrap_err();
        assert!(
            matches!(error, CommandError::Net(NetError::KeyRefused { ref refused, .. }) if refused.place == input.id()),
            "{error:?}"
        );
    }
    assert_eq!(net.count(input.id()), 1);
    assert_eq!(net.token::<i64>(input.id(), kept), Some(&1));
    assert_eq!(net.drain_events().count(), 0);
}

/// A seed whose key its place refuses is refused when the net is built.
#[test]
fn a_seed_with_a_refused_key_is_refused_at_build() {
    let (mut b, input, _) = mixed(0);
    b.seed(input, [1, -1]);
    let error = b.build().unwrap_err();
    assert_eq!(
        error,
        BuildError::SeedKeyRefused {
            place: "In".to_owned(),
            key: "n".to_owned(),
            why: KeyFault::NotFinite(KeyValue::Float(f64::NAN)),
            also: Box::default()
        }
    );
    assert_eq!(
        error.to_string(),
        "place \"In\" refuses a token whose key \"n\" is NaN: a number with a fraction is finite"
    );
}

/// A finite key, every token of it, lands and is found: the refusal is
/// about values that are not finite, not about fractions.
#[test]
fn finite_keys_land() {
    let (mut b, input, output) = mixed(5);
    b.seed(input, [1, 2]);
    let mut net = b.build().unwrap();
    while net.step_one().unwrap().is_some() {}
    assert_eq!(
        net.distinct_values("n", Some(&[output.id()])),
        [KeyValue::Float(6.0), KeyValue::Float(7.0)]
    );
    assert_eq!(net.topology().transitions[0].inputs[0].1.count, Count::One);
    assert_eq!(net.topology().transitions[0].inputs[0].1.does, Does::Take);
}

#[cfg(feature = "serde")]
mod json {
    use super::*;
    use petritype::serde_json::{self, json};

    /// A key with a fraction is a JSON number on its token, and its kind is
    /// written beside its name on the core's topology.
    #[test]
    fn a_fraction_is_a_json_number_and_its_kind_is_written() {
        let (b, readings) = gauges(&[reading("Boiler", 1.5)]);
        let net = b.build().unwrap();
        let (token, _) = net.tokens(readings.id()).next().unwrap();
        assert_eq!(
            serde_json::to_value(net.keys(readings.id(), token).unwrap()).unwrap(),
            json!({"gauge": "Boiler", "value": 1.5})
        );
        let topology = serde_json::to_value(net.topology()).unwrap();
        assert_eq!(
            topology["places"][0]["keys"],
            json!([{"name": "gauge", "kind": "string"}, {"name": "value", "kind": "real"}])
        );
        assert!(topology["places"][0].get("key_names").is_none());
        assert!(topology["places"][0].get("key_kinds").is_none());
    }

    /// Each kind is written by the protocol's word for it.
    #[test]
    fn each_key_kind_is_written_by_its_word() {
        let words = [
            (KeyKind::Str, "string"),
            (KeyKind::Int, "whole"),
            (KeyKind::Bool, "boolean"),
            (KeyKind::Float, "real"),
        ];
        for (kind, word) in words {
            assert_eq!(serde_json::to_value(kind).unwrap(), json!(word), "{kind:?}");
        }
    }

    /// An import whose token has a refused key is refused before anything
    /// changes.
    #[test]
    fn an_import_with_a_refused_key_is_refused() {
        // A level's key is its inverse, which an empty tank has none of.
        #[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
        struct Level(f64);
        let mut b = NetBuilder::new();
        let tank = b.place::<Level>("Tank");
        b.serializable(tank);
        b.key(tank, "inverse", |l: &Level| 1.0 / l.0);
        b.port(tank);
        b.seed(tank, [Level(1.0)]);
        let mut net = b.build().unwrap();
        let mut marking = petritype::Marking::new();
        marking.insert("Tank", vec![json!(2.0), json!(0.0)]);
        let error = net.import_marking(&marking).unwrap_err();
        assert!(
            matches!(&error, CommandError::Net(NetError::KeyRefused { refused, .. })
                if refused.why == KeyFault::NotFinite(KeyValue::Float(f64::INFINITY))),
            "{error:?}"
        );
        assert_eq!(net.count(tank.id()), 1, "the marking as it was");
    }
}
