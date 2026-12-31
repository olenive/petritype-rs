//! A read arc names a whole subnet (`rules/nets-inside-nets.md` 5): the tests that
//! Python and Rust write under the same names. The net is the harbour and its ship's
//! hold (`support::harbour`).
//!
//! "Under way" means that a firing is reserved, in flight or between tries, and that a
//! test runs with each in turn.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use petritype::control::{Control, Value};
use petritype::drivers::{self, Limits, Mode};
use petritype::{
    BindingFunction, Candidates, DueKind, Event, FailureKind, Filter, Firing, FreeTokenWaiting,
    Guard, HolderState, KeyInfo, Launch, Lent, Net, NetBuilder, NetError, NotEnabledReason,
    Outcome, PathStep, PortUse, Reach, ReadArc, ResetArc, SubnetInUse, TakeArc, Timing, TokenUse,
    Waiting,
};

use crate::support;
use support::gate::{Gate, Returns};
use support::harbour::{
    at, completed, crates, firable, harbour, held_hold, hold, hold_with, in_hold, listening, load,
    moves, quiescent, sails, texts, the_hold, told, unload, waits,
};
use support::van::{Held, NobodyAtHome, WAYS, Way, fire, status, still};

const MINUTE: Duration = Duration::from_secs(60);
const HALF: Duration = Duration::from_secs(30);

fn begun(net: &mut Net, name: &str) -> Firing {
    let firing = fire(net, name);
    assert!(firing.outcome().is_none(), "{name}");
    firing
}

fn landed(firing: &Firing) -> bool {
    matches!(firing.outcome(), Some(Outcome::Landed { .. }))
}

fn try_fire(net: &mut Net, name: &str) -> NetError {
    let transition = net.transition_named(name).unwrap();
    net.fire(transition).expect_err("it waits")
}

/// The refusal of a fire by name of a transition that waits for the hold.
fn refused(net: &mut Net, name: &str) -> SubnetInUse {
    match try_fire(net, name) {
        NetError::SubnetInUse(refused) => *refused,
        other => panic!("{name}: {other}"),
    }
}

fn free_token(net: &Net) -> FreeTokenWaiting {
    match net.waiting() {
        Some(Waiting::FreeToken(waiting)) => waiting,
        other => panic!("{other:?}"),
    }
}

/// `held` ends the firing `firing` of `net` itself.
fn end(held: &Held, net: &mut Net, firing: &Firing) {
    held.end(net, |net, f| f(net), firing);
}

fn end_in_hold(held: &Held, net: &mut Net, firing: &Firing) {
    held.end(net, in_hold, firing);
}

fn run(net: &mut Net, mode: Mode, limits: Limits) {
    drivers::run(net, mode, limits).unwrap();
}

/// Everything that a harbour launches: by fires, by a step of each net in turn, or by a
/// run.
fn one_after_another(net: &mut Net, how: &str) {
    match how {
        "fires" => while net.fire(None).unwrap().is_some() {},
        "steps" => {
            for _ in 0..4 {
                net.step().unwrap();
                in_hold(net, &mut |hold| {
                    hold.step().unwrap();
                });
            }
        }
        "a run" => run(net, Mode::Sequential, Limits::default()),
        _ => run(net, Mode::Concurrent, Limits::default()),
    }
}

const HOW: [&str; 4] = ["fires", "steps", "a run", "a concurrent run"];

// ----- 1 to 3: what is read ---------------------------------------------------------

#[test]
fn a_read_arc_reads_a_whole_subnet() {
    for inline in [true, false] {
        let handed = Arc::new(Mutex::new(Vec::new()));
        let sees = Arc::clone(&handed);
        let inner = hold([&["tea"], &[], &["silk", "rice", "salt"]]);
        let id = inner.id();
        let mut net = harbour(inner, 1, &[], |b, at| {
            let mut sail = b.transition(
                "Sail",
                (
                    ReadArc::new(at.hold).named("hold"),
                    TakeArc::new(at.orders).named("order"),
                ),
                (),
                move |hold: &Net, _: Lent<u32>| {
                    let seen = (hold.id(), crates(hold, "Crates"), hold.completed());
                    sees.lock().unwrap().push(seen);
                },
            );
            if inline {
                sail.inline();
            }
        });
        let events = Arc::new(Mutex::new(Vec::new()));
        let hears = Arc::clone(&events);
        net.observe(move |event, _, _| hears.lock().unwrap().push(event.clone()));
        let sail = net.transition_named("Sail").unwrap();
        let firing = net.fire_with(sail, Launch::WAIT).unwrap().unwrap();
        assert!(landed(&firing), "{firing:?}");
        let stowed = texts(&["silk", "rice", "salt"]);
        assert_eq!(
            *handed.lock().unwrap(),
            [(id, stowed.clone(), Some(true))],
            "the hold itself"
        );
        let hold = the_hold(&net);
        assert_eq!(crates(hold, "Hatch"), ["tea"]);
        assert_eq!(crates(hold, "Crates"), stowed);
        let events = events.lock().unwrap();
        let named = events.iter().find_map(|event| match event {
            Event::Launched { tokens, .. } => tokens.clone(),
            _ => None,
        });
        let named: Vec<_> = named.unwrap().iter().map(|token| token.place).collect();
        assert_eq!(named, [at(&net, "Orders")], "a subnet is no token");
        assert_eq!(net.count(at(&net, "Hold")), 0);
        assert_eq!(net.tokens(at(&net, "Hold")).count(), 0);
    }
}

/// The hold has two crates to stow, and `Sail` goes once both are.
#[test]
fn a_read_arc_on_a_subnet_filters_on_quiescent() {
    for how in HOW {
        let mut net = harbour(hold([&["tea", "silk"], &[], &[]]), 1, &[], |b, at| {
            sails(b, at, "Sail", Some(quiescent()), None);
        });
        let heard = listening(&mut net);
        assert!(!status(&net, "Sail").enabled);
        one_after_another(&mut net, how);
        assert_eq!(told(&heard), ["Hold", "Hold", "Harbour"], "{how}");
    }
}

/// The hold has 2 crates, and 2 more to stow. `Sail` goes once the third is stowed.
#[test]
fn a_read_arc_on_a_subnet_filters_on_completed() {
    for how in HOW {
        let stock: [&[&str]; 3] = [&["tea", "silk"], &[], &["rice", "salt"]];
        let mut net = harbour(hold(stock), 1, &[], |b, at| {
            sails(b, at, "Sail", Some(completed()), None);
        });
        let stowed = Arc::new(AtomicU32::new(0));
        let hears = Arc::clone(&stowed);
        net.observe(move |event, _, net| {
            if matches!(event, Event::Launched { .. }) && net.place_named("Hold").is_some() {
                let there = crates(the_hold(net), "Crates").len() as u32;
                hears.store(there, Ordering::Relaxed);
            }
        });
        assert!(!status(&net, "Sail").enabled);
        one_after_another(&mut net, how);
        assert_eq!(net.count(at(&net, "Orders")), 0, "{how}");
        assert!(stowed.load(Ordering::Relaxed) >= 3, "{how}");
    }
}

#[test]
fn a_hold_without_criteria_is_told_as_such() {
    let mut b = still();
    support::harbour::hold_in(&mut b, [&[], &[], &["tea"]]);
    let mut net = harbour(b.build().unwrap(), 1, &[], |b, at| {
        sails(b, at, "Sail", Some(completed()), None);
    });
    let refused = try_fire(&mut net, "Sail").to_string();
    assert!(
        refused.ends_with(
            "no binding; key \"completed\" of the subnet of \"Hold\" is absent: it declares no \
             completion criteria"
        ),
        "{refused}"
    );
    let NetError::NotEnabled { reason, .. } = try_fire(&mut net, "Sail") else {
        panic!("{refused}")
    };
    let NotEnabledReason::NoCompletionCriteria { token, .. } = *reason else {
        panic!("{reason:?}")
    };
    assert_eq!((&*token.name, token.id), ("Hold", None));
}

