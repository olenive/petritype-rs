//! A concurrent sweep launches what the net chooses: each launch is the
//! net's selector's choice if it has one, else the tie-break's, the round
//! robin's cursor moving with each launch. A sweep is a maximal step: it
//! launches only transitions firable when it starts, which share the
//! highest priority, and a transition of higher priority holds lower ones
//! back while it is firable or in flight. After each launch the choice is
//! made afresh, among those that can still launch, on the marking that
//! launch left.
//!
//! The Python library's concurrent sweep asks its selector the same way.
//! The cases here are ports of its tests: the priority, tie-break and
//! selector cases of its concurrent token locking, the concurrent half of
//! a priority that is not a number being an error, the guard and
//! paired-arc cases of a sweep binding again what a launch changed, and the
//! selector and priority cases of a concurrent run landing what is in
//! flight.

use crate::support;

use std::sync::{Arc, Mutex};

use petritype::drivers::{self, DriverError, Limits, Mode, RunSignal};
use petritype::{
    Event, Guard, Lent, Net, NetBuilder, Offered, PlaceId, PlaceRef, Priority, ReadArc,
    SelectionFault, Selector, SurveyArc, TakeArc, TieBreak, TransitionId,
};
use support::gate::Gate;

const TIE_BREAKS: [TieBreak; 3] = [
    TieBreak::FirstDeclared,
    TieBreak::LastDeclared,
    TieBreak::RoundRobin,
];

/// One port, `In`, holding one token and feeding every named transition,
/// each of which puts into an `Out` of its own, so exactly one of them can
/// fire. `priority` gives each the number its priority function answers,
/// `None` for one that sets no priority.
fn shared_input_builder(
    names: &[&str],
    priority: impl Fn(&str) -> Option<f64>,
) -> (NetBuilder, PlaceRef<u32>, Vec<TransitionId>, Vec<PlaceId>) {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    b.port(inbox);
    b.seed(inbox, [1]);
    let mut ids = Vec::new();
    let mut outs = Vec::new();
    for name in names {
        let out = b.place::<u32>(format!("{name} Out"));
        let mut transition = b.transition(
            *name,
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        );
        if let Some(score) = priority(name) {
            // A function, not a number: a number that is not finite is
            // refused at build.
            transition.priority(Priority::function(
                format!("priority_of_{name}"),
                ("inbox",),
                move |_: &u32| score,
            ));
        }
        ids.push(transition.id());
        outs.push(out.id());
    }
    (b, inbox, ids, outs)
}

/// [`shared_input_builder`]'s net, built with `tie_break`.
fn shared_input(
    names: &[&str],
    priority: impl Fn(&str) -> Option<f64>,
    tie_break: TieBreak,
) -> (Net, PlaceRef<u32>, Vec<TransitionId>, Vec<PlaceId>) {
    let (mut b, inbox, ids, outs) = shared_input_builder(names, priority);
    b.tie_break(tie_break);
    (b.build().expect("the net builds"), inbox, ids, outs)
}

