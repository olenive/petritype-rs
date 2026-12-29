//! Places, tokens, the read API and external input.

use std::cell::RefCell;
use std::rc::Rc;

use petritype::{BuildError, Event, Net, NetBuilder, NetError, PlaceId, PlaceRef, TokenId};

/// A token type that is deliberately not `Clone`, as a file handle or a
/// socket would be.
#[derive(Debug)]
struct Connection {
    host: String,
}

/// Reads a `u32` place back as plain values, oldest first.
fn values(net: &Net, place: PlaceId) -> Vec<u32> {
    net.tokens(place)
        .map(|(_, value)| *value.downcast_ref::<u32>().expect("place holds u32"))
        .collect()
}

fn ids(net: &Net, place: PlaceId) -> Vec<TokenId> {
    net.tokens(place).map(|(id, _)| id).collect()
}

// Shorthands so the event assertions below read as one line each.
fn added(place: PlaceId, token: TokenId) -> Event {
    Event::Added {
        place,
        token,
        firing: None,
    }
}

fn removed(place: PlaceId, token: TokenId) -> Event {
    Event::Removed {
        place,
        token,
        firing: None,
    }
}

fn mutated(place: PlaceId, token: TokenId) -> Event {
    Event::Mutated {
        place,
        token,
        firing: None,
    }
}

#[test]
fn places_are_declared_and_read_back() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let outbox = b.place::<String>("Outbox");
    b.seed(inbox, [1, 2, 3]);
    let net = b.build().expect("distinct names");

    let places: Vec<_> = net.places().collect();
    assert_eq!(places.len(), 2);
    assert_eq!(places[0].0, inbox.id());
    assert_eq!(places[0].1.name, "Inbox");
    assert_eq!(places[0].1.type_name, "u32");
    assert_eq!(places[0].1.count, 3);
    assert_eq!(places[1].1.count, 0);

    assert_eq!(net.place_named("Outbox"), Some(outbox.id()));
    assert_eq!(net.place_named("Nowhere"), None);
    assert_eq!(net.count(inbox.id()), 3);
    assert_eq!(net.count(outbox.id()), 0);
    assert_eq!(net.label_limit(), 100);
    assert_eq!(net.topology_counter(), 0);
    assert_eq!(net.counts().landed, 0);
}

#[test]
fn a_place_ref_is_copy_and_usable_many_times() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let also_inbox = inbox; // a move would make the next line fail to compile
    b.port(inbox);
    b.seed(inbox, [1]);
    let mut net = b.build().unwrap();
    net.put(inbox, 2);
    net.put(also_inbox, 3);

    assert_eq!(inbox, also_inbox);
    assert_eq!(values(&net, inbox.id()), [1, 2, 3]);
}

/// `PlaceRef<T>` must be a plain handle whatever `T` is: the `fn() -> T`
/// phantom keeps the auto traits and the derives off `T`.
#[test]
fn a_place_ref_is_send_sync_copy_hash_for_an_unsendable_token_type() {
    fn assert_handle<H: Copy + Send + Sync + std::fmt::Debug + Eq + std::hash::Hash>() {}

    // `Rc<RefCell<u8>>` is none of `Send`, `Sync`, `Copy` or `Hash`.
    assert_handle::<PlaceRef<Rc<RefCell<u8>>>>();
}

/// The net must be able to live in a `Resource` and travel between threads
/// with its tokens, which is what the `Send + Sync` bound on every token type
/// buys.
#[test]
fn a_net_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}

    assert_send_sync::<Net>();
}

#[test]
fn tokens_come_out_oldest_first() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.port(inbox);
    b.seed(inbox, [1, 2]);
    b.seed(inbox, [3]); // repeated seeds append
    let mut net = b.build().unwrap();
    net.extend(inbox, [4, 5]);

    assert_eq!(values(&net, inbox.id()), [1, 2, 3, 4, 5]);
    let order = ids(&net, inbox.id());
    let mut sorted = order.clone();
    sorted.sort();
    assert_eq!(order, sorted, "FIFO order is id order");
}

