//! Where the system gives no thread for a try that comes due as the runner
//! catches up of its own, at a wake no request made, and no call counts, a
//! started net stops `transition_failed` with that error, as the library's
//! run ends (`rules/firing.md` 27), and a request that waits for the firing
//! is answered `thread_unavailable`, as the library's wait is refused
//! (PROTOCOL.md §6.3); with neither, a `thread_unavailable` notification
//! tells it. It was only written to stderr. A try whose executor takes no
//! task goes the same way, `no_spawner`, its notification too, which this
//! runner alone has. No test sleeps or polls: the clock reads a source
//! moved by hand.

use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petritype::{
    Clock, ExternalState, Guard, Lent, Loan, ManualTime, Net, NetBuilder, TakeArc, Timing,
};
use petritype_runner::protocol::{Notification, Request};
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Gate, Wakes, refusing_executor, settle};

thread_local! {
    /// Whether the system refuses the threads asked for by the net of the
    /// test on this thread, which launches every transition function.
    static REFUSING: Cell<bool> = const { Cell::new(false) };
    /// What the system waits for before it refuses one, if anything: as many
    /// functions come to the gate.
    static ONCE: RefCell<Option<(Gate, usize)>> = const { RefCell::new(None) };
}

/// Starts a thread for a transition function, unless [`REFUSING`] says the
/// system refuses one.
fn refusing_starter(work: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    if REFUSING.get() {
        if let Some((gate, calls)) = ONCE.take() {
            gate.arrivals(calls);
        }
        return Err(std::io::Error::other("no threads here"));
    }
    std::thread::spawn(work);
    Ok(())
}

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// 2026-12-12T09:00:00Z.
fn nine() -> SystemTime {
    UNIX_EPOCH + secs(1_797_066_000)
}

/// Why `Charge`'s second try did not launch, after its name and where it
/// is.
const STAYS: &str = " did not launch: no thread could be had for its transition function (no \
                     threads here), so its firing 1 stays between tries, its next try due; a \
                     transition function runs on a thread of its own unless its transition is \
                     declared inline";

fn refused() -> String {
    format!("transition \"Charge\"{STAYS}")
}

/// A function whose first call is declined, and whose later ones are done.
fn declined_first() -> impl Fn() -> std::io::Result<()> + Send + Sync + 'static {
    let tried = AtomicBool::new(false);
    move || {
        if tried.swap(true, Ordering::SeqCst) {
            Ok(())
        } else {
            Err(std::io::Error::other("declined"))
        }
    }
}

/// `Charge`, on a thread, whose first try is declined, its second due 5
/// seconds later.
fn charging(b: &mut NetBuilder) {
    let orders = b.place::<u32>("Orders");
    let paid = b.place::<u32>("Paid");
    b.seed(orders, [7]);
    let done = declined_first();
    b.transition(
        "Charge",
        (TakeArc::new(orders).named("order"),),
        (paid.named("paid").passing_on("order"),),
        move |order: Lent<u32>| done().map(|()| (order.pass_on(),)),
    )
    .tries(2)
    .wait_between_tries(Timing::after(secs(5)));
}

/// Whether the executor refuses the tasks of the one test that has it do
/// so.
static NO_TASKS: AtomicBool = AtomicBool::new(false);

/// The same for every other test here, whose tasks it takes.
static ALL_TASKS: AtomicBool = AtomicBool::new(false);

struct H {
    owner: Owner,
    wakes: Wakes,
    hand: ManualTime,
    next: u64,
}

