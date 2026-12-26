//! The keys of a token whose net changes are worked out again once the call
//! that changed it is whole (`rules/nets-and-tokens.md` 9): each carrier's
//! once a call, however many times the call changed the nets it carries, in
//! the order the changes reached them, the innermost first. A read in the
//! middle of the call, a filter's say, works the keys it reads out for the
//! call, once. A key that fails stops the call nowhere: it does all it would
//! have done, and then meets the failure, the first with the others beside
//! it, naming where each token is as its keys are worked out. Of a carrier
//! the call used up, in no place and held by no firing as it ends, no key is
//! worked out, nor of any token inside it.
//!
//! Each key function records its place and the crates it counted,
//! `Bays(2)`, so each test shows what was asked, of what and in what order.
//! The nets check nothing they keep: that check asks the key functions too.

use crate::support;
use support::gate;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, PoisonError};

use petritype::control::Value;
use petritype::{
    Event, Filter, Firing, KeyRefused, KeyValue, Lent, Nested, Net, NetBuilder, NetError, PathStep,
    PlaceId, PlaceRef, Query, Reach, Stepping, TakeArc, TokenId, TransitionId,
};

/// What the key functions were asked, in order, and the calls of theirs
/// that panic, by the words they are recorded with or their place alone.
#[derive(Clone, Default)]
struct Keys(Arc<Mutex<(Vec<String>, Vec<String>)>>);

impl Keys {
    fn within<R>(&self, f: impl FnOnce(&mut (Vec<String>, Vec<String>)) -> R) -> R {
        f(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// What was asked since the last take, taken.
    fn asked(&self) -> Vec<String> {
        self.within(|(asked, _)| std::mem::take(asked))
    }

    /// The calls that panic from now on.
    fn fail(&self, calls: &[&str]) {
        self.within(|(_, fails)| *fails = calls.iter().map(|&call| call.to_owned()).collect());
    }

    /// A key function of `place`: the crates in the net, at any depth.
    fn counted(&self, place: &'static str) -> impl Fn(&Net) -> i64 + Send + Sync + 'static {
        let keys = self.clone();
        move |net: &Net| {
            let found = crates_in(net);
            let call = format!("{place}({found})");
            let fails = keys.within(|(asked, fails)| {
                asked.push(call.clone());
                fails.iter().any(|each| *each == call || each == place)
            });
            assert!(!fails, "{call} broke");
            i64::try_from(found).expect("a count")
        }
    }
}

/// The crates in `net`'s `Crates` and in the nets in its `Bays`.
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

/// A bay with `crates` crates, whose `Load` moves one to `Loaded`, on a
/// thread, two at once, or waiting for its launch.
fn bay(crates: u32, waits_for_launch: bool) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let held = b.place::<u32>("Crates");
    let loaded = b.place::<u32>("Loaded");
    b.seed(held, 0..crates);
    let mut load = b.transition(
        "Load",
        (TakeArc::new(held).named("crate"),),
        (loaded.named("out"),),
        |crate_: Lent<u32>| (*crate_,),
    );
    load.auto_concurrency(2);
    if waits_for_launch {
        load.waits_for_launch();
    }
    b.build().expect("a bay")
}

/// Calls `f` with the bay `net` carries, at any depth, through scopes.
fn in_the_bay<R>(net: &mut Net, f: &mut dyn FnMut(&mut Net) -> R) -> R {
    let carrier = ["Docks", "Ports", "Yards", "Bays"]
        .into_iter()
        .find_map(|name| net.place_named(name));
    let Some(place) = carrier else {
        return f(net);
    };
    let (token, _) = net.tokens(place).next().expect("a carrier");
    net.nested_scope(place, token, |nets| in_the_bay(&mut *nets[0].1, f))
        .expect("the carrier rests there")
}

/// What `Take` does with the yard it takes.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Act {
    /// Passes it on to `Moved`.
    Move,
    /// Passes it back to `Yards`.
    Back,
    /// Uses it up.
    UseUp,
}

/// A port whose `Yards` holds a yard whose `Bays` holds `bays`, each place
/// that holds nets keyed by the crates inside; no step enters either. `Take`
/// takes the yard, inline, and does `act` with it, cancelling what is
/// reserved in it where `cancels` says so. `Sail`, inline, takes a ship;
/// `Moor` waits for its launch.
struct Port {
    net: Net,
    yards: PlaceRef<Net>,
    moved: PlaceRef<Net>,
    sailed: PlaceRef<u32>,
    bays: PlaceRef<Net>,
    take: TransitionId,
    sail: TransitionId,
    moor: TransitionId,
    keys: Keys,
}

fn port(bays_held: Vec<Net>, act: Act, cancels: bool) -> Port {
    let keys = Keys::default();
    let mut b = NetBuilder::new();
    b.exposed();
    let bays = b.place_nested::<Net>("Bays");
    b.stepping(bays, Stepping::Passive);
    b.key(bays, "crates", keys.counted("Bays"));
    b.seed(bays, bays_held);
    let mut yard = b.build().expect("a yard");
    yard.check_kept_answers(false);

    let mut b = NetBuilder::new();
    b.exposed();
    let yards = b.place_nested::<Net>("Yards");
    let moved = b.place_nested::<Net>("Moved");
    let used = b.place::<u32>("Used");
    let ships = b.place::<u32>("Ships");
    let sailed = b.place::<u32>("Sailed");
    for (place, name) in [(yards, "Yards"), (moved, "Moved")] {
        b.stepping(place, Stepping::Passive);
        b.key(place, "crates", keys.counted(name));
    }
    b.seed(yards, [yard]);
    b.seed(ships, [1, 2, 3]);
    let mut taking = TakeArc::new(yards);
    if cancels {
        taking = taking.cancels_reserved();
    }
    let takes = (taking.named("yard"),);
    let take = match act {
        Act::UseUp => b
            .transition("Take", takes, (used.named("out"),), |_: Lent<Net>| (1,))
            .inline()
            .id(),
        Act::Move | Act::Back => {
            let to = if act == Act::Move { moved } else { yards };
            b.transition(
                "Take",
                takes,
                (to.named("out").passing_on("yard"),),
                |yard: Lent<Net>| (yard.pass_on(),),
            )
            .inline()
            .id()
        }
    };
    let sail = b
        .transition(
            "Sail",
            (TakeArc::new(ships).named("ship"),),
            (sailed.named("out").passing_on("ship"),),
            |ship: Lent<u32>| (ship.pass_on(),),
        )
        .inline()
        .id();
    let moor = b
        .transition(
            "Moor",
            (TakeArc::new(ships).named("ship"),),
            (sailed.named("out").passing_on("ship"),),
            |ship: Lent<u32>| (ship.pass_on(),),
        )
        .inline()
        .waits_for_launch()
        .id();
    let mut net = b.build().expect("a port");
    net.check_kept_answers(false);
    keys.asked();
    Port {
        net,
        yards,
        moved,
        sailed,
        bays,
        take,
        sail,
        moor,
        keys,
    }
}

impl Port {
    /// The yard, in the place and under the id it has.
    fn yard(&self) -> (PlaceId, TokenId, &Net) {
        [self.yards.id(), self.moved.id()]
            .into_iter()
            .find_map(|place| {
                let (token, _) = self.net.tokens(place).next()?;
                Some((
                    place,
                    token,
                    self.net.nested(place, token).expect("a yard")[0].1,
                ))
            })
            .expect("the yard is somewhere")
    }

    /// Calls `f` with each bay in turn, through scopes.
    fn in_each_bay(&mut self, mut f: impl FnMut(&mut Net)) {
        let (place, token, yard) = self.yard();
        let bays = self.bays.id();
        let tokens: Vec<TokenId> = yard.tokens(bays).map(|(token, _)| token).collect();
        for bay in tokens {
            self.net
                .nested_scope(place, token, |nets| {
                    nets[0]
                        .1
                        .nested_scope(bays, bay, |nets| f(&mut *nets[0].1))
                        .expect("the bay is there");
                })
                .expect("the yard is there");
        }
    }

