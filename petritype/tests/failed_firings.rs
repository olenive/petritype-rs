//! What a firing does when it goes wrong.
//!
//! Three properties, in the order they arrive. A transition function that
//! panics fails its firing instead of unwinding out of it, wherever its
//! function happened to run. A failed firing is reported, once, as an
//! `Event::Failed` naming the tokens it took, and as its firing's outcome,
//! not as an error of the call that launched it. And those tokens come
//! back, each where it was among the others of its place, with its id,
//! since the function was only lent them: a failed firing is undone rather
//! than merely recorded, and nothing is cloned for it.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use petritype::{
    Does, Event, FailureKind, FiringFailed, FiringId, InputToken, Lent, Net, NetBuilder, NetError,
    Outcome, Panicked, PassOn, PlaceId, PlacedToken, Placement, PlacementError, PlacementFunction,
    ReadArc, ResetArc, TakeArc, TokenId, TransitionId, Waited,
};

use crate::support;
use support::{UNTIMED, Waiting, timeless};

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

/// A token that cannot be cloned, for the places that give the ability up.
#[derive(Debug)]
struct Handle(u32);

/// A token that counts its own clones, so a test can say exactly how many
/// were taken and on whose behalf.
#[derive(Debug)]
struct Counted {
    value: u32,
    clones: Arc<AtomicUsize>,
}

impl Clone for Counted {
    fn clone(&self) -> Counted {
        self.clones.fetch_add(1, Ordering::SeqCst);
        Counted {
            value: self.value,
            clones: Arc::clone(&self.clones),
        }
    }
}

/// Waits for `firing` of `net`: how it failed, `why` it was to.
fn failed(net: &mut Net, firing: petritype::Firing, why: &str) -> FiringFailed {
    match net.wait(&[firing]).expect("its own net").remove(0) {
        Waited::Ended(Outcome::Failed(failed)) => failed,
        other => panic!("{why}, but it ended so: {other:?}"),
    }
}

/// Fires the net's own choice and waits for it: how it failed, `why` it
/// was to. The launch is not refused: a failure is the firing's outcome.
fn fails(net: &mut Net, why: &str) -> FiringFailed {
    let firing = net
        .fire(None)
        .expect("a launch, not a failure")
        .expect("something fires");
    failed(net, firing, why)
}

/// Fires `transition` and waits for it: how it failed, `why` it was to.
fn fire_fails(net: &mut Net, transition: TransitionId, why: &str) -> FiringFailed {
    let firing = net
        .fire(transition)
        .expect("a launch, not a failure")
        .expect("named");
    failed(net, firing, why)
}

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

/// The values of a place of [`Counted`] tokens, read without cloning one.
fn counted(net: &Net, place: PlaceId) -> Vec<u32> {
    net.tokens(place)
        .map(|(_, value)| {
            value
                .downcast_ref::<Counted>()
                .expect("the place holds Counted")
                .value
        })
        .collect()
}

/// Every token of a place as `(place, token)` pairs, which is the whole of
/// what "the same tokens, in the same order" means to a place a failed
/// firing put its tokens back into.
fn pairs(net: &Net, place: PlaceId) -> Vec<(PlaceId, TokenId)> {
    net.tokens(place).map(|(id, _)| (place, id)).collect()
}

/// `pairs` as the input arc `arc` takes or reads them.
fn inputs(arc: usize, does: Does, pairs: &[(PlaceId, TokenId)]) -> Vec<InputToken> {
    pairs
        .iter()
        .map(|&(place, id)| InputToken {
            arc,
            place,
            id,
            does,
        })
        .collect()
}

/// `pairs` as the arc `arc` placed them: put back by an input arc, or
/// produced by an output arc.
fn placed(arc: usize, pairs: &[(PlaceId, TokenId)]) -> Vec<PlacedToken> {
    pairs
        .iter()
        .map(|&(place, id)| PlacedToken { arc, place, id })
        .collect()
}

// ----- a panicking transition function -------------------------------------

