//! An async function whose executor lets go of its task past its firing's
//! real-time limit is told `timed_out` (PROTOCOL.md §7.1), the letting go
//! after it, then the `switched` of a transition its failure switches off,
//! and the started net goes on; let go of before the limit it is told
//! `cancelled`, and the net stops, however late the runner looks. The
//! source of real time is moved by hand.

use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Wake};
use std::thread::{JoinHandle, Thread};
use std::time::{Duration, UNIX_EPOCH};

use petritype::{Clock, FiringTask, Loan, ManualTime, Net, NetBuilder, Spawner, TakeArc};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, Wakes, settle};

const LET_GO: &str =
    "the executor of its async function let go of its task before the function returned";

fn lines(outgoing: Vec<Outgoing>) -> Vec<Value> {
    outgoing
        .into_iter()
        .filter_map(|outgoing| match outgoing {
            Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
            Outgoing::Exit => None,
        })
        .collect()
}

#[test]
fn past_its_limit_it_is_told_timed_out_and_before_it_cancelled() {
    for late in [true, false] {
        let hand = ManualTime::new(UNIX_EPOCH);
        let source = hand.clone();
        let entry = NetEntry::new("site", move |_: &Params| -> Result<Net, LoadError> {
            let mut b = NetBuilder::new();
            b.clock(Clock::real().source(source.clone()));
            let pages = b.place::<u32>("Pages");
            b.seed(pages, [7]);
            b.transition_async(
                "Fetch",
                (TakeArc::new(pages).named("page"),),
                (),
                |page: Loan<u32>| async move {
                    let _page = page;
                    std::future::pending::<()>().await;
                },
            )
            .real_time_limit(Duration::from_secs(5))
            .switched_off_when_failed(true);
            Ok(b.build()?)
        });
        let mut owner = Owner::new(vec![entry], Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let tasks: Arc<Mutex<Vec<FiringTask>>> = Arc::default();
        let keeps = Arc::clone(&tasks);
        owner.set_spawner(Spawner::on_own_threads(move |task| {
            keeps.lock().unwrap().push(task);
            Ok(())
        }));
        for (id, method, params) in [
            ("1", "load", json!({"net": "site"})),
            ("2", "start", json!({})),
        ] {
            let request = Input::Request(Request {
                id: id.into(),
                method: method.into(),
                params,
            });
            lines(settle(&mut owner, &wakes, request, false));
        }
        assert_eq!(
            tasks.lock().unwrap().len(),
            1,
            "late {late}: Fetch launched"
        );

        if late {
            hand.move_on(Duration::from_secs(6));
        }
        tasks.lock().unwrap().clear();
        if !late {
            hand.move_on(Duration::from_secs(6));
        }
        wakes.take(1);
        let told = lines(settle(&mut owner, &wakes, Input::Returned, false));

        let methods: Vec<&str> = told
            .iter()
            .map(|line| line["method"].as_str().unwrap())
            .filter(|method| *method != "enabled")
            .collect();
        let failed = &told[0]["params"];
        if late {
            assert_eq!(methods, ["failed", "switched", "execution_stopped"]);
            assert_eq!(failed["kind"], "timed_out");
            assert_eq!(
                failed["error"],
                format!(
                    "firing 1 of transition \"Fetch\" ran out of its real_time_limit of 5 s: it \
                     failed late; then its transition function failed: {LET_GO}"
                )
            );
            assert_eq!(told[1]["params"]["transition"], "Fetch");
            let stop = &told.last().unwrap()["params"];
            assert_eq!(stop["reason"], "no_enabled_transitions", "the net went on");
        } else {
            assert_eq!(methods, ["failed", "execution_stopped"]);
            assert_eq!(failed["kind"], "cancelled");
            assert_eq!(failed["error"], LET_GO);
            let stop = &told.last().unwrap()["params"];
            assert_eq!(stop["reason"], "transition_failed");
            assert_eq!(stop["message"], LET_GO);
        }
    }
}

/// Wakes the thread that polls a task.
struct Unpark(Thread);

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Waits at its gate as it is dropped.
struct Slow(Gate);

impl Drop for Slow {
    fn drop(&mut self) {
        self.0.pass();
    }
}

/// Let go of in time on another thread, its future still being dropped as
/// the time passes its real-time limit, or its deadline: no look can end the
/// firing until that is over, which wakes the runner, so that the runner
/// asks for no wake of the time meanwhile, a net running or not, the firing
/// in the loaded net or inside. It asked for one at once, again and again.
#[test]
fn a_task_dropped_slowly_past_its_limit_asks_for_no_wake() {
    for (deadline, inside, running) in [
        (false, false, false),
        (false, true, false),
        (true, false, true),
        (true, true, false),
    ] {
        let case = format!("deadline {deadline}, inside {inside}, running {running}");
        let (hand, gate, begun) = (ManualTime::new(UNIX_EPOCH), Gate::new(), Gate::new());
        begun.open();
        let (source, held, begins) = (hand.clone(), gate.clone(), begun.clone());
        let entry = NetEntry::new("site", move |_: &Params| -> Result<Net, LoadError> {
            let mut b = NetBuilder::new();
            b.exposed();
            let pages = b.place::<u32>("Pages");
            b.seed(pages, [7]);
            let (held, begins) = (held.clone(), begins.clone());
            // A firing inside is in flight beside the runner's requests only
            // on a later try, which the runner's wake launches.
            let tried = AtomicBool::new(false);
            let mut fetch = b.transition_async(
                "Fetch",
                (TakeArc::new(pages).named("page"),),
                (),
                move |_: Loan<u32>| {
                    let fails = inside && !tried.swap(true, Ordering::SeqCst);
                    let slow = (!fails).then(|| Slow(held.clone()));
                    let begins = begins.clone();
                    async move {
                        let _slow = slow;
                        if !fails {
                            begins.pass();
                            std::future::pending::<()>().await;
                        }
                        Err::<(), _>(std::io::Error::other("declined"))
                    }
                },
            );
            fetch
                .tries(2)
                .wait_between_tries(petritype::Timing::after(Duration::from_secs(1)));
            if deadline {
                fetch.net_time_deadline(petritype::Timing::after(Duration::from_secs(5)));
            } else {
                fetch.real_time_limit(Duration::from_secs(5));
            }
            let mut b = if inside {
                let mut around = NetBuilder::new();
                around.exposed();
                around.subnet_place("Shed", b.build()?);
                around
            } else {
                b
            };
            b.clock(Clock::real().source(source.clone()));
            Ok(b.build()?)
        });
        let mut owner = Owner::new(vec![entry], Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        // Each task is polled on a thread of its own until it is done, or,
        // waiting, is let go of there.
        let (lets_go, threads) = (Arc::new(AtomicBool::new(false)), Arc::default());
        let (let_go, keeps): (_, Arc<Mutex<Vec<JoinHandle<()>>>>) =
            (Arc::clone(&lets_go), Arc::clone(&threads));
        owner.set_spawner(Spawner::on_own_threads(move |mut task| {
            let let_go = Arc::clone(&let_go);
            keeps.lock().unwrap().push(std::thread::spawn(move || {
                let waker = Arc::new(Unpark(std::thread::current())).into();
                let mut context = Context::from_waker(&waker);
                while Pin::new(&mut task).poll(&mut context).is_pending()
                    && !let_go.load(Ordering::SeqCst)
                {
                    std::thread::park();
                }
            }));
            Ok(())
        }));
        let clock = json!({"kind": "simulated", "start": "2026-12-12T09:00:00.000Z", "rate": 1});
        let start = if running { "start" } else { "fire" };
        for (id, method, params) in [
            ("1", "load", json!({"net": "site", "clock": clock})),
            ("2", start, json!({})),
        ] {
            let request = Input::Request(Request {
                id: id.into(),
                method: method.into(),
                params,
            });
            lines(settle(&mut owner, &wakes, request, false));
        }
        if inside {
            wakes.take(1);
            hand.move_on(Duration::from_secs(1));
            lines(settle(&mut owner, &wakes, Input::Tick, false));
        }
        begun.arrivals(1);
        assert!(owner.wake_in().is_some(), "{case}: its limit is ahead");
        let letting_go = threads.lock().unwrap().pop().expect(&case);
        lets_go.store(true, Ordering::SeqCst);
        letting_go.thread().unpark();
        gate.arrivals(1);
        hand.move_on(Duration::from_secs(6));

        let told = lines(settle(&mut owner, &wakes, Input::Tick, false));
        assert!(told.is_empty(), "{case}: {told:#?}");
        assert_eq!(owner.wake_in(), None, "{case}");
        gate.open();
        letting_go.join().unwrap();
        wakes.take(1);
        let told = lines(settle(&mut owner, &wakes, Input::Returned, false));
        let failed = match told[0]["method"].as_str() {
            Some("nested") => &told[0]["params"]["event"]["params"],
            _ => &told[0]["params"],
        };
        assert_eq!(failed["kind"], "cancelled", "{case}: {told:#?}");
    }
}
