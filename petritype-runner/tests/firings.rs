//! What the shared recordings cannot show exactly, the runner's own (PROTOCOL.md
//! §6.3): several firings in flight, landing as their functions return; a
//! request beside a running net's firing; waiting for a thread; a firing
//! cancelled by `reset` and by `load`, whose function keeps the new net
//! from launching until its return is told with its generation; and
//! `threads` at `load`. Every transition function that must still run when
//! the test looks is held at a gate, and a return is awaited through the
//! owner's wake, so that no line depends on timing.

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use petritype::control::Control;
use petritype::{Lent, Net, NetBuilder, Priority, TakeArc};
use petritype_runner::protocol::{Notification, Request, State, ThreadLimit};
use petritype_runner::{
    InFlightNow, Input, LoadError, NetEntry, Outgoing, Owner, Params, StatusCell,
};
use serde_json::{Value, json};

/// How long a test waits for a transition function to start or to return
/// before it fails.
const PATIENCE: Duration = Duration::from_secs(10);

// ----- a gate ------------------------------------------------------------------

/// The test's side of a gate: it hears each transition function that
/// reaches the gate, and lets one through at a time.
struct Gate {
    reached: Receiver<()>,
    open: Sender<()>,
}

/// The functions' side of a gate.
#[derive(Clone)]
struct Held {
    reached: Sender<()>,
    open: Arc<Mutex<Receiver<()>>>,
}

fn gate() -> (Gate, Held) {
    let (reached_tx, reached) = mpsc::channel();
    let (open, open_rx) = mpsc::channel();
    (
        Gate { reached, open },
        Held {
            reached: reached_tx,
            open: Arc::new(Mutex::new(open_rx)),
        },
    )
}

impl Held {
    /// Says the transition function has started, then waits until the test
    /// lets it go.
    fn hold(&self) {
        let _ = self.reached.send(());
        let _ = self.open.lock().unwrap().recv();
    }
}

impl Gate {
    /// Waits until a transition function has reached the gate.
    fn reached(&self) {
        self.reached
            .recv_timeout(PATIENCE)
            .expect("a function reached the gate");
    }

    /// Lets one transition function through.
    fn open(&self) {
        self.open.send(()).expect("a function waits at the gate");
    }
}

// ----- the nets ----------------------------------------------------------------

/// `Inbox -Slow-> Out` and `Spare -Quick-> Out`: `Slow` is held at `held`,
/// with an auto-concurrency of 2, and `Quick` is inline, so that it lands
/// within the request that fires it. `Inbox` holds two tokens and `Spare`
/// one. `Off` takes from `Spare` too, below `Quick`'s priority, and is
/// switched off; a control `slow` fires `Slow` and `off` fires `Off`.
fn yard(held: Held) -> impl Fn(&Params) -> Result<Net, LoadError> + Send + Sync + 'static {
    move |_: &Params| {
        let held = held.clone();
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let spare = b.place::<u32>("Spare");
        let out = b.place::<u32>("Out");
        b.seed(inbox, [1, 2]);
        b.seed(spare, [5]);
        let slow = b
            .transition(
                "Slow",
                (TakeArc::new(inbox).named("inbox"),),
                (out.named("out").passing_on("inbox"),),
                move |n: Lent<u32>| {
                    held.hold();
                    (n.pass_on(),)
                },
            )
            .auto_concurrency(2)
            .id();
        b.transition(
            "Quick",
            (TakeArc::new(spare).named("spare"),),
            (out.named("out").passing_on("spare"),),
            |n: Lent<u32>| (n.pass_on(),),
        )
        .inline();
        let off = b
            .transition(
                "Off",
                (TakeArc::new(spare).named("spare"),),
                (out.named("out").passing_on("spare"),),
                |n: Lent<u32>| (n.pass_on(),),
            )
            .priority(Priority::from(-1.0))
            .id();
        b.control(Control::fire("slow", "Slow", slow));
        b.control(Control::fire("off", "Off", off));
        let mut net = b.build()?;
        net.switch_off(off).expect("Off is the net's");
        Ok(net)
    }
}

// ----- the harness -------------------------------------------------------------

/// An owner over one net, `yard` unless a test names another, and the
/// channel its functions' returns are told on. Nothing is fed but what a
/// test feeds.
struct Runner {
    owner: Owner,
    returns: Receiver<()>,
    status: StatusCell,
    next: u64,
}

impl Runner {
    fn new(held: Held) -> Runner {
        Runner::over(NetEntry::new("yard", yard(held)))
    }

    /// An owner over the one net `entry`.
    fn over(entry: NetEntry) -> Runner {
        let status = StatusCell::default();
        let mut owner = Owner::new(vec![entry], Arc::clone(&status), Duration::from_secs(30));
        let (tell, returns) = mpsc::channel();
        owner.wake_on_return(move || {
            let _ = tell.send(());
        });
        Runner {
            owner,
            returns,
            status,
            next: 0,
        }
    }

    /// A runner with `yard` loaded with a thread limit of `threads`.
    fn loaded(held: Held, threads: u64) -> Runner {
        Runner::new(held).load("yard", threads)
    }

    /// This runner with the net `name` loaded with a thread limit of
    /// `threads`.
    fn load(mut self, name: &str, threads: u64) -> Runner {
        let lines = self.send("load", json!({"net": name, "threads": threads}));
        assert_eq!(
            lines.last().unwrap()["result"]["status"],
            "loaded",
            "{lines:#?}"
        );
        self
    }

    /// The lines of one input, and of the ticks a running net asks for
    /// after it.
    fn feed(&mut self, input: Input) -> Vec<Value> {
        let mut lines = Vec::new();
        let mut next = Some(input);
        while let Some(input) = next.take() {
            for outgoing in self.owner.handle(input) {
                if let Outgoing::Line(line) = outgoing {
                    lines.push(serde_json::from_str(&line).expect("every line is JSON"));
                }
            }
            if self.owner.wants_tick() {
                next = Some(Input::Tick);
            }
        }
        lines
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        self.feed(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }))
    }

    /// Waits for the next transition function's return, told by the wake,
    /// and feeds it.
    fn returned(&mut self) -> Vec<Value> {
        self.returned_together(1)
    }

    /// Waits until `calls` calls have returned, told by the wake,
    /// and feeds their returns as one: they land together.
    fn returned_together(&mut self, calls: usize) -> Vec<Value> {
        for _ in 0..calls {
            self.returns
                .recv_timeout(PATIENCE)
                .expect("a function returned and the wake said so");
        }
        self.feed(Input::Returned)
    }

    /// The answer to the last request among `lines`.
    fn answer<'a>(&self, lines: &'a [Value]) -> &'a Value {
        answer_to(lines, self.next)
    }

    fn state(&mut self) -> Value {
        let lines = self.send("get_state", json!({}));
        self.answer(&lines)["result"].clone()
    }
}

/// The answer to request `id` among `lines`.
fn answer_to(lines: &[Value], id: u64) -> &Value {
    lines
        .iter()
        .find(|line| line["id"].as_str() == Some(id.to_string().as_str()))
        .unwrap_or_else(|| panic!("no answer to {id} in {lines:#?}"))
}

