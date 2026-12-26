//! A firing's two moments, its launch and its landing, come in separate
//! calls, so that a transition function runs on a thread of its own while
//! the net stays the single writer.
//!
//! `fire` takes the tokens out of the net, starts the function and returns
//! at once; the function's result waits with the net until a call lands it:
//! `wait`, `catch_up`, the next `fire` or `step`, or a run. Between the two
//! the transition is *in flight*, a mark the net keeps, which is why it
//! cannot be launched twice; a peer that wanted the same token is no longer
//! enabled because the token is gone. (This crate's unit tests launch and
//! land by hand, in `src/firing/launch.rs` and `src/firing/land.rs`.)

use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, mpsc};

use petritype::{
    Does, Event, FailureKind, Firing, FiringId, InputToken, Launch, Lent, Net, NetBuilder,
    NetError, NotEnabledReason, Outcome, PlaceId, PlaceRef, PlacedToken, Placement,
    PlacementFunction, ReadArc, Routed, TakeArc, TokenId, TransitionId,
};

use crate::support;
use support::gate::{Gate, PATIENCE, Returns};
use support::{UNTIMED, Waiting, timeless};

#[derive(Debug, Clone, PartialEq)]
struct Config {
    max_weight: f32,
}

/// The DESIGN §4.5 coloured balls: three output places of one type, and only
/// the ball's colour to choose between them.
#[derive(Debug, Clone, PartialEq)]
struct Ball {
    color: String,
}

/// Two payload types, so that a routed transition function has somewhere to
/// send each.
#[derive(Debug, Clone, PartialEq, Routed)]
struct Small(u32);

#[derive(Debug, Clone, PartialEq, Routed)]
struct Large(u32);

#[derive(Routed)]
enum Sorted {
    Small(Small),
    Large(Large),
}

/// A transition function's failure, erased into [`petritype::FiringFailed`]
/// by the engine.
#[derive(Debug)]
struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("refused")
    }
}

impl std::error::Error for Refused {}

/// Reads a place back as plain values, oldest first.
fn values<T: Clone + Send + Sync + 'static>(net: &Net, place: PlaceId) -> Vec<T> {
    net.tokens(place)
        .map(|(_, value)| {
            value
                .downcast_ref::<T>()
                .expect("the place holds this type")
                .clone()
        })
        .collect()
}

fn ids(net: &Net, place: PlaceId) -> Vec<TokenId> {
    net.tokens(place).map(|(id, _)| id).collect()
}

fn take(arc: usize, place: PlaceId, id: TokenId) -> InputToken {
    InputToken {
        arc,
        place,
        id,
        does: Does::Take,
    }
}

fn read(arc: usize, place: PlaceId, id: TokenId) -> InputToken {
    InputToken {
        arc,
        place,
        id,
        does: Does::Read,
    }
}

fn placed(arc: usize, place: PlaceId, id: TokenId) -> PlacedToken {
    PlacedToken { arc, place, id }
}

/// Every token of a place, as the output arc `arc` placed them.
fn placed_in(net: &Net, arc: usize, place: PlaceId) -> Vec<PlacedToken> {
    ids(net, place)
        .into_iter()
        .map(|id| placed(arc, place, id))
        .collect()
}

/// What the read API says about one transition.
fn info(net: &Net, transition: TransitionId) -> (bool, bool) {
    let (_, info) = net
        .transitions()
        .find(|(id, _)| *id == transition)
        .expect("a transition of this net");
    (info.switched_on, info.in_flight)
}

/// The smallest net to launch and land: one token in, twice as much out.
fn doubling_net() -> (Net, TransitionId, PlaceRef<u32>, PlaceRef<u32>) {
    doubling_net_with(|| {})
}

/// [`doubling_net`], its transition function calling `first` before it
/// doubles.
fn doubling_net_with(
    first: impl Fn() + Send + Sync + 'static,
) -> (Net, TransitionId, PlaceRef<u32>, PlaceRef<u32>) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.port(inbox);
    b.seed(inbox, [21]);
    let double = b
        .transition(
            "Double",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            move |n: Lent<u32>| {
                first();
                (*n * 2,)
            },
        )
        .id();
    let net = b.build().expect("a one-transition net");
    (net, double, inbox, out)
}