/// `width` independent transitions `Work0`, `Work1`, ..., each taking the
/// one token of a place of its own, in a net with `selector`, if any.
fn independent(width: u32, selector: Option<Selector>) -> (Net, Vec<TransitionId>) {
    let mut b = NetBuilder::new();
    let mut ids = Vec::new();
    for i in 0..width {
        let inbox = b.place::<u32>(format!("In{i}"));
        let out = b.place::<u32>(format!("Out{i}"));
        b.seed(inbox, [i]);
        ids.push(
            b.transition(
                format!("Work{i}"),
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out").passing_on("inbox"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .id(),
        );
    }
    if let Some(selector) = selector {
        b.selector(selector);
    }
    (b.build().expect("independent transitions"), ids)
}

/// The ids of the transitions offered.
fn ids_of(offered: &[Offered]) -> Vec<TransitionId> {
    offered.iter().map(|o| o.transition).collect()
}

/// The transitions launched, in the order of their `Launched` events.
fn launches(net: &mut Net) -> Vec<TransitionId> {
    net.drain_events()
        .filter_map(|event| match event {
            Event::Launched { transition, .. } => Some(transition),
            _ => None,
        })
        .collect()
}

/// Which of `outs` holds a token, as an index into it.
fn winner(net: &Net, outs: &[PlaceId]) -> Vec<usize> {
    outs.iter()
        .enumerate()
        .filter(|(_, out)| net.count(**out) > 0)
        .map(|(at, _)| at)
        .collect()
}

/// Enough threads for every launch of a sweep to start at once.
fn enough_threads() -> Mode {
    Mode::ConcurrentWith {
        threads: std::num::NonZeroUsize::new(8).expect("not zero"),
    }
}

fn concurrently(net: &mut Net) -> drivers::RunSummary {
    drivers::run(net, enough_threads(), Limits::default()).expect("nothing fails")
}

/// A concurrent `run_indefinitely` that stops once anything has fired.
fn endless(net: &mut Net) {
    let bell = RunSignal::new();
    drivers::run_indefinitely(net, Mode::Concurrent, None, &bell, |net| {
        if net.counts().landed > 0 {
            bell.stop();
        }
    })
    .expect("nothing fails");
}

#[test]
fn the_higher_priority_takes_the_token_though_declared_later() {
    let priority = |name: &str| Some(if name == "High" { 10.0 } else { 1.0 });
    let (mut net, _, _, outs) = shared_input(&["Low", "High"], priority, TieBreak::FirstDeclared);
    concurrently(&mut net);
    assert_eq!(winner(&net, &outs), [1], "High's out");

    let (mut net, _, _, outs) = shared_input(&["Low", "High"], priority, TieBreak::FirstDeclared);
    endless(&mut net);
    assert_eq!(
        winner(&net, &outs),
        [1],
        "High's out, in run_indefinitely too"
    );
}

#[test]
fn a_tie_goes_by_the_tie_break() {
    for (tie_break, expected) in [
        (TieBreak::FirstDeclared, 0),
        (TieBreak::LastDeclared, 2),
        (TieBreak::RoundRobin, 0),
    ] {
        let (mut net, _, _, outs) = shared_input(&["A", "B", "C"], |_| None, tie_break);
        concurrently(&mut net);
        assert_eq!(winner(&net, &outs), [expected], "{tie_break:?}");
    }
}

#[test]
fn the_round_robin_cursor_moves_with_each_concurrent_launch() {
    let (mut net, inbox, ids, _) = shared_input(&["A", "B", "C"], |_| None, TieBreak::RoundRobin);
    net.record_events(true);
    let mut order = Vec::new();
    for n in 0..4 {
        if n > 0 {
            net.put(inbox, n);
        }
        concurrently(&mut net);
        order.extend(launches(&mut net));
    }
    assert_eq!(order, [ids[0], ids[1], ids[2], ids[0]], "in turn, wrapping");
    assert_eq!(
        net.fire(None).expect("no NaN"),
        None,
        "nothing left to choose"
    );
}

#[test]
fn a_custom_selector_chooses_each_launch() {
    let (mut b, _, _, outs) = shared_input_builder(&["A", "Picked"], |_| None);
    b.selector(Selector::function("picked", (), |offered: &[Offered]| {
        offered
            .iter()
            .find(|o| o.name == "Picked")
            .map(|o| o.transition)
    }));
    let mut net = b.build().expect("the net builds");
    concurrently(&mut net);
    assert_eq!(winner(&net, &outs), [1], "Picked's out");
}

#[test]
fn the_selector_is_offered_what_is_still_enabled_after_each_launch() {
    let offers: Arc<Mutex<Vec<Vec<TransitionId>>>> = Arc::default();
    let log = Arc::clone(&offers);
    let (mut net, ids) = independent(
        3,
        Some(Selector::function(
            "last",
            (),
            move |offered: &[Offered]| {
                log.lock().unwrap().push(ids_of(offered));
                offered.last().map(|o| o.transition)
            },
        )),
    );
    net.record_events(true);

    let summary = concurrently(&mut net);

    assert!(summary.quiesced);
    assert_eq!(
        *offers.lock().unwrap(),
        [ids.clone(), ids[..2].to_vec(), ids[..1].to_vec()],
        "the launched ones are in flight, and offered no more"
    );
    assert_eq!(launches(&mut net), [ids[2], ids[1], ids[0]]);
}

#[test]
fn without_selector_priority_or_tie_break_the_sweep_launches_in_declaration_order() {
    let (mut net, ids) = independent(5, None);
    net.record_events(true);
    concurrently(&mut net);
    assert_eq!(launches(&mut net), ids);
}

#[test]
fn each_launch_is_chosen_on_the_marking_the_launches_before_it_left() {
    // `A` and `C` rank at 1, `B` by the oldest token in `In`: 1 at first,
    // so all three start the sweep at one level. `A`, declared first,
    // launches and takes the 1; `B`'s oldest token is now 0, it ranks below
    // the sweep's level and is not offered, and `C` launches. After that
    // sweep `B` ranks at 7, alone at the top, and takes the 7.
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("In");
    let out = b.place::<u32>("Out");
    b.seed(inbox, [1, 0, 7]);
    let a = b
        .transition(
            "A",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .priority(1.0)
        .id();
    let bee = b
        .transition(
            "B",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .priority(Priority::function("oldest", ("inbox",), |n: &u32| {
            f64::from(*n)
        }))
        .id();
    let c = b
        .transition(
            "C",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .priority(1.0)
        .id();
    let mut net = b.build().expect("the net builds");
    net.record_events(true);
    assert_eq!(net.firable().expect("finite"), [a, bee, c]);

    concurrently(&mut net);

    assert_eq!(launches(&mut net), [a, c, bee]);
}

#[test]
fn a_guard_is_asked_again_after_each_launch() {
    // `Gated` takes from a place of its own and reads `Signal`; its guard
    // passes only a signal above nought, so on the first marking it reads
    // the signal 1. `Clear`, declared first, takes that signal, and the
    // token at the front of `Signal` is now 0: `Gated` is asked again, its
    // guard passes no token there, and it does not launch.
    let mut b = NetBuilder::new();
    let signal = b.place::<u32>("Signal");
    let ticket = b.place::<u32>("Ticket");
    let own = b.place::<u32>("Own");
    let out = b.place::<u32>("Out");
    b.seed(signal, [1, 0]);
    b.seed(ticket, [0]);
    b.seed(own, [2]);
    let clear = b
        .transition(
            "Clear",
            (
                TakeArc::new(signal).named("signal"),
                TakeArc::new(ticket).named("ticket"),
            ),
            (out.named("out").passing_on("signal"),),
            |n: Lent<u32>, _: Lent<u32>| (n.pass_on(),),
        )
        .id();
    let gated = b
        .transition(
            "Gated",
            (
                TakeArc::new(own).named("own"),
                ReadArc::new(signal).named("signal"),
            ),
            (out.named("out").passing_on("own"),),
            |n: Lent<u32>, _: &u32| (n.pass_on(),),
        )
        .guard(Guard::function("signal_up", ("signal",), |signal: &u32| {
            *signal > 0
        }))
        .id();
    let mut net = b.build().expect("the net builds");
    net.record_events(true);
    assert_eq!(net.enabled(), [clear, gated]);

    let summary = concurrently(&mut net);

    assert!(summary.quiesced);
    assert_eq!(launches(&mut net), [clear], "Gated's guard said no");
    assert_eq!(net.count(own.id()), 1);
    assert_eq!(net.count(signal.id()), 1, "the 0 is left");
}

#[test]
fn a_paired_arc_pairs_on_the_marking_the_launch_before_it_left() {
    // `Load` pairs an order with the courier it names (`same_key`): the
    // oldest order with a courier, `y`. `Cancel`, declared first, launches
    // first and takes the front order, `x`; `Load` then pairs `y` with `y`.
    // Both are of one priority: had `Cancel` outranked `Load`, it would
    // have held `Load` back.
    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders");
    let couriers = b.place::<String>("Couriers");
    let cancelled = b.place::<String>("Cancelled");
    let loaded = b.place::<String>("Loaded");
    b.key(orders, "courier", |order: &String| order.clone());
    b.key(couriers, "name", |name: &String| name.clone());
    b.seed(orders, ["x", "y", "z"].map(String::from));
    b.seed(couriers, ["y".to_owned()]);
    let paired: Arc<Mutex<Vec<(String, String)>>> = Arc::default();
    let log = Arc::clone(&paired);
    b.transition(
        "Cancel",
        (TakeArc::new(orders).named("orders"),),
        (cancelled.named("cancelled").passing_on("orders"),),
        |order: Lent<String>| (order.pass_on(),),
    );
    b.transition(
        "Load",
        (
            TakeArc::new(orders).named("orders"),
            TakeArc::new(couriers).named("couriers"),
        ),
        (loaded.named("loaded").passing_on("couriers"),),
        move |order: Lent<String>, courier: Lent<String>| {
            log.lock()
                .unwrap()
                .push(((*order).clone(), (*courier).clone()));
            (courier.pass_on(),)
        },
    )
    .guard(Guard::same_key(("orders", "courier"), ("couriers", "name")));
    let mut net = b.build().expect("the net builds");
    let limits = Limits {
        stop_after_n_firings: Some(2),
        ..Limits::default()
    };

    drivers::run(&mut net, enough_threads(), limits).expect("nothing fails");

    let names = |place: PlaceRef<String>| -> Vec<String> {
        net.tokens(place.id())
            .map(|(id, _)| net.token::<String>(place.id(), id).unwrap().clone())
            .collect()
    };
    assert_eq!(names(cancelled), ["x"]);
    assert_eq!(*paired.lock().unwrap(), [("y".to_owned(), "y".to_owned())]);
}

#[test]
fn a_declining_selector_stops_the_run_with_an_error() {
    let (mut net, ids) = independent(
        3,
        Some(Selector::function(
            "decline_the_last",
            (),
            |offered: &[Offered]| (offered.len() > 1).then(|| offered[0].transition),
        )),
    );

    let error = drivers::run(&mut net, enough_threads(), Limits::default())
        .expect_err("the selector declines");

    let DriverError::SelectionFailed { summary, error } = error else {
        panic!("a choice, not {error:?}");
    };
    assert_eq!(
        error.why,
        SelectionFault::Declined {
            offered: vec![(ids[2], "Work2".to_owned())],
        }
    );
    assert!(!summary.quiesced);
    assert_eq!(summary.counts.landed, 2, "the two launched landed");
    assert!(net.in_flight().is_empty());
    assert_eq!(net.enabled(), [ids[2]], "enabled, and not chosen");
}

#[test]
fn a_reading_transition_has_one_turn_a_sweep() {
    // `Bump` reads `Live` and stays enabled while `Ticks` lasts; its
    // transition function runs on a worker, as `Work`'s does, and it is in
    // flight until it lands, so each sweep offers it once. `Work` runs
    // until the selector has been asked a fourth time, so it is in flight
    // throughout.
    let work_ends = Gate::new();
    let mut b = NetBuilder::new();
    let ticks = b.place::<u32>("Ticks");
    let live = b.place::<u32>("Live");
    let sums = b.place::<u32>("Sums");
    let jobs = b.place::<u32>("Jobs");
    let done = b.place::<u32>("Done");
    b.seed(ticks, [1, 1, 1]);
    b.seed(live, [0]);
    b.seed(jobs, [7]);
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
    let work = b
        .transition(
            "Work",
            (TakeArc::new(jobs).named("jobs"),),
            (done.named("done").passing_on("jobs"),),
            {
                let work_ends = work_ends.clone();
                move |n: Lent<u32>| {
                    work_ends.pass();
                    (n.pass_on(),)
                }
            },
        )
        .id();
    let offers: Arc<Mutex<Vec<Vec<TransitionId>>>> = Arc::default();
    let log = Arc::clone(&offers);
    b.selector(Selector::function(
        "first",
        (),
        move |offered: &[Offered]| {
            let mut log = log.lock().unwrap();
            log.push(ids_of(offered));
            if log.len() == 4 {
                work_ends.open();
            }
            offered.first().map(|o| o.transition)
        },
    ));
    let mut net = b.build().expect("the net builds");

    let summary = concurrently(&mut net);

    assert_eq!(summary.counts.landed, 4);
    assert_eq!(
        *offers.lock().unwrap(),
        [vec![bump, work], vec![work], vec![bump], vec![bump]],
        "Bump is offered once a sweep, and again once it has landed"
    );
}

#[test]
fn the_fuse_blames_the_transition_the_sweep_chose_next() {
    // Three independent transitions, Work2 outranking the others and so
    // launching alone; once it has landed the next sweep chooses Work0.
    let mut b = NetBuilder::new();
    let mut ids = Vec::new();
    for i in 0..3_u32 {
        let inbox = b.place::<u32>(format!("In{i}"));
        let out = b.place::<u32>(format!("Out{i}"));
        b.seed(inbox, [i]);
        let mut work = b.transition(
            format!("Work{i}"),
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        );
        if i == 2 {
            work.priority(1.0);
        }
        ids.push(work.id());
    }
    let mut net = b.build().expect("the net builds");
    net.record_events(true);
    let limits = Limits {
        error_after_n_firings: Some(1),
        ..Limits::default()
    };

    let error =
        drivers::run(&mut net, Mode::Concurrent, limits).expect_err("the second launch is refused");

    let DriverError::TooManyFirings {
        transition,
        name,
        summary,
        ..
    } = error
    else {
        panic!("TooManyFirings, not {error:?}");
    };
    assert_eq!(launches(&mut net), [ids[2]], "Work2 first, by priority");
    assert_eq!((transition, name.as_str()), (ids[0], "Work0"), "then Work0");
    assert_eq!(summary.counts.landed, 1);
    assert!(net.in_flight().is_empty());
}

#[test]
fn a_spent_fuse_blames_what_the_sweep_would_have_launched() {
    let priority = |name: &str| Some(if name == "High" { 10.0 } else { 1.0 });
    let (mut net, inbox, ids, _) =
        shared_input(&["Low", "High"], priority, TieBreak::FirstDeclared);
    let spent = Limits {
        error_after_n_firings: Some(0),
        ..Limits::default()
    };

    let error = drivers::run(&mut net, Mode::Concurrent, spent).expect_err("the fuse is spent");
    let DriverError::TooManyFirings { transition, .. } = error else {
        panic!("TooManyFirings, not {error:?}");
    };
    assert_eq!(transition, ids[1], "High, the sweep's choice");
    assert_eq!(net.count(inbox.id()), 1);

    // A selector that declines attempts nothing, so the fuse holds, and the
    // decline is an error.
    let (mut b, inbox, ids, _) = shared_input_builder(&["Low", "High"], priority);
    b.selector(Selector::function("none", (), |_: &[Offered]| None));
    let mut net = b.build().expect("the net builds");
    let error = drivers::run(&mut net, Mode::Concurrent, spent).expect_err("the selector declines");
    let DriverError::SelectionFailed { summary, error } = error else {
        panic!("a choice, not the fuse: {error:?}");
    };
    assert_eq!(
        error.why,
        SelectionFault::Declined {
            offered: vec![(ids[1], "High".to_owned())],
        },
        "High alone is offered: it holds Low back"
    );
    assert_eq!(summary.counts.landed, 0);
    assert_eq!(net.count(inbox.id()), 1);
}

#[test]
fn a_nan_priority_stops_a_concurrent_run_and_nothing_fires() {
    for tie_break in TIE_BREAKS {
        for nan_on in ["A", "B"] {
            let priority = |name: &str| (name == nan_on).then_some(f64::NAN);
            let (mut net, inbox, ids, _) = shared_input(&["A", "B"], priority, tie_break);
            net.record_events(true);
            let error = drivers::run(&mut net, Mode::Concurrent, Limits::default())
                .expect_err("a NaN priority");
            let DriverError::SelectionFailed { summary, error } = error else {
                panic!("{tie_break:?}, {nan_on}: a choice, not {error:?}");
            };
            let SelectionFault::NanPriority { transition, .. } = error.why else {
                panic!("a NaN priority, not {:?}", error.why);
            };
            assert_eq!(transition, ids[usize::from(nan_on == "B")]);
            assert_eq!((summary.counts.landed, summary.counts.failed), (0, 0));
            assert_eq!(net.count(inbox.id()), 1, "{tie_break:?}, {nan_on}");
            assert!(launches(&mut net).is_empty());

            let error = drivers::run_indefinitely(
                &mut net,
                Mode::Concurrent,
                None,
                &RunSignal::new(),
                |_| {},
            )
            .expect_err("a NaN priority");
            assert!(
                matches!(error, DriverError::SelectionFailed { .. }),
                "{error:?}"
            );
            assert_eq!(net.count(inbox.id()), 1);
        }
    }
}

/// `Slow` takes from `A` and `Other` from `B`, each into `Done`, `Slow`
/// declared first and so launched first; `Slow`'s transition function waits
/// at `held`.
fn two_lanes(held: &Gate) -> (NetBuilder, [PlaceRef<u32>; 3], [TransitionId; 2]) {
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let bee = b.place::<u32>("B");
    let done = b.place::<u32>("Done");
    b.seed(a, [1]);
    b.seed(bee, [2]);
    let slow = b
        .transition(
            "Slow",
            (TakeArc::new(a).named("a"),),
            (done.named("done"),),
            slow_function(held),
        )
        .id();
    let other = b
        .transition(
            "Other",
            (TakeArc::new(bee).named("bee"),),
            (done.named("done").passing_on("bee"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .id();
    (b, [a, bee, done], [slow, other])
}

/// `Slow`'s transition function: it waits at `held`, then makes ten times
/// its token.
fn slow_function(held: &Gate) -> impl Fn(Lent<u32>) -> (u32,) + Send + Sync + 'static {
    let held = held.clone();
    move |n: Lent<u32>| {
        held.pass();
        (*n * 10,)
    }
}

/// What two lanes look like after a run that stopped on its second choice:
/// `Slow` landed, `Other` never launched.
fn slow_landed_first(net: &Net, places: [PlaceRef<u32>; 3]) {
    let [a, bee, done] = places;
    assert!(net.in_flight().is_empty(), "nothing is left in flight");
    assert_eq!(net.count(a.id()), 0);
    assert_eq!(net.count(bee.id()), 1, "Other did not launch");
    let landed: Vec<u32> = net
        .tokens(done.id())
        .map(|(id, _)| *net.token::<u32>(done.id(), id).unwrap())
        .collect();
    assert_eq!(landed, [10], "Slow landed");
    assert_eq!(net.counts().landed, 1);
}

/// `Slow` runs until the choice that cannot be made: the selector or the
/// priority opens its gate as it answers so.
#[test]
fn a_choice_that_cannot_be_made_mid_sweep_lands_the_firing_in_flight_first() {
    for indefinitely in [false, true] {
        for what in ["selector", "priority"] {
            let held = Gate::new();
            let (mut b, places, [slow, other]) = two_lanes(&held);
            let mut net = if what == "selector" {
                // It names Slow, which the second time is in flight.
                let asked = held.clone();
                b.selector(Selector::function(
                    "slow",
                    (),
                    move |offered: &[Offered]| {
                        if offered.iter().all(|o| o.transition != slow) {
                            asked.open();
                        }
                        Some(slow)
                    },
                ));
                b.build().expect("the net builds")
            } else {
                // Other's priority is NaN once Slow has taken the token in
                // `A`, which it surveys.
                let mut b = NetBuilder::new();
                let a = b.place::<u32>("A");
                let bee = b.place::<u32>("B");
                let done = b.place::<u32>("Done");
                b.seed(a, [1]);
                b.seed(bee, [2]);
                b.transition(
                    "Slow",
                    (TakeArc::new(a).named("a"),),
                    (done.named("done"),),
                    slow_function(&held),
                );
                b.transition(
                    "Other",
                    (
                        TakeArc::new(bee).named("bee"),
                        SurveyArc::new(a).named("a_all"),
                    ),
                    (done.named("done").passing_on("bee"),),
                    |n: Lent<u32>, _: Vec<&u32>| (n.pass_on(),),
                )
                .priority(Priority::function(
                    "nan_once_a_is_empty",
                    ("a_all",),
                    move |a: &[&u32]| {
                        if a.is_empty() {
                            held.open();
                            f64::NAN
                        } else {
                            0.0
                        }
                    },
                ));
                b.build().expect("the net builds")
            };

            let error = if indefinitely {
                drivers::run_indefinitely(
                    &mut net,
                    enough_threads(),
                    None,
                    &RunSignal::new(),
                    |_| {},
                )
            } else {
                drivers::run(&mut net, enough_threads(), Limits::default())
            }
            .expect_err("the second choice cannot be made");

            let DriverError::SelectionFailed { error, .. } = error else {
                panic!("{what}: a choice, not {error:?}");
            };
            match (what, error.why) {
                (
                    "selector",
                    SelectionFault::NotOffered {
                        chosen, offered, ..
                    },
                ) => {
                    assert_eq!(chosen, slow);
                    assert_eq!(offered, [(other, "Other".to_owned())]);
                }
                ("priority", SelectionFault::NanPriority { transition, .. }) => {
                    assert_eq!(transition, other);
                }
                (what, why) => panic!("{what}: not {why:?}"),
            }
            slow_landed_first(&net, places);
        }
    }
}

#[test]
fn sequential_and_concurrent_runs_give_a_contested_token_to_the_same_transition() {
    let rankings: [fn(&str) -> Option<f64>; 4] = [
        |_| None,
        |name| (name == "C").then_some(1.0),
        |name| (name != "A").then_some(2.0),
        |name| Some(if name == "B" { f64::MAX } else { 0.0 }),
    ];
    for tie_break in TIE_BREAKS {
        for ranking in rankings {
            let names = ["A", "B", "C"];
            let (mut sequential, _, _, outs) = shared_input(&names, ranking, tie_break);
            drivers::run(&mut sequential, Mode::Sequential, Limits::default())
                .expect("nothing fails");
            let (mut concurrent, _, _, _) = shared_input(&names, ranking, tie_break);
            concurrently(&mut concurrent);
            assert_eq!(
                winner(&concurrent, &outs),
                winner(&sequential, &outs),
                "{tie_break:?}"
            );
        }
    }
}