/// Seeding is setup, not change: the net a view attaches to has its marking
/// but no history, and the counters start ticking from there.
#[test]
fn seeding_is_setup_and_leaves_the_counters_at_zero() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let spare = b.place::<u32>("Spare");
    b.port(inbox);
    b.seed(inbox, [1, 2]);
    let mut net = b.build().unwrap();
    net.record_events(true);

    // The marking is there to be read with the read API.
    assert_eq!(values(&net, inbox.id()), [1, 2]);
    assert_eq!(net.count(spare.id()), 0);

    // Nothing has happened to the net yet.
    assert_eq!(net.state_counter(), 0);
    assert_eq!(net.topology_counter(), 0);
    assert_eq!(net.counts().landed, 0);
    assert_eq!(net.drain_events().count(), 0, "seeding logs nothing");

    // Seeded tokens still have real ids, in place order, and every later
    // token sorts after them.
    let seeded = ids(&net, inbox.id());
    let later = net.put(inbox, 3);
    assert!(seeded[0] < seeded[1] && seeded[1] < later);

    // The first change is the first event and the first tick.
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [added(inbox.id(), later)]
    );
    assert_eq!(net.state_counter(), 1);
}

#[test]
fn external_input_emits_events_and_bumps_the_state_counter() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.port(inbox);
    let mut net = b.build().unwrap();
    net.record_events(true);
    assert_eq!(net.state_counter(), 0);

    // extend: one Added each, in iteration order.
    let pair = net.extend(inbox, [1, 2]);
    assert_eq!(net.state_counter(), 2);
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [added(inbox.id(), pair[0]), added(inbox.id(), pair[1]),]
    );

    // put: sugar for an extend of one.
    let third = net.put(inbox, 3);
    assert_eq!(net.state_counter(), 3);
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [added(inbox.id(), third)]
    );

    // replace: same id, same position, Mutated.
    net.replace(inbox, pair[0], 10).unwrap();
    assert_eq!(net.state_counter(), 4);
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [mutated(inbox.id(), pair[0])]
    );
    assert_eq!(values(&net, inbox.id()), [10, 2, 3]);
    assert_eq!(ids(&net, inbox.id())[0], pair[0]);

    // remove: Removed, and the queue closes up.
    net.remove(inbox.id(), pair[1]).unwrap();
    assert_eq!(net.state_counter(), 5);
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [removed(inbox.id(), pair[1])]
    );
    assert_eq!(values(&net, inbox.id()), [10, 3]);

    // set_tokens: every old token Removed, then every new one Added.
    let before = ids(&net, inbox.id());
    net.set_tokens(inbox, [7, 8]);
    let after = ids(&net, inbox.id());
    assert_eq!(net.state_counter(), 9, "2 removed + 2 added");
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [
            removed(inbox.id(), before[0]),
            removed(inbox.id(), before[1]),
            added(inbox.id(), after[0]),
            added(inbox.id(), after[1]),
        ]
    );
    assert_eq!(values(&net, inbox.id()), [7, 8]);

    // set_tokens with nothing clears the place.
    net.set_tokens(inbox, std::iter::empty());
    assert_eq!(net.count(inbox.id()), 0);
    assert_eq!(net.state_counter(), 11);
}

#[test]
fn token_ids_are_monotonic_and_never_reused() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.port(inbox);
    b.seed(inbox, [1]);
    let mut net = b.build().unwrap();

    let mut seen: Vec<TokenId> = ids(&net, inbox.id());
    seen.extend(net.extend(inbox, [2, 3]));
    net.remove(inbox.id(), seen[1]).unwrap();
    net.set_tokens(inbox, [4]); // clears, then adds
    seen.extend(ids(&net, inbox.id()));
    seen.push(net.put(inbox, 5));

    let mut sorted = seen.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), seen.len(), "no id is ever handed out twice");
    assert_eq!(sorted, seen, "ids increase");

    // A retired id does not come back to life.
    assert!(matches!(
        net.remove(inbox.id(), seen[1]),
        Err(NetError::NoSuchToken { .. })
    ));
}

#[test]
fn labels_are_truncated_on_a_character_boundary() {
    let mut b = NetBuilder::new();
    let notes = b.place::<String>("Notes");
    b.port(notes);
    b.label_limit(5);
    let mut net = b.build().unwrap();
    let token = net.put(notes, String::from("日本語のメモ"));

    // `Debug` of a `String` adds the quotes, so five characters is `"日本語`.
    let label = net.label(notes.id(), token).unwrap();
    assert_eq!(label, "\"日本語の...");
    assert_eq!(label.chars().count(), 5 + 3);
    assert_eq!(net.label_limit(), 5);

    // Nothing is cut when it already fits.
    let short = net.put(notes, String::from("ab"));
    assert_eq!(net.label(notes.id(), short).unwrap(), "\"ab\"");
}