impl H {
    /// The net `make` builds, loaded on a clock that runs from nine at the
    /// speed of a source moved by hand.
    fn load(make: impl Fn(&mut NetBuilder) + Send + Sync + 'static) -> H {
        let hand = ManualTime::new(nine());
        let source = hand.clone();
        let entry = NetEntry::new("till", move |_: &Params| -> Result<Net, LoadError> {
            let mut b = NetBuilder::new();
            b.exposed();
            b.clock(Clock::real().source(source.clone()));
            make(&mut b);
            let mut net = b.build()?;
            net.set_thread_starter(refusing_starter);
            if let Some(till) = net.place_named("Till") {
                net.subnet_scope(till, |till| till.set_thread_starter(refusing_starter))
                    .expect("a subnet");
            }
            Ok(net)
        });
        let mut owner = Owner::new(vec![entry], Default::default(), secs(30));
        owner.set_spawner(refusing_executor(&ALL_TASKS));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            hand,
            next: 0,
        };
        let clock = json!({"kind": "simulated", "start": "2026-12-12T09:00:00.000Z", "rate": 1});
        let lines = h.send("load", json!({"net": "till", "threads": 4, "clock": clock}));
        assert!(lines.last().unwrap().get("result").is_some(), "{lines:#?}");
        h
    }

    fn input(&mut self, input: Input) -> Vec<Value> {
        settle(&mut self.owner, &self.wakes, input, false)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
                Outgoing::Exit => None,
            })
            .collect()
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        self.input(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }))
    }

    /// The next function's return, heard.
    fn returned(&mut self) -> Vec<Value> {
        self.wakes.take(1);
        self.input(Input::Returned)
    }

    /// `Charge` launched by a request, which waits for its end where
    /// `wait`, and left between its tries.
    fn charged(&mut self, wait: bool) {
        self.send("fire", json!({"transition": "Charge", "wait": wait}));
        let lines = self.returned();
        assert_eq!(told(&lines)[0], "try_failed", "{lines:#?}");
        assert!(!told(&lines).contains(&"answer"), "{lines:#?}");
    }

    /// What the owner tells as `Charge`'s try comes due and is refused a
    /// thread.
    fn due_with_no_thread(&mut self) -> Vec<Value> {
        assert_eq!(self.owner.wake_in(), Some(secs(5)), "woken for the try");
        self.hand.move_on(secs(5));
        REFUSING.set(true);
        let lines = self.input(Input::Tick);
        REFUSING.set(false);
        lines
    }

    /// The firing stayed between tries, its try due: the next call that
    /// lands launches it.
    fn tries_again(&mut self) {
        let lines = self.send("step", json!({}));
        assert_eq!(told(&lines)[0], "try_launched", "{lines:#?}");
        let lines = self.returned();
        assert_eq!(told(&lines)[0], "landed", "{lines:#?}");
    }
}

/// What each of `lines` is: a notification's method, or `answer` or
/// `error`.
fn told(lines: &[Value]) -> Vec<&str> {
    lines
        .iter()
        .map(|line| match line["method"].as_str() {
            Some(method) => method,
            None if line.get("error").is_some() => "error",
            None => "answer",
        })
        .collect()
}

/// The stop of a run a try refused a thread ends.
fn stop(stamp: u64) -> Value {
    json!({"method": "execution_stopped", "params": {
        "reason": "transition_failed",
        "error_type": "error",
        "message": format!("the run's next firing is refused: {}", refused()),
        "marking_stamp": stamp,
        "running": false, "running_stamp": 2,
    }})
}

#[test]
fn a_started_net_stops_on_a_try_refused_a_thread_at_a_wake() {
    let mut h = H::load(charging);
    h.send("start", json!({}));
    let lines = h.returned();
    assert_eq!(told(&lines)[0], "try_failed", "{lines:#?}");
    assert_eq!(h.due_with_no_thread(), [stop(2)]);
    h.tries_again();
}

/// `Pour`, async, waits at a gate.
fn pouring(b: &mut NetBuilder, gate: &Gate) {
    let cups = b.place::<u32>("Cups");
    b.seed(cups, [1]);
    let held = gate.clone();
    b.transition_async(
        "Pour",
        (TakeArc::new(cups).named("cup"),),
        (),
        move |_: Loan<u32>| {
            let held = held.clone();
            async move { held.pass() }
        },
    )
    .real_time_limit(secs(600));
}