#[test]
fn a_panicking_transition_function_fails_its_firing_and_comes_home() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.port(inbox);
    b.seed(inbox, [1]);
    let boom = b
        .transition(
            "Boom",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| {
                if *n == 1 {
                    panic!("boom");
                }
                (n.pass_on(),)
            },
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let consumed = pairs(&net, inbox.id());

    let failure = fails(&mut net, "the function panicked");

    assert_eq!(failure.transition, boom);
    assert_eq!(failure.error.to_string(), "panicked: boom");
    assert_eq!(
        failure
            .error
            .downcast_ref::<Panicked>()
            .expect("a caught panic, not some other failure")
            .message,
        "boom",
        "the payload, without the prefix the Display adds",
    );
    assert!(failure.to_string().ends_with("failed: panicked: boom"));

    assert_eq!(
        pairs(&net, inbox.id()),
        consumed,
        "the token is back, with its id"
    );
    assert_eq!(net.count(out.id()), 0, "nothing was landed");
    assert_eq!(net.counts().landed, 0, "a failure is not a firing");
    let firing = FiringId::new(1);
    assert_eq!(
        timeless(net.drain_events()),
        [
            Event::Launched {
                firing,
                transition: boom,
                launched_at: UNTIMED,
                tokens: Some(inputs(0, Does::Take, &consumed)),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
                amounts: vec![],
            },
            Event::Failed {
                firing,
                transition: boom,
                kind: FailureKind::TransitionFunction,
                error: String::from("panicked: boom"),
                put_back: placed(0, &consumed),
                abandoned: false,
                amounts: vec![],
            },
        ],
    );

    // The transition function came home despite the panic, so the next
    // token fires it.
    assert!(!net.is_in_flight(boom), "not stranded in flight");
    net.set_tokens(inbox, [2]);
    assert_eq!(
        net.step_one().expect("the second token is fine"),
        Some(boom)
    );
    assert_eq!(values::<u32>(&net, out.id()), [2]);
    assert_eq!(net.counts().landed, 1);
}

/// A transition function that reads and panics fails its firing as any
/// function does, and its share of the token it read goes back as the
/// firing lands.
#[test]
fn a_reading_transition_function_that_panics_fails_its_firing() {
    let mut b = NetBuilder::new();
    b.exposed();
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
            |tick: Lent<u32>, live: &u32| {
                let sum = *live + *tick;
                if sum > 0 {
                    panic!("boom");
                }
                (sum,)
            },
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let read = pairs(&net, live.id());
    let consumed = pairs(&net, ticks.id());

    let failure = fails(&mut net, "the function panicked");

    assert_eq!(failure.transition, bump);
    assert_eq!(failure.error.to_string(), "panicked: boom");
    assert_eq!(values::<u32>(&net, live.id()), [10]);
    assert_eq!(pairs(&net, live.id()), read, "the token read never moved");
    assert_eq!(pairs(&net, ticks.id()), consumed, "the taken token is back");
    assert_eq!(net.count(sums.id()), 0, "nothing was landed");
    assert_eq!(net.counts().landed, 0);
    let firing = FiringId::new(1);
    assert_eq!(
        timeless(net.drain_events()),
        [
            Event::Launched {
                firing,
                transition: bump,
                launched_at: UNTIMED,
                tokens: Some(
                    [
                        inputs(0, Does::Take, &consumed),
                        inputs(1, Does::Read, &read)
                    ]
                    .concat()
                ),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
                amounts: vec![],
            },
            Event::Failed {
                firing,
                transition: bump,
                kind: FailureKind::TransitionFunction,
                error: String::from("panicked: boom"),
                put_back: placed(0, &consumed),
                abandoned: false,
                amounts: vec![],
            },
        ],
        "a read takes nothing, so only the taken token is put back",
    );
    assert!(!net.is_in_flight(bump));

    // The token is read until the panicked firing lands, whether its
    // transition function has returned or not, and free then.
    let lamp = read[0].1;
    let firing = net.fire(bump).unwrap().expect("named");
    assert!(matches!(
        net.remove(live.id(), lamp),
        Err(NetError::BeingRead { .. })
    ));
    let failure = failed(&mut net, firing, "the function panicked");
    assert!(
        failure.error.downcast_ref::<Panicked>().is_some(),
        "the panic is caught in flight"
    );
    net.remove(live.id(), lamp).expect("the share went back");
}

