//! A concurrent run has a thread limit: 16 for `Mode::Concurrent`, on
//! every machine, `threads` for `Mode::ConcurrentWith`, each transition
//! function using `1 / per_thread` of it. A firing is launched only when
//! its function can start: one that cannot waits unlaunched, firable, with
//! its tokens in their places, and holds lower transitions back. A worker
//! thread is spawned only when a function is to start and no worker is
//! free. The functions count themselves here, how many run at once and on
//! which threads, and wait at a gate until as many run at once as the test
//! expects, so that they overlap whatever the speed of the machine.

use crate::support;

use std::collections::HashSet;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Barrier, Mutex};
use std::thread::{self, ThreadId};
use std::time::Duration;

use petritype::drivers::{self, Limits, Mode, RunSignal, RunSummary};
use petritype::{Event, InhibitorArc, Lent, Net, NetBuilder, ReadArc, TakeArc};
use support::gate::{Gate, PATIENCE};

/// What the functions saw: how many ran at once at most, and the threads
/// they ran on; and what the net launched, against the functions that had
/// ended.
#[derive(Default)]
struct Watch {
    live: AtomicUsize,
    peak: AtomicUsize,
    threads: Mutex<HashSet<ThreadId>>,
    names: Mutex<HashSet<Option<String>>>,
    /// How many functions run at once before any of them ends: the
    /// transition function that makes it so many opens the gate, for good.
    quorum: usize,
    gate: Gate,
    /// Functions that have ended, each counted before it returns.
    ended: AtomicUsize,
    /// Firings launched, as the net's observer saw them.
    launched: AtomicUsize,
    /// The most firings launched at any launch, that one included, less the
    /// functions ended by then.
    unended: AtomicUsize,
}

impl Watch {
    /// A watch whose functions wait until `quorum` of them run at once.
    fn new(quorum: usize) -> Arc<Watch> {
        Arc::new(Watch {
            quorum,
            ..Watch::default()
        })
    }

    /// One transition function's run: counted in, held at the gate until
    /// the quorum runs, counted out.
    fn call(&self) {
        let inside = self.live.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(inside, Ordering::SeqCst);
        let current = thread::current();
        self.threads.lock().unwrap().insert(current.id());
        self.names
            .lock()
            .unwrap()
            .insert(current.name().map(str::to_owned));
        if inside >= self.quorum {
            self.gate.open();
        }
        self.gate.pass();
        self.live.fetch_sub(1, Ordering::SeqCst);
        self.ended.fetch_add(1, Ordering::SeqCst);
    }

    fn peak(&self) -> usize {
        self.peak.load(Ordering::SeqCst)
    }

    fn threads(&self) -> HashSet<ThreadId> {
        self.threads.lock().unwrap().clone()
    }

    /// Has `net`'s observer count each launch of the net's own, against the
    /// functions ended by then. A transition function ends before the net
    /// can know it has returned, so a run that keeps to its thread limit
    /// never has more launched and not ended than the limit holds, however
    /// fast the calls run.
    fn count_launches(self: &Arc<Watch>, net: &mut Net) {
        let watch = Arc::clone(self);
        net.observe(move |event, way, _| {
            if way.is_empty() && matches!(event, Event::Launched { .. }) {
                let launched = watch.launched.fetch_add(1, Ordering::SeqCst) + 1;
                let ended = watch.ended.load(Ordering::SeqCst);
                watch.unended.fetch_max(launched - ended, Ordering::SeqCst);
            }
        });
    }

    /// The most launched and not ended at once, as
    /// [`count_launches`](Watch::count_launches) saw it.
    fn unended(&self) -> usize {
        self.unended.load(Ordering::SeqCst)
    }
}

