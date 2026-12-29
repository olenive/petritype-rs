//! Token keys, queries and the index (DESIGN §8.3).
//!
//! A place declares keys with `NetBuilder::key`, and the net answers
//! `keys`, `query` and `distinct_values` from them. The answers from the
//! net's index must be the answers a scan of the marking gives, after every
//! kind of change a net goes through, so most of what is tested here is
//! that agreement: each change is followed by the same questions asked of the
//! net (through the index), of a snapshot (which scans) and of the public
//! read API by hand. The wildlife example (`examples/wildlife.rs`) holds the
//! proposal's own questions and answers.
//!
//! [`Net::query_ids`] gives the tokens a query keeps, as `query` finds them,
//! but as ids alone, so that a runner projecting the net through a client's
//! filter can count, page and remember them without rendering a label or a
//! JSON value it will not write (PROTOCOL.md §13, DESIGN §19.3.12; the
//! runner is tested in its own crate, `petritype-runner/tests`, with the
//! shared transcript `06_keys_query_filter.json`). `check` compares it with
//! `query` after every kind of change; the last section holds its own
//! promises.

use petritype::drivers::{self, Limits, Mode};
use petritype::{
    BuildError, Command, Filter, FilterRefusal, KeyKind, KeyValue, Keys, Lent, Net, NetBuilder,
    NetError, Parameter, PlaceId, PlaceRef, Query, ResetArc, TakeArc, TokenId,
};

use crate::support;
use support::Waiting;

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Parcel {
    kind: String,
    fragile: bool,
    weight: i64,
}

fn parcel(kind: &str, fragile: bool, weight: i64) -> Parcel {
    Parcel {
        kind: kind.to_owned(),
        fragile,
        weight,
    }
}

#[derive(Debug)]
struct Broken;

impl std::fmt::Display for Broken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("dropped")
    }
}

impl std::error::Error for Broken {}

/// A key of each of the three kinds of value.
fn declare_keys(b: &mut NetBuilder, place: PlaceRef<Parcel>) {
    b.key(place, "kind", |p: &Parcel| p.kind.clone());
    b.key(place, "fragile", |p: &Parcel| p.fragile);
    b.key(place, "weight", |p: &Parcel| p.weight);
}

/// `Inbox` and `Shelf` declare keys; `Bin` does not. `Shelve` takes one,
/// `Clear` takes all, `Weigh` takes the front parcel of `Shelf` and puts a
/// heavier one back (changing a key), `Drop` fails and restores; every
/// transition is switched off until a test fires it.
struct Depot {
    net: Net,
    inbox: PlaceRef<Parcel>,
    shelf: PlaceRef<Parcel>,
    bin: PlaceRef<Parcel>,
}