/// A transition function that panics on the thread its launch started for
/// it fails its firing there: the thread catches the panic and hands the
/// failure home, and the transition is not stranded in flight.
#[test]
fn a_panic_on_a_worker_thread_kills_neither_the_thread_nor_the_transition() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    let boom = b
        .transition(
            "Boom",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |n: Lent<u32>| -> (u32,) {
                panic!("boom {n}");
            },
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let consumed = pairs(&net, inbox.id());

    let firing = net
        .fire(boom)
        .expect("a launch, not a failure")
        .expect("named");
    assert_eq!(net.in_flight(), [boom], "still airborne until landed");
    net.drain_events().for_each(drop);

    let failure = failed(&mut net, firing, "the panic became a failure");
    assert_eq!(failure.transition, boom);
    assert_eq!(failure.error.to_string(), "panicked: boom 1");
    assert!(failure.error.downcast_ref::<Panicked>().is_some());

    assert!(net.in_flight().is_empty(), "the function came home");
    assert_eq!(net.counts().landed, 0);
    assert_eq!(
        net.drain_events().collect::<Vec<_>>(),
        [Event::Failed {
            firing: FiringId::new(1),
            transition: boom,
            kind: FailureKind::TransitionFunction,
            error: String::from("panicked: boom 1"),
            put_back: placed(0, &consumed),
            abandoned: false,
            amounts: vec![],
        }],
        "Failed and not Landed",
    );
}

#[test]
fn a_formatted_panic_message_reaches_the_failure() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [7]);
    // A formatted message is a `String` payload, where a literal one is a
    // `&'static str`: both have text to read.
    b.transition(
        "Boom",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out"),),
        |n: Lent<u32>| -> (u32,) {
            panic!("boom {n}");
        },
    );
    let mut net = b.build().unwrap();

    let failure = fails(&mut net, "the function panicked");

    assert_eq!(
        failure
            .error
            .downcast_ref::<Panicked>()
            .expect("a caught panic")
            .message,
        "boom 7",
    );
}

#[test]
fn a_panic_payload_that_is_not_a_string_still_makes_a_message() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1]);
    b.transition(
        "Boom",
        (TakeArc::new(inbox).named("inbox"),),
        (out.named("out"),),
        |_n: Lent<u32>| -> (u32,) {
            std::panic::panic_any(42_u32);
        },
    );
    let mut net = b.build().unwrap();

    let failure = fails(&mut net, "the function panicked");

    assert_eq!(
        failure
            .error
            .downcast_ref::<Panicked>()
            .expect("a caught panic")
            .message,
        "panic payload of unknown type",
        "an erased payload has no text, and Any cannot name its type either",
    );
    assert_eq!(
        failure.error.to_string(),
        "panicked: panic payload of unknown type",
    );
}

// ----- the tokens a failed firing took ------------------------------------