#[test]
fn a_function_that_fails_inside_the_hold_is_named() {
    let inner = hold_with([&[], &["silk"], &[]], |b, places| {
        let broken = Filter::function("weighs", |_: &String| -> bool {
            panic!("the label cannot be read")
        });
        b.transition(
            "Weigh",
            (TakeArc::new(places.quay).filter(broken).named("crate"),),
            (),
            |_: Lent<String>| {},
        )
        .inline();
    });
    let mut net = harbour(inner, 1, &[], |b, at| {
        sails(b, at, "Sail", Some(quiescent()), None);
    });
    let failure = status(&net, "Sail").failure_inside.expect("a failure");
    let hold = at(&net, "Hold");
    assert_eq!(
        (failure.key, &*failure.token.name, failure.token.id),
        ("quiescent", "Hold", None)
    );
    assert_eq!(failure.path, [PathStep::Subnet { place: hold }]);
    let refused = try_fire(&mut net, "Sail").to_string();
    assert!(
        refused.contains(
            "key \"quiescent\" of the subnet of \"Hold\" is false because transition \"Weigh\" in \
             it could not be judged: "
        ),
        "{refused}"
    );
}

#[test]
fn a_filter_of_the_designer_reads_the_subnet() {
    let light = Filter::function("nothing on the quay", |hold: &Net| {
        crates(hold, "Quay").is_empty()
    });
    let mut net = harbour(hold([&[], &["tea"], &[]]), 1, &[], |b, at| {
        sails(b, at, "Sail", Some(light), None);
    });
    assert!(!firable(&net, "Sail"));
    let quay = net.port_ref::<String>(at(&net, "Hold"), "Quay").unwrap();
    let (token, _) = net.tokens(quay.id()).next().unwrap();
    net.remove(quay.id(), token).unwrap();
    assert!(firable(&net, "Sail"));
}

// ----- 4 to 6: what the firing that reads holds ---------------------------------------

/// A net for a hold with a transition `Wait` that waits for its launch, and `Go`.
fn worker() -> Net {
    let mut b = still();
    let hatch = b.place::<String>("Hatch");
    let quay = b.place::<String>("Quay");
    b.port(hatch);
    b.port(quay);
    for place in [hatch, quay] {
        #[cfg(feature = "serde")]
        b.serializable(place);
        b.seed(place, texts(&["tea"]));
    }
    b.transition(
        "Wait",
        (TakeArc::new(quay).named("crate"),),
        (),
        |_: Lent<String>| {},
    )
    .inline()
    .waits_for_launch();
    b.transition(
        "Go",
        (TakeArc::new(hatch).named("crate"),),
        (),
        |_: Lent<String>| {},
    )
    .inline();
    b.build().unwrap()
}

/// `Sail` under way: every call into the hold, or into a net inside it, is refused, and
/// so is a write at its port. In this library each such call is a scope or a write
/// through the place of the port, which the compiler settles.
#[test]
fn a_subnet_read_by_a_firing_changes_only_by_that_firing() {
    for way in WAYS {
        for inside in [false, true] {
            let held = Held::new(way);
            let inner = if inside {
                let mut b = still();
                let hatch = b.place::<String>("Hatch");
                let quay = b.place::<String>("Quay");
                b.port(hatch);
                b.port(quay);
                b.subnet_place("Room", worker());
                b.build().unwrap()
            } else {
                worker()
            };
            let mut net = harbour(inner, 1, &[], |b, at| {
                sails(b, at, "Sail", None, Some(&held));
                b.control(Control::inject("load", "Load", at.hatch, |_, _| {
                    "tar".to_owned()
                }));
            });
            let place = at(&net, "Hold");
            net.subnet_scope(place, |hold| match inside {
                true => {
                    let room = at(hold, "Room");
                    let wait = hold.subnet_scope(room, |work| begun(work, "Wait"));
                    wait.unwrap()
                }
                false => begun(hold, "Wait"),
            })
            .unwrap();
            let sail = begun(&mut net, "Sail");
            let said = match way {
                Way::Reserved => "is reserved",
                Way::InFlight => "is in flight",
                Way::BetweenTries => {
                    "is between tries, until it lands, fails for good or is cancelled"
                }
            };
            let words = format!(
                "the subnet of place \"Hold\" is held still while firing {} of transition \"Sail\" \
                 ({:?}), which reads the whole subnet, {said}",
                sail.id(),
                sail.transition(),
            );
            let reached = Arc::new(AtomicU32::new(0));
            let reaches = Arc::clone(&reached);
            let refused = net
                .subnet_scope(place, move |_| reaches.fetch_add(1, Ordering::Relaxed))
                .unwrap_err();
            assert!(refused.to_string().contains(&words), "{refused}");
            let NetError::SubnetHeld { reads, firing, .. } = refused else {
                panic!("{refused}")
            };
            assert_eq!((reads, firing), (true, sail.id()));
            assert_eq!(reached.load(Ordering::Relaxed), 0);
            assert!(net.subnet_observers(place).is_err());
            assert_eq!(net.subnet_held_by(place), Some(sail.transition()));
            let hatch = net.port_ref::<String>(place, "Hatch").unwrap();
            let before = crates(&net, "Hatch");
            for refused in [
                net.try_put(hatch, "tar".to_owned())
                    .unwrap_err()
                    .to_string(),
                net.press("load", Value::None).unwrap_err().to_string(),
            ] {
                assert!(refused.contains(&words), "{refused}");
            }
            assert_eq!(crates(&net, "Hatch"), before);
            end(&held, &mut net, &sail);
            assert_eq!(net.subnet_held_by(place), None);
            net.try_put(hatch, "tar".to_owned()).unwrap();
            let rooms = inside.then(|| at(the_hold(&net), "Room"));
            in_hold(&mut net, &mut |hold| match rooms {
                Some(room) => {
                    hold.subnet_scope(room, |work| assert!(landed(&fire(work, "Go"))))
                        .unwrap();
                }
                None => assert!(landed(&fire(hold, "Go"))),
            });
        }
    }
}

#[test]
fn no_other_firing_uses_a_port_of_a_subnet_that_is_read() {
    for way in WAYS {
        let held = Held::new(way);
        let mut net = harbour(hold([&[], &["silk"], &[]]), 1, &["tea"], |b, at| {
            sails(b, at, "Sail", None, Some(&held));
            load(b, at, None);
            b.transition(
                "Lift",
                (TakeArc::new(at.quay).named("crate"),),
                (),
                |_: Lent<String>| {},
            )
            .inline();
        });
        let sail = begun(&mut net, "Sail");
        for (name, would) in [("Load", PortUse::Puts), ("Lift", PortUse::Takes)] {
            assert!(waits(&net, name), "{way:?} {name}");
            let refusal = refused(&mut net, name);
            assert_eq!(
                (&*refusal.name, &*refusal.place_name, refusal.would),
                (name, "Hold", Some(would))
            );
            assert_eq!(
                (refusal.holder.firing, &*refusal.holder.name),
                (sail.id(), "Sail")
            );
            let (how, until, once) = match way {
                Way::InFlight => ("", "until it lands", "that firing has landed"),
                Way::Reserved => (
                    ", reserved,",
                    "until it lands or is cancelled",
                    "that firing has landed or has been cancelled",
                ),
                Way::BetweenTries => (
                    ", between tries,",
                    "until it lands, fails for good or is cancelled",
                    "that firing has ended",
                ),
            };
            assert_eq!(
                refusal.to_string(),
                format!(
                    "transition {name:?}, which {would} a port of the subnet of \"Hold\", waits: \
                     firing {} of transition \"Sail\"{how} reads it, {until}, and a firing reads a \
                     subnet only while no other changes it, so that what it read is still true when \
                     it lands. Fire it again once {once}",
                    sail.id()
                )
            );
        }
        assert!(net.fire(None).unwrap().is_none());
        if way == Way::InFlight {
            let waiting = free_token(&net);
            assert_eq!(waiting.name, "Load");
            assert_eq!(waiting.token_use, TokenUse::Change);
            let token = waiting.token.unwrap();
            assert_eq!((&*token.name, token.id), ("Hold", None));
            let holder = waiting.holder.unwrap();
            assert_eq!(
                (holder.firing, holder.state, holder.path),
                (sail.id(), HolderState::Reads, Some(vec![]))
            );
        }
        end(&held, &mut net, &sail);
        assert!(firable(&net, "Load") && firable(&net, "Lift"));
        fire(&mut net, "Load");
        assert_eq!(crates(&net, "Hatch"), ["tea"]);
    }
}