/// The outcome of one firing, waited for.
fn waited(net: &mut Net, firing: &Firing) -> Outcome {
    net.wait(std::slice::from_ref(firing))
        .expect("a firing of this net")
        .remove(0)
        .into_outcome()
        .expect("a launched firing ends")
}

// ----- launching -----------------------------------------------------------

#[test]
fn launch_consumes_its_inputs_now() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [21, 22]);
    let double = b
        .transition(
            "Double",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |n: Lent<u32>| (*n * 2,),
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let front = ids(&net, inbox.id())[0];

    let firing = net.fire(double).unwrap().expect("named");

    assert_eq!(firing.transition(), double);
    assert_eq!(firing.id(), FiringId::new(1));
    assert!(firing.outcome().is_none(), "in flight");
    assert_eq!(
        values::<u32>(&net, inbox.id()),
        [22],
        "the front token left its place at launch"
    );
    assert_eq!(
        net.count(out.id()),
        0,
        "nothing is produced until a call lands it"
    );
    assert_eq!(net.counts().landed, 0, "a launch is not a firing");
    assert_eq!(net.state_counter(), 1, "one event, one tick");
    assert_eq!(
        timeless(net.drain_events()),
        [Event::Launched {
            firing: FiringId::new(1),
            transition: double,
            launched_at: UNTIMED,
            tokens: Some(vec![take(0, inbox.id(), front)]),
            launch_value: petritype::control::Value::None,
            due_at: None,
            deadline_at: None,
            room_reserved: Vec::new(),
            left_behind: Vec::new(),
            times: None,
            amounts: vec![],
        }]
    );

    assert!(waited(&mut net, &firing).landed(), "it lands");
}

/// The transition function's return changes nothing in the net: its result
/// waits there until a call lands it.
#[test]
fn a_launched_transition_is_in_flight_until_it_lands() {
    let (told, ran) = mpsc::channel();
    let (mut net, double, _, _) = doubling_net_with(move || told.send(()).unwrap());

    let firing = net.fire(double).unwrap().expect("named");
    assert_eq!(net.in_flight(), [double]);
    assert!(net.is_in_flight(double));
    assert_eq!(
        info(&net, double),
        (true, true),
        "switched on, and in flight"
    );

    ran.recv_timeout(PATIENCE)
        .expect("the function runs on its own thread");
    assert!(
        net.is_in_flight(double),
        "running the function changes nothing in the net"
    );
    assert!(firing.outcome().is_none());

    assert!(waited(&mut net, &firing).landed());
    assert!(net.in_flight().is_empty());
    assert!(!net.is_in_flight(double));
    assert_eq!(info(&net, double), (true, false));
}

#[test]
fn an_in_flight_transition_is_not_enabled_but_stays_switched_on() {
    let gate = Gate::new();
    let held = gate.clone();
    let (mut net, double, inbox, _) = doubling_net_with(move || held.pass());
    net.put(inbox, 1);

    let firing = net.fire(double).unwrap().expect("named");

    assert!(
        !net.transition_status(double).unwrap().enabled,
        "its function is not in its slot, however full Inbox is"
    );
    assert!(net.enabled().is_empty());
    assert!(net.is_switched_on(double), "in flight is not switched off");
    assert_eq!(
        net.count(inbox.id()),
        1,
        "a token is waiting for the next firing"
    );
    assert_eq!(
        net.fire(None).unwrap(),
        None,
        "nothing can fire while its function is held"
    );

    gate.open();
    net.wait(&[firing]).unwrap();
    assert!(
        net.transition_status(double).unwrap().enabled,
        "and now it can fire again"
    );
}

#[test]
fn launching_a_transition_that_cannot_fire_is_an_error() {
    let gate = Gate::new();
    let held = gate.clone();
    let (mut net, double, _, _) = doubling_net_with(move || held.pass());

    let firing = net.fire(double).unwrap().expect("named");
    assert!(matches!(
        net.fire(double),
        Err(NetError::NotEnabled {
            transition,
            reason,
            ..
        }) if transition == double
            && *reason == NotEnabledReason::AutoConcurrencyReached { auto_concurrency: 1 }
    ));
    assert!(matches!(
        net.fire_with(double, Launch::WAIT),
        Err(NetError::NotEnabled { transition, .. }) if transition == double
    ));
    gate.open();
    net.wait(&[firing]).unwrap();

    // Empty input place, landed: not enabled for the ordinary reason.
    assert!(matches!(
        net.fire(double),
        Err(NetError::NotEnabled {
            reason,
            ..
        }) if *reason == NotEnabledReason::NoBinding
    ));
}

