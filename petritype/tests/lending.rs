//! A transition function is lent what it takes (DESIGN §6.2): the engine
//! keeps a taken token out of its place while the firing is in flight, so a
//! failed firing has every token back where it was, with its id, whatever
//! its type; a function passes a token on with `pass_on`; and a firing
//! lands all its outputs or none.

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use petritype::{
    Event, FailureKind, Filter, FiringFailed, Inputs, KeyFault, KeyRefused, Launch, Lent, Nested,
    Net, NetBuilder, NetError, NetId, OutputArc, Outputs, PassOn, PassOnFault, PassOnRefused,
    PlaceId, PlaceRef, Placement, PlacementFunction, Query, TakeArc, TokenId,
};

use crate::support;
use support::Waiting;
use support::gate::Gate;

/// A token that cannot be cloned.
#[derive(Debug, PartialEq)]
struct Crate(u32);

#[derive(Debug)]
struct Broken;

impl std::fmt::Display for Broken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("broken")
    }
}

impl std::error::Error for Broken {}

/// The ids in a place, in order.
fn ids<T>(net: &Net, place: PlaceRef<T>) -> Vec<TokenId> {
    net.tokens(place.id()).map(|(id, _)| id).collect()
}

/// The crates in a place, by number, in order.
fn crates(net: &Net, place: PlaceRef<Crate>) -> Vec<u32> {
    net.tokens(place.id())
        .map(|(_, value)| value.downcast_ref::<Crate>().unwrap().0)
        .collect()
}

/// The values in a place, in order.
fn values<T: Clone + 'static>(net: &Net, place: PlaceRef<T>) -> Vec<T> {
    net.tokens(place.id())
        .map(|(_, value)| value.downcast_ref::<T>().unwrap().clone())
        .collect()
}

/// The firing failure a step ended with.
fn failure(error: NetError) -> FiringFailed {
    match error {
        NetError::FiringFailed(failed) => failed,
        other => panic!("a failed firing, not {other:?}"),
    }
}

/// A place of crates numbered 1 to 5, keyed by whether the number is even,
/// that no one can clone, and `Pick`, which takes the first even crate: the
/// second, from the middle of the place, and fails, by an `Err` or a panic.
fn yard(panics: bool) -> (Net, PlaceRef<Crate>, petritype::TransitionId) {
    let mut b = NetBuilder::new();
    let yard = b.place_no_clone::<Crate>("Yard");
    let out = b.place_no_clone::<Crate>("Out");
    b.key(yard, "even", |c: &Crate| c.0.is_multiple_of(2));
    b.seed(yard, (1..=5).map(Crate));
    b.port(yard);
    let pick = b
        .transition(
            "Pick",
            (TakeArc::new(yard)
                .filter(Filter::equal("even", true))
                .named("crate"),),
            (out.named("out").passing_on("crate"),),
            move |picked: Lent<Crate>| -> Result<(PassOn<Crate>,), Broken> {
                if panics {
                    panic!("dropped crate {}", picked.0);
                }
                Err(Broken)
            },
        )
        .id();
    (b.build().expect("a yard"), yard, pick)
}

// ----- tokens always back, where they were ------------------------------------

/// A transition function that fails, by an `Err` or a panic, leaves the
/// token it took from the middle of its place where it was, with its id,
/// though no one can clone it; the same value, not a copy.
#[test]
fn a_failing_or_panicking_function_leaves_a_token_that_cannot_be_cloned_where_it_was() {
    for panics in [false, true] {
        let (mut net, yard, pick) = yard(panics);
        let before = ids(&net, yard);
        let second = net.token::<Crate>(yard.id(), before[1]).unwrap() as *const Crate;

        let failed = failure(net.fire_and_wait(pick).unwrap_err());

        assert_eq!(failed.transition, pick);
        assert_eq!(ids(&net, yard), before, "panics: {panics}");
        assert_eq!(crates(&net, yard), [1, 2, 3, 4, 5]);
        assert_eq!(
            net.token::<Crate>(yard.id(), before[1]).unwrap() as *const Crate,
            second,
            "the very value, never copied"
        );
        let found: Vec<TokenId> = net
            .query(&Query::from(Filter::equal("even", true)))
            .unwrap()
            .iter()
            .map(|found| found.token)
            .collect();
        assert_eq!(found, [before[1], before[3]], "indexed again");
    }
}