/// `Mend`, in the hold, fails its first try. Its second comes due while `Sail` is under
/// way, or its deadline passes. Where `Sail` is between tries, that is at the instant of
/// its own next try, since no simulated clock moves past a thing that is due.
#[test]
fn nothing_goes_on_inside_a_subnet_that_is_read() {
    for way in WAYS {
        for a_try in [true, false] {
            let case = format!("{way:?}, a try {a_try}");
            let later = if way == Way::BetweenTries {
                MINUTE
            } else {
                HALF
            };
            let mended = Arc::new(AtomicU32::new(0));
            let mends = Arc::clone(&mended);
            let inner = hold_with([&["tea"], &[], &[]], |b, _| {
                let tears = b.place::<u32>("Tears");
                let ropes = b.place::<u32>("Ropes");
                b.seed(tears, [1]);
                b.seed(ropes, [1]);
                let mut mend = b.transition(
                    "Mend",
                    (TakeArc::new(tears).named("tear"),),
                    (),
                    move |_: Lent<u32>| match mends.fetch_add(1, Ordering::Relaxed) {
                        0 => Err(NobodyAtHome),
                        _ => Ok(()),
                    },
                );
                mend.inline().tries(2);
                if a_try {
                    mend.wait_between_tries(Timing::after(later));
                } else {
                    mend.wait_between_tries(Timing::after(5 * MINUTE))
                        .net_time_deadline(Timing::after(later));
                }
                b.transition(
                    "Tie",
                    (TakeArc::new(ropes).named("rope"),),
                    (),
                    |_: Lent<u32>| {},
                )
                .inline()
                .waits_for_launch();
            });
            let held = Held::new(way);
            let mut net = harbour(inner, 1, &[], |b, at| {
                sails(b, at, "Sail", None, Some(&held));
            });
            let mut inside = None;
            in_hold(&mut net, &mut |hold| {
                inside = Some((begun(hold, "Mend"), begun(hold, "Tie")));
            });
            let (mend, tie) = inside.unwrap();
            let sail = begun(&mut net, "Sail");
            net.advance_by(later).unwrap();
            if way != Way::BetweenTries {
                assert!(net.fire(None).unwrap().is_none(), "{case}");
                net.catch_up().unwrap();
                net.catch_up_deep().unwrap();
            }
            assert_eq!(mended.load(Ordering::Relaxed), 1, "{case}");
            assert!(mend.outcome().is_none() && tie.outcome().is_none());
            assert_eq!(crates(&net, "Hatch"), ["tea"], "{case}");
            if way != Way::BetweenTries {
                let clock = match net.waiting() {
                    Some(Waiting::Launch(waiting)) => waiting.clock.expect("beside Tie"),
                    Some(Waiting::Clock(waiting)) => waiting,
                    other => panic!("{case}: {other:?}"),
                };
                assert_eq!(clock.name, "Mend", "{case}");
                let holder = clock.holder.expect("who holds the hold");
                assert_eq!((holder.firing, &*holder.name), (sail.id(), "Sail"));
                let what = matches!(clock.what, DueKind::Try(_));
                assert_eq!(what, a_try, "{case}: {:?}", clock.what);
            }
            if way == Way::BetweenTries {
                net.wait(std::slice::from_ref(&sail)).unwrap();
                assert!(landed(&sail));
            } else {
                end(&held, &mut net, &sail);
            }
            net.catch_up_deep().unwrap();
            assert!(tie.outcome().is_none());
            if a_try {
                assert!(landed(&mend), "{case}: {mend:?}");
                assert_eq!(mended.load(Ordering::Relaxed), 2);
            } else {
                let Some(Outcome::Failed(failed)) = mend.outcome() else {
                    panic!("{case}: {mend:?}")
                };
                assert_eq!(failed.kind, FailureKind::DeadlinePassed);
                assert_eq!(mended.load(Ordering::Relaxed), 1);
                let words = failed.to_string();
                assert!(
                    words.contains(&format!("firing {} of transition \"Sail\"", sail.id())),
                    "{case}: {words}"
                );
            }
            in_hold(&mut net, &mut |hold| {
                hold.launch(tie.id(), Value::None).unwrap();
            });
        }
    }
}

// ----- 7 to 9: what a transition that reads waits for ----------------------------------

/// A hold that carries `inner` in `Boxes`, a place of nets, with nothing to do itself.
fn nested_in(inner: Net) -> Net {
    let mut b = still();
    let boxes = b.place_nested::<Net>("Boxes");
    b.seed(boxes, [inner]);
    for name in ["Hatch", "Quay"] {
        let place = b.place::<String>(name);
        b.port(place);
    }
    b.build().unwrap()
}

/// Calls `f` with the hold or, `inside`, the net it carries.
fn in_work(net: &mut Net, inside: bool, f: &mut dyn FnMut(&mut Net)) {
    in_hold(net, &mut |hold| {
        if !inside {
            return f(hold);
        }
        let boxes = at(hold, "Boxes");
        let (token, _) = hold.tokens(boxes).next().unwrap();
        hold.nested_scope(boxes, token, |nets| f(nets[0].1))
            .unwrap();
    });
}

#[test]
fn a_reading_transition_waits_for_a_firing_in_flight_in_the_subnet() {
    for inside in [false, true] {
        let held = Held::new(Way::InFlight);
        let work = held_hold([&["tea", "silk"], &[], &[]], &held);
        let work_id = work.id();
        let inner = if inside { nested_in(work) } else { work };
        let mut net = harbour(inner, 2, &[], |b, at| {
            sails(b, at, "Sail", None, None);
        });
        let mut stow = None;
        in_work(&mut net, inside, &mut |work| {
            stow = Some(begun(work, "Stow"))
        });
        let stow = stow.unwrap();
        assert!(waits(&net, "Sail"));
        let refusal = refused(&mut net, "Sail");
        assert_eq!(
            (refusal.would, &*refusal.holder.name, refusal.holder.firing),
            (None, "Stow", stow.id())
        );
        let hold_id = the_hold(&net).id();
        let within = if inside {
            format!(", a net inside net \"{hold_id:?}\"")
        } else {
            String::new()
        };
        assert_eq!(
            refusal.to_string(),
            format!(
                "transition \"Sail\", which reads the whole subnet of \"Hold\", waits: a firing of \
                 transition \"Stow\" is in flight in net \"{work_id:?}\"{within}, until it lands, \
                 and a firing reads a subnet only while no other changes it, so that what it read \
                 is still true when it lands. Fire it again once that firing has landed"
            )
        );
        assert!(
            net.fire(None).unwrap().is_none(),
            "the hold is held still for Sail"
        );
        in_work(&mut net, inside, &mut |work| {
            let refused = try_fire(work, "Stow");
            assert!(matches!(refused, NetError::NetHeld(_)), "{refused}");
        });
        let waiting = free_token(&net);
        assert_eq!(
            (&*waiting.name, waiting.token_use),
            ("Sail", TokenUse::Read)
        );
        assert_eq!(waiting.token.unwrap().id, None);
        let holder = waiting.holder.unwrap();
        let mut way = vec![PathStep::Subnet {
            place: at(&net, "Hold"),
        }];
        if inside {
            let boxes = at(the_hold(&net), "Boxes");
            let (token, _) = the_hold(&net).tokens(boxes).next().unwrap();
            way.push(PathStep::Token {
                place: boxes,
                token,
                net: String::new(),
            });
        }
        assert_eq!(
            (holder.firing, holder.state, holder.path),
            (stow.id(), HolderState::InFlight, Some(way))
        );
        let heard = listening(&mut net);
        held.end(&mut net, |net, f| in_work(net, inside, f), &stow);
        assert!(firable(&net, "Sail"));
        net.fire(None).unwrap().expect("Sail");
        assert_eq!(told(&heard), ["Harbour"], "inside {inside}");
    }
}

