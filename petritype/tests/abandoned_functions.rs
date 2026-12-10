//! A body that runs past its real-time limit cannot be stopped: it is
//! abandoned, runs on, and its writes are refused (since 2026-12-06). Until
//! it returns, the net it ran in, every net around it and every net inside
//! them launch nothing; reads and puts work. A reset, which builds a new
//! net, does not lift that. Its return is logged as `FunctionReturned` at
//! the net's next call that changes it.
//!
//! A body that runs past its limit here waits at a gate until the test
//! opens it, so that it runs on for as long as the test needs.

use std::sync::mpsc;
use std::time::Duration;

use petritype::control::{Control, Value};
use petritype::drivers::{self, DriverError, Limits, Mode};
use petritype::{
    Abandoned, Event, FunctionStillRunning, Launch, Lent, Net, NetBuilder, NetError, PassOn,
    PathStep, PlaceRef, PressError, TakeArc, TransitionId,
};

mod support;
use support::Waiting;
use support::gate::{Gate, PATIENCE, Returns};

const SHORT: Duration = Duration::from_millis(30);

struct Shop {
    net: Net,
    slow: TransitionId,
    other: TransitionId,
    slow_in: PlaceRef<u32>,
    other_in: PlaceRef<u32>,
}

/// `Slow`, which runs past its limit, held at the gate handed back with the
/// shop until the test opens it, and `Other`, which is quick, each with a
/// token, and a control `other` that fires `Other`.
fn shop() -> (Shop, Gate) {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let slow_in = b.place::<u32>("SlowIn");
    let other_in = b.place::<u32>("OtherIn");
    let out = b.place::<u32>("Out");
    b.port(other_in);
    b.seed(slow_in, [1]);
    b.seed(other_in, [2]);
    let slow = b
        .transition(
            "Slow",
            (TakeArc::new(slow_in).named("in"),),
            (out.named("out"),),
            move |n: Lent<u32>| {
                held.pass();
                (n.pass_on(),)
            },
        )
        .real_time_limit(SHORT)
        .id();
    let other = b
        .transition(
            "Other",
            (TakeArc::new(other_in).named("in"),),
            (out.named("out"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    b.control(Control::fire("other", "Other", other));
    let shop = Shop {
        net: b.build().unwrap(),
        slow,
        other,
        slow_in,
        other_in,
    };
    (shop, gate)
}

/// Waits for the abandoned function to return, heard through `returns`,
/// and has the net notice it.
fn until_returned(net: &mut Net, returns: &Returns) {
    returns.next();
    net.catch_up();
    assert!(net.abandoned().is_empty(), "the function has returned");
}

/// Whether `refused` names a firing of `transition`, `Slow`.
fn names(refused: &FunctionStillRunning, transition: TransitionId) -> bool {
    refused.transition == transition && refused.name == "Slow"
}

#[test]
fn while_an_abandoned_function_runs_the_net_launches_nothing() {
    let (mut s, gate) = shop();
    s.net.record_events(true);
    let returns = Returns::of(&mut s.net);
    assert!(s.net.fire_and_wait(s.slow).is_err(), "out of time");
    let firing = s.net.abandoned()[0].firing;
    let listed: Vec<(_, _)> = s
        .net
        .abandoned()
        .iter()
        .map(
            |Abandoned {
                 firing, transition, ..
             }| (*firing, *transition),
        )
        .collect();
    assert_eq!(listed, [(firing, s.slow)]);
    assert!(names(&s.net.function_still_running().unwrap(), s.slow));

    let refused = |error: NetError| match error {
        NetError::FunctionStillRunning(refused) => names(&refused, s.slow),
        _ => false,
    };
    assert!(refused(s.net.fire(s.other).unwrap_err()));
    assert!(refused(s.net.fire_with(s.other, Launch::WAIT).unwrap_err()));
    assert!(refused(s.net.fire(None).unwrap_err()));
    assert!(refused(s.net.step().unwrap_err()));
    assert!(matches!(
        s.net.press("other", Value::None),
        Err(PressError::Fire(NetError::FunctionStillRunning(_)))
    ));
    for mode in [Mode::Sequential, Mode::Concurrent] {
        assert!(matches!(
            drivers::run(&mut s.net, mode, Limits::default()),
            Err(DriverError::FunctionStillRunning { .. })
        ));
    }
    assert_eq!(s.net.counts().launched, 1, "nothing more launched");

    // Reads and puts work.
    assert_eq!(s.net.count(s.slow_in.id()), 1, "Slow's token is back");
    s.net.put(s.other_in, 3);
    assert_eq!(s.net.count(s.other_in.id()), 2);

    s.net.drain_events().for_each(drop);
    gate.open();
    until_returned(&mut s.net, &returns);
    let returned: Vec<Event> = s
        .net
        .drain_events()
        .filter(|event| matches!(event, Event::FunctionReturned { .. }))
        .collect();
    assert_eq!(
        returned,
        [Event::FunctionReturned {
            firing,
            transition: s.slow,
            net: s.net.id(),
        }]
    );
    assert!(s.net.function_still_running().is_none());
    s.net.fire_and_wait(s.other).expect("launches again");
}

/// A token put back after a time-out is in use until the abandoned function
/// that was handed it returns: `Slow` is enabled at degree 0, waiting for a
/// free token, and has degree 1 once the function has returned.
#[test]
fn a_token_put_back_after_a_time_out_is_not_free_until_its_function_returns() {
    let (mut s, gate) = shop();
    let returns = Returns::of(&mut s.net);
    assert!(s.net.fire_and_wait(s.slow).is_err(), "out of time");
    assert_eq!(s.net.count(s.slow_in.id()), 1, "its token is back");
    assert!(s.net.is_enabled(s.slow));
    assert_eq!(s.net.enabling_degree(s.slow), 0);
    assert!(s.net.is_waiting_for_free_token(s.slow));

    gate.open();
    until_returned(&mut s.net, &returns);
    assert_eq!(s.net.enabling_degree(s.slow), 1);
    assert!(!s.net.is_waiting_for_free_token(s.slow));
}

/// The refusal covers the whole tree: a function abandoned in a net inside
/// the net keeps the net around it from launching, and one abandoned in
/// the net keeps a net inside it, lent by a scope, from launching.
#[test]
fn the_refusal_covers_the_net_and_every_net_inside_it() {
    let (inner, inner_gate) = shop();
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(desk, [inner.net]);
    b.seed(inbox, [1]);
    let outer = b
        .transition(
            "Outer",
            (TakeArc::new(inbox).named("in"),),
            (out.named("out"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);

    // Inner first: the inner `Slow` fires, and runs out of time.
    let firing = net.fire(None).unwrap().expect("the inner Slow");
    let failed = firing
        .outcome()
        .and_then(petritype::Outcome::failure)
        .expect("ended within the call, out of time");
    assert_eq!(failed.transition, inner.slow);
    let (token, _) = net.tokens(desk.id()).next().unwrap();
    assert!(net.abandoned().is_empty(), "the outer net's own are none");
    let refused = net.fire(outer).unwrap_err();
    let NetError::FunctionStillRunning(refused) = refused else {
        panic!("{refused}");
    };
    assert!(names(&refused, inner.slow) && !refused.around);
    assert_eq!(
        refused.path,
        [PathStep::Token {
            place: desk.id(),
            token,
            net: String::new()
        }]
    );
    inner_gate.open();
    net.nested_scope(desk.id(), token, |nets| {
        until_returned(nets[0].1, &returns);
    })
    .unwrap();
    net.fire_and_wait(outer).expect("launches again");

    // The other way: the outer net's own abandoned function keeps a net
    // inside it, lent by a scope, from launching.
    let (s, _) = shop();
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    let slow_in = b.place::<u32>("SlowIn");
    b.seed(desk, [s.net]);
    b.seed(slow_in, [1]);
    let slow = b
        .transition(
            "Slow",
            (TakeArc::new(slow_in).named("in"),),
            (slow_in.named("back"),),
            move |n: Lent<u32>| {
                held.pass();
                (n.pass_on(),)
            },
        )
        .real_time_limit(SHORT)
        .id();
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    assert!(net.fire_and_wait(slow).is_err());
    let (token, _) = net.tokens(desk.id()).next().unwrap();
    let inside = net
        .nested_scope(desk.id(), token, |nets| nets[0].1.fire_and_wait(s.other))
        .unwrap()
        .unwrap_err();
    assert!(matches!(inside, NetError::FunctionStillRunning(ref refused) if refused.around));
    gate.open();
    until_returned(&mut net, &returns);
    net.nested_scope(desk.id(), token, |nets| nets[0].1.fire_and_wait(s.other))
        .unwrap()
        .expect("launches again");
}

/// A net that replaces another, as a runner's reset does, keeps the
/// refusal until the function returns, lists it as its own, and logs its
/// return.
#[test]
fn a_rebuilt_net_keeps_the_refusal_until_the_function_returns() {
    let (mut before, gate) = shop();
    // Heard through the net that launched it, which the function keeps.
    let returns = Returns::of(&mut before.net);
    assert!(before.net.fire_and_wait(before.slow).is_err());
    let firing = before.net.abandoned()[0].firing;
    let (old, slow) = (before.net.id(), before.slow);

    let (mut after, _) = shop();
    after.net.record_events(true);
    after.net.continue_firing_ids(&before.net);
    after.net.continue_abandoned(&before.net);
    drop(before);
    let carried = after.net.abandoned()[0];
    assert_eq!(
        (carried.firing, carried.transition, carried.net),
        (firing, slow, old),
        "listed as the firing of the net it ran in"
    );
    assert!(matches!(
        after.net.fire(None),
        Err(NetError::FunctionStillRunning(_))
    ));
    gate.open();
    until_returned(&mut after.net, &returns);
    assert!(after.net.drain_events().any(|event| event
        == Event::FunctionReturned {
            firing,
            transition: slow,
            net: old,
        }));
    after
        .net
        .fire_and_wait(after.other)
        .expect("launches again");
}

/// The garage a body writes into, through its port `Bay`.
fn garage() -> Net {
    let mut b = NetBuilder::new();
    let bay = b.place::<String>("Bay");
    b.port(bay);
    b.build().unwrap()
}

/// A body that runs past its limit and then writes into the net it took is
/// refused, as its result is.
#[test]
fn a_write_by_an_abandoned_body_is_refused() {
    let (told, heard) = mpsc::channel();
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let garages = b.place_nested::<Net>("Garages");
    b.seed(garages, [garage()]);
    let park = b
        .transition(
            "Park",
            (TakeArc::new(garages).reaching(["Bay"]).named("garage"),),
            (garages.named("back"),),
            move |garage: Lent<Net>| -> (PassOn<Net>,) {
                let bay = garage.place_ref::<String>("Bay").unwrap();
                held.pass();
                told.send(garage.net().put(bay, "car".to_owned())).unwrap();
                (garage.pass_on(),)
            },
        )
        .real_time_limit(SHORT)
        .id();
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    let failed = net.fire_and_wait(park).unwrap_err();
    assert!(matches!(failed, NetError::FiringFailed(_)));
    let firing = net.abandoned()[0].firing;
    gate.open();
    let refused = heard.recv_timeout(PATIENCE).unwrap();
    assert!(
        matches!(refused, Err(NetError::FiringAbandoned { firing: refused }) if refused == firing),
        "{refused:?}"
    );
    until_returned(&mut net, &returns);
    let (token, _) = net.tokens(garages.id()).next().unwrap();
    let inside = net.nested(garages.id(), token).unwrap()[0].1;
    assert_eq!(
        inside.count(inside.place_named("Bay").unwrap()),
        0,
        "nothing landed"
    );
}