/// Two firings in flight that took tokens from one place fail in the
/// opposite order to their launches, each transition function held at a
/// gate of its own, a token put in meanwhile behind them: each token is
/// back where it was, among the others, with its id.
#[test]
fn two_firings_failing_out_of_order_put_their_tokens_back_where_they_were() {
    let (first_gate, second_gate) = (Gate::new(), Gate::new());
    let fails_at = |gate: Gate| {
        move |_: Lent<Crate>| -> Result<(), Broken> {
            gate.pass();
            Err(Broken)
        }
    };
    let mut b = NetBuilder::new();
    let yard = b.place_no_clone::<Crate>("Yard");
    b.seed(yard, (1..=4).map(Crate));
    b.port(yard);
    let first = b
        .transition(
            "First",
            (TakeArc::new(yard).named("a"),),
            (),
            fails_at(first_gate.clone()),
        )
        .id();
    let second = b
        .transition(
            "Second",
            (TakeArc::new(yard).named("a"),),
            (),
            fails_at(second_gate.clone()),
        )
        .id();
    let mut net = b.build().expect("a yard");
    let before = ids(&net, yard);

    // Two functions on threads at once.
    let two_threads = Launch {
        threads: NonZeroUsize::new(2),
        wait: false,
    };
    let one = net.fire_with(first, two_threads).unwrap().expect("named");
    let two = net.fire_with(second, two_threads).unwrap().expect("named");
    assert_eq!(ids(&net, yard), before[2..], "two out with their firings");
    let late = net.put(yard, Crate(5));

    second_gate.open();
    assert!(net.wait(&[two]).unwrap()[0].failure().is_some());
    assert_eq!(
        ids(&net, yard),
        [before[1], before[2], before[3], late],
        "the second firing's crate back in front, where it was"
    );
    first_gate.open();
    assert!(net.wait(&[one]).unwrap()[0].failure().is_some());
    assert_eq!(ids(&net, yard), [before.clone(), vec![late]].concat());
    assert_eq!(crates(&net, yard), [1, 2, 3, 4, 5]);
}

/// While its firing is in flight a taken token is out of its place: not
/// counted, listed or found by a query, and no other binding chooses it.
/// When the firing lands it is gone; when it fails it is back.
#[test]
fn a_taken_token_is_not_counted_listed_queried_or_bound_while_its_firing_is_in_flight() {
    let mut b = NetBuilder::new();
    let yard = b.place_no_clone::<Crate>("Yard");
    let out = b.place_no_clone::<Crate>("Out");
    b.key(yard, "n", |c: &Crate| i64::from(c.0));
    b.seed(yard, [Crate(1), Crate(2)]);
    let first = b
        .transition(
            "First",
            (TakeArc::new(yard).named("a"),),
            (out.named("out").passing_on("a"),),
            |c: Lent<Crate>| (c.pass_on(),),
        )
        .id();
    let other = b
        .transition(
            "Other",
            (TakeArc::new(yard).filter(Filter::equal("n", 1)).named("a"),),
            (out.named("out").passing_on("a"),),
            |c: Lent<Crate>| (c.pass_on(),),
        )
        .id();
    let mut net = b.build().expect("a yard");
    let [one, two] = ids(&net, yard)[..] else {
        panic!("two crates")
    };

    let firing = net.fire(first).unwrap().expect("named");
    assert_eq!(net.count(yard.id()), 1, "not counted");
    assert_eq!(ids(&net, yard), [two], "not listed");
    assert!(
        net.query(&Query::from(Filter::equal("n", 1)))
            .unwrap()
            .is_empty(),
        "not found by a query"
    );
    assert!(net.token::<Crate>(yard.id(), one).is_none());
    assert!(
        !net.transition_status(other).unwrap().enabled,
        "no other binding chooses it: the only crate 1 is out"
    );
    assert!(net.wait(&[firing]).unwrap()[0].landed());
    assert_eq!(crates(&net, out), [1], "passed on");
    assert_eq!(ids(&net, yard), [two]);
}