/// Each line as a tag: a notification's method, or `"#id"` for an answer.
fn tags(lines: &[Value]) -> Vec<String> {
    lines
        .iter()
        .map(|line| match line.get("method") {
            Some(method) => method.as_str().unwrap().to_owned(),
            None => format!("#{}", line["id"].as_str().unwrap()),
        })
        .collect()
}

/// The `threads` of each `enabled` among `lines`, `null` where one says
/// nothing of them.
fn threads_told(lines: &[Value]) -> Vec<Value> {
    lines
        .iter()
        .filter(|line| line["method"] == "enabled")
        .map(|line| line["params"]["threads"].clone())
        .collect()
}

// ----- several firings in flight -----------------------------------------------

#[test]
fn two_firings_in_flight_land_as_their_functions_return_each_answered_at_launch() {
    let (gate, held) = gate();
    let mut runner = Runner::loaded(held, 4);

    let first = runner.send("fire", json!({"transition": "Slow"}));
    assert_eq!(tags(&first), ["launched", "enabled", "#2"]);
    assert_eq!(
        runner.answer(&first)["result"],
        json!({"firings": [{"firing": 1, "transition": "Slow"}], "marking_version": 1,
               "running": false}),
        "answered at launch, with no status: its function runs on"
    );
    assert_eq!(
        threads_told(&first),
        [json!({"limit": 4, "in_use": [[1, 1]]})]
    );
    gate.reached();

    let second = runner.send("fire", json!({"transition": "Slow"}));
    assert_eq!(tags(&second), ["launched", "enabled", "#3"]);
    assert_eq!(
        threads_told(&second),
        [json!({"limit": 4, "in_use": [[1, 2]]})]
    );
    gate.reached();
    let state = runner.state();
    assert_eq!(state["threads"], json!({"limit": 4, "in_use": [[1, 2]]}));
    assert_eq!(state["transitions"]["Slow"]["counts"]["launched"], 2);
    {
        let status = runner.status.lock().unwrap();
        assert_eq!(status.in_flight, 2, "both in flight");
        assert_eq!(
            status
                .longest
                .as_ref()
                .map(|longest| (longest.firing, longest.transition.as_str())),
            Some((1, "Slow")),
            "the one launched first"
        );
    }

    gate.open();
    let one = runner.returned();
    assert_eq!(tags(&one), ["landed", "enabled"]);
    assert_eq!(
        threads_told(&one),
        [json!({"limit": 4, "in_use": [[1, 1]]})]
    );
    gate.open();
    let other = runner.returned();
    assert_eq!(tags(&other), ["landed", "enabled"]);
    assert_eq!(threads_told(&other), [json!({"limit": 4, "in_use": []})]);
    let landed: Vec<u64> = [&one, &other]
        .iter()
        .map(|lines| lines[0]["params"]["firing"].as_u64().unwrap())
        .collect();
    let mut sorted = landed.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, [1, 2], "each landed once, whichever returned first");
    assert_eq!(
        *runner.status.lock().unwrap(),
        InFlightNow::default(),
        "nothing in flight"
    );
}

#[test]
fn a_fire_with_wait_is_answered_once_its_firing_has_ended_and_others_are_served_meanwhile() {
    let (gate, held) = gate();
    let mut runner = Runner::loaded(held, 4);

    let waiting = runner.send("fire", json!({"transition": "Slow", "wait": true}));
    assert_eq!(tags(&waiting), ["launched", "enabled"], "no answer yet");
    gate.reached();
    // Requests sent meanwhile are answered at once, a launch among them.
    let quick = runner.send("fire", json!({"transition": "Quick"}));
    assert_eq!(tags(&quick), ["launched", "landed", "enabled", "#3"]);
    assert_eq!(
        runner.answer(&quick)["result"]["firings"][0]["status"],
        "landed",
        "an inline function lands within its request"
    );
    gate.open();
    let ended = runner.returned();
    assert_eq!(
        tags(&ended),
        ["landed", "enabled", "#2"],
        "the answer after the landing"
    );
    let answer = &answer_to(&ended, 2)["result"]["firings"][0];
    assert_eq!(answer["status"], "landed");
    assert_eq!(answer["produced"][0]["place"], "Out");
}

// ----- beside a running net --------------------------------------------------------

#[test]
fn a_request_beside_a_running_net_s_firing_is_judged_at_once_and_a_refusal_stops_nothing() {
    let (gate, held) = gate();
    let mut runner = Runner::loaded(held, 4);

    // The run's first turn is Slow, highest in declaration order, held.
    let started = runner.send("start", json!({}));
    assert_eq!(tags(&started), ["#2", "launched", "enabled"]);
    gate.reached();

    // A named fire launches beside the run's firing.
    let quick = runner.send("fire", json!({"transition": "Quick"}));
    assert_eq!(tags(&quick), ["launched", "landed", "enabled", "#3"]);
    assert_eq!(runner.answer(&quick)["result"]["running"], true);
    // A refusal is answered and stops nothing.
    let refused = runner.send("fire", json!({"transition": "Off"}));
    assert_eq!(tags(&refused), ["#4"]);
    assert_eq!(refused[0]["error"]["code"], "not_enabled");
    // So are the reads and the switches, at once.
    let switched = runner.send("switch_on", json!({"transition": "Off"}));
    assert_eq!(tags(&switched), ["switched", "#5"]);
    assert_eq!(runner.state()["running"], true);
    assert_eq!(
        runner.state()["transitions"]["Slow"]["counts"]["launched"],
        1,
        "the run waits for its own firing before its next turn"
    );

    // Once its own firing lands, the run takes its next turn.
    gate.open();
    let next = runner.returned();
    assert_eq!(&tags(&next)[..2], ["landed", "enabled"]);
    assert_eq!(next[2]["method"], "launched", "{next:#?}");
    assert_eq!(next[2]["params"]["transition"], "Slow");
    gate.reached();
    let stopped = runner.send("stop", json!({}));
    assert_eq!(
        tags(&stopped),
        ["#8"],
        "stop is answered at once, and cancels nothing"
    );
    gate.open();
    let last = runner.returned();
    assert_eq!(
        tags(&last),
        ["landed", "enabled"],
        "and the run takes no more turns"
    );
}

// ----- waiting for a thread ----------------------------------------------------------

