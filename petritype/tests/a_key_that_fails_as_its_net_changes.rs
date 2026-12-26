//! A key that cannot be worked out again as a net its token carries
//! changes, its function panicking or giving a number with a fraction that
//! is not finite, fails there (`rules/nets-and-tokens.md` 9, 12): the
//! change stands, and the token rests without keys until a later change
//! gives it lawful ones. While it rests so, no key function is asked of it,
//! by a read, as it moves or as it leaves; it is in no posting of the key
//! index, so a filter and a query by a key pass it over; and its keys read
//! empty.
//!
//! Whoever made the change meets one kind of error, [`KeyRefused`], once the
//! change is whole and its events are lifted: it names the key, the place,
//! the token and the way down to the net the place is in, and keeps the
//! function's own failure. Where several carriers fail in one change, the
//! innermost goes on and the others are beside it; where the call fails of
//! its own, that goes on.
//!
//! Each key function records its call and what it read, in order, so each
//! test shows what the library asked and when. The nets check nothing they
//! keep: that check asks the key functions too.

use crate::support;
use support::gate;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, PoisonError};

use petritype::{
    Event, Filter, KeyFault, KeyRefused, KeyValue, Lent, Net, NetBuilder, NetId, PathStep, PlaceId,
    PlaceRef, Query, Stepping, TakeArc, TokenId,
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

// ----- whoever made the change meets the error ---------------------------------

/// The crates in `net`'s `Crates` and in the nets in its `Bays`, at any
/// depth.
fn crates_in(net: &Net) -> usize {
    let own = net
        .place_named("Crates")
        .map_or(0, |crates| net.count(crates));
    let inside = net.place_named("Bays").map_or(0, |bays| {
        net.tokens(bays)
            .map(|(token, _)| net.nested(bays, token).expect("a bay")[0].1)
            .map(crates_in)
            .sum()
    });
    own + inside
}

/// The places whose key functions panic, by name.
#[derive(Clone, Default)]
struct Fails(Arc<Mutex<Vec<&'static str>>>);

impl Fails {
    fn add(&self, place: &'static str) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(place);
    }

    fn has(&self, place: &str) -> bool {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&place)
    }
}

/// A port whose `Yards` holds a yard whose `Bays` holds a bay, each place
/// that holds nets keyed by `crates`, the crates inside at any depth, each
/// key function recording `Bays(n)` or `Yards(n)` and panicking while its
/// place is among `fails`. The bay's `Load` moves a crate from its
/// `Crates`, which holds two, to `Loaded`, inline unless on a thread, and
/// panics while `Load` is among `fails`; the nets inside take their turns
/// inner first.
struct Port {
    net: Net,
    yards: PlaceRef<Net>,
    bays: PlaceRef<Net>,
    crates: PlaceRef<u32>,
    loaded: PlaceRef<u32>,
    load: petritype::TransitionId,
    yard: TokenId,
    bay: TokenId,
    yard_id: NetId,
    asked: Asked,
    fails: Fails,
}

fn port(on_a_thread: bool) -> Port {
    let (asked, fails) = (Asked::default(), Fails::default());
    let counted = |place: &'static str| {
        let (asked, fails) = (asked.clone(), fails.clone());
        move |net: &Net| {
            let found = crates_in(net);
            asked.note(format!("{place}({found})"));
            assert!(!fails.has(place), "the {place} key broke");
            i64::try_from(found).expect("a count")
        }
    };

    let mut b = NetBuilder::new();
    b.exposed();
    let crates = b.place::<u32>("Crates");
    let loaded = b.place::<u32>("Loaded");
    b.seed(crates, [1, 2]);
    let breaks = fails.clone();
    let mut load = b.transition(
        "Load",
        (TakeArc::new(crates).named("crate"),),
        (loaded.named("out"),),
        move |crate_: Lent<u32>| {
            assert!(!breaks.has("Load"), "the crane broke");
            (*crate_,)
        },
    );
    if !on_a_thread {
        load.inline();
    }
    let load = load.id();
    let bay = b.build().expect("a bay");

    let mut b = NetBuilder::new();
    b.exposed();
    let bays = b.place_nested::<Net>("Bays");
    b.place::<u32>("Crates");
    b.key(bays, "crates", counted("Bays"));
    b.seed(bays, [bay]);
    let mut yard = b.build().expect("a yard");
    yard.check_kept_answers(false);

    let mut b = NetBuilder::new();
    b.exposed();
    let yards = b.place_nested::<Net>("Yards");
    b.key(yards, "crates", counted("Yards"));
    b.seed(yards, [yard]);
    let mut net = b.build().expect("a port");
    net.check_kept_answers(false);
    net.record_events(true);

    let (yard, _) = net.tokens(yards.id()).next().expect("a yard");
    let inside = net.nested(yards.id(), yard).expect("the yard")[0].1;
    let (bay, _) = inside.tokens(bays.id()).next().expect("a bay");
    let yard_id = inside.id();
    assert_eq!(asked.take(), ["Bays(2)", "Yards(2)"], "each seed, once");
    Port {
        net,
        yards,
        bays,
        crates,
        loaded,
        load,
        yard,
        bay,
        yard_id,
        asked,
        fails,
    }
}

