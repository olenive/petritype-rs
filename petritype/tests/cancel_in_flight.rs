//! `Net::cancel_in_flight` ends every firing in flight, in the net and in
//! the nets inside it at any depth, as cancelled: its tokens back with
//! their ids, an `Event::Failed` told, its `Firing` carrying that outcome.
//! A function still running is abandoned and keeps the net from launching
//! until it returns; a result that came back and waits lands first, as
//! every call of the net lands what has returned. `Net::continue_abandoned`
//! of a net that replaces another takes on the function of a firing still
//! in flight there, cancelled or not.

use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::{
    AskFiring, Clock, Event, FailureKind, Firing, FiringId, FiringInfo, Inside, Launch, Lent,
    ManualTime, Net, NetBuilder, NetError, Observing, Outcome, PathStep, PlaceRef, PlacedToken,
    SubnetRef, TakeArc, Timing, TokenId, TransitionId,
};

use crate::support;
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
    assert!(net.catch_up().unwrap().is_empty(), "nothing to land");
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
        nets[0].1.catch_up().unwrap();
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
    net.catch_up().unwrap();
    assert!(
        net.abandoned().is_empty(),
        "it has returned, and the net knows"
    );
    assert_eq!(
        net.transition_status(work).unwrap().enabling_degree,
        1,
        "its token is free"
    );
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
    after.catch_up().unwrap();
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
    after.catch_up().unwrap();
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
    net.catch_up().unwrap();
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

/// What `Park`'s function saw and did: whether it read its firing
/// abandoned as it went on past its gate, and what its write came to.
type Parked = Arc<Mutex<Vec<(bool, Result<(), NetError>)>>>;

/// A garage whose port is `Bay`, an old car in it.
fn garage() -> Net {
    let mut b = NetBuilder::new();
    let bay = b.place::<String>("Bay");
    b.port(bay);
    b.seed(bay, ["Old car".to_owned()]);
    b.build().unwrap()
}

/// The cars in the garage at `Garages` of `yard`.
fn cars(yard: &Net) -> Vec<String> {
    let garages = yard.place_named("Garages").expect("a yard has garages");
    let (token, _) = yard.tokens(garages).next().expect("a garage, back");
    let garage = yard.nested(garages, token).unwrap()[0].1;
    let bay = garage.place_named("Bay").expect("a garage has a bay");
    garage
        .tokens(bay)
        .map(|(_, car)| car.downcast_ref::<String>().expect("a car").clone())
        .collect()
}

/// A yard: `Garages -(Park)-> Parked`, a garage at `Garages`. `Park`, on a
/// thread, waits at `gate`, then reads whether its firing is abandoned and
/// puts a car into the garage's `Bay`, keeping both in `parked`.
fn yard(gate: &Gate, parked: &Parked) -> (Net, TransitionId) {
    let (gate, parked) = (gate.clone(), Arc::clone(parked));
    let mut b = NetBuilder::new();
    let garages = b.place_nested::<Net>("Garages");
    let done = b.place_nested::<Net>("Parked");
    b.seed(garages, [garage()]);
    let park = b
        .transition(
            "Park",
            (
                TakeArc::new(garages).reaching(["Bay"]).named("garage"),
                AskFiring,
            ),
            (done.named("parked").passing_on("garage"),),
            move |garage: Lent<Net>, firing: FiringInfo| {
                gate.pass();
                let abandoned = firing.abandoned();
                let bay = garage.place_ref::<String>("Bay").expect("a bay");
                let wrote = garage.net().put(bay, "car".to_owned()).map(drop);
                parked.lock().unwrap().push((abandoned, wrote));
                (garage.pass_on(),)
            },
        )
        .id();
    (b.build().unwrap(), park)
}

/// Where a site keeps its yard: at a subnet place, or carried by a token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kept {
    Subnet,
    Token,
}

/// A site: `Cars -(Idle)-> Cars`, `Idle` waiting for its launch, a car at
/// `Cars`; a [`yard`] at the subnet place `Yard`, or carried by the one
/// token at `Yards`; and the subnet place `Lot`, the same as `Cars -(Idle)->
/// Cars`.
struct Site {
    net: Net,
    idle: TransitionId,
    yard: Yard,
    park: TransitionId,
    lot: SubnetRef,
    lot_idle: TransitionId,
}

