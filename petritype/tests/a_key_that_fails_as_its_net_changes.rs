//! A key that cannot be worked out again as a net its token carries
//! changes, its function panicking or giving a number with a fraction that
//! is not finite, fails there (`rules/nets-and-tokens.md` 9, 12): the
//! change stands, and the token rests without keys until a later change
//! gives it lawful ones. While it rests so, no key function is asked of it,
//! by a read, as it moves or as it leaves; it is in no posting of the key
//! index, so a filter and a query by a key pass it over; and its keys read
//! empty.
//!
//! Each key function records its call and what it read, in order, so each
//! test shows what the library asked and when. The nets check nothing they
//! keep: that check asks the key functions too.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, PoisonError};

use petritype::{
    Filter, KeyFault, KeyRefused, KeyValue, Lent, Net, NetBuilder, PlaceRef, Query, Stepping,
    TakeArc, TokenId,
};

/// What the key functions were asked, in order.
#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<String>>>);

impl Asked {
    fn note(&self, call: String) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(call);
    }

    /// What was asked since the last take, taken.
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// The sum of the tokens of `place` in `net`.
fn sum(net: &Net, place: PlaceRef<i64>) -> i64 {
    net.tokens(place.id())
        .map(|(id, _)| *net.token::<i64>(place.id(), id).expect("a level"))
        .sum()
}

/// A place of tanks, each a net whose `Level` holds amounts, keyed by its
/// `level`, the sum of the amounts, and its `kind`. The `level` function
/// panics below empty and gives an infinity at exactly 50. `Drain` takes a
/// tank whose level is at least 0, `Scrap` any tank.
struct Tanks {
    net: Net,
    tanks: PlaceRef<Net>,
    level: PlaceRef<i64>,
    token: TokenId,
    asked: Asked,
}

fn tanks() -> Tanks {
    let asked = Asked::default();
    let mut inner = NetBuilder::new();
    let level = inner.place::<i64>("Level");
    inner.port(level);
    inner.seed(level, [1]);
    let tank = inner.build().expect("a tank");

    let mut b = NetBuilder::new();
    b.exposed();
    let tanks = b.place_nested::<Net>("Tanks");
    let drained = b.place_nested::<Net>("Drained");
    let scrapped = b.place_nested::<Net>("Scrapped");
    b.stepping(tanks, Stepping::Passive);
    let noted = asked.clone();
    b.key(tanks, "level", move |tank: &Net| {
        let total = sum(tank, level);
        noted.note(format!("level({total})"));
        assert!(total >= 0, "a tank below empty");
        if total == 50 {
            f64::INFINITY
        } else {
            total as f64
        }
    });
    let noted = asked.clone();
    b.key(tanks, "kind", move |tank: &Net| {
        noted.note(format!("kind({})", sum(tank, level)));
        "tank".to_owned()
    });
    b.seed(tanks, [tank]);
    b.transition(
        "Drain",
        (TakeArc::new(tanks)
            .filter(Filter::at_least("level", 0.0))
            .named("tank"),),
        (drained.named("drained").passing_on("tank"),),
        |tank: Lent<Net>| (tank.pass_on(),),
    )
    .inline();
    b.transition(
        "Scrap",
        (TakeArc::new(tanks).named("tank"),),
        (scrapped.named("scrapped").passing_on("tank"),),
        |tank: Lent<Net>| (tank.pass_on(),),
    )
    .inline();
    let mut net = b.build().expect("a place of tanks");
    net.check_kept_answers(false);
    let (token, _) = net.tokens(tanks.id()).next().expect("a tank");
    assert_eq!(asked.take(), ["level(1)", "kind(1)"], "the seed, once");
    Tanks {
        net,
        tanks,
        level,
        token,
        asked,
    }
}

impl Tanks {
    /// Puts `amount` in the tank's `Level`, a change of the net it carries.
    fn pour(&mut self, amount: i64) -> std::thread::Result<()> {
        let level = self.level;
        let (tanks, token) = (self.tanks.id(), self.token);
        catch_unwind(AssertUnwindSafe(|| {
            self.net
                .nested_scope(tanks, token, |nets| {
                    nets[0].1.put(level, amount);
                })
                .expect("the tank is there");
        }))
    }

    /// The tank's keys, as its place keeps them.
    fn keys(&self) -> Vec<(&'static str, KeyValue)> {
        self.net
            .keys(self.tanks.id(), self.token)
            .expect("Tanks declares keys")
            .iter()
            .map(|(name, value)| (name, value.clone()))
            .collect()
    }

