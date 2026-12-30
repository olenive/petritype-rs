//! Deep concurrent firing: the concurrent driver launches the
//! firings of the nets inside a net, at any depth, beside the
//! net's own, onto the one bounded pool of the call, and lands each in the
//! net that launched it, by the way down to it.
//!
//! These tests count the functions that run at once with deadlines, never
//! sleeps: a transition function waits until the functions it should run
//! beside have started, or until [`DEADLINE`], which only a run that cannot
//! overlap them meets. They show the thread limit holding across levels;
//! the busy-token rule for every kind of arc that can read a place of nets,
//! readers and their filters included; a reset arc holding its place until
//! it has had its turn, on nets that never rest, and holding nothing else;
//! each stepping rule, with no net starved, beside the sequential deep
//! step; the same final marking and the same firings as the sequential deep
//! step on confluent nets, under several thread limits; two nets of one
//! name in one token, the failing one named by its id; a failure, a choice
//! that cannot be made and a panic inside, each landing what is in flight;
//! the limits counted at every level; subnets whose ports the net around
//! them uses; three levels; encapsulated nets at every level; and a carried
//! net run on the pool of the run around it.

use std::any::Any;
use std::collections::HashSet;
use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

use petritype::drivers::{self, DriverError, Limits, Mode, RunSignal, RunSummary};
use petritype::{
    BuildError, Event, Filter, Guard, InhibitorArc, Launch, Lent, Nested, Net, NetBuilder, Offered,
    PathStep, PlaceId, PlaceRef, Priority, ReadArc, ResetArc, SelectionFault, Selector, Stepping,
    SurveyArc, TakeArc,
};

/// Long enough for a loaded machine to start every transition function a
/// test waits for. A function waits this long only when the functions it
/// waits for cannot run beside it, and the test then fails on what it
/// counted.
const DEADLINE: Duration = Duration::from_secs(20);

// ----- watching the functions -----------------------------------------------------

/// How many functions have run at once, and on which threads.
#[derive(Default)]
struct Overlap {
    /// Functions running now, and the most there have been at once.
    state: Mutex<(usize, usize)>,
    changed: Condvar,
    threads: Mutex<HashSet<ThreadId>>,
}

impl Overlap {
    /// One transition function: counted in, then held until `together`
    /// functions have been running at once, or the deadline has passed;
    /// then counted out.
    fn call(&self, together: usize) {
        self.threads.lock().unwrap().insert(thread::current().id());
        let deadline = Instant::now() + DEADLINE;
        let mut state = self.state.lock().unwrap();
        state.0 += 1;
        state.1 = state.1.max(state.0);
        self.changed.notify_all();
        while state.1 < together {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            state = self.changed.wait_timeout(state, left).unwrap().0;
        }
        state.0 -= 1;
    }

    fn peak(&self) -> usize {
        self.state.lock().unwrap().1
    }

    fn threads(&self) -> usize {
        self.threads.lock().unwrap().len()
    }
}

/// A count a transition function can wait on, up to the deadline.
#[derive(Default)]
struct Count {
    value: Mutex<usize>,
    changed: Condvar,
}

impl Count {
    fn add(&self) {
        *self.value.lock().unwrap() += 1;
        self.changed.notify_all();
    }

    /// Waits until the count is at least `at_least`, or the deadline.
    fn wait_for(&self, at_least: usize) {
        let deadline = Instant::now() + DEADLINE;
        let mut value = self.value.lock().unwrap();
        while *value < at_least {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            value = self.changed.wait_timeout(value, left).unwrap().0;
        }
    }
}

fn threads(n: usize) -> Mode {
    Mode::ConcurrentWith {
        threads: NonZeroUsize::new(n).expect("not zero"),
    }
}

fn run(net: &mut Net, mode: Mode) -> RunSummary {
    drivers::run(net, mode, Limits::default()).expect("nothing fails")
}

// ----- a few nets -------------------------------------------------------------------

/// An inner net with `jobs` things to do, `Todo -Work-> Done`, `function`
/// called with each job. Its `Todo` is a port.
fn worker(jobs: u32, function: impl Fn(u32) + Send + Sync + 'static) -> Net {
    worker_that(jobs, false, function)
}

/// A [`worker`] whose `Work` is inline or not.
fn worker_that(jobs: u32, inline: bool, function: impl Fn(u32) + Send + Sync + 'static) -> Net {
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    let done = b.place::<u32>("Done");
    b.port(todo);
    b.seed(todo, 0..jobs);
    let mut work = b.transition(
        "Work",
        (TakeArc::new(todo).named("todo"),),
        (done.named("done").passing_on("todo"),),
        move |n: Lent<u32>| {
            function(*n);
            (n.pass_on(),)
        },
    );
    if inline {
        work.inline();
    }
    b.build().expect("a worker")
}

/// A worker whose functions each wait in `overlap` for `together`.
fn overlapping(jobs: u32, overlap: &Arc<Overlap>, together: usize) -> Net {
    let overlap = Arc::clone(overlap);
    worker(jobs, move |_| overlap.call(together))
}

/// An inner net that never comes to rest: `Spin` puts back what it takes,
/// inline or not.
fn spinner(inline: bool) -> Net {
    let mut b = NetBuilder::new();
    let wheel = b.place::<u32>("Wheel");
    b.seed(wheel, [0]);
    let mut spin = b.transition(
        "Spin",
        (TakeArc::new(wheel).named("wheel"),),
        (wheel.named("wheel"),),
        |n: Lent<u32>| (*n + 1,),
    );
    if inline {
        spin.inline();
    }
    b.build().expect("a spinner")
}

/// The tokens of a place in `net`, in order, with the first of each
/// token's nets.
fn nets_in(net: &Net, place: PlaceId) -> Vec<&Net> {
    net.tokens(place)
        .map(|(token, _)| net.nested(place, token).expect("a nested place")[0].1)
        .collect()
}

/// How many tokens a place of `net` named `name` holds.
fn count(net: &Net, name: &str) -> usize {
    net.count(net.place_named(name).expect("a place of that name"))
}

/// Whether nothing is in flight in `net` or in any net inside it.
fn nothing_in_flight(net: &Net) -> bool {
    net.in_flight().is_empty()
        && net.places().all(|(place, info)| {
            if info.subnet {
                return net.subnet(place).is_none_or(nothing_in_flight);
            }
            net.tokens(place).all(|(token, _)| {
                net.nested(place, token)
                    .is_none_or(|nets| nets.iter().all(|(_, inner)| nothing_in_flight(inner)))
            })
        })
}

/// The events of `net`'s log, each unwrapped from every `Nested` and
/// `Subnet` around it, with how deep it was.
fn unwrapped(events: &[Event]) -> Vec<(usize, &Event)> {
    fn open(event: &Event, depth: usize) -> (usize, &Event) {
        match event {
            Event::Nested { event, .. } | Event::Subnet { event, .. } => open(event, depth + 1),
            other => (depth, other),
        }
    }
    events.iter().map(|event| open(event, 0)).collect()
}

// ----- functions that overlap ------------------------------------------------------

#[test]
fn sibling_inner_nets_run_their_functions_at_once_under_each_rule() {
    for stepping in [
        Stepping::InnerFirst,
        Stepping::TakeTurns,
        Stepping::OuterFirst,
    ] {
        let overlap = Arc::new(Overlap::default());
        let mut b = NetBuilder::new();
        let yard = b.place_nested::<Net>("Yard");
        b.seed(yard, (0..4).map(|_| overlapping(1, &overlap, 4)));
        b.stepping(yard, stepping);
        let mut net = b.build().expect("a yard of four workers");

        let summary = run(&mut net, threads(4));

        assert!(summary.quiesced, "{stepping:?}");
        assert_eq!(summary.counts.landed, 4, "{stepping:?}");
        assert_eq!(
            overlap.peak(),
            4,
            "{stepping:?}: the four functions ran at once"
        );
        for inner in nets_in(&net, yard.id()) {
            assert_eq!(count(inner, "Done"), 1, "{stepping:?}");
        }
        assert!(nothing_in_flight(&net));
    }
}

#[test]
fn subnets_and_the_net_around_them_run_their_functions_at_once() {
    let overlap = Arc::new(Overlap::default());
    let mut b = NetBuilder::new();
    let first = b.subnet_place("First", overlapping(1, &overlap, 3));
    let second = b.subnet_place("Second", overlapping(1, &overlap, 3));
    let inbox = b.place::<u32>("Inbox");
    let outbox = b.place::<u32>("Outbox");
    b.seed(inbox, [7]);
    let mine = Arc::clone(&overlap);
    b.transition(
        "Forward",
        (TakeArc::new(inbox).named("inbox"),),
        (outbox.named("outbox").passing_on("inbox"),),
        move |n: Lent<u32>| {
            mine.call(3);
            (n.pass_on(),)
        },
    );
    // Taking turns, the two subnets go beside the net's own sweep.
    b.stepping(first, Stepping::TakeTurns);
    b.stepping(second, Stepping::TakeTurns);
    let mut net = b.build().expect("two subnets beside a transition");

    let summary = run(&mut net, threads(3));

    assert_eq!(summary.counts.landed, 3);
    assert_eq!(
        overlap.peak(),
        3,
        "two subnets' functions and the outer one at once"
    );
    for place in [first.id(), second.id()] {
        assert_eq!(count(net.subnet(place).expect("a subnet"), "Done"), 1);
    }
    assert_eq!(net.count(outbox.id()), 1);
}

#[test]
fn nets_three_levels_down_run_together_and_land_through_every_level() {
    let overlap = Arc::new(Overlap::default());
    // Two middle nets, each with two bottom workers in an inner-first place.
    let middle = |overlap: &Arc<Overlap>| {
        let mut b = NetBuilder::new();
        let bench = b.place_nested::<Net>("Bench");
        b.seed(bench, (0..2).map(|_| overlapping(1, overlap, 4)));
        b.build().expect("a middle net")
    };
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    b.seed(yard, [middle(&overlap), middle(&overlap)]);
    let mut net = b.build().expect("three levels");
    net.record_events(true);

    let summary = run(&mut net, threads(4));

    assert_eq!(summary.counts.landed, 4);
    assert_eq!(overlap.peak(), 4, "the four bottom functions at once");
    let events: Vec<Event> = net.drain_events().collect();
    let landed = unwrapped(&events)
        .into_iter()
        .filter(|(depth, event)| *depth == 2 && matches!(event, Event::Landed { .. }))
        .count();
    assert_eq!(landed, 4, "each landing told two levels up");
    assert!(nothing_in_flight(&net));
}

#[test]
fn run_indefinitely_runs_sibling_inner_nets_at_once() {
    let overlap = Arc::new(Overlap::default());
    let mut b = NetBuilder::new();
    let yard = b.place_nested::<Net>("Yard");
    b.seed(yard, (0..3).map(|_| overlapping(1, &overlap, 3)));
    let mut net = b.build().expect("a yard");
    let signal = RunSignal::new();
    let summary = drivers::run_indefinitely(&mut net, threads(3), None, &signal, |net| {
        let done: usize = nets_in(net, yard.id())
            .iter()
            .map(|inner| count(inner, "Done"))
            .sum();
        if done == 3 {
            signal.stop();
        }
    })
    .expect("nothing fails");
    assert_eq!(summary.counts.landed, 3);
    assert_eq!(overlap.peak(), 3);
}

// ----- the thread limit -----------------------------------------------------------

/// A crew member: a worker with `jobs`, and an inner-first `Tools` place
/// holding a tool with `tool_jobs`, every transition function waiting in
/// `overlap`.
fn crew_member(jobs: u32, tool_jobs: u32, overlap: &Arc<Overlap>, together: usize) -> Net {
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    let done = b.place::<u32>("Done");
    let tools = b.place_nested::<Net>("Tools");
    b.seed(todo, 0..jobs);
    b.seed(tools, [overlapping(tool_jobs, overlap, together)]);
    let mine = Arc::clone(overlap);
    b.transition(
        "Work",
        (TakeArc::new(todo).named("todo"),),
        (done.named("done").passing_on("todo"),),
        move |n: Lent<u32>| {
            mine.call(together);
            (n.pass_on(),)
        },
    );
    b.build().expect("a crew member")
}

#[test]
fn the_thread_limit_holds_across_levels() {
    for limit in [1, 2, 3, 5] {
        let overlap = Arc::new(Overlap::default());
        let mut b = NetBuilder::new();
        // Four functions of the net's own, three crew members with two jobs
        // each, and each member's tool with two: sixteen functions, three
        // levels.
        for i in 0..4 {
            let inbox = b.place::<u32>(format!("In{i}"));
            let out = b.place::<u32>(format!("Out{i}"));
            b.seed(inbox, [i]);
            let mine = Arc::clone(&overlap);
            b.transition(
                format!("Own{i}"),
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out").passing_on("inbox"),),
                move |n: Lent<u32>| {
                    mine.call(limit);
                    (n.pass_on(),)
                },
            );
        }
        let crew = b.place_nested::<Net>("Crew");
        b.seed(crew, (0..3).map(|_| crew_member(2, 2, &overlap, limit)));
        b.stepping(crew, Stepping::TakeTurns);
        let mut net = b.build().expect("three levels of functions");

        let summary = run(&mut net, threads(limit));

        assert!(summary.quiesced, "limit {limit}");
        assert_eq!(
            summary.counts.landed, 16,
            "limit {limit}: every function ran"
        );
        assert_eq!(
            overlap.peak(),
            limit,
            "limit {limit}: as many at once as the limit"
        );
        assert!(
            overlap.threads() <= limit,
            "limit {limit}: {} threads",
            overlap.threads()
        );
        assert!(nothing_in_flight(&net));
    }
}

