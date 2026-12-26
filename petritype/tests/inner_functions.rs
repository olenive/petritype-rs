//! Integration tests for `Net::fire_choice_with`: an unnamed `fire` that
//! calls a function when the turn falls to a net inside.
//!
//! An inner firing runs its transition function within the unnamed `fire`,
//! before the call returns, so a program that tells what is running learns
//! of such a transition function only through this function, which the
//! call makes once the inner firing has launched and before its transition
//! function runs, with the net as the launch left it. These tests are the
//! three ways down to an inner transition function (a token's net, a
//! subnet, and a subnet inside a token's net), the net as the launch left
//! it, a function that panics, the turns that call nothing (the net's own
//! firing, a call that fires nothing), a failure, and that the function
//! changes nothing of what the call fires.

use std::sync::{Arc, Mutex};

use petritype::{
    Event, Firing, Launch, Lent, Net, NetBuilder, NetError, NetId, Outcome, PathStep, PlaceId,
    Stepping, TakeArc, TokenId, TransitionId,
};

use crate::support;
use support::{Waiting, timeless};

// ----- a few nets -----------------------------------------------------------------

/// What the transition functions and the function saw, in the order they
/// saw it.
type Diary = Arc<Mutex<Vec<String>>>;

/// What one call of the function was handed, owned.
#[derive(Debug, Clone, PartialEq)]
struct Told {
    transition: TransitionId,
    /// The transition's name, in the net its firing's path leads to.
    name: String,
    path: Vec<PathStep>,
    nested_ids: Vec<NetId>,
    /// Whether the firing had ended when the function was called.
    ended: bool,
}

/// The net `path` leads to from `net`.
fn net_at<'a>(net: &'a Net, path: &[PathStep]) -> &'a Net {
    path.iter().fold(net, |net, step| match step {
        PathStep::Token {
            place,
            token,
            net: name,
        } => {
            net.nested(*place, *token)
                .expect("a token that carries nets")
                .into_iter()
                .find(|(each, _)| each == name)
                .expect("the net the path names")
                .1
        }
        PathStep::Subnet { place } => net.subnet(*place).expect("a subnet place"),
        other => unreachable!("a way down this test does not know: {other:?}"),
    })
}

impl Told {
    /// What the function is handed, `net` being the net it was handed.
    fn of(firing: &Firing, net: &Net) -> Told {
        let inner = net_at(net, firing.path());
        assert_eq!(
            inner.id(),
            *firing.nested_ids().last().expect("an inner firing"),
            "the path leads to the net the last nested id names"
        );
        let (_, info) = inner
            .transitions()
            .find(|(id, _)| *id == firing.transition())
            .expect("a transition of that net");
        Told {
            transition: firing.transition(),
            name: info.name.to_owned(),
            path: firing.path().to_vec(),
            nested_ids: firing.nested_ids().to_vec(),
            ended: firing.outcome().is_some(),
        }
    }
}

/// An inner net with `jobs` things to do, `Todo -Work-> Done`, whose
/// transition function writes `"Work <n>"` in `diary` as it runs.
fn worker(jobs: u32, diary: &Diary) -> (Net, TransitionId) {
    let diary = Arc::clone(diary);
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    let done = b.place::<u32>("Done");
    b.seed(todo, 0..jobs);
    let work = b
        .transition(
            "Work",
            (TakeArc::new(todo).named("todo"),),
            (done.named("done").passing_on("todo"),),
            move |n: Lent<u32>| {
                diary.lock().unwrap().push(format!("Work {n}"));
                (n.pass_on(),)
            },
        )
        .id();
    (b.build().expect("a worker"), work)
}

/// One unnamed `fire` whose function writes `"told <name>"` in `diary` and
/// keeps what it was handed.
fn fire_told(net: &mut Net, diary: &Diary) -> (Result<Option<Firing>, NetError>, Vec<Told>) {
    let mut told = Vec::new();
    let fired = net.fire_choice_with(Launch::default(), |firing, net| {
        let seen = Told::of(firing, net);
        diary.lock().unwrap().push(format!("told {}", seen.name));
        told.push(seen);
    });
    (fired, told)
}

/// The one token of `place`, and the nested id of its one net.
fn the_token(net: &Net, place: PlaceId) -> (TokenId, NetId) {
    let (token, _) = net.tokens(place).next().expect("a token");
    let id = net.nested(place, token).expect("a place of nets")[0].1.id();
    (token, id)
}

fn entries(diary: &Diary) -> Vec<String> {
    diary.lock().unwrap().clone()
}

// ----- the three ways down --------------------------------------------------------

