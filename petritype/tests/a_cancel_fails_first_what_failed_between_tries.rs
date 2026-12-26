//! A cancel of all a net has under way first fails what is out of time and
//! each firing whose wait between tries has failed at a changed parameter,
//! then cancels the rest, and hands back each firing it ended or whose
//! cancel it asked, once, each net's in the order launched (`rules/firing.md`
//! 23, `rules/time.md` 23). Any other call that lands fails such a wait's
//! firing too, its transition switched on or off. In a net a firing holds
//! with a token nothing fails until that firing lets go
//! (`rules/nets-inside-nets.md` 20). No test sleeps or polls: the clocks
//! stand still, and a function on a thread waits at a gate.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

use petritype::control::Value;
use petritype::drivers::{self, Limits, Mode};
use petritype::{
    Clock, FailureKind, Firing, Lent, ManualTime, Net, NetBuilder, NetError, ReadArc, Stepping,
    TakeArc, Timing, TransitionId,
};

use crate::support;
use support::gate::{Gate, Returns};
use support::held::{HOLDS, Holds, How, What, Yard};

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// 2026-12-12T09:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + secs(1_797_066_000)
}

/// `Hold`, inline, which waits for its launch; and `Charge`, inline, which
/// always declines, of three tries with the parameter `pause`, in seconds,
/// between them, one below 0 a failure, and a net-time deadline 5 seconds
/// on where `deadline`; a failure switches it off where `switches_off`.
fn till(b: &mut NetBuilder, deadline: bool, switches_off: bool) {
    b.exposed();
    let boards = b.place::<u32>("Boards");
    b.seed(boards, [1]);
    let orders = b.place::<u32>("Orders");
    b.seed(orders, [7]);
    b.param("pause", 60_i64);
    b.transition(
        "Hold",
        (TakeArc::new(boards).named("x"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline()
    .waits_for_launch();
    let mut charge = b.transition(
        "Charge",
        (TakeArc::new(orders).named("x"),),
        (),
        |_: Lent<u32>| Err::<(), _>(std::io::Error::other("declined")),
    );
    charge
        .inline()
        .tries(3)
        .wait_between_tries(Timing::wait_function(
            "pausing",
            ("pause",),
            |start: SystemTime, _: u32, pause: &i64| {
                let pause = u64::try_from(*pause).expect("no wait below nothing");
                start.checked_add(secs(pause))
            },
        ))
        .switched_off_when_failed(switches_off);
    if deadline {
        charge.net_time_deadline(Timing::after(secs(5)));
    }
}

/// A [`till`] on a clock at nine.
fn shop(deadline: bool, switches_off: bool) -> Net {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    till(&mut b, deadline, switches_off);
    b.build().unwrap()
}

fn named(net: &Net, name: &str) -> TransitionId {
    net.transition_named(name).unwrap()
}

fn fire(net: &mut Net, name: &str) -> Firing {
    let transition = named(net, name);
    net.fire(transition).unwrap().expect("named")
}

/// `Charge`, between its tries, whose wait has failed as `pause` was set,
/// nothing called since; its transition switched off before that unless
/// `on`.
fn wait_failed(net: &mut Net, on: bool) -> Firing {
    let charging = fire(net, "Charge");
    assert!(charging.is_between_tries());
    if !on {
        let charge = named(net, "Charge");
        net.switch_off(charge).unwrap();
    }
    net.set_param("pause", -1_i64).unwrap();
    assert!(charging.is_between_tries(), "a setting fails nothing");
    charging
}

/// How `firing` failed, `None` where it landed.
fn kind(firing: &Firing) -> Option<FailureKind> {
    let outcome = firing.outcome().expect("ended");
    outcome.failure().map(|failed| failed.kind)
}

fn kinds(firings: &[Firing]) -> Vec<(u64, Option<FailureKind>)> {
    firings
        .iter()
        .map(|firing| (firing.id().get(), kind(firing)))
        .collect()
}

const CANCELLED: Option<FailureKind> = Some(FailureKind::Cancelled);
const BY_THE_WAIT: Option<FailureKind> = Some(FailureKind::NetFunction);
const BY_THE_DEADLINE: Option<FailureKind> = Some(FailureKind::DeadlinePassed);

/// `Hold` was reserved first, and comes after it.
#[test]
fn a_firing_between_tries_past_its_deadline_fails_by_it_and_comes_first() {
    for passed in [false, true] {
        let mut net = shop(true, false);
        fire(&mut net, "Hold");
        fire(&mut net, "Charge");
        net.advance_by(secs(if passed { 5 } else { 4 })).unwrap();
        let ended = kinds(&net.cancel_in_flight());
        if passed {
            assert_eq!(ended, [(2, BY_THE_DEADLINE), (1, CANCELLED)]);
        } else {
            assert_eq!(ended, [(1, CANCELLED), (2, CANCELLED)]);
        }
    }
}

#[test]
fn a_firing_whose_wait_failed_fails_by_it_in_a_cancel_and_comes_first() {
    for on in [true, false] {
        let mut net = shop(false, false);
        fire(&mut net, "Hold");
        let charging = wait_failed(&mut net, on);
        let ended = kinds(&net.cancel_in_flight());
        assert_eq!(ended, [(2, BY_THE_WAIT), (1, CANCELLED)], "on {on}");
        let failed = charging.outcome().unwrap().failure().unwrap();
        assert!(failed.error.is::<petritype::WaitFailed>(), "{failed}");
        let words = failed.error_text();
        assert!(words.contains("no wait below nothing"), "{words}");
    }
}

/// Whatever call that lands comes next, its transition switched on or off.
#[test]
fn a_firing_whose_wait_failed_fails_by_it_in_any_call_that_lands() {
    for on in [true, false] {
        for call in [
            "catch_up",
            "catch_up_deep",
            "fire",
            "step",
            "launch",
            "wait",
            "cancel",
            "a sequential run",
            "a concurrent run",
        ] {
            let case = format!("{call}, on {on}");
            let mut net = shop(false, true);
            fire(&mut net, "Hold");
            let charging = wait_failed(&mut net, on);
            let hold = named(&net, "Hold");
            match call {
                "catch_up" => {
                    let ended = net.catch_up().unwrap();
                    assert_eq!(ended, std::slice::from_ref(&charging), "{case}");
                }
                "catch_up_deep" => {
                    let ended = net.catch_up_deep().unwrap();
                    assert_eq!(ended, std::slice::from_ref(&charging), "{case}");
                }
                "fire" => drop(net.fire(None).unwrap()),
                "step" => drop(net.step().unwrap()),
                "launch" => drop(net.launch(hold, Value::None).unwrap()),
                "wait" => drop(net.wait(std::slice::from_ref(&charging)).unwrap()),
                "cancel" => {
                    let refused = net.cancel(charging.id());
                    assert!(matches!(refused, Err(NetError::NotReserved(_))), "{case}");
                }
                _ => {
                    let mode = match call {
                        "a sequential run" => Mode::Sequential,
                        _ => Mode::Concurrent,
                    };
                    drivers::run(&mut net, mode, Limits::default()).unwrap();
                }
            }
            assert_eq!(kind(&charging), BY_THE_WAIT, "{case}");
            let charge = named(&net, "Charge");
            assert!(!net.is_switched_on(charge), "{case}: a failure, no cancel");
        }
    }
}

/// It fails no firing whose wait was set right again meanwhile, and the
/// deadline goes first where it has passed too.
#[test]
fn a_wait_set_right_again_has_not_failed_and_a_deadline_goes_before_it() {
    let mut net = shop(false, false);
    wait_failed(&mut net, true);
    net.set_param("pause", 60_i64).unwrap();
    assert_eq!(kinds(&net.cancel_in_flight()), [(1, CANCELLED)]);

    let mut net = shop(true, false);
    fire(&mut net, "Charge");
    net.advance_by(secs(5)).unwrap();
    net.set_param("pause", -1_i64).unwrap();
    assert_eq!(kinds(&net.cancel_in_flight()), [(1, BY_THE_DEADLINE)]);
}

/// `Move`, reserved, takes the token that carries the till, to pass it on,
/// or reads it.
/// There `Grind`, then `Charge`, is between its tries, `Charge` past its
/// deadline: it fails by it once the cancel has ended `Move`, and is handed
/// back among the till's own in the order launched, after `Grind`, which the
/// cancel ended. No wait has failed in a net held so: a setting there is
/// refused, and the call that reserves `Move` lands in the till first.
#[test]
fn what_failed_in_a_net_the_cancel_let_go_of_comes_in_the_order_launched() {
    for reads in [false, true] {
        let mut inner = NetBuilder::new();
        till(&mut inner, true, false);
        let corn = inner.place::<u32>("Corn");
        inner.seed(corn, [1]);
        let take = (TakeArc::new(corn).named("x"),);
        inner
            .transition("Grind", take, (), |_: Lent<u32>| {
                Err::<(), _>(std::io::Error::other("jammed"))
            })
            .inline()
            .tries(2)
            .wait_between_tries(Timing::after(secs(60)));
        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(Clock::simulated(nine()));
        let bay = b.place_nested::<Net>("Bay");
        b.stepping(bay, Stepping::Passive);
        b.seed(bay, [inner.build().unwrap()]);
        if reads {
            b.transition("Move", (ReadArc::new(bay).named("till"),), (), |_: &Net| {})
                .waits_for_launch();
        } else {
            let moved = b.place_nested::<Net>("Moved");
            let take = (TakeArc::new(bay).named("till"),);
            let puts = (moved.named("moved").passing_on("till"),);
            b.transition("Move", take, puts, |till: Lent<Net>| (till.pass_on(),))
                .waits_for_launch();
        }
        let mut net = b.build().unwrap();
        let (token, _) = net.tokens(bay.id()).next().unwrap();
        let charging = net
            .nested_scope(bay.id(), token, |nets| {
                fire(nets[0].1, "Grind");
                fire(nets[0].1, "Charge")
            })
            .unwrap();
        fire(&mut net, "Move");
        net.advance_by(secs(5)).unwrap();
        net.catch_up().unwrap();
        assert!(charging.is_between_tries(), "reads {reads}: held");

        let told: Vec<_> = net
            .cancel_in_flight()
            .iter()
            .map(|firing| (firing.path().len(), firing.id().get(), kind(firing)))
            .collect();
        assert_eq!(
            told,
            [
                (0, 1, CANCELLED),
                (1, 1, CANCELLED),
                (1, 2, BY_THE_DEADLINE)
            ],
            "reads {reads}"
        );
    }
}

/// `Look`, inline, which fails its first try and waits a minute for its
/// second, reads the token that carries the till between them. The catch-up
/// whose due try ends it, landing or failing, fails `Charge` there in the
/// same call, by its deadline, its transition switched on or off. A wait that
/// failed is met no such way: the fire that launches `Look` fails it first,
/// and a held net takes no setting.
#[test]
fn a_firing_that_failed_between_tries_fails_in_the_call_whose_due_try_lets_its_net_go() {
    for (lands, on) in [(true, true), (true, false), (false, true), (false, false)] {
        for by_the_wait in [false, true] {
            let case = format!("lands {lands}, on {on}, by the wait {by_the_wait}");
            let mut inner = NetBuilder::new();
            till(&mut inner, !by_the_wait, false);
            let mut b = NetBuilder::new();
            b.exposed();
            let hand = ManualTime::new(nine());
            b.clock(Clock::real().source(hand.clone()));
            let bay = b.place_nested::<Net>("Bay");
            b.stepping(bay, Stepping::Passive);
            b.seed(bay, [inner.build().unwrap()]);
            let looks = AtomicU32::new(0);
            let read = (ReadArc::new(bay).named("till"),);
            b.transition("Look", read, (), move |_: &Net| {
                match looks.fetch_add(1, Ordering::SeqCst) > 0 && lands {
                    true => Ok(()),
                    false => Err(std::io::Error::other("not yet")),
                }
            })
            .inline()
            .tries(2)
            .wait_between_tries(Timing::after(secs(60)));
            let mut net = b.build().unwrap();
            let (token, _) = net.tokens(bay.id()).next().unwrap();
            let charging = net
                .nested_scope(bay.id(), token, |nets| {
                    if by_the_wait {
                        return wait_failed(nets[0].1, on);
                    }
                    let charging = fire(nets[0].1, "Charge");
                    let charge = named(nets[0].1, "Charge");
                    nets[0].1.set_switched_on(charge, on).unwrap();
                    charging
                })
                .unwrap();
            let looking = fire(&mut net, "Look");
            assert!(looking.is_between_tries(), "{case}");
            if by_the_wait {
                assert_eq!(kind(&charging), BY_THE_WAIT, "{case}: failed first");
            }
            let refused = net
                .nested_scope(bay.id(), token, |nets| nets[0].1.set_param("pause", -1_i64))
                .expect_err(&case);
            assert!(matches!(refused, NetError::BeingRead { .. }), "{case}");
            hand.move_on(secs(5));
            net.catch_up().unwrap();
            assert_eq!(charging.is_between_tries(), !by_the_wait, "{case}: held");
            hand.move_on(secs(55));
            net.catch_up().unwrap();
            assert_eq!(kind(&looking).is_none(), lands, "{case}");
            let expected = if by_the_wait {
                BY_THE_WAIT
            } else {
                BY_THE_DEADLINE
            };
            assert_eq!(kind(&charging), expected, "{case}: in that call");
        }
    }
}

/// `Paint`, on a thread, which waits at `gate`, and `Sand`, reserved, in the
/// net run, and the same in the subnet `Lot`.
fn yard(gate: &Gate) -> Net {
    let make = |b: &mut NetBuilder| {
        b.exposed();
        for name in ["Paint", "Sand", "Sweep"] {
            let from = b.place::<u32>(format!("In {name}"));
            b.seed(from, [1]);
            let held = gate.clone();
            let mut built = b.transition(
                name,
                (TakeArc::new(from).named("x"),),
                (),
                move |_: Lent<u32>| {
                    if name == "Paint" {
                        held.pass();
                    }
                },
            );
            match name {
                "Paint" => {}
                "Sand" => drop(built.waits_for_launch()),
                _ => drop(built.inline()),
            }
        }
    };
    let mut lot = NetBuilder::new();
    make(&mut lot);
    let mut b = NetBuilder::new();
    make(&mut b);
    b.subnet_place("Lot", lot.build().unwrap());
    b.build().unwrap()
}

/// `act` on the subnet of the place `name`.
fn at<R>(net: &mut Net, name: &str, act: impl FnOnce(&mut Net) -> R) -> R {
    let place = net.place_named(name).unwrap();
    net.subnet_scope(place, act).unwrap()
}

/// A cancel borrows the net until it answers, so no other call comes between
/// a firing's cancel being asked and its end: it hands back all it asked,
/// each net's in the order launched, and whatever call comes next, on the
/// net or the net inside, ends none of them and hands none back.
#[test]
fn a_cancel_hands_back_all_it_asked_and_no_call_after_it_any() {
    for next in [
        "cancel_in_flight",
        "catch_up",
        "catch_up_deep",
        "a cancel of the net inside",
        "a catch-up of the net inside",
        "fire",
        "step",
        "wait",
        "a sequential run",
        "a concurrent run",
        "a run of the net inside",
    ] {
        let gate = Gate::new();
        let mut net = yard(&gate);
        let returns = Returns::of(&mut net);
        let mut asked = vec![fire(&mut net, "Paint"), fire(&mut net, "Sand")];
        asked.extend(at(&mut net, "Lot", |lot| {
            [fire(lot, "Paint"), fire(lot, "Sand")]
        }));
        gate.arrivals(2);

        let ended = net.cancel_in_flight();
        assert_eq!(ended, asked, "{next}");
        assert_eq!(kinds(&ended), [1, 2, 1, 2].map(|id| (id, CANCELLED)));
        gate.open();
        returns.take(2);
        // So that nothing fires them again.
        let stop = |net: &mut Net| {
            for name in ["Paint", "Sand"] {
                let transition = named(net, name);
                net.switch_off(transition).unwrap();
            }
        };
        stop(&mut net);
        at(&mut net, "Lot", stop);
        let runs = |net: &mut Net, mode| {
            drivers::run(net, mode, Limits::default()).unwrap();
            Vec::new()
        };
        let handed: Vec<Firing> = match next {
            "cancel_in_flight" => net.cancel_in_flight(),
            "catch_up" => net.catch_up().unwrap(),
            "catch_up_deep" => net.catch_up_deep().unwrap(),
            "a cancel of the net inside" => at(&mut net, "Lot", Net::cancel_in_flight),
            "a catch-up of the net inside" => at(&mut net, "Lot", |lot| lot.catch_up().unwrap()),
            "fire" => net.fire(None).unwrap().into_iter().collect(),
            "step" => net.step().unwrap(),
            "wait" => {
                net.wait(&asked).unwrap();
                Vec::new()
            }
            "a sequential run" => runs(&mut net, Mode::Sequential),
            "a concurrent run" => runs(&mut net, Mode::Concurrent),
            _ => at(&mut net, "Lot", |lot| runs(lot, Mode::Concurrent)),
        };
        assert!(
            handed.iter().all(|firing| !asked.contains(firing)),
            "{next}: {handed:?}"
        );
        assert_eq!(kinds(&asked), [1, 2, 1, 2].map(|id| (id, CANCELLED)));
        let counts = net.counts();
        assert_eq!(counts.failed, 2, "{next}: each failed once");
    }
}

// ----- a cancel of a net inside ----------------------------------------------

/// A net a scope lends reaches no net around it (`rules/in-rust.md` 19): its
/// cancel lands and fails first in it and in the nets inside it, and cancels
/// there; what has returned around it lands at the next call there. So too
/// with nothing under way in it.
#[test]
fn a_cancel_of_a_net_a_scope_lends_lands_and_cancels_in_it_and_inside() {
    for busy in [true, false] {
        let gate = Gate::new();
        let mut b = NetBuilder::new();
        b.exposed();
        b.subnet_place("Mid", yard(&gate));
        let jobs = b.place::<u32>("Jobs");
        b.seed(jobs, [1]);
        let take = (TakeArc::new(jobs).named("x"),);
        b.transition("Mix", take, (), |_: Lent<u32>| {});
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);
        let mixing = fire(&mut net, "Mix");
        returns.next();
        let mut expected = Vec::new();
        if busy {
            at(&mut net, "Mid", |mid| {
                fire(mid, "Sand");
                at(mid, "Lot", |lot| {
                    let painting = fire(lot, "Paint");
                    gate.arrivals(1);
                    gate.open();
                    expected.push((1, painting.id().get(), None));
                });
            });
            returns.next();
            expected.push((0, 1, CANCELLED));
        }
        // `Paint` has returned in `Lot`, inside, and `Mix` around.
        let ended = at(&mut net, "Mid", Net::cancel_in_flight);
        let told: Vec<_> = ended
            .iter()
            .map(|firing| (firing.path().len(), firing.id().get(), kind(firing)))
            .collect();
        assert_eq!(told, expected, "busy {busy}");
        assert!(mixing.outcome().is_none(), "busy {busy}: not reached");
        let ended = net.catch_up().unwrap();
        assert_eq!(ended, std::slice::from_ref(&mixing), "busy {busy}");
        assert_eq!(kind(&mixing), None);
    }
}

/// A net a firing holds, by its token or at its port, is lent by no scope,
/// so a cancel there is refused, whether or not anything is under way in it.
#[test]
fn a_cancel_of_a_net_a_firing_holds_is_refused() {
    for holds in HOLDS {
        for what in [What::Deadline, What::Timed] {
            let case = format!("{holds:?}, {what:?}");
            let mut yard = Yard::new(holds, what);
            let token = |net: &Net| net.tokens(net.place_named("Bay")?).next().map(|it| it.0);
            let found = token(&yard.net);
            yard.hold(How::Reserved);
            let net = &mut yard.net;
            let refused = match net.place_named("Desk") {
                Some(desk) => net.subnet_scope(desk, Net::cancel_in_flight),
                None => {
                    let bay = net.place_named("Bay").unwrap();
                    net.nested_scope(bay, found.unwrap(), |nets| nets[0].1.cancel_in_flight())
                }
            }
            .expect_err(&case);
            let as_it_is_held = match holds {
                Holds::Takes => matches!(refused, NetError::NoSuchToken { .. }),
                Holds::Reads => matches!(refused, NetError::BeingRead { .. }),
                _ => matches!(refused, NetError::SubnetHeld { .. }),
            };
            assert!(as_it_is_held, "{case}: {refused}");
            let begun = yard.firing.as_ref();
            assert!(begun.is_none_or(Firing::is_between_tries), "{case}");
        }
    }
}