#[test]
fn debug_is_the_text_a_label_is_cut_from() {
    let mut b = NetBuilder::new();
    let notes = b.place::<String>("Notes");
    b.port(notes);
    b.label_limit(5);
    let mut net = b.build().unwrap();
    let token = net.put(notes, String::from("日本語のメモ"));

    assert_eq!(net.debug(notes.id(), token).unwrap(), "\"日本語のメモ\"");
    assert_eq!(net.label(notes.id(), token).unwrap(), "\"日本語の...");
    assert!(net.debug(notes.id(), token).unwrap().chars().count() > net.label_limit());
}

#[test]
fn typed_reads_reject_the_wrong_type() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.port(inbox);
    let mut net = b.build().unwrap();
    let token = net.put(inbox, 7);

    assert_eq!(net.token::<u32>(inbox.id(), token), Some(&7));
    assert_eq!(net.token::<i64>(inbox.id(), token), None);
    assert_eq!(net.token::<u64>(inbox.id(), token), None);
}

#[test]
fn missing_places_and_tokens_are_reported_not_guessed() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    b.port(inbox);
    let mut net = b.build().unwrap();
    net.record_events(true);
    let token = net.put(inbox, 1);

    // Handles from another net: one would index a place of this net, the
    // other indexes nothing at all. The stamp catches both, so neither can
    // address a place here by accident.
    let mut other = NetBuilder::new();
    let same_index = other.place::<String>("Inbox");
    let out_of_range = other.place::<String>("Spare");
    assert_eq!(same_index.id(), inbox.id(), "same index, different net");

    assert!(matches!(
        net.remove(out_of_range.id(), token),
        Err(NetError::NoSuchPlace { .. })
    ));
    assert!(matches!(
        net.replace(out_of_range, token, String::new()),
        Err(NetError::NoSuchPlace { .. })
    ));
    assert!(matches!(
        net.replace(same_index, token, String::new()),
        Err(NetError::NoSuchPlace { .. })
    ));

    // Removing the same token twice names the token, not the place.
    net.remove(inbox.id(), token).unwrap();
    assert!(matches!(
        net.remove(inbox.id(), token),
        Err(NetError::NoSuchToken { .. })
    ));
    assert!(matches!(
        net.replace(inbox, token, 2),
        Err(NetError::NoSuchToken { .. })
    ));

    // Reads of what is not there are empty, not panics.
    assert_eq!(net.label(out_of_range.id(), token), None);
    assert_eq!(net.token::<u32>(out_of_range.id(), token), None);
    assert_eq!(net.count(out_of_range.id()), 0);
    assert_eq!(net.tokens(out_of_range.id()).count(), 0);

    // Only the one real change was logged.
    let events: Vec<_> = net.drain_events().collect();
    assert_eq!(events.len(), 2);
    assert_eq!(events[1], removed(inbox.id(), token));
}