    /// `loads` firings of `Load` launched in each bay, on threads, and every
    /// one returned, none landed.
    fn loads_returned(&mut self, loads: usize) {
        let returns = gate::Returns::of(&mut self.net);
        let mut launched = 0;
        self.in_each_bay(|bay| {
            let load = bay.transition_named("Load").expect("Load");
            for _ in 0..loads {
                bay.fire(load).expect("Load fires").expect("named");
                launched += 1;
            }
        });
        for _ in 0..launched {
            returns.next();
        }
        self.keys.asked();
    }

    /// How many crates each bay has loaded.
    fn loaded(&self) -> Vec<usize> {
        let yard = self.yard().2;
        yard.tokens(self.bays.id())
            .map(|(bay, _)| {
                let bay = yard.nested(self.bays.id(), bay).expect("a bay")[0].1;
                bay.count(bay.place_named("Loaded").expect("Loaded"))
            })
            .collect()
    }

    /// The step into the yard, resting where it rests now.
    fn step_to_the_yard(&self) -> PathStep {
        let (place, token, _) = self.yard();
        PathStep::Token {
            place,
            token,
            net: String::new(),
        }
    }
}

/// What a call came to: what it gave, or the key error it panicked with.
fn met<R>(call: impl FnOnce() -> R) -> Result<R, Box<KeyRefused>> {
    catch_unwind(AssertUnwindSafe(call)).map_err(|payload| {
        payload
            .downcast::<KeyRefused>()
            .expect("a key that fails is one kind of error")
    })
}

/// The words of a failure and of each beside it: the place and the
/// function's own panic.
fn told(refused: &KeyRefused) -> Vec<(String, String)> {
    std::iter::once(refused)
        .chain(&refused.also)
        .map(|each| match &each.why {
            petritype::KeyFault::Panicked(words) => (each.name.clone(), words.clone()),
            other => panic!("the function panicked: {other:?}"),
        })
        .collect()
}

fn words(all: &[(&str, &str)]) -> Vec<(String, String)> {
    all.iter()
        .map(|&(place, words)| (place.to_owned(), words.to_owned()))
        .collect()
}

/// Every call that lands, with two firings of the bay returned: both land,
/// the call does what it was made for, and each carrier's key is asked once,
/// of the net as the call left it. Where the bay's key fails the call does
/// all the same, and then panics with the one failure.
#[test]
fn a_call_that_lands_several_firings_asks_each_carrier_once() {
    type Call = fn(&mut Port, &Firing);
    let calls: [(&str, usize, Call); 9] = [
        ("catch_up", 0, |f, _| drop(f.net.catch_up().unwrap())),
        ("catch_up_deep", 0, |f, _| {
            drop(f.net.catch_up_deep().unwrap())
        }),
        ("a named fire", 1, |f, _| drop(f.net.fire(f.sail).unwrap())),
        ("an unnamed fire", 1, |f, _| {
            drop(f.net.fire(None).unwrap());
        }),
        ("fire_choice_with", 1, |f, _| {
            drop(
                f.net
                    .fire_choice_with(petritype::Launch::default(), |_, _| {})
                    .unwrap(),
            );
        }),
        ("launch", 1, |f, reserved| {
            drop(f.net.launch(reserved.id(), Value::None).unwrap());
        }),
        ("cancel", 0, |f, reserved| {
            drop(f.net.cancel(reserved.id()).unwrap());
        }),
        ("wait", 0, |f, reserved| {
            drop(f.net.wait(std::slice::from_ref(reserved)).unwrap());
        }),
        ("cancel_in_flight", 0, |f, _| drop(f.net.cancel_in_flight())),
    ];
    for fails in [false, true] {
        for (name, sailed, call) in calls {
            let case = format!("{name}, fails {fails}");
            let mut f = port(vec![bay(3, false)], Act::Move, false);
            let take = f.take;
            f.net.switch_off(take).expect("the port's own");
            let reserved = f.net.fire(f.moor).expect("reserved").expect("named");
            f.loads_returned(2);
            if fails {
                f.keys.fail(&["Bays"]);
            }
            let came = met(|| call(&mut f, &reserved));
            assert_eq!(f.keys.asked(), ["Bays(1)", "Yards(1)"], "{case}");
            assert_eq!(f.loaded(), [2], "{case}: both landed");
            assert_eq!(f.net.count(f.sailed.id()), sailed, "{case}");
            if name.starts_with("cancel") && !name.starts_with("cancel_") || name == "launch" {
                assert!(
                    reserved.outcome().is_some(),
                    "{case}: the reservation ended"
                );
            }
            match came {
                Ok(()) => assert!(!fails, "{case}: meets the failure"),
                Err(refused) => {
                    assert!(fails, "{case}: {refused}");
                    assert_eq!(
                        told(&refused),
                        words(&[("Bays", "Bays(1) broke")]),
                        "{case}"
                    );
                    assert_eq!(refused.path, [f.step_to_the_yard()], "{case}");
                }
            }
        }
    }
}

/// A step launches its maximal step as well, and asks once.
#[test]
fn a_step_that_lands_first_asks_each_carrier_once() {
    for fails in [false, true] {
        let mut f = port(vec![bay(3, false)], Act::Move, false);
        let (take, moor) = (f.take, f.moor);
        f.net.switch_off(take).expect("the port's own");
        f.net.switch_off(moor).expect("the port's own");
        f.loads_returned(2);
        if fails {
            f.keys.fail(&["Yards"]);
        }
        let came = met(|| f.net.step().expect("not refused").len());
        assert_eq!(f.keys.asked(), ["Bays(1)", "Yards(1)"]);
        assert_eq!((f.loaded(), f.net.count(f.sailed.id())), (vec![2], 1));
        match came {
            Ok(launched) => assert_eq!((launched, fails), (1, false)),
            Err(refused) => {
                assert!(fails);
                assert_eq!(told(&refused), words(&[("Yards", "Yards(1) broke")]));
            }
        }
    }
}

/// Several carriers changed in one call: their keys are worked out in the
/// order the changes reached them, but each after those inside it, so both
/// bays, then the yard, though the change in the first bay reached the yard
/// before the second bay changed; the first that fails goes on, each other
/// beside it in that order.
#[test]
fn several_carriers_are_asked_in_the_order_changed_each_after_those_inside_it() {
    for (fails, expected) in [
        (&[][..], &[][..]),
        (
            &["Bays"],
            &[("Bays", "Bays(2) broke"), ("Bays", "Bays(4) broke")],
        ),
        (
            &["Bays", "Yards"],
            &[
                ("Bays", "Bays(2) broke"),
                ("Bays", "Bays(4) broke"),
                ("Yards", "Yards(6) broke"),
            ],
        ),
        (
            &["Yards", "Bays(4)"],
            &[("Bays", "Bays(4) broke"), ("Yards", "Yards(6) broke")],
        ),
    ] {
        let mut f = port(vec![bay(3, false), bay(5, false)], Act::Move, false);
        f.loads_returned(1);
        f.keys.fail(fails);
        let came = met(|| drop(f.net.catch_up().unwrap()));
        assert_eq!(
            f.keys.asked(),
            ["Bays(2)", "Bays(4)", "Yards(6)"],
            "{fails:?}"
        );
        assert_eq!(f.loaded(), [1, 1], "{fails:?}: both landed");
        assert_eq!(
            came.err().map(|refused| told(&refused)).unwrap_or_default(),
            words(expected),
            "{fails:?}"
        );
    }
}

/// A net whose `Docks` holds a dock whose `Bays` holds a bay, both keyed,
/// in each of which `Load` has returned and not landed.
fn docks(keys: &Keys) -> Net {
    let load = |b: &mut NetBuilder| {
        b.exposed();
        let held = b.place::<u32>("Crates");
        let loaded = b.place::<u32>("Loaded");
        b.seed(held, [1]);
        b.transition(
            "Load",
            (TakeArc::new(held).named("crate"),),
            (loaded.named("out"),),
            |crate_: Lent<u32>| (*crate_,),
        );
    };
    let carrying = |b: &mut NetBuilder, name: &'static str, net: Net| {
        let place = b.place_nested::<Net>(name);
        b.stepping(place, Stepping::Passive);
        b.key(place, "crates", keys.counted(name));
        b.seed(place, [net]);
        place.id()
    };
    let mut b = NetBuilder::new();
    load(&mut b);
    let bay = b.build().expect("a bay");
    let mut b = NetBuilder::new();
    load(&mut b);
    let bays = carrying(&mut b, "Bays", bay);
    let mut dock = b.build().expect("a dock");
    dock.check_kept_answers(false);
    let mut b = NetBuilder::new();
    b.exposed();
    let docks = carrying(&mut b, "Docks", dock);
    let mut net = b.build().expect("docks");
    net.check_kept_answers(false);
    let returns = gate::Returns::of(&mut net);
    let fire = |net: &mut Net| {
        let load = net.transition_named("Load").expect("Load");
        net.fire(load).expect("Load fires").expect("named");
    };
    let (dock, _) = net.tokens(docks).next().expect("the dock");
    net.nested_scope(docks, dock, |nets| {
        let dock = &mut *nets[0].1;
        fire(dock);
        let (bay, _) = dock.tokens(bays).next().expect("the bay");
        dock.nested_scope(bays, bay, |nets| fire(&mut *nets[0].1))
            .expect("the bay");
    })
    .expect("the dock");
    returns.next();
    returns.next();
    keys.asked();
    net
}

