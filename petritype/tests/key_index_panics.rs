//! A token's keys are worked out as it lands and kept beside it, so a
//! removal, a set of a place's tokens and a take ask no key function: the
//! token leaves by the keys kept, and the place and its key index agree.
//! Where a key function is asked and panics, the place and the index still
//! agree: a token's new keys are worked out before it enters or is replaced,
//! and a token whose keys could not be worked out again after a net it
//! carries changed keeps none, and has them worked out at each use, before
//! it moves, so a panic comes before anything does and the token is where it
//! was, indexed as it was. A query asks the index, so it answers with what
//! the place holds.
//!
//! A key function should not panic, nor read anything but its token
//! (`NetBuilder::key`): these fixtures do both on purpose, so their nets do
//! not check what they keep, a check that asks the key functions too. What
//! a firing does when one panics is not these tests' subject, only that the
//! marking and the index stay one.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};

use petritype::{
    Filter, KeyFault, KeyRefused, KeyValue, Lent, Net, NetBuilder, NetError, PlaceRef, Query,
    TakeArc, TokenId,
};

mod support;
use support::Waiting;

/// A place of names keyed by the name, whose key function panics on the name
/// in `fragile` while there is one, and a transition that takes a name out
/// of it.
struct Fixture {
    net: Net,
    names: PlaceRef<String>,
    fragile: Arc<Mutex<Option<&'static str>>>,
}

fn fixture() -> Fixture {
    let fragile: Arc<Mutex<Option<&'static str>>> = Arc::default();
    let mut b = NetBuilder::new();
    let names = b.place::<String>("Names");
    let gone = b.place::<String>("Gone");
    b.port(names);
    let breaks = Arc::clone(&fragile);
    b.key(names, "name", move |name: &String| {
        let fragile = *breaks
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        assert!(
            fragile != Some(name.as_str()),
            "the key function broke on {name}"
        );
        name.clone()
    });
    b.seed(names, ["Ada".to_owned(), "Bram".to_owned()]);
    b.transition(
        "Leave",
        (TakeArc::new(names).named("names"),),
        (gone.named("gone").passing_on("names"),),
        |name: Lent<String>| (name.pass_on(),),
    );
    let mut net = b.build().expect("a keyed place");
    net.check_kept_answers(false);
    Fixture {
        net,
        names,
        fragile,
    }
}

/// The tokens the place holds, by id, with their names.
fn held(net: &Net, names: PlaceRef<String>) -> Vec<(TokenId, String)> {
    net.tokens(names.id())
        .map(|(id, _)| (id, net.token::<String>(names.id(), id).unwrap().clone()))
        .collect()
}

/// The token the index names for `name`, if any.
fn indexed(net: &Net, name: &str) -> Vec<TokenId> {
    net.query(&Query::from(Filter::equal("name", name)))
        .expect("Names declares name")
        .into_iter()
        .map(|found| found.token)
        .collect()
}

/// The place and the index say the same: each token held is found by its
/// name, and nothing else is found.
fn agree(f: &Fixture, names: &[&str]) {
    let held = held(&f.net, f.names);
    assert_eq!(
        held.iter()
            .map(|(_, name)| name.as_str())
            .collect::<Vec<_>>(),
        names
    );
    for (token, name) in &held {
        assert_eq!(indexed(&f.net, name), [*token], "{name} indexed");
    }
}

/// Runs `act` while the key function would panic on `name`, were it asked,
/// and gives what it returned.
fn unasked<R>(f: &mut Fixture, name: &'static str, act: impl FnOnce(&mut Net) -> R) -> R {
    *f.fragile.lock().unwrap() = Some(name);
    let outcome = catch_unwind(AssertUnwindSafe(|| act(&mut f.net)));
    *f.fragile
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    outcome.expect("no key function is asked")
}

/// Runs `act` while the key function panics on `name`.
fn broken<R>(f: &mut Fixture, name: &'static str, act: impl FnOnce(&mut Net) -> R) {
    *f.fragile.lock().unwrap() = Some(name);
    let outcome = catch_unwind(AssertUnwindSafe(|| act(&mut f.net)));
    *f.fragile
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    assert!(outcome.is_err(), "the key function panicked");
}