/// `width` independent transitions, each with one token of its own, each
/// transition function watched and held until `quorum` run at once:
/// everything enabled at once.
fn independent(width: usize, quorum: usize) -> (Net, Arc<Watch>) {
    let watch = Watch::new(quorum);
    let mut b = NetBuilder::new();
    for i in 0..width {
        let inbox = b.place::<usize>(format!("In{i}"));
        let out = b.place::<usize>(format!("Out{i}"));
        b.seed(inbox, [i]);
        let watch = Arc::clone(&watch);
        b.transition(
            format!("Work{i}"),
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            move |n: Lent<usize>| {
                watch.call();
                (n.pass_on(),)
            },
        );
    }
    watched(b.build().expect("independent transitions"), watch)
}

/// A chain of `stages` transitions with one token at its top: never more
/// than one transition function to run at a time, and none held.
fn chain(stages: usize) -> (Net, Arc<Watch>) {
    let watch = Watch::new(1);
    let mut b = NetBuilder::new();
    let mut from = b.place::<u32>("Stage0");
    b.seed(from, [0]);
    for i in 1..=stages {
        let to = b.place::<u32>(format!("Stage{i}"));
        let watch = Arc::clone(&watch);
        b.transition(
            format!("Step{i}"),
            (TakeArc::new(from).named("from"),),
            (to.named("to"),),
            move |n: Lent<u32>| {
                watch.call();
                (*n + 1,)
            },
        );
        from = to;
    }
    watched(b.build().expect("a chain"), watch)
}

/// One transition, `Fetch`, of `calls` tokens and an auto-concurrency
/// of as many, `per_thread` of its calls to a thread, each held until
/// `quorum` run at once.
fn fetches(calls: u32, per_thread: u32, quorum: usize) -> (Net, Arc<Watch>) {
    let watch = Watch::new(quorum);
    let mut b = NetBuilder::new();
    let urls = b.place::<u32>("Urls");
    let pages = b.place::<u32>("Pages");
    b.seed(urls, 0..calls);
    let seen = Arc::clone(&watch);
    b.transition(
        "Fetch",
        (TakeArc::new(urls).named("url"),),
        (pages.named("page").passing_on("url"),),
        move |n: Lent<u32>| {
            seen.call();
            (n.pass_on(),)
        },
    )
    .auto_concurrency(calls)
    .per_thread(per_thread);
    watched(b.build().expect("fetches"), watch)
}

/// `net` with its launches counted by `watch`.
fn watched(mut net: Net, watch: Arc<Watch>) -> (Net, Arc<Watch>) {
    watch.count_launches(&mut net);
    (net, watch)
}

fn threads(n: usize) -> Mode {
    Mode::ConcurrentWith {
        threads: NonZeroUsize::new(n).expect("not zero"),
    }
}

fn run(net: &mut Net, mode: Mode) -> RunSummary {
    drivers::run(net, mode, Limits::default()).expect("nothing fails")
}

/// The calls wait until as many run at once as the thread limit allows,
/// which they reach; and no launch ever has more launched and not ended
/// than that.
#[test]
fn a_run_never_has_more_functions_running_than_its_thread_limit() {
    for limit in [1, 2, 3, 5] {
        let (mut net, watch) = independent(16, limit);
        let summary = run(&mut net, threads(limit));
        assert!(summary.quiesced);
        assert_eq!(
            summary.counts.landed, 16,
            "limit {limit}: every function ran"
        );
        assert_eq!(
            watch.peak(),
            limit,
            "limit {limit}: as many at once as it has"
        );
        assert_eq!(
            watch.unended(),
            limit,
            "limit {limit}: never launched past it"
        );
        assert!(
            watch.threads().len() <= limit,
            "limit {limit}: {} threads",
            watch.threads().len()
        );
        assert!(net.in_flight().is_empty());
    }
}

#[test]
fn the_default_thread_limit_is_16_on_every_machine() {
    let limit = 16;
    let (mut net, watch) = independent(2 * limit + 1, limit);
    let summary = run(&mut net, Mode::Concurrent);
    assert_eq!(summary.counts.landed, 2 * limit as u64 + 1);
    assert_eq!(
        watch.peak(),
        limit,
        "{} at once, limit {limit}",
        watch.peak()
    );
    assert_eq!(watch.unended(), limit, "never launched past the limit");
    assert!(watch.threads().len() <= limit);
}