/// `Pour`, the run's own firing, runs on no thread, so nothing gives one
/// back and no turn comes while it runs: the net ran on, telling nothing.
#[test]
fn a_started_net_with_an_async_firing_of_its_own_in_flight_stops_on_a_try_refused_a_thread() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut h = H::load(move |b| {
        charging(b);
        pouring(b, &held);
    });
    h.charged(false);
    let lines = h.send("start", json!({}));
    let launched: Vec<&Value> = lines
        .iter()
        .filter(|line| line["method"] == "launched")
        .map(|line| &line["params"]["transition"])
        .collect();
    assert_eq!(launched, ["Pour"]);
    gate.arrivals(1);
    assert_eq!(h.due_with_no_thread(), [stop(3)]);
    gate.open();
    let lines = h.returned();
    assert!(told(&lines).contains(&"try_launched"), "{lines:#?}");
    h.returned();
}

/// The answer waited on, the try due and nothing to launch it. A running
/// net stops after that answer, as after that of a request whose firing
/// failed.
#[test]
fn a_request_that_waits_for_the_firing_is_answered_thread_unavailable() {
    for running in [false, true] {
        let mut h = H::load(charging);
        h.charged(true);
        if running {
            h.send("start", json!({}));
        }
        let answer = json!({"id": "2", "error": {
            "message": refused(),
            "code": "thread_unavailable",
        }});
        let mut expected = vec![answer];
        if running {
            expected.push(stop(2));
        }
        assert_eq!(h.due_with_no_thread(), expected, "running {running}");
        h.tries_again();
    }
}

/// `Pour`'s request waits for `Pour` alone, which goes on: it is told by a
/// notification.
#[test]
fn a_request_that_waits_for_another_firing_waits_on() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut h = H::load(move |b| {
        charging(b);
        pouring(b, &held);
    });
    h.charged(false);
    h.send("fire", json!({"transition": "Pour", "wait": true}));
    gate.arrivals(1);
    assert_eq!(told(&h.due_with_no_thread()), ["thread_unavailable"]);
    gate.open();
    let lines = h.returned();
    let answer = lines.last().unwrap();
    assert_eq!(
        answer["result"]["firings"][0]["status"], "landed",
        "{answer}"
    );
}

/// No request waits for it and the net does not run: a notification, once
/// for the wake, which names the firing, in a net inside by its address
/// too, and reads back as the protocol's type.
#[test]
fn with_no_request_waiting_and_no_run_a_notification_tells_it() {
    let mut h = H::load(charging);
    h.charged(false);
    let lines = h.due_with_no_thread();
    assert_eq!(
        lines,
        [json!({"method": "thread_unavailable", "params": {
            "error_type": "ThreadUnavailable",
            "message": refused(),
            "firing": 1,
            "transition": "Charge",
            "marking_stamp": 2,
            "running": false, "running_stamp": 0,
        }})]
    );
    let read: Notification = serde_json::from_value(lines[0].clone()).unwrap();
    assert!(!read.is_state(), "it moves no stamp");
    assert_eq!(serde_json::to_value(&read).unwrap(), lines[0]);
    assert_eq!(h.owner.wake_in(), None, "and no wake comes for it again");
    h.tries_again();
}

/// The subnet `Till` with [`charging`]'s net.
fn till(b: &mut NetBuilder) {
    let mut inner = NetBuilder::new();
    inner.exposed();
    charging(&mut inner);
    b.subnet_place("Till", inner.build().unwrap());
}