/// `put`, `extend` and `set_tokens` panic on every refusal their fallible
/// forms return, with its message: here a key the place refuses, a net
/// from another clock with a firing reserved, a place at its capacity, and
/// fewer tokens than the minimum.
#[test]
fn the_plain_writes_panic_on_what_their_fallible_forms_refuse() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use petritype::{Lent, TakeArc};

    fn reserving() -> Net {
        let mut b = NetBuilder::new();
        let ready = b.place::<u32>("Ready");
        b.seed(ready, [1]);
        b.transition(
            "Approve",
            (TakeArc::new(ready).named("ready"),),
            (),
            |_: Lent<u32>| {},
        )
        .waits_for_launch();
        let mut net = b.build().unwrap();
        assert!(net.fire(None).unwrap().unwrap().is_reserved());
        net
    }
    type Write = Box<dyn Fn(&mut Net)>;
    type TryWrite = Box<dyn Fn(&mut Net) -> Result<(), NetError>>;
    /// What is written, the refusal it meets, and the two forms.
    type Case = (&'static str, fn(&NetError) -> bool, TryWrite, Write);

    let mut b = NetBuilder::new();
    b.exposed();
    let weights = b.place::<f64>("Weights");
    b.key(weights, "weight", |weight: &f64| *weight);
    let ships = b.place_nested::<Net>("Ships");
    let shelf = b.place::<u32>("Shelf");
    b.capacity(shelf, 1);
    b.minimum(shelf, 1);
    b.seed(shelf, [1]);
    let mut net = b.build().unwrap();

    let key = |error: &NetError| matches!(error, NetError::KeyRefused { .. });
    let in_flight = |error: &NetError| matches!(error, NetError::InFlight { .. });
    let full = |error: &NetError| matches!(error, NetError::PlaceFull { .. });
    let below = |error: &NetError| matches!(error, NetError::BelowMinimum { .. });
    let cases: Vec<Case> = vec![
        (
            "put a weight",
            key,
            Box::new(move |net| net.try_put(weights, f64::NAN).map(drop)),
            Box::new(move |net| {
                net.put(weights, f64::NAN);
            }),
        ),
        (
            "extend weights",
            key,
            Box::new(move |net| net.try_extend(weights, [1.0, f64::NAN]).map(drop)),
            Box::new(move |net| {
                net.extend(weights, [1.0, f64::NAN]);
            }),
        ),
        (
            "set weights",
            key,
            Box::new(move |net| net.try_set_tokens(weights, [f64::NAN])),
            Box::new(move |net| net.set_tokens(weights, [f64::NAN])),
        ),
        (
            "put a ship",
            in_flight,
            Box::new(move |net| net.try_put(ships, reserving()).map(drop)),
            Box::new(move |net| {
                net.put(ships, reserving());
            }),
        ),
        (
            "extend ships",
            in_flight,
            Box::new(move |net| net.try_extend(ships, [reserving()]).map(drop)),
            Box::new(move |net| {
                net.extend(ships, [reserving()]);
            }),
        ),
        (
            "set ships",
            in_flight,
            Box::new(move |net| net.try_set_tokens(ships, [reserving()])),
            Box::new(move |net| net.set_tokens(ships, [reserving()])),
        ),
        (
            "put on the shelf",
            full,
            Box::new(move |net| net.try_put(shelf, 2).map(drop)),
            Box::new(move |net| {
                net.put(shelf, 2);
            }),
        ),
        (
            "extend the shelf",
            full,
            Box::new(move |net| net.try_extend(shelf, [2]).map(drop)),
            Box::new(move |net| {
                net.extend(shelf, [2]);
            }),
        ),
        (
            "set the shelf",
            full,
            Box::new(move |net| net.try_set_tokens(shelf, [2, 3])),
            Box::new(move |net| net.set_tokens(shelf, [2, 3])),
        ),
        (
            "clear the shelf",
            below,
            Box::new(move |net| net.try_set_tokens(shelf, [])),
            Box::new(move |net| net.set_tokens(shelf, [])),
        ),
    ];
    for (what, kind, try_write, write) in cases {
        let refused = try_write(&mut net).expect_err(what);
        assert!(kind(&refused), "{what}: {refused:?}");
        let payload = catch_unwind(AssertUnwindSafe(|| write(&mut net))).expect_err(what);
        let message = payload
            .downcast_ref::<String>()
            .unwrap_or_else(|| panic!("{what}: a message"));
        assert_eq!(*message, refused.to_string(), "{what}");
    }
    assert_eq!(net.count(weights.id()), 0);
    assert_eq!(net.count(ships.id()), 0);
    assert_eq!(values(&net, shelf.id()), [1], "nothing written");
}