/// A save in flight holds only landed work: the token a firing took is
/// written where it was, as if the firing had not been launched.
#[cfg(feature = "serde")]
#[test]
fn a_save_in_flight_writes_the_taken_token_back_in_its_place() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.serializable(inbox);
    b.serializable(out);
    b.seed(inbox, [1, 2, 3]);
    let double = b
        .transition(
            "Double",
            (TakeArc::new(inbox)
                .filter(Filter::function("two", |n: &u32| *n == 2))
                .named("n"),),
            (out.named("out"),),
            |n: Lent<u32>| (*n * 2,),
        )
        .id();
    let mut net = b.build().unwrap();
    let before = net.export_marking().unwrap();

    let firing = net.fire(double).unwrap().expect("named");
    assert_eq!(values(&net, inbox), [1, 3]);
    let saved = net.export_marking().unwrap();
    assert_eq!(saved, before, "2 written back between 1 and 3");
    net.wait(&[firing]).unwrap();
    assert_eq!(values(&net, out), [4]);
}

/// A save in flight writes a token that carries a net, which its firing
/// took, back in its place with its net as it was, though the transition
/// function has written into the net: what the function wrote lands with
/// the firing, and a save holds landed work.
#[cfg(feature = "serde")]
#[test]
fn a_save_in_flight_writes_a_carrier_back_with_its_net_as_it_was() {
    let mut templates = petritype::Templates::new();
    templates.register("Post", |_: &petritype::Params| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<String>("Inbox");
        b.serializable(inbox);
        b.port(inbox);
        b.build()
    });
    let mut b = NetBuilder::new();
    b.templates(&templates);
    let posts = b.place_nested::<Net>("Posts");
    b.serializable(posts);
    b.seed(
        posts,
        [templates.build("Post", &petritype::Params::new()).unwrap()],
    );
    let deliver = b
        .transition(
            "Deliver",
            (TakeArc::new(posts).reaching(["Inbox"]).named("post"),),
            (posts.named("posts").passing_on("post"),),
            move |post: Lent<Net>| {
                let inbox = post.place_ref::<String>("Inbox").unwrap();
                post.net().put(inbox, "Dear Ada".to_owned())?;
                Ok::<_, NetError>((post.pass_on(),))
            },
        )
        .id();
    let mut net = b.build().unwrap();
    let returns = support::gate::Returns::of(&mut net);
    let before = net.export_marking().unwrap();
    let firing = net.fire(deliver).unwrap().expect("named");
    returns.next();
    assert_eq!(
        net.export_marking().unwrap(),
        before,
        "the post written in its place, its inbox empty"
    );
    assert!(net.wait(&[firing]).unwrap()[0].landed());
    let saved = net.export_marking().unwrap();
    assert_ne!(saved, before, "the letter landed with the firing");
    let [post] = ids(&net, posts)[..] else {
        panic!("one post")
    };
    let inside = net.nested(posts.id(), post).unwrap()[0].1;
    assert_eq!(inside.count(inside.place_named("Inbox").unwrap()), 1);
}

/// A save and a duplicate made while a transition function still runs,
/// holding a token that carries a net it has written into, are made, not
/// refused: the token is in its place with its net as it was, and the
/// duplicate has no firing. What the function wrote lands with the firing,
/// in the original alone.
#[cfg(feature = "serde")]
#[test]
fn a_save_and_a_duplicate_while_a_function_holds_a_carrier_write_it_back_as_it_was() {
    use petritype::{Params, Templates};

    let mut posts = Templates::new();
    posts.register("Post", |_: &Params| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<String>("Inbox");
        b.serializable(inbox);
        b.port(inbox);
        b.build()
    });
    let gate = Gate::new();
    let held = gate.clone();
    let mut offices = Templates::new();
    offices.register("Office", move |_: &Params| {
        let mut b = NetBuilder::new();
        b.templates(&posts);
        let place = b.place_nested::<Net>("Posts");
        b.serializable(place);
        b.seed(place, [posts.build("Post", &Params::new()).unwrap()]);
        let held = held.clone();
        b.transition(
            "Deliver",
            (TakeArc::new(place).reaching(["Inbox"]).named("post"),),
            (place.named("posts").passing_on("post"),),
            move |post: Lent<Net>| {
                let inbox = post.place_ref::<String>("Inbox").unwrap();
                post.net().put(inbox, "Dear Ada".to_owned())?;
                held.pass();
                Ok::<_, NetError>((post.pass_on(),))
            },
        );
        b.build()
    });
    let mut net = offices.build("Office", &Params::new()).unwrap();
    let posts = net.place_ref::<Net>("Posts").unwrap();
    let inbox = |net: &Net| {
        let [post] = ids(net, posts)[..] else {
            panic!("one post")
        };
        let inside = net.nested(posts.id(), post).unwrap()[0].1;
        inside.count(inside.place_named("Inbox").unwrap())
    };
    let before = net.export_marking().unwrap();
    let firing = net
        .fire(net.transition_named("Deliver"))
        .unwrap()
        .expect("named");
    // The transition function has written, and waits at the gate.
    gate.arrivals(1);
    assert_eq!(net.firings_in_flight().len(), 1);

    assert_eq!(
        net.export_marking().unwrap(),
        before,
        "the post saved in its place, its inbox empty"
    );
    let duplicate = net.duplicate().expect("duplicated while the function runs");
    assert_eq!(duplicate.export_marking().unwrap(), before);
    assert!(duplicate.firings_in_flight().is_empty(), "no firing");
    assert_eq!(inbox(&duplicate), 0);

    gate.open();
    assert!(net.wait(&[firing]).unwrap()[0].landed());
    assert_eq!(inbox(&net), 1, "the letter landed with the firing");
    assert_eq!(inbox(&duplicate), 0, "and in the original alone");
}