#[test]
fn launching_an_unknown_transition_is_an_error() {
    // The second transition of another net: an id this one-transition net has
    // never handed out, since ids are never reused within a net.
    let mut other = NetBuilder::new();
    let p = other.place::<u32>("P");
    other.transition("First", (), (p.named("p"),), || (1_u32,));
    let stranger = other
        .transition("Second", (), (p.named("p"),), || (2_u32,))
        .id();

    let (mut net, _, _, _) = doubling_net();
    net.record_events(true);
    assert!(matches!(
        net.fire(stranger),
        Err(NetError::UnknownTransition { transition }) if transition == stranger
    ));
    assert!(net.in_flight().is_empty());
    assert_eq!(net.drain_events().count(), 0, "the net was not touched");
}

/// A read lends its token where it lies: the token stays in its place, under
/// its id, from launch to landing.
#[test]
fn a_read_place_is_untouched_while_its_firing_is_in_flight() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let config = b.place::<Config>("Config");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [2]);
    b.seed(config, [Config { max_weight: 10.0 }]);
    let scale = b
        .transition(
            "Scale",
            (
                TakeArc::new(inbox).named("inbox"),
                ReadArc::new(config).named("config"),
            ),
            (out.named("out"),),
            |n: Lent<u32>, cfg: &Config| (*n * cfg.max_weight as u32,),
        )
        .id();
    let mut net = b.build().unwrap();
    let before = ids(&net, config.id());

    let firing = net.fire(scale).unwrap().expect("named");
    assert_eq!(net.count(inbox.id()), 0, "the taking arc consumed");
    assert_eq!(ids(&net, config.id()), before, "the reading arc did not");
    assert_eq!(
        values::<Config>(&net, config.id()),
        [Config { max_weight: 10.0 }]
    );

    net.wait(&[firing]).unwrap();
    assert_eq!(ids(&net, config.id()), before, "and still holds it");
    assert_eq!(values::<u32>(&net, out.id()), [20]);
}

// ----- landing -------------------------------------------------------------

#[test]
fn landing_writes_the_tokens_and_says_which() {
    let (mut net, double, _, out) = doubling_net();
    net.record_events(true);

    let firing = net.fire(double).unwrap().expect("named");
    net.drain_events().for_each(drop);

    let outcome = waited(&mut net, &firing);

    assert_eq!(values::<u32>(&net, out.id()), [42]);
    let produced = placed_in(&net, 0, out.id());
    assert!(
        matches!(&outcome, Outcome::Landed { produced: landed, note: None } if *landed == produced),
        "the outcome lists what landed: {outcome:?}"
    );
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [Event::Landed {
            firing: FiringId::new(1),
            transition: double,
            produced,
            note: None,
            amounts: vec![],
        }],
        "what landed, and not what was consumed: Launched said that"
    );
}

#[test]
fn landed_moves_at_landing_and_not_before_and_launched_at_launch() {
    let (told, ran) = mpsc::channel();
    let (mut net, double, _, _) = doubling_net_with(move || told.send(()).unwrap());

    let firing = net.fire(double).unwrap().expect("named");
    assert_eq!(net.counts().landed, 0, "launched");
    assert_eq!(net.counts().launched, 1, "launched");
    ran.recv_timeout(PATIENCE).expect("the function runs");
    assert_eq!(net.counts().landed, 0, "run, but nothing has landed");
    assert_eq!(net.counts().unended(), 1, "run, and still in flight");

    net.wait(&[firing]).unwrap();
    assert_eq!(net.counts().landed, 1, "a firing is one that finished");
    assert_eq!(net.counts().unended(), 0);
}