    /// The tokens a query by `filter` finds.
    fn found(&self, filter: Filter) -> Vec<TokenId> {
        self.net
            .query_ids(&Query::from(filter))
            .expect("Tanks declares the key")
            .into_iter()
            .map(|(_, token)| token)
            .collect()
    }

    /// The amounts in the tank's `Level`.
    fn amounts(&self) -> Vec<i64> {
        let nets = self
            .net
            .nested(self.tanks.id(), self.token)
            .expect("the tank");
        let tank = nets[0].1;
        tank.tokens(self.level.id())
            .map(|(id, _)| *tank.token::<i64>(self.level.id(), id).expect("a level"))
            .collect()
    }
}

/// The key error a call panicked with.
fn refused(caught: std::thread::Result<()>) -> KeyRefused {
    let payload = caught.expect_err("the call meets the key's failure");
    *payload
        .downcast::<KeyRefused>()
        .expect("a key that fails is one kind of error")
}

/// The two ways a key fails as its token's net changes: its function
/// panics, or gives a number that is not finite. Each with the amount that
/// brings it about, what the `level` function is asked, and why it fails.
fn failures() -> [(i64, &'static [&'static str], KeyFault); 2] {
    [
        (
            -10,
            &["level(-9)"],
            KeyFault::Panicked("a tank below empty".to_owned()),
        ),
        (
            49,
            &["level(50)", "kind(50)"],
            KeyFault::NotFinite(KeyValue::Float(f64::INFINITY)),
        ),
    ]
}

/// The change stands; the token rests without keys, out of the index, so
/// that an equality on a key it had finds it no more; its keys read empty,
/// a distinct listing passes it over and a filter on an order keeps it
/// from its arc; and nothing reads asks its key functions again.
#[test]
fn the_change_stands_and_the_token_rests_without_keys() {
    for (amount, asked, why) in failures() {
        let mut f = tanks();
        assert_eq!(f.found(Filter::equal("kind", "tank")), [f.token]);

        let refused = refused(f.pour(amount));
        assert_eq!(
            (refused.place, refused.key, refused.token, &refused.why),
            (f.tanks.id(), "level", Some(f.token), &why),
            "{amount}"
        );
        assert_eq!(
            f.asked.take(),
            asked,
            "{amount}: asked once, as the change was whole"
        );
        assert_eq!(f.amounts(), [1, amount], "{amount}: the change stands");

        assert_eq!(f.keys(), [], "{amount}: it rests without keys");
        assert!(
            f.found(Filter::equal("kind", "tank")).is_empty(),
            "{amount}: out of the index, it equals nothing"
        );
        assert!(
            f.found(Filter::at_least("level", 0.0)).is_empty(),
            "{amount}"
        );
        let all = f.net.query(&Query::new()).expect("a query of all");
        assert_eq!(all.len(), 1, "{amount}: the tank is there");
        assert!(all[0].keys.is_empty(), "{amount}");
        assert!(f.net.distinct_values("kind", None).is_empty(), "{amount}");
        assert!(f.net.distinct_values("level", None).is_empty(), "{amount}");
        let drain = f.net.transition_named("Drain").expect("Drain");
        assert!(
            !f.net.enabled().contains(&drain),
            "{amount}: a missing key has no order"
        );
        assert_eq!(
            f.asked.take(),
            Vec::<String>::new(),
            "{amount}: no read asks"
        );
    }
}

/// A token at rest without keys leaves its place, and is taken, asking
/// no key function: by a removal, a set of its place's tokens, a firing
/// that takes it, named or not, and a run.
#[test]
fn a_token_without_keys_moves_and_leaves_asking_nothing() {
    type Leaves = fn(&mut Tanks);
    let ways: [(&str, Leaves); 5] = [
        ("remove", |f| {
            f.net.remove(f.tanks.id(), f.token).expect("there")
        }),
        ("set", |f| f.net.set_tokens(f.tanks, Vec::<Net>::new())),
        ("fire", |f| {
            let scrap = f.net.transition_named("Scrap").expect("Scrap");
            let fired = f.net.fire(scrap).expect("Scrap fires").expect("named");
            assert!(fired.outcome().is_some_and(petritype::Outcome::landed));
        }),
        ("unnamed fire", |f| {
            assert!(f.net.fire(None).expect("not refused").is_some());
        }),
        ("run", |f| {
            let summary = petritype::drivers::run(
                &mut f.net,
                petritype::drivers::Mode::Sequential,
                petritype::drivers::Limits::default(),
            )
            .expect("the run ends at rest");
            assert_eq!(summary.counts.landed, 1);
        }),
    ];
    for (how, leaves) in ways {
        let mut f = tanks();
        refused(f.pour(-10));
        f.asked.take();
        leaves(&mut f);
        assert_eq!(f.net.count(f.tanks.id()), 0, "{how}: the tank left");
        assert_eq!(f.asked.take(), Vec::<String>::new(), "{how}: nothing asked");
        assert!(f.net.distinct_values("kind", None).is_empty(), "{how}");
    }
}