/// Where a site's yard is.
enum Yard {
    Subnet(SubnetRef),
    Token(PlaceRef<Net>, TokenId),
}

impl Site {
    fn new(kept: Kept, gate: &Gate, parked: &Parked) -> Site {
        let (inner, park) = yard(gate, parked);
        let mut lot = NetBuilder::new();
        let lot_idle = idle_net(&mut lot);
        let mut b = NetBuilder::new();
        let idle = idle_net(&mut b);
        let at = match kept {
            Kept::Subnet => Ok(b.subnet_place("Yard", inner)),
            Kept::Token => {
                let yards = b.place_nested::<Net>("Yards");
                b.seed(yards, [inner]);
                Err(yards)
            }
        };
        let lot = b.subnet_place("Lot", lot.build().unwrap());
        let net = b.build().unwrap();
        let yard = match at {
            Ok(subnet) => Yard::Subnet(subnet),
            Err(yards) => Yard::Token(yards, net.tokens(yards.id()).next().unwrap().0),
        };
        Site {
            net,
            idle,
            yard,
            park,
            lot,
            lot_idle,
        }
    }

    /// `f` called on the yard, lent.
    fn on_yard<R>(&mut self, f: impl FnOnce(&mut Net) -> R) -> R {
        match self.yard {
            Yard::Subnet(subnet) => self.net.subnet_scope(subnet.id(), f).unwrap(),
            Yard::Token(yards, token) => self
                .net
                .nested_scope(yards.id(), token, |nets| f(&mut *nets[0].1))
                .unwrap(),
        }
    }

    /// The yard, to read.
    fn yard(&self) -> &Net {
        match self.yard {
            Yard::Subnet(subnet) => self.net.subnet(subnet.id()).unwrap(),
            Yard::Token(yards, token) => self.net.nested(yards.id(), token).unwrap()[0].1,
        }
    }
}

fn idle_net(b: &mut NetBuilder) -> TransitionId {
    let cars = b.place::<String>("Cars");
    b.seed(cars, ["car".to_owned()]);
    b.transition(
        "Idle",
        (TakeArc::new(cars).named("car"),),
        (cars.named("car").passing_on("car"),),
        |car: Lent<String>| (car.pass_on(),),
    )
    .waits_for_launch()
    .id()
}

/// `Idle` reserved in the site and in its lot, and `Park` launched in its
/// yard, its function at its gate: `Idle`'s firing, `Park`'s and the lot's.
fn in_flight(site: &mut Site, gate: &Gate) -> [Firing; 3] {
    let (idle, park, lot_idle) = (site.idle, site.park, site.lot_idle);
    let reserved = site.net.fire(idle).unwrap().expect("named");
    let parking = site
        .on_yard(|yard| yard.fire_with(park, ROOM))
        .unwrap()
        .expect("named");
    let waiting = site
        .net
        .subnet_scope(site.lot.id(), |lot| lot.fire(lot_idle))
        .unwrap()
        .unwrap()
        .expect("named");
    gate.arrivals(1);
    [reserved, parking, waiting]
}