/// A call lands in the dock first, and then in the bay inside it: the bay's
/// key is asked first all the same, and its failure goes on, in a call of
/// the program's, in the turn of a started net, which asks before it
/// chooses, and in a run.
#[test]
fn a_call_that_lands_around_a_carrier_and_then_in_it_asks_the_inner_key_first() {
    use petritype::drivers::{DriverError, Limits, Mode, run};
    for by in ["catch-up", "turn", "sequential run", "concurrent run"] {
        for fails in [false, true] {
            let case = format!("{by}, fails {fails}");
            let keys = Keys::default();
            let mut net = docks(&keys);
            if fails {
                keys.fail(&["Bays", "Docks"]);
            }
            let mut runs = |mode| match run(&mut net, mode, Limits::default()) {
                Ok(_) => Ok(()),
                Err(DriverError::KeyRefused { error, .. }) => Err(error),
                Err(other) => panic!("{case}: {other}"),
            };
            let came = match by {
                "catch-up" => met(|| drop(net.catch_up().expect("nothing is refused"))),
                "turn" => met(|| {
                    let fired = net.fire_turn_with(petritype::Launch::default(), |_, _| {});
                    assert!(fired.expect("nothing is refused").is_none(), "{case}");
                }),
                "sequential run" => runs(Mode::Sequential),
                _ => runs(Mode::Concurrent),
            };
            assert_eq!(keys.asked(), ["Bays(0)", "Docks(0)"], "{case}");
            assert_eq!(
                came.err().map(|refused| told(&refused)),
                fails.then(|| words(&[("Bays", "Bays(0) broke"), ("Docks", "Docks(0) broke")])),
                "{case}"
            );
        }
    }
}

/// Several calls the protocol runner makes one ask each key once, as the
/// last ends, through scopes at any depth, a subnet's among them, and none
/// meets a key that fails: they are handed over at the end. Without that, a
/// program's call on a net a scope lends asks as it ends, within the scope,
/// before and after.
#[test]
fn several_calls_made_one_ask_each_key_once_as_the_last_ends() {
    for in_a_subnet in [false, true] {
        let keys = Keys::default();
        let mut net = docks(&keys);
        net.catch_up().expect("nothing is refused");
        let harbour = in_a_subnet.then(|| {
            let inner = std::mem::replace(&mut net, NetBuilder::new().build().expect("a net"));
            let mut b = NetBuilder::new();
            b.exposed();
            let harbour = b.subnet_place("Harbour", inner).id();
            net = b.build().expect("a sea");
            net.check_kept_answers(false);
            harbour
        });
        keys.asked();
        // A crate put into the bay, and what was asked within the scopes.
        let put = |net: &mut Net| -> Vec<String> {
            let in_the_docks = |net: &mut Net| {
                let docks = net.place_named("Docks").expect("Docks");
                let (dock, _) = net.tokens(docks).next().expect("the dock");
                net.nested_scope(docks, dock, |nets| {
                    let dock = &mut *nets[0].1;
                    let bays = dock.place_named("Bays").expect("Bays");
                    let (bay, _) = dock.tokens(bays).next().expect("the bay");
                    dock.nested_scope(bays, bay, |nets| {
                        let crates = nets[0].1.place_ref::<u32>("Crates").expect("Crates");
                        nets[0].1.put(crates, 9);
                    })
                    .expect("the bay");
                    keys.asked()
                })
                .expect("the dock")
            };
            match harbour {
                Some(harbour) => net
                    .subnet_scope(harbour, |net| {
                        let within = in_the_docks(net);
                        [within, keys.asked()].concat()
                    })
                    .expect("the harbour"),
                None => in_the_docks(net),
            }
        };
        let within = |crates: usize| -> Vec<String> {
            let mut asked = vec![format!("Bays({crates})")];
            asked.extend(in_a_subnet.then(|| format!("Docks({crates})")));
            asked
        };
        assert_eq!(put(&mut net), within(1), "in a subnet {in_a_subnet}");
        keys.asked();

        net.begin_one_call();
        assert_eq!(put(&mut net), Vec::<String>::new());
        assert_eq!(put(&mut net), Vec::<String>::new());
        assert_eq!(keys.asked(), Vec::<String>::new());
        assert!(net.end_one_call().is_empty(), "none fails");
        assert_eq!(keys.asked(), ["Bays(3)", "Docks(3)"]);

        assert_eq!(put(&mut net), within(4), "each on its own again");
        keys.asked();
        keys.fail(&["Bays", "Docks"]);
        net.begin_one_call();
        assert_eq!(put(&mut net), Vec::<String>::new());
        let [bay, dock] = &net.end_one_call()[..] else {
            panic!("both fail");
        };
        assert_eq!(told(&bay.refused), words(&[("Bays", "Bays(5) broke")]));
        assert_eq!(told(&dock.refused), words(&[("Docks", "Docks(5) broke")]));
        for each in [bay, dock] {
            assert_eq!((each.landed, each.own), (false, true), "nothing landed");
        }
        assert_eq!(keys.asked(), ["Bays(5)", "Docks(5)"]);
        assert!(net.take_keys_failed_beside().is_none(), "told once");

        if !in_a_subnet {
            // The dock taken out is a net of its own, whose calls ask again.
            let docks = net.place_ref::<Net>("Docks").expect("Docks");
            let mut dock = net.take(docks, 1).pop().expect("the dock");
            let bays = dock.place_named("Bays").expect("Bays");
            let (bay, _) = dock.tokens(bays).next().expect("the bay");
            let refused = met(|| {
                dock.nested_scope(bays, bay, |nets| {
                    let crates = nets[0].1.place_ref::<u32>("Crates").expect("Crates");
                    nets[0].1.put(crates, 9);
                })
                .expect("the bay");
            })
            .expect_err("the bay's fails");
            assert_eq!(told(&refused), words(&[("Bays", "Bays(6) broke")]));
        }
    }
}