#[test]
fn a_try_in_a_net_inside_is_told_with_its_address() {
    let mut h = H::load(till);
    let state = h.send("get_state", json!({}));
    let subnet = state[0]["result"]["marking"]["places"]["Till"]["subnet"]["nested_id"].clone();
    // An unnamed fire's firing inside is run within the request.
    h.send("fire", json!({}));
    h.wakes.take(1);
    let words = format!(
        "transition \"Charge\" in the net with nested_id {}, the subnet of place \"Till\",{STAYS}",
        subnet.as_str().unwrap()
    );
    assert_eq!(
        h.due_with_no_thread(),
        [json!({"method": "thread_unavailable", "params": {
            "error_type": "ThreadUnavailable",
            "message": words,
            "firing": 1,
            "transition": "Charge",
            "path": [{"place": "Till"}],
            "nested_id": subnet,
            "marking_stamp": 0,
            "running": false, "running_stamp": 0,
        }})]
    );
}

#[test]
fn a_request_that_waits_for_a_firing_in_a_net_inside_is_answered_thread_unavailable() {
    let mut h = H::load(till);
    h.send("fire", json!({"wait": true}));
    h.wakes.take(1);
    let lines = h.due_with_no_thread();
    assert_eq!(told(&lines), ["error"], "{lines:#?}");
    let error = &lines[0]["error"];
    assert_eq!(error["code"], "thread_unavailable");
    let message = error["message"].as_str().unwrap();
    assert!(
        message.contains("the subnet of place \"Till\""),
        "{message}"
    );
}

/// The try comes due unseen, and the first turn of a `start` finds it: the
/// answer that waits for its firing comes before the stop.
#[test]
fn a_turn_refused_a_thread_answers_the_request_that_waits_before_the_net_stops() {
    let mut h = H::load(charging);
    h.charged(true);
    h.hand.move_on(secs(5));
    REFUSING.set(true);
    let lines = h.send("start", json!({}));
    REFUSING.set(false);
    assert_eq!(told(&lines), ["answer", "error", "execution_stopped"]);
    assert_eq!(lines[1]["id"], "2");
    assert_eq!(lines[1]["error"]["code"], "thread_unavailable");
    assert_eq!(lines[2], stop(2));
    h.tries_again();
}