#[test]
fn a_put_whose_keys_panic_adds_nothing() {
    let mut f = fixture();
    let names = f.names;
    broken(&mut f, "Cato", |net| net.put(names, "Cato".to_owned()));
    agree(&f, &["Ada", "Bram"]);
    assert!(indexed(&f.net, "Cato").is_empty());
}

/// A key function that panics on the value a replace brings is caught: the
/// replace is refused, naming the key, and the old token stays, indexed.
#[test]
fn a_replace_whose_new_keys_panic_is_refused_and_keeps_the_old_token_indexed() {
    let mut f = fixture();
    let (ada, _) = held(&f.net, f.names)[0].clone();
    *f.fragile.lock().unwrap() = Some("Cato");
    let refused = f.net.replace(f.names, ada, "Cato".to_owned());
    *f.fragile.lock().unwrap() = None;
    assert!(
        matches!(&refused, Err(NetError::KeyRefused(KeyRefused { key: "name", why: KeyFault::Panicked(message), .. }))
            if message.contains("the key function broke on Cato")),
        "{refused:?}"
    );
    agree(&f, &["Ada", "Bram"]);
}

/// An inject whose key function panics is refused the same way, the net
/// unchanged.
#[test]
fn an_inject_whose_keys_panic_is_refused() {
    let mut f = fixture();
    *f.fragile.lock().unwrap() = Some("Cato");
    let refused = f.net.try_put(f.names, "Cato".to_owned());
    *f.fragile.lock().unwrap() = None;
    assert!(
        matches!(
            &refused,
            Err(NetError::KeyRefused(KeyRefused {
                why: KeyFault::Panicked(_),
                ..
            }))
        ),
        "{refused:?}"
    );
    agree(&f, &["Ada", "Bram"]);
}

#[test]
fn a_remove_asks_no_key_function() {
    let mut f = fixture();
    let (bram, _) = held(&f.net, f.names)[1].clone();
    let names = f.names.id();
    let removed = unasked(&mut f, "Bram", |net| net.remove(names, bram));
    removed.expect("removed");
    agree(&f, &["Ada"]);
    assert!(indexed(&f.net, "Bram").is_empty());
}

#[test]
fn a_set_tokens_asks_no_key_function_of_the_tokens_leaving() {
    let mut f = fixture();
    let names = f.names;
    unasked(&mut f, "Bram", |net| {
        net.set_tokens(names, ["Cato".to_owned()]);
    });
    agree(&f, &["Cato"]);
    assert!(indexed(&f.net, "Bram").is_empty());
}

#[test]
fn a_take_asks_no_key_function() {
    let mut f = fixture();
    let fired = unasked(&mut f, "Ada", |net| net.step_one());
    assert!(fired.expect("not refused").is_some(), "Leave fired");
    agree(&f, &["Bram"]);
    assert!(indexed(&f.net, "Ada").is_empty());
}

// ----- a token whose keys are not kept -------------------------------------

/// A place of boxes, each a net with things in `Things`, keyed by how many
/// it holds, whose key function panics while `fragile` is set, and a
/// transition that takes a box out of it. One box, holding one thing.
struct Boxes {
    net: Net,
    boxes: PlaceRef<Net>,
    things: PlaceRef<u32>,
    token: TokenId,
    fragile: Arc<Mutex<bool>>,
}

fn boxes() -> Boxes {
    let fragile: Arc<Mutex<bool>> = Arc::default();
    let mut inner = NetBuilder::new();
    let things = inner.place::<u32>("Things");
    inner.port(things);
    inner.seed(things, [1]);
    let one = inner.build().expect("a box");
    let mut b = NetBuilder::new();
    b.exposed();
    let boxes = b.place_nested::<Net>("Boxes");
    let gone = b.place_nested::<Net>("Gone");
    let breaks = Arc::clone(&fragile);
    b.key(boxes, "things", move |held: &Net| {
        assert!(!*breaks.lock().unwrap(), "the key function broke");
        let things = held.place_named("Things").expect("a box has things");
        i64::try_from(held.count(things)).expect("a count")
    });
    b.seed(boxes, [one]);
    b.transition(
        "Leave",
        (TakeArc::new(boxes).named("boxes"),),
        (gone.named("gone").passing_on("boxes"),),
        |held: Lent<Net>| (held.pass_on(),),
    );
    let mut net = b.build().expect("a keyed place of nets");
    net.check_kept_answers(false);
    let (token, _) = net.tokens(boxes.id()).next().expect("a box");
    Boxes {
        net,
        boxes,
        things,
        token,
        fragile,
    }
}