fn depot() -> Depot {
    let mut b = NetBuilder::new();
    let inbox = b.place::<Parcel>("Inbox");
    let shelf = b.place::<Parcel>("Shelf");
    let bin = b.place::<Parcel>("Bin");
    declare_keys(&mut b, inbox);
    declare_keys(&mut b, shelf);
    #[cfg(feature = "serde")]
    for place in [inbox, shelf, bin] {
        b.serializable(place);
    }
    b.seed(
        inbox,
        [
            parcel("Book", false, 2),
            parcel("Vase", true, 3),
            parcel("Book", false, 1),
        ],
    );
    b.seed(shelf, [parcel("Lamp", true, 5)]);
    b.seed(bin, [parcel("Book", false, 9)]);
    // The tests change every place from outside, by every method.
    b.exposed();
    b.transition(
        "Shelve",
        (TakeArc::new(inbox).named("inbox"),),
        (shelf.named("shelf").passing_on("inbox"),),
        |p: Lent<Parcel>| (p.pass_on(),),
    );
    b.transition(
        "Clear",
        (ResetArc::new(shelf).at_least(1).named("shelf"),),
        (bin.named("bin").passing_on("shelf"),),
        |all: Vec<Lent<Parcel>>| (all.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
    );
    b.transition(
        "Weigh",
        (TakeArc::new(shelf).named("shelf"),),
        (shelf.named("shelf"),),
        |p: Lent<Parcel>| {
            (Parcel {
                weight: p.weight + 10,
                ..(*p).clone()
            },)
        },
    );
    b.transition(
        "Drop",
        (TakeArc::new(inbox).named("inbox"),),
        (bin.named("bin"),),
        |_: Lent<Parcel>| -> Result<(Parcel,), Broken> { Err(Broken) },
    );
    let mut net = b.build().expect("the depot builds");
    let all: Vec<_> = net.transitions().map(|(id, _)| id).collect();
    for transition in all {
        net.switch_off(transition).unwrap();
    }
    Depot {
        net,
        inbox,
        shelf,
        bin,
    }
}

fn fire(net: &mut Net, name: &str) -> Result<(), NetError> {
    let transition = net
        .transition_named(name)
        .expect("a transition of the depot");
    net.switch_on(transition)?;
    let fired = net.fire_and_wait(transition);
    net.switch_off(transition)?;
    fired
}

/// What a query lets through, worked out by hand from the read API: every
/// token of every place it covers, kept if `matches` keeps it, which asks
/// one token at a time where `query` asks the index.
fn scanned(net: &Net, query: &Query) -> Vec<(PlaceId, TokenId)> {
    net.places()
        .filter(|(place, info)| {
            query
                .places
                .as_ref()
                .is_none_or(|places| places.contains(place))
                && query
                    .prefix
                    .as_deref()
                    .is_none_or(|prefix| info.name.starts_with(prefix))
        })
        .flat_map(|(place, _)| net.tokens(place).map(move |(token, _)| (place, token)))
        .filter(|&(place, token)| net.matches(query, place, token).unwrap())
        .collect()
}

/// The distinct values of a key, worked out by hand.
fn distinct_by_hand(net: &Net, key: &str) -> Vec<KeyValue> {
    let mut seen = Vec::new();
    for (place, _) in net.places() {
        for (token, _) in net.tokens(place) {
            if let Some(value) = net
                .keys(place, token)
                .and_then(|keys| keys.get(key).cloned())
                && !seen.contains(&value)
            {
                seen.push(value);
            }
        }
    }
    seen
}

/// The net's answers (from its index) against a snapshot's (a scan) and
/// against the read API by hand, for a spread of queries and every key.
fn check(net: &Net) {
    let snapshot = net.snapshot().expect("every place clones");
    let places: Vec<PlaceId> = net.places().map(|(id, _)| id).collect();
    let mut queries = vec![
        Query::new(),
        Query::new().with_prefix("S"),
        Query::from(Filter::equal("kind", "Nothing")),
        Query::from(Filter::equal("colour", "Red")),
        Query::from(Filter::equal("fragile", true)),
        Query::from(Filter::one_of("weight", [2, 1])),
        Query::from(Filter::all_of([
            Filter::one_of("kind", ["Book", "Vase", "Book"]),
            Filter::equal("fragile", false),
        ])),
        Query::new().in_places([places[2], places[0]]),
    ];
    for key in ["kind", "fragile", "weight"] {
        for value in distinct_by_hand(net, key) {
            queries.push(Query::from(Filter::equal(key, value.clone())));
            queries.push(
                Query::from(Filter::equal(key, value))
                    .in_places([places[1]])
                    .with_prefix("Sh"),
            );
        }
    }
    for query in &queries {
        let indexed = net.query(query).unwrap();
        let found: Vec<(PlaceId, TokenId)> = indexed
            .iter()
            .map(|found| (found.place, found.token))
            .collect();
        assert_eq!(found, scanned(net, query), "{query:?}");
        assert_eq!(indexed, snapshot.query(query).unwrap(), "{query:?}");
        // The same tokens as ids alone, from the index and by a scan.
        assert_eq!(net.query_ids(query).unwrap(), found, "{query:?}");
        assert_eq!(snapshot.query_ids(query).unwrap(), found, "{query:?}");
        for found in &indexed {
            // Empty for a place without keys, where `keys` says `None`.
            assert_eq!(
                found.keys,
                net.keys(found.place, found.token).unwrap_or_default()
            );
            assert_eq!(
                Some(&found.label),
                net.label(found.place, found.token).as_ref()
            );
            assert!(net.matches(query, found.place, found.token).unwrap());
        }
    }
    // A value of another kind than its key is refused by every way of
    // asking, the index's and the scans' alike.
    let refused = Query::from(Filter::one_of(
        "weight",
        [KeyValue::Int(2), KeyValue::Str("1".into())],
    ));
    for error in [
        net.query(&refused).map(drop).unwrap_err(),
        snapshot.query(&refused).map(drop).unwrap_err(),
        net.query_ids(&refused).map(drop).unwrap_err(),
        snapshot.query_ids(&refused).map(drop).unwrap_err(),
        net.check_query(&refused).unwrap_err(),
        net.matches(&refused, places[0], TokenId::new(0))
            .map(drop)
            .unwrap_err(),
    ] {
        assert_eq!(
            refusal(error),
            FilterRefusal::ValueOfAnotherKind {
                place: "Inbox".to_owned(),
                key: "weight".to_owned(),
                kind: KeyKind::Int,
                value: KeyValue::Str("1".into()),
            }
        );
    }
    for key in ["kind", "fragile", "weight", "colour"] {
        assert_eq!(net.distinct_values(key, None), distinct_by_hand(net, key));
        assert_eq!(
            net.distinct_values(key, None),
            snapshot.distinct_values(key, None)
        );
        for place in &places {
            let only = [*place];
            assert_eq!(
                net.distinct_values(key, Some(&only)),
                snapshot.distinct_values(key, Some(&only)),
                "{key} in {place:?}"
            );
        }
    }
}

/// What a refused query was refused for.
fn refusal(error: NetError) -> FilterRefusal {
    match error {
        NetError::FilterRefused(refusal) => *refusal,
        other => panic!("a refused filter, not {other:?}"),
    }
}

fn kinds(net: &Net, query: impl Into<Query>) -> Vec<String> {
    net.query(&query.into())
        .unwrap()
        .iter()
        .map(|found| {
            found
                .keys
                .get("kind")
                .map_or("-".into(), ToString::to_string)
        })
        .collect()
}

// ----- the index after every kind of change --------------------------------------

#[test]
fn the_index_after_every_kind_of_external_change() {
    let Depot {
        mut net,
        inbox,
        shelf,
        bin,
    } = depot();
    check(&net);

    let clock = net.put(inbox, parcel("Clock", true, 4));
    check(&net);
    net.extend(shelf, [parcel("Rug", false, 7), parcel("Clock", true, 4)]);
    check(&net);
    net.replace(inbox, clock, parcel("Watch", true, 1)).unwrap();
    check(&net);
    assert_eq!(kinds(&net, Filter::equal("kind", "Watch")), ["Watch"]);
    net.remove(inbox.id(), clock).unwrap();
    check(&net);
    assert!(kinds(&net, Filter::equal("kind", "Watch")).is_empty());
    net.set_tokens(shelf, [parcel("Desk", false, 30)]);
    check(&net);
    net.set_tokens(bin, []);
    check(&net);
    net.apply(Command::put(shelf, parcel("Book", true, 2)))
        .unwrap();
    check(&net);
    net.apply(Command::set_tokens(inbox, [parcel("Vase", true, 3)]))
        .unwrap();
    check(&net);
}

#[test]
fn the_index_after_every_kind_of_firing() {
    let Depot { mut net, shelf, .. } = depot();

    fire(&mut net, "Shelve").unwrap();
    check(&net);
    assert_eq!(
        kinds(&net, Query::new().in_places([shelf.id()])),
        ["Lamp", "Book"]
    );

    // A heavier parcel in place of the front one changes a key, and the
    // index follows it: the new token, newest on the shelf.
    fire(&mut net, "Weigh").unwrap();
    check(&net);
    assert_eq!(kinds(&net, Filter::equal("weight", 15)), ["Lamp"]);
    assert!(kinds(&net, Filter::equal("weight", 5)).is_empty());
    assert_eq!(
        kinds(&net, Query::new().in_places([shelf.id()])),
        ["Book", "Lamp"]
    );

    fire(&mut net, "Clear").unwrap();
    check(&net);
    assert_eq!(net.count(shelf.id()), 0);

    // A failure that restores puts the token back, keys and all.
    let error = fire(&mut net, "Drop").expect_err("the function fails");
    assert!(matches!(error, NetError::FiringFailed(_)));
    check(&net);

    // Launched and landed in separate calls, and the drivers' concurrent
    // loop, which is made of them.
    let shelve = net.transition_named("Shelve").unwrap();
    net.switch_on(shelve).unwrap();
    let firing = net.fire(shelve).unwrap().expect("named");
    check(&net);
    assert!(net.wait(&[firing]).unwrap()[0].landed());
    check(&net);
    drivers::run(&mut net, Mode::Concurrent, Limits::default()).unwrap();
    check(&net);
    assert!(kinds(&net, Query::new().with_prefix("Inbox")).is_empty());
}

#[cfg(feature = "serde")]
#[test]
fn an_import_rebuilds_the_index() {
    use petritype::Marking;
    use petritype::serde_json::{self, json};

    let Depot { mut net, .. } = depot();
    fire(&mut net, "Shelve").unwrap();
    let saved = net.export_marking().unwrap();
    let marking: Marking = serde_json::from_value(json!({
        "Inbox": [{"kind": "Kite", "fragile": true, "weight": 1}],
        "Shelf": [{"kind": "Book", "fragile": false, "weight": 2}],
    }))
    .unwrap();
    net.import_marking(&marking).unwrap();
    check(&net);
    assert_eq!(
        net.distinct_values("kind", None),
        [KeyValue::from("Kite"), KeyValue::from("Book")]
    );
    assert!(kinds(&net, Filter::equal("kind", "Lamp")).is_empty());

    net.import_marking(&saved).unwrap();
    check(&net);
    assert_eq!(kinds(&net, Filter::equal("kind", "Lamp")), ["Lamp"]);
}

#[test]
fn a_snapshot_keeps_its_own_answers() {
    let Depot { mut net, shelf, .. } = depot();
    let (lamp, _) = net.tokens(shelf.id()).next().unwrap();
    let snapshot = net.snapshot().unwrap();
    fire(&mut net, "Weigh").unwrap();
    // The weighed lamp is a new token, under a new id.
    let (weighed, _) = net.tokens(shelf.id()).next().unwrap();
    assert_ne!(weighed, lamp);
    assert!(net.keys(shelf.id(), lamp).is_none(), "the old lamp is gone");

    let then = snapshot
        .keys(shelf.id(), lamp)
        .expect("Shelf declares keys");
    let now = net.keys(shelf.id(), weighed).unwrap();
    assert_eq!(then.get("weight"), Some(&KeyValue::Int(5)));
    assert_eq!(now.get("weight"), Some(&KeyValue::Int(15)));
    assert_eq!(
        snapshot
            .query(&Query::from(Filter::equal("weight", 5)))
            .unwrap()
            .len(),
        1
    );
    assert!(snapshot.keys(shelf.id(), TokenId::new(999)).is_none());
}

// ----- answers ---------------------------------------------------------------

#[test]
fn distinct_values_come_in_order_of_first_appearance() {
    let Depot { net, inbox, .. } = depot();
    assert_eq!(
        net.distinct_values("kind", None),
        [KeyValue::from("Book"), "Vase".into(), "Lamp".into()],
        "Inbox first, then Shelf; Bin declares no keys"
    );
    assert_eq!(
        net.distinct_values("fragile", None),
        [KeyValue::Bool(false), KeyValue::Bool(true)]
    );
    assert_eq!(
        net.distinct_values("weight", Some(&[inbox.id()])),
        [KeyValue::Int(2), KeyValue::Int(3), KeyValue::Int(1)]
    );
    assert!(net.distinct_values("colour", None).is_empty());
    assert!(
        net.distinct_values("kind", Some(&[PlaceId::new(99)]))
            .is_empty(),
        "a place that is not there contributes nothing"
    );
}

/// A place without keys takes no part in a query whose filter names a key:
/// it contributes nothing, and is not an error.
#[test]
fn a_place_without_keys_is_kept_by_a_query_without_a_filter_alone() {
    let Depot { net, bin, .. } = depot();
    let (book, _) = net.tokens(bin.id()).next().unwrap();
    assert_eq!(net.keys(bin.id(), book), None, "Bin declares no keys");
    let info = net.places().nth(2).unwrap().1;
    assert!(info.keys.is_empty());

    let in_the_bin = Query::new().in_places([bin.id()]);
    let found = net.query(&in_the_bin).unwrap();
    assert_eq!(found.len(), 1, "no filter: the token is kept");
    assert!(found[0].keys.is_empty());
    assert!(net.matches(&in_the_bin, bin.id(), book).unwrap());

    let books = in_the_bin.with_filter(Filter::equal("kind", "Book"));
    assert!(
        net.query(&books).unwrap().is_empty(),
        "a filter on a key: never"
    );
    assert!(!net.matches(&books, bin.id(), book).unwrap());

    let all = net.query(&Query::new()).unwrap();
    assert_eq!(all.len(), 5, "a query without a filter keeps every token");
}

/// A place judges a filter only where it declares every key the filter
/// names, whichever part of an `all_of` names one it lacks: no place
/// declares `wings`, so none refuses `class` compared with a number beside
/// it, and nothing matches. Alone, or beside a key `Forest` declares, that
/// comparison is refused as before.
#[test]
fn a_filter_naming_a_key_no_place_declares_is_refused_by_none() {
    let Habitats { net, .. } = habitats();
    let of_another_kind = || Filter::equal("class", 1);
    let beside_a_key_no_place_has = Query::from(Filter::all_of([
        of_another_kind(),
        Filter::present("wings"),
    ]));
    assert_eq!(net.query_ids(&beside_a_key_no_place_has).unwrap(), []);
    net.check_query(&beside_a_key_no_place_has).unwrap();
    let snapshot = net.snapshot().unwrap();
    assert_eq!(snapshot.query_ids(&beside_a_key_no_place_has).unwrap(), []);

    let beside_a_key_it_has = Filter::all_of([of_another_kind(), Filter::present("legs")]);
    for filter in [of_another_kind(), beside_a_key_it_has] {
        assert!(matches!(
            refusal(net.check_query(&filter.into()).unwrap_err()),
            FilterRefusal::ValueOfAnotherKind { place, key, .. }
                if place == "Forest" && key == "class"
        ));
    }
}

#[test]
fn a_query_names_its_places_or_fails() {
    let Depot { net, inbox, .. } = depot();
    let nowhere = PlaceId::new(42);
    let error = net
        .query(&Query::new().in_places([inbox.id(), nowhere]))
        .expect_err("no such place");
    assert!(matches!(error, NetError::NoSuchPlace { place } if place == nowhere));
    assert!(
        !net.matches(&Query::new(), nowhere, TokenId::new(0))
            .unwrap()
    );
    assert!(
        !net.matches(&Query::new(), inbox.id(), TokenId::new(999))
            .unwrap()
    );
}

#[test]
fn matches_follow_place_order_then_token_order() {
    let Depot {
        mut net,
        inbox,
        shelf,
        ..
    } = depot();
    net.put(shelf, parcel("Book", true, 8));
    net.put(inbox, parcel("Book", true, 6));
    let found = net
        .query(&Query::from(Filter::all_of([
            Filter::equal("kind", "Book"),
            Filter::equal("fragile", true),
        ])))
        .unwrap();
    let weights: Vec<(PlaceId, Option<&KeyValue>)> = found
        .iter()
        .map(|found| (found.place, found.keys.get("weight")))
        .collect();
    assert_eq!(
        weights,
        [
            (inbox.id(), Some(&KeyValue::Int(6))),
            (shelf.id(), Some(&KeyValue::Int(8)))
        ]
    );
}

// ----- declaring keys ----------------------------------------------------------

#[test]
fn a_name_declared_twice_is_refused() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<Parcel>("Inbox");
    b.key(inbox, "kind", |p: &Parcel| p.kind.clone());
    b.key(inbox, "weight", |p: &Parcel| p.weight);
    b.key(inbox, "kind", |p: &Parcel| p.fragile);
    let error = b.build().expect_err("kind twice");
    assert!(
        matches!(&error, BuildError::DuplicateKeyName { place, name, .. } if place == "Inbox" && name == "kind"),
        "{error:?}"
    );
    assert_eq!(
        error.to_string(),
        "place \"Inbox\" declares the key \"kind\" more than once"
    );
}