#[test]
fn a_token_s_net_is_told_of_once_before_its_transition_function_runs() {
    let diary = Diary::default();
    let (inner, work) = worker(2, &diary);
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    b.seed(desk, [inner]);
    let mut net = b.build().unwrap();
    let (token, cabin) = the_token(&net, desk.id());
    let path = vec![PathStep::Token {
        place: desk.id(),
        token,
        net: String::new(),
    }];

    for n in 0..2 {
        let (fired, told) = fire_told(&mut net, &diary);
        let firing = fired.unwrap().expect("an inner firing");
        assert_eq!(
            (firing.transition(), firing.path(), firing.nested_ids()),
            (work, &path[..], &[cabin][..]),
            "firing {n}"
        );
        assert!(
            firing.outcome().is_some_and(Outcome::landed),
            "firing {n}: landed within the call"
        );
        assert_eq!(
            told,
            [Told {
                transition: work,
                name: "Work".into(),
                path: path.clone(),
                nested_ids: vec![cabin],
                ended: false,
            }],
            "firing {n}"
        );
    }
    assert_eq!(
        entries(&diary),
        ["told Work", "Work 0", "told Work", "Work 1"],
        "each transition function told of just before it ran"
    );
    let (fired, told) = fire_told(&mut net, &diary);
    assert!(fired.unwrap().is_none());
    assert!(told.is_empty(), "nothing fired, nothing told");
}

#[test]
fn a_subnet_is_told_of_as_one_level_down() {
    let diary = Diary::default();
    let (level, work) = worker(1, &diary);
    let level_id = level.id();
    let mut b = NetBuilder::new();
    let level_1 = b.subnet_place("Level 1", level);
    let mut net = b.build().unwrap();
    let path = vec![PathStep::Subnet {
        place: level_1.id(),
    }];

    let (fired, told) = fire_told(&mut net, &diary);
    let firing = fired.unwrap().expect("an inner firing");
    assert_eq!(
        (firing.path(), firing.nested_ids()),
        (&path[..], &[level_id][..])
    );
    assert_eq!(
        told,
        [Told {
            transition: work,
            name: "Work".into(),
            path,
            nested_ids: vec![level_id],
            ended: false,
        }]
    );
    assert_eq!(entries(&diary), ["told Work", "Work 0"]);
}

#[test]
fn a_subnet_inside_a_token_s_net_is_told_of_with_both_levels() {
    let diary = Diary::default();
    let (hold, work) = worker(1, &diary);
    let hold_id = hold.id();
    let mut b = NetBuilder::new();
    let hold_place = b.subnet_place("Hold", hold);
    let ship = b.build().unwrap();
    let ship_id = ship.id();

    let mut b = NetBuilder::new();
    let quay = b.place_nested::<Net>("Quay");
    b.seed(quay, [ship]);
    let mut net = b.build().unwrap();
    let (token, _) = the_token(&net, quay.id());

    let (fired, told) = fire_told(&mut net, &diary);
    let firing = fired.unwrap().expect("an inner firing");
    assert_eq!(firing.transition(), work);
    let path = vec![
        PathStep::Token {
            place: quay.id(),
            token,
            net: String::new(),
        },
        PathStep::Subnet {
            place: hold_place.id(),
        },
    ];
    assert_eq!(firing.path(), &path[..]);
    assert_eq!(
        told,
        [Told {
            transition: work,
            name: "Work".into(),
            path,
            nested_ids: vec![ship_id, hold_id],
            ended: false,
        }]
    );
    assert_eq!(entries(&diary), ["told Work", "Work 0"]);
}

// ----- the net as the launch left it ----------------------------------------------

/// A desk holding a worker with one job, the worker's `Todo` and `Done`,
/// and the token the worker rides in.
fn desk_with_one_job(diary: &Diary) -> (Net, PlaceId, TokenId, TransitionId, PlaceId, PlaceId) {
    let (inner, work) = worker(1, diary);
    let todo = inner.place_named("Todo").unwrap();
    let done = inner.place_named("Done").unwrap();
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    b.seed(desk, [inner]);
    let net = b.build().unwrap();
    let (token, _) = the_token(&net, desk.id());
    (net, desk.id(), token, work, todo, done)
}

#[test]
fn the_function_sees_the_firing_launched_and_its_transition_function_not_yet_run() {
    let diary = Diary::default();
    let (mut net, desk, token, work, todo, done) = desk_with_one_job(&diary);
    let mut seen = Vec::new();
    let fired = net.fire_choice_with(Launch::default(), |_, net| {
        let inside = net.nested(desk, token).unwrap()[0].1;
        seen.push((
            inside.count(todo),
            inside.count(done),
            inside.in_flight(),
            inside.enabled(),
            entries(&diary),
        ));
    });
    assert!(fired.unwrap().is_some());
    assert_eq!(
        seen,
        [(0, 0, vec![work], vec![], vec![])],
        "the job taken, Work in flight and no longer enabled, its transition function not yet run"
    );
    let inside = net.nested(desk, token).unwrap()[0].1;
    assert_eq!(
        (inside.count(todo), inside.count(done)),
        (0, 1),
        "then landed"
    );
    assert!(inside.in_flight().is_empty());
}