impl Port {
    /// Calls `f` with the bay's net, through a scope of the yard and one of
    /// the bay, and gives what came of it.
    fn in_the_bay<R>(&mut self, f: impl FnOnce(&mut Net) -> R) -> std::thread::Result<R> {
        let (yards, bays, yard, bay) = (self.yards.id(), self.bays.id(), self.yard, self.bay);
        catch_unwind(AssertUnwindSafe(|| {
            self.net
                .nested_scope(yards, yard, |nets| {
                    nets[0]
                        .1
                        .nested_scope(bays, bay, |nets| f(&mut *nets[0].1))
                        .expect("the bay is there")
                })
                .expect("the yard is there")
        }))
    }

    /// The yard's net.
    fn yard_net(&self) -> &Net {
        self.net
            .nested(self.yards.id(), self.yard)
            .expect("the yard")[0]
            .1
    }

    /// The bay's net.
    fn bay_net(&self) -> &Net {
        self.yard_net()
            .nested(self.bays.id(), self.bay)
            .expect("the bay")[0]
            .1
    }

    /// The keys of the yard in `Yards` and of the bay in `Bays`.
    fn keys(&self) -> [Vec<(&'static str, KeyValue)>; 2] {
        let listed = |keys: petritype::Keys| {
            keys.iter()
                .map(|(name, value)| (name, value.clone()))
                .collect::<Vec<_>>()
        };
        [
            listed(self.net.keys(self.yards.id(), self.yard).expect("keys")),
            listed(
                self.yard_net()
                    .keys(self.bays.id(), self.bay)
                    .expect("keys"),
            ),
        ]
    }

    /// The step from the port into the yard.
    fn step_into_the_yard(&self) -> PathStep {
        PathStep::Token {
            place: self.yards.id(),
            token: self.yard,
            net: String::new(),
        }
    }

    /// What the port, the yard and the bay hold, as amounts.
    fn bay_holds(&self) -> (usize, usize) {
        let bay = self.bay_net();
        (bay.count(self.crates.id()), bay.count(self.loaded.id()))
    }
}

/// The words a key function's panic left in the error.
fn broke(place: &str) -> KeyFault {
    KeyFault::Panicked(format!("the {place} key broke"))
}

/// One change at depth two, a crate put in the bay through two scopes:
/// each carrier's key is worked out once, the innermost first. The failure
/// of the innermost that fails goes on, with the way down to the net its
/// place is in from the net the call was made on, and each other that
/// fails beside it; every carrier whose key failed rests without keys.
#[test]
fn a_change_at_depth_two_meets_the_innermost_failure_with_the_others_beside_it() {
    let crates = |n: i64| vec![("crates", KeyValue::Int(n))];
    for failing in [&["Bays"][..], &["Yards"], &["Bays", "Yards"]] {
        let mut f = port(false);
        for place in failing {
            f.fails.add(place);
        }
        let crates_handle = f.crates;
        let refused = refused(f.in_the_bay(|bay| {
            bay.put(crates_handle, 3);
        }));
        assert_eq!(
            f.asked.take(),
            ["Bays(3)", "Yards(3)"],
            "{failing:?}: each asked once, the innermost first"
        );
        let (bay_token, step_into_the_yard) = (f.bay, f.step_into_the_yard());
        let expected: (&str, PlaceId, TokenId, Vec<PathStep>, Vec<NetId>) = match failing[0] {
            "Bays" => (
                "Bays",
                f.bays.id(),
                bay_token,
                vec![step_into_the_yard],
                vec![f.yard_id],
            ),
            _ => ("Yards", f.yards.id(), f.yard, vec![], vec![]),
        };
        assert_eq!(
            (
                refused.name.as_str(),
                refused.place,
                refused.token.expect("it rests in its place"),
                refused.path.clone(),
                refused.nested_ids.clone(),
            ),
            expected,
            "{failing:?}"
        );
        assert_eq!((refused.key, &refused.why), ("crates", &broke(failing[0])));
        let beside: Vec<(&str, Option<TokenId>, usize)> = refused
            .also
            .iter()
            .map(|other| (other.name.as_str(), other.token, other.path.len()))
            .collect();
        if failing.len() == 2 {
            assert_eq!(
                beside,
                [("Yards", Some(f.yard), 0)],
                "the outer's beside it"
            );
            assert!(
                refused.to_string().contains("; then the key \"crates\""),
                "{refused}"
            );
        } else {
            assert!(beside.is_empty(), "{failing:?}");
        }
        let [yard_keys, bay_keys] = f.keys();
        assert_eq!(
            yard_keys,
            if failing.contains(&"Yards") {
                vec![]
            } else {
                crates(3)
            },
            "{failing:?}"
        );
        assert_eq!(
            bay_keys,
            if failing.contains(&"Bays") {
                vec![]
            } else {
                crates(3)
            },
            "{failing:?}"
        );
        assert_eq!(f.bay_holds(), (3, 0), "{failing:?}: the change stands");
        assert_eq!(
            f.asked.take(),
            Vec::<String>::new(),
            "{failing:?}: no read asks"
        );
    }
}

/// An unnamed fire of the port, a deep step, launches the bay's `Load`,
/// which takes a crate, and lands it within the call: two changes of the
/// bay's net in one call, which asks each carrier once. The firing lands,
/// its events are lifted into the port's record, and the call panics with
/// the innermost failure, the other beside it.
#[test]
fn a_deep_step_that_lands_in_a_carried_net_meets_the_failure_once_it_has_landed() {
    for failing in [&["Bays"][..], &["Bays", "Yards"]] {
        let mut f = port(false);
        for place in failing {
            f.fails.add(place);
        }
        let caught = catch_unwind(AssertUnwindSafe(|| drop(f.net.fire(None))));
        let refused = refused(caught);
        assert_eq!(
            f.asked.take(),
            ["Bays(1)", "Yards(1)"],
            "{failing:?}: once, as the call ended"
        );
        assert_eq!(
            (
                refused.place,
                refused.token,
                refused.path.clone(),
                refused.nested_ids.clone()
            ),
            (
                f.bays.id(),
                Some(f.bay),
                vec![f.step_into_the_yard()],
                vec![f.yard_id]
            ),
            "{failing:?}"
        );
        let beside: Vec<&str> = refused
            .also
            .iter()
            .map(|other| other.name.as_str())
            .collect();
        assert_eq!(beside, failing[1..], "{failing:?}");
        assert_eq!(f.bay_holds(), (1, 1), "{failing:?}: it landed");
        let landed = f.net.drain_events().any(|event| {
            matches!(&event, Event::Nested { event, .. }
                if matches!(&**event, Event::Nested { event, .. }
                    if matches!(**event, Event::Landed { .. })))
        });
        assert!(landed, "{failing:?}: its events are lifted");
        assert_eq!(f.keys()[1], [], "{failing:?}: the bay rests without keys");
    }
}

/// A firing on a thread launched in the bay lands in a later call of the
/// port, its catch-up, which meets the failure there, once it has landed,
/// with the way down through the levels it landed by.
#[test]
fn a_firing_that_lands_in_a_later_call_meets_the_failure_in_that_call() {
    let mut f = port(true);
    let returns = gate::Returns::of(&mut f.net);
    let load = f.load;
    let firing = f
        .in_the_bay(|bay| bay.fire(load).expect("Load fires").expect("named"))
        .expect("the launch fails no key");
    assert_eq!(
        f.asked.take(),
        ["Bays(1)", "Yards(1)"],
        "the launch took a crate"
    );
    f.fails.add("Bays");
    returns.next();
    let caught = catch_unwind(AssertUnwindSafe(|| drop(f.net.catch_up().unwrap())));
    let refused = refused(caught);
    assert!(firing.outcome().is_some_and(petritype::Outcome::landed));
    assert_eq!(
        f.asked.take(),
        ["Bays(1)", "Yards(1)"],
        "the landing asked each once"
    );
    assert_eq!(
        (
            refused.place,
            refused.token,
            refused.path.clone(),
            refused.nested_ids.clone()
        ),
        (
            f.bays.id(),
            Some(f.bay),
            vec![f.step_into_the_yard()],
            vec![f.yard_id]
        )
    );
    assert_eq!(f.bay_holds(), (1, 1));
    assert_eq!(f.keys()[1], []);
}

/// Where the call that made the change fails of its own, a scope whose
/// closure panics after its change, that panic goes on, and the key's
/// failure is logged. A firing inside that fails is no failure of the call:
/// a deep step whose firing fails, its crate back, meets the key's.
#[test]
fn a_call_that_fails_of_its_own_goes_on_with_its_failure() {
    let mut f = port(false);
    f.fails.add("Bays");
    let crates = f.crates;
    let caught = f.in_the_bay(|bay| {
        bay.put(crates, 3);
        panic!("the closure broke");
    });
    let payload = caught.expect_err("the closure panicked");
    assert_eq!(payload.downcast_ref::<&str>(), Some(&"the closure broke"));
    assert_eq!(f.asked.take(), ["Bays(3)", "Yards(3)"]);
    assert_eq!(f.keys()[1], [], "the bay rests without keys");

    let mut f = port(false);
    f.fails.add("Bays");
    f.fails.add("Load");
    let caught = catch_unwind(AssertUnwindSafe(|| drop(f.net.fire(None))));
    let refused = refused(caught);
    assert_eq!((refused.place, refused.token), (f.bays.id(), Some(f.bay)));
    assert_eq!(
        f.asked.take(),
        ["Bays(2)", "Yards(2)"],
        "its launch took the crate, its failure put it back"
    );
    let failed = f.net.drain_events().any(|event| {
        matches!(&event, Event::Nested { event, .. }
            if matches!(&**event, Event::Nested { event, .. }
                if matches!(**event, Event::Failed { .. })))
    });
    assert!(failed, "the firing failed, as its event tells");
    assert_eq!(f.bay_holds(), (2, 0));
    assert_eq!(f.keys()[1], [], "the bay rests without keys");
}

/// A token in a subnet's port, reached through the place the net around
/// has for that port: its failure names the port in the subnet, the way
/// leading into the subnet.
#[test]
fn a_token_in_a_port_names_its_place_in_the_subnet() {
    let asked = Asked::default();
    let mut room = NetBuilder::new();
    let things = room.place::<u32>("Things");
    room.port(things);
    let room = room.build().expect("a room");

    let mut floor = NetBuilder::new();
    floor.exposed();
    let rooms = floor.place_nested::<Net>("Rooms");
    floor.port(rooms);
    let noted = asked.clone();
    floor.key(rooms, "things", move |room: &Net| {
        let held = room.count(things.id());
        noted.note(format!("Rooms({held})"));
        assert!(held < 1, "the Rooms key broke");
        i64::try_from(held).expect("a count")
    });
    floor.seed(rooms, [room]);
    let mut floor = floor.build().expect("a floor");
    floor.check_kept_answers(false);

    let mut b = NetBuilder::new();
    b.exposed();
    let level = b.subnet_place("Floor", floor);
    let door = b.port_of::<Net>(level, "Rooms");
    let mut world = b.build().expect("a world");
    world.check_kept_answers(false);
    let (token, _) = world.tokens(door.id()).next().expect("a room");
    let subnet = world.subnet(level.id()).expect("the floor");
    let (port, subnet_id) = (subnet.place_named("Rooms").expect("its port"), subnet.id());
    asked.take();

    let caught = catch_unwind(AssertUnwindSafe(|| {
        world
            .nested_scope(door.id(), token, |nets| {
                nets[0].1.put(things, 1);
            })
            .expect("the room is there");
    }));
    let refused = refused(caught);
    assert_eq!(asked.take(), ["Rooms(1)"]);
    assert_eq!(
        (
            refused.place,
            refused.name.as_str(),
            refused.token,
            refused.path.clone(),
            refused.nested_ids.clone(),
        ),
        (
            port,
            "Rooms",
            Some(token),
            vec![PathStep::Subnet { place: level.id() }],
            vec![subnet_id]
        )
    );
    assert!(world.keys(door.id(), token).expect("keys").is_empty());
}

// ----- a run ends on a key that fails, as on a failed firing -------------------

/// A run of the port, `run` or `run_indefinitely`, the second ended by
/// its signal should nothing else end it first.
fn ran(
    net: &mut Net,
    mode: petritype::drivers::Mode,
    how: &str,
    each_round: impl FnMut(&mut Net),
) -> Result<petritype::drivers::RunSummary, petritype::drivers::DriverError> {
    use petritype::drivers::{self, Limits, RunSignal};
    if how == "run" {
        return drivers::run(net, mode, Limits::default());
    }
    let signal = RunSignal::new();
    let _deadline = gate::Deadline::on(&signal);
    drivers::run_indefinitely(net, mode, None, &signal, each_round)
}

/// The key error a run ended with.
fn ended_on(
    ran: Result<petritype::drivers::RunSummary, petritype::drivers::DriverError>,
) -> KeyRefused {
    match ran {
        Err(petritype::drivers::DriverError::KeyRefused { error, .. }) => *error,
        other => panic!("the run ends on the key: {other:?}"),
    }
}

const MODES: [petritype::drivers::Mode; 2] = [
    petritype::drivers::Mode::Sequential,
    petritype::drivers::Mode::Concurrent,
];

/// A clock that stands still, or one that moves, whose source only the
/// test would move.
fn on_a_clock(net: &mut Net, moving: bool) {
    let nine = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_798_016_400);
    let clock = petritype::Clock::simulated(nine)
        .rate(if moving { 1.0 } else { 0.0 })
        .source(petritype::ManualTime::new(nine));
    net.set_clock(clock).expect("nothing in flight");
}