// ----- a token that carries a net ----------------------------------------------

/// A taken token that carries a net comes back after a failure, with its id
/// and its net as it was: what the transition function wrote lands with its
/// firing, and the firing did not land.
#[test]
fn a_taken_token_that_carries_a_net_comes_back_untouched_after_a_failure() {
    let mut inner = NetBuilder::new();
    let inbox = inner.place::<String>("Inbox");
    inner.port(inbox);
    let inner = inner.build().unwrap();
    let inner_id = inner.id();

    let mut b = NetBuilder::new();
    let posts = b.place_nested::<Net>("Posts");
    b.seed(posts, [inner]);
    let deliver = b
        .transition(
            "Deliver",
            (TakeArc::new(posts).reaching(["Inbox"]).named("post"),),
            (posts.named("posts").passing_on("post"),),
            move |post: Lent<Net>| -> Result<(PassOn<Net>,), Broken> {
                let inbox = post.place_ref::<String>("Inbox").unwrap();
                post.net().put(inbox, "Dear Ada".to_owned()).unwrap();
                Err(Broken)
            },
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let before = ids(&net, posts);
    net.drain_events().for_each(drop);

    net.fire_and_wait(deliver).unwrap_err();

    assert_eq!(ids(&net, posts), before, "the post is back, with its id");
    let held = net.nested(posts.id(), before[0]).unwrap()[0].1;
    assert_eq!(held.id(), inner_id, "the same net");
    let inbox = held.place_named("Inbox").unwrap();
    assert_eq!(held.count(inbox), 0, "as it was");
    let events: Vec<Event> = net.drain_events().collect();
    assert!(
        matches!(
            &events[..],
            [
                Event::Launched { .. },
                Event::Failed {
                    kind: FailureKind::TransitionFunction,
                    ..
                }
            ]
        ),
        "the firing alone: the post's net did nothing: {events:?}"
    );
}

/// A van, a token that carries a net, its round, and how many loads it took.
#[derive(Debug)]
struct Van {
    loads: u32,
    round: Net,
}

impl Nested for Van {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("round", &self.round)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("round", &mut self.round)]
    }
}

/// `Vans` holding one van, keyed by its loads, and `Load`, which carries
/// its round on into a van with one load more. With `refuse` the key
/// function panics on a van that has a load, which fails the landing after
/// the round was put into the new van.
fn depot(refuse: bool) -> (Net, PlaceRef<Van>, NetId) {
    let round = NetBuilder::new().build().unwrap();
    let round_id = round.id();
    let mut b = NetBuilder::new();
    let vans = b.place_nested::<Van>("Vans");
    b.key(vans, "loads", move |van: &Van| {
        assert!(!refuse || van.loads == 0, "the van broke down");
        van.loads
    });
    b.seed(vans, [Van { loads: 0, round }]);
    b.transition(
        "Load",
        (TakeArc::new(vans).named("van"),),
        (vans.named("vans"),),
        |van: Lent<Van>| {
            let loads = van.loads + 1;
            (van.carry_on(Van {
                loads,
                round: Net::stand_in(),
            }),)
        },
    );
    (b.build().unwrap(), vans, round_id)
}

