//! A concurrent run has a capacity in threads (since 2026-12-07; a pool of
//! `workers` that queued what it could not run until then): at most
//! `available_parallelism` for `Mode::Concurrent`, `threads` for
//! `Mode::ConcurrentWith`, each body using `1 / per_thread` of it. A firing
//! is launched only when its body can start: one that cannot waits unlaunched,
//! firable, with its tokens in their places, and holds lower transitions
//! back. A worker thread is spawned only when a body is to start and no
//! worker is free. The bodies count themselves here, how many run at once
//! and on which threads.

use std::collections::HashSet;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Barrier, Mutex};
use std::thread::{self, ThreadId};
use std::time::Duration;

use petritype::drivers::{self, Limits, Mode, RunSignal, RunSummary};
use petritype::{InhibitorArc, Lent, Net, NetBuilder, ReadArc, TakeArc};

/// What the bodies saw: how many ran at once at most, and the threads they
/// ran on.
#[derive(Default)]
struct Watch {
    live: AtomicUsize,
    peak: AtomicUsize,
    threads: Mutex<HashSet<ThreadId>>,
    names: Mutex<HashSet<Option<String>>>,
}

impl Watch {
    /// One body's run: counted in, held for `hold`, counted out.
    fn body(&self, hold: Duration) {
        let inside = self.live.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(inside, Ordering::SeqCst);
        let current = thread::current();
        self.threads.lock().unwrap().insert(current.id());
        self.names
            .lock()
            .unwrap()
            .insert(current.name().map(str::to_owned));
        thread::sleep(hold);
        self.live.fetch_sub(1, Ordering::SeqCst);
    }

    fn peak(&self) -> usize {
        self.peak.load(Ordering::SeqCst)
    }

    fn threads(&self) -> HashSet<ThreadId> {
        self.threads.lock().unwrap().clone()
    }
}

/// `width` independent transitions, each with one token of its own, each
/// body watched and holding for `hold`: everything enabled at once.
fn independent(width: usize, hold: Duration) -> (Net, Arc<Watch>) {
    let watch = Arc::new(Watch::default());
    let mut b = NetBuilder::new();
    for i in 0..width {
        let inbox = b.place::<usize>(format!("In{i}"));
        let out = b.place::<usize>(format!("Out{i}"));
        b.seed(inbox, [i]);
        let watch = Arc::clone(&watch);
        b.transition(
            format!("Work{i}"),
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            move |n: Lent<usize>| {
                watch.body(hold);
                (n.pass_on(),)
            },
        );
    }
    (b.build().expect("independent transitions"), watch)
}

/// A chain of `stages` transitions with one token at its top: never more
/// than one body to run at a time.
fn chain(stages: usize, hold: Duration) -> (Net, Arc<Watch>) {
    let watch = Arc::new(Watch::default());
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
                watch.body(hold);
                (*n + 1,)
            },
        );
        from = to;
    }
    (b.build().expect("a chain"), watch)
}

/// One transition, `Fetch`, of `bodies` tokens and an auto-concurrency of
/// as many, `per_thread` of its bodies to a thread, each holding `hold`.
fn fetches(bodies: u32, per_thread: u32, hold: Duration) -> (Net, Arc<Watch>) {
    let watch = Arc::new(Watch::default());
    let mut b = NetBuilder::new();
    let urls = b.place::<u32>("Urls");
    let pages = b.place::<u32>("Pages");
    b.seed(urls, 0..bodies);
    let seen = Arc::clone(&watch);
    b.transition(
        "Fetch",
        (TakeArc::new(urls).named("url"),),
        (pages.named("page"),),
        move |n: Lent<u32>| {
            seen.body(hold);
            (n.pass_on(),)
        },
    )
    .auto_concurrency(bodies)
    .per_thread(per_thread);
    (b.build().expect("fetches"), watch)
}

fn threads(n: usize) -> Mode {
    Mode::ConcurrentWith {
        threads: NonZeroUsize::new(n).expect("not zero"),
    }
}

fn run(net: &mut Net, mode: Mode) -> RunSummary {
    drivers::run(net, mode, Limits::default()).expect("nothing fails")
}

#[test]
fn a_run_never_has_more_bodies_running_than_its_cap() {
    for cap in [1, 2, 3, 5] {
        let (mut net, watch) = independent(16, Duration::from_millis(10));
        let summary = run(&mut net, threads(cap));
        assert!(summary.quiesced);
        assert_eq!(summary.counts.landed, 16, "cap {cap}: every body ran");
        assert_eq!(watch.peak(), cap, "cap {cap}: as many at once as it has");
        assert!(
            watch.threads().len() <= cap,
            "cap {cap}: {} threads",
            watch.threads().len()
        );
        assert!(net.in_flight().is_empty());
    }
}