// ----- the busy-token rule ------------------------------------------------------

/// A token that carries a net, with a name a filter can choose it by.
#[derive(Debug)]
struct Unit {
    name: String,
    net: Net,
}

impl Nested for Unit {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("unit", &self.net)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("unit", &mut self.net)]
    }
}

/// Every kind of arc that can read a place of nets, and a take that passes
/// the token back on to its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Take,
    TakeFiltered,
    ResetAtLeastOne,
    Reset,
    PassOn,
    PassOnFiltered,
    Read,
    ReadFiltered,
    Survey,
}

impl Kind {
    fn reads(self) -> bool {
        matches!(self, Kind::Read | Kind::ReadFiltered | Kind::Survey)
    }
}

/// What the arc under test was handed.
#[derive(Default)]
struct Handed {
    /// Firings of the transition under test.
    fired: AtomicUsize,
    /// Units it was handed with a firing in flight inside.
    in_flight: AtomicUsize,
    /// Units it was handed with nothing in flight, by name.
    at_rest: Mutex<Vec<String>>,
}

impl Handed {
    fn hand(&self, unit: &Unit) {
        if unit.net.in_flight().is_empty() {
            self.at_rest.lock().unwrap().push(unit.name.clone());
        } else {
            self.in_flight.fetch_add(1, Ordering::SeqCst);
        }
    }
}

/// A take-turns place of two units: `a`, whose one `Work` waits for three
/// `Tick`s of the net around it before it lands, and `b`, idle. Beside it,
/// `Tick` three times, and `Under test`, which reads the place through an
/// arc of `kind` and has a token each in `Once` for two firings, held back
/// by an inhibitor arc until `a` has launched its work: the inhibitor sees
/// `a` busy or not, and holds nothing. It launches in the pass after `a`
/// launched, with at most two `Tick`s fired, so `a` is busy then. `Watch`'s
/// read arc would read `a` only while its firing is in flight, which a read
/// arc passes over, so it never fires. With `waits` false, `a` does not
/// wait, for a sequential run, which fires `Tick` in other steps.
fn busy_net(kind: Kind, waits: bool) -> (Net, Arc<Handed>, Arc<AtomicUsize>) {
    let ticks = Arc::new(Count::default());
    let handed = Arc::new(Handed::default());
    let watched = Arc::new(AtomicUsize::new(0));
    let waiting = Arc::clone(&ticks);
    let a = worker(1, move |_| {
        if waits {
            waiting.wait_for(3);
        }
    });
    let b_net = worker(0, |_| {});

    let mut b = NetBuilder::new();
    let units = b.place_nested::<Unit>("Units");
    let once = b.place::<()>("Once");
    let clock = b.place::<u32>("Clock");
    let looks = b.place::<()>("Looks");
    b.key(units, "name", |unit: &Unit| unit.name.clone());
    b.seed(
        units,
        [
            Unit {
                name: "a".to_owned(),
                net: a,
            },
            Unit {
                name: "b".to_owned(),
                net: b_net,
            },
        ],
    );
    b.stepping(units, Stepping::TakeTurns);
    b.seed(once, [(), ()]);
    b.seed(clock, 0..3);
    b.seed(looks, [()]);
    b.transition(
        "Tick",
        (TakeArc::new(clock).named("clock"),),
        (),
        move |_: Lent<u32>| ticks.add(),
    );

    let just_a = || Filter::equal("name", "a");
    let mine = Arc::clone(&handed);
    let mut under_test = match kind {
        Kind::Take => b.transition(
            "Under test",
            (
                TakeArc::new(once).named("once"),
                TakeArc::new(units).named("units"),
            ),
            (),
            move |_: Lent<()>, unit: Lent<Unit>| {
                mine.hand(&unit);
                mine.fired.fetch_add(1, Ordering::SeqCst);
            },
        ),
        Kind::TakeFiltered => b.transition(
            "Under test",
            (
                TakeArc::new(once).named("once"),
                TakeArc::new(units).filter(just_a()).named("units"),
            ),
            (),
            move |_: Lent<()>, unit: Lent<Unit>| {
                mine.hand(&unit);
                mine.fired.fetch_add(1, Ordering::SeqCst);
            },
        ),
        Kind::ResetAtLeastOne | Kind::Reset => {
            let function = move |_: Lent<()>, every: Vec<Lent<Unit>>| {
                every.iter().for_each(|unit| mine.hand(unit));
                mine.fired.fetch_add(1, Ordering::SeqCst);
            };
            if kind == Kind::ResetAtLeastOne {
                b.transition(
                    "Under test",
                    (
                        TakeArc::new(once).named("once"),
                        ResetArc::new(units).at_least(1).named("units"),
                    ),
                    (),
                    function,
                )
            } else {
                b.transition(
                    "Under test",
                    (
                        TakeArc::new(once).named("once"),
                        ResetArc::new(units).named("units"),
                    ),
                    (),
                    function,
                )
            }
        }
        Kind::PassOn => b.transition(
            "Under test",
            (
                TakeArc::new(once).named("once"),
                TakeArc::new(units).named("units"),
            ),
            (units.named("units").passing_on("units"),),
            move |_: Lent<()>, unit: Lent<Unit>| {
                mine.hand(&unit);
                mine.fired.fetch_add(1, Ordering::SeqCst);
                (unit.pass_on(),)
            },
        ),
        Kind::PassOnFiltered => b.transition(
            "Under test",
            (
                TakeArc::new(once).named("once"),
                TakeArc::new(units).filter(just_a()).named("units"),
            ),
            (units.named("units").passing_on("units"),),
            move |_: Lent<()>, unit: Lent<Unit>| {
                mine.hand(&unit);
                mine.fired.fetch_add(1, Ordering::SeqCst);
                (unit.pass_on(),)
            },
        ),
        Kind::Read => b.transition(
            "Under test",
            (
                TakeArc::new(once).named("once"),
                ReadArc::new(units).named("units"),
            ),
            (),
            move |_: Lent<()>, unit: &Unit| {
                mine.hand(unit);
                mine.fired.fetch_add(1, Ordering::SeqCst);
            },
        ),
        Kind::ReadFiltered => b.transition(
            "Under test",
            (
                TakeArc::new(once).named("once"),
                ReadArc::new(units).filter(just_a()).named("units"),
            ),
            (),
            move |_: Lent<()>, unit: &Unit| {
                mine.hand(unit);
                mine.fired.fetch_add(1, Ordering::SeqCst);
            },
        ),
        Kind::Survey => b.transition(
            "Under test",
            (
                TakeArc::new(once).named("once"),
                SurveyArc::new(units).named("units"),
            ),
            (),
            move |_: Lent<()>, every: Vec<&Unit>| {
                every.iter().for_each(|unit| mine.hand(unit));
                mine.fired.fetch_add(1, Ordering::SeqCst);
            },
        ),
    };
    // Held back until `a` has launched its work, and so has no job left.
    under_test.inhibitor(
        InhibitorArc::new(units)
            .filter(Filter::all_of([
                just_a(),
                Filter::function("work_left", |unit: &Unit| count(&unit.net, "Todo") > 0),
            ]))
            .named("a_not_launched"),
    );
    // A read arc passes over a token whose net has a firing in flight, so
    // this filter, which passes `a` only then, never sees it.
    let seen = Arc::clone(&watched);
    b.transition(
        "Watch",
        (
            TakeArc::new(looks).named("looks"),
            ReadArc::new(units)
                .filter(Filter::all_of([
                    just_a(),
                    Filter::function("busy", |unit: &Unit| !unit.net.in_flight().is_empty()),
                ]))
                .named("a"),
        ),
        (),
        move |_: Lent<()>, _: &Unit| {
            seen.fetch_add(1, Ordering::SeqCst);
        },
    );
    (b.build().expect("a busy net"), handed, watched)
}

#[test]
fn a_token_with_a_firing_in_flight_inside_is_passed_over_by_takes_that_consume_it() {
    for kind in [Kind::Take, Kind::TakeFiltered] {
        let (mut net, handed, watched) = busy_net(kind, true);
        let summary = run(&mut net, threads(4));
        assert!(summary.quiesced, "{kind:?}");
        assert_eq!(
            handed.in_flight.load(Ordering::SeqCst),
            0,
            "{kind:?}: never handed a unit with a firing in flight"
        );
        let at_rest = handed.at_rest.lock().unwrap().clone();
        if kind == Kind::TakeFiltered {
            // Only `a` passes the filter: the transition waited for its
            // firing to land.
            assert_eq!(at_rest.first().map(String::as_str), Some("a"), "{kind:?}");
            // Nothing is left once `a` is gone.
            assert_eq!(handed.fired.load(Ordering::SeqCst), 1, "{kind:?}");
        } else {
            // The front token, passing `a` over as if it were not there
            // while it was busy: `b` first.
            assert_eq!(
                at_rest.first().map(String::as_str),
                Some("b"),
                "{kind:?}: {at_rest:?}"
            );
        }
        assert_eq!(
            watched.load(Ordering::SeqCst),
            0,
            "{kind:?}: a read arc passed `a` over while it was busy"
        );
        assert!(nothing_in_flight(&net), "{kind:?}");
    }
}

/// `a`, the front token, is taken with its `Work` in flight, which lands in
/// it once it is back in its place (`rules/enabling.md` 8).
#[test]
fn a_token_with_a_firing_in_flight_inside_is_taken_by_an_arc_that_only_passes_it_on() {
    for kind in [Kind::PassOn, Kind::PassOnFiltered] {
        let (mut net, handed, watched) = busy_net(kind, true);
        let summary = run(&mut net, threads(4));
        assert!(summary.quiesced, "{kind:?}");
        assert!(
            handed.in_flight.load(Ordering::SeqCst) >= 1,
            "{kind:?}: handed `a` with its firing in flight"
        );
        assert_eq!(handed.fired.load(Ordering::SeqCst), 2, "{kind:?}");
        let units = net.place_named("Units").unwrap();
        let (front, unit) = net.tokens(units).next().unwrap();
        let unit = unit.downcast_ref::<Unit>().unwrap();
        assert_eq!(unit.name, "a", "{kind:?}: back where it stood");
        let inside = net.nested(units, front).unwrap()[0].1;
        assert_eq!(count(inside, "Done"), 1, "{kind:?}: its work landed");
        // `Tick` three times, `Under test` twice, and `Work`.
        assert_eq!(summary.counts.landed, 6, "{kind:?}");
        assert_eq!(
            watched.load(Ordering::SeqCst),
            0,
            "{kind:?}: a read arc passed `a` over while it was busy"
        );
        assert!(nothing_in_flight(&net), "{kind:?}");
    }
}

#[test]
fn a_reset_arc_with_or_without_a_least_waits_until_every_token_of_its_place_has_landed() {
    // `a` is busy until three `Tick`s have fired. Neither arc takes `b`
    // alone meanwhile, nor fires on nothing: each takes both once `a` has
    // landed, `a` first, as the place holds them.
    for kind in [Kind::ResetAtLeastOne, Kind::Reset] {
        let (mut net, handed, watched) = busy_net(kind, true);
        let summary = run(&mut net, threads(4));
        assert!(summary.quiesced, "{kind:?}");
        assert_eq!(
            handed.in_flight.load(Ordering::SeqCst),
            0,
            "{kind:?}: never handed a unit with a firing in flight"
        );
        assert_eq!(*handed.at_rest.lock().unwrap(), ["a", "b"], "{kind:?}");
        // With a least of 1 it has nothing left to take; with none it fires
        // once more, on the place it emptied, with its second token in `Once`.
        let fired = if kind == Kind::ResetAtLeastOne { 1 } else { 2 };
        assert_eq!(handed.fired.load(Ordering::SeqCst), fired, "{kind:?}");
        assert_eq!(
            watched.load(Ordering::SeqCst),
            0,
            "{kind:?}: a read arc passed `a` over while it was busy"
        );
        assert!(nothing_in_flight(&net), "{kind:?}");
    }
}