impl Boxes {
    /// Puts one more thing in the box.
    fn add_a_thing(&mut self) {
        let things = self.things;
        self.net
            .nested_scope(self.boxes.id(), self.token, |nets| nets[0].1.put(things, 1))
            .expect("the box is there");
    }

    /// Puts one more thing in the box while the key function panics: the
    /// thing stays, and the box keeps no keys, which could not be worked
    /// out again.
    fn add_a_thing_unkept(&mut self) {
        *self.fragile.lock().unwrap() = true;
        let caught = catch_unwind(AssertUnwindSafe(|| self.add_a_thing()));
        assert!(caught.is_err(), "the key function's panic comes out");
        let held = &self
            .net
            .nested(self.boxes.id(), self.token)
            .expect("the box")[0]
            .1;
        let things = held.place_named("Things").unwrap();
        assert_eq!(held.count(things), 2, "the thing stays");
    }

    /// The box's keys read, while the key function panics or not.
    fn things(&self, fragile: bool) -> std::thread::Result<Option<KeyValue>> {
        *self.fragile.lock().unwrap() = fragile;
        let read = catch_unwind(AssertUnwindSafe(|| {
            self.net
                .keys(self.boxes.id(), self.token)
                .and_then(|keys| keys.get("things").cloned())
        }));
        *self
            .fragile
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = false;
        read
    }
}

/// A box whose keys could not be worked out again after its net changed
/// keeps none: each read works them out as it is made, failing as such a
/// read did before keys were kept, until a change lets them be worked out
/// again, and they are kept once more.
#[test]
fn a_token_whose_keys_could_not_be_worked_out_again_has_them_worked_out_at_each_read() {
    let mut f = boxes();
    assert_eq!(f.things(true).expect("kept"), Some(KeyValue::Int(1)));
    f.add_a_thing_unkept();
    assert!(f.things(true).is_err(), "worked out as it is read");
    assert_eq!(f.things(false).expect("read"), Some(KeyValue::Int(2)));

    *f.fragile.lock().unwrap() = false;
    f.add_a_thing();
    assert_eq!(f.things(true).expect("kept again"), Some(KeyValue::Int(3)));
    let found = f
        .net
        .query_ids(&Query::from(Filter::equal("things", 3)))
        .expect("Boxes declares things");
    assert_eq!(found, [(f.boxes.id(), f.token)]);
}

/// A way a box may leave its place.
type Leaves = fn(&mut Net, PlaceRef<Net>, TokenId);

/// A box that keeps no keys has them worked out as it leaves, before it
/// moves: a key function that panics then leaves it where it was, whether
/// it is removed, its place set, or a firing takes it; and once the key
/// function answers, it leaves.
#[test]
fn a_token_that_keeps_no_keys_and_whose_keys_panic_stays_where_it_was() {
    let mut f = boxes();
    f.add_a_thing_unkept();
    let (boxes, token) = (f.boxes, f.token);
    let tries: [(&str, Leaves); 3] = [
        ("remove", |net, boxes, token| {
            drop(net.remove(boxes.id(), token))
        }),
        ("set", |net, boxes, _| {
            net.set_tokens(boxes, Vec::<Net>::new())
        }),
        ("take", |net, _, _| drop(net.step_one())),
    ];
    for (what, try_it) in tries {
        let caught = catch_unwind(AssertUnwindSafe(|| try_it(&mut f.net, boxes, token)));
        assert!(
            caught.is_err(),
            "{what}: the key function's panic comes out"
        );
        assert_eq!(
            f.net
                .tokens(boxes.id())
                .map(|(id, _)| id)
                .collect::<Vec<_>>(),
            [token],
            "{what}: the box is where it was"
        );
        assert!(f.net.in_flight().is_empty(), "{what}: nothing in flight");
    }

    *f.fragile.lock().unwrap() = false;
    assert!(
        f.net.step_one().expect("not refused").is_some(),
        "Leave fires"
    );
    assert_eq!(f.net.count(boxes.id()), 0);
    let found = f
        .net
        .query_ids(&Query::from(Filter::equal("things", 2)))
        .expect("Boxes declares things");
    assert!(found.is_empty(), "the box left the index");
}