/// A cancel of what is in flight asks the cancel of every firing it will
/// end, in its net and in every net inside it, before it ends any. In the
/// turn of the first it ends, the site's own `Idle`, `Park`'s function in
/// the yard inside, a subnet or a token's net, whose firing the cancel has
/// not yet come to, reads its firing abandoned, and its write is refused at
/// once as cancelled. `Park` then ends as cancelled, the refusal not told,
/// the garage back as it was.
#[test]
fn a_cancel_asks_the_cancel_of_every_firing_in_the_tree_before_it_ends_any() {
    for kept in [Kept::Subnet, Kept::Token] {
        let (gate, parked) = (Gate::new(), Parked::default());
        let mut site = Site::new(kept, &gate, &parked);
        let returns = Returns::of(&mut site.net);
        let [idle, park, lot] = in_flight(&mut site, &gate);
        let (opens, first) = (gate.clone(), idle.id());
        site.net.observe(move |event, path, _| {
            if path.is_empty() && matches!(event, Event::Failed { firing, .. } if *firing == first)
            {
                // The cancel's turn: `Park`'s function goes on, and returns.
                opens.open();
                returns.next();
            }
        });

        let ended = site.net.cancel_in_flight();
        assert_eq!(ended, [idle.clone(), park.clone(), lot.clone()], "{kept:?}");
        for firing in [&idle, &park, &lot] {
            assert_eq!(
                failure(firing),
                (FailureKind::Cancelled, CANCELLED.to_owned()),
                "{kept:?}"
            );
        }
        let parked = std::mem::take(&mut *parked.lock().unwrap());
        let [(abandoned, wrote)] = &parked[..] else {
            panic!("{kept:?}: Park's function ran once: {parked:?}");
        };
        assert!(
            abandoned,
            "{kept:?}: its firing reads abandoned once its cancel is asked"
        );
        assert!(
            matches!(
                wrote,
                Err(NetError::FiringAbandoned { kind: FailureKind::Cancelled, act: "put a token into", place_name, .. })
                    if &**place_name == "Bay"
            ),
            "{kept:?}: {wrote:?}"
        );
        assert_eq!(
            cars(site.yard()),
            ["Old car"],
            "{kept:?}: the garage as it was"
        );
        assert!(
            site.yard().abandoned().is_empty(),
            "{kept:?}: its function had returned"
        );
    }
}

/// A cancel that has asked the cancel of every firing ends every one of
/// them, though an observer attached to stop panics as it is told of one,
/// in the net asked or in a net inside: the change is made whole, and the
/// panic then goes on.
#[test]
fn a_cancel_ends_every_firing_it_asked_though_an_observer_panics() {
    for panics_at in ["Idle", "Park"] {
        let (gate, parked) = (Gate::new(), Parked::default());
        let mut site = Site::new(Kept::Subnet, &gate, &parked);
        let returns = Returns::of(&mut site.net);
        let firings = in_flight(&mut site, &gate);
        let (opens, at) = (
            gate.clone(),
            if panics_at == "Idle" {
                site.idle
            } else {
                site.park
            },
        );
        let mut told = 0;
        let stopping = Observing {
            inside: Inside::Yes,
            stop_on_failure: true,
        };
        site.net.observe_with(
            move |event, _, _| {
                let Event::Failed { transition, .. } = event else {
                    return;
                };
                told += 1;
                if told == 1 {
                    opens.open();
                    returns.next();
                }
                if *transition == at {
                    panic!("the observer of {panics_at} panics");
                }
            },
            stopping,
        );

        let cancelled =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| site.net.cancel_in_flight()));
        let panic = cancelled.expect_err("the observer's panic goes on");
        assert_eq!(
            panic.downcast_ref::<String>().map(String::as_str),
            Some(&*format!("the observer of {panics_at} panics"))
        );
        for firing in &firings {
            assert_eq!(
                failure(firing),
                (FailureKind::Cancelled, CANCELLED.to_owned()),
                "{panics_at}: {firing:?}"
            );
        }
        let left = site.net.in_flight_summary();
        assert_eq!(
            (left.in_flight, left.reserved, left.between_tries),
            (0, 0, 0),
            "{panics_at}"
        );
        let parked = parked.lock().unwrap();
        assert!(
            matches!(
                &parked[..],
                [(
                    true,
                    Err(NetError::FiringAbandoned {
                        kind: FailureKind::Cancelled,
                        ..
                    })
                )]
            ),
            "{panics_at}: {parked:?}"
        );
    }
}