#[test]
fn a_transition_whose_function_does_not_fit_waits_for_a_thread_and_its_named_fire_is_refused() {
    let (gate, held) = gate();
    let mut runner = Runner::loaded(held, 1);

    let first = runner.send("fire", json!({"transition": "Slow"}));
    gate.reached();
    let entry = first
        .iter()
        .find(|line| line["method"] == "enabled")
        .map(|line| line["params"].clone())
        .expect("an enabled");
    assert_eq!(
        entry["transitions"]["Slow"],
        json!({"enabling_degree": 1, "waiting_for_free_token": false, "firable": true,
               "waiting_for_thread": true}),
        "one more token, firable, its tokens free, and the one thread in use"
    );
    assert_eq!(entry["threads"], json!({"limit": 1, "in_use": [[1, 1]]}));
    assert_eq!(
        runner.state()["transitions"]["Slow"]["waiting_for_thread"],
        true
    );

    let refused = runner.send("fire", json!({"transition": "Slow"}));
    assert_eq!(tags(&refused), ["#4"]);
    assert_eq!(refused[0]["error"]["code"], "waiting_for_thread");
    assert!(
        refused[0]["error"]["message"]
            .as_str()
            .unwrap()
            .starts_with("firing \"Slow\" by name is refused: "),
        "{refused:#?}"
    );
    // A step passes over it, and an inline transition function needs no
    // thread.
    let step = runner.send("step", json!({}));
    assert_eq!(
        runner.answer(&step)["result"]["firings"],
        json!([{"firing": 2, "transition": "Quick", "status": "landed",
                "produced": [{"arc": "out", "place": "Out", "id": "2", "label": "5"}]}])
    );

    gate.open();
    let landed = runner.returned();
    let entry = landed
        .iter()
        .find(|line| line["method"] == "enabled")
        .expect("an enabled");
    assert_eq!(
        entry["params"]["transitions"]["Slow"]["waiting_for_thread"],
        false
    );
    assert_eq!(
        entry["params"]["threads"],
        json!({"limit": 1, "in_use": []})
    );
}

/// Whether the thread starter of each test that has the system refuse a
/// thread refuses, by the test's own number, so that tests running at once
/// do not refuse each other's threads.
static REFUSING: [std::sync::atomic::AtomicBool; 4] =
    [const { std::sync::atomic::AtomicBool::new(false) }; 4];

/// Has the system refuse threads to the test numbered `AT`, or start them
/// again.
fn refuse<const AT: usize>(refusing: bool) {
    REFUSING[AT].store(refusing, std::sync::atomic::Ordering::SeqCst);
}

/// Starts a thread for a transition function, unless [`REFUSING`] says the
/// system refuses one to the test numbered `AT`.
fn refusing_starter<const AT: usize>(work: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    if REFUSING[AT].load(std::sync::atomic::Ordering::SeqCst) {
        return Err(std::io::Error::other("no threads here"));
    }
    std::thread::spawn(work);
    Ok(())
}

/// [`yard`], its threads started by [`refusing_starter`] for the test
/// numbered 0.
fn refusing_yard(held: Held) -> impl Fn(&Params) -> Result<Net, LoadError> + Send + Sync + 'static {
    let yard = yard(held);
    move |params: &Params| {
        let mut net = yard(params)?;
        net.set_thread_starter(refusing_starter::<0>);
        Ok(net)
    }
}

/// `Cook` takes an order from `Orders`, holding 1 and 3, its function held
/// at `held`; `Wash` takes the dish from `Dishes`, holding 2; both put into
/// `Done`, each on a thread of its own, started by [`refusing_starter`]
/// for the test numbered `AT`.
fn kitchen<const AT: usize>(
    held: Held,
) -> impl Fn(&Params) -> Result<Net, LoadError> + Send + Sync + 'static {
    move |_: &Params| {
        let held = held.clone();
        let mut b = NetBuilder::new();
        let orders = b.place::<u32>("Orders");
        let dishes = b.place::<u32>("Dishes");
        let done = b.place::<u32>("Done");
        b.seed(orders, [1, 3]);
        b.seed(dishes, [2]);
        b.transition(
            "Cook",
            (TakeArc::new(orders).named("order"),),
            (done.named("done").passing_on("order"),),
            move |n: Lent<u32>| {
                held.hold();
                (n.pass_on(),)
            },
        );
        b.transition(
            "Wash",
            (TakeArc::new(dishes).named("dish"),),
            (done.named("done").passing_on("dish"),),
            |n: Lent<u32>| (n.pass_on(),),
        );
        let mut net = b.build()?;
        net.set_thread_starter(refusing_starter::<AT>);
        Ok(net)
    }
}

/// The `threads` of the loaded net while the system refuses a thread, one
/// of four in use.
fn refused_threads() -> Value {
    json!({"limit": 4, "in_use": [[1, 1]], "refused": true})
}

/// The one `enabled` among `lines`.
fn the_enabled(lines: &[Value]) -> &Value {
    let told: Vec<&Value> = lines
        .iter()
        .filter(|line| line["method"] == "enabled")
        .collect();
    let [enabled] = told[..] else {
        panic!("one enabled in {lines:#?}")
    };
    &enabled["params"]
}

/// `Cook` counts on a thread. The system refuses `Wash` a thread at a step,
/// or at an unnamed fire, which launches nothing and tells nothing else:
/// `enabled` tells `threads` refused, the threads in use as they were, and
/// `Wash` waiting for a thread, and the state says the same. `Cook`'s
/// landing ends the refusal: `threads` is told without `refused`, and `Wash`
/// waits no more (`rules/firing.md` 15).
#[test]
fn a_refusal_a_launching_call_meets_is_told_and_ended_by_the_next_landing() {
    for (at, act) in [(1, "step"), (2, "fire")] {
        let (gate, held) = gate();
        let factory: Box<dyn Fn(&Params) -> Result<Net, LoadError> + Send + Sync> = if at == 1 {
            Box::new(kitchen::<1>(held))
        } else {
            Box::new(kitchen::<2>(held))
        };
        let refusing = |on| {
            if at == 1 {
                refuse::<1>(on)
            } else {
                refuse::<2>(on)
            }
        };
        let mut runner = Runner::over(NetEntry::new("kitchen", factory)).load("kitchen", 4);
        let cooking = runner.send("fire", json!({"transition": "Cook"}));
        assert_eq!(tags(&cooking)[0], "launched", "{act}: {cooking:#?}");
        gate.reached();
        refusing(true);
        let lines = runner.send(act, json!({}));
        refusing(false);
        assert_eq!(tags(&lines), ["enabled", "#3"], "{act}: {lines:#?}");
        let told = the_enabled(&lines);
        assert_eq!(told["threads"], refused_threads(), "{act}");
        assert_eq!(told["transitions"]["Wash"]["waiting_for_thread"], true);
        assert_eq!(runner.answer(&lines)["result"]["firings"], json!([]));
        let state = runner.state();
        assert_eq!(state["threads"], refused_threads(), "{act}");
        assert_eq!(state["transitions"]["Wash"]["waiting_for_thread"], true);

        gate.open();
        let landed = runner.returned();
        assert_eq!(
            tags(&landed)[..2],
            ["landed", "enabled"],
            "{act}: {landed:#?}"
        );
        assert_eq!(
            landed[1]["params"]["threads"],
            json!({"limit": 4, "in_use": []}),
            "{act}: the refusal ended, and refused is left out"
        );
        assert_eq!(
            landed[1]["params"]["transitions"]["Wash"]["waiting_for_thread"],
            false
        );
        assert_eq!(runner.state()["threads"], json!({"limit": 4, "in_use": []}));
    }
}