/// A named fire lands what has returned and takes the yard, all in one
/// call. Moved to another place, the yard has its keys worked out there, as
/// it lands, and not in the place it left; the bay's is worked out as the
/// call ends, and a failure names the way to it by where the yard rests
/// then. Used up, neither is asked anything.
#[test]
fn a_carrier_the_call_takes_is_asked_where_it_rests() {
    let moved = &["Moved(2)", "Bays(2)"][..];
    let back = &["Yards(2)", "Bays(2)"][..];
    for (act, fails, asked, expected) in [
        (Act::Move, &[][..], moved, None),
        (Act::Move, &["Bays"], moved, Some("Bays(2) broke")),
        (Act::Back, &[], back, None),
        (Act::Back, &["Bays"], back, Some("Bays(2) broke")),
        (Act::UseUp, &[], &[], None),
        (Act::UseUp, &["Bays"], &[], None),
    ] {
        let case = format!("{act:?}, {fails:?}");
        let mut f = port(vec![bay(3, false)], act, false);
        f.loads_returned(1);
        f.keys.fail(fails);
        let take = f.take;
        let came = met(|| f.net.fire(take).expect("not refused").expect("named"));
        assert_eq!(f.keys.asked(), asked, "{case}");
        assert_eq!(
            came.as_ref().err().map(|refused| told(refused)),
            expected.map(|broke| words(&[("Bays", broke)])),
            "{case}"
        );
        match act {
            Act::UseUp => assert_eq!(f.net.count(f.yards.id()), 0, "{case}"),
            Act::Move | Act::Back => {
                let (place, token, yard) = f.yard();
                let rests = if act == Act::Move { f.moved } else { f.yards };
                assert_eq!(place, rests.id(), "{case}");
                assert_eq!(
                    f.net.keys(place, token).expect("keys").get("crates"),
                    Some(&KeyValue::Int(2)),
                    "{case}"
                );
                if let Err(refused) = &came {
                    assert_eq!(refused.path, [f.step_to_the_yard()], "{case}");
                    assert_eq!(refused.nested_ids, [yard.id()], "{case}");
                }
                assert_eq!(f.keys.asked(), Vec::<String>::new(), "{case}: no read asks");
            }
        }
    }
}

/// A barge, a token that carries a yard.
#[derive(Debug)]
struct Barge(Net);

impl Nested for Barge {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("yard", &self.0)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("yard", &mut self.0)]
    }
}

/// A firing uses a barge up and carries its yard on in a new one: the yard's
/// net went on, so its bay's key is asked as the call ends, where the call
/// landed what the bay had loaded, and where it cancelled what was reserved
/// there, after which the new barge's own is asked again. The old barge's is
/// not.
#[test]
fn a_carrier_whose_net_went_on_in_another_token_has_what_is_inside_it_asked() {
    for (cancels, fails, asked) in [
        (false, false, &["Barges(2)", "Bays(2)"][..]),
        (false, true, &["Barges(2)", "Bays(2)"]),
        (true, false, &["Barges(2)", "Bays(3)", "Barges(3)"]),
        (true, true, &["Barges(2)", "Bays(3)", "Barges(3)"]),
    ] {
        let case = format!("cancels {cancels}, fails {fails}");
        let keys = Keys::default();
        let mut b = NetBuilder::new();
        b.exposed();
        let bays = b.place_nested::<Net>("Bays");
        b.stepping(bays, Stepping::Passive);
        b.key(bays, "crates", keys.counted("Bays"));
        b.seed(bays, [bay(3, cancels)]);
        let mut yard = b.build().expect("a yard");
        yard.check_kept_answers(false);

        let mut b = NetBuilder::new();
        b.exposed();
        let quay = b.place_nested::<Barge>("Quay");
        let barges = b.place_nested::<Barge>("Barges");
        for (place, name) in [(quay, "Quay"), (barges, "Barges")] {
            b.stepping(place, Stepping::Passive);
            let counted = keys.counted(name);
            b.key(place, "crates", move |barge: &Barge| counted(&barge.0));
        }
        b.seed(quay, [Barge(yard)]);
        let mut taking = TakeArc::new(quay);
        if cancels {
            taking = taking.cancels_reserved();
        }
        let relay = b
            .transition(
                "Relay",
                (taking.named("barge"),),
                (barges.named("out"),),
                |barge: Lent<Barge>| (barge.carry_on(Barge(Net::stand_in())),),
            )
            .inline()
            .id();
        let mut net = b.build().expect("a river");
        net.check_kept_answers(false);
        let returns = gate::Returns::of(&mut net);
        let (token, _) = net.tokens(quay.id()).next().expect("a barge");
        net.nested_scope(quay.id(), token, |nets| {
            in_the_bay(&mut *nets[0].1, &mut |bay| {
                let load = bay.transition_named("Load").expect("Load");
                bay.fire(load).expect("Load fires").expect("named");
            });
        })
        .expect("the barge");
        if !cancels {
            returns.next();
        }
        keys.asked();
        if fails {
            keys.fail(&["Bays"]);
        }
        let came = met(|| net.fire(relay).expect("not refused").expect("named"));
        assert_eq!(keys.asked(), asked, "{case}");
        let broke = format!("Bays({}) broke", if cancels { 3 } else { 2 });
        assert_eq!(
            came.err().map(|refused| told(&refused)),
            fails.then(|| words(&[("Bays", &broke)])),
            "{case}"
        );
    }
}

/// The dock used up holds the port, which holds the yard and its bay: no
/// key is worked out at any depth.
#[test]
fn nothing_inside_a_used_up_carrier_is_asked_at_any_depth() {
    let f = port(vec![bay(3, true)], Act::Move, false);
    let keys = f.keys;
    let mut b = NetBuilder::new();
    b.exposed();
    let ports = b.place_nested::<Net>("Ports");
    b.stepping(ports, Stepping::Passive);
    b.seed(ports, [f.net]);
    let dock = b.build().expect("a dock");
    let mut b = NetBuilder::new();
    b.exposed();
    let docks = b.place_nested::<Net>("Docks");
    b.stepping(docks, Stepping::Passive);
    b.seed(docks, [dock]);
    let scrap = b
        .transition(
            "Scrap",
            (TakeArc::new(docks).cancels_reserved().named("dock"),),
            (),
            |_: Lent<Net>| {},
        )
        .inline()
        .id();
    let mut sea = b.build().expect("a sea");
    sea.check_kept_answers(false);
    in_the_bay(&mut sea, &mut |bay| {
        let load = bay.transition_named("Load").expect("Load");
        assert!(bay.fire(load).unwrap().expect("named").is_reserved());
    });
    assert_eq!(keys.asked(), ["Bays(2)", "Yards(2)"], "each rests");
    keys.fail(&["Bays", "Yards"]);
    sea.record_events(true);
    let fired = sea.fire(scrap).expect("not refused").expect("named");
    assert!(fired.outcome().is_some_and(petritype::Outcome::landed));
    let cancelled = sea
        .drain_events()
        .filter(|event| matches!(event, Event::Nested { .. }))
        .count();
    assert_eq!(cancelled, 1, "the reservation in the bay was cancelled");
    assert_eq!(keys.asked(), Vec::<String>::new());
}