#[test]
fn with_one_thread_a_run_still_makes_progress() {
    let (mut net, watch) = chain(4);
    let summary = run(&mut net, threads(1));
    assert!(summary.quiesced);
    assert_eq!(summary.counts.landed, 4);
    assert_eq!(watch.peak(), 1);
    assert_eq!(watch.unended(), 1);
    let threads_used = watch.threads();
    assert_eq!(threads_used.len(), 1, "one worker ran every function");
    assert!(
        !threads_used.contains(&thread::current().id()),
        "off the driver's thread"
    );

    let (mut net, watch) = independent(6, 1);
    let signal = RunSignal::new();
    let summary = drivers::run_indefinitely(&mut net, threads(1), None, &signal, |net| {
        if net.counts().landed == 6 {
            signal.stop();
        }
    })
    .expect("nothing fails");
    assert_eq!(summary.counts.landed, 6);
    assert_eq!(watch.peak(), 1);
    assert_eq!(watch.unended(), 1, "one launched at a time");
}

#[test]
fn a_worker_is_spawned_only_when_no_worker_is_free() {
    // One transition function at a time down a chain: the one worker is
    // free each time.
    let (mut net, watch) = chain(5);
    run(&mut net, threads(8));
    assert_eq!(watch.threads().len(), 1);

    // Two functions that each wait for the other to start: two workers, of
    // eight allowed.
    let watch = Watch::new(1);
    let both = Arc::new(Barrier::new(2));
    let mut b = NetBuilder::new();
    for i in 0..2 {
        let inbox = b.place::<u32>(format!("In{i}"));
        let out = b.place::<u32>(format!("Out{i}"));
        b.seed(inbox, [i]);
        let (watch, both) = (Arc::clone(&watch), Arc::clone(&both));
        b.transition(
            format!("Work{i}"),
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            move |n: Lent<u32>| {
                both.wait();
                watch.call();
                (n.pass_on(),)
            },
        );
    }
    let mut net = b.build().expect("two independent transitions");
    run(&mut net, threads(8));
    assert_eq!(watch.threads().len(), 2);
}

#[test]
fn the_workers_are_named() {
    let (mut net, watch) = independent(3, 1);
    run(&mut net, Mode::Concurrent);
    assert_eq!(
        *watch.names.lock().unwrap(),
        HashSet::from([Some("petritype worker".to_owned())])
    );
}

/// A transition function that reads runs on a worker like any other.
#[test]
fn a_reading_transition_function_runs_on_a_worker_like_any_other() {
    let threads_seen: Arc<Mutex<HashSet<Option<String>>>> = Arc::default();
    let mut b = NetBuilder::new();
    let ticks = b.place::<u32>("Ticks");
    let live = b.place::<u32>("Live");
    let sums = b.place::<u32>("Sums");
    b.seed(ticks, [1, 2, 3]);
    b.seed(live, [10]);
    let seen = Arc::clone(&threads_seen);
    b.transition(
        "Bump",
        (
            TakeArc::new(ticks).named("ticks"),
            ReadArc::new(live).named("live"),
        ),
        (sums.named("sums"),),
        move |tick: Lent<u32>, live: &u32| {
            seen.lock()
                .unwrap()
                .insert(thread::current().name().map(str::to_owned));
            (*live + *tick,)
        },
    );
    let mut net = b.build().expect("one reading transition");

    let summary = run(&mut net, Mode::Concurrent);

    assert_eq!(summary.counts.landed, 3);
    assert_eq!(net.count(sums.id()), 3);
    assert_eq!(net.count(live.id()), 1, "read, and still there");
    assert_eq!(
        *threads_seen.lock().unwrap(),
        HashSet::from([Some("petritype worker".to_owned())]),
        "every function ran on a worker, none on the driver's thread"
    );
}