/// A fire of `Wash` by name that the system refuses a thread while `Cook`
/// counts is refused `waiting_for_thread`, and the refusal it began is told
/// first, by `enabled`. While it holds, another fire of `Wash` is refused
/// with nothing told, since nothing changed. The landing of `Cook`'s second
/// order ends it, and `Wash` then fires.
#[test]
fn a_refusal_met_by_a_fire_by_name_is_told_before_its_waiting_for_thread() {
    let (gate, held) = gate();
    let mut runner = Runner::over(NetEntry::new("kitchen", kitchen::<3>(held))).load("kitchen", 4);
    runner.send("fire", json!({"transition": "Cook"}));
    gate.reached();
    gate.open();
    let landed = runner.returned();
    assert!(
        the_enabled(&landed)["threads"].get("refused").is_none(),
        "{landed:#?}"
    );
    runner.send("fire", json!({"transition": "Cook"}));
    gate.reached();
    refuse::<3>(true);
    let lines = runner.send("fire", json!({"transition": "Wash"}));
    let again = runner.send("fire", json!({"transition": "Wash"}));
    refuse::<3>(false);
    assert_eq!(tags(&lines), ["enabled", "#4"], "{lines:#?}");
    let error = &lines[1]["error"];
    assert_eq!(error["code"], "waiting_for_thread", "{lines:#?}");
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains("the system refused a thread"),
        "{error}"
    );
    let told = the_enabled(&lines);
    assert_eq!(told["threads"], refused_threads());
    assert_eq!(told["transitions"]["Wash"]["waiting_for_thread"], true);
    assert_eq!(tags(&again), ["#5"], "nothing changed: {again:#?}");
    assert_eq!(again[0]["error"]["code"], "waiting_for_thread");

    gate.open();
    let landed = runner.returned();
    assert_eq!(tags(&landed)[..2], ["landed", "enabled"], "{landed:#?}");
    assert_eq!(
        landed[1]["params"]["threads"],
        json!({"limit": 4, "in_use": []})
    );
    let washed = runner.send("fire", json!({"transition": "Wash"}));
    assert_eq!(tags(&washed)[0], "launched", "{washed:#?}");
    let landed = runner.returned();
    assert_eq!(tags(&landed)[0], "landed", "{landed:#?}");
}

/// A thread the system refused while a call counts holds every launch of
/// the loaded tree back until a call's share is given back, though the
/// system would start one meanwhile, and the state says `Slow` waits for a
/// thread all that time.
#[test]
fn a_thread_the_system_refused_is_waited_for_until_a_share_is_given_back() {
    let (gate, held) = gate();
    let mut runner = Runner::over(NetEntry::new("yard", refusing_yard(held))).load("yard", 4);
    runner.send("fire", json!({"transition": "Slow"}));
    gate.reached();
    refuse::<0>(true);
    let refused = runner.send("fire", json!({"transition": "Slow"}));
    refuse::<0>(false);
    assert_eq!(tags(&refused), ["enabled", "#3"], "{refused:#?}");
    assert_eq!(
        refused[1]["error"]["code"], "waiting_for_thread",
        "{refused:#?}"
    );

    assert_eq!(
        runner.state()["transitions"]["Slow"]["waiting_for_thread"],
        true,
        "the refusal stands, with one of four threads in use"
    );
    let again = runner.send("fire", json!({"transition": "Slow"}));
    assert_eq!(
        again[0]["error"]["code"], "waiting_for_thread",
        "{again:#?}"
    );

    gate.open();
    let landed = runner.returned();
    assert_eq!(landed[0]["method"], "landed", "{landed:#?}");
    assert_eq!(
        runner.state()["transitions"]["Slow"]["waiting_for_thread"],
        false,
        "the share Slow gave back lifts the refusal"
    );
    let launched = runner.send("fire", json!({"transition": "Slow"}));
    assert_eq!(launched[0]["method"], "launched", "{launched:#?}");
    gate.reached();
    gate.open();
    runner.returned();
}

/// What `Slow`'s function fails with: words the net first reads once the
/// function is marked returned, before its result reaches the net, as it
/// asks whether the failure passes the function's refused write on. The
/// first reading waits at `held`, which holds the result on its way.
struct HeldWords {
    held: Held,
    read: std::sync::atomic::AtomicBool,
}

impl std::fmt::Debug for HeldWords {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HeldWords")
    }
}

impl std::fmt::Display for HeldWords {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if !self.read.swap(true, std::sync::atomic::Ordering::SeqCst) {
            self.held.hold();
        }
        f.write_str("the kiln cracked")
    }
}

impl std::error::Error for HeldWords {}

/// `Slow` takes the unit from `Field`, reaching its port `Orders In`, puts
/// a note into its `Notes`, which is no port and refuses it, and fails with
/// [`HeldWords`]; `Own` takes from `OwnIn`, empty at first, into `Out`. Both
/// run on threads.
fn filing(held: Held) -> impl Fn(&Params) -> Result<Net, LoadError> + Send + Sync + 'static {
    move |_: &Params| {
        let held = held.clone();
        let mut b = NetBuilder::new();
        let orders = b.place::<String>("Orders In");
        b.place::<String>("Notes");
        b.port(orders);
        let unit = b.build()?;
        let mut b = NetBuilder::new();
        let field = b.place_nested::<Net>("Field");
        let own_in = b.place::<u32>("OwnIn");
        let out = b.place::<u32>("Out");
        b.serializable(own_in);
        b.port(own_in);
        b.seed(field, [unit]);
        b.transition(
            "Slow",
            (TakeArc::new(field).reaching(["Orders In"]).named("unit"),),
            (field.named("back").passing_on("unit"),),
            move |unit: Lent<Net>| -> Result<(petritype::PassOn<Net>,), HeldWords> {
                let carried = unit.net();
                let notes = carried.place_ref::<String>("Notes").expect("Notes");
                carried
                    .put(notes, "Forged".to_owned())
                    .expect_err("Notes is no port");
                Err(HeldWords {
                    held: held.clone(),
                    read: std::sync::atomic::AtomicBool::new(false),
                })
            },
        );
        b.transition(
            "Own",
            (TakeArc::new(own_in).named("from"),),
            (out.named("to").passing_on("from"),),
            |n: Lent<u32>| (n.pass_on(),),
        );
        Ok(b.build()?)
    }
}

/// Whether every `threads` among `lines` is within its thread limit: the
/// calls at each `per_thread` over it, summed, no more than `limit`.
fn within_the_limit(lines: &[Value]) -> bool {
    lines
        .iter()
        .filter_map(|line| line["params"].get("threads"))
        .all(|threads| {
            let limit = threads["limit"].as_f64().unwrap();
            let used: f64 = threads["in_use"]
                .as_array()
                .unwrap()
                .iter()
                .map(|pair| pair[1].as_f64().unwrap() / pair[0].as_f64().unwrap())
                .sum();
            used <= limit
        })
}