/// A firing lands once: waiting for it again answers at once with the same
/// outcome and changes nothing.
#[test]
fn a_transition_is_home_again_after_it_lands() {
    let (mut net, double, inbox, out) = doubling_net();
    net.put(inbox, 1);
    net.record_events(true);

    let firing = net.fire(double).unwrap().expect("named");
    assert!(waited(&mut net, &firing).landed());
    net.drain_events().for_each(drop);
    let state = net.state_counter();
    assert!(waited(&mut net, &firing).landed(), "the same outcome");
    assert_eq!(net.state_counter(), state, "nothing changed");
    assert_eq!(net.drain_events().count(), 0);
    assert_eq!(net.count(out.id()), 1, "landed once");

    assert!(!net.is_in_flight(double));
    assert!(net.transition_status(double).unwrap().enabled);
    let again = net.fire(double).unwrap().expect("enabled again");
    assert_eq!(again.transition(), double);
    assert_ne!(again, firing, "another firing");
    net.wait(&[again]).unwrap();
}

// ----- the transition function's failure -----------------------------------

/// A net whose `Fussy` refuses 1 and passes 2 on, both in its port `Inbox`.
fn fussy_net() -> (Net, TransitionId, PlaceRef<u32>, PlaceRef<u32>) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 2]);
    b.port(inbox);
    let fussy = b
        .transition(
            "Fussy",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |n: Lent<u32>| -> Result<(u32,), Refused> {
                if *n == 1 { Err(Refused) } else { Ok((*n,)) }
            },
        )
        .id();
    (b.build().unwrap(), fussy, inbox, out)
}

/// A transition function's failure is its firing's outcome, set when the
/// firing lands, not an error of the call that launched it.
#[test]
fn a_failing_transition_function_is_reported_when_its_firing_lands() {
    let (mut net, fussy, inbox, out) = fussy_net();
    net.record_events(true);
    let refused = ids(&net, inbox.id())[0];

    let firing = net
        .fire(fussy)
        .expect("a launch, not a failure")
        .expect("named");
    net.drain_events().for_each(drop);

    match waited(&mut net, &firing) {
        Outcome::Failed(failure) => {
            assert_eq!(failure.transition, fussy);
            assert_eq!(failure.firing, firing.id());
            assert_eq!(failure.kind, FailureKind::TransitionFunction);
            assert_eq!(failure.error.to_string(), "refused");
        }
        other => panic!("expected a failure, got {other:?}"),
    }

    assert_eq!(net.count(inbox.id()), 2, "the token is back");
    assert_eq!(net.count(out.id()), 0, "nothing was landed");
    assert_eq!(net.counts().landed, 0, "a failure is not a firing");
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [Event::Failed {
            firing: FiringId::new(1),
            transition: fussy,
            kind: FailureKind::TransitionFunction,
            error: "refused".to_owned(),
            put_back: vec![placed(0, inbox.id(), refused)],
            abandoned: false,
            amounts: vec![],
        }],
        "Failed and not Landed"
    );

    // The transition function came home on the failing path too, so with
    // the refused token taken away the next one fires.
    assert!(!net.is_in_flight(fussy));
    net.remove(inbox.id(), refused).unwrap();
    let firing = net.fire(fussy).unwrap().expect("named");
    assert!(
        waited(&mut net, &firing).landed(),
        "the second token is acceptable"
    );
    assert_eq!(values::<u32>(&net, out.id()), [2]);
    assert_eq!(net.counts().landed, 1);
}

// ----- reading firings -----------------------------------------------------