/// The net the function reads is the outer net as the launch left it: a
/// transition of its own that takes the token whose net has the firing in
/// flight waits for that token to be free there, and not once the call
/// has landed the firing.
#[test]
fn the_function_reads_the_outer_net_with_the_token_busy() {
    let diary = Diary::default();
    let (inner, _) = worker(1, &diary);
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    b.seed(desk, [inner]);
    let unload = b
        .transition(
            "Unload",
            (TakeArc::new(desk).named("desk"),),
            (),
            |_: Lent<Net>| {},
        )
        .id();
    let mut net = b.build().unwrap();
    assert!(
        !net.transition_status(unload)
            .unwrap()
            .waiting_for_free_token,
        "the desk is free"
    );

    let mut waiting = Vec::new();
    let firing = net
        .fire_choice_with(Launch::default(), |firing, net| {
            waiting.push((
                firing.path().len(),
                net.transition_status(unload)
                    .unwrap()
                    .waiting_for_free_token,
            ));
        })
        .unwrap()
        .expect("the desk's work, inner first");
    assert_eq!(firing.path().len(), 1, "inside");
    assert_eq!(
        waiting,
        [(1, true)],
        "the desk busy with the inner firing as its launch left it"
    );
    assert!(
        !net.transition_status(unload)
            .unwrap()
            .waiting_for_free_token,
        "free once the call has landed it"
    );
}

#[test]
fn a_function_that_panics_leaves_the_firing_landed() {
    let diary = Diary::default();
    let (mut net, desk, token, work, _, done) = desk_with_one_job(&diary);
    net.record_events(true);
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        net.fire_choice_with(Launch::default(), |_, _| panic!("the function's own"))
    }));
    let panic = panicked.expect_err("the panic goes on");
    assert_eq!(
        panic.downcast_ref::<&str>(),
        Some(&"the function's own"),
        "the function's own panic"
    );
    assert_eq!(entries(&diary), ["Work 0"], "the transition function ran");
    let inside = net.nested(desk, token).unwrap()[0].1;
    assert_eq!(inside.count(done), 1);
    assert!(inside.in_flight().is_empty(), "nothing is left in flight");
    let events: Vec<Event> = net.drain_events().collect();
    let inner: Vec<&Event> = events
        .iter()
        .map(|event| match event {
            Event::Nested { event, .. } => &**event,
            other => panic!("only Work fired: {other:?}"),
        })
        .collect();
    assert!(
        matches!(&inner[..], [Event::Launched { transition: launched, .. }, Event::Landed { transition: landed, .. }]
            if *launched == work && *landed == work),
        "{events:?}"
    );
}

// ----- what is not told of --------------------------------------------------------

#[test]
fn the_net_s_own_firing_is_not_told_of() {
    let diary = Diary::default();
    let (inner, _) = worker(1, &diary);
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    let inbox = b.place::<u32>("Inbox");
    let outbox = b.place::<u32>("Outbox");
    b.seed(desk, [inner]);
    b.seed(inbox, [7]);
    let forward = b
        .transition(
            "Forward",
            (TakeArc::new(inbox).named("inbox"),),
            (outbox.named("outbox").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    // Outer first: the net's own choice comes before the desk's.
    b.stepping(desk, Stepping::OuterFirst);
    let mut net = b.build().unwrap();

    let (fired, told) = fire_told(&mut net, &diary);
    let firing = fired.unwrap().expect("the net's own");
    assert_eq!((firing.transition(), firing.path()), (forward, &[][..]));
    assert!(told.is_empty(), "a firing of the net's own is not told of");
    net.wait(&[firing]).unwrap();

    let (fired, told) = fire_told(&mut net, &diary);
    assert_eq!(fired.unwrap().expect("inside").path().len(), 1);
    assert_eq!(told.len(), 1, "then the desk's work, told of");
}

#[test]
fn a_failed_transition_function_was_told_of_with_the_path_its_failure_carries() {
    #[derive(Debug)]
    struct Cracked;
    impl std::fmt::Display for Cracked {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("cracked")
        }
    }
    impl std::error::Error for Cracked {}

    let mut b = NetBuilder::new();
    let bench = b.place::<u32>("Bench");
    b.seed(bench, [1]);
    let glaze = b
        .transition(
            "Glaze",
            (TakeArc::new(bench).named("bench"),),
            (),
            |_: Lent<u32>| -> Result<(), Cracked> { Err(Cracked) },
        )
        .id();
    let kiln = b.build().unwrap();
    let mut b = NetBuilder::new();
    let shed = b.place_nested::<Net>("Shed");
    b.seed(shed, [kiln]);
    let mut net = b.build().unwrap();

    let (fired, told) = fire_told(&mut net, &Diary::default());
    let firing = fired.unwrap().expect("an inner firing");
    let failed = firing
        .outcome()
        .and_then(Outcome::failure)
        .expect("Glaze fails");
    assert_eq!(failed.transition, glaze);
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].transition, glaze);
    assert_eq!(told[0].path, failed.path, "the same way down");
}