/// The loads of the one van in `vans`, and the id of the net it carries.
fn van(net: &Net, vans: PlaceRef<Van>) -> (u32, NetId) {
    let [id] = ids(net, vans)[..] else {
        panic!("one van")
    };
    let loads = net.token::<Van>(vans.id(), id).unwrap().loads;
    (loads, net.nested(vans.id(), id).unwrap()[0].1.id())
}

/// `carry_on` changes a carrier's data: the van lands under a new id, its
/// round keeps its own.
#[test]
fn a_token_carried_on_lands_changed_with_its_net() {
    let (mut net, vans, round) = depot(false);
    let load = net.transition_named("Load").unwrap();
    let before = ids(&net, vans);
    net.fire_and_wait(load).unwrap();
    assert_ne!(ids(&net, vans), before, "a new id");
    assert_eq!(van(&net, vans), (1, round), "one load more, the same round");
}

/// A landing that fails after the round went into the new van, on the new
/// van's key: the van is back with its id, its loads and its round, which
/// is the real one and not the stand-in.
#[test]
fn a_failed_landing_after_carry_on_leaves_the_old_token_and_its_net() {
    let (mut net, vans, round) = depot(true);
    let load = net.transition_named("Load").unwrap();
    let before = ids(&net, vans);
    let failed = failure(net.fire_and_wait(load).unwrap_err());
    let refused = failed
        .error
        .downcast_ref::<KeyRefused>()
        .expect("the key refused the new van");
    assert!(
        matches!(&refused.why, KeyFault::Panicked(message) if message.contains("broke down")),
        "{refused}"
    );
    assert_eq!(ids(&net, vans), before, "back, with its id");
    assert_eq!(van(&net, vans), (0, round), "as it was, with its own round");
}

// ----- landing is all or nothing --------------------------------------------------

/// A `Placement` that names an arc that is not one of the transition's
/// fails the firing at landing: nothing lands, the token along an arc it
/// has included, and the input is back.
#[test]
fn a_placement_along_an_arc_not_its_own_lands_nothing_and_leaves_the_input() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    let elsewhere = b.place::<u32>("Elsewhere");
    let to_out = out.named("out");
    let (along, stray) = (to_out.arc_ref(), elsewhere.named("elsewhere").arc_ref());
    b.seed(inbox, [1, 2, 3]);
    let route = b
        .transition(
            "Route",
            (TakeArc::new(inbox)
                .filter(Filter::function("two", |n: &u32| *n == 2))
                .named("n"),),
            (to_out,),
            (|n: Lent<u32>| (*n, n.pass_on())).placement_function(
                "astray",
                move |(copy, n): (u32, PassOn<u32>)| {
                    Placement::new().along(&along, copy).along(&stray, n)
                },
            ),
        )
        .id();
    let mut net = b.build().unwrap();
    let before = ids(&net, inbox);
    let failed = failure(net.fire_and_wait(route).unwrap_err());
    assert_eq!(failed.transition, route);
    assert_eq!((net.count(out.id()), net.count(elsewhere.id())), (0, 0));
    assert_eq!(ids(&net, inbox), before, "2 is back between 1 and 3");
}

/// A key function that panics on a token about to land fails the firing:
/// nothing lands, the other output included, and the inputs are back.
#[test]
fn a_key_function_that_panics_at_landing_lands_nothing_and_leaves_the_inputs() {
    let armed = Arc::new(AtomicBool::new(true));
    let breaks = Arc::clone(&armed);
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let fine = b.place::<u32>("Fine");
    let keyed = b.place::<u32>("Keyed");
    b.key(keyed, "n", move |n: &u32| {
        assert!(!breaks.load(Ordering::SeqCst), "the key function broke");
        i64::from(*n)
    });
    b.seed(inbox, [7]);
    let split = b
        .transition(
            "Split",
            (TakeArc::new(inbox).named("n"),),
            (fine.named("fine"), keyed.named("keyed")),
            |n: Lent<u32>| (*n, *n),
        )
        .id();
    let mut net = b.build().unwrap();
    let before = ids(&net, inbox);

    let failed = failure(net.fire_and_wait(split).unwrap_err());
    let refused = failed
        .error
        .downcast_ref::<KeyRefused>()
        .expect("the key refused");
    assert_eq!((refused.place, refused.key), (keyed.id(), "n"));
    assert!(matches!(&refused.why, KeyFault::Panicked(message) if message.contains("broke")));
    assert_eq!(
        net.count(fine.id()),
        0,
        "nothing landed, the other output included"
    );
    assert_eq!(net.count(keyed.id()), 0);
    assert_eq!(ids(&net, inbox), before, "the input is back");

    armed.store(false, Ordering::SeqCst);
    net.fire_and_wait(split).unwrap();
    assert_eq!((net.count(fine.id()), net.count(keyed.id())), (1, 1));
}