#[test]
fn a_reset_arc_whose_place_holds_only_busy_tokens_waits_for_them_rather_than_take_nothing() {
    // One unit, whose one `Work` lands only once `Tick` has fired three
    // times; the guard of `Drain`, handed every unit, lets it go once that
    // work has launched.
    let ticks = Arc::new(Count::default());
    let waiting = Arc::clone(&ticks);
    let unit = worker(1, move |_| waiting.wait_for(3));
    let mut b = NetBuilder::new();
    let units = b.place_nested::<Net>("Units");
    let once = b.place::<()>("Once");
    let clock = b.place::<u32>("Clock");
    b.seed(units, [unit]);
    b.stepping(units, Stepping::TakeTurns);
    b.seed(once, [()]);
    b.seed(clock, 0..3);
    b.transition(
        "Tick",
        (TakeArc::new(clock).named("clock"),),
        (),
        move |_: Lent<u32>| ticks.add(),
    );
    let drained = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&drained);
    b.transition(
        "Drain",
        (
            TakeArc::new(once).named("once"),
            ResetArc::new(units).named("units"),
        ),
        (),
        move |_: Lent<()>, nets: Vec<Lent<Net>>| {
            let done: Vec<usize> = nets.iter().map(|net| count(net, "Done")).collect();
            seen.lock().unwrap().push(done);
        },
    )
    .guard(Guard::function(
        "launched",
        ("units",),
        |units: &[&Net]| units.iter().all(|unit| count(unit, "Todo") == 0),
    ));
    let mut net = b.build().expect("a net with a reset arc");

    let summary = run(&mut net, threads(4));
    assert!(summary.quiesced);
    // One firing, handed the unit with its work done, never an empty list.
    assert_eq!(*drained.lock().unwrap(), [vec![1]]);
    assert_eq!(net.count(units.id()), 0);
    assert!(nothing_in_flight(&net));
}

#[test]
fn a_token_with_a_firing_in_flight_inside_is_passed_over_by_readers() {
    // A reader holds its token until it lands, and a net a reader holds
    // takes no landing, so every arc passes over a busy token: `Read`
    // reads `b`, the token behind `a`, `ReadFiltered`, whose filter accepts
    // `a` alone, waits for `a`, and the survey is handed `b` alone while `a`
    // is busy.
    for kind in [Kind::Read, Kind::ReadFiltered, Kind::Survey] {
        assert!(kind.reads());
        let (mut net, handed, watched) = busy_net(kind, true);
        let summary = run(&mut net, threads(4));
        assert!(summary.quiesced, "{kind:?}");
        assert_eq!(
            handed.in_flight.load(Ordering::SeqCst),
            0,
            "{kind:?}: never lent a unit with a firing in flight"
        );
        let at_rest = handed.at_rest.lock().unwrap().clone();
        let first = if kind == Kind::ReadFiltered { "a" } else { "b" };
        assert_eq!(
            at_rest.first().map(String::as_str),
            Some(first),
            "{kind:?}: {at_rest:?}"
        );
        // A read takes nothing, so each token in `Once` is one firing.
        assert_eq!(handed.fired.load(Ordering::SeqCst), 2, "{kind:?}");
        assert_eq!(watched.load(Ordering::SeqCst), 0, "{kind:?}");
        assert_eq!(net.count(net.place_named("Units").unwrap()), 2);
        assert!(nothing_in_flight(&net), "{kind:?}");
    }
}

#[test]
fn a_transition_that_could_only_use_busy_tokens_waits_and_the_others_go_on() {
    // `Take` with `a` busy takes `b`, the token behind it; `TakeFiltered`,
    // whose filter accepts `a` alone, waits for `a`. Both end with every
    // unit taken once it was at rest.
    let (mut net, handed, _) = busy_net(Kind::Take, true);
    run(&mut net, threads(4));
    assert_eq!(*handed.at_rest.lock().unwrap(), ["b", "a"]);
    let (mut net, handed, _) = busy_net(Kind::TakeFiltered, true);
    run(&mut net, threads(4));
    assert_eq!(*handed.at_rest.lock().unwrap(), ["a"]);
    assert_eq!(handed.fired.load(Ordering::SeqCst), 1);
}

#[test]
fn the_sequential_driver_chooses_as_it_always_did() {
    // Nothing is ever in flight between two sequential steps, so the same
    // net hands `Take` the front unit, `a`, once it has done its work.
    let (mut net, handed, watched) = busy_net(Kind::Take, false);
    let summary = run(&mut net, Mode::Sequential);
    assert!(summary.quiesced);
    assert_eq!(*handed.at_rest.lock().unwrap(), ["a", "b"]);
    assert_eq!(
        watched.load(Ordering::SeqCst),
        0,
        "never in flight to watch"
    );
}

// ----- a reset arc holds its place ------------------------------------------------

/// Two legs that hand a baton to each other, so that, while both may
/// launch, one of them always has a transition function in flight: the
/// `k`th function of leg 0 waits until leg 1 has started `k` times, and the
/// `k`th of leg 1 until leg 0 has started `k + 1` times. A function waits
/// at most its patience, or until the relay is released; only a leg that
/// may not launch, because the driver holds its net still or has stopped
/// launching, makes the other wait that long.
struct Relay {
    legs: Mutex<Legs>,
    changed: Condvar,
    patience: Duration,
    /// Released once this many functions have landed, so that a run that
    /// its limit ends does not leave a leg waiting out its patience.
    release_at: Option<usize>,
}

#[derive(Default)]
struct Legs {
    started: [usize; 2],
    landed: usize,
    /// Functions that waited out their patience.
    waited_out: usize,
    /// How many functions had landed when the first had waited [`STALL`].
    stalled_at: Option<usize>,
    released: bool,
}

/// How long a leg waits before it counts as stalled: far longer than the
/// other leg takes to start while it may.
const STALL: Duration = Duration::from_millis(10);

impl Relay {
    fn new(patience: Duration) -> Arc<Relay> {
        Relay::released_at(patience, None)
    }

    fn released_at(patience: Duration, release_at: Option<usize>) -> Arc<Relay> {
        Arc::new(Relay {
            legs: Mutex::default(),
            changed: Condvar::new(),
            patience,
            release_at,
        })
    }

    /// One transition function of leg `side`, waiting for the other leg
    /// when `waits`: true when it waited out its patience.
    fn leg(&self, side: usize, waits: bool) -> bool {
        let mut legs = self.legs.lock().unwrap();
        legs.started[side] += 1;
        let needed = legs.started[side] + side;
        self.changed.notify_all();
        let since = Instant::now();
        let deadline = since + self.patience;
        let mut waited_out = false;
        let released =
            |legs: &Legs| legs.released || self.release_at.is_some_and(|at| legs.landed >= at);
        while waits && !released(&legs) && legs.started[1 - side] < needed {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                waited_out = true;
                legs.waited_out += 1;
                break;
            }
            legs = self.changed.wait_timeout(legs, left.min(STALL)).unwrap().0;
            if since.elapsed() >= STALL && legs.stalled_at.is_none() {
                legs.stalled_at = Some(legs.landed);
                self.changed.notify_all();
            }
        }
        legs.landed += 1;
        self.changed.notify_all();
        waited_out
    }

    /// Lets every transition function go at once, from now on.
    fn release(&self) {
        self.legs.lock().unwrap().released = true;
        self.changed.notify_all();
    }

    /// Waits until `at_least` functions have landed, or the deadline.
    fn wait_landed(&self, at_least: usize) {
        let deadline = Instant::now() + DEADLINE;
        let mut legs = self.legs.lock().unwrap();
        while legs.landed < at_least {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            legs = self.changed.wait_timeout(legs, left).unwrap().0;
        }
    }

    fn landed(&self) -> usize {
        self.legs.lock().unwrap().landed
    }

    fn waited_out(&self) -> usize {
        self.legs.lock().unwrap().waited_out
    }

    fn stalled_at(&self) -> Option<usize> {
        self.legs.lock().unwrap().stalled_at
    }
}

/// A net that never comes to rest: for each of `sides`, `Run <side>` takes
/// its lap and puts it back, each transition function a leg of `relay` on
/// that side, waiting for the other leg when `waits`. With `fails`, a
/// function that waited out its patience fails.
fn legs(relay: &Arc<Relay>, sides: &[usize], waits: bool, fails: bool) -> Net {
    let mut b = NetBuilder::new();
    for &side in sides {
        let lap = b.place::<u32>(format!("Lap {side}"));
        b.seed(lap, [0]);
        let relay = Arc::clone(relay);
        b.transition(
            format!("Run {side}"),
            (TakeArc::new(lap).named("lap"),),
            (lap.named("lap"),),
            move |n: Lent<u32>| -> Result<(u32,), Broken> {
                if relay.leg(side, waits) && fails {
                    Err(Broken)
                } else {
                    Ok((*n + 1,))
                }
            },
        );
    }
    b.build().expect("a runner")
}

/// The two shapes of nets that never rest: two nets of one leg each, or
/// one net whose two legs are in flight at once.
fn runners(relay: &Arc<Relay>, two_nets: bool, waits: bool, fails: bool) -> Vec<Net> {
    if two_nets {
        vec![
            legs(relay, &[0], waits, fails),
            legs(relay, &[1], waits, fails),
        ]
    } else {
        vec![legs(relay, &[0, 1], waits, fails)]
    }
}

/// For each firing of `Drain`: how many nets it took, and how many of them
/// had a firing in flight.
type Drained = Arc<Mutex<Vec<(usize, usize)>>>;

/// A net under construction whose `Field`, under `stepping`, holds `nets`,
/// and whose `Drain` takes every one of them, its one token in `Once`, once
/// `guard` lets it and, with `held_back`, while the place of that name
/// holds no token.
struct Meet {
    b: NetBuilder,
    field: PlaceId,
    once: PlaceRef<()>,
    held_back: Option<PlaceRef<()>>,
    drained: Drained,
}

fn meet(stepping: Stepping, nets: Vec<Net>, guard: Guard, held_back: Option<&str>) -> Meet {
    let mut b = NetBuilder::new();
    let field = b.place_nested::<Net>("Field");
    let once = b.place::<()>("Once");
    let held_back = held_back.map(|name| b.place::<()>(name));
    b.seed(field, nets);
    b.stepping(field, stepping);
    b.seed(once, [()]);
    let drained = Drained::default();
    let seen = Arc::clone(&drained);
    let mut drain = b.transition(
        "Drain",
        (
            TakeArc::new(once).named("once"),
            ResetArc::new(field).named("field"),
        ),
        (),
        move |_: Lent<()>, nets: Vec<Lent<Net>>| {
            let busy = nets.iter().filter(|net| !net.in_flight().is_empty());
            seen.lock().unwrap().push((nets.len(), busy.count()));
        },
    );
    drain.guard(guard);
    if let Some(place) = held_back {
        drain.inhibitor(InhibitorArc::new(place).named("not_held_back"));
    }
    Meet {
        b,
        field: field.id(),
        once,
        held_back,
        drained,
    }
}

/// A guard for `Drain` that lets it go once the nets its arc `arc` would take
/// have landed six firings between them, those of the nets in flight
/// included.
fn after_six(arc: &str) -> Guard {
    Guard::function("after_six", (arc,), |nets: &[&Net]| {
        nets.iter().map(|net| net.counts().landed).sum::<u64>() >= 6
    })
}

#[test]
fn a_reset_arc_on_nets_that_never_rest_holds_their_place_and_takes_it_whole() {
    // Until the hold, whichever leg had its transition function in flight
    // kept `Drain` waiting at every look, and the run went on until its
    // limit.
    let limits = Limits {
        stop_after_n_firings: Some(2_000),
        ..Limits::default()
    };
    for stepping in [Stepping::TakeTurns, Stepping::OuterFirst] {
        for two_nets in [true, false] {
            for mode in [Mode::Sequential, threads(4), Mode::Concurrent] {
                // A sequential step runs one transition function at a time:
                // no leg waits.
                let waits = mode != Mode::Sequential;
                let relay = Relay::new(Duration::from_millis(50));
                let nets = runners(&relay, two_nets, waits, false);
                let whole = nets.len();
                let meet = meet(stepping, nets, after_six("field"), None);
                let mut net = meet.b.build().expect("a meet");
                let case = format!("{stepping:?}, two nets {two_nets}, {mode:?}");

                let summary = drivers::run(&mut net, mode, limits).expect("nothing fails");

                assert!(summary.quiesced, "{case}: `Drain` ended the run");
                assert_eq!(
                    *meet.drained.lock().unwrap(),
                    [(whole, 0)],
                    "{case}: one firing took the whole place, every net at rest"
                );
                assert_eq!(net.count(meet.field), 0, "{case}");
                assert!(nothing_in_flight(&net), "{case}");
            }
        }
    }

    // And in a run that never ends: the hold is kept from round to round.
    let relay = Relay::new(Duration::from_millis(50));
    let meet = meet(
        Stepping::TakeTurns,
        runners(&relay, true, true, false),
        after_six("field"),
        None,
    );
    let mut net = meet.b.build().expect("a meet");
    let signal = RunSignal::new();
    let started = Instant::now();
    let drained = Arc::clone(&meet.drained);
    drivers::run_indefinitely(&mut net, threads(4), None, &signal, |_| {
        // The legs never rest, so the rounds go on and this is asked.
        if !drained.lock().unwrap().is_empty() || started.elapsed() > DEADLINE {
            signal.stop();
        }
    })
    .expect("nothing fails");
    assert_eq!(*meet.drained.lock().unwrap(), [(2, 0)]);
    assert!(nothing_in_flight(&net));
}