#[test]
fn a_reading_transition_waits_for_no_reserved_firing_and_no_wait_between_tries() {
    for way in [Way::Reserved, Way::BetweenTries] {
        for inside in [false, true] {
            let held = Held::new(way);
            let work = held_hold([&["tea"], &[], &[]], &held);
            let inner = if inside { nested_in(work) } else { work };
            let mut net = harbour(inner, 1, &[], |b, at| {
                sails(b, at, "Sail", None, None);
            });
            let mut stow = None;
            in_work(&mut net, inside, &mut |work| {
                stow = Some(begun(work, "Stow"))
            });
            assert!(firable(&net, "Sail"), "{way:?} {inside}");
            let sail = net.fire(None).unwrap().expect("Sail");
            assert!(landed(&sail));
            assert_eq!(net.count(at(&net, "Orders")), 0);
            held.end(&mut net, |net, f| in_work(net, inside, f), &stow.unwrap());
        }
    }
}

#[test]
fn a_reading_transition_waits_for_a_firing_that_uses_a_port() {
    for way in WAYS {
        for uses in ["Load", "Lift", "Fill", "Drain"] {
            let case = format!("{way:?} {uses}");
            let held = Held::new(way);
            let inner = hold_with([&[], &["silk"], &[]], |b, _| {
                let fuel = b.quantitative_place::<i64>("Fuel");
                b.seed_amount(fuel, 5);
                b.port(fuel);
            });
            let mut net = harbour(inner, 1, &["tea"], |b, at| {
                sails(b, at, "Sail", None, None);
                let fuel = b.quantitative_port_of::<i64>(at.hold, "Fuel");
                let kept = held.clone();
                let sinks = move |_: Lent<String>| kept.pass();
                match uses {
                    "Load" => {
                        load(b, at, Some(&held));
                    }
                    "Lift" => {
                        let arc = TakeArc::new(at.quay).named("crate");
                        held.declare(b.transition("Lift", (arc,), (), sinks));
                    }
                    "Fill" => {
                        let arc = TakeArc::new(at.lorry).named("crate");
                        let mut fill = b.transition("Fill", (arc,), (), sinks);
                        fill.amount_arc(fuel.put(2).named("fuel"));
                        held.declare(fill);
                    }
                    _ => {
                        let arc = TakeArc::new(at.lorry).named("crate");
                        let mut drain = b.transition("Drain", (arc,), (), sinks);
                        drain.amount_arc(fuel.take(2).named("fuel"));
                        held.declare(drain);
                    }
                }
            });
            assert!(firable(&net, "Sail"), "{case}");
            let user = begun(&mut net, uses);
            assert!(waits(&net, "Sail"), "{case}");
            let refusal = refused(&mut net, "Sail");
            assert_eq!(
                (&*refusal.holder.name, refusal.holder.firing, refusal.would),
                (uses, user.id(), None),
                "{case}"
            );
            assert!(net.fire(None).unwrap().is_none(), "{case}");
            if way == Way::InFlight {
                let waiting = free_token(&net);
                let holder = waiting.holder.unwrap();
                assert_eq!(
                    (waiting.token_use, holder.state, holder.path),
                    (TokenUse::Read, HolderState::InFlight, Some(vec![])),
                    "{case}"
                );
            }
            end(&held, &mut net, &user);
            assert!(firable(&net, "Sail"), "{case}");
        }
    }
}

// ----- 10 to 14: beside other firings, and a firing that uses the ports too --------------

#[test]
fn several_firings_read_one_subnet_at_the_same_time() {
    for way in WAYS {
        let (first, second) = (Held::new(way), Held::new(Way::InFlight));
        let mut net = harbour(hold([&["tea"], &[], &[]]), 2, &[], |b, at| {
            sails(b, at, "Sail", None, Some(&first));
            sails(b, at, "Inspect", None, Some(&second));
        });
        let sail = begun(&mut net, "Sail");
        let inspect = begun(&mut net, "Inspect");
        end(&second, &mut net, &inspect);
        let place = at(&net, "Hold");
        assert_eq!(
            net.subnet_held_by(place),
            Some(sail.transition()),
            "{way:?}"
        );
        assert!(net.fire(None).unwrap().is_none(), "Stow waits still");
        end(&first, &mut net, &sail);
        assert!(net.fire(None).unwrap().is_some(), "Stow");
    }
}

#[test]
fn a_reader_of_a_port_and_an_inhibitor_arc_go_on_beside_a_reader_of_the_subnet() {
    for way in WAYS {
        let (held, looking) = (Held::new(way), Held::new(Way::InFlight));
        let mut net = harbour(hold([&[], &["silk"], &[]]), 3, &[], |b, at| {
            sails(b, at, "Sail", None, Some(&held));
            let kept = looking.clone();
            b.transition(
                "Look",
                (ReadArc::new(at.quay).named("crate"),),
                (),
                move |_: &String| kept.pass(),
            );
            b.transition(
                "Wave",
                (TakeArc::new(at.orders).named("order"),),
                (),
                |_: Lent<u32>| {},
            )
            .inline()
            .inhibitor(petritype::InhibitorArc::new(at.hatch).named("crates"));
        });
        let sail = begun(&mut net, "Sail");
        let look = begun(&mut net, "Look");
        assert!(landed(&fire(&mut net, "Wave")), "{way:?}");
        end(&held, &mut net, &sail);
        assert!(look.outcome().is_none());
        assert!(firable(&net, "Sail"), "Sail can go while Look is in flight");
        end(&looking, &mut net, &look);
    }
}

/// `Look` reads an amount at a port while `Sail` reads the hold: the level says so.
#[test]
fn a_reader_of_an_amount_at_a_port_goes_on_beside_a_reader_of_the_subnet() {
    for way in WAYS {
        let (held, looking) = (Held::new(way), Held::new(Way::InFlight));
        let inner = hold_with([&[], &[], &[]], |b, _| {
            let fuel = b.quantitative_place::<i64>("Fuel");
            b.seed_amount(fuel, 5);
            b.port(fuel);
        });
        let mut port = None;
        let mut net = harbour(inner, 1, &[], |b, at| {
            sails(b, at, "Sail", None, Some(&held));
            let fuel = b.quantitative_port_of::<i64>(at.hold, "Fuel");
            port = Some(fuel);
            let kept = looking.clone();
            b.transition("Look", (), (), move || kept.pass())
                .amount_arc(fuel.read(3).named("fuel"));
        });
        let sail = begun(&mut net, "Sail");
        let look = begun(&mut net, "Look");
        let level = net.level(port.unwrap());
        assert_eq!((level.amount, level.reading), (5, Some(3)), "{way:?}");
        end(&looking, &mut net, &look);
        assert_eq!(net.level(port.unwrap()).reading, None, "{way:?}");
        end(&held, &mut net, &sail);
    }
}

/// The filter accepts the hold while a crate is on the quay, which `Unload` takes.
#[test]
fn a_firing_can_read_the_subnet_and_use_its_ports() {
    let laden = || {
        Filter::function("one crate on the quay", |hold: &Net| {
            crates(hold, "Quay").len() == 1
        })
    };
    for inline in [true, false] {
        for filter in [laden(), quiescent()] {
            let seen = Arc::new(Mutex::new(Vec::new()));
            let sees = Arc::clone(&seen);
            let mut net = harbour(hold([&[], &["silk"], &[]]), 1, &[], |b, at| {
                let mut unload = b.transition(
                    "Unload",
                    (
                        ReadArc::new(at.hold).filter(filter).named("hold"),
                        TakeArc::new(at.quay).named("crate"),
                    ),
                    (at.hatch.named("hatch").passing_on("crate"),),
                    move |hold: &Net, one: Lent<String>| {
                        sees.lock().unwrap().push(crates(hold, "Quay"));
                        (one.pass_on(),)
                    },
                );
                if inline {
                    unload.inline();
                }
            });
            let unloads = net.transition_named("Unload").unwrap();
            let firing = net.fire_with(unloads, Launch::WAIT).unwrap().unwrap();
            assert!(landed(&firing), "{firing:?}");
            assert_eq!(crates(&net, "Hatch"), ["silk"]);
            assert!(crates(&net, "Quay").is_empty());
            assert_eq!(
                *seen.lock().unwrap(),
                [Vec::<String>::new()],
                "taken already"
            );
        }
    }
}