#[test]
fn a_failed_firing_has_every_token_back_where_it_was_with_its_id() {
    let mut b = NetBuilder::new();
    let jobs = b.place::<u32>("Jobs");
    let batch = b.place::<u32>("Batch");
    let out = b.place::<u32>("Out");
    b.seed(jobs, [1, 2]);
    b.seed(batch, [10, 20, 30]);
    let work = b
        .transition(
            "Work",
            (
                TakeArc::new(jobs).named("jobs"),
                ResetArc::new(batch).at_least(1).named("batch"),
            ),
            (out.named("out"),),
            |job: Lent<u32>, batch: Vec<Lent<u32>>| -> Result<(u32,), Refused> {
                let _ = (job, batch);
                Err(Refused)
            },
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let before_jobs = pairs(&net, jobs.id());
    let before_batch = pairs(&net, batch.id());
    // One arc takes the front token, the other takes the lot.
    let failed = |firing: u64| {
        let firing = FiringId::new(firing);
        [
            Event::Launched {
                firing,
                transition: work,
                launched_at: UNTIMED,
                tokens: Some(
                    [
                        inputs(0, Does::Take, &before_jobs[..1]),
                        inputs(1, Does::Take, &before_batch),
                    ]
                    .concat(),
                ),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
                amounts: vec![],
            },
            Event::Failed {
                firing,
                transition: work,
                kind: FailureKind::TransitionFunction,
                error: String::from("refused"),
                put_back: [placed(0, &before_jobs[..1]), placed(1, &before_batch)].concat(),
                abandoned: false,
                amounts: vec![],
            },
        ]
    };

    let failure = fails(&mut net, "the function refuses");

    assert_eq!(failure.transition, work);
    assert_eq!(failure.error.to_string(), "refused");

    assert_eq!(
        pairs(&net, jobs.id()),
        before_jobs,
        "the taken token is back in front of the one it was taken before",
    );
    assert_eq!(
        pairs(&net, batch.id()),
        before_batch,
        "the whole batch, in order"
    );
    assert_eq!(
        values::<u32>(&net, jobs.id()),
        [1, 2],
        "and they are the same values"
    );
    assert_eq!(values::<u32>(&net, batch.id()), [10, 20, 30]);
    assert_eq!(net.count(out.id()), 0, "nothing was landed");
    assert_eq!(net.counts().landed, 0, "a failure is not a firing");
    assert_eq!(
        timeless(net.drain_events()),
        failed(1),
        "the tokens are named as taken, and are back in their places",
    );

    // Undone, not recorded: the net is exactly where it was, so the same
    // firing happens again and fails again.
    fails(&mut net, "and again, with the same tokens");
    assert_eq!(pairs(&net, jobs.id()), before_jobs);
    assert_eq!(pairs(&net, batch.id()), before_batch);
    assert_eq!(timeless(net.drain_events()), failed(2));
}

#[test]
fn a_firing_whose_transition_function_panicked_has_its_tokens_back() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 2]);
    let boom = b
        .transition(
            "Boom",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |_n: Lent<u32>| -> (u32,) {
                panic!("boom");
            },
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let before = pairs(&net, inbox.id());

    let failure = fails(&mut net, "the function panicked");

    assert!(failure.error.downcast_ref::<Panicked>().is_some());
    assert_eq!(
        pairs(&net, inbox.id()),
        before,
        "both tokens, ids and order"
    );
    assert_eq!(values::<u32>(&net, inbox.id()), [1, 2]);
    let firing = FiringId::new(1);
    assert_eq!(
        timeless(net.drain_events()),
        [
            Event::Launched {
                firing,
                transition: boom,
                launched_at: UNTIMED,
                tokens: Some(inputs(0, Does::Take, &before[..1])),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
                amounts: vec![],
            },
            Event::Failed {
                firing,
                transition: boom,
                kind: FailureKind::TransitionFunction,
                error: String::from("panicked: boom"),
                put_back: placed(0, &before[..1]),
                abandoned: false,
                amounts: vec![],
            },
        ],
    );
}

#[test]
fn a_firing_that_named_an_arc_it_may_not_send_along_has_its_tokens_back() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    // Declared in the net, but no output arc of the transition below goes
    // there.
    let elsewhere = b.place::<u32>("Elsewhere");
    let to_elsewhere = elsewhere.named("elsewhere").arc_ref();
    b.seed(inbox, [1, 2]);
    let make = b
        .transition(
            "Make",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            (|n: Lent<u32>| n.pass_on()).placement_function("astray", move |n: PassOn<u32>| {
                Placement::new().along(&to_elsewhere, n)
            }),
        )
        .id();
    let mut net = b.build().expect("a placement needs no routing table");
    net.record_events(true);
    let before = pairs(&net, inbox.id());

    let failure = fails(&mut net, "the pair names an arc it may not");

    assert!(matches!(
        failure.error.downcast_ref::<PlacementError>(),
        Some(PlacementError::NotAnOutputArc { transition, place, .. })
            if *transition == make && *place == elsewhere.id()
    ));
    assert_eq!(
        pairs(&net, inbox.id()),
        before,
        "the token is back, with its id"
    );
    assert_eq!(net.count(out.id()), 0, "and nothing was written anywhere");
    assert_eq!(net.count(elsewhere.id()), 0);
    let events: Vec<Event> = net.drain_events().collect();
    assert!(
        matches!(
            &events[..],
            [
                Event::Launched { .. },
                Event::Failed {
                    kind: FailureKind::Unplaced,
                    ..
                }
            ]
        ),
        "the function returned, and its result could not be placed: {events:?}"
    );
}