/// A place's keys are listed in the order of the calls that declared
/// them, each kind read off its function's type, however the calls are
/// spread; a name declared again after others is still refused.
#[test]
fn keys_are_listed_in_the_order_of_their_calls() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<Parcel>("Inbox");
    declare_keys(&mut b, inbox);
    b.key(inbox, "heavy", |p: &Parcel| p.weight > 5);
    b.key(
        inbox,
        "label",
        |p: &Parcel| if p.fragile { "fragile" } else { "sturdy" },
    );
    let net = b.build().unwrap();
    let (_, info) = net.places().next().unwrap();
    assert_eq!(
        info.keys.iter().map(|key| key.name).collect::<Vec<_>>(),
        ["kind", "fragile", "weight", "heavy", "label"]
    );
    assert_eq!(
        info.keys.iter().map(|key| key.kind).collect::<Vec<_>>(),
        [
            KeyKind::Str,
            KeyKind::Bool,
            KeyKind::Int,
            KeyKind::Bool,
            KeyKind::Str
        ]
    );

    let mut b = NetBuilder::new();
    let inbox = b.place::<Parcel>("Inbox");
    declare_keys(&mut b, inbox);
    b.key(inbox, "heavy", |p: &Parcel| p.weight > 5);
    b.key(inbox, "fragile", |p: &Parcel| p.kind.clone());
    let error = b.build().expect_err("fragile twice");
    assert!(
        matches!(&error, BuildError::DuplicateKeyName { place, name, .. } if place == "Inbox" && name == "fragile"),
        "{error:?}"
    );
}