/// What a read asked during the call was asked: an observer reads the bay's
/// key as the firing that takes the yard launches, and where it fails the
/// call meets it, though the yard is gone as the call ends; nothing more is
/// asked.
#[test]
fn a_read_of_what_the_call_then_uses_up_is_met_by_the_call() {
    for fails in [false, true] {
        let mut f = port(vec![bay(3, false)], Act::UseUp, false);
        f.loads_returned(1);
        if fails {
            f.keys.fail(&["Bays"]);
        }
        let bays = f.bays.id();
        let (yards, token, yard) = f.yard();
        let (bay_token, _) = yard.tokens(bays).next().expect("a bay");
        f.net
            .observe(move |event: &Event, _: &[PathStep], net: &Net| {
                if matches!(event, Event::Launched { .. }) {
                    let yard = net.taken_token(yards, token).expect("just taken");
                    let yard = yard.nested().expect("a place of nets")[0].1;
                    let _ = yard.keys(bays, bay_token);
                }
            });
        let take = f.take;
        let came = met(|| f.net.fire(take).expect("not refused").expect("named"));
        assert_eq!(f.keys.asked(), ["Bays(2)"], "fails {fails}");
        assert_eq!(
            came.err().map(|refused| told(&refused)),
            fails.then(|| words(&[("Bays", "Bays(2) broke")]))
        );
    }
}

/// A harbour whose `Enter` takes a bay, which it changes, a crate put into
/// it or, where it `cancels`, its reservation cancelled, and moves it
/// through the port `Bays` of the dock it passes on to `Full`, both keyed.
fn harbour(keys: &Keys, cancels: bool, inline: bool) -> (Net, TransitionId) {
    let mut b = NetBuilder::new();
    let bays = b.place_nested::<Net>("Bays");
    b.port(bays);
    b.stepping(bays, Stepping::Passive);
    b.key(bays, "crates", keys.counted("Bays"));
    let dock = b.build().expect("a dock");

    let mut b = NetBuilder::new();
    b.exposed();
    let quay = b.place_nested::<Net>("Quay");
    let docks = b.place_nested::<Net>("Docks");
    let full = b.place_nested::<Net>("Full");
    for place in [quay, docks, full] {
        b.stepping(place, Stepping::Passive);
    }
    b.key(full, "crates", keys.counted("Full"));
    b.seed(quay, [bay(3, cancels)]);
    b.seed(docks, [dock]);
    let mut entering = TakeArc::new(quay).reaching([Reach::new("Crates").at_least(0)]);
    if cancels {
        entering = entering.cancels_reserved();
    }
    let mut enter = b.transition(
        "Enter",
        (
            entering.named("bay"),
            TakeArc::new(docks)
                .reaching([Reach::new("Bays").passing_on("bay")])
                .named("dock"),
        ),
        (full.named("out").passing_on("dock"),),
        move |bay: Lent<Net>, dock: Lent<Net>| -> Result<_, NetError> {
            if !cancels {
                let crates = bay.place_ref::<u32>("Crates").expect("Crates");
                bay.net().put(crates, 9)?;
            }
            let berth = dock.place_ref::<Net>("Bays").expect("Bays");
            dock.net().put_lent(berth, bay)?;
            Ok((dock.pass_on(),))
        },
    );
    if inline {
        enter.inline();
    }
    let enter = enter.id();
    let mut net = b.build().expect("a harbour");
    net.check_kept_answers(false);
    if cancels {
        let (token, _) = net.tokens(quay.id()).next().expect("the bay");
        net.nested_scope(quay.id(), token, |nets| {
            let load = nets[0].1.transition_named("Load").expect("Load");
            let load = nets[0].1.fire(load).expect("Load fires").expect("named");
            assert!(load.is_reserved());
        })
        .expect("the bay");
    }
    (net, enter)
}

/// As the call that lands [`harbour`]'s `Enter` ends, the bay, further in,
/// is asked before the dock, and where both fail the bay's failure goes on,
/// the dock's beside it.
#[test]
fn a_bay_moved_into_the_dock_passed_on_is_asked_before_it() {
    for (cancels, crates) in [(false, 4), (true, 3)] {
        for fails in [false, true] {
            let case = format!("cancels {cancels}, fails {fails}");
            let keys = Keys::default();
            let (mut net, enter) = harbour(&keys, cancels, true);
            keys.asked();
            let as_it_ends = [format!("Bays({crates})"), format!("Full({crates})")];
            if fails {
                keys.fail(&[&as_it_ends[0], &as_it_ends[1]]);
            }
            let came = met(|| net.fire(enter).expect("not refused").expect("named"));
            let asked = keys.asked();
            assert_eq!(asked.len(), 4, "{case}: {asked:?}");
            let names = |call: &String| call.split_once('(').map(|(name, _)| name.to_owned());
            let first: Vec<_> = asked[..2].iter().filter_map(names).collect();
            assert_eq!(first, ["Bays", "Full"], "{case}: as put, then as passed on");
            assert_eq!(asked[2..], as_it_ends, "{case}: once the landing is made");
            let broke = as_it_ends.each_ref().map(|call| format!("{call} broke"));
            assert_eq!(
                came.err().map(|refused| told(&refused)),
                fails.then(|| words(&[("Bays", &broke[0]), ("Full", &broke[1])])),
                "{case}"
            );
        }
    }
}

/// So where the harbour is itself carried, and a call on the net around it
/// lands `Enter`: the harbour comes last. The bay was asked as the function
/// moved it in, before the call, and the dock is asked as it is put out.
#[test]
fn the_carrier_around_them_both_is_asked_last() {
    let keys = Keys::default();
    let (harbour, enter) = harbour(&keys, false, false);
    let mut b = NetBuilder::new();
    b.exposed();
    let harbours = b.place_nested::<Net>("Harbours");
    b.stepping(harbours, Stepping::Passive);
    b.key(harbours, "crates", keys.counted("Harbours"));
    b.seed(harbours, [harbour]);
    let mut sea = b.build().expect("a sea");
    sea.check_kept_answers(false);
    let returns = gate::Returns::of(&mut sea);
    let (token, _) = sea.tokens(harbours.id()).next().expect("the harbour");
    sea.nested_scope(harbours.id(), token, |nets| {
        nets[0].1.fire(enter).expect("Enter fires").expect("named");
    })
    .expect("the harbour");
    returns.next();
    keys.asked();
    sea.catch_up().expect("nothing is refused");
    assert_eq!(keys.asked()[1..], ["Bays(4)", "Full(4)", "Harbours(0)"]);
}

/// The yard is in a firing's hold as the call ends, not used up: its bay
/// rests in it, and is asked.
#[test]
fn what_is_inside_a_carrier_a_firing_holds_is_asked_as_the_call_ends() {
    let f = port(vec![bay(3, false)], Act::UseUp, false);
    let (_, _, yard) = f.yard();
    let bays = f.bays.id();
    let (bay_token, _) = yard.tokens(bays).next().expect("a bay");
    let gate = gate::Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    b.exposed();
    let ports = b.place_nested::<Net>("Ports");
    b.stepping(ports, Stepping::Passive);
    b.seed(ports, [f.net]);
    let hold = b
        .transition(
            "Hold",
            (TakeArc::new(ports).named("port"),),
            (),
            move |_: Lent<Net>| held.pass(),
        )
        .id();
    let mut sea = b.build().expect("a sea");
    sea.check_kept_answers(false);
    let (token, _) = sea.tokens(ports.id()).next().expect("the port");
    let returns = gate::Returns::of(&mut sea);
    in_the_bay(&mut sea, &mut |bay| {
        let load = bay.transition_named("Load").expect("Load");
        bay.fire(load).expect("Load fires").expect("named");
    });
    returns.next();
    f.keys.asked();
    let firing = sea.fire(hold).expect("not refused").expect("named");
    assert_eq!(f.keys.asked(), ["Bays(2)", "Yards(2)"]);
    let port = sea.taken_token(ports.id(), token).expect("held");
    let port = port.nested().expect("a place of nets")[0].1;
    let (yard, _) = port.tokens(f.yards.id()).next().expect("the yard");
    let yard = port.nested(f.yards.id(), yard).expect("a net")[0].1;
    let kept = yard.keys(bays, bay_token).expect("Bays declares keys");
    assert_eq!(kept.get("crates"), Some(&KeyValue::Int(2)));
    gate.open();
    sea.wait(&[firing]).expect("it lands");
    assert_eq!(f.keys.asked(), Vec::<String>::new());
}