/// A reader of nets that never rest holds them still as a taker does: a
/// read arc holds the net it reads, a survey every net it would read,
/// and each reads them at rest.
#[test]
fn a_reader_of_nets_that_never_rest_holds_them_still_and_reads_them_at_rest() {
    let limits = Limits {
        stop_after_n_firings: Some(400),
        ..Limits::default()
    };
    for survey in [false, true] {
        // A read arc reads one net, which runs two legs at once; a survey
        // reads both nets of one leg each.
        let relay = Relay::new(Duration::from_millis(50));
        let nets = runners(&relay, survey, true, false);
        let whole = nets.len();
        let mut b = NetBuilder::new();
        let field = b.place_nested::<Net>("Field");
        let once = b.place::<()>("Once");
        b.seed(field, nets);
        b.stepping(field, Stepping::TakeTurns);
        b.seed(once, [()]);
        let read: Drained = Drained::default();
        let seen = Arc::clone(&read);
        if survey {
            b.transition(
                "Watch",
                (
                    TakeArc::new(once).named("once"),
                    SurveyArc::new(field).at_least(2).named("field"),
                ),
                (),
                move |_: Lent<()>, nets: Vec<&Net>| {
                    let busy = nets.iter().filter(|net| !net.in_flight().is_empty());
                    seen.lock().unwrap().push((nets.len(), busy.count()));
                },
            )
            .guard(after_six("field"));
        } else {
            b.transition(
                "Watch",
                (
                    TakeArc::new(once).named("once"),
                    ReadArc::new(field).named("field"),
                ),
                (),
                move |_: Lent<()>, net: &Net| {
                    seen.lock()
                        .unwrap()
                        .push((1, usize::from(!net.in_flight().is_empty())));
                },
            )
            .guard(Guard::function("after_six", ("field",), |net: &Net| {
                net.counts().landed >= 6
            }));
        }
        let mut net = b.build().expect("a watched field");

        let summary = drivers::run(&mut net, threads(4), limits).expect("nothing fails");

        assert!(!summary.quiesced, "survey {survey}: the nets run on after");
        assert_eq!(
            *read.lock().unwrap(),
            [(whole, 0)],
            "survey {survey}: one firing read every net, each at rest"
        );
        assert_eq!(net.count(once.id()), 0, "survey {survey}");
        assert!(nothing_in_flight(&net), "survey {survey}");
    }
}

#[test]
fn a_reset_arc_on_a_port_of_a_subnet_holds_the_nets_there() {
    // The runners are in the subnet's port, stepped by the subnet's round;
    // the reset arc of the net around reaches them through its window.
    let limits = Limits {
        stop_after_n_firings: Some(2_000),
        ..Limits::default()
    };
    for mode in [threads(4), Mode::Concurrent] {
        let relay = Relay::new(Duration::from_millis(50));
        let mut s = NetBuilder::new();
        let field = s.place_nested::<Net>("Field");
        s.port(field);
        s.seed(field, runners(&relay, true, true, false));
        s.stepping(field, Stepping::TakeTurns);
        let stadium = s.build().expect("a stadium");

        let mut b = NetBuilder::new();
        let stadium = b.subnet_place("Stadium", stadium);
        b.stepping(stadium, Stepping::TakeTurns);
        let gate = b.port_of::<Net>(stadium, "Field");
        let once = b.place::<()>("Once");
        b.seed(once, [()]);
        let drained = Drained::default();
        let seen = Arc::clone(&drained);
        b.transition(
            "Drain",
            (
                TakeArc::new(once).named("once"),
                ResetArc::new(gate).named("gate"),
            ),
            (),
            move |_: Lent<()>, nets: Vec<Lent<Net>>| {
                let busy = nets.iter().filter(|net| !net.in_flight().is_empty());
                seen.lock().unwrap().push((nets.len(), busy.count()));
            },
        )
        .guard(after_six("gate"));
        let mut net = b.build().expect("a stadium in a net");

        let summary = drivers::run(&mut net, mode, limits).expect("no failure");

        assert!(summary.quiesced, "{mode:?}: `Drain` ended the run");
        assert_eq!(*drained.lock().unwrap(), [(2, 0)], "{mode:?}");
        assert_eq!(net.count(gate.id()), 0, "{mode:?}");
        assert!(nothing_in_flight(&net), "{mode:?}");
    }
}

#[test]
fn a_reset_arc_that_could_not_fire_anyway_holds_nothing_and_a_hold_lapses_when_it_cannot() {
    let limits = Limits {
        stop_after_n_firings: Some(200),
        ..Limits::default()
    };
    // Three functions at once at most: two legs and `Tick`.
    for mode in [threads(4), threads(8)] {
        // A guard that is never true holds nothing: no leg waits out a
        // patience of the whole deadline, which only a hold would make it
        // do before the relay is released near the limit.
        for stepping in [Stepping::TakeTurns, Stepping::OuterFirst] {
            let relay = Relay::released_at(DEADLINE, Some(190));
            let never = Guard::function("never", ("field",), |_: &[&Net]| false);
            let meet = meet(stepping, runners(&relay, true, true, false), never, None);
            let mut net = meet.b.build().expect("a meet");
            let summary = drivers::run(&mut net, mode, limits).expect("no failure");
            assert!(
                !summary.quiesced,
                "{mode:?}, {stepping:?}: the runners never rest"
            );
            assert_eq!(summary.counts.landed, 200, "{mode:?}, {stepping:?}");
            assert_eq!(relay.waited_out(), 0, "{mode:?}, {stepping:?}: never held");
            assert!(meet.drained.lock().unwrap().is_empty());
        }

        // A reset arc that waits holds its place, and the leg in flight stalls,
        // its partner held. Then, while it waits, an inhibitor arc holds it
        // back, or `Claim` takes its other input: the hold lapses, the
        // partner launches, and the stalled leg lands long before its
        // patience of the whole deadline. `Tick`, of the net around, keeps
        // the driver looking meanwhile, and puts a token in `Stalled` once
        // a leg has stalled, for the inhibitor arc or for `Claim`.
        for claimed in [false, true] {
            let relay = Relay::released_at(DEADLINE, Some(150));
            let mut meet = meet(
                Stepping::TakeTurns,
                runners(&relay, true, true, false),
                after_six("field"),
                (!claimed).then_some("Stalled"),
            );
            let stalled = match meet.held_back {
                Some(place) => place,
                None => meet.b.place::<()>("Stalled"),
            };
            if claimed {
                meet.b.transition(
                    "Claim",
                    (
                        TakeArc::new(meet.once).named("once"),
                        ReadArc::new(stalled).named("stalled"),
                    ),
                    (),
                    |_: Lent<()>, _: &()| {},
                );
            }
            let clock = meet.b.place::<u32>("Clock");
            meet.b.seed(clock, [0]);
            let watched = Arc::clone(&relay);
            meet.b.transition(
                "Tick",
                (TakeArc::new(clock).named("clock"),),
                (clock.named("clock"), stalled.named("stalled").at_most(1)),
                move |n: Lent<u32>| {
                    thread::sleep(Duration::from_millis(1));
                    (*n + 1, watched.stalled_at().is_some().then_some(()))
                },
            );
            let mut net = meet.b.build().expect("a meet");
            let limits = Limits {
                stop_after_n_firings: Some(2_000),
                ..Limits::default()
            };
            let summary = drivers::run(&mut net, mode, limits).expect("no failure");
            let case = format!("{mode:?}, claimed {claimed}");
            assert!(!summary.quiesced, "{case}");
            assert!(
                meet.drained.lock().unwrap().is_empty(),
                "{case}: never fired"
            );
            let held_at = relay.stalled_at().expect("a leg was held");
            assert_eq!(
                relay.waited_out(),
                0,
                "{case}: the hold lapsed while it waited"
            );
            assert!(
                relay.landed() >= held_at + 100,
                "{case}: the runners went on after the hold lapsed: {} after {held_at}",
                relay.landed()
            );
        }
    }
}

#[test]
fn a_hold_keeps_back_only_the_nets_of_its_place() {
    // Five functions wait at once at most: four legs and the desk's job.
    for mode in [threads(6), threads(16)] {
        // Two fields of runners, each with a reset arc, and a desk whose worker
        // waits until both `Drain`s may go; its last job releases both
        // relays, which a held leg waits for, its patience the whole
        // deadline. So both `Drain`s fire only if the desk's worker went on
        // while both fields were held.
        let relays = [Relay::new(DEADLINE), Relay::new(DEADLINE)];
        let mut b = NetBuilder::new();
        let mut drained = Vec::new();
        for (i, relay) in relays.iter().enumerate() {
            let field = b.place_nested::<Net>(format!("Field {i}"));
            let once = b.place::<()>(format!("Once {i}"));
            b.seed(field, runners(relay, true, true, false));
            b.stepping(field, Stepping::TakeTurns);
            b.seed(once, [()]);
            let seen = Drained::default();
            let mine = Arc::clone(&seen);
            b.transition(
                format!("Drain {i}"),
                (
                    TakeArc::new(once).named("once"),
                    ResetArc::new(field).named("field"),
                ),
                (),
                move |_: Lent<()>, nets: Vec<Lent<Net>>| {
                    let busy = nets.iter().filter(|net| !net.in_flight().is_empty());
                    mine.lock().unwrap().push((nets.len(), busy.count()));
                },
            )
            .guard(after_six("field"));
            drained.push(seen);
        }
        let desk = b.place_nested::<Net>("Desk");
        let gate = relays.clone();
        b.seed(
            desk,
            [worker(3, move |job| {
                gate.iter().for_each(|relay| relay.wait_landed(6));
                if job == 2 {
                    gate.iter().for_each(|relay| relay.release());
                }
            })],
        );
        b.stepping(desk, Stepping::TakeTurns);
        let mut net = b.build().expect("two fields and a desk");

        let summary = run(&mut net, mode);

        assert!(summary.quiesced, "{mode:?}");
        for (i, relay) in relays.iter().enumerate() {
            assert_eq!(*drained[i].lock().unwrap(), [(2, 0)], "{mode:?}, field {i}");
            assert_eq!(
                relay.waited_out(),
                0,
                "{mode:?}, field {i}: released, not waited out"
            );
        }
        assert_eq!(count(nets_in(&net, desk.id())[0], "Done"), 3, "{mode:?}");
    }
}

/// Lets functions through one at a time by permit, or all once opened.
#[derive(Default)]
struct Permits {
    /// Permits not yet used, and whether every transition function may go.
    state: Mutex<(usize, bool)>,
    changed: Condvar,
}

impl Permits {
    /// One transition function: waits for a permit, or the deadline.
    fn pass(&self) {
        let deadline = Instant::now() + DEADLINE;
        let mut state = self.state.lock().unwrap();
        while state.0 == 0 && !state.1 {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            state = self.changed.wait_timeout(state, left).unwrap().0;
        }
        state.0 = state.0.saturating_sub(1);
    }

    fn give(&self, permits: usize) {
        self.state.lock().unwrap().0 += permits;
        self.changed.notify_all();
    }

    fn open(&self) {
        self.state.lock().unwrap().1 = true;
        self.changed.notify_all();
    }
}