/// A later change that gives the token lawful keys gives them back: asked
/// once, kept, and indexed, so that a query finds it again.
#[test]
fn a_later_lawful_change_gives_the_token_its_keys_again() {
    for (amount, _, _) in failures() {
        let mut f = tanks();
        refused(f.pour(amount));
        f.asked.take();
        f.pour(-amount + 3).expect("a lawful change");
        assert_eq!(
            f.asked.take(),
            ["level(4)", "kind(4)"],
            "{amount}: asked once"
        );
        assert_eq!(
            f.keys(),
            [
                ("level", KeyValue::Float(4.0)),
                ("kind", KeyValue::from("tank"))
            ],
            "{amount}"
        );
        assert_eq!(
            f.found(Filter::equal("kind", "tank")),
            [f.token],
            "{amount}"
        );
        assert_eq!(
            f.found(Filter::at_least("level", 4.0)),
            [f.token],
            "{amount}"
        );
        assert_eq!(
            f.asked.take(),
            Vec::<String>::new(),
            "{amount}: no read asks"
        );
    }
}

/// A token that rests without keys, taken and passed back to its place,
/// lands there: its keys are worked out as it lands, and a key that cannot
/// be read refuses it, so the firing fails and the token is back without
/// keys. Once its keys can be read, it lands with them.
#[test]
fn a_token_without_keys_passed_back_to_its_place_has_them_worked_out_as_it_lands() {
    let asked = Asked::default();
    let mut inner = NetBuilder::new();
    let level = inner.place::<i64>("Level");
    inner.port(level);
    inner.seed(level, [1]);
    let tank = inner.build().expect("a tank");
    let mut b = NetBuilder::new();
    b.exposed();
    let tanks = b.place_nested::<Net>("Tanks");
    b.stepping(tanks, Stepping::Passive);
    let noted = asked.clone();
    b.key(tanks, "level", move |tank: &Net| {
        let total = sum(tank, level);
        noted.note(format!("level({total})"));
        assert!(total >= 0, "a tank below empty");
        total
    });
    b.seed(tanks, [tank]);
    let turn = b
        .transition(
            "Turn",
            (TakeArc::new(tanks).named("tank"),),
            (tanks.named("back").passing_on("tank"),),
            |tank: Lent<Net>| (tank.pass_on(),),
        )
        .inline()
        .id();
    let mut net = b.build().expect("a place of tanks");
    net.check_kept_answers(false);
    let (token, _) = net.tokens(tanks.id()).next().expect("a tank");
    asked.take();
    let caught = catch_unwind(AssertUnwindSafe(|| {
        net.nested_scope(tanks.id(), token, |nets| {
            nets[0].1.put(level, -10);
        })
    }));
    refused(caught.map(drop));
    assert_eq!(asked.take(), ["level(-9)"]);

    let fired = net.fire(turn).expect("Turn fires").expect("named");
    let failed = fired
        .outcome()
        .and_then(|outcome| outcome.failure())
        .expect("it fails");
    let error = failed
        .error
        .downcast_ref::<KeyRefused>()
        .expect("its landing is refused for the key");
    assert_eq!((error.key, error.token), ("level", None));
    assert_eq!(asked.take(), ["level(-9)"], "asked as it lands, once");
    assert!(net.keys(tanks.id(), token).expect("keys").is_empty());

    net.nested_scope(tanks.id(), token, |nets| {
        nets[0].1.put(level, 20);
    })
    .expect("the tank is there");
    assert_eq!(asked.take(), ["level(11)"]);
    let fired = net.fire(turn).expect("Turn fires").expect("named");
    assert!(fired.outcome().is_some_and(petritype::Outcome::landed));
    assert_eq!(
        asked.take(),
        Vec::<String>::new(),
        "passed back, it keeps its keys"
    );
    assert_eq!(
        net.keys(tanks.id(), token).expect("keys").get("level"),
        Some(&KeyValue::Int(11))
    );
}