/// A read lends its token where it lies, so a failure leaves its place as
/// it was, and clones nothing, however often the firing is retried.
#[test]
fn a_read_place_is_untouched_by_a_failure() {
    let clones = Arc::new(AtomicUsize::new(0));
    let mut b = NetBuilder::new();
    let jobs = b.place::<u32>("Jobs");
    let config = b.place::<Counted>("Config");
    let out = b.place::<u32>("Out");
    b.seed(jobs, [1]);
    b.seed(
        config,
        [Counted {
            value: 100,
            clones: Arc::clone(&clones),
        }],
    );
    let work = b
        .transition(
            "Work",
            (
                TakeArc::new(jobs).named("jobs"),
                ReadArc::new(config).named("config"),
            ),
            (out.named("out"),),
            |job: Lent<u32>, limit: &Counted| -> Result<(u32,), Refused> {
                let _ = (job, limit);
                Err(Refused)
            },
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let before_jobs = pairs(&net, jobs.id());
    let before_config = pairs(&net, config.id());

    fails(&mut net, "the function refuses");

    assert_eq!(
        pairs(&net, jobs.id()),
        before_jobs,
        "the taken token is back"
    );
    assert_eq!(
        pairs(&net, config.id()),
        before_config,
        "the read place never lost a token, so it gains nothing either",
    );
    assert_eq!(counted(&net, config.id()), [100]);
    let firing = FiringId::new(1);
    assert_eq!(
        timeless(net.drain_events()),
        [
            Event::Launched {
                firing,
                transition: work,
                launched_at: UNTIMED,
                tokens: Some(
                    [
                        inputs(0, Does::Take, &before_jobs),
                        inputs(1, Does::Read, &before_config),
                    ]
                    .concat()
                ),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
                amounts: vec![],
            },
            Event::Failed {
                firing,
                transition: work,
                kind: FailureKind::TransitionFunction,
                error: String::from("refused"),
                put_back: placed(0, &before_jobs),
                abandoned: false,
                amounts: vec![],
            },
        ],
        "a read takes nothing, so it is not put back either",
    );

    fails(&mut net, "the same firing, the same refusal");
    assert_eq!(pairs(&net, config.id()), before_config);
    assert_eq!(clones.load(Ordering::SeqCst), 0, "no clone, ever");
}

#[test]
fn a_firing_that_stands_reports_nothing_extra() {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [21]);
    let double = b
        .transition(
            "Double",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            |n: Lent<u32>| -> Result<(u32,), Refused> { Ok((*n * 2,)) },
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let consumed = pairs(&net, inbox.id());

    assert_eq!(
        net.step_one().expect("this function succeeds"),
        Some(double)
    );

    assert_eq!(
        net.count(inbox.id()),
        0,
        "a successful firing uses its token up"
    );
    assert_eq!(values::<u32>(&net, out.id()), [42]);
    assert_eq!(net.counts().landed, 1);
    let produced = pairs(&net, out.id());
    assert!(
        produced[0].1 > consumed[0].1,
        "the produced token is a new token with a fresh id",
    );
    let firing = FiringId::new(1);
    assert_eq!(
        timeless(net.drain_events()),
        [
            Event::Launched {
                firing,
                transition: double,
                launched_at: UNTIMED,
                tokens: Some(inputs(0, Does::Take, &consumed)),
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
                produced: placed(0, &produced),
                note: None,
                amounts: vec![],
            },
        ],
        "one Launched and one Landed",
    );
}

// ----- what a failure costs ------------------------------------------------

/// The engine keeps what a firing took and lends it to the transition
/// function, so a failure has its tokens back without a clone, however
/// often it happens.
#[test]
fn a_failed_firing_clones_nothing() {
    let clones = Arc::new(AtomicUsize::new(0));
    let mut b = NetBuilder::new();
    let jobs = b.place::<Counted>("Jobs");
    let batch = b.place::<Counted>("Batch");
    let out = b.place::<u32>("Out");
    let token = |value: u32| Counted {
        value,
        clones: Arc::clone(&clones),
    };
    b.seed(jobs, [token(1), token(2)]);
    b.seed(batch, [token(10), token(20), token(30)]);
    b.transition(
        "Work",
        (
            TakeArc::new(jobs).named("jobs"),
            ResetArc::new(batch).at_least(1).named("batch"),
        ),
        (out.named("out"),),
        |job: Lent<Counted>, batch: Vec<Lent<Counted>>| -> Result<(u32,), Refused> {
            let _ = (job, batch);
            Err(Refused)
        },
    );
    let mut net = b.build().unwrap();
    assert_eq!(clones.load(Ordering::SeqCst), 0, "seeding clones nothing");

    fails(&mut net, "the function refuses");
    fails(&mut net, "and again");

    assert_eq!(clones.load(Ordering::SeqCst), 0, "no clone, ever");
    assert_eq!(
        counted(&net, jobs.id()),
        [1, 2],
        "and they are the values that were there"
    );
    assert_eq!(counted(&net, batch.id()), [10, 20, 30]);
}

/// A place that cannot clone its tokens is taken from like any other, and
/// a failed firing has its tokens back all the same: the engine kept them.
#[test]
fn a_take_of_a_place_that_cannot_clone_has_its_tokens_back_after_a_failure() {
    let mut b = NetBuilder::new();
    let files = b.place_no_clone::<Handle>("Files");
    let out = b.place::<u32>("Out");
    b.seed(files, [Handle(1), Handle(2), Handle(3)]);
    let read = b
        .transition(
            "Read",
            (TakeArc::new(files).named("files"),),
            (out.named("out"),),
            |_: Lent<Handle>| -> Result<(u32,), Refused> { Err(Refused) },
        )
        .id();
    let read_all = b
        .transition(
            "Read all",
            (ResetArc::new(files).at_least(1).named("files"),),
            (out.named("out"),),
            |_: Vec<Lent<Handle>>| -> Result<(u32,), Refused> { Err(Refused) },
        )
        .id();
    let mut net = b
        .build()
        .expect("a place that cannot clone may be taken from");
    let before = pairs(&net, files.id());

    for transition in [read, read_all] {
        fire_fails(&mut net, transition, "the function refuses");
        assert_eq!(pairs(&net, files.id()), before, "every handle back");
    }
    let handles: Vec<u32> = net
        .tokens(files.id())
        .map(|(_, value)| value.downcast_ref::<Handle>().unwrap().0)
        .collect();
    assert_eq!(handles, [1, 2, 3]);
}

// ----- launched and landed in separate calls -------------------------------

/// The firing fails at the call that lands it, after whatever happened to
/// the net meanwhile.
#[test]
fn a_failure_has_its_tokens_back_when_launched_and_landed_in_separate_calls_too() {
    let mut b = NetBuilder::new();
    let jobs = b.place::<u32>("Jobs");
    let out = b.place::<u32>("Out");
    b.port(jobs);
    b.seed(jobs, [10, 20]);
    let work = b
        .transition(
            "Work",
            (ResetArc::new(jobs).at_least(1).named("jobs"),),
            (out.named("out"),),
            |batch: Vec<Lent<u32>>| -> Result<(u32,), Refused> {
                let _ = batch;
                Err(Refused)
            },
        )
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let consumed = pairs(&net, jobs.id());

    let firing = net
        .fire(work)
        .expect("a launch, not a failure")
        .expect("named");
    assert_eq!(net.count(jobs.id()), 0, "taken at launch, as always");

    // A token arrives while the firing is airborne, behind the ones taken.
    let late = net.put(jobs, 30);

    let failure = failed(&mut net, firing, "the function refuses");
    assert_eq!(failure.kind, FailureKind::TransitionFunction);

    assert_eq!(
        pairs(&net, jobs.id()),
        [consumed.clone(), vec![(jobs.id(), late)]].concat(),
        "the tokens taken are back where they were, before the one that arrived meanwhile",
    );
    assert_eq!(values::<u32>(&net, jobs.id()), [10, 20, 30]);
    assert_eq!(net.count(out.id()), 0);
    assert_eq!(net.counts().landed, 0);
    assert!(net.in_flight().is_empty(), "the function came home");
    assert_eq!(
        timeless(net.drain_events()),
        [
            Event::Launched {
                firing: FiringId::new(1),
                transition: work,
                launched_at: UNTIMED,
                tokens: Some(inputs(0, Does::Take, &consumed)),
                launch_value: petritype::control::Value::None,
                due_at: None,
                deadline_at: None,
                room_reserved: Vec::new(),
                left_behind: Vec::new(),
                times: None,
                amounts: vec![],
            },
            Event::Added {
                place: jobs.id(),
                token: late,
                firing: None,
            },
            Event::Failed {
                firing: FiringId::new(1),
                transition: work,
                kind: FailureKind::TransitionFunction,
                error: String::from("refused"),
                put_back: placed(0, &consumed),
                abandoned: false,
                amounts: vec![],
            },
        ],
        "Launched, then whatever happened meanwhile, then Failed",
    );
}

// ----- an inline transition function that panics ---------------------------

/// Where the inline `Fire` is: in the net called, in its subnet `Kiln`, or
/// in the net a token of its place `Kilns` carries.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Within {
    Net,
    Subnet,
    Carried,
}