/// A net the cancel finds only once it has cancelled the reservation that
/// held its token lands and fails what is out of time first, as every net
/// the cancel reached did before it asked any cancel: its firing between
/// tries, past its deadline, fails by its deadline, not as cancelled.
#[test]
fn a_net_found_once_a_cancelled_firing_puts_its_token_back_fails_what_is_out_of_time_first() {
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
        .net_time_deadline(Timing::after(Duration::from_secs(5)))
        .id();
    let inner = inner_b.build().expect("builds");

    let mut outer_b = NetBuilder::new();
    outer_b.clock(Clock::simulated(start));
    let desk = outer_b.place_nested::<Net>("Desk");
    let filed = outer_b.place_nested::<Net>("Filed");
    outer_b.seed(desk, [inner]);
    let file = outer_b
        .transition(
            "File",
            (TakeArc::new(desk).named("till"),),
            (filed.named("filed").passing_on("till"),),
            |till: Lent<Net>| (till.pass_on(),),
        )
        .waits_for_launch()
        .id();
    let mut outer = outer_b.build().expect("builds");
    let (token, _) = outer.tokens(desk.id()).next().unwrap();
    let charging = outer
        .nested_scope(desk.id(), token, |nets| nets[0].1.fire(charge))
        .unwrap()
        .unwrap()
        .expect("named");
    assert!(charging.is_between_tries());
    let filing = outer.fire(file).unwrap().expect("named");
    outer.advance_by(Duration::from_secs(5)).unwrap();

    let ended = outer.cancel_in_flight();
    assert_eq!(ended, [filing.clone(), charging.clone()]);
    assert_eq!(
        failure(&filing),
        (FailureKind::Cancelled, CANCELLED.to_owned())
    );
    assert_eq!(
        failure(&charging).0,
        FailureKind::DeadlinePassed,
        "{:?}",
        charging.outcome()
    );
}

/// In both nets one firing whose function has returned, one whose function
/// has failed and one still running: the first two of each net, from the
/// outermost down, then the last of each, told apart by their outcomes
/// (`rules/firing.md` 23).
#[test]
fn what_the_cancel_landed_comes_net_by_net_before_everything_it_cancelled() {
    const NAMES: [&str; 3] = ["Good", "Bad", "Busy"];
    let (quick, running) = (Gate::new(), Gate::new());
    let lanes = |b: &mut NetBuilder| {
        for name in NAMES {
            let from = b.place::<u32>(format!("In {name}"));
            b.seed(from, [1]);
            let held = if name == "Busy" { &running } else { &quick }.clone();
            b.transition(
                name,
                (TakeArc::new(from).named("one"),),
                (),
                move |_: Lent<u32>| {
                    held.pass();
                    if name == "Bad" {
                        return Err(std::io::Error::other("bad"));
                    }
                    Ok(())
                },
            );
        }
    };
    let mut inner = NetBuilder::new();
    lanes(&mut inner);
    let mut b = NetBuilder::new();
    let hold = b.subnet_place("Hold", inner.build().unwrap());
    lanes(&mut b);
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    let own = net.step_with(ROOM).unwrap();
    let inside = net.subnet_scope(hold.id(), |inner| inner.step_with(ROOM).unwrap());
    let inside = inside.unwrap();
    quick.arrivals(4);
    running.arrivals(2);
    quick.open();
    returns.take(4);
    let fired = |firings: &[Firing]| {
        let names = firings.iter().map(Firing::id).collect::<Vec<_>>();
        assert_eq!(names, [1, 2, 3].map(FiringId::new), "launched as declared");
    };
    fired(&own);
    fired(&inside);

    let ended = net.cancel_in_flight();
    let told: Vec<(bool, FiringId, Option<FailureKind>)> = ended
        .iter()
        .map(|firing| {
            let failure = firing.outcome().expect("ended").failure();
            (
                firing.path().is_empty(),
                firing.id(),
                failure.map(|it| it.kind),
            )
        })
        .collect();
    let [good, bad, busy] = [1, 2, 3].map(FiringId::new);
    let failed = Some(FailureKind::TransitionFunction);
    let cancelled = Some(FailureKind::Cancelled);
    assert_eq!(
        told,
        [
            (true, good, None),
            (true, bad, failed),
            (false, good, None),
            (false, bad, failed),
            (true, busy, cancelled),
            (false, busy, cancelled),
        ]
    );
    running.open();
}

