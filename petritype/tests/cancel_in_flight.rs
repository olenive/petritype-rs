//! `Net::cancel_in_flight` ends every firing in flight, in the net and in
//! the nets inside it at any depth, as cancelled: its tokens back with
//! their ids, an `Event::Failed` told, its `Firing` carrying that outcome.
//! A function still running is abandoned and keeps the net from launching
//! until it returns; a result that came back and waits lands first, as
//! every call of the net lands what has returned. `Net::continue_abandoned`
//! of a net that replaces another takes on the function of a firing still
//! in flight there, cancelled or not.

use std::num::NonZeroUsize;
use std::time::{Duration, SystemTime};

use petritype::{
    Clock, Event, FailureKind, Firing, FiringId, Launch, Lent, Net, NetBuilder, NetError, Outcome,
    PathStep, PlaceRef, PlacedToken, TakeArc, Timing, TokenId, TransitionId,
};

mod support;
use support::Waiting;
use support::gate::{Gate, Returns};

/// Room for every transition function a test here holds at once.
const ROOM: Launch = Launch {
    threads: NonZeroUsize::new(8),
    wait: false,
};

/// What the failure of a cancelled firing says.
const CANCELLED: &str = "the firing was cancelled before it landed";

struct Fixture {
    net: Net,
    work: TransitionId,
    inbox: PlaceRef<u32>,
    out: PlaceRef<u32>,
}

/// `Inbox -Work-> Out`, `tokens` in the inbox, up to two firings of `Work`
/// in flight at once, each transition function passing `gate` first.
fn fixture(gate: &Gate, tokens: u32) -> Fixture {
    let gate = gate.clone();
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, 0..tokens);
    let work = b
        .transition(
            "Work",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            move |n: Lent<u32>| {
                gate.pass();
                (n.pass_on(),)
            },
        )
        .auto_concurrency(2)
        .id();
    Fixture {
        net: b.build().expect("one transition"),
        work,
        inbox,
        out,
    }
}

fn ids(net: &Net, place: PlaceRef<u32>) -> Vec<TokenId> {
    net.tokens(place.id()).map(|(id, _)| id).collect()
}

/// The functions `net` lists as abandoned, by firing and transition.
fn abandoned(net: &Net) -> Vec<(FiringId, TransitionId)> {
    net.abandoned()
        .iter()
        .map(|each| (each.firing, each.transition))
        .collect()
}

/// The kind and error of a firing that failed.
fn failure(firing: &Firing) -> (FailureKind, String) {
    let failed = firing
        .outcome()
        .and_then(Outcome::failure)
        .expect("a firing that failed");
    (failed.kind, failed.error.to_string())
}