/// What calls `Fire`: a fire by name or a step on its own net, an unnamed
/// fire or a run of the net called.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Call {
    Named,
    Step,
    Unnamed,
    Run(petritype::drivers::Mode),
}

/// What `Fire` panics with, on its first call.
const CRACKED: &str = "the kiln cracked";

/// `Rack -Fire-> Shelf`, `Fire` inline and panicking on its first call,
/// one pot on the rack; and `Fire`.
fn kiln() -> (Net, TransitionId) {
    let mut b = NetBuilder::new();
    b.exposed();
    let rack = b.place::<u32>("Rack");
    let shelf = b.place::<u32>("Shelf");
    b.seed(rack, [1]);
    let first = std::sync::atomic::AtomicBool::new(true);
    let fire = b
        .transition(
            "Fire",
            (TakeArc::new(rack).named("pot"),),
            (shelf.named("pot").passing_on("pot"),),
            move |pot: Lent<u32>| {
                assert!(!first.swap(false, Ordering::SeqCst), "{CRACKED}");
                (pot.pass_on(),)
            },
        )
        .inline()
        .id();
    (b.build().unwrap(), fire)
}

/// `f` with the kiln, `within` `net`.
fn with_kiln<R>(net: &mut Net, within: Within, f: impl FnOnce(&mut Net) -> R) -> R {
    match within {
        Within::Net => f(net),
        Within::Subnet => {
            let kiln = net.place_named("Kiln").unwrap();
            net.subnet_scope(kiln, f).unwrap()
        }
        Within::Carried => {
            let kilns = net.place_named("Kilns").unwrap();
            let token = net.tokens(kilns).next().unwrap().0;
            net.nested_scope(kilns, token, |nets| f(&mut *nets[0].1))
                .unwrap()
        }
    }
}