/// A token's keys are read once each time it lands, each key's function
/// asked once, by a firing and by a put alike: the place's functions are
/// not asked again to index what was read already.
#[test]
fn each_key_function_is_asked_once_per_landed_token() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let asked = [(); 2].map(|_| Arc::new(AtomicUsize::new(0)));
    let mut b = NetBuilder::new();
    let inbox = b.place::<Parcel>("Inbox");
    let shelf = b.place::<Parcel>("Shelf");
    let counted = |asked: &Arc<AtomicUsize>| {
        let asked = Arc::clone(asked);
        move |p: &Parcel| {
            asked.fetch_add(1, Ordering::SeqCst);
            p.weight
        }
    };
    b.key(shelf, "weight", counted(&asked[0]));
    b.key(shelf, "again", counted(&asked[1]));
    b.port(shelf);
    b.seed(inbox, [parcel("lamp", true, 3)]);
    b.transition(
        "Shelve",
        (TakeArc::new(inbox).named("parcel"),),
        (shelf.named("parcel").passing_on("parcel"),),
        |parcel: Lent<Parcel>| (parcel.pass_on(),),
    );
    let mut net = b.build().unwrap();
    let times = || asked.each_ref().map(|asked| asked.load(Ordering::SeqCst));
    assert_eq!(times(), [0, 0], "nothing landed yet");
    net.step_one().unwrap();
    assert_eq!(times(), [1, 1], "one landing by a firing");
    net.put(shelf, parcel("vase", true, 5));
    assert_eq!(times(), [2, 2], "one landing by a put");
}