#[test]
fn a_firing_that_uses_the_ports_waits_for_every_other_reader() {
    for way in WAYS {
        for first in ["Sail", "Unload"] {
            let case = format!("{way:?} {first}");
            let held = Held::new(way);
            let mut net = harbour(hold([&[], &["silk", "tea"], &[]]), 1, &[], |b, at| {
                sails(b, at, "Sail", None, (first == "Sail").then_some(&held));
                unload(b, at, None, (first == "Unload").then_some(&held)).auto_concurrency(2);
            });
            let degree = status(&net, "Unload").enabling_degree;
            assert_eq!(degree, 1, "one firing of it waits for another");
            let goes = begun(&mut net, first);
            let waiting: &[&str] = match first {
                "Sail" => &["Unload"],
                _ => &["Unload", "Sail"],
            };
            for name in waiting {
                assert!(waits(&net, name), "{case} {name}");
                let refusal = refused(&mut net, name);
                assert_eq!(
                    (&*refusal.holder.name, refusal.holder.firing),
                    (first, goes.id())
                );
                let (said, does) = match first {
                    "Sail" => (
                        "takes from and puts into a port of the subnet of \"Hold\"",
                        "reads it",
                    ),
                    _ => (
                        "reads the whole subnet of \"Hold\"",
                        "takes from and puts into a port of it",
                    ),
                };
                let words = refusal.to_string();
                assert!(
                    words.contains(&format!(
                        "transition {name:?}, which {said}, waits: firing {}",
                        goes.id()
                    )),
                    "{words}"
                );
                assert!(words.contains(does), "{words}");
            }
            end(&held, &mut net, &goes);
            assert!(firable(&net, "Unload"), "{case}");
            assert!(first == "Sail" || firable(&net, "Sail"), "{case}");
        }
    }
}

#[test]
fn a_failed_firing_leaves_the_subnet_as_it_was() {
    for way in WAYS {
        let gate = Gate::new();
        let waits = gate.clone();
        let mut net = harbour(hold([&["tea"], &["silk", "rice"], &[]]), 1, &[], |b, at| {
            let mut unload = b.transition(
                "Unload",
                (
                    ReadArc::new(at.hold).named("hold"),
                    TakeArc::new(at.quay).named("crate"),
                ),
                (at.hatch.named("hatch"),),
                move |_: &Net, _: Lent<String>| -> Result<(String,), NobodyAtHome> {
                    waits.pass();
                    Err(NobodyAtHome)
                },
            );
            Held::new(way).declared(&mut unload);
        });
        if way != Way::InFlight {
            gate.open();
        }
        let goes = begun(&mut net, "Unload");
        assert_eq!(crates(&net, "Quay"), ["rice"], "{way:?}");
        assert!(net.fire(None).unwrap().is_none(), "{way:?}");
        gate.open();
        match way {
            Way::Reserved => {
                net.launch(goes.id(), Value::None).unwrap();
            }
            Way::BetweenTries => {
                net.advance_by(MINUTE).unwrap();
            }
            Way::InFlight => {}
        }
        net.wait(std::slice::from_ref(&goes)).unwrap();
        assert!(matches!(goes.outcome(), Some(Outcome::Failed(_))));
        assert_eq!(crates(&net, "Quay"), ["silk", "rice"], "{way:?}");
        assert_eq!(crates(&net, "Hatch"), ["tea"]);
        let unloads = net.transition_named("Unload").unwrap();
        net.switch_off(unloads).unwrap();
        net.fire(None).unwrap().expect("Stow");
        assert_eq!(crates(the_hold(&net), "Crates"), ["tea"]);
    }
}

// ----- 15: a driven and an encapsulated subnet -------------------------------------------

/// `Stow` is enabled in a hold that only the program fires, so the hold is quiescent, but
/// for a firing under way there. Once the hold is autonomous it is not.
#[test]
fn a_read_arc_on_a_driven_or_encapsulated_subnet() {
    for exposed in [false, true] {
        let held = Held::new(Way::Reserved);
        let builder = || {
            if exposed {
                return still();
            }
            let mut b = NetBuilder::new();
            b.clock(petritype::Clock::simulated(
                std::time::SystemTime::UNIX_EPOCH,
            ));
            b
        };
        let mut b = builder();
        let places = support::harbour::hold_in(&mut b, [&["tea", "silk"], &[], &[]]);
        support::harbour::stow(&mut b, places, Some(&held));
        let inner = b.build().unwrap();
        let mut b = builder();
        let hold = b.subnet_place("Hold", inner);
        b.autonomous(hold, false);
        let orders = b.place::<u32>("Orders");
        b.seed(orders, 0..3);
        b.transition(
            "Sail",
            (
                ReadArc::new(hold).filter(quiescent()).named("hold"),
                TakeArc::new(orders).named("order"),
            ),
            (),
            |_: &Net, _: Lent<u32>| {},
        )
        .inline();
        let mut net = b.build().unwrap();
        assert!(firable(&net, "Sail"), "exposed {exposed}");
        assert!(landed(&net.fire(None).unwrap().expect("Sail")));
        let mut stow = None;
        in_hold(&mut net, &mut |hold| stow = Some(begun(hold, "Stow")));
        assert!(!status(&net, "Sail").enabled, "exposed {exposed}");
        in_hold(&mut net, &mut |hold| {
            hold.cancel(stow.as_ref().unwrap().id()).unwrap();
        });
        assert!(firable(&net, "Sail"), "exposed {exposed}");
        net.set_autonomous(hold.id(), true).unwrap();
        assert!(!status(&net, "Sail").enabled, "exposed {exposed}");
        net.set_autonomous(hold.id(), false).unwrap();
        assert!(firable(&net, "Sail"), "exposed {exposed}");
    }
}

// ----- 16: what is refused as the net is built -------------------------------------------

/// Every other arc on a subnet place, and a list on a read arc that names one, are
/// refused as the program compiles (`tests/ui/fail_arc_on_subnet_place.rs`), and so is a
/// function that is handed something else than the net. What is left to the build is a
/// key that a subnet does not have.
#[test]
fn every_other_arc_on_a_subnet_place_must_name_a_port() {
    let mut b = still();
    let hold = b.subnet_place("Hold", hold([&[], &[], &[]]));
    for (name, filter) in [
        ("Key", Filter::equal("colour", "red")),
        ("Sail", quiescent()),
    ] {
        let arc = ReadArc::new(hold).filter(filter).named("hold");
        b.transition(name, (arc,), (), |_: &Net| {});
    }
    let refused = b.build().unwrap_err();
    assert_eq!(refused.reasons().count(), 1, "{refused}");
    let refused = refused.to_string();
    assert!(
        refused.contains("\"Key\"") && refused.contains("\"hold\"") && refused.contains("colour"),
        "{refused}"
    );
}

// ----- 17 and 18: what the net keeps -------------------------------------------------------