/// `Work`'s two limits pass, both functions still running, as the cancel
/// ends its first firing, which an observer hears of: the second, its cancel
/// asked, ends as cancelled all the same, and the cancel hands both back,
/// once, in the order launched. A call borrows the net, so no other can come
/// between a firing's cancel being asked and its end, and none after it
/// hands either back again.
#[test]
fn a_firing_whose_limit_passes_once_its_cancel_was_asked_is_handed_back_once() {
    let start = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    let five = Duration::from_secs(5);
    for deadline in [false, true] {
        for second in ["cancel_in_flight", "catch_up", "catch_up_deep"] {
            let case = format!("deadline {deadline}, {second}");
            let (gate, hand) = (Gate::new(), ManualTime::new(start));
            let held = gate.clone();
            let mut b = NetBuilder::new();
            b.clock(Clock::real().source(hand.clone()));
            let inbox = b.place::<u32>("Inbox");
            b.seed(inbox, [1, 2]);
            let mut work = b.transition(
                "Work",
                (TakeArc::new(inbox).named("inbox"),),
                (),
                move |_: Lent<u32>| held.pass(),
            );
            work.auto_concurrency(2);
            if deadline {
                work.net_time_deadline(Timing::after(five));
            } else {
                work.real_time_limit(five);
            }
            let mut net = b.build().unwrap();
            let returns = Returns::of(&mut net);
            let launched = net.step().unwrap();
            assert_eq!(launched.len(), 2, "{case}");
            gate.arrivals(2);
            net.observe(move |event, _, _| {
                if matches!(event, Event::Failed { .. }) {
                    hand.move_on(Duration::from_secs(6));
                }
            });

            assert_eq!(net.cancel_in_flight(), launched, "{case}");
            for firing in &launched {
                assert_eq!(failure(firing).0, FailureKind::Cancelled, "{case}");
            }
            gate.open();
            returns.take(2);
            let again = match second {
                "cancel_in_flight" => net.cancel_in_flight(),
                "catch_up" => net.catch_up().unwrap(),
                _ => net.catch_up_deep().unwrap(),
            };
            assert_eq!(again, [], "{case}");
        }
    }
}

/// The place that keeps the net `next` in a [`desk`].
const DRAWER: &str = "Drawer";

/// A desk: `In -(Work)->`, whose function passes `gate` and then fails if
/// `fails`; `Forms -(Hold)-> Forms`, which waits for its launch; and `next`,
/// where there is one, at the subnet place [`DRAWER`] or carried by the one
/// token there.
fn desk(gate: Option<&Gate>, fails: bool, next: Option<(Net, Kept)>) -> Net {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    let forms = b.place::<u32>("Forms");
    b.seed(inbox, [1]);
    b.seed(forms, [1]);
    let gate = gate.cloned().unwrap_or_else(Gate::opened);
    b.transition(
        "Work",
        (TakeArc::new(inbox).named("n"),),
        (),
        move |_: Lent<u32>| {
            gate.pass();
            match fails {
                true => Err(std::io::Error::other("no ink")),
                false => Ok(()),
            }
        },
    );
    b.transition(
        "Hold",
        (TakeArc::new(forms).named("form"),),
        (forms.named("form").passing_on("form"),),
        |form: Lent<u32>| (form.pass_on(),),
    )
    .waits_for_launch();
    match next {
        Some((next, Kept::Subnet)) => drop(b.subnet_place(DRAWER, next)),
        Some((next, Kept::Token)) => {
            let drawer = b.place_nested::<Net>(DRAWER);
            b.seed(drawer, [next]);
        }
        None => {}
    }
    b.build().unwrap()
}

/// `f` called on the desk `depth` drawers down from `net`, lent.
fn desk_at<R>(net: &mut Net, depth: usize, f: impl FnOnce(&mut Net) -> R) -> R {
    let Some(less) = depth.checked_sub(1) else {
        return f(net);
    };
    let mut f = Some(f);
    let mut go = |inner: &mut Net| desk_at(inner, less, f.take().expect("called once"));
    let drawer = net.place_named(DRAWER).expect("a desk inside");
    if net.subnet(drawer).is_some() {
        return net.subnet_scope(drawer, go).unwrap();
    }
    let (token, _) = net.tokens(drawer).next().expect("a desk inside");
    net.nested_scope(drawer, token, |nets| go(&mut *nets[0].1))
        .unwrap()
}

