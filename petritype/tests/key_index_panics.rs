//! A key function that panics leaves a place and its key index agreeing:
//! each writer reads a token's keys, old and new, before the token moves or
//! changes, so a panic comes before anything does and the token is where it
//! was, indexed as it was. A query asks the index, so it answers with what
//! the place holds.
//!
//! A key function should not panic (`NetBuilder::key`): what a firing does
//! when one does is not these tests' subject, only that the marking and the
//! index stay one.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};

use petritype::{
    Filter, KeyFault, KeyRefused, Lent, Net, NetBuilder, NetError, PlaceRef, Query, TakeArc,
    TokenId,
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
    Fixture {
        net: b.build().expect("a keyed place"),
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
fn a_remove_whose_keys_panic_leaves_the_token_where_it_was() {
    let mut f = fixture();
    let (bram, _) = held(&f.net, f.names)[1].clone();
    let names = f.names.id();
    broken(&mut f, "Bram", |net| net.remove(names, bram));
    agree(&f, &["Ada", "Bram"]);
}

#[test]
fn a_set_tokens_whose_keys_panic_on_the_way_out_clears_nothing() {
    let mut f = fixture();
    let names = f.names;
    broken(&mut f, "Bram", |net| {
        net.set_tokens(names, Vec::<String>::new())
    });
    agree(&f, &["Ada", "Bram"]);
}

#[test]
fn a_take_whose_keys_panic_leaves_the_token_in_its_place() {
    let mut f = fixture();
    broken(&mut f, "Ada", |net| net.step_one());
    agree(&f, &["Ada", "Bram"]);
}