/// Where the landing is refused for the key of the place the yard goes to,
/// the firing fails and the yard is back: its keys, still to be worked out
/// again, are worked out in the place it went back to.
#[test]
fn a_carrier_a_failed_firing_puts_back_is_asked_where_it_went_back() {
    for back_fails in [false, true] {
        let mut f = port(vec![bay(3, false)], Act::Move, false);
        f.loads_returned(1);
        f.keys.fail(if back_fails {
            &["Moved", "Yards"]
        } else {
            &["Moved"]
        });
        let take = f.take;
        f.net.record_events(true);
        let came = met(|| f.net.fire(take).expect("not refused").expect("named"));
        assert_eq!(f.keys.asked(), ["Moved(2)", "Bays(2)", "Yards(2)"]);
        assert!(
            f.net
                .drain_events()
                .any(|event| matches!(event, Event::Failed { .. })),
            "the firing failed"
        );
        let (place, token, _) = f.yard();
        assert_eq!(place, f.yards.id());
        let keys = f.net.keys(place, token).expect("Yards declares keys");
        match came {
            Ok(fired) => {
                assert!(!back_fails);
                assert!(fired.outcome().is_some_and(|outcome| !outcome.landed()));
                assert_eq!(keys.get("crates"), Some(&KeyValue::Int(2)));
            }
            Err(refused) => {
                assert!(back_fails);
                assert_eq!(told(&refused), words(&[("Yards", "Yards(2) broke")]));
                assert_eq!((refused.place, refused.token), (place, Some(token)));
                assert!(keys.is_empty());
            }
        }
    }
}

/// A firing that takes the yard on a thread is in flight as the call ends:
/// the yard rests nowhere, and its own key is not asked; read in the
/// firing's hold, it is worked out then, once. A key that fails there gives
/// the reader no keys, and is met by the call that lands the firing.
#[test]
fn a_carrier_still_in_a_firing_s_hold_has_its_keys_worked_out_as_they_are_read() {
    for fails in [false, true] {
        in_a_firing_s_hold(fails);
    }
}

/// Still to be worked out, and not read, as a later call fails the firing
/// and puts the bay back, its keys are worked out as that call ends.
#[test]
fn a_carrier_put_back_by_a_later_call_is_asked_as_that_call_ends() {
    let keys = Keys::default();
    let mut b = NetBuilder::new();
    b.exposed();
    let bays = b.place_nested::<Net>("Bays");
    b.stepping(bays, Stepping::Passive);
    b.key(bays, "crates", keys.counted("Bays"));
    b.seed(bays, [bay(3, false)]);
    let gate = gate::Gate::new();
    let held = gate.clone();
    let leave = b
        .transition(
            "Leave",
            (TakeArc::new(bays).named("bay"),),
            (),
            move |_: Lent<Net>| -> () {
                held.pass();
                panic!("the tug broke")
            },
        )
        .id();
    let mut net = b.build().expect("a yard");
    net.check_kept_answers(false);
    let returns = gate::Returns::of(&mut net);
    let (token, _) = net.tokens(bays.id()).next().expect("a bay");
    net.nested_scope(bays.id(), token, |nets| {
        let load = nets[0].1.transition_named("Load").expect("Load");
        nets[0].1.fire(load).expect("Load fires").expect("named");
    })
    .expect("the bay");
    returns.next();
    keys.asked();
    let left = net.fire(leave).expect("Leave fires").expect("named");
    assert_eq!(keys.asked(), Vec::<String>::new());
    gate.open();
    net.wait(&[left]).expect("it fails");
    assert_eq!(keys.asked(), ["Bays(2)"]);
    let kept = net.keys(bays.id(), token).expect("the bay is back");
    assert_eq!(kept.get("crates"), Some(&KeyValue::Int(2)));
}

fn in_a_firing_s_hold(fails: bool) {
    let keys = Keys::default();
    let mut b = NetBuilder::new();
    b.exposed();
    let bays = b.place_nested::<Net>("Bays");
    let gone = b.place_nested::<Net>("Gone");
    b.stepping(bays, Stepping::Passive);
    b.stepping(gone, Stepping::Passive);
    b.key(bays, "crates", keys.counted("Bays"));
    b.seed(bays, [bay(3, false)]);
    let gate = gate::Gate::new();
    let held = gate.clone();
    let leave = b
        .transition(
            "Leave",
            (TakeArc::new(bays).named("bay"),),
            (gone.named("out").passing_on("bay"),),
            move |bay: Lent<Net>| {
                held.pass();
                (bay.pass_on(),)
            },
        )
        .id();
    let mut net = b.build().expect("a yard");
    net.check_kept_answers(false);
    let returns = gate::Returns::of(&mut net);
    let (token, _) = net.tokens(bays.id()).next().expect("a bay");
    net.nested_scope(bays.id(), token, |nets| {
        let load = nets[0].1.transition_named("Load").expect("Load");
        nets[0].1.fire(load).expect("Load fires").expect("named");
    })
    .expect("the bay");
    returns.next();
    keys.asked();

    let left = net.fire(leave).expect("Leave fires").expect("named");
    assert_eq!(keys.asked(), Vec::<String>::new(), "it rests nowhere");
    let read = |net: &Net| {
        let taken = net.taken_token(bays.id(), token).expect("in flight");
        taken
            .keys()
            .expect("Bays declares keys")
            .get("crates")
            .cloned()
    };
    if fails {
        keys.fail(&["Bays"]);
    }
    let kept = (!fails).then_some(KeyValue::Int(2));
    assert_eq!((read(&net), read(&net)), (kept.clone(), kept));
    assert_eq!(keys.asked(), ["Bays(2)"], "worked out as it is read, once");
    gate.open();
    let came = met(|| net.wait(&[left]).expect("it lands").len());
    assert_eq!(net.count(gone.id()), 1);
    assert_eq!(keys.asked(), Vec::<String>::new());
    let broke = words(&[("Bays", "Bays(2) broke")]);
    match came {
        Ok(ended) => assert_eq!((ended, fails), (1, false)),
        Err(refused) => assert_eq!((told(&refused), fails), (broke, true)),
    }
}

/// A fire lands what has returned before it chooses: the landing fills the
/// bay, and the choice reads the bay's keys through a filter, worked out for
/// the call there, once; the fire asks nothing more as it ends. Where the
/// key fails there, the bay rests without keys and `Ship` is refused, and
/// the refusal goes on. A filter of an order, asked of each token, and one
/// of an equality, asked of the index, read alike.
#[test]
fn a_read_in_the_middle_of_the_call_works_the_keys_out_for_it_once() {
    for equality in [false, true] {
        for fails in [false, true] {
            let case = format!("equality {equality}, fails {fails}");
            let keys = Keys::default();
            let mut b = NetBuilder::new();
            b.exposed();
            let pallets = b.place::<u32>("Pallets");
            let crates = b.place::<u32>("Crates");
            b.seed(pallets, [1]);
            let fill = b
                .transition(
                    "Fill",
                    (TakeArc::new(pallets).named("crate"),),
                    (crates.named("out"),),
                    |crate_: Lent<u32>| (*crate_,),
                )
                .id();
            let bay = b.build().expect("a bay");
            let mut b = NetBuilder::new();
            b.exposed();
            let bays = b.place_nested::<Net>("Bays");
            let shipped = b.place_nested::<Net>("Shipped");
            b.stepping(bays, Stepping::Passive);
            b.stepping(shipped, Stepping::Passive);
            b.key(bays, "crates", keys.counted("Bays"));
            b.seed(bays, [bay]);
            let filter = if equality {
                Filter::equal("crates", 1)
            } else {
                Filter::at_least("crates", 1)
            };
            let ship = b
                .transition(
                    "Ship",
                    (TakeArc::new(bays).filter(filter).named("bay"),),
                    (shipped.named("out").passing_on("bay"),),
                    |bay: Lent<Net>| (bay.pass_on(),),
                )
                .inline()
                .id();
            let mut net = b.build().expect("a yard");
            net.check_kept_answers(false);
            let returns = gate::Returns::of(&mut net);
            let (token, _) = net.tokens(bays.id()).next().expect("a bay");
            keys.asked();
            net.nested_scope(bays.id(), token, |nets| {
                nets[0].1.fire(fill).expect("Fill fires").expect("named");
            })
            .expect("the bay");
            assert_eq!(keys.asked(), ["Bays(0)"], "{case}: took the pallet");
            returns.next();
            if fails {
                keys.fail(&["Bays"]);
            }
            let fired = met(|| net.fire(ship)).expect("the fire's own refusal goes on");
            assert_eq!(keys.asked(), ["Bays(1)"], "{case}");
            assert_eq!(net.count(shipped.id()), usize::from(!fails), "{case}");
            if fails {
                assert!(matches!(fired, Err(NetError::NotEnabled { .. })), "{case}");
                assert!(net.keys(bays.id(), token).expect("keys").is_empty());
                assert_eq!(keys.asked(), Vec::<String>::new(), "{case}: no read asks");
            }
        }
    }
}