#[test]
fn the_default_cap_is_the_machine_s_parallelism() {
    let cap = thread::available_parallelism().map_or(1, NonZeroUsize::get);
    let (mut net, watch) = independent(2 * cap + 1, Duration::from_millis(20));
    let summary = run(&mut net, Mode::Concurrent);
    assert_eq!(summary.counts.landed, 2 * cap as u64 + 1);
    assert!(watch.peak() <= cap, "{} at once, cap {cap}", watch.peak());
    assert!(watch.threads().len() <= cap);
}

#[test]
fn with_one_thread_a_run_still_makes_progress() {
    let (mut net, watch) = chain(4, Duration::from_millis(1));
    let summary = run(&mut net, threads(1));
    assert!(summary.quiesced);
    assert_eq!(summary.counts.landed, 4);
    assert_eq!(watch.peak(), 1);
    let threads_used = watch.threads();
    assert_eq!(threads_used.len(), 1, "one worker ran every body");
    assert!(
        !threads_used.contains(&thread::current().id()),
        "off the driver's thread"
    );

    let (mut net, watch) = independent(6, Duration::from_millis(1));
    let signal = RunSignal::new();
    let summary = drivers::run_indefinitely(&mut net, threads(1), None, &signal, |net| {
        if net.counts().landed == 6 {
            signal.stop();
        }
    })
    .expect("nothing fails");
    assert_eq!(summary.counts.landed, 6);
    assert_eq!(watch.peak(), 1);
}

#[test]
fn a_worker_is_spawned_only_when_no_worker_is_free() {
    // One body at a time down a chain: the one worker is free each time.
    let (mut net, watch) = chain(5, Duration::from_millis(1));
    run(&mut net, threads(8));
    assert_eq!(watch.threads().len(), 1);

    // Two bodies that each wait for the other to start: two workers, of
    // eight allowed.
    let watch = Arc::new(Watch::default());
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
            (out.named("out"),),
            move |n: Lent<u32>| {
                both.wait();
                watch.body(Duration::ZERO);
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
    let (mut net, watch) = independent(3, Duration::from_millis(1));
    run(&mut net, Mode::Concurrent);
    assert_eq!(
        *watch.names.lock().unwrap(),
        HashSet::from([Some("petritype worker".to_owned())])
    );
}

/// A body that reads runs on a worker like any other (since round 7a of
/// stage 2; until then it ran inside `launch`, on the driver's thread).
#[test]
fn a_reading_body_runs_on_a_worker_like_any_other() {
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
        "every body ran on a worker, none on the driver's thread"
    );
}