/// A firing whose transition function cannot start for want of a thread is
/// not launched: its tokens stay in their places, its real-time limit does
/// not count, and once a firing lands the next launch is chosen afresh,
/// here in declaration order.
#[test]
fn a_firing_beyond_the_cap_is_not_launched_and_its_limit_does_not_count() {
    // Work0, of no limit, holds the one thread for longer than the limit of
    // each of the others, whose functions return at once: had a queued
    // firing's limit counted, it would have run out of time. The hold is a
    // lower bound on real time; the others' limit is far longer than a
    // transition function that returns at once takes.
    const LIMIT: Duration = Duration::from_millis(100);
    let order: Arc<Mutex<Vec<usize>>> = Arc::default();
    let mut b = NetBuilder::new();
    let mut inboxes = Vec::new();
    for i in 0..5 {
        let inbox = b.place::<usize>(format!("In{i}"));
        let out = b.place::<usize>(format!("Out{i}"));
        b.seed(inbox, [i]);
        inboxes.push(inbox);
        let order = Arc::clone(&order);
        let mut work = b.transition(
            format!("Work{i}"),
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            move |n: Lent<usize>| {
                order.lock().unwrap().push(*n);
                if *n == 0 {
                    thread::sleep(LIMIT + Duration::from_millis(20));
                }
                (n.pass_on(),)
            },
        );
        if i > 0 {
            work.real_time_limit(LIMIT);
        }
    }
    let mut net = b.build().expect("independent transitions");

    // Every round, nothing beyond the one thread is in flight, and every
    // other token is still in its place.
    let most = AtomicUsize::new(0);
    let signal = RunSignal::new();
    let summary = drivers::run_indefinitely(&mut net, threads(1), None, &signal, |net| {
        let in_flight = net.firings_in_flight().len();
        most.fetch_max(in_flight, Ordering::SeqCst);
        let waiting = inboxes
            .iter()
            .map(|inbox| net.count(inbox.id()))
            .sum::<usize>();
        let landed = net.counts().landed as usize;
        assert_eq!(
            waiting + in_flight + landed,
            5,
            "no token taken and left waiting"
        );
        if landed == 5 {
            signal.stop();
        }
    })
    .expect("no function ran out of time");

    assert_eq!(summary.counts.landed, 5);
    assert_eq!(summary.counts.failed, 0);
    assert_eq!(
        most.load(Ordering::SeqCst),
        1,
        "one firing in flight at most"
    );
    assert_eq!(*order.lock().unwrap(), [0, 1, 2, 3, 4]);
}