/// A key its place refuses, on a token passed on beside a new one, fails
/// the firing the same way: the passed-on token is back where it was, and
/// the new one is not written.
#[test]
fn a_refused_key_at_landing_puts_a_token_passed_on_back() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<f64>("Inbox");
    let out = b.place::<f64>("Out");
    let spare = b.place::<f64>("Spare");
    b.key(out, "x", |x: &f64| *x);
    b.seed(inbox, [1.0, f64::INFINITY, 3.0]);
    let take = b
        .transition(
            "Take",
            (TakeArc::new(inbox)
                .filter(Filter::function("big", |x: &f64| *x > 2.0))
                .named("x"),),
            (spare.named("spare"), out.named("out").passing_on("x")),
            |x: Lent<f64>| (0.5, x.pass_on()),
        )
        .id();
    let mut net = b.build().unwrap();
    let before = ids(&net, inbox);
    let failed = failure(net.fire_and_wait(take).unwrap_err());
    assert!(failed.error.downcast_ref::<KeyRefused>().is_some());
    assert_eq!(net.count(out.id()), 0);
    assert_eq!(net.count(spare.id()), 0);
    assert_eq!(
        ids(&net, inbox),
        before,
        "the infinity is back in the middle"
    );
}

// ----- passing on -----------------------------------------------------------------

/// The ids a firing produced into a place, from the log.
fn produced_into(net: &mut Net, place: PlaceId) -> usize {
    net.drain_events()
        .filter_map(|event| match event {
            Event::Landed { produced, .. } => Some(produced),
            _ => None,
        })
        .flatten()
        .filter(|token| token.place == place)
        .count()
}

/// One token passed on is moved, not copied: the same value lands, under
/// its id.
#[test]
fn one_token_passed_on_is_the_same_value_under_its_id() {
    let mut b = NetBuilder::new();
    let yard = b.place_no_clone::<Crate>("Yard");
    let out = b.place_no_clone::<Crate>("Out");
    b.seed(yard, [Crate(1)]);
    b.transition(
        "Move",
        (TakeArc::new(yard).named("c"),),
        (out.named("out").passing_on("c"),),
        |c: Lent<Crate>| (c.pass_on(),),
    );
    let mut net = b.build().unwrap();
    let [taken] = ids(&net, yard)[..] else {
        panic!("one crate")
    };
    let address = net.token::<Crate>(yard.id(), taken).unwrap() as *const Crate;
    net.step_one().unwrap();
    let [landed] = ids(&net, out)[..] else {
        panic!("one crate landed")
    };
    assert_eq!(landed, taken, "its id kept");
    assert_eq!(
        net.token::<Crate>(out.id(), landed).unwrap() as *const Crate,
        address,
        "the same value, moved"
    );
}

/// Part of a list is passed on, a new token beside it along an arc of its
/// own; the rest of the list is used up.
#[test]
fn part_of_a_list_is_passed_on_beside_new_tokens() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let evens = b.place::<u32>("Evens");
    let zeros = b.place::<u32>("Zeros");
    b.seed(inbox, [1, 2, 3, 4]);
    b.transition(
        "Sort",
        (TakeArc::new(inbox).list_of(4).named("all"),),
        (
            zeros.named("zeros"),
            evens.named("evens").passing_on("all").at_least(0),
        ),
        |all: Vec<Lent<u32>>| {
            let evens: Vec<PassOn<u32>> = all
                .into_iter()
                .filter(|n| **n % 2 == 0)
                .map(Lent::pass_on)
                .collect();
            (0, evens)
        },
    );
    let mut net = b.build().unwrap();
    net.record_events(true);
    net.step_one().unwrap();
    assert_eq!(values(&net, zeros), [0]);
    assert_eq!(values(&net, evens), [2, 4]);
    assert_eq!(net.count(inbox.id()), 0, "the odd ones used up");
    assert_eq!(produced_into(&mut net, evens.id()), 2);
}

/// What a transition function takes by name and gives by name: a loan in a
/// wiring of inputs, passed on through a wiring of outputs, `PassOn<T>`,
/// `Option` and `Vec` of it.
#[derive(Inputs)]
struct Sorting<'a> {
    parcel: Lent<'a, u32>,
    rest: Vec<Lent<'a, u32>>,
}