/// The hold lasts until its transition has been offered. One thread: `Busy`
/// and the spinner's `Spin` share it, half each. `Take` waits for the
/// spinner's token while `Spin` is in flight, and once `Spin` lands it
/// waits for a whole thread, which `Busy` keeps half of. The spinner stays
/// held still, so `Spin` does not take the freed half and busy the token
/// again before `Take` is offered. `Spin` returns only once a round has
/// offered `Take` while it was in flight: a round lands what has come home
/// before it launches, and would land it first.
#[test]
fn a_hold_lasts_while_its_transition_waits_for_a_thread() {
    let spin = Arc::new(Permits::default());
    let busy = Arc::new(Permits::default());

    let mut inner = NetBuilder::new();
    let wheel = inner.place::<u32>("Wheel");
    inner.seed(wheel, [0]);
    let permits = Arc::clone(&spin);
    inner
        .transition(
            "Spin",
            (TakeArc::new(wheel).named("wheel"),),
            (wheel.named("wheel"),),
            move |n: Lent<u32>| {
                permits.pass();
                (*n + 1,)
            },
        )
        .per_thread(2);
    let spinner = inner.build().expect("a spinner");

    let mut b = NetBuilder::new();
    let spinners = b.place_nested::<Net>("Spinners");
    let chores = b.place::<()>("Chores");
    let armed = b.place::<()>("Armed");
    let go = b.place::<()>("Go");
    let done = b.place::<()>("Done");
    b.seed(spinners, [spinner]);
    b.stepping(spinners, Stepping::TakeTurns);
    b.seed(chores, [()]);
    b.seed(armed, [()]);
    let permits = Arc::clone(&busy);
    b.transition(
        "Busy",
        (TakeArc::new(chores).named("chore"),),
        (),
        move |_: Lent<()>| permits.pass(),
    )
    .per_thread(2);
    // Lands in the first round, so that `Take` is firable only once `Spin`
    // is in flight.
    b.transition(
        "Arm",
        (TakeArc::new(armed).named("armed"),),
        (go.named("go"),),
        |_: Lent<()>| ((),),
    )
    .inline();
    b.transition(
        "Take",
        (
            TakeArc::new(spinners).named("spinner"),
            TakeArc::new(go).named("go"),
        ),
        (done.named("done"),),
        |_: Lent<Net>, _: Lent<()>| ((),),
    );
    let mut net = b.build().expect("a yard");

    let signal = RunSignal::new();
    let mut rounds = 0;
    let mut spin_landed = false;
    let mut spins_before_take = None;
    let summary = drivers::run_indefinitely(&mut net, threads(1), None, &signal, |net| {
        rounds += 1;
        if rounds == 3 {
            // The second round is over: `Spin` is in flight, and `Take`,
            // firable, has waited for its token.
            spin.give(1);
        }
        let launched = nets_in(net, spinners.id())
            .first()
            .map(|spinner| spinner.counts().launched);
        if spins_before_take.is_none() {
            if spin_landed {
                // The round after `Spin` landed, in which `Take` waited for
                // the thread `Busy` half holds.
                spins_before_take = launched;
                busy.give(1);
                spin.open();
            } else {
                spin_landed = nets_in(net, spinners.id())
                    .first()
                    .is_some_and(|spinner| spinner.counts().landed == 1);
            }
        }
        if net.count(done.id()) == 1 {
            signal.stop();
        }
    })
    .expect("nothing fails");

    assert_eq!(
        spins_before_take,
        Some(1),
        "the spinner was held still until Take was offered"
    );
    assert_eq!(net.count(done.id()), 1, "Take fired");
    assert_eq!(summary.counts.failed, 0);
    assert!(nothing_in_flight(&net));
}

#[test]
fn others_read_and_take_from_the_place_a_reset_arc_holds() {
    for mode in [threads(4), threads(16)] {
        // `a`'s one job lands only once the reader and the taker have both
        // had the place: the reader's guard gives it the place only while
        // its survey passes `a` over, busy, and the reader gives the taker
        // its ticket; `Drain` waits for `a` meanwhile, holding the place.
        let others = Arc::new(Count::default());
        let waits = Arc::clone(&others);
        let a = worker(1, move |_| waits.wait_for(2));
        // `b`'s one job lands at once, and so passes again while `a` is busy.
        let mut b = NetBuilder::new();
        let units = b.place_nested::<Unit>("Units");
        let (once, look, ticket) = (
            b.place::<()>("Once"),
            b.place::<()>("Look"),
            b.place::<()>("Ticket"),
        );
        b.seed(
            units,
            [
                Unit {
                    name: "a".to_owned(),
                    net: a,
                },
                Unit {
                    name: "b".to_owned(),
                    net: worker(1, |_| {}),
                },
            ],
        );
        b.stepping(units, Stepping::TakeTurns);
        for place in [once, look] {
            b.seed(place, [()]);
        }
        let seen = |unit: &Unit| (unit.name.clone(), !unit.net.in_flight().is_empty());
        let log = Arc::new(Mutex::new(Vec::new()));

        let (mine, told) = (Arc::clone(&log), Arc::clone(&others));
        b.transition(
            "Read",
            (
                TakeArc::new(look).named("look"),
                SurveyArc::new(units).named("units"),
            ),
            (ticket.named("ticket"),),
            move |_: Lent<()>, every: Vec<&Unit>| {
                let every: Vec<_> = every.into_iter().map(seen).collect();
                mine.lock().unwrap().push(("Read", every));
                told.add();
                ((),)
            },
        )
        .guard(Guard::function(
            "a_passed_over",
            ("units",),
            |units: &[&Unit]| !units.is_empty() && units.iter().all(|unit| unit.name != "a"),
        ));
        let (mine, told) = (Arc::clone(&log), Arc::clone(&others));
        b.transition(
            "Take",
            (
                TakeArc::new(ticket).named("ticket"),
                TakeArc::new(units).named("units"),
            ),
            (),
            move |_: Lent<()>, unit: Lent<Unit>| {
                mine.lock().unwrap().push(("Take", vec![seen(&unit)]));
                told.add();
            },
        );
        let mine = Arc::clone(&log);
        b.transition(
            "Drain",
            (
                TakeArc::new(once).named("once"),
                ResetArc::new(units).named("units"),
            ),
            (),
            move |_: Lent<()>, every: Vec<Lent<Unit>>| {
                let every: Vec<_> = every.iter().map(|unit| seen(unit)).collect();
                mine.lock().unwrap().push(("Drain", every));
            },
        )
        .guard(Guard::function(
            "launched",
            ("units",),
            |units: &[&Unit]| units.iter().all(|unit| count(&unit.net, "Todo") == 0),
        ));
        let mut net = b.build().expect("a place read, taken and emptied");
        let started = Instant::now();

        let summary = run(&mut net, mode);

        assert!(summary.quiesced, "{mode:?}");
        assert!(
            started.elapsed() < DEADLINE,
            "{mode:?}: `a` did not wait it out"
        );
        let mut log = log.lock().unwrap().clone();
        let drain = log.pop().expect("`Drain` fired last");
        log.sort();
        let b = ("b".to_owned(), false);
        assert_eq!(
            log,
            [("Read", vec![b.clone()]), ("Take", vec![b])],
            "{mode:?}: `a` passed over by both while busy, and the one at rest read and taken"
        );
        assert_eq!(drain, ("Drain", vec![("a".to_owned(), false)]), "{mode:?}");
        assert!(nothing_in_flight(&net), "{mode:?}");
    }
}

#[test]
fn a_selector_that_declines_the_transition_of_a_waiting_reset_arc_stops_the_run() {
    // The hold brings the nets to rest, so that `Drain` is offered. A
    // selector's decline is an error: the run stops on it, once what is in
    // flight has landed, and `Drain` never fires.
    for mode in [threads(4), threads(16)] {
        let relay = Relay::new(Duration::from_millis(20));
        let Meet { mut b, drained, .. } = meet(
            Stepping::TakeTurns,
            runners(&relay, true, true, false),
            after_six("field"),
            None,
        );
        let offers = Arc::new(Mutex::new(Vec::new()));
        let (seen, watched) = (Arc::clone(&offers), Arc::clone(&relay));
        b.selector(Selector::function("decline", (), move |_: &[Offered]| {
            seen.lock().unwrap().push(watched.landed());
            None
        }));
        let mut net = b.build().expect("a meet");
        let drain = net.transition_named("Drain").expect("Drain");
        // Without the hold `Drain` would never be offered, and the run
        // would end on this limit.
        let limits = Limits {
            stop_after_n_firings: Some(2_000),
            ..Limits::default()
        };

        let error = drivers::run(&mut net, mode, limits).expect_err("the selector declines");

        let DriverError::SelectionFailed { summary, error } = error else {
            panic!("{mode:?}: a choice, not {error:?}");
        };
        assert_eq!(
            error.why,
            SelectionFault::Declined {
                offered: vec![(drain, "Drain".to_owned())],
            },
            "{mode:?}"
        );
        assert!(!summary.quiesced, "{mode:?}");
        let offers = offers.lock().unwrap().clone();
        assert_eq!(offers.len(), 1, "{mode:?}: offered once: {offers:?}");
        assert!(
            offers[0] >= 6,
            "{mode:?}: offered once six functions had landed: {offers:?}"
        );
        assert!(nothing_in_flight(&net), "{mode:?}");
        assert!(drained.lock().unwrap().is_empty(), "{mode:?}");
    }
}

#[test]
fn the_limits_and_the_failures_stop_a_run_while_a_reset_arc_holds_its_place() {
    for mode in [threads(4), threads(16)] {
        let build = |fails: bool| {
            let relay = Relay::new(Duration::from_millis(50));
            let meet = meet(
                Stepping::TakeTurns,
                runners(&relay, true, true, fails),
                after_six("field"),
                None,
            );
            let net = meet.b.build().expect("a meet");
            (net, meet.drained, meet.field, relay)
        };

        // Limited: the call stops launching with the place held, lands what
        // is in flight, and the next call goes on to `Drain`.
        let (mut net, drained, _, relay) = build(false);
        let limited = Limits {
            stop_after_n_firings: Some(7),
            ..Limits::default()
        };
        let first = drivers::run(&mut net, mode, limited).expect("limited");
        assert!(!first.quiesced, "{mode:?}");
        assert_eq!(first.counts.landed, 7, "{mode:?}");
        assert!(relay.landed() >= 6, "{mode:?}");
        assert!(nothing_in_flight(&net), "{mode:?}");
        let rest = run(&mut net, mode);
        assert!(rest.quiesced, "{mode:?}");
        assert_eq!(*drained.lock().unwrap(), [(2, 0)], "{mode:?}");

        // The fuse trips before the launch it would make.
        let (mut net, _, _, _) = build(false);
        let fused = Limits {
            error_after_n_firings: Some(7),
            ..Limits::default()
        };
        match drivers::run(&mut net, mode, fused) {
            Err(DriverError::TooManyFirings { summary, .. }) => {
                assert_eq!(summary.counts.landed, 7, "{mode:?}");
            }
            other => panic!("{mode:?}: the fuse, not {other:?}"),
        }
        assert!(nothing_in_flight(&net), "{mode:?}");

        // A held leg that waits out its patience fails, and the run ends
        // with it, `Drain` unfired.
        let (mut net, drained, field, _) = build(true);
        match drivers::run(&mut net, mode, Limits::default()) {
            Err(DriverError::FiringFailed { error, .. }) => {
                assert!(
                    matches!(&error.path[..], [PathStep::Token { place, .. }] if *place == field),
                    "{mode:?}: {:?}",
                    error.path
                );
            }
            other => panic!("{mode:?}: the held leg's failure, not {other:?}"),
        }
        assert!(drained.lock().unwrap().is_empty(), "{mode:?}");
        assert!(nothing_in_flight(&net), "{mode:?}");
    }
}

// ----- the stepping rules ---------------------------------------------------------

/// An outer net with `inbox` jobs of its own (`Inbox -Forward-> Outbox`)
/// and a `Desk` under `stepping` with `workers` workers of `jobs` each,
/// every function inline or none.
fn office(
    stepping: Stepping,
    inbox: u32,
    (workers, jobs): (usize, u32),
    inline: bool,
) -> (Net, PlaceId) {
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    let tray = b.place::<u32>("Inbox");
    let outbox = b.place::<u32>("Outbox");
    b.seed(
        desk,
        (0..workers).map(|_| worker_that(jobs, inline, |_| {})),
    );
    b.seed(tray, 0..inbox);
    let mut forward = b.transition(
        "Forward",
        (TakeArc::new(tray).named("tray"),),
        (outbox.named("outbox").passing_on("tray"),),
        |n: Lent<u32>| (n.pass_on(),),
    );
    if inline {
        forward.inline();
    }
    b.stepping(desk, stepping);
    (b.build().expect("an office"), desk.id())
}

/// Where each firing that landed in a run was, in log order: `O` for the
/// outer net, `I` for a net inside; and where each launch was, `o` and `i`.
fn story(events: &[Event]) -> String {
    unwrapped(events)
        .into_iter()
        .filter_map(|(depth, event)| match (depth, event) {
            (0, Event::Landed { .. }) => Some('O'),
            (0, Event::Launched { .. }) => Some('o'),
            (_, Event::Landed { .. }) => Some('I'),
            (_, Event::Launched { .. }) => Some('i'),
            _ => None,
        })
        .collect()
}

/// The modes, each with whether the functions are inline: a run of one
/// firing at a time waits for a function on a thread, and a concurrent one
/// lets the other nets launch beside it.
const ONE_NET_AT_A_TIME: [(Mode, bool); 3] = [
    (Mode::Sequential, false),
    (Mode::Sequential, true),
    (Mode::Concurrent, true),
];

#[test]
fn inner_first_lands_everything_inside_before_the_net_around_it_launches() {
    for (mode, inline) in ONE_NET_AT_A_TIME {
        let (mut net, desk) = office(Stepping::InnerFirst, 3, (3, 2), inline);
        net.record_events(true);
        let summary = run(&mut net, mode);
        assert_eq!(summary.counts.landed, 9, "{mode:?}");
        let events: Vec<Event> = net.drain_events().collect();
        let story = story(&events);
        let first_outer = story.find(['o', 'O']).expect("the outer net fired");
        assert_eq!(
            story[..first_outer].matches('I').count(),
            6,
            "{mode:?}: every inner firing landed before the outer net's first: {story}"
        );
        assert!(
            nets_in(&net, desk)
                .iter()
                .all(|inner| count(inner, "Todo") == 0)
        );
    }
}