/// With 10 calls to a thread and 2 threads, exactly 20 run at once: the
/// shares are summed exactly (added up in floating point, the twentieth
/// tenth would seem not to fit).
#[test]
fn per_thread_lets_that_many_calls_share_a_thread_exactly() {
    let (mut net, watch) = fetches(25, 10, 20);
    let summary = run(&mut net, threads(2));
    assert_eq!(summary.counts.landed, 25);
    assert_eq!(watch.peak(), 20, "2 threads of 10");
    assert_eq!(watch.unended(), 20, "never launched past them");
    assert!(
        watch.threads().len() <= 20,
        "each function has a thread of its own, reused: {}",
        watch.threads().len()
    );

    // At one to a thread, the thread limit is the count.
    let (mut net, watch) = fetches(5, 1, 2);
    run(&mut net, threads(2));
    assert_eq!(watch.peak(), 2);
    assert_eq!(watch.unended(), 2);

    // Thirds and halves in one thread: three thirds fill it, and a half
    // never runs beside two thirds (2/3 + 1/2 is more than 1). In sixths of
    // a thread: the functions running and the most at once; and, at each
    // launch, the functions launched and the functions ended, and the most
    // launched and not ended. The functions wait until the thread is full.
    #[derive(Default)]
    struct Sixths {
        live: u32,
        peak: u32,
        launched: u32,
        ended: u32,
        unended: u32,
    }
    let sixths: Arc<Mutex<Sixths>> = Arc::default();
    let full = Gate::new();
    let mut b = NetBuilder::new();
    let mut shares = Vec::new();
    for (name, tokens, per_thread) in [("Third", 3_u32, 3_u32), ("Half", 2, 2)] {
        let inbox = b.place::<u32>(format!("{name}s"));
        b.seed(inbox, 0..tokens);
        let (sixths, full) = (Arc::clone(&sixths), full.clone());
        let share = 6 / per_thread;
        let id = b
            .transition(
                name,
                (TakeArc::new(inbox).named("inbox"),),
                (),
                move |_: Lent<u32>| {
                    {
                        let mut sixths = sixths.lock().unwrap();
                        sixths.live += share;
                        sixths.peak = sixths.peak.max(sixths.live);
                        if sixths.live == 6 {
                            full.open();
                        }
                    }
                    full.pass();
                    let mut sixths = sixths.lock().unwrap();
                    sixths.live -= share;
                    sixths.ended += share;
                },
            )
            .auto_concurrency(tokens)
            .per_thread(per_thread)
            .id();
        shares.push((id, share));
    }
    let mut net = b.build().expect("thirds and halves");
    let seen = Arc::clone(&sixths);
    net.observe(move |event, way, _| {
        if let (true, Event::Launched { transition, .. }) = (way.is_empty(), event) {
            let (_, share) = shares.iter().find(|(id, _)| id == transition).unwrap();
            let mut sixths = seen.lock().unwrap();
            sixths.launched += share;
            sixths.unended = sixths.unended.max(sixths.launched - sixths.ended);
        }
    });
    let summary = run(&mut net, threads(1));
    assert_eq!(summary.counts.landed, 5);
    let sixths = sixths.lock().unwrap();
    assert_eq!(sixths.peak, 6, "one whole thread at most, and filled");
    assert_eq!(sixths.unended, 6, "never launched past one thread");
}

/// A transition waiting for a thread is firable: it holds a transition of
/// lower priority back, an inline one that needs no thread included, and
/// launches first once a thread is free.
#[test]
fn a_transition_waiting_for_a_thread_holds_lower_ones_back() {
    let started: Arc<Mutex<Vec<&'static str>>> = Arc::default();
    let mut b = NetBuilder::new();
    let slow_in = b.place::<u32>("SlowIn");
    let urgent = b.place::<u32>("Urgent");
    let chores = b.place::<u32>("Chores");
    b.port(urgent);
    b.port(chores);
    b.seed(slow_in, [0]);
    // Slow holds the one thread at a gate.
    let slow_ends = Gate::new();
    let log = |name: &'static str, gate: Option<Gate>| {
        let started = Arc::clone(&started);
        move |_: Lent<u32>| {
            started.lock().unwrap().push(name);
            if let Some(gate) = &gate {
                gate.pass();
            }
        }
    };
    let slow = b
        .transition(
            "Slow",
            (TakeArc::new(slow_in).named("in"),),
            (),
            log("Slow", Some(slow_ends.clone())),
        )
        .id();
    b.transition(
        "High",
        (TakeArc::new(urgent).named("in"),),
        (),
        log("High", None),
    )
    .priority(1.0);
    b.transition(
        "Low",
        (TakeArc::new(chores).named("in"),),
        (),
        log("Low", None),
    )
    .inline();
    let mut net = b.build().expect("a net of three");

    // Once Slow has the one thread, High and Low become enabled together.
    // Slow ends only after the round that follows, whose launch phase met
    // them both enabled while it ran.
    let most = AtomicUsize::new(0);
    let fed = AtomicBool::new(false);
    let signal = RunSignal::new();
    drivers::run_indefinitely(&mut net, threads(1), None, &signal, |net| {
        most.fetch_max(net.firings_in_flight().len(), Ordering::SeqCst);
        if fed.load(Ordering::SeqCst) {
            slow_ends.open();
        } else if net.is_in_flight(slow) {
            fed.store(true, Ordering::SeqCst);
            net.put(urgent, 1);
            net.put(chores, 2);
            signal.wake();
        }
        if net.counts().landed == 3 {
            signal.stop();
        }
    })
    .expect("nothing fails");

    assert_eq!(*started.lock().unwrap(), ["Slow", "High", "Low"]);
    assert_eq!(most.load(Ordering::SeqCst), 1, "High waited unlaunched");
}