/// The bay's first `Load` takes a crate, and the key of the bay's carrier,
/// one net out, or of the yard's, two out, fails: the run ends with it as
/// a failed firing ends a run, by `run` and `run_indefinitely`, sequential
/// and concurrent, on a clock that stands still and one that moves. The
/// change stands, the firing in flight landed, and the second `Load` never
/// launched. A sequential run launches and lands it in one change, which
/// asks each carrier once; a concurrent run launches it in its launch phase
/// and lands it as it ends, two changes, the landing's failure beside the
/// launch's.
#[test]
fn a_key_that_fails_ends_a_run_as_a_failed_firing_ends_it() {
    for mode in MODES {
        for moving in [false, true] {
            for failing in ["Bays", "Yards"] {
                for how in ["run", "run_indefinitely"] {
                    let case = format!("{mode:?}, moving {moving}, {failing}, {how}");
                    let mut f = port(false);
                    on_a_clock(&mut f.net, moving);
                    f.fails.add(failing);
                    let refused = ended_on(ran(&mut f.net, mode, how, |_| {}));
                    let expected = if failing == "Bays" {
                        (
                            f.bays.id(),
                            f.bay,
                            vec![f.step_into_the_yard()],
                            vec![f.yard_id],
                        )
                    } else {
                        (f.yards.id(), f.yard, vec![], vec![])
                    };
                    assert_eq!(
                        (
                            refused.place,
                            refused.token.expect("a token at rest"),
                            refused.path.clone(),
                            refused.nested_ids.clone()
                        ),
                        expected,
                        "{case}"
                    );
                    assert_eq!(refused.why, broke(failing), "{case}");
                    let beside: Vec<&str> = refused
                        .also
                        .iter()
                        .map(|other| other.name.as_str())
                        .collect();
                    let changes = changes(mode);
                    assert_eq!(
                        beside,
                        vec![failing; changes - 1],
                        "{case}: a landing's of its own, beside"
                    );
                    assert_eq!(
                        f.asked.take(),
                        ["Bays(1)", "Yards(1)"].repeat(changes),
                        "{case}"
                    );
                    assert_eq!(
                        f.bay_holds(),
                        (1, 1),
                        "{case}: one landed, none more launched"
                    );
                    assert!(f.net.in_flight().is_empty(), "{case}");
                    let [yard_keys, bay_keys] = f.keys();
                    let keyless = if failing == "Bays" {
                        bay_keys
                    } else {
                        yard_keys
                    };
                    assert_eq!(keyless, [], "{case}: it rests without keys");
                    assert_eq!(f.asked.take(), Vec::<String>::new(), "{case}: no read asks");
                }
            }
        }
    }
}