/// With one thread, a function marked returned whose result is still on
/// its way to the net keeps the thread: `inject` tells `Own` waiting for a
/// thread, and the `fire` of `Own` that follows is refused so, landing
/// nothing, where it launched `Own` and told two calls in use. Once the
/// result has come, `Slow`'s failure is told, the thread is free, and `Own`
/// launches. No threads in use told are above the thread limit.
#[test]
fn a_result_on_its_way_keeps_its_thread_and_what_the_wire_tells_holds() {
    let (gate, held) = gate();
    let mut runner = Runner::over(NetEntry::new("filing", filing(held))).load("filing", 1);
    let mut told = runner.send("fire", json!({"transition": "Slow"}));
    assert_eq!(told[0]["method"], "launched", "{told:#?}");
    assert_eq!(
        threads_told(&told),
        [json!({"limit": 1, "in_use": [[1, 1]]})],
        "{told:#?}"
    );
    // The function has returned, and its result is held on its way.
    gate.reached();

    let injected = runner.send("inject", json!({"place": "OwnIn", "token": 1}));
    let entry = injected
        .iter()
        .find(|line| line["method"] == "enabled")
        .unwrap_or_else(|| panic!("an enabled: {injected:#?}"));
    assert_eq!(
        entry["params"]["transitions"]["Own"],
        json!({"enabling_degree": 1, "waiting_for_free_token": false, "firable": true,
               "waiting_for_thread": true}),
        "{injected:#?}"
    );
    let refused = runner.send("fire", json!({"transition": "Own"}));
    assert_eq!(tags(&refused), ["#4"], "{refused:#?}");
    assert_eq!(refused[0]["error"]["code"], "waiting_for_thread");
    let state = runner.state();
    assert_eq!(state["threads"], json!({"limit": 1, "in_use": [[1, 1]]}));
    assert_eq!(state["transitions"]["Own"]["waiting_for_thread"], true);

    gate.open();
    let returned = runner.returned();
    assert_eq!(returned[0]["method"], "failed", "{returned:#?}");
    assert_eq!(returned[0]["params"]["transition"], "Slow");
    let entry = returned
        .iter()
        .find(|line| line["method"] == "enabled")
        .unwrap_or_else(|| panic!("an enabled: {returned:#?}"));
    assert_eq!(
        entry["params"]["transitions"]["Own"]["waiting_for_thread"],
        false
    );
    assert_eq!(
        entry["params"]["threads"],
        json!({"limit": 1, "in_use": []})
    );
    let fired = runner.send("fire", json!({"transition": "Own"}));
    assert_eq!(fired[0]["method"], "launched", "{fired:#?}");
    assert_eq!(
        threads_told(&fired),
        [json!({"limit": 1, "in_use": [[1, 1]]})],
        "{fired:#?}"
    );
    let landed = runner.returned();
    assert_eq!(landed[0]["method"], "landed", "{landed:#?}");
    for lines in [injected, refused, returned, fired, landed] {
        told.extend(lines);
    }
    assert!(within_the_limit(&told), "{told:#?}");
}

// ----- reset and load ------------------------------------------------------------------

/// What a `reset` or a `load` with a firing in flight writes, and what the
/// net that replaces the old one does until that firing's function returns.
fn a_firing_in_flight_is_cancelled_by(method: &str, params: Value) {
    let (gate, held) = gate();
    let mut runner = Runner::loaded(held, 4);
    let waiting = runner.send("fire", json!({"transition": "Slow", "wait": true}));
    assert_eq!(tags(&waiting), ["launched", "enabled"]);
    gate.reached();

    // The abandoned function keeps its thread until its return is told:
    // nothing told is changed by the cancel but the firing's end.
    let replaced = runner.send(method, params);
    let expected: &[&str] = if method == "load" {
        &["load_progress", "failed", "#2", "reloaded", "#3"]
    } else {
        &["failed", "#2", "reloaded", "#3"]
    };
    assert_eq!(tags(&replaced), expected, "{replaced:#?}");
    let failed = replaced
        .iter()
        .find(|line| line["method"] == "failed")
        .unwrap();
    assert_eq!(failed["params"]["kind"], "cancelled");
    assert_eq!(failed["params"]["firing"], 1);
    assert_eq!(
        failed["params"]["put_back"],
        json!([{"arc": "inbox", "place": "Inbox", "id": "0"}])
    );
    let ended = &answer_to(&replaced, 2)["result"];
    assert_eq!(
        ended["firings"][0]["status"], "failed",
        "the waiting fire is answered"
    );
    assert_eq!(ended["firings"][0]["kind"], "cancelled");

    // The new net lists the function as abandoned, of generation 1, and
    // launches nothing while it runs.
    let state = runner.state();
    assert_eq!(state["generation"], 2);
    assert_eq!(
        state["threads"],
        json!({"limit": 4, "in_use": [[1, 1]]}),
        "its call counts in the new net until its return is told"
    );
    let mut abandoned = state["abandoned"].clone();
    let entry = &mut abandoned[0];
    assert!(
        entry["launched_at"].is_string(),
        "since its launch: {entry}"
    );
    entry["launched_at"] = json!("<time>");
    assert_eq!(
        abandoned,
        json!([{"firing": 1, "transition": "Slow", "generation": 1, "kind": "cancelled",
                "launched_at": "<time>"}]),
        "why it was abandoned, and since when"
    );
    let refused = runner.send("fire", json!({"transition": "Quick"}));
    assert_eq!(refused[0]["error"]["code"], "function_still_running");
    let refused = runner.send("step", json!({}));
    assert_eq!(refused[0]["error"]["code"], "function_still_running");

    // Its return is told with its generation, and the net launches again.
    gate.open();
    let returned = runner.returned();
    assert_eq!(returned[0]["method"], "function_returned", "{returned:#?}");
    assert_eq!(
        returned[0]["params"],
        json!({"firing": 1, "transition": "Slow", "generation": 1,
               "marking_version": returned[0]["params"]["marking_version"], "running": false})
    );
    assert_eq!(
        threads_told(&returned),
        [json!({"limit": 4, "in_use": []})],
        "{returned:#?}"
    );
    assert_eq!(runner.state()["abandoned"], json!([]));
    let fired = runner.send("fire", json!({"transition": "Quick", "wait": true}));
    assert_eq!(
        runner.answer(&fired)["result"]["firings"][0]["status"],
        "landed"
    );
}

#[test]
fn a_reset_cancels_a_firing_in_flight_and_the_new_net_waits_for_its_function() {
    a_firing_in_flight_is_cancelled_by("reset", json!({}));
}

#[test]
fn a_load_cancels_a_firing_in_flight_and_the_new_net_waits_for_its_function() {
    a_firing_in_flight_is_cancelled_by("load", json!({"net": "yard", "threads": 4}));
}

#[test]
fn a_reset_keeps_the_threads_load_stated() {
    let (_gate, held) = gate();
    let mut runner = Runner::loaded(held, 3);
    assert_eq!(runner.state()["threads"], json!({"limit": 3, "in_use": []}));
    runner.send("reset", json!({}));
    assert_eq!(runner.state()["threads"], json!({"limit": 3, "in_use": []}));
}