/// A firing whose body cannot start for want of a thread is not launched
/// (since 2026-12-07; until then it was launched and queued for a worker):
/// its tokens stay in their places, its real-time limit does not count, and
/// when a body returns the next launch is chosen afresh, here in declaration
/// order.
#[test]
fn a_firing_beyond_the_cap_is_not_launched_and_its_limit_does_not_count() {
    let order: Arc<Mutex<Vec<usize>>> = Arc::default();
    let mut b = NetBuilder::new();
    let mut inboxes = Vec::new();
    for i in 0..5 {
        let inbox = b.place::<usize>(format!("In{i}"));
        let out = b.place::<usize>(format!("Out{i}"));
        b.seed(inbox, [i]);
        inboxes.push(inbox);
        let order = Arc::clone(&order);
        b.transition(
            format!("Work{i}"),
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out"),),
            move |n: Lent<usize>| {
                order.lock().unwrap().push(*n);
                thread::sleep(Duration::from_millis(40));
                (n.pass_on(),)
            },
        )
        // Queued behind two others, a body would run out of time.
        .real_time_limit(Duration::from_millis(70));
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
    .expect("no body ran out of time");

    assert_eq!(summary.counts.landed, 5);
    assert_eq!(summary.counts.failed, 0);
    assert_eq!(
        most.load(Ordering::SeqCst),
        1,
        "one firing in flight at most"
    );
    assert_eq!(*order.lock().unwrap(), [0, 1, 2, 3, 4]);
}

/// With 10 bodies to a thread and 2 threads, exactly 20 run at once: the
/// shares are summed exactly (added up in floating point, the twentieth
/// tenth would seem not to fit).
#[test]
fn per_thread_lets_that_many_bodies_share_a_thread_exactly() {
    let (mut net, watch) = fetches(25, 10, Duration::from_millis(150));
    let summary = run(&mut net, threads(2));
    assert_eq!(summary.counts.landed, 25);
    assert_eq!(watch.peak(), 20, "2 threads of 10");
    assert!(
        watch.threads().len() <= 20,
        "each body has a thread of its own, reused: {}",
        watch.threads().len()
    );

    // At one to a thread, the cap is the count.
    let (mut net, watch) = fetches(5, 1, Duration::from_millis(50));
    run(&mut net, threads(2));
    assert_eq!(watch.peak(), 2);

    // Thirds and halves in one thread: three thirds fill it, and a half
    // never runs beside two thirds (2/3 + 1/2 is more than 1).
    let live = Arc::new(Mutex::new((0_u32, 0_u32, 0_u32)));
    let mut b = NetBuilder::new();
    for (name, tokens, per_thread) in [("Third", 3_u32, 3_u32), ("Half", 2, 2)] {
        let inbox = b.place::<u32>(format!("{name}s"));
        b.seed(inbox, 0..tokens);
        let live = Arc::clone(&live);
        b.transition(
            name,
            (TakeArc::new(inbox).named("inbox"),),
            (),
            move |_: Lent<u32>| {
                let count = |by: i32| {
                    let mut live = live.lock().unwrap();
                    if per_thread == 3 {
                        live.0 = live.0.saturating_add_signed(by);
                    } else {
                        live.1 = live.1.saturating_add_signed(by);
                    }
                    // In sixths of a thread.
                    live.2 = live.2.max(2 * live.0 + 3 * live.1);
                };
                count(1);
                thread::sleep(Duration::from_millis(40));
                count(-1);
            },
        )
        .auto_concurrency(tokens)
        .per_thread(per_thread);
    }
    let mut net = b.build().expect("thirds and halves");
    let summary = run(&mut net, threads(1));
    assert_eq!(summary.counts.landed, 5);
    assert_eq!(
        live.lock().unwrap().2,
        6,
        "one whole thread at most, and filled"
    );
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
    let log = |name: &'static str, hold: u64| {
        let started = Arc::clone(&started);
        move |_: Lent<u32>| {
            started.lock().unwrap().push(name);
            thread::sleep(Duration::from_millis(hold));
        }
    };
    let slow = b
        .transition(
            "Slow",
            (TakeArc::new(slow_in).named("in"),),
            (),
            log("Slow", 150),
        )
        .id();
    b.transition(
        "High",
        (TakeArc::new(urgent).named("in"),),
        (),
        log("High", 1),
    )
    .priority(1.0);
    b.transition(
        "Low",
        (TakeArc::new(chores).named("in"),),
        (),
        log("Low", 0),
    )
    .inline();
    let mut net = b.build().expect("a net of three");

    // Once Slow has the one thread, High and Low become enabled together.
    let most = AtomicUsize::new(0);
    let fed = AtomicBool::new(false);
    let signal = RunSignal::new();
    drivers::run_indefinitely(&mut net, threads(1), None, &signal, |net| {
        most.fetch_max(net.firings_in_flight().len(), Ordering::SeqCst);
        if net.is_in_flight(slow) && !fed.swap(true, Ordering::SeqCst) {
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

/// A run starts its next step at once while a body can start (since
/// 2026-12-07; until then it waited for a landing after every step that
/// launched): a transition a launch enables, here by emptying the place its
/// inhibitor arc watches, launches while that body is still running, in a
/// run of either kind.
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
                // Waits, a while, for Free to start beside it.
                let started = told
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_millis(300))
                    .is_ok();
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
/// is any number but 1 on an inline transition, whose body uses no thread.
#[test]
fn per_thread_is_one_unless_declared_and_is_checked_at_build() {
    use petritype::BuildError;

    let (net, _) = fetches(3, 10, Duration::ZERO);
    let (_, info) = net.transitions().next().unwrap();
    assert_eq!(info.per_thread, 10);
    let (net, _) = independent(1, Duration::ZERO);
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
    let zero = refused(0, false).expect("no body could ever start");
    assert!(
        matches!(&zero, BuildError::InvalidPerThread { transition } if transition == "Cook"),
        "{zero:?}"
    );
    assert!(zero.to_string().contains("\"Cook\""), "{zero}");
    let inline = refused(10, true).expect("an inline body shares no thread");
    assert!(
        matches!(&inline, BuildError::PerThreadInline { transition, per_thread: 10 } if transition == "Cook"),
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