/// The event inside every `Nested` and `Subnet` that wraps it.
fn innermost(event: &Event) -> &Event {
    match event {
        Event::Nested { event, .. } | Event::Subnet { event, .. } => innermost(event),
        other => other,
    }
}

/// An inline transition function that panics is caught, and ends its
/// firing within the call that ran it, as one on a thread does: the call
/// returns, the firing failed of kind `TransitionFunction`, `Failed` told,
/// the pot back on the rack with its id, nothing in flight, reserved,
/// between tries or abandoned anywhere in the tree, and the next fire
/// lands. So for a fire by name and a step on its net, and an unnamed fire
/// and a run in either mode of the net around, the transition in the net
/// itself, in a subnet and in a net a token carries.
#[test]
fn an_inline_transition_function_that_panics_ends_its_firing_in_the_call() {
    use petritype::drivers::{self, DriverError, Limits, Mode};
    let calls = [
        Call::Named,
        Call::Step,
        Call::Unnamed,
        Call::Run(Mode::Sequential),
        Call::Run(Mode::Concurrent),
    ];
    for within in [Within::Net, Within::Subnet, Within::Carried] {
        for call in calls {
            let case = format!("{within:?}, {call:?}");
            let (kiln, fire) = kiln();
            let mut net = match within {
                Within::Net => kiln,
                Within::Subnet => {
                    let mut b = NetBuilder::new();
                    b.subnet_place("Kiln", kiln);
                    b.build().unwrap()
                }
                Within::Carried => {
                    let mut b = NetBuilder::new();
                    let kilns = b.place_nested::<Net>("Kilns");
                    b.seed(kilns, [kiln]);
                    b.build().unwrap()
                }
            };
            net.record_events(true);
            let pot = with_kiln(&mut net, within, |kiln| {
                let rack = kiln.place_named("Rack").unwrap();
                kiln.tokens(rack).next().unwrap().0
            });
            let failed = match call {
                Call::Named => with_kiln(&mut net, within, |kiln| {
                    kiln.fire(fire).unwrap().expect("named").outcome().cloned()
                }),
                Call::Step => with_kiln(&mut net, within, |kiln| {
                    let firings = kiln.step().unwrap();
                    assert_eq!(firings.len(), 1, "{case}");
                    firings[0].outcome().cloned()
                }),
                Call::Unnamed => net
                    .fire(None)
                    .unwrap()
                    .expect("Fire is chosen")
                    .outcome()
                    .cloned(),
                Call::Run(mode) => match drivers::run(&mut net, mode, Limits::default()) {
                    Err(DriverError::FiringFailed { error, .. }) => {
                        Some(Outcome::Failed((*error).clone()))
                    }
                    other => panic!("{case}: {other:?}"),
                },
            };
            let Some(Outcome::Failed(failed)) = failed else {
                panic!("{case}: ended within the call: {failed:?}");
            };
            assert_eq!(
                (failed.kind, failed.error_text()),
                (
                    FailureKind::TransitionFunction,
                    format!("panicked: {CRACKED}")
                ),
                "{case}"
            );
            let told: Vec<(&str, Option<FailureKind>, Option<String>)> = net
                .drain_events()
                .filter_map(|event| match innermost(&event) {
                    Event::Launched { .. } => Some(("launched", None, None)),
                    Event::Failed {
                        kind,
                        error,
                        abandoned,
                        ..
                    } => {
                        assert!(!abandoned, "{case}");
                        Some(("failed", Some(*kind), Some(error.clone())))
                    }
                    Event::Landed { .. } => Some(("landed", None, None)),
                    _ => None,
                })
                .collect();
            assert_eq!(
                told,
                [
                    ("launched", None, None),
                    (
                        "failed",
                        Some(FailureKind::TransitionFunction),
                        Some(format!("panicked: {CRACKED}"))
                    )
                ],
                "{case}"
            );
            let summary = net.in_flight_summary();
            assert_eq!(
                (
                    summary.in_flight,
                    summary.reserved,
                    summary.between_tries,
                    summary.abandoned
                ),
                (0, 0, 0, 0),
                "{case}: nothing left anywhere in the tree"
            );
            with_kiln(&mut net, within, |kiln| {
                let (rack, shelf) = (
                    kiln.place_named("Rack").unwrap(),
                    kiln.place_named("Shelf").unwrap(),
                );
                assert_eq!(
                    pairs(kiln, rack),
                    [(rack, pot)],
                    "{case}: the pot is back, with its id"
                );
                assert_eq!(kiln.count(shelf), 0, "{case}");
                assert!(!kiln.is_in_flight(fire), "{case}");
                assert!(kiln.firings_in_flight().is_empty(), "{case}");
                assert!(kiln.abandoned().is_empty(), "{case}");
                let next = kiln.fire(fire).unwrap().expect("named");
                assert!(
                    next.outcome().is_some_and(Outcome::landed),
                    "{case}: the next fire lands"
                );
                assert_eq!(kiln.count(shelf), 1, "{case}");
            });
        }
    }
}