#[test]
fn outer_first_waits_for_the_net_around_it_to_rest() {
    for (mode, inline) in ONE_NET_AT_A_TIME {
        let (mut net, _) = office(Stepping::OuterFirst, 3, (3, 2), inline);
        net.record_events(true);
        let summary = run(&mut net, mode);
        assert_eq!(summary.counts.landed, 9, "{mode:?}");
        let events: Vec<Event> = net.drain_events().collect();
        let story = story(&events);
        let first_inner = story.find(['i', 'I']).expect("the inner nets fired");
        assert_eq!(
            story[..first_inner].matches('O').count(),
            3,
            "{mode:?}: every outer firing landed before the first inside: {story}"
        );
    }
}

#[test]
fn an_inner_first_net_that_never_rests_stops_the_net_around_it_in_both_modes() {
    for (mode, inline) in ONE_NET_AT_A_TIME {
        let mut b = NetBuilder::new();
        let desk = b.place_nested::<Net>("Desk");
        let inbox = b.place::<u32>("Inbox");
        let outbox = b.place::<u32>("Outbox");
        b.seed(desk, [spinner(inline)]);
        b.seed(inbox, [1]);
        b.transition(
            "Forward",
            (TakeArc::new(inbox).named("inbox"),),
            (outbox.named("outbox").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        );
        let mut net = b.build().expect("a spinner inside");
        let limits = Limits {
            stop_after_n_firings: Some(40),
            ..Limits::default()
        };
        let summary = drivers::run(&mut net, mode, limits).expect("no failure");
        assert!(!summary.quiesced);
        assert_eq!(
            net.counts().landed,
            0,
            "{mode:?}: the outer net never fired"
        );
        assert_eq!(summary.counts.landed, 40, "{mode:?}");
    }
}

#[test]
fn take_turns_starves_no_one_in_either_direction() {
    for mode in [Mode::Sequential, threads(1), threads(3), Mode::Concurrent] {
        let limits = Limits {
            stop_after_n_firings: Some(300),
            ..Limits::default()
        };
        // An outer net that can always fire, beside three take-turns
        // workers with work: the workers finish.
        let mut b = NetBuilder::new();
        let wheel = b.place::<u32>("Wheel");
        let desk = b.place_nested::<Net>("Desk");
        b.seed(wheel, [0]);
        b.seed(desk, (0..3).map(|_| worker(4, |_| {})));
        b.transition(
            "Spin",
            (TakeArc::new(wheel).named("wheel"),),
            (wheel.named("wheel"),),
            |n: Lent<u32>| (*n + 1,),
        );
        b.stepping(desk, Stepping::TakeTurns);
        let mut net = b.build().expect("a busy outer net");
        let summary = drivers::run(&mut net, mode, limits).expect("no failure");
        assert!(!summary.quiesced, "{mode:?}: Spin never stops");
        for inner in nets_in(&net, desk.id()) {
            assert_eq!(
                count(inner, "Done"),
                4,
                "{mode:?}: every worker had its turns"
            );
        }

        // Inner nets that never rest, beside an outer net with work: the
        // outer net finishes.
        let mut b = NetBuilder::new();
        let desk = b.place_nested::<Net>("Desk");
        let inbox = b.place::<u32>("Inbox");
        let outbox = b.place::<u32>("Outbox");
        b.seed(desk, [spinner(false), spinner(false)]);
        b.seed(inbox, 0..5);
        b.transition(
            "Forward",
            (TakeArc::new(inbox).named("inbox"),),
            (outbox.named("outbox").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        );
        b.stepping(desk, Stepping::TakeTurns);
        let mut net = b.build().expect("spinners inside");
        drivers::run(&mut net, mode, limits).expect("no failure");
        assert_eq!(
            net.count(outbox.id()),
            5,
            "{mode:?}: the outer net had its turns"
        );
    }
}

#[test]
fn take_turns_at_two_levels_starves_no_one() {
    for mode in [Mode::Sequential, threads(2), Mode::Concurrent] {
        // The middle net can always fire too, and holds a take-turns worker.
        let mut b = NetBuilder::new();
        let wheel = b.place::<u32>("Wheel");
        let held = b.place_nested::<Net>("Held");
        b.seed(wheel, [0]);
        b.seed(held, [worker(5, |_| {})]);
        b.transition(
            "Spin",
            (TakeArc::new(wheel).named("wheel"),),
            (wheel.named("wheel"),),
            |n: Lent<u32>| (*n + 1,),
        );
        b.stepping(held, Stepping::TakeTurns);
        let middle = b.build().expect("a middle net");

        let mut b = NetBuilder::new();
        let wheel = b.place::<u32>("Wheel");
        let yard = b.place_nested::<Net>("Yard");
        b.seed(wheel, [0]);
        b.seed(yard, [middle]);
        b.transition(
            "Spin",
            (TakeArc::new(wheel).named("wheel"),),
            (wheel.named("wheel"),),
            |n: Lent<u32>| (*n + 1,),
        );
        b.stepping(yard, Stepping::TakeTurns);
        let mut net = b.build().expect("two levels of spinning");
        let limits = Limits {
            stop_after_n_firings: Some(300),
            ..Limits::default()
        };
        drivers::run(&mut net, mode, limits).expect("no failure");
        let middle = nets_in(&net, yard.id())[0];
        let bottom = nets_in(middle, middle.place_named("Held").unwrap())[0];
        assert_eq!(
            count(bottom, "Done"),
            5,
            "{mode:?}: the bottom worker finished"
        );
    }
}

#[test]
fn passive_nets_are_never_stepped() {
    for mode in [Mode::Sequential, threads(2), Mode::Concurrent] {
        let (mut net, desk) = office(Stepping::Passive, 3, (2, 2), false);
        let summary = run(&mut net, mode);
        assert!(summary.quiesced);
        assert_eq!(summary.counts.landed, 3, "{mode:?}");
        assert!(
            nets_in(&net, desk)
                .iter()
                .all(|inner| count(inner, "Todo") == 2)
        );
    }
}

// ----- the same as the sequential deep step, on confluent nets -------------------

/// Each firing a transition function made, as `"net/transition/job"`.
type Log = Arc<Mutex<Vec<String>>>;

/// A worker named `name` whose functions log what they do.
fn logged(name: &str, jobs: u32, log: &Log) -> Net {
    let (name, log) = (name.to_owned(), Arc::clone(log));
    worker(jobs, move |n| {
        // A transition function that yields lets the others run in between.
        thread::yield_now();
        log.lock().unwrap().push(format!("{name}/Work/{n}"));
    })
}

/// A worker with an inner-first `Tools` place holding a logged tool.
fn equipped(name: &str, jobs: u32, tool_jobs: u32, log: &Log) -> Net {
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    let done = b.place::<u32>("Done");
    let tools = b.place_nested::<Net>("Tools");
    b.seed(todo, 0..jobs);
    b.seed(tools, [logged(&format!("{name}'s tool"), tool_jobs, log)]);
    let (name, log) = (name.to_owned(), Arc::clone(log));
    b.transition(
        "Work",
        (TakeArc::new(todo).named("todo"),),
        (done.named("done").passing_on("todo"),),
        move |n: Lent<u32>| {
            thread::yield_now();
            log.lock().unwrap().push(format!("{name}/Work/{n}"));
            (n.pass_on(),)
        },
    );
    b.build().expect("an equipped worker")
}

/// A mill, for a subnet place: `In -Grind-> Out`, both ports, each job
/// ground into ten times itself.
fn mill(name: &str, log: &Log) -> Net {
    let mut b = NetBuilder::new();
    let input = b.place::<u32>("In");
    let output = b.place::<u32>("Out");
    b.port(input);
    b.port(output);
    let (name, log) = (name.to_owned(), Arc::clone(log));
    b.transition(
        "Grind",
        (TakeArc::new(input).named("input"),),
        (output.named("output"),),
        move |n: Lent<u32>| {
            thread::yield_now();
            log.lock().unwrap().push(format!("{name}/Grind/{n}"));
            (*n * 10,)
        },
    );
    b.build().expect("a mill")
}

/// A confluent net three levels deep: eight jobs fed through the ports of
/// two mills (take turns, outer first), even ones to one and odd to the
/// other, and collected; a take-turns crew of three equipped workers, two
/// inner-first workers and two outer-first ones.
fn factory(log: &Log) -> Net {
    let mut b = NetBuilder::new();
    let inbox = b.place::<u32>("Inbox");
    let done = b.place::<u32>("Done");
    b.key(inbox, "even", |n: &u32| n.is_multiple_of(2));
    b.seed(inbox, 0..8);
    let mills = [
        (b.subnet_place("Mill A", mill("Mill A", log)), true),
        (b.subnet_place("Mill B", mill("Mill B", log)), false),
    ];
    for (at, (mill, even)) in mills.into_iter().enumerate() {
        let input = b.port_of::<u32>(mill, "In");
        let output = b.port_of::<u32>(mill, "Out");
        let jobs = Filter::equal("even", even);
        b.transition(
            format!("Feed {at}"),
            (TakeArc::new(inbox).filter(jobs).named("inbox"),),
            (input.named("input").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        );
        b.transition(
            format!("Collect {at}"),
            (TakeArc::new(output).named("output"),),
            (done.named("done").passing_on("output"),),
            |n: Lent<u32>| (n.pass_on(),),
        );
        b.stepping(
            mill,
            if even {
                Stepping::TakeTurns
            } else {
                Stepping::OuterFirst
            },
        );
    }
    let crew = b.place_nested::<Net>("Crew");
    b.seed(
        crew,
        (0..3).map(|i| equipped(&format!("crew {i}"), 3, 2, log)),
    );
    b.stepping(crew, Stepping::TakeTurns);
    let early = b.place_nested::<Net>("Early");
    b.seed(early, (0..2).map(|i| logged(&format!("early {i}"), 2, log)));
    let late = b.place_nested::<Net>("Late");
    b.seed(late, (0..2).map(|i| logged(&format!("late {i}"), 2, log)));
    b.stepping(late, Stepping::OuterFirst);
    b.build().expect("a factory")
}

/// The marking of `net` and of every net inside it, place by place, the
/// numbers of each place sorted, the nets inside in walk order.
fn marking(net: &Net) -> Vec<String> {
    fn describe(net: &Net, at: &str, out: &mut Vec<String>) {
        for (place, info) in net.places() {
            // A window's tokens are its subnet's, told there.
            if info.port_of.is_some() {
                continue;
            }
            let here = format!("{at}/{}", info.name);
            if info.subnet {
                describe(net.subnet(place).expect("a subnet"), &here, out);
                continue;
            }
            let mut values: Vec<String> = net
                .tokens(place)
                .map(|(_, value)| {
                    let value: &dyn Any = value;
                    value
                        .downcast_ref::<u32>()
                        .map_or_else(|| String::from("net"), u32::to_string)
                })
                .collect();
            values.sort();
            out.push(format!("{here}: {}", values.join(",")));
            for (at, (token, _)) in net.tokens(place).enumerate() {
                for (name, inner) in net.nested(place, token).unwrap_or_default() {
                    describe(inner, &format!("{here}#{at}{name}"), out);
                }
            }
        }
    }
    let mut out = Vec::new();
    describe(net, "", &mut out);
    out
}

/// What a run of a fresh factory in `mode` ends with: its marking, what
/// fired, sorted, and its summary.
fn factory_run(mode: Mode) -> (Vec<String>, Vec<String>, RunSummary) {
    let log = Log::default();
    let mut net = factory(&log);
    let summary = run(&mut net, mode);
    assert!(nothing_in_flight(&net), "{mode:?}");
    let mut fired = log.lock().unwrap().clone();
    fired.sort();
    (marking(&net), fired, summary)
}

#[test]
fn a_confluent_net_ends_as_the_sequential_deep_step_leaves_it_under_every_thread_limit() {
    let (marking, fired, summary) = factory_run(Mode::Sequential);
    assert!(summary.quiesced);
    assert!(
        marking.contains(&"/Done: 0,10,20,30,40,50,60,70".to_owned()),
        "{marking:?}"
    );
    for mode in [
        threads(1),
        threads(2),
        threads(3),
        threads(8),
        Mode::Concurrent,
    ] {
        let (concurrent, fired_here, summary_here) = factory_run(mode);
        assert_eq!(
            concurrent, marking,
            "{mode:?}: the same marking at every level"
        );
        assert_eq!(fired_here, fired, "{mode:?}: the same functions ran");
        assert_eq!(summary_here, summary, "{mode:?}: the same counts");
    }
}

#[test]
fn a_deep_run_comes_out_the_same_many_times() {
    let (marking, fired, _) = factory_run(Mode::Sequential);
    for round in 0..60 {
        let mode = threads(1 + round % 6);
        let (concurrent, fired_here, summary) = factory_run(mode);
        assert!(summary.quiesced, "round {round}");
        assert_eq!(concurrent, marking, "round {round}, {mode:?}");
        assert_eq!(fired_here, fired, "round {round}, {mode:?}");
    }
}

// ----- subnets that share their ports ------------------------------------------

#[test]
fn mills_fed_through_their_ports_run_beside_the_net_around_them() {
    // Two mills whose grinding waits for the other's, fed by the net
    // around them and emptied by it, under every rule a mill may take.
    for stepping in [
        Stepping::InnerFirst,
        Stepping::TakeTurns,
        Stepping::OuterFirst,
    ] {
        let overlap = Arc::new(Overlap::default());
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let done = b.place::<u32>("Done");
        b.seed(inbox, 0..4);
        for at in 0..2 {
            let mut m = NetBuilder::new();
            let input = m.place::<u32>("In");
            let output = m.place::<u32>("Out");
            m.port(input);
            m.port(output);
            let mine = Arc::clone(&overlap);
            m.transition(
                "Grind",
                (TakeArc::new(input).named("input"),),
                (output.named("output"),),
                move |n: Lent<u32>| {
                    mine.call(2);
                    (*n + 100,)
                },
            );
            let mill = b.subnet_place(format!("Mill {at}"), m.build().expect("a mill"));
            let input = b.port_of::<u32>(mill, "In");
            let output = b.port_of::<u32>(mill, "Out");
            b.transition(
                format!("Feed {at}"),
                (TakeArc::new(inbox).named("inbox"),),
                (input.named("input").passing_on("inbox"),),
                |n: Lent<u32>| (n.pass_on(),),
            );
            b.transition(
                format!("Collect {at}"),
                (TakeArc::new(output).named("output"),),
                (done.named("done").passing_on("output"),),
                |n: Lent<u32>| (n.pass_on(),),
            );
            b.stepping(mill, stepping);
        }
        let mut net = b.build().expect("two mills");
        let summary = run(&mut net, threads(4));
        assert!(summary.quiesced, "{stepping:?}");
        let mut out: Vec<u32> = net
            .tokens(done.id())
            .map(|(_, value)| *value.downcast_ref::<u32>().unwrap())
            .collect();
        out.sort_unstable();
        assert_eq!(out, [100, 101, 102, 103], "{stepping:?}");
        assert_eq!(
            overlap.peak(),
            2,
            "{stepping:?}: the two mills ground at once"
        );
        assert!(nothing_in_flight(&net));
    }
}

// ----- failures inside ------------------------------------------------------------

/// What a failing transition function returns.
#[derive(Debug)]
struct Broken;

impl std::fmt::Display for Broken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("broken")
    }
}

impl std::error::Error for Broken {}

/// A net with `jobs` jobs whose `Go` fails each time when `fails`, after
/// `before` has run.
fn going(jobs: u32, fails: bool, before: impl Fn() + Send + Sync + 'static) -> Net {
    let mut b = NetBuilder::new();
    let todo = b.place::<u32>("Todo");
    let done = b.place::<u32>("Done");
    b.seed(todo, 0..jobs);
    b.transition(
        "Go",
        (TakeArc::new(todo).named("todo"),),
        (done.named("done"),),
        move |n: Lent<u32>| -> Result<(u32,), Broken> {
            before();
            if fails { Err(Broken) } else { Ok((*n,)) }
        },
    );
    b.build().expect("a net that goes")
}

/// Two nets in one token, named as `names` says.
#[derive(Debug)]
struct Pair {
    left: Net,
    right: Net,
    names: (&'static str, &'static str),
}

impl Nested for Pair {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![(self.names.0, &self.left), (self.names.1, &self.right)]
    }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![
            (self.names.0, &mut self.left),
            (self.names.1, &mut self.right),
        ]
    }
}