/// An observer told of the landing reads the keys the net has then: they
/// are worked out for its reads, once, and not again as the call ends. A
/// key that fails there is met first as the call ends, before those that
/// fail then.
#[test]
fn an_observer_in_the_middle_of_the_call_reads_the_keys_as_they_are() {
    let mut f = port(vec![bay(3, false)], Act::Move, false);
    f.loads_returned(1);
    f.keys.fail(&["Bays", "Yards"]);
    let (yards, sail) = (f.yards.id(), f.sail);
    f.net
        .observe(move |event: &Event, _: &[PathStep], net: &Net| {
            if matches!(event, Event::Launched { .. }) {
                assert!(net.distinct_values("crates", Some(&[yards])).is_empty());
            }
        });
    let refused = met(|| drop(f.net.fire(sail))).expect_err("both fail");
    assert_eq!(f.keys.asked(), ["Yards(2)", "Bays(2)"]);
    assert_eq!(
        told(&refused),
        words(&[("Yards", "Yards(2) broke"), ("Bays", "Bays(2) broke")])
    );
    assert_eq!(f.net.count(f.sailed.id()), 1);
    assert_eq!(f.net.observer_failures(), 0);

    let mut f = port(vec![bay(3, false)], Act::Move, false);
    f.loads_returned(1);
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (sees, yards) = (Arc::clone(&seen), f.yards.id());
    let sail = f.sail;
    f.net
        .observe(move |event: &Event, _: &[PathStep], net: &Net| {
            if matches!(event, Event::Launched { .. }) {
                let by_index = net
                    .query_ids(&Query::from(Filter::equal("crates", 2)))
                    .expect("Yards declares the key");
                let distinct = net.distinct_values("crates", Some(&[yards]));
                sees.lock().unwrap().push((by_index.len(), distinct));
            }
        });
    f.net.fire(sail).expect("Sail fires");
    assert_eq!(*seen.lock().unwrap(), [(1, vec![KeyValue::Int(2)])]);
    assert_eq!(f.keys.asked(), ["Yards(2)", "Bays(2)"]);
}

/// An arc that takes the yard and cancels what is reserved in it changes
/// the yard's nets as it lands, after the landing asked its key for the
/// place it lands in: the bay's key and then the yard's own are worked out
/// again as the call ends, each naming where the yard rests, and one that
/// fails leaves its token without keys and is met by the call. Used up,
/// neither is asked.
#[test]
fn a_cancel_of_what_is_reserved_in_a_carrier_is_told_where_it_rests() {
    for act in [Act::Move, Act::Back, Act::UseUp] {
        for fails in [
            &[][..],
            &["Bays"],
            &["Moved(3)", "Yards(3)"],
            &["Bays", "Moved(3)", "Yards(3)"],
        ] {
            let case = format!("{act:?}, {fails:?}");
            let mut f = port(vec![bay(3, true)], act, true);
            f.in_each_bay(|bay| {
                let load = bay.transition_named("Load").expect("Load");
                assert!(bay.fire(load).unwrap().expect("named").is_reserved());
            });
            f.keys.asked();
            f.keys.fail(fails);
            let take = f.take;
            let came = met(|| f.net.fire(take).expect("not refused").expect("named"));
            // Passed back, the yard keeps the keys it was taken with.
            let (asked, own): (&[&str], _) = match act {
                Act::Move => (&["Moved(2)", "Bays(3)", "Moved(3)"], Some("Moved")),
                Act::Back => (&["Bays(3)", "Yards(3)"], Some("Yards")),
                Act::UseUp => (&[], None),
            };
            assert_eq!(f.keys.asked(), asked, "{case}");
            let mut expected = Vec::new();
            if fails.contains(&"Bays") && act != Act::UseUp {
                expected.push(("Bays", "Bays(3) broke".to_owned()));
            }
            let own_fails = fails.len() > 1;
            if let Some(own) = own.filter(|_| own_fails) {
                expected.push((own, format!("{own}(3) broke")));
            }
            let expected: Vec<(String, String)> = expected
                .into_iter()
                .map(|(place, broke)| (place.to_owned(), broke))
                .collect();
            assert_eq!(
                came.as_ref()
                    .err()
                    .map(|refused| told(refused))
                    .unwrap_or_default(),
                expected,
                "{case}"
            );
            if act == Act::UseUp {
                continue;
            }
            let (place, token, _) = f.yard();
            if let Err(refused) = &came {
                for each in std::iter::once(&**refused).chain(&refused.also) {
                    if each.name == "Bays" {
                        assert_eq!(each.path, [f.step_to_the_yard()], "{case}");
                    } else {
                        assert_eq!((each.place, each.token), (place, Some(token)), "{case}");
                    }
                }
            }
            let keys = f.net.keys(place, token).expect("keys");
            let kept = (!own_fails).then_some(&KeyValue::Int(3));
            assert_eq!(keys.get("crates"), kept, "{case}");
            assert_eq!(f.keys.asked(), Vec::<String>::new(), "{case}: no read asks");
        }
    }
}