/// A token's keys are worked out once, as it lands, and kept beside it while
/// it rests in its place or a firing holds it (`rules/nets-and-tokens.md`
/// 9): reading them, a query by the index or by a filter of a designer's,
/// a match, a first match, the distinct values, a snapshot, a firing that
/// takes the token by its arc's filter and fails, putting it back, one that
/// takes it, a set of the place's tokens and a removal ask no key function.
/// A replace works out the keys of the value it brings.
#[test]
fn every_read_and_every_move_of_a_token_reads_the_keys_kept_beside_it() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    let asked = Arc::new(AtomicUsize::new(0));
    let fails = Arc::new(AtomicBool::new(true));
    let mut b = NetBuilder::new();
    let shelf = b.place::<Parcel>("Shelf");
    let van = b.place::<Parcel>("Van");
    b.port(shelf);
    let counting = Arc::clone(&asked);
    b.key(shelf, "kind", move |p: &Parcel| {
        counting.fetch_add(1, Ordering::SeqCst);
        p.kind.clone()
    });
    let failing = Arc::clone(&fails);
    let ship = b
        .transition(
            "Ship",
            (TakeArc::new(shelf)
                .filter(Filter::equal("kind", "lamp"))
                .named("parcel"),),
            (van.named("van").passing_on("parcel"),),
            move |parcel: Lent<Parcel>| {
                if failing.swap(false, Ordering::SeqCst) {
                    Err(Broken)
                } else {
                    Ok((parcel.pass_on(),))
                }
            },
        )
        .id();
    let mut net = b.build().unwrap();
    // The check of what the net keeps would ask the key function too.
    net.check_kept_answers(false);
    let asked_now = || asked.swap(0, Ordering::SeqCst);

    let lamp = net.put(shelf, parcel("lamp", true, 3));
    let vase = net.put(shelf, parcel("vase", true, 5));
    assert_eq!(asked_now(), 2, "worked out as each lands");

    let lamps = Query::from(Filter::equal("kind", "lamp"));
    let heavy = Query::from(Filter::function("heavy", |p: &Parcel| p.weight > 4));
    assert_eq!(
        net.keys(shelf.id(), lamp).unwrap().get("kind"),
        Some(&KeyValue::from("lamp"))
    );
    assert_eq!(net.query(&lamps).unwrap()[0].token, lamp);
    assert_eq!(
        net.query(&heavy).unwrap()[0].keys.get("kind"),
        Some(&KeyValue::from("vase"))
    );
    assert_eq!(net.query_ids(&lamps).unwrap(), [(shelf.id(), lamp)]);
    assert!(net.matches(&lamps, shelf.id(), lamp).unwrap());
    assert_eq!(
        net.first_match(shelf.id(), &Filter::equal("kind", "vase"))
            .unwrap(),
        Some(vase)
    );
    assert_eq!(net.distinct_values("kind", None).len(), 2);
    let snapshot = net.snapshot().unwrap();
    assert_eq!(snapshot.keys(shelf.id(), vase), net.keys(shelf.id(), vase));
    assert_eq!(snapshot.query(&heavy).unwrap().len(), 1);
    assert_eq!(snapshot.distinct_values("kind", None).len(), 2);
    assert_eq!(asked_now(), 0, "every read reads the keys kept");

    let failed = net.fire_and_wait(ship).unwrap_err();
    assert!(failed.to_string().contains("dropped"), "{failed}");
    assert_eq!(
        net.query_ids(&lamps).unwrap(),
        [(shelf.id(), lamp)],
        "put back"
    );
    net.fire_and_wait(ship).unwrap();
    assert_eq!(net.count(van.id()), 1);
    assert_eq!(asked_now(), 0, "a firing takes and puts back the keys kept");

    net.replace(shelf, vase, parcel("lamp", false, 4)).unwrap();
    assert_eq!(asked_now(), 1, "a replace works out the new value's");
    assert_eq!(net.query_ids(&lamps).unwrap(), [(shelf.id(), vase)]);
    net.remove(shelf.id(), vase).unwrap();
    net.put(shelf, parcel("rug", false, 9));
    net.set_tokens(shelf, Vec::<Parcel>::new());
    assert_eq!(
        asked_now(),
        1,
        "the rug's, as it landed, and nothing as they left"
    );
    assert!(
        net.query_ids(&Query::new())
            .unwrap()
            .iter()
            .all(|(place, _)| *place == van.id())
    );
}