/// Of two nets in one token, the one that failed is named by its id and its
/// name. Two nets of one name in one token are refused as the net is built,
/// since a name would not tell them apart; it pinned their acceptance as
/// `a_failure_names_the_net_that_failed_when_two_in_a_token_share_a_name`.
#[test]
fn a_failure_names_the_net_that_failed_of_two_in_a_token() {
    let mut b = NetBuilder::new();
    let pairs = b.place_nested::<Pair>("Pairs");
    b.seed(
        pairs,
        [Pair {
            left: going(3, false, || {}),
            right: going(3, true, || {}),
            names: ("twin", "twin"),
        }],
    );
    let refused = b.build().expect_err("two nets of one name");
    assert!(matches!(
        &refused,
        BuildError::NetsShareName { place, name, .. } if place == "Pairs" && name == "twin"
    ));
    assert_eq!(
        refused.to_string(),
        "a token for place \"Pairs\" carries two nets named \"twin\": a token's nets are known by \
         their names, so each has one of its own"
    );

    for mode in [Mode::Sequential, threads(1), threads(2), Mode::Concurrent] {
        let mut b = NetBuilder::new();
        let pairs = b.place_nested::<Pair>("Pairs");
        let (left, right) = (going(3, false, || {}), going(3, true, || {}));
        let right_id = right.id();
        b.seed(
            pairs,
            [Pair {
                left,
                right,
                names: ("left", "right"),
            }],
        );
        let mut net = b.build().expect("a pair");
        match drivers::run(&mut net, mode, Limits::default()) {
            Err(DriverError::FiringFailed { error, .. }) => {
                assert_eq!(error.nested_ids, [right_id], "{mode:?}");
                assert!(
                    matches!(&error.path[..], [PathStep::Token { place, net, .. }]
                        if *place == pairs.id() && net == "right"),
                    "{mode:?}: {:?}",
                    error.path
                );
            }
            other => panic!("{mode:?}: the right net's failure, not {other:?}"),
        }
        assert!(nothing_in_flight(&net), "{mode:?}");
    }
}

#[test]
fn a_failure_inside_stops_the_run_once_everything_in_flight_has_landed() {
    for mode in [threads(2), Mode::Concurrent] {
        let failed = Arc::new(Count::default());
        let waits = Arc::clone(&failed);
        // `Slow` is still running when `Fast` fails: it waits for that.
        let slow = going(1, false, move || waits.wait_for(1));
        let tells = Arc::clone(&failed);
        let fast = going(1, true, move || tells.add());
        let fast_id = fast.id();
        let mut b = NetBuilder::new();
        let yard = b.place_nested::<Net>("Yard");
        b.seed(yard, [slow, fast]);
        let mut net = b.build().expect("a yard");

        match drivers::run(&mut net, mode, Limits::default()) {
            Err(DriverError::FiringFailed { error, summary }) => {
                assert_eq!(error.nested_ids, [fast_id], "{mode:?}");
                assert_eq!(error.path.len(), 1, "{mode:?}");
                assert_eq!(
                    (summary.counts.landed, summary.counts.failed),
                    (1, 1),
                    "{mode:?}: the slow one landed too"
                );
            }
            other => panic!("{mode:?}: the fast one's failure, not {other:?}"),
        }
        assert!(nothing_in_flight(&net), "{mode:?}");
        assert_eq!(count(nets_in(&net, yard.id())[0], "Done"), 1, "{mode:?}");
    }
}