/// A state and the loaded net's `enabled` carry the thread limit and the
/// threads in use as `threads`, `{limit, in_use}`, and nothing named
/// `capacity`; the reader reads them there, and refuses a state without
/// `threads`, the old `capacity` in its place included.
#[test]
fn a_state_and_an_enabled_carry_threads_with_its_limit_and_no_capacity() {
    let (gate, held) = gate();
    let mut runner = Runner::loaded(held, 3);

    let fired = runner.send("fire", json!({"transition": "Slow"}));
    let enabled = fired
        .iter()
        .find(|line| line["method"] == "enabled")
        .expect("an enabled");
    assert_eq!(
        enabled["params"]["threads"],
        json!({"limit": 3, "in_use": [[1, 1]]})
    );
    assert!(enabled["params"].get("capacity").is_none(), "{enabled}");
    let read: Notification = serde_json::from_value(enabled.clone()).expect("an enabled");
    let Notification::Enabled { threads, .. } = read else {
        panic!("an enabled: {read:?}")
    };
    assert_eq!(
        threads,
        Some(ThreadLimit {
            limit: 3,
            in_use: vec![(1, 1)],
            refused: false,
        })
    );
    gate.reached();

    let state = runner.state();
    assert_eq!(state["threads"], json!({"limit": 3, "in_use": [[1, 1]]}));
    assert!(state.get("capacity").is_none(), "{state:#}");
    let read: State = serde_json::from_value(state.clone()).expect("a state");
    assert_eq!((read.threads.limit, read.threads.in_use), (3, vec![(1, 1)]));
    let mut lacking = state.clone();
    let threads = lacking
        .as_object_mut()
        .unwrap()
        .remove("threads")
        .expect("threads");
    for state in [lacking.clone(), {
        let mut old = lacking;
        old["capacity"] = json!({"threads": threads["limit"], "in_use": threads["in_use"]});
        old
    }] {
        let refusal = serde_json::from_value::<State>(state)
            .unwrap_err()
            .to_string();
        assert!(refusal.contains("missing field `threads`"), "{refusal}");
    }

    gate.open();
    let landed = runner.returned();
    assert_eq!(threads_told(&landed), [json!({"limit": 3, "in_use": []})]);
}

// ----- threads at load -------------------------------------------------------------

#[test]
fn threads_at_load_is_a_whole_number_of_one_or_more_and_null_is_the_default() {
    let (_gate, held) = gate();
    let mut runner = Runner::new(held);
    for threads in [
        json!(0),
        json!(-1),
        json!(1.5),
        json!("4"),
        json!(true),
        json!([4]),
    ] {
        let lines = runner.send("load", json!({"net": "yard", "threads": threads}));
        assert_eq!(tags(&lines), [format!("#{}", runner.next)], "{threads}");
        assert_eq!(lines[0]["error"]["code"], "invalid_params", "{threads}");
    }
    let lines = runner.send("load", json!({"net": "yard", "threads": null}));
    assert_eq!(runner.answer(&lines)["result"]["status"], "loaded");
    assert_eq!(
        runner.state()["threads"],
        json!({"limit": 16, "in_use": []})
    );
}

/// A `load` that states no `threads` gives 16 on every machine: the
/// thread limit a net of the library has until a call states another.
#[test]
fn a_load_that_states_no_threads_gives_sixteen() {
    let (_gate, held) = gate();
    let mut runner = Runner::new(held);
    let lines = runner.send("load", json!({"net": "yard"}));
    assert_eq!(runner.answer(&lines)["result"]["status"], "loaded");
    assert_eq!(
        runner.state()["threads"],
        json!({"limit": 16, "in_use": []})
    );
    let fresh = NetBuilder::new().build().expect("an empty net");
    assert_eq!(fresh.threads().get(), 16, "the library's default");
}

// ----- a press ---------------------------------------------------------------------

#[test]
fn a_press_that_fires_is_answered_at_launch_and_refused_as_a_fire_is() {
    let (gate, held) = gate();
    let mut runner = Runner::loaded(held, 4);
    let pressed = runner.send("press", json!({"control": "slow"}));
    assert_eq!(tags(&pressed), ["launched", "enabled", "#2"]);
    assert_eq!(
        runner.answer(&pressed)["result"],
        json!({"status": "pressed", "firings": [{"firing": 1, "transition": "Slow"}],
               "marking_version": 1}),
        "the press's function runs on, beyond the request"
    );
    gate.reached();
    let refused = runner.send("press", json!({"control": "off"}));
    assert_eq!(refused[0]["error"]["code"], "not_enabled");
    assert_eq!(
        refused[0]["error"]["message"],
        "a press of \"off\" is refused: transition \"Off\" is not enabled: switched off"
    );
    gate.open();
    assert_eq!(tags(&runner.returned()), ["landed", "enabled"]);
}

// ----- a failure anywhere in a running net's tree --------------------------------

/// A belfry: `Swing` takes the one bell of `Bell` and puts it back, its
/// transition function held at `held`: a run's first turn, in flight while
/// a test sends its requests. `Crack` takes a shard of `Shards` and fails,
/// inline, and the control `crack` fires it; `Shatter` takes a pane of
/// `Glass` and fails on a thread; `Fill` takes an order of `Orders`, waits
/// for its launch and fails, inline. `Shatter` and `Fill` are switched off,
/// for a run never to take them. The subnet place `Loft` holds a net whose
/// subnet place `Nest` holds a net whose `Hoot` takes a mouse of `Mice`, a
/// port, empty, and fails, inline: once a mouse is put there, the net's
/// choice goes to it first. The belfry and `Loft` are exposed, for a host
/// to reach `Mice`.
fn belfry(held: Held) -> impl Fn(&Params) -> Result<Net, LoadError> + Send + Sync + 'static {
    move |_: &Params| {
        let held = held.clone();
        let nest = {
            let mut b = NetBuilder::new();
            let mice = b.place::<u32>("Mice");
            b.port(mice);
            b.serializable(mice);
            b.transition(
                "Hoot",
                (TakeArc::new(mice).named("mouse"),),
                (),
                |_: Lent<u32>| -> Result<(), Cracked> { Err(Cracked) },
            )
            .inline();
            b.build()?
        };
        let loft = {
            let mut b = NetBuilder::new();
            b.subnet_place("Nest", nest);
            b.exposed();
            b.build()?
        };
        let mut b = NetBuilder::new();
        let bell = b.place::<u32>("Bell");
        let shards = b.place::<u32>("Shards");
        let glass = b.place::<u32>("Glass");
        let orders = b.place::<u32>("Orders");
        b.seed(bell, [1]);
        b.seed(shards, [1, 2]);
        b.seed(glass, [1]);
        b.seed(orders, [1]);
        b.transition(
            "Swing",
            (TakeArc::new(bell).named("bell"),),
            (bell.named("back").passing_on("bell"),),
            move |n: Lent<u32>| {
                held.hold();
                (n.pass_on(),)
            },
        );
        let crack = b
            .transition(
                "Crack",
                (TakeArc::new(shards).named("shard"),),
                (),
                |_: Lent<u32>| -> Result<(), Cracked> { Err(Cracked) },
            )
            .inline()
            .id();
        let shatter = b
            .transition(
                "Shatter",
                (TakeArc::new(glass).named("pane"),),
                (),
                |_: Lent<u32>| -> Result<(), Cracked> { Err(Cracked) },
            )
            .id();
        let fill = b
            .transition(
                "Fill",
                (TakeArc::new(orders).named("order"),),
                (),
                |_: Lent<u32>| -> Result<(), Cracked> { Err(Cracked) },
            )
            .waits_for_launch()
            .inline()
            .id();
        b.subnet_place("Loft", loft);
        b.exposed();
        b.control(Control::fire("crack", "Crack", crack));
        let mut net = b.build()?;
        net.switch_off(shatter).expect("Shatter is the net's");
        net.switch_off(fill).expect("Fill is the net's");
        Ok(net)
    }
}

/// A transition function's failure.
#[derive(Debug)]
struct Cracked;

impl std::fmt::Display for Cracked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("cracked")
    }
}

impl std::error::Error for Cracked {}