#[test]
fn key_names_are_in_the_read_api_and_the_topology() {
    let Depot { net, .. } = depot();
    let names: Vec<Vec<&str>> = net
        .places()
        .map(|(_, info)| info.keys.iter().map(|key| key.name).collect::<Vec<_>>())
        .collect();
    let keyed = vec!["kind", "fragile", "weight"];
    assert_eq!(names, [keyed.clone(), keyed.clone(), vec![]]);
    let topology = net.topology();
    assert_eq!(
        topology.places[0]
            .keys
            .iter()
            .map(|key| key.name)
            .collect::<Vec<_>>(),
        keyed
    );
    assert!(topology.places[2].keys.is_empty());
    assert_eq!(net.snapshot().unwrap().topology(), topology);
}

#[cfg(feature = "serde")]
#[test]
fn key_names_are_written_only_where_there_are_some() {
    use petritype::serde_json::{self, json};

    let Depot { net, .. } = depot();
    let topology = serde_json::to_value(net.topology()).unwrap();
    assert_eq!(
        topology["places"][0]["keys"],
        json!([
            {"name": "kind", "kind": "string"},
            {"name": "fragile", "kind": "boolean"},
            {"name": "weight", "kind": "whole"}
        ])
    );
    assert!(topology["places"][0].get("key_names").is_none());
    assert!(
        topology["places"][2].get("keys").is_none(),
        "a place without keys reads as it always did"
    );
}

// ----- values and keys -----------------------------------------------------------

#[test]
fn values_compare_by_kind_and_value() {
    assert_ne!(KeyValue::Int(1), KeyValue::Str("1".into()));
    assert_ne!(KeyValue::Str("1".into()), KeyValue::Bool(true));
    assert_ne!(KeyValue::Int(1), KeyValue::Bool(true));
    assert_ne!(KeyValue::Int(1), KeyValue::Float(1.0));
    assert_eq!(KeyValue::from(1), KeyValue::Int(1));
    assert_eq!(KeyValue::from("a"), KeyValue::from(String::from("a")));
    assert_eq!(KeyValue::from(false), KeyValue::Bool(false));
    assert_eq!(KeyValue::from(1.5), KeyValue::Float(1.5));
    assert_eq!(
        [KeyValue::Int(1), "1".into(), true.into(), 1.5.into()].map(|value| value.to_string()),
        ["1", "1", "true", "1.5"]
    );

    // A key has one kind, so a filter with a value of another kind is
    // refused, however it prints: only the whole number is compared with
    // the whole number.
    let mut b = NetBuilder::new();
    let values = b.place::<i64>("Values");
    b.key(values, "value", |value: &i64| *value);
    b.seed(values, [1, 2]);
    let net = b.build().unwrap();
    let one = net
        .query(&Query::from(Filter::equal("value", KeyValue::Int(1))))
        .unwrap();
    assert_eq!(one.len(), 1);
    // The refusal writes the value as it is, a string in quotes, so that
    // `"1"` reads apart from `1`.
    for (value, written) in [
        (KeyValue::from("1"), "\"1\""),
        ("say \"hi\"".into(), "\"say \\\"hi\\\"\""),
        (true.into(), "true"),
        (1.0.into(), "1.0"),
        (1.5.into(), "1.5"),
    ] {
        let error = net
            .query(&Query::from(Filter::equal("value", value.clone())))
            .expect_err("a value of another kind");
        let refused = refusal(error);
        assert_eq!(
            refused.to_string(),
            format!(
                "key \"value\" of place \"Values\" is a whole number, and is compared with {written}"
            )
        );
        assert_eq!(
            refused,
            FilterRefusal::ValueOfAnotherKind {
                place: "Values".to_owned(),
                key: "value".to_owned(),
                kind: KeyKind::Int,
                value,
            }
        );
    }
}