#[test]
fn a_choice_inside_that_cannot_be_made_stops_the_run_once_everything_in_flight_has_landed() {
    for mode in [Mode::Sequential, threads(2), Mode::Concurrent] {
        let mut lost = NetBuilder::new();
        let todo = lost.place::<u32>("Todo");
        let done = lost.place::<u32>("Done");
        lost.seed(todo, [0]);
        lost.transition(
            "Lost",
            (TakeArc::new(todo).named("todo"),),
            (done.named("done").passing_on("todo"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .priority(Priority::function("nan", ("todo",), |_: &u32| f64::NAN));
        let lost = lost.build().expect("a net that cannot choose");
        let mut b = NetBuilder::new();
        let yard = b.place_nested::<Net>("Yard");
        b.seed(yard, [worker(1, |_| {}), lost]);
        let mut net = b.build().expect("a yard");
        let (lost_token, _) = net.tokens(yard.id()).nth(1).expect("the second");

        match drivers::run(&mut net, mode, Limits::default()) {
            Err(DriverError::SelectionFailed { error, summary }) => {
                assert!(
                    matches!(error.why, SelectionFault::NanPriority { .. }),
                    "{mode:?}"
                );
                assert!(
                    matches!(&error.path[..], [PathStep::Token { place, token, .. }]
                        if *place == yard.id() && *token == lost_token),
                    "{mode:?}: the path names the net: {:?}",
                    error.path
                );
                assert_eq!(summary.counts.landed, 1, "{mode:?}: the worker landed");
            }
            other => panic!("{mode:?}: the choice, not {other:?}"),
        }
        assert!(nothing_in_flight(&net), "{mode:?}");
        assert_eq!(count(nets_in(&net, yard.id())[0], "Done"), 1, "{mode:?}");
    }
}

#[test]
fn a_panic_inside_lands_everything_in_flight_and_lifts_what_the_net_logged() {
    for mode in [threads(2), Mode::Concurrent] {
        // `Trapped` launches `First`, and then the guard of `Second`, held
        // back by an inhibitor arc until `First` has taken its job, panics
        // when it is asked.
        let mut t = NetBuilder::new();
        let todo = t.place::<u32>("Todo");
        let done = t.place::<u32>("Done");
        let trap = t.place::<u32>("Trap");
        t.seed(todo, [0]);
        t.seed(trap, [0]);
        t.transition(
            "First",
            (TakeArc::new(todo).named("todo"),),
            (done.named("done").passing_on("todo"),),
            |n: Lent<u32>| (n.pass_on(),),
        );
        t.transition(
            "Second",
            (TakeArc::new(trap).named("trap"),),
            (),
            |_: Lent<u32>| {},
        )
        .inhibitor(InhibitorArc::new(todo).named("taken"))
        .guard(Guard::function("panics", ("trap",), |_: &u32| -> bool {
            panic!("a guard that panics")
        }));
        let mut trapped = t.build().expect("a trapped net");
        // Asked by itself, it keeps a record of its own beside the yard's.
        trapped.record_events(true);
        let trapped_id = trapped.id();
        let mut b = NetBuilder::new();
        let yard = b.place_nested::<Net>("Yard");
        b.seed(yard, [worker(1, |_| {}), trapped]);
        b.exposed();
        let mut net = b.build().expect("a yard");
        net.record_events(true);

        let ran = catch_unwind(AssertUnwindSafe(|| {
            drivers::run(&mut net, mode, Limits::default())
        }));

        assert!(ran.is_err(), "{mode:?}: the guard's panic went on");
        assert!(
            nothing_in_flight(&net),
            "{mode:?}: every firing landed first"
        );
        let inside = nets_in(&net, yard.id());
        assert_eq!(count(inside[0], "Done"), 1, "{mode:?}");
        assert_eq!(count(inside[1], "Done"), 1, "{mode:?}");
        let events: Vec<Event> = net.drain_events().collect();
        let of_trapped: Vec<&Event> = events
            .iter()
            .filter_map(|event| match event {
                Event::Nested {
                    nested_id, event, ..
                } if *nested_id == trapped_id => Some(&**event),
                _ => None,
            })
            .collect();
        assert!(
            matches!(
                &of_trapped[..],
                [Event::Launched { .. }, Event::Landed { .. }]
            ),
            "{mode:?}: what the net logged before the panic is lifted: {of_trapped:?}"
        );
        let (token, _) = net.tokens(yard.id()).nth(1).expect("the trapped net");
        let own = net
            .nested_scope(yard.id(), token, |nets| {
                nets[0].1.drain_events().collect::<Vec<_>>()
            })
            .expect("nested");
        assert_eq!(
            own.iter().collect::<Vec<_>>(),
            of_trapped,
            "{mode:?}: its own record holds what the yard's lifted"
        );
    }
}

#[test]
fn a_panic_inside_a_deep_step_lifts_what_the_net_inside_had_logged() {
    // `Bags` keys its token by a key that panics once the net it carries
    // has fired, so the middle net's key fails as it indexes the token
    // again, with the bottom net's firing in its log: an unnamed fire
    // panics with it, and a run ends with it.
    let build = || {
        let mut m = NetBuilder::new();
        let bags = m.place_nested::<Net>("Bags");
        m.key(bags, "fresh", |bottom: &Net| {
            assert_eq!(
                bottom.counts().landed,
                0,
                "a key that panics once its net has fired"
            );
            true
        });
        m.seed(bags, [worker(1, |_| {})]);
        let middle = m.build().expect("a middle net");
        let mut b = NetBuilder::new();
        let yard = b.place_nested::<Net>("Yard");
        b.seed(yard, [middle]);
        b.build().expect("three levels")
    };
    for mode in [None, Some(threads(2))] {
        let mut net = build();
        net.record_events(true);
        let ran = catch_unwind(AssertUnwindSafe(|| match mode {
            None => net.fire_with(None, Launch::WAIT).map(drop).map_err(drop),
            Some(mode) => match drivers::run(&mut net, mode, Limits::default()) {
                Err(drivers::DriverError::KeyRefused { .. }) => Err(()),
                other => panic!("the run ends on the key: {other:?}"),
            },
        }));
        assert!(
            (ran.is_err() && mode.is_none()) || matches!(ran, Ok(Err(()))),
            "{mode:?}: the fire's panic went on, or the run ended on the key"
        );
        let events: Vec<Event> = net.drain_events().collect();
        let landed = unwrapped(&events)
            .into_iter()
            .any(|(depth, event)| depth == 2 && matches!(event, Event::Landed { .. }));
        assert!(
            landed,
            "{mode:?}: the bottom firing reached the top log: {events:?}"
        );
    }
}

// ----- limits ----------------------------------------------------------------------

#[test]
fn the_limits_count_launches_at_every_level() {
    let build = |calls: &Arc<AtomicUsize>| {
        let counted = |calls: &Arc<AtomicUsize>| {
            let calls = Arc::clone(calls);
            move |_: u32| {
                calls.fetch_add(1, Ordering::SeqCst);
            }
        };
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let outbox = b.place::<u32>("Outbox");
        b.seed(inbox, 0..4);
        let mine = counted(calls);
        b.transition(
            "Forward",
            (TakeArc::new(inbox).named("inbox"),),
            (outbox.named("outbox").passing_on("inbox"),),
            move |n: Lent<u32>| {
                mine(*n);
                (n.pass_on(),)
            },
        );
        let crew = b.place_nested::<Net>("Crew");
        b.seed(crew, (0..3).map(|_| worker(4, counted(calls))));
        b.stepping(crew, Stepping::TakeTurns);
        b.build().expect("sixteen functions")
    };
    for mode in [Mode::Sequential, threads(1), threads(3), Mode::Concurrent] {
        let calls = Arc::new(AtomicUsize::new(0));
        let mut net = build(&calls);
        let limited = Limits {
            stop_after_n_firings: Some(7),
            ..Limits::default()
        };
        let first = drivers::run(&mut net, mode, limited).expect("limited");
        assert!(!first.quiesced, "{mode:?}");
        assert_eq!(first.counts.landed, 7, "{mode:?}");
        assert_eq!(
            calls.load(Ordering::SeqCst),
            7,
            "{mode:?}: seven launches, at any level"
        );
        assert!(nothing_in_flight(&net), "{mode:?}");
        let rest = run(&mut net, mode);
        assert!(rest.quiesced, "{mode:?}");
        assert_eq!(rest.counts.landed, 9, "{mode:?}");

        let calls = Arc::new(AtomicUsize::new(0));
        let mut net = build(&calls);
        let fused = Limits {
            error_after_n_firings: Some(5),
            ..Limits::default()
        };
        match drivers::run(&mut net, mode, fused) {
            Err(DriverError::TooManyFirings { summary, .. }) => {
                assert_eq!(summary.counts.landed, 5, "{mode:?}");
            }
            other => panic!("{mode:?}: the fuse, not {other:?}"),
        }
        assert_eq!(calls.load(Ordering::SeqCst), 5, "{mode:?}");
        assert!(nothing_in_flight(&net), "{mode:?}");
    }
}

// ----- a carried net and the run around it --------------------------------------

/// A net with a take-turns `Desk` of three workers whose functions wait
/// until `together` of them run at once.
fn office_of(overlap: &Arc<Overlap>, together: usize) -> Net {
    let mut b = NetBuilder::new();
    let desk = b.place_nested::<Net>("Desk");
    b.seed(desk, (0..3).map(|_| overlapping(1, overlap, together)));
    b.stepping(desk, Stepping::TakeTurns);
    b.build().expect("an office of three")
}

#[test]
fn a_carried_net_runs_on_the_pool_of_the_run_around_it() {
    for (mode, together) in [(Mode::Sequential, 1), (threads(2), 2), (threads(3), 3)] {
        let owned = Arc::new(Overlap::default());
        let mut b = NetBuilder::new();
        let crates = b.place_nested::<Net>("Crates");
        let hauled = b.place_nested::<Net>("Hauled");
        b.seed(crates, [office_of(&owned, together)]);
        b.stepping(crates, Stepping::Passive);
        // Taken and passed on: a carried net runs on its own turns, never
        // in a transition function's, and the run of the net around it
        // drives it on the run's own pool.
        b.transition(
            "Haul",
            (TakeArc::new(crates).named("crates"),),
            (hauled.named("hauled").passing_on("crates"),),
            |office: Lent<Net>| (office.pass_on(),),
        );
        let mut net = b.build().expect("a crate");
        net.record_events(true);

        let summary = run(&mut net, mode);

        assert!(summary.quiesced, "{mode:?}");
        assert_eq!(
            owned.peak(),
            together,
            "{mode:?}: the carried office as many at once as the run around it"
        );
        let office = nets_in(&net, hauled.id())[0];
        let desk = office.place_named("Desk").expect("a desk");
        assert!(
            nets_in(office, desk)
                .iter()
                .all(|inner| count(inner, "Done") == 1)
        );
        let events: Vec<Event> = net.drain_events().collect();
        let deep = unwrapped(&events)
            .into_iter()
            .filter(|(depth, event)| *depth == 2 && matches!(event, Event::Landed { .. }))
            .count();
        assert_eq!(deep, 3, "{mode:?}: what the run drove is in the outer log");
    }
}

#[test]
fn a_take_turns_subnet_and_the_net_around_it_share_a_port_they_both_take_from() {
    for mode in [Mode::Sequential, threads(1), threads(2), Mode::Concurrent] {
        // Twenty jobs at the port `Pool`, which the subnet's `Inside` and
        // the outer net's `Outside` both take from.
        let mut s = NetBuilder::new();
        let pool = s.place::<u32>("Pool");
        let kept = s.place::<u32>("Kept");
        s.port(pool);
        s.seed(pool, 0..20);
        s.transition(
            "Inside",
            (TakeArc::new(pool).named("pool"),),
            (kept.named("kept").passing_on("pool"),),
            |n: Lent<u32>| (n.pass_on(),),
        );
        let mut b = NetBuilder::new();
        let ring = b.subnet_place("Ring", s.build().expect("a subnet"));
        let window = b.port_of::<u32>(ring, "Pool");
        let taken = b.place::<u32>("Taken");
        b.transition(
            "Outside",
            (TakeArc::new(window).named("window"),),
            (taken.named("taken").passing_on("window"),),
            |n: Lent<u32>| (n.pass_on(),),
        );
        b.stepping(ring, Stepping::TakeTurns);
        let mut net = b.build().expect("a shared port");

        let summary = run(&mut net, mode);

        assert!(summary.quiesced, "{mode:?}");
        let inside = count(net.subnet(ring.id()).expect("the subnet"), "Kept");
        let outside = net.count(taken.id());
        assert_eq!(inside + outside, 20, "{mode:?}");
        assert!(
            inside >= 5 && outside >= 5,
            "{mode:?}: each had its turns, {inside} inside and {outside} outside"
        );
        if mode == Mode::Sequential {
            assert_eq!((inside, outside), (10, 10), "turn and turn about");
        }
    }
}

// ----- encapsulated nets ------------------------------------------------------------------

#[test]
fn the_firings_inside_encapsulated_nets_are_their_own_moves() {
    for mode in [threads(1), threads(3), Mode::Concurrent] {
        // Encapsulated at every level, and no port anywhere but the bottom
        // workers' `Todo`: nothing from outside could put a token in, and
        // still every net inside fires, lands and is lifted.
        let at_once = match mode {
            Mode::ConcurrentWith { threads } => threads.get().min(3),
            // The default, 16, has room for all three.
            _ => 3,
        };
        let overlap = Arc::new(Overlap::default());
        let mut m = NetBuilder::new();
        let bench = m.place_nested::<Net>("Bench");
        m.seed(bench, (0..3).map(|_| overlapping(2, &overlap, at_once)));
        let middle = m.build().expect("an encapsulated middle net");
        assert!(middle.is_encapsulated());
        let mut b = NetBuilder::new();
        let yard = b.place_nested::<Net>("Yard");
        b.seed(yard, [middle]);
        let mut net = b.build().expect("an encapsulated net");
        net.record_events(true);
        assert!(net.is_encapsulated());

        let summary = run(&mut net, mode);

        assert!(summary.quiesced, "{mode:?}");
        assert_eq!(summary.counts.landed, 6, "{mode:?}");
        assert_eq!(overlap.peak(), at_once, "{mode:?}");
        let events: Vec<Event> = net.drain_events().collect();
        assert_eq!(
            unwrapped(&events)
                .iter()
                .filter(|(depth, event)| *depth == 2 && matches!(event, Event::Landed { .. }))
                .count(),
            6,
            "{mode:?}: every landing lifted through the encapsulated middle net"
        );

        // The program is still outside: the bottom nets are shielded by the
        // encapsulated nets around them.
        let (token, _) = net.tokens(yard.id()).next().expect("the middle net");
        let refused = net
            .nested_scope(yard.id(), token, |nets| {
                let middle = &mut *nets[0].1;
                let bench = middle.place_named("Bench").expect("Bench");
                let (bottom, _) = middle.tokens(bench).next().expect("a worker");
                middle
                    .nested_scope(bench, bottom, |nets| {
                        let todo = nets[0].1.place_ref::<u32>("Todo").expect("Todo");
                        nets[0].1.try_put(todo, 9).is_err()
                    })
                    .expect("nested")
            })
            .expect("nested");
        assert!(refused, "{mode:?}: the shield holds for the program");
    }
}

/// A reset arc with a filter waits only for the busy tokens it would take:
/// `a` is busy until the reset arc has fired, which it can, since it takes
/// only `b`. Were it to wait for `a` too, `a` would wait for it in vain,
/// and give up after its timeout. `Launched` gives the reset arc its turn
/// once `a` has launched, through its read arc's filter, which passes `a`
/// with nothing left to do. `Tick` lands every few milliseconds until the
/// reset arc has fired, so that the net around is swept while `a` is
/// busy.
#[test]
fn a_reset_arc_with_a_filter_waits_only_for_the_busy_tokens_it_would_take() {
    let signal = Arc::new((Mutex::new(false), Condvar::new()));
    let signalled = Arc::new(AtomicBool::new(false));
    let (waiting, heard) = (Arc::clone(&signal), Arc::clone(&signalled));
    let a = worker(1, move |_| {
        let (fired, changed) = &*waiting;
        let (fired, _) = changed
            .wait_timeout_while(fired.lock().unwrap(), DEADLINE, |fired| !*fired)
            .unwrap();
        heard.store(*fired, Ordering::SeqCst);
    });
    let mut b = NetBuilder::new();
    let units = b.place_nested::<Unit>("Units");
    let once = b.place::<()>("Once");
    b.key(units, "name", |unit: &Unit| unit.name.clone());
    b.seed(
        units,
        [
            Unit {
                name: "a".to_owned(),
                net: a,
            },
            Unit {
                name: "b".to_owned(),
                net: worker(0, |_| {}),
            },
        ],
    );
    b.stepping(units, Stepping::TakeTurns);
    b.seed(once, [()]);
    let clock = b.place::<u32>("Clock");
    let cleared = b.place::<()>("Cleared");
    b.seed(clock, 0..1000);
    b.transition(
        "Tick",
        (TakeArc::new(clock).named("clock"),),
        (),
        |_: Lent<u32>| thread::sleep(Duration::from_millis(5)),
    )
    .inhibitor(InhibitorArc::new(cleared).named("not_cleared"));
    let taken = Arc::new(Mutex::new(Vec::new()));
    let (seen, firing) = (Arc::clone(&taken), Arc::clone(&signal));
    b.transition(
        "Clear B",
        (
            TakeArc::new(once).named("once"),
            ResetArc::new(units)
                .filter(Filter::equal("name", "b"))
                .named("units"),
        ),
        (cleared.named("cleared"),),
        move |_: Lent<()>, every: Vec<Lent<Unit>>| {
            seen.lock()
                .unwrap()
                .extend(every.iter().map(|unit| unit.name.clone()));
            let (fired, changed) = &*firing;
            *fired.lock().unwrap() = true;
            changed.notify_all();
            ((),)
        },
    )
    // Only once `a` has launched its work, so that it is busy: an
    // inhibitor arc sees a busy token, and holds nothing.
    .inhibitor(
        InhibitorArc::new(units)
            .filter(Filter::all_of([
                Filter::equal("name", "a"),
                Filter::function("work_left", |unit: &Unit| count(&unit.net, "Todo") > 0),
            ]))
            .named("a_not_launched"),
    );
    let mut net = b.build().expect("a busy net");
    let summary = run(&mut net, threads(4));
    assert!(summary.quiesced);
    assert_eq!(*taken.lock().unwrap(), ["b"]);
    assert!(
        signalled.load(Ordering::SeqCst),
        "the reset arc fired while `a` was busy"
    );
    assert_eq!(count(&net, "Units"), 1, "`a` stays");
    assert!(nothing_in_flight(&net));
}