/// Each with the filter of `Sail`, whether `Sail` is enabled before it, and what changes
/// the hold. `Sail` is enabled after it only where it was not before.
#[test]
fn a_kept_answer_misses_no_change_in_a_subnet_that_is_read() {
    type Change = (&'static str, fn() -> Filter, bool, fn(&mut Net));
    let changes: [Change; 9] = [
        ("a crate put at a port", quiescent, true, |net| {
            let hatch = net.port_ref::<String>(at(net, "Hold"), "Hatch").unwrap();
            net.put(hatch, "tea".to_owned());
        }),
        ("a crate taken from a port", quiescent, false, |net| {
            let quay = net.port_ref::<String>(at(net, "Hold"), "Quay").unwrap();
            let (token, _) = net.tokens(quay.id()).next().unwrap();
            net.remove(quay.id(), token).unwrap();
        }),
        ("a landing", completed, false, |net| {
            in_hold(net, &mut |hold| assert!(landed(&fire(hold, "Lift"))));
        }),
        ("a reservation", quiescent, true, |net| {
            in_hold(net, &mut |hold| {
                begun(hold, "Tie");
            });
        }),
        ("a cancel", quiescent, false, |net| {
            in_hold(net, &mut |hold| {
                hold.cancel_in_flight();
            });
        }),
        ("a switch", quiescent, false, |net| {
            in_hold(net, &mut |hold| {
                let lift = hold.transition_named("Lift").unwrap();
                hold.switch_off(lift).unwrap();
            });
        }),
        ("a parameter", quiescent, false, |net| {
            in_hold(net, &mut |hold| hold.set_param("open", false).unwrap());
        }),
        ("a change further inside", quiescent, true, |net| {
            in_hold(net, &mut |hold| {
                let boxes = at(hold, "Boxes");
                let (token, _) = hold.tokens(boxes).next().unwrap();
                hold.nested_scope(boxes, token, |nets| {
                    let hatch = nets[0].1.place_ref::<String>("Hatch").unwrap();
                    nets[0].1.put(hatch, "tea".to_owned());
                })
                .unwrap();
            });
        }),
        (
            "a reservation of a firing that puts at a port",
            completed,
            true,
            |net| {
                begun(net, "Load");
            },
        ),
    ];
    for checks in [false, true] {
        for (what, filter, before, change) in &changes {
            let busy = !before;
            let stowed: &[&str] = match *what {
                "a landing" => &["tea", "tea"],
                _ => &["tea", "tea", "tea"],
            };
            let quay: &[&str] = if busy { &["silk"] } else { &[] };
            let reserves = ["a reservation", "a cancel"].contains(what);
            let inner = hold_with([&[], quay, stowed], |b, places| {
                let boxes = b.place_nested::<Net>("Boxes");
                b.seed(boxes, [hold([&[], &[], &[]])]);
                let ropes = b.place::<u32>("Ropes");
                b.seed(ropes, 0..u32::from(reserves));
                b.param("open", true);
                moves(b, "Lift", (places.quay, places.crates), None).guard(Guard::function(
                    "is open",
                    ("open",),
                    |open: &bool| *open,
                ));
                b.transition(
                    "Tie",
                    (TakeArc::new(ropes).named("rope"),),
                    (),
                    |_: Lent<u32>| {},
                )
                .inline()
                .waits_for_launch();
                b.completion_criterion(places.hatch).at_most(0);
            });
            let mut net = harbour(inner, 1, &["tea"], |b, at| {
                sails(b, at, "Sail", Some(filter()), None);
                load(b, at, Some(&Held::new(Way::Reserved)));
                b.autonomous(at.hold, !reserves);
            });
            if *what == "a cancel" {
                in_hold(&mut net, &mut |hold| {
                    begun(hold, "Tie");
                });
            }
            net.check_kept_answers(checks);
            assert_eq!(status(&net, "Sail").enabled, *before, "{what}");
            change(&mut net);
            assert_eq!(status(&net, "Sail").enabled, !before, "{what}, {checks}");
        }
    }
}

/// `Sail` waits for `Load`, and then `Load` for `Sail`. A step, which asks for each
/// transition once before its launches, launches only one of them.
#[test]
fn a_kept_wait_ends_with_the_firing_waited_for() {
    for way in WAYS {
        for checks in [false, true] {
            for cancels in [false, true] {
                let case = format!("{way:?}, checks {checks}, cancels {cancels}");
                let (loading, sailing) = (Held::new(way), Held::new(way));
                let mut net = harbour(hold([&[], &[], &[]]), 1, &["tea"], |b, at| {
                    load(b, at, Some(&loading));
                    sails(b, at, "Sail", None, Some(&sailing));
                });
                net.check_kept_answers(checks);
                let returns = Returns::of(&mut net);
                let first = net.step().unwrap();
                assert_eq!(first.len(), 1, "{case}");
                assert!(waits(&net, "Sail"), "{case}");
                if cancels {
                    cancelled(&mut net, &loading, &returns);
                } else {
                    end(&loading, &mut net, &first[0]);
                }
                assert!(firable(&net, "Sail"), "{case}");
                let second = begun(&mut net, "Sail");
                if !cancels {
                    let lorry = net.place_ref::<String>("Lorry").unwrap();
                    net.put(lorry, "silk".to_owned());
                }
                assert!(waits(&net, "Load"), "{case}");
                if cancels {
                    cancelled(&mut net, &sailing, &returns);
                } else {
                    end(&sailing, &mut net, &second);
                }
                assert!(firable(&net, "Load"), "{case}");
            }
        }
    }
}

/// Cancels the firing that `held` keeps under way, whose function has returned after it and
/// been told of.
fn cancelled(net: &mut Net, held: &Held, returns: &Returns) {
    if held.way != Way::InFlight {
        net.cancel_in_flight();
        return;
    }
    held.arrived();
    net.cancel_in_flight();
    held.let_go();
    returns.next();
    net.catch_up().unwrap();
    assert!(net.abandoned().is_empty());
}

/// The guard and the filter of the hold are asked nothing on account of a key that no arc
/// reads.
#[test]
fn a_net_that_reads_no_subnet_works_out_no_key() {
    for reads in [None, Some(None), Some(Some("any hold"))] {
        let asked = Arc::new(AtomicU32::new(0));
        let counts = |name: &str| {
            let asks = Arc::clone(&asked);
            Filter::function(name, move |_: &String| {
                asks.fetch_add(1, Ordering::Relaxed);
                true
            })
        };
        let mut b = still();
        let places = support::harbour::hold_in(&mut b, [&["tea"], &[], &[]]);
        b.transition(
            "Stow",
            (TakeArc::new(places.hatch)
                .filter(counts("stows"))
                .named("crate"),),
            (places.crates.named("crates").passing_on("crate"),),
            |one: Lent<String>| (one.pass_on(),),
        )
        .inline();
        b.completion_criterion(places.hatch)
            .at_most(0)
            .filter(counts("counts"));
        let mut net = harbour(b.build().unwrap(), 1, &["silk"], |b, at| {
            b.autonomous(at.hold, false);
            match reads {
                None => {
                    load(b, at, None);
                }
                Some(name) => {
                    let any = name.map(|name| Filter::function(name, |_: &Net| true));
                    sails(b, at, "Sail", any, None);
                }
            }
        });
        let name = if reads.is_none() { "Load" } else { "Sail" };
        assert!(firable(&net, name) && net.waiting().is_none());
        assert!(landed(&net.fire(None).unwrap().expect(name)));
        assert!(net.fire(None).unwrap().is_none());
        assert_eq!(asked.load(Ordering::Relaxed), 0, "{reads:?}");
    }
}

// ----- 19: a guard, a binding function and a reach beside the arc ---------------------------

/// A binding function whose answer is of what it is handed.
fn deciding<F>(function: F) -> F
where
    F: for<'a> Fn(&'a Net, Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)>,
{
    function
}