/// A firing takes a yard, cancelling what is reserved in it, and moves it
/// through a port into the dock it took beside it. The yard's key for the
/// port is asked as the landing is checked, and again once the cancel
/// changed it, as the call ends: where that fails, the yard rests in the
/// port without keys, and the failure names the port and the way to the
/// dock where the dock landed.
#[test]
fn a_key_that_fails_as_a_cancelled_carrier_moves_into_a_port_is_met() {
    for fails in [false, true] {
        let keys = Keys::default();
        let mut b = NetBuilder::new();
        let berth = b.place_nested::<Net>("Berth");
        b.port(berth);
        b.stepping(berth, Stepping::Passive);
        b.key(berth, "crates", keys.counted("Berth"));
        let mut dock = b.build().expect("a dock");
        dock.check_kept_answers(false);

        let mut b = NetBuilder::new();
        b.exposed();
        let bays = b.place_nested::<Net>("Bays");
        let docks = b.place_nested::<Net>("Docks");
        let full = b.place_nested::<Net>("Full");
        for place in [bays, docks, full] {
            b.stepping(place, Stepping::Passive);
        }
        b.seed(bays, [bay(3, true)]);
        b.seed(docks, [dock]);
        let enter = b
            .transition(
                "Enter",
                (
                    TakeArc::new(bays).cancels_reserved().named("bay"),
                    TakeArc::new(docks)
                        .reaching([Reach::new("Berth").passing_on("bay")])
                        .named("dock"),
                ),
                (full.named("out").passing_on("dock"),),
                move |bay: Lent<Net>, dock: Lent<Net>| {
                    dock.net().put_lent(berth, bay)?;
                    Ok::<_, NetError>((dock.pass_on(),))
                },
            )
            .inline()
            .id();
        let mut net = b.build().expect("a port");
        net.check_kept_answers(false);
        let (token, _) = net.tokens(bays.id()).next().expect("a bay");
        net.nested_scope(bays.id(), token, |nets| {
            let load = nets[0].1.transition_named("Load").expect("Load");
            nets[0].1.fire(load).expect("reserved").expect("named");
        })
        .expect("the bay");
        keys.asked();
        if fails {
            keys.fail(&["Berth(3)"]);
        }
        let came = met(|| net.fire(enter).expect("not refused").expect("named"));
        assert_eq!(keys.asked(), ["Berth(2)", "Berth(3)"], "fails {fails}");
        let (at, _) = net.tokens(full.id()).next().expect("the dock landed");
        let dock = net.nested(full.id(), at).expect("the dock")[0].1;
        let (inside, _) = dock.tokens(berth.id()).next().expect("the bay moved in");
        let kept = dock.keys(berth.id(), inside).expect("keys");
        match came {
            Ok(fired) => {
                assert!(!fails && fired.outcome().is_some_and(petritype::Outcome::landed));
                assert_eq!(kept.get("crates"), Some(&KeyValue::Int(3)));
            }
            Err(refused) => {
                assert!(fails);
                assert_eq!(told(&refused), words(&[("Berth", "Berth(3) broke")]));
                assert_eq!((refused.place, refused.token), (berth.id(), Some(inside)));
                assert_eq!(
                    refused.path,
                    [PathStep::Token {
                        place: full.id(),
                        token: at,
                        net: String::new()
                    }]
                );
                assert_eq!(refused.nested_ids, [dock.id()]);
                assert!(kept.is_empty(), "it rests without keys");
            }
        }
    }
}

/// A transition function writes into the net of the bay it passes on: the
/// landing asks its key for the place it goes to before the write is made,
/// and the call asks again, of the net as written, as it ends. A key that
/// fails before the write refuses the landing; one that fails after it
/// leaves the bay where it landed, without keys, and is met by the call.
#[test]
fn a_key_that_fails_once_a_transition_function_s_write_is_made_is_met() {
    for (to_moved, fails, asked) in [
        (true, None, &["Moved(1)", "Moved(2)"][..]),
        (true, Some("Moved(2)"), &["Moved(1)", "Moved(2)"]),
        (true, Some("Moved(1)"), &["Moved(1)"]),
        (false, None, &["Bays(2)"]),
        (false, Some("Bays(2)"), &["Bays(2)"]),
    ] {
        let case = format!("to Moved {to_moved}, fails {fails:?}");
        let keys = Keys::default();
        let mut b = NetBuilder::new();
        b.exposed();
        let bays = b.place_nested::<Net>("Bays");
        let moved = b.place_nested::<Net>("Moved");
        for (place, name) in [(bays, "Bays"), (moved, "Moved")] {
            b.stepping(place, Stepping::Passive);
            b.key(place, "crates", keys.counted(name));
        }
        b.seed(bays, [bay(1, false)]);
        let to = if to_moved { moved } else { bays };
        let fill = b
            .transition(
                "Fill",
                (TakeArc::new(bays)
                    .reaching([Reach::new("Crates")])
                    .named("bay"),),
                (to.named("out").passing_on("bay"),),
                |bay: Lent<Net>| {
                    let crates = bay.place_ref::<u32>("Crates").expect("Crates");
                    bay.net().put(crates, 9)?;
                    Ok::<_, NetError>((bay.pass_on(),))
                },
            )
            .inline()
            .id();
        let mut net = b.build().expect("a yard");
        net.check_kept_answers(false);
        keys.asked();
        keys.fail(fails.as_slice());
        let came = met(|| net.fire(fill).expect("not refused").expect("named"));
        assert_eq!(keys.asked(), asked, "{case}");
        let refused_landing = fails == Some("Moved(1)");
        let rests = if refused_landing { bays } else { to };
        let (token, _) = net.tokens(rests.id()).next().expect("a bay");
        let kept = net.keys(rests.id(), token).expect("keys");
        match came {
            Ok(fired) if refused_landing => {
                assert!(fired.outcome().is_some_and(|end| !end.landed()), "{case}");
                assert_eq!(kept.get("crates"), Some(&KeyValue::Int(1)), "{case}");
            }
            Ok(fired) => {
                assert!(fails.is_none(), "{case}");
                assert!(fired.outcome().is_some_and(petritype::Outcome::landed));
                assert_eq!(kept.get("crates"), Some(&KeyValue::Int(2)), "{case}");
            }
            Err(refused) => {
                assert!(fails.is_some(), "{case}");
                assert_eq!((refused.place, refused.token), (rests.id(), Some(token)));
                assert!(kept.is_empty(), "{case}: it rests without keys");
            }
        }
    }
}

/// A search of the key index in the middle of a call finds what reading
/// every token would, in the order they stand: the bays the call changed
/// among those it did not, each asked once.
#[test]
fn a_search_in_the_middle_of_the_call_finds_the_changed_among_the_others() {
    let keys = Keys::default();
    let mut b = NetBuilder::new();
    b.exposed();
    let bays = b.place_nested::<Net>("Bays");
    let ships = b.place::<u32>("Ships");
    b.stepping(bays, Stepping::Passive);
    b.key(bays, "crates", keys.counted("Bays"));
    b.seed(bays, [3, 2, 3, 4, 2].map(|crates| bay(crates, false)));
    b.seed(ships, [1]);
    let sail = b
        .transition(
            "Sail",
            (TakeArc::new(ships).named("ship"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .id();
    let mut net = b.build().expect("a yard");
    net.check_kept_answers(false);
    let returns = gate::Returns::of(&mut net);
    let tokens: Vec<TokenId> = net.tokens(bays.id()).map(|(token, _)| token).collect();
    // The first and the fourth give a crate up: 2, 2, 3, 3, 2.
    for at in [0, 3] {
        net.nested_scope(bays.id(), tokens[at], |nets| {
            let load = nets[0].1.transition_named("Load").expect("Load");
            nets[0].1.fire(load).expect("Load fires").expect("named");
        })
        .expect("the bay");
        returns.next();
    }
    keys.asked();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sees = Arc::clone(&seen);
    net.observe(move |event: &Event, _: &[PathStep], net: &Net| {
        if matches!(event, Event::Launched { .. }) {
            let found = |crates: i64| -> Vec<TokenId> {
                let query = Query::from(Filter::equal("crates", crates));
                let found = net.query_ids(&query).expect("Bays declares the key");
                found.into_iter().map(|(_, token)| token).collect()
            };
            let distinct = net.distinct_values("crates", None);
            sees.lock()
                .unwrap()
                .push((found(2), found(3), found(4), distinct));
        }
    });
    net.fire(sail).expect("Sail fires");
    assert_eq!(
        *seen.lock().unwrap(),
        [(
            vec![tokens[0], tokens[1], tokens[4]],
            vec![tokens[2], tokens[3]],
            vec![],
            vec![KeyValue::Int(2), KeyValue::Int(3)]
        )]
    );
    assert_eq!(keys.asked(), ["Bays(2)", "Bays(3)"], "the two that landed");
    // As the call ended, the two went back into the index.
    let query = Query::from(Filter::equal("crates", 3));
    let found = net.query_ids(&query).expect("Bays declares the key");
    assert_eq!(found, [(bays.id(), tokens[2]), (bays.id(), tokens[3])]);
}