/// The belfry loaded, started, and its run's first turn, `Swing`, held in
/// flight.
fn belfry_running() -> (Runner, Gate) {
    let (gate, held) = gate();
    let mut runner = Runner::over(NetEntry::new("belfry", belfry(held))).load("belfry", 4);
    let started = runner.send("start", json!({}));
    assert_eq!(
        tags(&started),
        ["#2", "launched", "enabled"],
        "{started:#?}"
    );
    assert_eq!(started[1]["params"]["transition"], "Swing");
    gate.reached();
    (runner, gate)
}

/// Each line among `lines`, a `nested` one as the event it carries.
fn unwrapped(lines: &[Value]) -> Vec<Value> {
    lines
        .iter()
        .map(|line| match line["method"] == "nested" {
            true => line["params"]["event"].clone(),
            false => line.clone(),
        })
        .collect()
}

/// The `execution_stopped` among `lines` says the run stopped on a
/// transition's failure, in the words of the first `failed` before it, at
/// any depth.
fn stopped_on_the_failure(lines: &[Value]) {
    let lines = unwrapped(lines);
    let failed = lines
        .iter()
        .position(|line| line["method"] == "failed")
        .unwrap_or_else(|| panic!("a failed: {lines:#?}"));
    let stopped = lines
        .iter()
        .position(|line| line["method"] == "execution_stopped")
        .unwrap_or_else(|| panic!("the run stopped: {lines:#?}"));
    assert!(failed < stopped, "{lines:#?}");
    let params = &lines[stopped]["params"];
    assert_eq!(
        (
            &params["reason"],
            &params["error_type"],
            &params["message"],
            &params["running"]
        ),
        (
            &json!("transition_failed"),
            &json!("error"),
            &lines[failed]["params"]["error"],
            &json!(false)
        ),
        "{lines:#?}"
    );
}

/// What the run's own firing does once let go: it lands, and the run,
/// stopped, takes no next turn.
fn lands_and_takes_no_turn(runner: &mut Runner, gate: &Gate) {
    gate.open();
    assert_eq!(tags(&runner.returned()), ["landed", "enabled"]);
    assert_eq!(runner.state()["running"], false);
}

/// A running net stops as for its own firing's failure when a firing a
/// host's request launched fails while it runs (PROTOCOL.md §6.3): a named
/// `fire`, a press, a `step`, and an unnamed `fire` whose choice falls to a
/// net two levels inside, each inline and failing within the request. The
/// answer is the request's as ever, written before `execution_stopped`;
/// the run's own firing in flight lands, and the run takes no next turn.
#[test]
fn a_host_s_firing_that_fails_while_a_net_runs_stops_it() {
    let nest = json!([{"place": "Loft"}, {"place": "Nest"}]);
    let mouse = json!({"place": "Mice", "token": 1, "path": nest});
    for (before, method, params) in [
        (None, "fire", json!({"transition": "Crack"})),
        (None, "press", json!({"control": "crack"})),
        (None, "step", json!({})),
        (Some(mouse), "fire", json!({})),
    ] {
        let (mut runner, gate) = belfry_running();
        if let Some(before) = before {
            let put = runner.send("inject", before);
            assert!(runner.answer(&put).get("error").is_none(), "{put:#?}");
            runner.send("switch_off", json!({"transition": "Crack"}));
        }
        let lines = runner.send(method, params.clone());
        let tags = tags(&lines);
        let answer = format!("#{}", runner.next);
        let at = |tag: &str| tags.iter().position(|each| each == tag);
        assert!(
            at(&answer).is_some() && at(&answer) < at("execution_stopped"),
            "{method} {params}: answered, then stopped: {lines:#?}"
        );
        stopped_on_the_failure(&lines);
        lands_and_takes_no_turn(&mut runner, &gate);
    }
}

/// A host's firing on a thread that fails while the net runs stops it once
/// it lands, and a reservation a host launches that fails does too.
#[test]
fn a_host_s_firing_on_a_thread_or_launched_from_a_reservation_that_fails_stops_a_running_net() {
    let (mut runner, gate) = belfry_running();
    runner.send("switch_on", json!({"transition": "Shatter"}));
    let fired = runner.send("fire", json!({"transition": "Shatter"}));
    assert_eq!(
        tags(&fired),
        ["launched", "enabled", "#4"],
        "answered at launch"
    );
    let landed = runner.returned();
    assert_eq!(
        tags(&landed),
        ["failed", "enabled", "execution_stopped"],
        "{landed:#?}"
    );
    stopped_on_the_failure(&landed);
    lands_and_takes_no_turn(&mut runner, &gate);

    let (mut runner, gate) = belfry_running();
    runner.send("switch_on", json!({"transition": "Fill"}));
    let reserved = runner.send("fire", json!({"transition": "Fill"}));
    assert_eq!(
        tags(&reserved),
        ["reserved", "enabled", "#4"],
        "{reserved:#?}"
    );
    assert_eq!(
        runner.state()["running"],
        true,
        "a reservation fails nothing"
    );
    let launched = runner.send("launch", json!({"transition": "Fill"}));
    let tags = tags(&launched);
    assert_eq!(
        tags.last().map(String::as_str),
        Some("execution_stopped"),
        "{launched:#?}"
    );
    stopped_on_the_failure(&launched);
    lands_and_takes_no_turn(&mut runner, &gate);
}

/// The answer to a request whose firing failed while the net runs, and
/// the stop that failure gives, as each of `lines` says: the answer to
/// request `id` comes just before the `execution_stopped`, the last line,
/// and says the net still runs (PROTOCOL.md §6.3).
fn answered_then_stopped(lines: &[Value], id: u64) -> (Value, Value) {
    let tags = tags(lines);
    assert_eq!(
        tags[tags.len().saturating_sub(2)..],
        [format!("#{id}"), "execution_stopped".to_owned()],
        "{lines:#?}"
    );
    let answer = answer_to(lines, id)["result"].clone();
    assert_eq!(answer["running"], true, "{lines:#?}");
    (answer, lines[lines.len() - 1]["params"].clone())
}