/// A read arc leaves its token in its place and the firing holds a share of
/// it, so its transition function runs in flight like any other, on a
/// thread of its own, and the token read stays where it was, under its id.
#[test]
fn a_reading_transition_runs_its_function_in_flight() {
    let ran = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&ran);
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let ticks = b.place::<u32>("Ticks");
    let live = b.place::<u32>("Live");
    let sums = b.place::<u32>("Sums");
    b.seed(ticks, [5]);
    b.seed(live, [10]);
    let bump = b
        .transition(
            "Bump",
            (
                TakeArc::new(ticks).named("ticks"),
                ReadArc::new(live).named("live"),
            ),
            (sums.named("sums"),),
            move |tick: Lent<u32>, live: &u32| {
                held.pass();
                counter.fetch_add(1, Ordering::SeqCst);
                (*live + *tick,)
            },
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let returns = Returns::of(&mut net);
    let lent = ids(&net, live.id());
    let tick = ids(&net, ticks.id())[0];

    let firing = net.fire(bump).unwrap().expect("named");

    assert_eq!(info(&net, bump), (true, true), "switched on, and in flight");
    assert_eq!(
        ran.load(Ordering::SeqCst),
        0,
        "the function waits at its gate on its own thread"
    );
    assert_eq!(ids(&net, live.id()), lent, "the token read stays");

    gate.open();
    returns.next();
    assert_eq!(ran.load(Ordering::SeqCst), 1, "the function ran");
    assert_eq!(net.count(sums.id()), 0, "its output waits for the landing");
    assert!(waited(&mut net, &firing).landed());

    assert_eq!(
        ids(&net, live.id()),
        lent,
        "the token read is where it was, under its id"
    );
    assert_eq!(values::<u32>(&net, live.id()), [10]);
    assert_eq!(values::<u32>(&net, sums.id()), [15]);
    let produced = placed_in(&net, 0, sums.id());
    let firing = FiringId::new(1);
    assert_eq!(
        timeless(net.drain_events()),
        [
            Event::Launched {
                firing,
                transition: bump,
                launched_at: UNTIMED,
                tokens: Some(vec![take(0, ticks.id(), tick), read(1, live.id(), lent[0])]),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
                amounts: vec![],
            },
            Event::Landed {
                firing,
                transition: bump,
                produced,
                note: None,
                amounts: vec![],
            },
        ],
        "Launched, then the event that ends the firing"
    );
}

// ----- conflict resolution -------------------------------------------------