/// A firing ended before its transition function's result could land, by
/// `Net::cancel_in_flight`, is `cancelled` on the wire.
#[cfg(feature = "serde")]
#[test]
fn cancelled_is_the_word_on_the_wire() {
    assert_eq!(
        petritype::serde_json::to_value(FailureKind::Cancelled).expect("a word"),
        petritype::serde_json::json!("cancelled")
    );
}

/// A change to what a token shares, a counter behind an `Arc` here, is not
/// undone by the firing's failure (`rules/firing.md` 11): the token is back in
/// its place with the change in it, and the next try or firing sees it.
#[test]
fn a_change_to_what_a_shared_value_holds_is_not_undone_by_a_failure() {
    let mut b = NetBuilder::new();
    let tallies = b.place::<Arc<AtomicUsize>>("Tallies");
    b.seed(tallies, [Arc::new(AtomicUsize::new(3))]);
    let count = b
        .transition(
            "Count",
            (TakeArc::new(tallies).named("tally"),),
            (),
            |tally: Lent<Arc<AtomicUsize>>| -> Result<(), Refused> {
                tally.fetch_add(1, Ordering::SeqCst);
                Err(Refused)
            },
        )
        .inline()
        .id();
    let mut net = b.build().unwrap();
    let (token, _) = net.tokens(tallies.id()).next().unwrap();
    for held in [4, 5] {
        let firing = net.fire(count).unwrap().expect("named");
        assert!(matches!(firing.outcome(), Some(Outcome::Failed(_))));
        let (back, tally) = net.tokens(tallies.id()).next().expect("it is back");
        let tally: &Arc<AtomicUsize> = tally.downcast_ref().unwrap();
        assert_eq!((back, tally.load(Ordering::SeqCst)), (token, held));
    }
}