/// Each firing an answer names, with its status.
fn statuses(answer: &Value) -> Vec<(String, String)> {
    answer["firings"]
        .as_array()
        .expect("an answer that names its firings")
        .iter()
        .map(|firing| {
            (
                firing["transition"].as_str().unwrap().to_owned(),
                firing["status"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

/// A request answered at launch whose firing failed while the net runs, a
/// `fire` that waits for its end and a `launch` of a reservation, each
/// inline: its answer, then `execution_stopped`.
#[test]
fn the_answer_to_a_request_answered_at_launch_comes_before_execution_stopped() {
    let (mut runner, gate) = belfry_running();
    let fired = runner.send("fire", json!({"transition": "Crack", "wait": true}));
    assert_eq!(
        tags(&fired),
        ["launched", "failed", "#3", "execution_stopped"],
        "{fired:#?}"
    );
    let (answer, _) = answered_then_stopped(&fired, 3);
    assert_eq!(statuses(&answer), [("Crack".into(), "failed".into())]);
    stopped_on_the_failure(&fired);
    lands_and_takes_no_turn(&mut runner, &gate);

    let (mut runner, gate) = belfry_running();
    runner.send("switch_on", json!({"transition": "Fill"}));
    runner.send("fire", json!({"transition": "Fill"}));
    let launched = runner.send("launch", json!({"transition": "Fill"}));
    let (answer, _) = answered_then_stopped(&launched, 5);
    assert_eq!(statuses(&answer), [("Fill".into(), "failed".into())]);
    stopped_on_the_failure(&launched);
    lands_and_takes_no_turn(&mut runner, &gate);
}

/// A forge's failure, in its own words.
#[derive(Debug)]
struct Broke(&'static str);

impl std::fmt::Display for Broke {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Broke {}

/// A forge, as in the Python runner's tests: `Toll` takes the one bell of
/// `Bells` into `Tolled`, its transition function held at `held`, failing
/// once let go when `toll_fails`: a run's first turn, in flight while a
/// test sends its requests, so that the run launches nothing else and
/// `Strike` is the host's to fire. `Strike` takes iron of `Iron` into
/// `Struck` on a thread, failing on a 0 at once, and passing anything else
/// on once let go at `held`. The forge is exposed, for a host to put iron
/// in.
fn forge(
    held: Held,
    toll_fails: bool,
) -> impl Fn(&Params) -> Result<Net, LoadError> + Send + Sync + 'static {
    move |_: &Params| {
        let (toll, strike) = (held.clone(), held.clone());
        let mut b = NetBuilder::new();
        let bells = b.place::<u32>("Bells");
        let tolled = b.place::<u32>("Tolled");
        let iron = b.place::<u32>("Iron");
        let struck = b.place::<u32>("Struck");
        b.serializable(iron);
        b.seed(bells, [1]);
        b.exposed();
        b.transition(
            "Toll",
            (TakeArc::new(bells).named("x"),),
            (tolled.named("y").passing_on("x"),),
            move |x: Lent<u32>| {
                toll.hold();
                match toll_fails {
                    true => Err(Broke("the bell cracked")),
                    false => Ok((x.pass_on(),)),
                }
            },
        );
        b.transition(
            "Strike",
            (TakeArc::new(iron).named("x"),),
            (struck.named("y").passing_on("x"),),
            move |x: Lent<u32>| {
                if *x == 0 {
                    return Err(Broke("the anvil split"));
                }
                strike.hold();
                Ok((x.pass_on(),))
            },
        );
        Ok(b.build()?)
    }
}

/// The forge loaded and started, `Toll` held in flight, `iron` put in
/// `Iron`, and `Strike` fired by the host with `wait`, request 4, its
/// answer waiting for its end.
fn a_running_forge(toll_fails: bool, iron: u32) -> (Runner, Gate) {
    let (gate, held) = gate();
    let mut runner = Runner::over(NetEntry::new("forge", forge(held, toll_fails))).load("forge", 4);
    let started = runner.send("start", json!({}));
    assert_eq!(tags(&started)[..2], ["#2", "launched"], "{started:#?}");
    gate.reached();
    let put = runner.send("inject", json!({"place": "Iron", "token": iron}));
    assert!(runner.answer(&put).get("error").is_none(), "{put:#?}");
    assert!(!tags(&put).contains(&"launched".to_owned()), "{put:#?}");
    let fired = runner.send("fire", json!({"transition": "Strike", "wait": true}));
    assert_eq!(
        tags(&fired),
        ["launched", "enabled"],
        "launched, its answer waiting for its end"
    );
    (runner, gate)
}

/// A host's `fire` that waits for its end, whose firing fails on a thread
/// while the net runs: its answer, then `execution_stopped`.
#[test]
fn the_answer_to_a_host_s_waited_fire_that_fails_while_running_comes_before_execution_stopped() {
    let (mut runner, gate) = a_running_forge(false, 0);
    let lines = runner.returned();
    assert_eq!(
        tags(&lines),
        ["failed", "enabled", "#4", "execution_stopped"],
        "{lines:#?}"
    );
    let (answer, stopped) = answered_then_stopped(&lines, 4);
    assert_eq!(statuses(&answer), [("Strike".into(), "failed".into())]);
    assert_eq!(stopped["message"], "the anvil split");
    stopped_on_the_failure(&lines);
    lands_and_takes_no_turn(&mut runner, &gate);
}

/// The run's own firing fails in the same landing as a host's waited one
/// lands: the host's answer, then the `execution_stopped` the run's failure
/// gives.
#[test]
fn the_answer_to_a_waited_fire_landing_with_the_run_s_failure_comes_before_execution_stopped() {
    let (mut runner, gate) = a_running_forge(true, 7);
    gate.reached();
    gate.open();
    gate.open();
    let lines = runner.returned_together(2);
    let tags = tags(&lines);
    let at = |tag: &str| tags.iter().position(|each| each == tag);
    assert!(
        at("failed").is_some_and(|failed| failed < tags.len() - 2)
            && at("landed").is_some_and(|landed| landed < tags.len() - 2),
        "both land in one landing, before the answer: {lines:#?}"
    );
    let (answer, stopped) = answered_then_stopped(&lines, 4);
    assert_eq!(statuses(&answer), [("Strike".into(), "landed".into())]);
    assert_eq!(stopped["message"], "the bell cracked");
    stopped_on_the_failure(&lines);
    assert_eq!(runner.state()["running"], false);
}

/// A cancel stops no run: a host's `cancel` of a reservation while the net
/// runs fails it as cancelled, and the net goes on running.
#[test]
fn a_cancel_while_a_net_runs_stops_nothing() {
    let (mut runner, gate) = belfry_running();
    runner.send("switch_on", json!({"transition": "Fill"}));
    runner.send("fire", json!({"transition": "Fill"}));
    let cancelled = runner.send("cancel", json!({"transition": "Fill"}));
    assert!(
        cancelled
            .iter()
            .any(|line| line["method"] == "failed" && line["params"]["kind"] == "cancelled"),
        "{cancelled:#?}"
    );
    assert!(
        !tags(&cancelled).contains(&"execution_stopped".to_owned()),
        "{cancelled:#?}"
    );
    assert_eq!(runner.state()["running"], true);
    gate.open();
    let next = runner.returned();
    assert_eq!(&tags(&next)[..2], ["landed", "enabled"]);
    assert_eq!(
        next[2]["method"], "launched",
        "the run takes its next turn: {next:#?}"
    );
    gate.reached();
    runner.send("stop", json!({}));
    gate.open();
    runner.returned();
}

/// A failure told before `start` stops no run: a host's `fire` that fails
/// before the net runs, and then a run that takes its turns.
#[test]
fn a_failure_before_a_net_runs_stops_no_run() {
    let (gate, held) = gate();
    let mut runner = Runner::over(NetEntry::new("belfry", belfry(held))).load("belfry", 4);
    let fired = runner.send("fire", json!({"transition": "Crack"}));
    assert!(
        fired.iter().any(|line| line["method"] == "failed"),
        "{fired:#?}"
    );
    let started = runner.send("start", json!({}));
    assert_eq!(
        tags(&started),
        ["#3", "launched", "enabled"],
        "{started:#?}"
    );
    gate.reached();
    assert_eq!(runner.state()["running"], true);
    runner.send("stop", json!({}));
    gate.open();
    runner.returned();
}