#[cfg(feature = "serde")]
#[test]
fn a_value_is_a_bare_json_string_integer_or_boolean() {
    use petritype::serde_json::{self, json};

    let values: Vec<KeyValue> = serde_json::from_value(json!([1, "1", true])).unwrap();
    assert_eq!(values, [KeyValue::Int(1), "1".into(), true.into()]);
    assert_eq!(
        serde_json::to_value(&values).unwrap(),
        json!([1, "1", true])
    );
    // A number with a fraction reads as one, and writes as a number.
    assert_eq!(
        serde_json::from_value::<KeyValue>(json!(1.5)).unwrap(),
        KeyValue::Float(1.5)
    );
    assert_eq!(
        serde_json::to_value(KeyValue::Float(1.5)).unwrap(),
        json!(1.5)
    );
    assert!(serde_json::from_value::<KeyValue>(json!(null)).is_err());

    let keys: Keys = [("kind", KeyValue::from("Book")), ("weight", 2.into())]
        .into_iter()
        .collect();
    assert_eq!(
        serde_json::to_string(&keys).unwrap(),
        r#"{"kind":"Book","weight":2}"#,
        "an object, in declaration order"
    );
}

#[test]
fn keys_read_by_name_and_in_order() {
    let Depot { net, inbox, .. } = depot();
    let (book, _) = net.tokens(inbox.id()).next().unwrap();
    let keys = net.keys(inbox.id(), book).unwrap();
    assert_eq!(keys.get("kind"), Some(&KeyValue::from("Book")));
    assert_eq!(keys.get("fragile"), Some(&KeyValue::Bool(false)));
    assert_eq!(keys.get("weight"), Some(&KeyValue::Int(2)));
    assert_eq!(keys.get("colour"), None);
    assert_eq!(keys.len(), 3);
    assert!(!keys.is_empty());
    assert_eq!(
        keys.names().collect::<Vec<_>>(),
        ["kind", "fragile", "weight"]
    );
    assert_eq!(
        keys.iter().map(|(name, _)| name).collect::<Vec<_>>(),
        ["kind", "fragile", "weight"]
    );
    assert!(Keys::default().is_empty());
    assert_eq!(net.keys(inbox.id(), TokenId::new(999)), None);
    assert_eq!(net.keys(PlaceId::new(42), book), None);
}

/// A filter compares a key with a parameter of a key type by its value
/// now, read by its name. A filter that names a parameter of any other type
/// is refused rather than answered with a quiet no, with or without the
/// `serde` feature.
#[test]
fn a_filter_on_a_parameter() {
    #[derive(Clone)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    struct Label(String);

    let mut b = NetBuilder::new();
    let inbox = b.place::<Parcel>("Inbox");
    declare_keys(&mut b, inbox);
    b.seed(inbox, [parcel("Book", false, 2), parcel("Vase", true, 3)]);
    b.param("wanted", "Vase".to_owned());
    b.param("label", Label("Vase".into()));
    let mut net = b.build().unwrap();

    let wanted = Query::from(Filter::equal("kind", Parameter::named("wanted")));
    assert_eq!(kinds(&net, wanted.clone()), ["Vase"]);
    net.set_param("wanted", "Book".to_owned()).unwrap();
    assert_eq!(
        net.param::<String>("wanted").map(String::as_str),
        Some("Book")
    );
    let (book, _) = net.tokens(inbox.id()).next().unwrap();
    assert_eq!(kinds(&net, wanted.clone()), ["Book"]);
    assert!(net.matches(&wanted, inbox.id(), book).unwrap());

    let labelled = Query::from(Filter::equal("kind", Parameter::named("label")));
    let refused = |error: NetError| {
        assert_eq!(
            refusal(error),
            FilterRefusal::ParameterOfAnotherType {
                name: "label".to_owned(),
                type_name: std::any::type_name::<Label>(),
            }
        );
    };
    refused(net.query(&labelled).unwrap_err());
    net.set_param("label", Label("Book".into())).unwrap();
    assert_eq!(
        net.param::<Label>("label").map(|label| label.0.as_str()),
        Some("Book")
    );
    refused(net.query(&labelled).unwrap_err());
    refused(net.matches(&labelled, inbox.id(), book).unwrap_err());
}

// ----- ids alone -----------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Species {
    name: String,
    class: String,
    legs: i64,
}

fn species(name: &str, class: &str, legs: i64) -> Species {
    Species {
        name: name.to_owned(),
        class: class.to_owned(),
        legs,
    }
}

/// `Forest` and `Wetland` declare keys and are ports, where a species is
/// brought in; `Notes` holds strings and declares none.
struct Habitats {
    net: Net,
    forest: PlaceRef<Species>,
    wetland: PlaceRef<Species>,
    notes: PlaceRef<String>,
}

fn habitats() -> Habitats {
    let mut b = NetBuilder::new();
    let forest = b.place::<Species>("Forest");
    let wetland = b.place::<Species>("Wetland");
    let notes = b.place::<String>("Notes");
    for place in [forest, wetland] {
        b.port(place);
        b.key(place, "species", |s: &Species| s.name.clone());
        b.key(place, "class", |s: &Species| s.class.clone());
        b.key(place, "legs", |s: &Species| s.legs);
    }
    b.seed(
        forest,
        [
            species("Robin", "Bird", 2),
            species("Fox", "Mammal", 4),
            species("Owl", "Bird", 2),
        ],
    );
    b.seed(
        wetland,
        [species("Heron", "Bird", 2), species("Frog", "Amphibian", 4)],
    );
    b.seed(notes, ["counted in spring".to_owned()]);
    Habitats {
        net: b.build().unwrap(),
        forest,
        wetland,
        notes,
    }
}