/// `Tally` reads the hold and takes as many slips as it has crates. Its guard asks for the
/// hold too, and its function puts one into the van that it took.
#[test]
fn a_reach_and_a_binding_function_beside_a_read_subnet() {
    let mut b = still();
    let slips = b.place::<u32>("Slips");
    b.port(slips);
    let van = b.build().unwrap();
    let inner = hold([&[], &[], &["tea", "silk"]]);
    let hold_id = inner.id();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sees = |who: &'static str| {
        let seen = Arc::clone(&seen);
        move |hold: &Net| seen.lock().unwrap().push((who, hold.id()))
    };
    let mut net = harbour(inner, 0, &[], |b, at| {
        let slips = b.place::<u32>("Slips");
        let vans = b.place_nested::<Net>("Vans");
        b.seed(slips, [1, 2, 4]);
        b.seed(vans, [van]);
        let (binds, guards, tallies) = (sees("binding"), sees("guard"), sees("function"));
        b.transition(
            "Tally",
            (
                ReadArc::new(at.hold).named("hold"),
                ResetArc::new(slips).named("slips"),
                TakeArc::new(vans)
                    .reaching([Reach::new("Slips")])
                    .named("van"),
            ),
            (vans.named("vans").passing_on("van"),),
            move |hold: &Net, slips: Vec<Lent<u32>>, van: Lent<Net>| {
                tallies(hold);
                let into = van.place_ref::<u32>("Slips").unwrap();
                let sum = slips.iter().map(|slip| **slip).sum();
                van.net().put(into, sum).unwrap();
                (van.pass_on(),)
            },
        )
        .inline()
        .guard(Guard::function("is laden", ("hold",), move |hold: &Net| {
            guards(hold);
            !crates(hold, "Crates").is_empty()
        }))
        .binding_function(BindingFunction::function(
            "one for each crate",
            ("hold", "slips"),
            ("slips",),
            deciding(move |hold, slips| {
                binds(hold);
                let most = crates(hold, "Crates").len();
                Some((slips.iter().copied().take(most).collect(),))
            }),
        ));
    });
    assert!(landed(&fire(&mut net, "Tally")));
    let slips = |net: &Net| {
        let place = at(net, "Slips");
        let tokens = net.tokens(place).map(|(id, _)| id);
        let read = |id| *net.token::<u32>(place, id).unwrap();
        tokens.map(read).collect::<Vec<_>>()
    };
    assert_eq!(slips(&net), [4]);
    let (vans, van) = (
        at(&net, "Vans"),
        net.tokens(at(&net, "Vans")).next().unwrap().0,
    );
    assert_eq!(slips(net.nested(vans, van).unwrap()[0].1), [3]);
    let seen = seen.lock().unwrap();
    for who in ["binding", "guard", "function"] {
        assert!(seen.iter().any(|(each, _)| *each == who), "{who}");
    }
    assert!(seen.iter().all(|(_, id)| *id == hold_id), "the hold itself");
}

// ----- 20: a save, a copy and the topology --------------------------------------------------

/// The arc names the subnet place, as no port, and gives no number.
#[test]
fn the_topology_names_the_subnet_place_of_an_arc_that_reads_it_whole() {
    let net = harbour(hold([&[], &[], &[]]), 1, &[], |b, at| {
        sails(b, at, "Sail", Some(completed()), None);
    });
    let arc = net
        .arcs()
        .find_map(|arc| match arc {
            petritype::ArcInfo::Input { place, kind, .. } if place == at(&net, "Hold") => {
                Some(kind)
            }
            _ => None,
        })
        .expect("the arc");
    assert_eq!(
        (arc.does, arc.count),
        (petritype::Does::Read, petritype::Count::One)
    );
    let keys: Vec<&KeyInfo> = net.places().flat_map(|(_, place)| place.keys).collect();
    assert!(keys.is_empty(), "a subnet place lists no key: {keys:?}");
}

/// The save holds the order that the firing took where it was, and nothing of the read, as
/// for a firing at a port. The restored net holds no firing, so nothing there is held, and
/// a load of the hold waits until the firing has ended.
#[cfg(feature = "serde")]
#[test]
fn the_wire_and_a_save_beside_a_subnet_that_is_read() {
    let mut holds = petritype::Templates::new();
    holds.register("hold", |_: &petritype::Params| {
        Ok::<_, petritype::BuildError>(hold([&[], &["silk"], &["tea", "tea", "tea"]]))
    });
    let mut templates = petritype::Templates::new();
    templates.register("harbour", move |_: &petritype::Params| {
        let hold = holds.build("hold", &petritype::Params::new()).unwrap();
        let reserved = Held::new(Way::Reserved);
        Ok::<_, petritype::BuildError>(harbour(hold, 1, &["tea"], |b, at| {
            sails(b, at, "Sail", Some(completed()), Some(&reserved));
            load(b, at, None);
        }))
    });
    let mut net = templates
        .build("harbour", &petritype::Params::new())
        .unwrap();
    let marking = |net: &Net| serde_json::to_value(net).unwrap()["marking"].clone();
    let fresh = marking(&net);
    let sail = begun(&mut net, "Sail");
    assert_eq!(marking(&net), fresh);
    let mut other = templates
        .restore(serde_json::to_value(&net).unwrap())
        .unwrap();
    assert!(firable(&other, "Sail") && firable(&other, "Load"));
    assert_eq!(other.count(at(&other, "Orders")), 1);
    begun(&mut other, "Sail");
    assert!(waits(&other, "Load"));
    let place = at(&net, "Hold");
    let saved = serde_json::to_value(the_hold(&net)).unwrap();
    let loads = |net: &mut Net| net.subnet_scope(place, |hold| hold.load_saved(&saved).unwrap());
    assert!(matches!(loads(&mut net), Err(NetError::SubnetHeld { .. })));
    let whole = serde_json::to_value(&net).unwrap();
    assert!(net.load_saved(&whole).is_err(), "nor a load of the harbour");
    net.cancel(sail.id()).unwrap();
    loads(&mut net).unwrap();
    net.load_saved(&whole).unwrap();
}

/// A copy holds no firing, so nothing in it is held; and each reads its own hold.
#[test]
fn a_copy_reads_its_own_subnet() {
    let mut net = harbour(
        hold([&[], &[], &["tea", "tea", "tea"]]),
        1,
        &["tea"],
        |b, at| {
            sails(
                b,
                at,
                "Sail",
                Some(completed()),
                Some(&Held::new(Way::Reserved)),
            );
            load(b, at, Some(&Held::new(Way::Reserved)));
        },
    );
    let sail = begun(&mut net, "Sail");
    #[cfg(feature = "serde")]
    {
        let mut other = net.duplicate().unwrap();
        assert!(firable(&other, "Sail") && firable(&other, "Load"));
        begun(&mut other, "Sail");
        assert!(waits(&other, "Load"));
        let hatch = other
            .port_ref::<String>(at(&other, "Hold"), "Hatch")
            .unwrap();
        assert!(other.try_put(hatch, "tar".to_owned()).is_err());
    }
    net.cancel(sail.id()).unwrap();
    assert!(firable(&net, "Sail"));
    in_hold(&mut net, &mut |hold| {
        let crates = at(hold, "Crates");
        let (token, _) = hold.tokens(crates).next().unwrap();
        hold.remove(crates, token).unwrap();
    });
    assert!(!status(&net, "Sail").enabled);
}

// ----- beside the shared cases ---------------------------------------------------------------

/// `Sail` waits for `Stow`, in flight in the hold, which is held still for it. `Stow` lands
/// while `Load` is under way, for which `Sail` then waits. The next step ends the hold
/// where only a request could end that wait (`rules/nets-inside-nets.md` 21).
#[test]
fn the_hold_goes_on_for_a_launched_firing_at_a_port_and_not_for_one_reserved() {
    for way in [Way::InFlight, Way::Reserved] {
        let (stowing, loading) = (Held::new(Way::InFlight), Held::new(way));
        let inner = held_hold([&["tea"], &[], &[]], &stowing);
        let mut net = harbour(inner, 1, &["silk"], |b, at| {
            sails(b, at, "Sail", None, None);
            load(b, at, Some(&loading));
        });
        let mut stow = None;
        in_hold(&mut net, &mut |hold| stow = Some(begun(hold, "Stow")));
        let load = begun(&mut net, "Load");
        assert!(net.step().unwrap().is_empty());
        end_in_hold(&stowing, &mut net, &stow.unwrap());
        assert!(net.step().unwrap().is_empty());
        end(&loading, &mut net, &load);
        let mut held = None;
        in_hold(&mut net, &mut |hold| {
            let transition = hold.transition_named("Stow").unwrap();
            held = Some(matches!(hold.fire(transition), Err(NetError::NetHeld(_))));
        });
        assert_eq!(held, Some(way == Way::InFlight), "{way:?}");
    }
}