/// A run starts its next step at once while a transition function can
/// start: a transition a launch enables, here by emptying the place its
/// inhibitor arc watches, launches while that function is still running, in
/// a run of either kind.
#[test]
fn a_transition_a_launch_enables_does_not_wait_for_a_landing() {
    for endless in [false, true] {
        let (tell, told) = mpsc::channel::<()>();
        let tell = Mutex::new(Some(tell));
        let told = Mutex::new(told);
        let saw: Arc<Mutex<Option<bool>>> = Arc::default();
        let mut b = NetBuilder::new();
        let queue = b.place::<u32>("Queue");
        let gate = b.place::<u32>("Gate");
        b.seed(queue, [0]);
        b.seed(gate, [0]);
        let seen = Arc::clone(&saw);
        b.transition(
            "Take",
            (TakeArc::new(queue).named("queue"),),
            (),
            move |_: Lent<u32>| {
                // Waits for Free to start beside it, which it does at
                // once; or gives up after the tests' patience.
                let started = told.lock().unwrap().recv_timeout(PATIENCE).is_ok();
                *seen.lock().unwrap() = Some(started);
            },
        );
        b.transition(
            "Free",
            (TakeArc::new(gate).named("gate"),),
            (),
            move |_: Lent<u32>| {
                if let Some(tell) = tell.lock().unwrap().take() {
                    let _ = tell.send(());
                }
            },
        )
        .inhibitor(InhibitorArc::new(queue).named("queue_empty"));
        let mut net = b.build().expect("a gate");

        if endless {
            let signal = RunSignal::new();
            drivers::run_indefinitely(&mut net, threads(2), None, &signal, |net| {
                if net.counts().landed == 2 {
                    signal.stop();
                }
            })
            .expect("nothing fails");
        } else {
            run(&mut net, threads(2));
        }

        assert_eq!(net.counts().landed, 2, "endless {endless}");
        assert_eq!(
            *saw.lock().unwrap(),
            Some(true),
            "endless {endless}: Free started while Take ran"
        );
    }
}

/// `per_thread` is 1 unless declared, and is read on the transition; 0 is
/// refused when the net is built, as an auto-concurrency of 0 is, and so
/// is any number but 1 on an inline transition, whose transition function
/// uses no thread.
#[test]
fn per_thread_is_one_unless_declared_and_is_checked_at_build() {
    use petritype::BuildError;

    let (net, _) = fetches(3, 10, 1);
    let (_, info) = net.transitions().next().unwrap();
    assert_eq!(info.per_thread, 10);
    let (net, _) = independent(1, 1);
    let (_, info) = net.transitions().next().unwrap();
    assert_eq!(info.per_thread, 1, "unless declared");

    let refused = |per_thread: u32, inline: bool| {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let mut cook = b.transition(
            "Cook",
            (TakeArc::new(inbox).named("in"),),
            (),
            |_: Lent<u32>| (),
        );
        cook.per_thread(per_thread);
        if inline {
            cook.inline();
        }
        b.build().err()
    };
    let zero = refused(0, false).expect("no function could ever start");
    assert!(
        matches!(&zero, BuildError::InvalidPerThread { transition, .. } if transition == "Cook"),
        "{zero:?}"
    );
    assert!(zero.to_string().contains("\"Cook\""), "{zero}");
    let inline = refused(10, true).expect("an inline function shares no thread");
    assert!(
        matches!(&inline, BuildError::PerThreadInline { transition, per_thread: 10, .. } if transition == "Cook"),
        "{inline:?}"
    );
    assert!(inline.to_string().contains("inline"), "{inline}");
    assert!(
        refused(1, true).is_none(),
        "1 on an inline transition is the default"
    );
    assert!(matches!(
        refused(0, true),
        Some(BuildError::InvalidPerThread { .. })
    ));
}