/// What `query` finds, as `(place, token)` pairs.
fn queried(net: &Net, query: &Query) -> Vec<(PlaceId, TokenId)> {
    net.query(query)
        .unwrap()
        .iter()
        .map(|found| (found.place, found.token))
        .collect()
}

#[test]
fn query_ids_are_the_tokens_query_finds_in_its_order() {
    let Habitats {
        net,
        forest,
        wetland,
        notes,
    } = habitats();
    for query in [
        Query::new(),
        Query::from(Filter::equal("class", "Bird")),
        Query::from(Filter::equal("legs", 4)),
        Query::from(Filter::all_of([
            Filter::one_of("class", ["Bird", "Mammal"]),
            Filter::equal("legs", 2),
        ])),
        Query::from(Filter::equal("colour", "Red")),
        Query::new().in_places([wetland.id(), notes.id()]),
        Query::new().with_prefix("W"),
        Query::from(Filter::equal("class", "Bird")).in_places([forest.id()]),
    ] {
        assert_eq!(
            net.query_ids(&query).unwrap(),
            queried(&net, &query),
            "{query:?}"
        );
    }
    let birds = net
        .query_ids(&Query::from(Filter::equal("class", "Bird")))
        .unwrap();
    let ids = |place: PlaceRef<Species>| -> Vec<TokenId> {
        net.tokens(place.id()).map(|(token, _)| token).collect()
    };
    let (forest_ids, wetland_ids) = (ids(forest), ids(wetland));
    assert_eq!(
        birds,
        [
            (forest.id(), forest_ids[0]),
            (forest.id(), forest_ids[2]),
            (wetland.id(), wetland_ids[0]),
        ],
        "place order, then token order"
    );
    assert_eq!(
        net.query_ids(&Query::new()).unwrap().len(),
        6,
        "no filter: every token, the keyless place's too"
    );
}

#[test]
fn query_ids_follow_a_change_of_keys() {
    let Habitats {
        mut net, forest, ..
    } = habitats();
    let robin = net.tokens(forest.id()).next().unwrap().0;
    let mammals = Query::from(Filter::equal("class", "Mammal"));
    assert_eq!(net.query_ids(&mammals).unwrap().len(), 1);
    net.replace(forest, robin, species("Robin", "Mammal", 2))
        .unwrap();
    assert_eq!(
        net.query_ids(&mammals).unwrap(),
        [
            (forest.id(), robin),
            (forest.id(), net.tokens(forest.id()).nth(1).unwrap().0)
        ]
    );
    net.remove(forest.id(), robin).unwrap();
    assert_eq!(net.query_ids(&mammals).unwrap().len(), 1);
    assert_eq!(net.query_ids(&mammals).unwrap(), queried(&net, &mammals));
}

#[test]
fn a_snapshot_gives_the_same_ids() {
    let Habitats { net, wetland, .. } = habitats();
    let snapshot = net.snapshot().expect("every place clones");
    for query in [
        Query::new(),
        Query::from(Filter::one_of("legs", [2, 4])),
        Query::from(Filter::equal("species", "Frog")).in_places([wetland.id()]),
        Query::from(Filter::equal("legs", KeyValue::Str("2".into()))),
    ] {
        assert_eq!(
            snapshot
                .query_ids(&query)
                .map_err(|error| error.to_string()),
            net.query_ids(&query).map_err(|error| error.to_string()),
            "{query:?}"
        );
    }
    // Both refuse a value of another kind than its key.
    let two = Query::from(Filter::equal("legs", KeyValue::Str("2".into())));
    for error in [
        net.query_ids(&two).unwrap_err(),
        snapshot.query_ids(&two).unwrap_err(),
    ] {
        let NetError::FilterRefused(refusal) = error else {
            panic!("a refused filter, not {error:?}")
        };
        assert_eq!(
            *refusal,
            FilterRefusal::ValueOfAnotherKind {
                place: "Forest".to_owned(),
                key: "legs".to_owned(),
                kind: petritype::KeyKind::Int,
                value: KeyValue::Str("2".into()),
            }
        );
    }
}

#[test]
fn query_ids_name_their_places_or_fail() {
    let Habitats { net, forest, .. } = habitats();
    let nowhere = PlaceId::new(9);
    let query = Query::new().in_places([forest.id(), nowhere]);
    let error = net.query_ids(&query).expect_err("no such place");
    assert!(matches!(error, NetError::NoSuchPlace { place } if place == nowhere));
    let snapshot = net.snapshot().unwrap();
    assert!(matches!(
        snapshot.query_ids(&query),
        Err(NetError::NoSuchPlace { place }) if place == nowhere
    ));
}

#[test]
fn a_filter_on_a_parameter_reads_it_now() {
    let mut b = NetBuilder::new();
    let forest = b.place::<Species>("Forest");
    b.key(forest, "class", |s: &Species| s.class.clone());
    b.seed(
        forest,
        [species("Robin", "Bird", 2), species("Fox", "Mammal", 4)],
    );
    b.param("wanted", "Bird".to_owned());
    let mut net = b.build().unwrap();
    let fox = net.tokens(forest.id()).nth(1).unwrap().0;
    let wanted = Query::from(Filter::equal(
        "class",
        petritype::Parameter::named("wanted"),
    ));
    assert_eq!(net.query_ids(&wanted).unwrap().len(), 1);
    net.set_param("wanted", "Mammal".to_owned()).unwrap();
    assert_eq!(net.query_ids(&wanted).unwrap(), [(forest.id(), fox)]);
}