#[test]
fn a_batch_transition_that_reads_a_subnet_waits_as_any_other() {
    for way in WAYS {
        let held = Held::new(way);
        let taken = Arc::new(Mutex::new(Vec::new()));
        let takes = Arc::clone(&taken);
        let mut net = harbour(hold([&[], &[], &[]]), 3, &["tea"], |b, at| {
            load(b, at, Some(&held));
            b.transition(
                "Sail",
                (
                    ReadArc::new(at.hold).named("hold"),
                    TakeArc::new(at.orders).list_of(1).named("orders"),
                ),
                (),
                move |_: &Net, orders: Vec<Lent<u32>>| {
                    let mut taken = takes.lock().unwrap();
                    taken.extend(orders.iter().map(|order| **order));
                },
            )
            .inline()
            .batch()
            .batch_at_most(2);
        });
        let load = begun(&mut net, "Load");
        assert!(waits(&net, "Sail"), "{way:?}");
        end(&held, &mut net, &load);
        assert!(landed(&fire(&mut net, "Sail")));
        assert_eq!(*taken.lock().unwrap(), [0, 1], "{way:?}");
    }
}

/// `Look`, which only reads at the quay, began before `Sail`. A deadline in the hold would
/// not wait for it.
#[test]
fn a_deadline_in_the_hold_waits_for_the_firing_that_reads_it_whole() {
    let (looking, held) = (Held::new(Way::InFlight), Held::new(Way::InFlight));
    let inner = hold_with([&[], &["silk"], &[]], |b, _| {
        let tears = b.place::<u32>("Tears");
        b.seed(tears, [1]);
        b.transition(
            "Mend",
            (TakeArc::new(tears).named("tear"),),
            (),
            |_: Lent<u32>| Err::<(), _>(NobodyAtHome),
        )
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(5 * MINUTE))
        .net_time_deadline(Timing::after(HALF));
    });
    let mut net = harbour(inner, 1, &[], |b, at| {
        sails(b, at, "Sail", None, Some(&held));
        let kept = looking.clone();
        b.transition(
            "Look",
            (ReadArc::new(at.quay).named("crate"),),
            (),
            move |_: &String| kept.pass(),
        );
    });
    let mut mend = None;
    in_hold(&mut net, &mut |hold| mend = Some(begun(hold, "Mend")));
    let mend = mend.unwrap();
    let look = begun(&mut net, "Look");
    let sail = begun(&mut net, "Sail");
    net.advance_by(HALF).unwrap();
    let Some(Waiting::Clock(waiting)) = net.waiting() else {
        panic!("{:?}", net.waiting())
    };
    assert!(matches!(waiting.what, DueKind::Deadline(_)), "{waiting:?}");
    assert_eq!(waiting.holder.unwrap().name, "Sail");
    end(&held, &mut net, &sail);
    net.catch_up_deep().unwrap();
    let Some(Outcome::Failed(failed)) = mend.outcome() else {
        panic!("Look goes on and holds no deadline up: {mend:?}")
    };
    assert_eq!(failed.kind, FailureKind::DeadlinePassed);
    end(&looking, &mut net, &look);
}

/// As in a net that a token carries, which a firing reads (`rules/firing.md` 23).
#[test]
fn a_cancel_of_everything_ends_the_firings_of_a_subnet_that_is_read_once_it_is_let_go() {
    let tied = || {
        let mut b = still();
        let ropes = b.place::<u32>("Ropes");
        b.seed(ropes, [1]);
        b.transition(
            "Tie",
            (TakeArc::new(ropes).named("rope"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .waits_for_launch();
        b.build().unwrap()
    };
    let mut told = Vec::new();
    for whole in [true, false] {
        let mut b = still();
        let place = if whole {
            let hold = b.subnet_place("Hold", tied());
            let arc = ReadArc::new(hold).named("hold");
            b.transition("Sail", (arc,), (), |_: &Net| {})
                .inline()
                .waits_for_launch();
            hold.id()
        } else {
            let ships = b.place_nested::<Net>("Ships");
            b.seed(ships, [tied()]);
            let arc = ReadArc::new(ships).named("hold");
            b.transition("Sail", (arc,), (), |_: &Net| {})
                .inline()
                .waits_for_launch();
            ships.id()
        };
        let mut net = b.build().unwrap();
        let within = |net: &mut Net, f: &mut dyn FnMut(&mut Net)| {
            if whole {
                return net.subnet_scope(place, |hold| f(hold)).unwrap();
            }
            let (token, _) = net.tokens(place).next().unwrap();
            net.nested_scope(place, token, |nets| f(nets[0].1)).unwrap();
        };
        within(&mut net, &mut |hold| {
            begun(hold, "Tie");
        });
        begun(&mut net, "Sail");
        let ended = net.cancel_in_flight();
        net.catch_up_deep().unwrap();
        told.push(
            ended
                .iter()
                .map(|firing| firing.outcome().is_some())
                .collect::<Vec<_>>(),
        );
        within(&mut net, &mut |hold| {
            assert!(hold.firings_reserved().is_empty(), "whole {whole}");
            assert_eq!(hold.count(at(hold, "Ropes")), 1);
        });
    }
    assert_eq!(told[0], told[1]);
}

/// The transition is then not enabled, and holds nothing still.
#[test]
fn a_filter_for_nothing_in_flight_inside_waits_for_the_work_in_the_subnet() {
    let held = Held::new(Way::InFlight);
    let mut net = harbour(held_hold([&["tea"], &[], &[]], &held), 1, &[], |b, at| {
        sails(
            b,
            at,
            "Sail",
            Some(Filter::nothing_in_flight_inside()),
            None,
        );
    });
    let mut stow = None;
    in_hold(&mut net, &mut |hold| stow = Some(begun(hold, "Stow")));
    let stow = stow.unwrap();
    let told = status(&net, "Sail");
    assert!(!told.enabled);
    let work = told.waiting_for_work_inside.expect("the work inside");
    assert_eq!(work.token.id, None);
    assert_eq!(work.holder.firing, stow.id());
    let hold = at(&net, "Hold");
    assert_eq!(
        work.holder.path,
        Some(vec![PathStep::Subnet { place: hold }])
    );
    let refused = try_fire(&mut net, "Sail").to_string();
    assert!(
        refused.contains(
            "it waits for work in the subnet of \"Hold\" to end: a firing of transition \"Stow\" \
             is in flight in net "
        ),
        "{refused}"
    );
    end_in_hold(&held, &mut net, &stow);
    assert!(firable(&net, "Sail"));
}

/// `Sail` is due a minute after the hold has come to rest, which it does at its last
/// crate.
#[test]
fn a_timed_transition_is_noted_as_the_subnet_that_it_reads_changes() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let mut b = still();
        let places = support::harbour::hold_in(&mut b, [&["tea"], &[], &[]]);
        support::harbour::stow(&mut b, places, None).timing(Timing::after(HALF));
        let mut net = harbour(b.build().unwrap(), 1, &[], |b, at| {
            sails(b, at, "Sail", Some(quiescent()), None).timing(Timing::after(MINUTE));
        });
        let nine = net.now();
        let clock = |net: &Net| match net.waiting() {
            Some(Waiting::Clock(waiting)) => (waiting.name, waiting.at),
            other => panic!("{other:?}"),
        };
        assert_eq!(clock(&net), ("Stow".to_owned(), nine + HALF));
        let until = |at| Limits {
            until: Some(at),
            ..Limits::default()
        };
        run(&mut net, mode, until(nine + MINUTE));
        assert_eq!(clock(&net), ("Sail".to_owned(), nine + HALF + MINUTE));
        run(&mut net, mode, until(nine + 2 * MINUTE));
        assert_eq!(net.count(at(&net, "Orders")), 0);
    }
}