// ----- the same firings -----------------------------------------------------------

/// A net with a bit of everything below it: a token's net under inner
/// first, a subnet taking turns, and a token's net holding a subnet under
/// outer first, besides an outer transition of its own.
fn busy(diary: &Diary) -> Net {
    let (worker_net, _) = worker(2, diary);
    let (level, _) = worker(2, diary);
    let (hold, _) = worker(1, diary);
    let mut b = NetBuilder::new();
    let hold_place = b.subnet_place("Hold", hold);
    b.stepping(hold_place, Stepping::TakeTurns);
    let ship = b.build().unwrap();

    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    let level_1 = b.subnet_place("Level 1", level);
    let quay = b.place_nested::<Net>("Quay");
    let inbox = b.place::<u32>("Inbox");
    let outbox = b.place::<u32>("Outbox");
    b.seed(desk, [worker_net]);
    b.seed(quay, [ship]);
    b.seed(inbox, [1, 2]);
    b.stepping(level_1, Stepping::TakeTurns);
    b.stepping(quay, Stepping::OuterFirst);
    b.transition(
        "Forward",
        (TakeArc::new(inbox).named("inbox"),),
        (outbox.named("outbox").passing_on("inbox"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    b.build().unwrap()
}

/// Every net in `net`'s tree, by nested id, the net itself first: how two
/// builds of one net are compared, their ids aside.
fn ids_in(net: &Net) -> Vec<NetId> {
    let mut ids = vec![net.id()];
    for (place, info) in net.places() {
        if let Some(subnet) = net.subnet(place).filter(|_| info.subnet) {
            ids.extend(ids_in(subnet));
            continue;
        }
        for (token, _) in net.tokens(place) {
            for (_, inner) in net.nested(place, token).into_iter().flatten() {
                ids.extend(ids_in(inner));
            }
        }
    }
    ids
}

/// Runs `net` to rest, one firing of its choice at a time, waited for, and
/// writes down where each fired and every event, with its nets' ids
/// replaced by their places in [`ids_in`]. `told`, by `fire_choice_with`
/// with a function; otherwise by an unnamed `fire`.
fn story(net: &mut Net, told: bool) -> String {
    let ids = ids_in(net);
    net.record_events(true);
    let mut lines = Vec::new();
    loop {
        let fired = if told {
            let firing = net.fire_choice_with(Launch::WAIT, |_, _| {}).unwrap();
            if let Some(firing) = &firing {
                support::ended(firing).unwrap();
            }
            firing
        } else {
            net.fire_choice_and_wait().unwrap()
        };
        let step = fired.map(|firing| {
            (
                firing.transition(),
                firing.path().to_vec(),
                firing.nested_ids().to_vec(),
            )
        });
        let done = step.is_none();
        lines.push(format!("{step:?}"));
        lines.extend(
            timeless(net.drain_events())
                .into_iter()
                .map(|event: Event| format!("{event:?}")),
        );
        if done {
            break;
        }
    }
    let mut text = lines.join("\n");
    for (at, id) in ids.iter().enumerate() {
        text = text.replace(&format!("{id:?}"), &format!("net {at}"));
    }
    text
}

/// `fire_choice_with` fires what an unnamed `fire` fires, where it fires
/// it, with the same events.
#[test]
fn a_fire_with_a_function_fires_as_an_unnamed_fire_does() {
    let plain = story(&mut busy(&Diary::default()), false);
    let told = story(&mut busy(&Diary::default()), true);
    assert!(
        plain.lines().count() > 12,
        "a story worth comparing:\n{plain}"
    );
    assert_eq!(told, plain);
}

#[test]
fn each_inner_transition_function_of_a_run_is_told_of_once() {
    let diary = Diary::default();
    let mut net = busy(&diary);
    let mut told = Vec::new();
    let mut own = 0;
    while let Some(firing) = net
        .fire_choice_with(Launch::WAIT, |firing, net| {
            told.push(Told::of(firing, net).name);
        })
        .unwrap()
    {
        support::ended(&firing).unwrap();
        own += usize::from(firing.path().is_empty());
    }
    let calls = entries(&diary).len();
    assert_eq!(
        calls, 5,
        "two jobs on the desk, two on the level, one in the hold"
    );
    assert_eq!(own, 2, "Forward twice, not told of");
    assert_eq!(told, vec!["Work"; calls]);
}