/// The try comes due once the turn has launched the tries due and before its
/// own fire, which then meets it: `Soon`'s try, due earlier, lands, and
/// `Peek`'s guard, asked as that is told, takes 2 seconds. The answer comes
/// before the stop here too.
#[test]
fn a_turn_s_own_fire_refused_a_thread_answers_before_the_net_stops() {
    let armed = Arc::new(AtomicBool::new(false));
    let arming = Arc::clone(&armed);
    let source = Arc::new(Mutex::new(None::<ManualTime>));
    let hand = Arc::clone(&source);
    let mut h = H::load(move |b| {
        charging(b);
        let soon = b.place::<u32>("Early");
        b.seed(soon, [1]);
        let done = declined_first();
        b.transition(
            "Soon",
            (TakeArc::new(soon).named("one"),),
            (),
            move |_: Lent<u32>| done(),
        )
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(secs(3)));
        let sky = b.place::<u32>("Sky");
        b.seed(sky, [1]);
        let (armed, hand) = (Arc::clone(&armed), Arc::clone(&hand));
        b.transition(
            "Peek",
            (TakeArc::new(sky).named("sky"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .reads_external_state(ExternalState::new().what("the sky"))
        .guard(Guard::function("clear", ("sky",), move |_: &u32| {
            if armed.swap(false, Ordering::SeqCst) {
                hand.lock().unwrap().as_ref().unwrap().move_on(secs(2));
            }
            false
        }));
    });
    *source.lock().unwrap() = Some(h.hand.clone());
    h.charged(true);
    h.send("fire", json!({"transition": "Soon"}));
    h.hand.move_on(secs(3));
    arming.store(true, Ordering::SeqCst);
    REFUSING.set(true);
    let lines = h.send("start", json!({}));
    REFUSING.set(false);
    assert_eq!(
        told(&lines)
            .into_iter()
            .filter(|told| *told != "enabled")
            .collect::<Vec<_>>(),
        [
            "answer",
            "try_launched",
            "landed",
            "error",
            "execution_stopped"
        ],
        "{lines:#?}"
    );
    assert!(!arming.load(Ordering::SeqCst), "Peek was asked");
    let last = &lines[lines.len() - 2..];
    assert_eq!((&last[0]["id"], &last[1]), (&json!("2"), &stop(6)));
}

/// `Break`, whose only try fails as the same catch-up finds `Charge`'s try
/// due: that failure stops the running net, launching nothing more, and the
/// wake it then asks for at once tells the try by a notification, the net
/// not running.
#[test]
fn a_try_refused_a_thread_once_another_failure_stopped_the_net_is_told_after_the_stop() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut h = H::load(move |b| {
        charging(b);
        let cups = b.place::<u32>("Cups");
        b.seed(cups, [1]);
        let held = held.clone();
        b.transition_async(
            "Break",
            (TakeArc::new(cups).named("cup"),),
            (),
            move |_: Loan<u32>| {
                let held = held.clone();
                async move {
                    held.pass();
                    Err::<(), _>(std::io::Error::other("broke"))
                }
            },
        )
        .real_time_limit(secs(600));
    });
    h.charged(false);
    h.send("start", json!({}));
    gate.arrivals(1);
    gate.open();
    h.wakes.take(1);
    let lines = h.due_with_no_thread();
    assert_eq!(
        told(&lines),
        ["failed", "enabled", "execution_stopped"],
        "{lines:#?}"
    );
    assert_eq!(lines[2]["params"]["message"], "broke");
    assert_eq!(h.owner.wake_in(), Some(Duration::ZERO), "a wake at once");
    REFUSING.set(true);
    let lines = h.input(Input::Tick);
    REFUSING.set(false);
    assert_eq!(
        lines,
        [json!({"method": "thread_unavailable", "params": {
            "error_type": "ThreadUnavailable",
            "message": refused(),
            "firing": 1,
            "transition": "Charge",
            "marking_stamp": 4,
            "running": false, "running_stamp": 2,
        }})]
    );
    assert_eq!(h.owner.wake_in(), None, "and no wake comes for it again");
}

/// An executor that runs each task on a thread of its own, one that never
/// waits, and has the thread come to `done`, open, once the task has ended.
fn telling_executor(done: Gate) -> petritype::Spawner {
    petritype::Spawner::on_own_threads(move |task| {
        let done = done.clone();
        std::thread::spawn(move || {
            gate::run_to_its_end(task);
            done.pass();
        });
        Ok(())
    })
}

/// `Break`, async, whose last try, due as `Charge`'s is and before it, has
/// failed as the same catch-up is refused a thread for `Charge`'s: it lands
/// as that call ends. Its failure stops the net, and the thread is told
/// after the stop here too, by the answer that waits for the firing where
/// one does.
#[test]
fn a_try_refused_a_thread_before_another_s_failure_lands_is_told_after_the_stop_too() {
    for wait in [false, true] {
        let gone = Gate::new();
        gone.open();
        let dropped = gone.clone();
        let mut h = H::load(move |b| {
            let cups = b.place::<u32>("Cups");
            b.seed(cups, [1]);
            b.transition_async(
                "Break",
                (TakeArc::new(cups).named("cup"),),
                (),
                |_: Loan<u32>| async { Err::<(), _>(std::io::Error::other("broke")) },
            )
            .tries(2)
            .wait_between_tries(Timing::after(secs(5)));
            charging(b);
        });
        h.owner.set_spawner(telling_executor(dropped));
        h.send("fire", json!({"transition": "Break"}));
        h.returned();
        h.charged(wait);
        h.send("start", json!({}));
        ONCE.set(Some((gone, 2)));
        let lines = h.due_with_no_thread();
        assert_eq!(
            told(&lines)
                .into_iter()
                .filter(|told| *told != "enabled")
                .collect::<Vec<_>>(),
            ["try_launched", "failed", "execution_stopped"],
            "waited for {wait}: {lines:#?}"
        );
        assert_eq!(lines.last().unwrap()["params"]["message"], "broke");
        assert_eq!(h.owner.wake_in(), Some(Duration::ZERO), "{wait}");
        REFUSING.set(true);
        let lines = h.input(Input::Tick);
        REFUSING.set(false);
        let expected = if wait { "error" } else { "thread_unavailable" };
        assert_eq!(told(&lines), [expected], "waited for {wait}: {lines:#?}");
        if !wait {
            assert_eq!(lines[0]["params"]["running"], false);
        }
        assert_eq!(h.owner.wake_in(), None, "{wait}: told once");
    }
}

/// Why `Fetch`'s second try did not launch.
const NOT_TAKEN: &str = "transition \"Fetch\" cannot launch: its function is async, and its \
                         spawner refused its task: it takes no task here, so its firing 1 stays \
                         between tries, its next try due";

/// `Fetch`, async, whose first try is declined, its second due 5 seconds
/// later.
fn fetching(b: &mut NetBuilder) {
    let orders = b.place::<u32>("Orders");
    b.seed(orders, [7]);
    let done = declined_first();
    b.transition_async(
        "Fetch",
        (TakeArc::new(orders).named("order"),),
        (),
        move |_: Loan<u32>| {
            let done = done();
            async move { done }
        },
    )
    .tries(2)
    .wait_between_tries(Timing::after(secs(5)));
}

/// What the runner tells of `Fetch`'s try, due, no executor taking it, in
/// a loaded net of `make`, after `before`: its request waits where `wait`.
/// With what the wake tells that the owner then asks for at once, if any.
fn due_with_no_executor(
    make: impl Fn(&mut NetBuilder) + Send + Sync + 'static,
    wait: bool,
    before: impl FnOnce(&mut H),
) -> (Vec<Value>, Vec<Value>) {
    NO_TASKS.store(false, Ordering::SeqCst);
    let mut h = H::load(make);
    h.owner.set_spawner(refusing_executor(&NO_TASKS));
    h.send("fire", json!({"transition": "Fetch", "wait": wait}));
    h.returned();
    before(&mut h);
    NO_TASKS.store(true, Ordering::SeqCst);
    h.hand.move_on(secs(5));
    let lines = h.input(Input::Tick);
    let then = match h.owner.wake_in() {
        Some(Duration::ZERO) => h.input(Input::Tick),
        _ => Vec::new(),
    };
    NO_TASKS.store(false, Ordering::SeqCst);
    (lines, then)
}

/// The `no_spawner` notification of `Fetch`'s try, `running` having changed
/// `runs` times.
fn no_spawner(stamp: u64, runs: u64) -> Value {
    json!({"method": "no_spawner", "params": {
        "error_type": "NoSpawner",
        "message": NOT_TAKEN,
        "firing": 1,
        "transition": "Fetch",
        "marking_stamp": stamp,
        "running": false, "running_stamp": runs,
    }})
}

/// `Fetch`'s second try, which no executor takes: the answer that waits is
/// `no_spawner`, and a running net stops; with neither, a `no_spawner`
/// notification tells it, as `thread_unavailable` tells a thread, also
/// after the stop another failure makes. One test, since its tries share
/// one executor's refusal.
#[test]
fn a_try_no_executor_takes_is_told_the_same_way() {
    for (wait, running) in [(true, false), (false, true), (true, true), (false, false)] {
        let case = format!("wait {wait}, running {running}");
        let (lines, then) = due_with_no_executor(fetching, wait, |h| {
            if running {
                h.send("start", json!({}));
            }
        });
        let mut expected = Vec::new();
        if wait {
            expected
                .push(json!({"id": "2", "error": {"message": NOT_TAKEN, "code": "no_spawner"}}));
        }
        if running {
            expected.push(json!({"method": "execution_stopped", "params": {
                "reason": "transition_failed",
                "error_type": "error",
                "message": format!("the run's next firing is refused: {NOT_TAKEN}"),
                "marking_stamp": 2,
                "running": false, "running_stamp": 2,
            }}));
        }
        if !wait && !running {
            expected.push(no_spawner(2, 0));
            let read: Notification = serde_json::from_value(lines[0].clone()).unwrap();
            assert!(!read.is_state(), "it moves no stamp");
            assert_eq!(serde_json::to_value(&read).unwrap(), lines[0]);
        }
        assert_eq!(lines, expected, "{case}");
        assert_eq!(then, [Value::Null; 0], "{case}: no wake for it again");
    }

    let gate = Gate::new();
    let held = gate.clone();
    let (lines, then) = due_with_no_executor(
        move |b| {
            fetching(b);
            let cups = b.place::<u32>("Cups");
            b.seed(cups, [1]);
            let held = held.clone();
            b.transition(
                "Break",
                (TakeArc::new(cups).named("cup"),),
                (),
                move |_: Lent<u32>| {
                    held.pass();
                    Err::<(), _>(std::io::Error::other("broke"))
                },
            )
            .real_time_limit(secs(600));
        },
        false,
        |h| {
            h.send("start", json!({}));
            gate.arrivals(1);
            gate.open();
            h.wakes.take(1);
        },
    );
    assert_eq!(
        told(&lines)
            .into_iter()
            .filter(|told| *told != "enabled")
            .collect::<Vec<_>>(),
        ["failed", "execution_stopped"],
        "{lines:#?}"
    );
    let stop = &lines.last().unwrap()["params"];
    assert_eq!(stop["message"], "broke");
    let stamp = stop["marking_stamp"].as_u64().unwrap();
    assert_eq!(then, [no_spawner(stamp, 2)]);
}

/// The answer of request `id` as `Charge`'s try gets no thread: its own
/// refusal, `act` naming what it asked, or, with none, one that waited.
fn unavailable(id: &str, act: Option<&str>) -> Value {
    let message = act.map_or_else(refused, |act| format!("{act} is refused: {}", refused()));
    json!({"id": id, "error": {"message": message, "code": "thread_unavailable"}})
}

/// The try comes due as its transition is switched off, the runner's wake
/// for it passed; switched on again, a request finds it due and gets no
/// thread: the request that waits for the firing is answered so too, after
/// it. It was left waiting until a later call landed.
#[test]
fn a_request_refused_a_thread_for_a_due_try_answers_the_one_that_waits_for_its_firing() {
    for (method, params, act) in [
        ("step", json!({}), "a step"),
        ("fire", json!({}), "a firing"),
        (
            "fire",
            json!({"transition": "Charge"}),
            "firing \"Charge\" by name",
        ),
        ("cancel", json!({"firing": 9}), "cancelling firing 9"),
        ("launch", json!({"firing": 9}), "launching firing 9"),
    ] {
        let case = format!("{method} {params}");
        let mut h = H::load(charging);
        h.charged(true);
        h.send("switch_off", json!({"transition": "Charge"}));
        h.hand.move_on(secs(5));
        assert_eq!(h.input(Input::Tick), [Value::Null; 0], "{case}");
        let lines = h.send("switch_on", json!({"transition": "Charge"}));
        assert_eq!(told(&lines), ["switched", "answer"], "{case}");
        REFUSING.set(true);
        let lines = h.send(method, params);
        REFUSING.set(false);
        assert_eq!(
            lines,
            [unavailable("5", Some(act)), unavailable("2", None)],
            "{case}"
        );
        h.tries_again();
    }
}

/// So where the request is one to a net inside, which lands and launches in
/// the whole tree first, and the firing waited for is in that net.
#[test]
fn a_request_to_a_net_inside_refused_a_thread_answers_the_one_that_waits() {
    for method in ["cancel", "launch"] {
        let mut h = H::load(till);
        h.send("fire", json!({"wait": true}));
        h.returned();
        h.hand.move_on(secs(5));
        REFUSING.set(true);
        let lines = h.send(method, json!({"firing": 9, "path": [{"place": "Till"}]}));
        REFUSING.set(false);
        assert_eq!(told(&lines), ["error", "error"], "{method}: {lines:#?}");
        assert_eq!(
            (&lines[0]["id"], &lines[1]["id"]),
            (&json!("3"), &json!("2"))
        );
        for line in &lines {
            assert_eq!(line["error"]["code"], "thread_unavailable", "{method}");
        }
    }
}

/// The call that would launch the try ends with the error, not the run
/// (`rules/firing.md` 27), which has an async firing of its own in flight
/// and takes no turn meanwhile; no notification tells it either.
#[test]
fn a_request_refused_a_thread_for_a_due_try_stops_no_running_net() {
    for waited in [true, false] {
        let gate = Gate::new();
        let held = gate.clone();
        let mut h = H::load(move |b| {
            charging(b);
            pouring(b, &held);
        });
        h.charged(waited);
        h.send("start", json!({}));
        gate.arrivals(1);
        h.hand.move_on(secs(5));
        REFUSING.set(true);
        let lines = h.send("step", json!({}));
        REFUSING.set(false);
        let mut expected = vec![unavailable("4", Some("a step"))];
        if waited {
            expected.push(unavailable("2", None));
        }
        assert_eq!(lines, expected, "waited {waited}");
        let state = h.send("get_state", json!({}));
        assert_eq!(state[0]["result"]["running"], true, "waited {waited}");
        gate.open();
        let lines = h.returned();
        assert!(told(&lines).contains(&"try_launched"), "{lines:#?}");
        h.returned();
    }
}

/// The wake that finds `Charge`'s try due lands `Pour` first, whose request
/// waits: what that changed, the notification, then the answer.
#[test]
fn the_notification_comes_after_what_landed_and_before_the_answers_that_completes() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut h = H::load(move |b| {
        charging(b);
        pouring(b, &held);
    });
    h.charged(false);
    h.send("fire", json!({"transition": "Pour", "wait": true}));
    gate.arrivals(1);
    gate.open();
    h.wakes.take(1);
    let lines = h.due_with_no_thread();
    assert_eq!(
        told(&lines)
            .into_iter()
            .filter(|told| *told != "enabled")
            .collect::<Vec<_>>(),
        ["landed", "thread_unavailable", "answer"],
        "{lines:#?}"
    );
    h.tries_again();
}