/// How many changes a run in `mode` makes of an inline firing inside: its
/// launch and its landing are one in a sequential run, two in a concurrent
/// one.
fn changes(mode: petritype::drivers::Mode) -> usize {
    match mode {
        petritype::drivers::Mode::Sequential => 1,
        _ => 2,
    }
}

/// Both carriers fail: the innermost's failure ends the run, the outer's
/// beside it, then a landing's of its own.
#[test]
fn where_two_carriers_fail_the_innermost_ends_the_run() {
    for mode in MODES {
        let mut f = port(false);
        f.fails.add("Bays");
        f.fails.add("Yards");
        let refused = ended_on(ran(&mut f.net, mode, "run", |_| {}));
        assert_eq!(refused.name, "Bays", "{mode:?}");
        let beside: Vec<&str> = refused
            .also
            .iter()
            .map(|other| other.name.as_str())
            .collect();
        assert_eq!(
            beside,
            ["Bays", "Yards"].repeat(changes(mode))[1..],
            "{mode:?}"
        );
        assert_eq!(f.bay_holds(), (1, 1), "{mode:?}");
    }
}

/// The program's input to a run, a crate its `each_round` puts in the
/// empty bay, is a change of the run's: the yard's key fails there, and
/// the run ends before `Load`, which the crate enables, launches.
#[test]
fn input_that_fails_a_key_ends_the_run_before_anything_launches() {
    for mode in MODES {
        let mut f = port(false);
        let crates = f.crates;
        f.in_the_bay(|bay| bay.set_tokens(crates, Vec::<u32>::new()))
            .expect("the bay empties");
        f.asked.take();
        f.fails.add("Yards");
        let (yards, bays, yard, bay) = (f.yards.id(), f.bays.id(), f.yard, f.bay);
        let mut given = false;
        let refused = ended_on(ran(&mut f.net, mode, "run_indefinitely", |net| {
            if std::mem::replace(&mut given, true) {
                return;
            }
            net.nested_scope(yards, yard, |nets| {
                nets[0]
                    .1
                    .nested_scope(bays, bay, |nets| {
                        nets[0].1.put(crates, 5);
                    })
                    .expect("the bay")
            })
            .expect("the yard");
        }));
        assert_eq!(
            (refused.place, refused.token),
            (f.yards.id(), Some(f.yard)),
            "{mode:?}"
        );
        assert_eq!(
            f.asked.take(),
            ["Bays(1)", "Yards(1)"],
            "{mode:?}: asked once each"
        );
        assert_eq!(
            f.bay_holds(),
            (1, 0),
            "{mode:?}: the input stands, and nothing launched"
        );
    }
}

/// A firing the program launched on a thread is in flight as a run that
/// is stopped already starts: the run lands it as it ends, the bay's key
/// fails there, and the run ends with it.
#[test]
fn a_key_that_fails_as_a_stopped_run_lands_what_is_in_flight_ends_it() {
    use petritype::drivers::{self, RunSignal};
    for mode in MODES {
        let mut f = port(true);
        let load = f.load;
        f.in_the_bay(|bay| bay.fire(load).expect("Load fires").expect("named"))
            .expect("the launch fails no key");
        assert_eq!(f.asked.take(), ["Bays(1)", "Yards(1)"], "{mode:?}");
        f.fails.add("Bays");
        let signal = RunSignal::new();
        signal.stop();
        let refused = ended_on(drivers::run_indefinitely(
            &mut f.net,
            mode,
            None,
            &signal,
            |_| {},
        ));
        assert_eq!(
            (refused.place, refused.token),
            (f.bays.id(), Some(f.bay)),
            "{mode:?}"
        );
        assert_eq!(f.asked.take(), ["Bays(1)", "Yards(1)"], "{mode:?}");
        assert_eq!(f.bay_holds(), (1, 1), "{mode:?}: it landed");
        assert_eq!(f.keys()[1], [], "{mode:?}");
    }
}