/// A refused set of a place's tokens changes nothing: whatever refuses it,
/// the place keeps its tokens, with their ids and in their order, and
/// nothing is told. Every check of the batch comes before the place is
/// emptied, the nets its tokens carry included.
#[test]
fn a_refused_set_of_a_place_s_tokens_changes_nothing() {
    use petritype::{Command, CommandError, Lent, NetId, ReadArc, TakeArc};

    /// A ship weighing `weight`, with seats, `seats` of them if given.
    fn ship(seats: Option<u32>, weight: f64) -> Net {
        let mut b = NetBuilder::new();
        let place = b.place::<String>("Seats");
        b.port(place);
        if let Some(seats) = seats {
            b.capacity(place, seats);
        }
        b.param("weight", weight);
        b.build().unwrap()
    }
    /// A ship with a firing reserved, on a clock of its own.
    fn reserving() -> Net {
        let mut b = NetBuilder::new();
        let ready = b.place::<u32>("Ready");
        b.seed(ready, [1]);
        b.transition(
            "Approve",
            (TakeArc::new(ready).named("ready"),),
            (),
            |_: Lent<u32>| {},
        )
        .waits_for_launch();
        let mut net = b.build().unwrap();
        assert!(net.fire(None).unwrap().unwrap().is_reserved());
        net
    }
    type Attempt = Box<dyn Fn(&mut Net) -> bool>;

    // A harbour of two to three ships, keyed by weight, whose `Board`
    // reaches each ship's `Seats` with no most, and whose `Inspect` reads
    // a ship.
    let mut b = NetBuilder::new();
    b.exposed();
    let riders = b.place::<String>("Riders");
    let ships = b.place_nested::<Net>("Ships");
    b.capacity(ships, 3);
    b.minimum(ships, 1);
    b.key(ships, "weight", |ship: &Net| {
        // One of less than nothing is not weighed: its key is no number.
        let weight = ship.param::<f64>("weight").copied().unwrap_or(0.0);
        if weight < 0.0 { f64::NAN } else { weight }
    });
    b.seed(ships, [ship(None, 1.0), ship(None, 2.0)]);
    b.transition(
        "Board",
        (
            TakeArc::new(riders).named("rider"),
            TakeArc::new(ships).reaching(["Seats"]).named("ship"),
        ),
        (ships.named("ship").passing_on("ship"),),
        |_: Lent<String>, ship: Lent<Net>| (ship.pass_on(),),
    );
    let inspect = b
        .transition(
            "Inspect",
            (ReadArc::new(ships).named("ship"),),
            (),
            |_: &Net| {},
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let held = |net: &Net| -> Vec<(TokenId, NetId)> {
        net.tokens(ships.id())
            .map(|(id, ship)| (id, ship.downcast_ref::<Net>().unwrap().id()))
            .collect()
    };
    let before = held(&net);
    let counter = net.state_counter();

    let unchanged = |net: &mut Net, what: &str| {
        assert_eq!(held(net), before, "{what}: the same ships, ids and order");
        assert_eq!(net.drain_events().count(), 0, "{what}: nothing told");
        assert_eq!(net.state_counter(), counter, "{what}");
    };
    let cases: Vec<(&str, Attempt)> = vec![
        (
            "a net from another clock with a firing reserved",
            Box::new(move |net| {
                matches!(
                    net.try_set_tokens(ships, [ship(None, 3.0), reserving()]),
                    Err(NetError::InFlight { .. })
                )
            }),
        ),
        (
            "a key the place refuses",
            Box::new(move |net| {
                matches!(
                    net.try_set_tokens(ships, [ship(None, -1.0)]),
                    Err(NetError::KeyRefused { .. })
                )
            }),
        ),
        (
            "more than the capacity",
            Box::new(move |net| {
                matches!(
                    net.try_set_tokens(ships, (0..4).map(|_| ship(None, 3.0))),
                    Err(NetError::PlaceFull { .. })
                )
            }),
        ),
        (
            "fewer than the minimum",
            Box::new(move |net| {
                matches!(
                    net.try_set_tokens(ships, Vec::<Net>::new()),
                    Err(NetError::BelowMinimum { .. })
                )
            }),
        ),
        (
            "a reach with no most at a capacity",
            Box::new(move |net| {
                matches!(
                    net.try_set_tokens(ships, [ship(Some(2), 3.0)]),
                    Err(NetError::ReachWithoutMost { .. })
                )
            }),
        ),
        (
            "a token of another type",
            Box::new(move |net| {
                matches!(
                    net.apply(Command::SetTokens {
                        place: ships.id(),
                        tokens: vec![Box::new(5_u32)],
                        net: None,
                    }),
                    Err(CommandError::Net(NetError::TypeMismatch { .. }))
                )
            }),
        ),
    ];
    for (what, attempt) in cases {
        assert!(attempt(&mut net), "{what}: refused");
        unchanged(&mut net, what);
    }

    // A token being read: refused until the firing that reads it lands.
    let reading = net.fire(inspect).unwrap().expect("named");
    net.drain_events().for_each(drop);
    let counter = net.state_counter();
    assert!(matches!(
        net.try_set_tokens(ships, [ship(None, 3.0)]),
        Err(NetError::BeingRead { .. })
    ));
    assert_eq!(held(&net), before, "being read: the same ships");
    assert_eq!(net.drain_events().count(), 0, "being read: nothing told");
    assert_eq!(net.state_counter(), counter);
    assert!(net.wait(&[reading]).unwrap()[0].landed());
}

/// A batch is placed with the keys it was checked with, each token's worked
/// out once: a key function that would answer otherwise when asked again
/// leaves no batch half placed.
#[test]
fn a_batch_is_placed_with_the_keys_it_was_checked_with() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let asked = Arc::new(AtomicUsize::new(0));
    let allowed = Arc::new(AtomicUsize::new(3));
    let (counting, allowing) = (Arc::clone(&asked), Arc::clone(&allowed));
    let mut b = NetBuilder::new();
    b.exposed();
    let crates = b.place::<u32>("Crates");
    b.key(crates, "number", move |n: &u32| {
        let at = counting.fetch_add(1, Ordering::SeqCst);
        assert!(at < allowing.load(Ordering::SeqCst), "asked again");
        *n
    });
    let mut net = b.build().unwrap();
    // The check of what the net keeps would ask the key function too.
    net.check_kept_answers(false);

    let placed = net.try_extend(crates, [1, 2, 3]).expect("placed whole");
    assert_eq!(placed, ids(&net, crates.id()));
    assert_eq!(asked.load(Ordering::SeqCst), 3, "each worked out once");

    // Setting works out the keys of the tokens it puts in alone: the
    // leaving tokens go by the keys kept beside them.
    asked.store(0, Ordering::SeqCst);
    allowed.store(2, Ordering::SeqCst);
    net.try_set_tokens(crates, [4, 5]).expect("set whole");
    assert_eq!(values(&net, crates.id()), [4, 5]);
    assert_eq!(asked.load(Ordering::SeqCst), 2);
}