/// A cancel lands first in every net of its tree, as every call that lands
/// does, and so tells the return of a function abandoned there, with what it
/// failed with, also in a net where no firing is under way
/// (`rules/firing.md` 2, 19): in the net asked, one inside it and one inside
/// that, in a subnet and in a token's net; with nothing under way in the
/// whole tree, and with a reservation in the net asked alone, which it ends
/// after. It is told once.
#[test]
fn a_cancel_tells_the_return_of_an_abandoned_function_where_nothing_is_under_way() {
    for kept in [Kept::Subnet, Kept::Token] {
        // Whether the function fails, and whether the net asked has a
        // reservation, which cancelling `Work` there would end.
        let ways = [(false, false), (true, false), (false, true)];
        for depth in 0..3 {
            for (fails, reserves) in ways.into_iter().filter(|way| depth > 0 || !way.1) {
                let case = format!("{kept:?}, {depth} down, fails {fails}, reserves {reserves}");
                let gate = Gate::new();
                let held = |at: usize| (at == depth).then_some(&gate);
                let innermost = desk(held(2), fails, None);
                let middle = desk(held(1), fails, Some((innermost, kept)));
                let mut net = desk(held(0), fails, Some((middle, kept)));
                let returns = Returns::of(&mut net);
                let reserved = reserves.then(|| {
                    let hold = net.transition_named("Hold").unwrap();
                    net.fire(hold).unwrap().expect("named")
                });
                let (abandoned, id) = desk_at(&mut net, depth, |desk| {
                    let work = desk.transition_named("Work").unwrap();
                    let firing = desk.fire(work).unwrap().expect("named");
                    gate.arrivals(1);
                    assert_eq!(
                        desk.cancel_in_flight(),
                        std::slice::from_ref(&firing),
                        "{case}"
                    );
                    assert_eq!(desk.abandoned().len(), 1, "{case}");
                    ((firing.id(), work), desk.id())
                });
                let told = Arc::new(Mutex::new(Vec::new()));
                let hears = Arc::clone(&told);
                net.observe(move |event, path, _| {
                    let said = match event {
                        Event::FunctionReturned {
                            firing,
                            transition,
                            net,
                            error,
                        } => Some(((*firing, *transition), *net, error.clone())),
                        _ => None,
                    };
                    hears.lock().unwrap().push((path.len(), said));
                });

                gate.open();
                returns.next();
                assert_eq!(net.cancel_in_flight(), Vec::from_iter(reserved), "{case}");
                let error = fails.then(|| "no ink".to_owned());
                let mut expected = vec![(depth, Some((abandoned, id, error)))];
                // The reservation's end, in the net asked.
                expected.extend(reserves.then_some((0, None)));
                assert_eq!(*told.lock().unwrap(), expected, "{case}");
                let listed = desk_at(&mut net, depth, |desk| desk.abandoned().len());
                assert_eq!(listed, 0, "{case}");
                assert_eq!(net.cancel_in_flight(), [], "{case}");
                assert_eq!(
                    told.lock().unwrap().len(),
                    expected.len(),
                    "{case}: told once"
                );
            }
        }
    }
}

/// The cancel of a net a scope lends tells nothing of the net around it,
/// which is the scope's (`rules/in-rust.md` 19): the return of a function
/// abandoned there is told by the first call that lands on that net.
#[test]
fn a_cancel_in_a_net_a_scope_lends_tells_no_return_of_the_net_around() {
    for kept in [Kept::Subnet, Kept::Token] {
        let gate = Gate::new();
        let mut net = desk(Some(&gate), false, Some((desk(None, false, None), kept)));
        let returns = Returns::of(&mut net);
        let work = net.transition_named("Work").unwrap();
        net.fire(work).unwrap().expect("named");
        gate.arrivals(1);
        net.cancel_in_flight();
        gate.open();
        returns.next();
        let ended = desk_at(&mut net, 1, |inside| inside.cancel_in_flight());
        assert_eq!(ended, [], "{kept:?}");
        assert_eq!(net.abandoned().len(), 1, "{kept:?}: not told yet");
        assert_eq!(net.cancel_in_flight(), [], "{kept:?}");
        assert_eq!(net.abandoned().len(), 0, "{kept:?}: told now");
    }
}