#[derive(Outputs)]
struct Sorted {
    first: PassOn<u32>,
    maybe: Option<PassOn<u32>>,
    others: Vec<PassOn<u32>>,
}

#[test]
fn a_token_is_passed_on_through_a_wiring_struct() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let more = b.place::<u32>("More");
    let first = b.place::<u32>("First");
    let maybe = b.place::<u32>("Maybe");
    let others = b.place::<u32>("Others");
    b.seed(inbox, [10]);
    b.seed(more, [1, 2, 3]);
    b.transition(
        "Sort",
        (SortingArcs {
            parcel: TakeArc::new(inbox),
            rest: TakeArc::new(more).list_of(3),
        },),
        SortedArcs {
            first: OutputArc::new(first).passing_on("parcel"),
            maybe: OutputArc::new(maybe).passing_on("rest").at_most(1),
            others: OutputArc::new(others).passing_on("rest").at_least(0),
        },
        |s: Sorting<'_>| {
            let mut rest = s.rest.into_iter();
            Sorted {
                first: s.parcel.pass_on(),
                maybe: rest.next().map(Lent::pass_on),
                others: rest.map(Lent::pass_on).collect(),
            }
        },
    );
    let mut net = b.build().unwrap();
    net.step_one().unwrap();
    assert_eq!(values(&net, first), [10]);
    assert_eq!(values(&net, maybe), [1]);
    assert_eq!(values(&net, others), [2, 3]);
}

/// A `Placement` names the arc of a token passed on, beside a new one
/// along an arc of its own.
#[test]
fn a_token_is_passed_on_through_a_placement() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let small = b.place::<u32>("Small");
    let large = b.place::<u32>("Large");
    let next = b.place::<u32>("Next");
    b.seed(inbox, [3, 30]);
    let arcs = (
        small.named("small").passing_on("n").at_least(0),
        large.named("large").passing_on("n").at_least(0),
        next.named("next"),
    );
    let (to_small, to_large, to_next) = (arcs.0.arc_ref(), arcs.1.arc_ref(), arcs.2.arc_ref());
    b.transition(
        "Route",
        (TakeArc::new(inbox).named("n"),),
        arcs,
        (|n: Lent<u32>| (*n, n.pass_on())).placement_function(
            "by_size",
            move |(value, n): (u32, PassOn<u32>)| {
                let to = if value < 10 { &to_small } else { &to_large };
                Placement::new().along(&to_next, value + 1).along(to, n)
            },
        ),
    );
    let mut net = b.build().unwrap();
    net.step_one().unwrap();
    net.step_one().unwrap();
    assert_eq!(values(&net, small), [3]);
    assert_eq!(values(&net, large), [30]);
    assert_eq!(values(&net, next), [4, 31]);
}

/// A transition function that keeps a `PassOn` past its firing and returns
/// it from the next one passes on a token another firing was lent: the
/// firing fails, and its own token is back.
#[test]
fn a_token_passed_on_by_another_firing_fails_the_firing() {
    let kept: Arc<Mutex<Option<PassOn<u32>>>> = Arc::default();
    let keeps = Arc::clone(&kept);
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 2]);
    let take = b
        .transition(
            "Take",
            (TakeArc::new(inbox).named("n"),),
            (out.named("out").passing_on("n").at_least(0),),
            move |n: Lent<u32>| {
                let mut kept = keeps.lock().unwrap();
                match kept.take() {
                    // The first firing keeps its ticket and produces nothing.
                    None => {
                        *kept = Some(n.pass_on());
                        (None,)
                    }
                    Some(stale) => (Some(stale),),
                }
            },
        )
        .id();
    let mut net = b.build().unwrap();
    net.fire_and_wait(take).unwrap();
    assert_eq!(net.count(out.id()), 0);
    let before = ids(&net, inbox);

    let failed = failure(net.fire_and_wait(take).unwrap_err());
    let refused = failed
        .error
        .downcast_ref::<PassOnRefused>()
        .expect("the stale ticket is refused");
    assert_eq!(refused.why, PassOnFault::NotThisFiring);
    assert_eq!(refused.transition, take);
    assert_eq!(ids(&net, inbox), before, "its own token is back");
    assert_eq!(net.count(out.id()), 0);
}