#[test]
fn a_place_can_hold_tokens_that_cannot_be_cloned() {
    let mut b = NetBuilder::new();
    let connections = b.place_no_clone::<Connection>("Connections");
    b.port(connections);
    b.seed(connections, [Connection { host: "a".into() }]);
    let mut net = b.build().unwrap();
    let token = net.put(connections, Connection { host: "b".into() });

    assert_eq!(net.count(connections.id()), 2);
    assert_eq!(
        net.token::<Connection>(connections.id(), token)
            .unwrap()
            .host,
        "b"
    );
    assert_eq!(
        net.label(connections.id(), token).unwrap(),
        "Connection { host: \"b\" }"
    );
}

#[test]
fn duplicate_place_names_are_a_build_error() {
    let mut b = NetBuilder::new();
    let _ = b.place::<u32>("Inbox");
    let _ = b.place_no_clone::<Connection>("Inbox");

    match b.build() {
        Err(BuildError::DuplicatePlaceName { name, .. }) => assert_eq!(name, "Inbox"),
        other => panic!("expected a duplicate name error, got {other:?}"),
    }
}

#[cfg(feature = "serde")]
#[test]
fn json_is_available_only_for_places_marked_serializable() {
    let mut b = NetBuilder::new();
    let counts = b.place::<u32>("Counts");
    let notes = b.place::<String>("Notes");
    b.serializable(counts);
    b.port(counts);
    b.port(notes);
    let mut net = b.build().unwrap();

    let counted = net.put(counts, 7);
    let noted = net.put(notes, String::from("hi"));

    assert_eq!(
        net.json(counts.id(), counted),
        Some(Ok(petritype::serde_json::json!(7)))
    );
    assert_eq!(net.json(notes.id(), noted), None, "not marked serializable");
    assert_eq!(net.json(counts.id(), noted), None, "no such token here");
}

#[test]
fn ids_can_be_made_from_their_numbers_and_parsed_from_their_text() {
    use petritype::{PlaceId, TokenId, TransitionId};

    let mut b = NetBuilder::new();
    let notes = b.place::<String>("Notes");
    b.port(notes);
    let mut net = b.build().unwrap();
    let token = net.put(notes, String::from("a"));

    // The first place is index 0; the number round-trips through Display.
    assert_eq!(PlaceId::new(0), notes.id());
    assert_eq!(PlaceId::new(0).index(), 0);
    assert_eq!(
        notes.id().to_string().parse::<PlaceId>().unwrap(),
        notes.id()
    );
    assert_eq!(TransitionId::new(3).index(), 3);
    assert_eq!("3".parse::<TransitionId>().unwrap(), TransitionId::new(3));
    assert_eq!(TokenId::new(token.get()), token);
    assert_eq!(token.to_string().parse::<TokenId>().unwrap(), token);
    assert!("x".parse::<TokenId>().is_err());

    // The topology carries the same numbers.
    assert_eq!(net.topology().places[0].id, PlaceId::new(0));

    // An id the net never issued is answered with nothing, not a panic.
    assert_eq!(net.label(PlaceId::new(99), token), None);
    assert_eq!(net.label(notes.id(), TokenId::new(99)), None);
    assert!(!net.is_switched_on(TransitionId::new(99)));
}