#[test]
fn taking_the_tokens_at_launch_is_what_resolves_a_conflict() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let left = b.place::<u32>("Left");
    let right = b.place::<u32>("Right");
    b.seed(inbox, [1]);
    let first = b
        .transition(
            "First",
            (TakeArc::new(inbox).named("inbox"),),
            (left.named("left").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let second = b
        .transition(
            "Second",
            (TakeArc::new(inbox).named("inbox"),),
            (right.named("right").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(net.enabled(), [first, second], "both want the one token");

    let firing = net.fire(first).unwrap().expect("named");

    assert!(
        net.enabled().is_empty(),
        "the token is airborne, so the peer has nothing to take"
    );
    assert!(!net.transition_status(second).unwrap().enabled);
    assert!(matches!(
        net.fire(second),
        Err(NetError::NotEnabled {
            transition,
            reason,
            ..
        }) if transition == second && *reason == NotEnabledReason::NoBinding
    ));

    net.wait(&[firing]).unwrap();
    assert_eq!(values::<u32>(&net, left.id()), [1]);
    assert_eq!(net.count(right.id()), 0, "one token, one firing");
}

// ----- off the thread ------------------------------------------------------

/// A `Firing` and its `Outcome` are `Send`, for a program to hand to
/// another thread. A static assertion: the property is checked when this
/// file compiles.
#[test]
fn a_firing_and_its_outcome_can_cross_threads() {
    const fn assert_send<T: Send>() {}
    assert_send::<Firing>();
    assert_send::<Outcome>();
}

/// Each transition function waits for the other two. If the three ran one
/// after another this would never return, so reaching the end is the proof
/// that they overlapped; `peak` says so in an assertion as well. The
/// thread limit applies to every launch, so the fires ask for three: at a
/// limit of two, the third is refused while the other two functions wait,
/// and takes nothing.
#[test]
fn three_firings_run_at_the_same_time_on_three_threads() {
    let gate = Arc::new(Barrier::new(3));
    let live = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let (told, returning) = mpsc::channel();

    let mut b = NetBuilder::new();
    let out = b.place::<u32>("Out");
    let mut launched = Vec::new();
    for n in 1..=3_u32 {
        let inbox = b.place::<u32>(format!("Inbox {n}"));
        b.seed(inbox, [n]);
        let gate = Arc::clone(&gate);
        let live = Arc::clone(&live);
        let peak = Arc::clone(&peak);
        let told = told.clone();
        launched.push(
            b.transition(
                format!("Work {n}"),
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out"),),
                move |n: Lent<u32>| {
                    let inside = live.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(inside, Ordering::SeqCst);
                    gate.wait();
                    live.fetch_sub(1, Ordering::SeqCst);
                    told.send(()).unwrap();
                    (*n * 10,)
                },
            )
            .id(),
        );
    }
    let mut net = b.build().expect("three independent transitions");

    // Every token leaves its place at its launch, each transition function
    // on a thread of its own.
    let limited = |threads| Launch {
        threads: NonZeroUsize::new(threads),
        wait: false,
    };
    let mut firings: Vec<Firing> = launched[..2]
        .iter()
        .map(|&t| net.fire_with(t, limited(3)).unwrap().expect("named"))
        .collect();
    match net.fire_with(launched[2], limited(2)) {
        Err(NetError::WaitingForThread(waiting)) => {
            assert_eq!(waiting.transition, launched[2]);
            assert_eq!(waiting.limit.get(), 2);
            assert_eq!(
                waiting.in_use.values().sum::<u64>(),
                2,
                "two functions wait"
            );
        }
        other => panic!("a thread limit of two is reached: {other:?}"),
    }
    assert_eq!(
        net.in_flight(),
        launched[..2],
        "the refused fire took nothing"
    );
    firings.push(
        net.fire_with(launched[2], limited(3))
            .unwrap()
            .expect("named"),
    );
    assert_eq!(net.in_flight(), launched, "all three are airborne");
    assert!(net.enabled().is_empty());

    for _ in 0..3 {
        returning
            .recv_timeout(PATIENCE)
            .expect("each function passes the barrier");
    }
    assert_eq!(peak.load(Ordering::SeqCst), 3, "three functions at once");
    assert_eq!(
        net.in_flight(),
        launched,
        "the functions have run, but nothing has landed: the net changes only in a call"
    );

    net.wait(&firings).unwrap();

    assert!(net.in_flight().is_empty());
    assert_eq!(net.counts().landed, 3);
    let mut landed = values::<u32>(&net, out.id());
    landed.sort_unstable();
    assert_eq!(landed, [10, 20, 30], "all three landed, in some order");
}

// ----- a step that waits logs the same events -------------------------------

#[test]
fn step_reports_one_firing_as_launched_then_landed() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let ticks = b.place::<u32>("Ticks");
    let live = b.place::<u32>("Live");
    let out = b.place::<u32>("Out");
    let sums = b.place::<u32>("Sums");
    b.seed(inbox, [21]);
    b.seed(ticks, [5]);
    b.seed(live, [10]);
    let double = b
        .transition(
            "Double",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |n: Lent<u32>| (*n * 2,),
        )
        .priority(1.0)
        .id();
    let bump = b
        .transition(
            "Bump",
            (
                TakeArc::new(ticks).named("ticks"),
                ReadArc::new(live).named("live"),
            ),
            (sums.named("sums"),),
            |tick: Lent<u32>, live: &u32| (*live + *tick,),
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let front = ids(&net, inbox.id())[0];
    let tick = ids(&net, ticks.id())[0];
    let lent = ids(&net, live.id())[0];

    // A transition that takes, the higher alone in the step, which waits
    // for it.
    let stepped = net.step_with(Launch::WAIT).expect("a step");
    let fired: Vec<TransitionId> = stepped.iter().map(Firing::transition).collect();
    assert_eq!(fired, [double]);
    assert!(net.in_flight().is_empty(), "the step waited for its firing");
    let produced = placed_in(&net, 0, out.id());
    let firing = FiringId::new(1);
    assert_eq!(
        timeless(net.drain_events()),
        [
            Event::Launched {
                firing,
                transition: double,
                launched_at: UNTIMED,
                tokens: Some(vec![take(0, inbox.id(), front)]),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
                amounts: vec![],
            },
            Event::Landed {
                firing,
                transition: double,
                produced,
                note: None,
                amounts: vec![],
            },
        ],
        "Launched and Landed, as any firing logs them"
    );

    // And one that reads, which a step fires the same way.
    let stepped = net.step_with(Launch::WAIT).expect("a step");
    let fired: Vec<TransitionId> = stepped.iter().map(Firing::transition).collect();
    assert_eq!(fired, [bump]);
    assert_eq!(values::<u32>(&net, live.id()), [10], "read, not taken");
    assert_eq!(values::<u32>(&net, sums.id()), [15]);
    let produced = placed_in(&net, 0, sums.id());
    let firing = FiringId::new(2);
    assert_eq!(
        timeless(net.drain_events()),
        [
            Event::Launched {
                firing,
                transition: bump,
                launched_at: UNTIMED,
                tokens: Some(vec![take(0, ticks.id(), tick), read(1, live.id(), lent)]),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
                amounts: vec![],
            },
            Event::Landed {
                firing,
                transition: bump,
                produced,
                note: None,
                amounts: vec![],
            },
        ]
    );
    assert_eq!(net.counts().landed, 2);
}

// ----- the other two output forms, launched and landed ---------------------

/// The coloured balls, seeded with one paint of each colour.
fn balls_net() -> (Net, TransitionId, [PlaceId; 3]) {
    let mut b = NetBuilder::new();
    let paint = b.place::<String>("Paint");
    let red = b.place::<Ball>("Red");
    let blue = b.place::<Ball>("Blue");
    let other = b.place::<Ball>("Other");
    b.seed(
        paint,
        [
            String::from("red"),
            String::from("blue"),
            String::from("green"),
        ],
    );
    let arcs = (
        red.named("red").at_most(1),
        blue.named("blue").at_most(1),
        other.named("other").at_most(1),
    );
    let (to_red, to_blue, to_other) = (arcs.0.arc_ref(), arcs.1.arc_ref(), arcs.2.arc_ref());
    let make = b
        .transition(
            "Make a Ball",
            (TakeArc::new(paint).named("paint"),),
            arcs,
            (|color: Lent<String>| Ball {
                color: (*color).clone(),
            })
            .placement_function("by_colour", move |ball: Ball| {
                let arc = match ball.color.as_str() {
                    "red" => &to_red,
                    "blue" => &to_blue,
                    _ => &to_other,
                };
                Placement::new().along(arc, ball)
            }),
        )
        .id();
    let net = b.build().expect("a placement needs no routing table");
    (net, make, [red.id(), blue.id(), other.id()])
}

#[test]
fn a_placement_lands_where_it_says_through_launch_and_land() {
    let (mut split, make, places) = balls_net();
    let (mut sequential, _, _) = balls_net();

    for _ in 0..3 {
        let firing = split.fire(make).unwrap().expect("named");
        split.wait(&[firing]).expect("its own net");
        assert_eq!(
            sequential.step_one().expect("this function cannot fail"),
            Some(make)
        );
    }

    for place in places {
        assert_eq!(
            values::<Ball>(&split, place),
            values::<Ball>(&sequential, place),
            "the same balls in the same places, whichever path fired them"
        );
    }
    assert_eq!(
        values::<Ball>(&split, places[0]),
        [Ball {
            color: String::from("red")
        }]
    );
    assert_eq!(split.counts().landed, sequential.counts().landed);
}

/// The routed form: no arc is named and no position is counted, so the payload's
/// own type picks its arc, which landing does exactly as `step` does.
fn sorting_net() -> (Net, TransitionId, [PlaceId; 2]) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let small = b.place::<Small>("Small");
    let large = b.place::<Large>("Large");
    b.seed(inbox, [1, 100]);
    let sort = b
        .transition(
            "Sort",
            (TakeArc::new(inbox).named("inbox"),),
            (
                small.named("small").at_most(1),
                large.named("large").at_most(1),
            ),
            |n: Lent<u32>| {
                if *n < 10 {
                    Sorted::Small(Small(*n))
                } else {
                    Sorted::Large(Large(*n))
                }
            },
        )
        .id();
    let net = b.build().expect("one output place per payload type");
    (net, sort, [small.id(), large.id()])
}

#[test]
fn a_routed_transition_function_lands_by_type_through_launch_and_land() {
    let (mut split, sort, places) = sorting_net();
    let (mut sequential, _, _) = sorting_net();

    for _ in 0..2 {
        let firing = split.fire(sort).unwrap().expect("named");
        split.wait(&[firing]).expect("its own net");
        assert_eq!(
            sequential.step_one().expect("this function cannot fail"),
            Some(sort)
        );
    }

    assert_eq!(values::<Small>(&split, places[0]), [Small(1)]);
    assert_eq!(values::<Large>(&split, places[1]), [Large(100)]);
    assert_eq!(
        values::<Small>(&split, places[0]),
        values::<Small>(&sequential, places[0])
    );
    assert_eq!(
        values::<Large>(&split, places[1]),
        values::<Large>(&sequential, places[1])
    );
}