/// The `Failed` events among `events`, as (firing's id, kind, error, put
/// back).
fn failures(events: &[Event]) -> Vec<(u64, FailureKind, String, Vec<PlacedToken>)> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Failed {
                firing,
                kind,
                error,
                put_back,
                ..
            } => Some((firing.get(), *kind, error.clone(), put_back.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn each_firing_in_flight_fails_as_cancelled_with_its_tokens_back_and_told() {
    let gate = Gate::new();
    let Fixture {
        mut net,
        work,
        inbox,
        ..
    } = fixture(&gate, 3);
    net.record_events(true);
    let before = ids(&net, inbox);

    let first = net.fire_with(work, ROOM).unwrap().expect("named");
    let second = net.fire_with(work, ROOM).unwrap().expect("named");
    assert_eq!(net.count(inbox.id()), 1);
    net.drain_events().for_each(drop);

    let cancelled = net.cancel_in_flight();
    assert_eq!(
        cancelled,
        [first.clone(), second.clone()],
        "in the order of their ids"
    );
    for firing in cancelled.iter().chain([&first, &second]) {
        assert_eq!(
            failure(firing),
            (FailureKind::Cancelled, CANCELLED.to_owned()),
            "the handle the fire gave carries the outcome too"
        );
    }
    let mut back = ids(&net, inbox);
    back.sort_unstable();
    assert_eq!(back, before, "every token back, under its id");
    assert!(net.in_flight().is_empty());
    assert_eq!(net.counts().failed, 2);

    let events: Vec<Event> = net.drain_events().collect();
    let put_back = |token| {
        vec![PlacedToken {
            arc: 0,
            place: inbox.id(),
            id: token,
        }]
    };
    assert_eq!(
        failures(&events),
        [
            (
                first.id().get(),
                FailureKind::Cancelled,
                CANCELLED.to_owned(),
                put_back(before[0])
            ),
            (
                second.id().get(),
                FailureKind::Cancelled,
                CANCELLED.to_owned(),
                put_back(before[1])
            ),
        ],
        "each told, with the token it put back: {events:?}"
    );

    gate.open();
    assert!(net.cancel_in_flight().is_empty(), "nothing left to cancel");
}

/// A function still running when its firing is cancelled is abandoned: it
/// runs on, listed, and the net launches nothing until it returns, which
/// the catch-up after its return logs. What it brings back goes nowhere.
#[test]
fn a_function_still_running_is_abandoned_until_it_returns() {
    let gate = Gate::new();
    let Fixture {
        mut net,
        work,
        inbox,
        out,
    } = fixture(&gate, 1);
    net.record_events(true);
    let returns = Returns::of(&mut net);

    let firing = net.fire(work).unwrap().expect("named");
    let id = firing.id();
    gate.arrivals(1);
    net.cancel_in_flight();
    assert_eq!(abandoned(&net), [(id, work)]);
    let still_running = |error: NetError| match error {
        NetError::FunctionStillRunning(refused) => {
            refused.firing == id && refused.transition == work && !refused.around
        }
        _ => false,
    };
    assert!(still_running(net.fire(work).unwrap_err()));
    assert!(still_running(net.fire(None).unwrap_err()));
    assert!(still_running(net.step().unwrap_err()));
    assert_eq!(net.count(inbox.id()), 1, "its token is back meanwhile");

    gate.open();
    returns.next();
    net.drain_events().for_each(drop);
    assert!(net.catch_up().is_empty(), "nothing to land");
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [Event::FunctionReturned {
            firing: id,
            transition: work,
            net: net.id(),
            error: None,
        }]
    );
    assert!(net.abandoned().is_empty());
    assert_eq!(net.count(out.id()), 0, "what it brought back went nowhere");
    net.fire_and_wait(work).expect("launches again");
    assert_eq!(net.count(out.id()), 1);
}

/// A transition function that returned in time has a result that waits with
/// the net; a cancel lands it first, as every call of the net does, and
/// hands it back with its outcome among what it ended. Only what is still
/// in flight then is cancelled.
#[test]
fn a_result_that_came_back_and_waits_lands_before_the_cancel() {
    let gate = Gate::new();
    gate.open();
    let Fixture {
        mut net,
        work,
        inbox,
        out,
    } = fixture(&gate, 1);
    net.record_events(true);
    let returns = Returns::of(&mut net);

    let firing = net.fire(work).unwrap().expect("named");
    returns.next();
    assert_eq!(net.cancel_in_flight(), std::slice::from_ref(&firing));
    assert!(
        matches!(firing.outcome(), Some(Outcome::Landed { .. })),
        "landed, not cancelled: {:?}",
        firing.outcome()
    );
    assert!(net.abandoned().is_empty(), "its function had returned");
    assert_eq!(net.count(out.id()), 1, "what it made is in its place");
    assert_eq!(net.count(inbox.id()), 0);
    let events: Vec<Event> = net.drain_events().collect();
    assert!(
        events
            .iter()
            .any(|event| matches!(event, Event::Landed { firing: id, .. } if *id == firing.id())),
        "its landing is told: {events:?}"
    );
    assert!(failures(&events).is_empty(), "nothing failed");
}

/// A firing in flight inside a token's net, launched there through a
/// scope, is cancelled from the net around it, with the way down to it; its
/// function is abandoned in that net and keeps the net around from
/// launching until it returns.
#[test]
fn a_firing_inside_a_token_s_net_is_cancelled_with_the_way_down_to_it() {
    let gate = Gate::new();
    let Fixture {
        net: inner,
        work,
        inbox,
        ..
    } = fixture(&gate, 1);
    let inner_id = inner.id();
    let token_inside = ids(&inner, inbox)[0];
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    b.seed(desk, [inner]);
    let mut net = b.build().unwrap();
    net.record_events(true);
    let (token, _) = net.tokens(desk.id()).next().unwrap();

    let launched = net
        .nested_scope(desk.id(), token, |nets| nets[0].1.fire(work))
        .unwrap()
        .unwrap()
        .expect("named");
    gate.arrivals(1);
    let returns = Returns::of(&mut net);
    net.drain_events().for_each(drop);

    let cancelled = net.cancel_in_flight();
    assert_eq!(cancelled.len(), 1);
    let path = [PathStep::Token {
        place: desk.id(),
        token,
        net: String::new(),
    }];
    assert_eq!(
        (
            cancelled[0].transition(),
            cancelled[0].path(),
            cancelled[0].nested_ids()
        ),
        (work, &path[..], &[inner_id][..])
    );
    assert_eq!(failure(&cancelled[0]).0, FailureKind::Cancelled);
    assert_eq!(
        failure(&launched).0,
        FailureKind::Cancelled,
        "the same firing"
    );

    let inside = |net: &Net| net.nested(desk.id(), token).unwrap()[0].1.abandoned().len();
    {
        let nets = net.nested(desk.id(), token).unwrap();
        let inner = nets[0].1;
        assert!(inner.in_flight().is_empty());
        assert_eq!(
            inner
                .tokens(inbox.id())
                .map(|(id, _)| id)
                .collect::<Vec<_>>(),
            [token_inside],
            "back under its id"
        );
    }
    assert_eq!(inside(&net), 1, "abandoned in the net it ran in");
    let events: Vec<Event> = net.drain_events().collect();
    assert!(
        events.iter().any(|event| matches!(
            event,
            Event::Nested { event, .. } if matches!(
                &**event,
                Event::Failed { kind: FailureKind::Cancelled, put_back, .. }
                    if put_back.iter().map(|placed| placed.id).eq([token_inside])
            )
        )),
        "told in the record of the net around: {events:?}"
    );
    assert!(matches!(
        net.fire(None),
        Err(NetError::FunctionStillRunning(refused)) if refused.path == path
    ));

    gate.open();
    returns.next();
    net.nested_scope(desk.id(), token, |nets| {
        nets[0].1.catch_up();
    })
    .unwrap();
    assert_eq!(inside(&net), 0);
    assert!(
        net.fire(None).unwrap().is_some(),
        "launches again, the inner Work's token back"
    );
}

/// A program that keeps the handle of a firing whose function the engine
/// abandoned, as `fire` handed it, may launch on that firing's token once
/// the function has returned and the net has noticed: what the function
/// brings back late is let go of, and the token with it, not kept in the
/// handle.
#[test]
fn a_handle_kept_after_its_function_returned_holds_its_token() {
    let gate = Gate::new();
    let Fixture { mut net, work, .. } = fixture(&gate, 1);
    let returns = Returns::of(&mut net);
    let firing = net.fire(work).unwrap().expect("named");
    gate.arrivals(1);
    net.cancel_in_flight();
    gate.open();
    returns.next();
    net.catch_up();
    assert!(
        net.abandoned().is_empty(),
        "it has returned, and the net knows"
    );
    assert_eq!(net.enabling_degree(work), 1, "its token is free");
    net.fire_and_wait(work).expect("launches on it");
    drop(firing);
}

/// A net that replaces another takes on the function of each firing still
/// in flight there, at any depth, with no cancel first: the new net
/// refuses to launch until each returns, and then launches.
#[test]
fn a_new_net_takes_on_the_functions_of_firings_still_in_flight_in_the_old() {
    let gate = Gate::new();
    let inner_gate = Gate::new();
    let inner = fixture(&inner_gate, 1);
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    let spare = b.place::<u32>("Spare");
    let done = b.place::<u32>("Done");
    b.seed(desk, [inner.net]);
    b.seed(spare, [1]);
    let gate_for_function = gate.clone();
    let work = b
        .transition(
            "Work",
            (TakeArc::new(spare).named("spare"),),
            (done.named("done").passing_on("spare"),),
            move |n: Lent<u32>| {
                gate_for_function.pass();
                (n.pass_on(),)
            },
        )
        .id();
    let mut before = b.build().expect("builds");
    let (token, _) = before.tokens(desk.id()).next().unwrap();

    // One firing of the net's own, and one inside a token's net, both in
    // flight with their functions running, and neither cancelled.
    let own = before.fire(work).unwrap().expect("named");
    before
        .nested_scope(desk.id(), token, |nets| nets[0].1.fire(inner.work))
        .unwrap()
        .unwrap()
        .expect("named");
    gate.arrivals(1);
    inner_gate.arrivals(1);

    let mut after = rebuilt();
    after.continue_firing_ids(&before);
    after.continue_abandoned(&before);
    let returns = Returns::of(&mut after);
    drop(before);
    assert_eq!(
        abandoned(&after),
        [(own.id(), after.transition_named("Work").unwrap())],
        "the net's own, listed by name; the one inside is not listed"
    );
    assert!(matches!(
        after.fire(None),
        Err(NetError::FunctionStillRunning(refused)) if refused.firing == own.id()
    ));

    gate.open();
    returns.next();
    after.catch_up();
    assert!(after.abandoned().is_empty());
    assert!(
        matches!(
            after.fire(None),
            Err(NetError::FunctionStillRunning(refused)) if refused.around
        ),
        "the function of the firing inside still runs"
    );

    inner_gate.open();
    returns.next();
    after.catch_up();
    after
        .fire_and_wait(after.transition_named("Work").unwrap())
        .expect("launches again");
}

/// The net [`a_new_net_takes_on_the_functions_of_firings_still_in_flight_in_the_old`]
/// replaces its net with, rebuilt from the same recipe: `Spare -Work->
/// Done`, `Work` quick this time, and an empty desk.
fn rebuilt() -> Net {
    let mut b = NetBuilder::new();
    b.place_nested::<Net>("Desk");
    let spare = b.place::<u32>("Spare");
    let done = b.place::<u32>("Done");
    b.seed(spare, [1]);
    b.transition(
        "Work",
        (TakeArc::new(spare).named("spare"),),
        (done.named("done").passing_on("spare"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    b.build().expect("builds")
}

/// `cancel_in_flight` returns a firing swept for passing its deadline while
/// another returned firing lands ahead of cancellation, as well as the
/// firing it lands and the one it cancels.
#[test]
fn cancel_in_flight_hands_back_a_firing_swept_while_landing_another() {
    let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let gate_done = Gate::new();
    let gate_overdue = Gate::new();
    let gate_live = Gate::new();
    let (h1, h2, h3) = (gate_done.clone(), gate_overdue.clone(), gate_live.clone());
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(start));
    let p1 = b.place::<u32>("P1");
    let p2 = b.place::<u32>("P2");
    let p3 = b.place::<u32>("P3");
    let out = b.place::<u32>("Out");
    b.seed(p1, [1]);
    b.seed(p2, [2]);
    b.seed(p3, [3]);
    let t1 = b
        .transition(
            "Done",
            (TakeArc::new(p1).named("x"),),
            (out.named("out"),),
            move |x: Lent<u32>| {
                h1.pass();
                (*x,)
            },
        )
        .id();
    let t2 = b
        .transition(
            "Overdue",
            (TakeArc::new(p2).named("x"),),
            (out.named("out"),),
            move |x: Lent<u32>| {
                h2.pass();
                (*x,)
            },
        )
        .net_time_deadline(Timing::after(Duration::from_millis(1)))
        .id();
    let t3 = b
        .transition(
            "Live",
            (TakeArc::new(p3).named("x"),),
            (out.named("out"),),
            move |x: Lent<u32>| {
                h3.pass();
                (*x,)
            },
        )
        .id();
    let mut net = b.build().expect("builds");
    let returns = Returns::of(&mut net);
    let f1 = net.fire_with(t1, ROOM).unwrap().expect("named");
    let f2 = net.fire_with(t2, ROOM).unwrap().expect("named");
    let f3 = net.fire_with(t3, ROOM).unwrap().expect("named");
    gate_done.arrivals(1);
    gate_overdue.arrivals(1);
    gate_live.arrivals(1);
    gate_done.open();
    returns.next();
    net.advance_by(Duration::from_millis(1)).unwrap();

    let ended = net.cancel_in_flight();
    assert_eq!(ended, [f1.clone(), f2.clone(), f3.clone()]);
    assert!(f1.outcome().is_some_and(Outcome::landed));
    assert_eq!(
        f2.outcome().and_then(Outcome::failure).map(|f| f.kind),
        Some(FailureKind::DeadlinePassed)
    );
    assert_eq!(
        f3.outcome().and_then(Outcome::failure).map(|f| f.kind),
        Some(FailureKind::Cancelled)
    );

    gate_overdue.open();
    gate_live.open();
    returns.next();
    returns.next();
    net.catch_up();
}

/// `cancel_in_flight` descends into a nested net whose only active firing is
/// between tries, cancels it, restores its tokens, and returns it with its
/// path.
#[test]
fn cancel_in_flight_cancels_a_firing_between_tries_inside_a_nested_net() {
    #[derive(Debug)]
    struct Nope;
    impl std::fmt::Display for Nope {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("nope")
        }
    }
    impl std::error::Error for Nope {}

    let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let mut inner_b = NetBuilder::new();
    let orders = inner_b.place::<u32>("Orders");
    let paid = inner_b.place::<u32>("Paid");
    inner_b.seed(orders, [1]);
    let charge = inner_b
        .transition(
            "Charge",
            (TakeArc::new(orders).named("order"),),
            (paid.named("paid"),),
            |_: Lent<u32>| -> Result<(u32,), Nope> { Err(Nope) },
        )
        .inline()
        .tries(3)
        .wait_between_tries(Timing::after(Duration::from_secs(10)))
        .id();
    let inner = inner_b.build().expect("builds");

    let mut outer_b = NetBuilder::new();
    outer_b.clock(Clock::simulated(start));
    let sub = outer_b.subnet_place("Sub", inner);
    let mut outer = outer_b.build().expect("builds");

    let firing = outer
        .subnet_scope(sub.id(), |inner| inner.fire(charge).unwrap().unwrap())
        .unwrap();
    assert!(firing.is_between_tries());

    let ended = outer.cancel_in_flight();
    assert_eq!(ended.len(), 1);
    assert_eq!(ended[0].id(), firing.id());
    assert_eq!(ended[0].path(), [PathStep::Subnet { place: sub.id() }]);
    assert_eq!(
        firing.outcome().and_then(Outcome::failure).map(|f| f.kind),
        Some(FailureKind::Cancelled)
    );
    let restored = outer.subnet(sub.id()).unwrap().count(orders.id());
    assert_eq!(restored, 1, "its token is back");
    assert!(
        outer
            .subnet(sub.id())
            .unwrap()
            .firings_between_tries()
            .is_empty()
    );
}