/// `Ring`'s try, inline and due by then too, waits behind the one refused a
/// thread at the runner's wake, a net running or not (`rules/firing.md` 27):
/// the next call launches both, `Charge`'s first.
#[test]
fn a_try_due_after_one_refused_a_thread_waits_behind_it_at_a_wake() {
    for running in [false, true] {
        let mut h = H::load(|b| {
            charging(b);
            let bells = b.place::<u32>("Bells");
            b.seed(bells, [1]);
            let rings = declined_first();
            b.transition(
                "Ring",
                (TakeArc::new(bells).named("bell"),),
                (),
                move |_: Lent<u32>| rings(),
            )
            .inline()
            .tries(2)
            .wait_between_tries(Timing::after(secs(5)));
        });
        h.charged(false);
        h.send("fire", json!({"transition": "Ring"}));
        if running {
            h.send("start", json!({}));
        }
        let lines = h.due_with_no_thread();
        let expected = if running {
            "execution_stopped"
        } else {
            "thread_unavailable"
        };
        assert_eq!(told(&lines), [expected], "{lines:#?}");
        let lines = h.send("step", json!({}));
        let tried: Vec<&Value> = lines
            .iter()
            .filter(|line| line["method"] == "try_launched")
            .map(|line| &line["params"]["transition"])
            .collect();
        assert_eq!(tried, ["Charge", "Ring"], "{running}");
        h.wakes.take(1);
        h.input(Input::Returned);
    }
}
