//! A started net that holds no nets takes a turn more where something
//! came due as its turn looked (`rules/firing.md` 4, `rules/time.md` 21),
//! as the library's run goes on and as the Python runner does: a timed
//! transition, or a try, that comes due while the turn's choice asks its
//! questions, after the choice read the clock, fires in the turn after,
//! and the run then stops `no_enabled_transitions`, as it did before. It
//! reads so only on a clock that moves, where one of its transitions
//! declares a timing or more than one try, and never twice in a row.
//!
//! Each net is loaded on a simulated clock that moves at rate 1 on real
//! time the test moves by hand. `Peek`, beside, reads external state, so
//! its guard is asked in every turn's piece of work; it says no, and, once
//! the test arms it, moves real time on by the wait at its first call:
//! after the choice read the clock, and before the turn ends.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petritype::{Clock, ExternalState, Guard, Lent, ManualTime, Net, NetBuilder, TakeArc, Timing};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

#[path = "common/gate.rs"]
#[allow(dead_code)]
mod gate;

use gate::{Wakes, settle};

/// The start of the simulated clock.
const START: &str = "2030-01-01T00:00:00.000Z";

/// How long `Bake` waits once enabled, and `Charge` and `Work` between
/// their tries.
const WAIT: Duration = Duration::from_secs(10);

fn start() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_893_456_000)
}

/// The charge was refused.
#[derive(Debug)]
struct Refused;

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("refused")
    }
}

impl std::error::Error for Refused {}

/// `Crumbs [1] -Peek->`, inline, reading external state: its guard says
/// no, and moves real time on by `WAIT` at its first call once `armed`.
fn peek(b: &mut NetBuilder, hand: &ManualTime, armed: &Arc<AtomicBool>) {
    let crumbs = b.place::<u32>("Crumbs");
    b.seed(crumbs, [1]);
    let (hand, armed) = (hand.clone(), Arc::clone(armed));
    b.transition(
        "Peek",
        (TakeArc::new(crumbs).named("crumb"),),
        (),
        |_: Lent<u32>| (),
    )
    .inline()
    .reads_external_state(ExternalState::new().what("the oven"))
    .guard(Guard::function("looked", ("crumb",), move |_: &u32| {
        if armed.swap(false, Ordering::SeqCst) {
            hand.move_on(WAIT);
        }
        false
    }));
}

/// `Dough [1] -Bake-> Bread`, `Bake` inline and timed `after WAIT`, beside
/// `Peek`.
fn baking(hand: &ManualTime, armed: &Arc<AtomicBool>) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let dough = b.place::<u32>("Dough");
    let bread = b.place::<u32>("Bread");
    b.seed(dough, [1]);
    b.transition(
        "Bake",
        (TakeArc::new(dough).named("dough"),),
        (bread.named("bread").passing_on("dough"),),
        |dough: Lent<u32>| (dough.pass_on(),),
    )
    .inline()
    .timing(Timing::after(WAIT));
    peek(&mut b, hand, armed);
    Ok(b.build()?)
}

/// `Bills [7] -Charge-> Paid`, `Charge` inline, its first try refused and
/// its second, `WAIT` later, paid, beside `Peek`.
fn charging(hand: &ManualTime, armed: &Arc<AtomicBool>) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let bills = b.place::<u32>("Bills");
    let paid = b.place::<u32>("Paid");
    b.seed(bills, [7]);
    let tried = Arc::new(Mutex::new(false));
    b.transition(
        "Charge",
        (TakeArc::new(bills).named("bill"),),
        (paid.named("paid").passing_on("bill"),),
        move |bill: Lent<u32>| -> Result<_, Refused> {
            let first = !std::mem::replace(
                &mut *tried.lock().unwrap_or_else(PoisonError::into_inner),
                true,
            );
            if first {
                return Err(Refused);
            }
            Ok((bill.pass_on(),))
        },
    )
    .inline()
    .tries(2)
    .wait_between_tries(Timing::after(WAIT));
    peek(&mut b, hand, armed);
    Ok(b.build()?)
}

/// Whether the system refuses the threads [`refused`]'s net asks for. Only
/// [`a_turn_more_reads_where_the_clock_moves_and_never_twice_in_a_row`]
/// loads that net.
static REFUSING: AtomicBool = AtomicBool::new(false);

/// Starts a thread for a transition function, unless [`REFUSING`] says the
/// system refuses one.
fn refusing_starter(work: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    if REFUSING.load(Ordering::SeqCst) {
        return Err(std::io::Error::other("no threads here"));
    }
    std::thread::spawn(work);
    Ok(())
}

/// `Jobs [1] -Work-> Worked`, `Work` on a thread that
/// [`refusing_starter`] starts, failing each try and trying again `WAIT`
/// later. A try due that the system refuses a thread, with nothing in
/// flight, is not launched and stays due, and whether a turn more would
/// launch something does not ask the system for a thread: a reading the
/// turn does not bear out.
fn refused(hand: &ManualTime) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let jobs = b.place::<u32>("Jobs");
    let worked = b.place::<u32>("Worked");
    b.seed(jobs, [1]);
    b.transition(
        "Work",
        (TakeArc::new(jobs).named("job"),),
        (worked.named("worked"),),
        |_: Lent<u32>| -> Result<(u32,), Refused> { Err(Refused) },
    )
    .tries(2)
    .wait_between_tries(Timing::after(WAIT));
    let mut net = b.build()?;
    net.set_thread_starter(refusing_starter);
    Ok(net)
}

struct H {
    owner: Owner,
    wakes: Wakes,
    hand: ManualTime,
    armed: Arc<AtomicBool>,
    next: u64,
}

impl H {
    /// The net `make` builds on `hand`, `armed` arming `Peek`, loaded on a
    /// simulated clock that moves at rate 1 on `hand`, or stands still.
    fn load(make: fn(&ManualTime, &Arc<AtomicBool>) -> Result<Net, LoadError>, moving: bool) -> H {
        let hand = ManualTime::new(start());
        let armed = Arc::new(AtomicBool::new(false));
        let (source, arming) = (hand.clone(), Arc::clone(&armed));
        let entry = NetEntry::new("net", move |_: &Params| make(&source, &arming));
        let mut owner = Owner::new(vec![entry], Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            hand,
            armed,
            next: 0,
        };
        let mut clock = json!({"kind": "simulated", "start": START});
        if moving {
            clock["rate"] = json!(1);
        }
        let lines = h.send("load", json!({"net": "net", "threads": 2, "clock": clock}));
        assert_eq!(lines.last().unwrap()["result"]["status"], "loaded");
        h
    }

    fn send(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        let input = Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        });
        lines(settle(&mut self.owner, &self.wakes, input, false))
    }

    fn result(&mut self, method: &str, params: Value) -> Value {
        let lines = self.send(method, params);
        let last = lines.last().expect("an answer");
        assert!(last.get("result").is_some(), "{method}: {lines:#?}");
        last["result"].clone()
    }

    /// The labels of the tokens of `place`.
    fn values(&mut self, place: &str) -> Vec<Value> {
        let state = self.result("get_state", json!({}));
        state["marking"]["places"][place]["tokens"]
            .as_array()
            .expect("a place")
            .iter()
            .map(|token| token["label"].clone())
            .collect()
    }

    /// `start`, then each tick the run asks for, each a turn, until it
    /// asks for none: what was told, and how many ticks it asked for. Fails
    /// past five, where the run spins.
    fn start_counting(&mut self, case: &str) -> (Vec<Value>, usize) {
        self.next += 1;
        let start = Input::Request(Request {
            id: self.next.to_string(),
            method: "start".into(),
            params: json!({}),
        });
        let mut told = lines(self.owner.handle(start));
        let mut ticks = 0;
        while self.owner.wants_tick() {
            ticks += 1;
            assert!(ticks <= 5, "{case}: the run spins: {told:#?}");
            told.extend(lines(self.owner.handle(Input::Tick)));
        }
        (told, ticks)
    }
}

fn lines(outgoing: Vec<Outgoing>) -> Vec<Value> {
    outgoing
        .into_iter()
        .filter_map(|outgoing| match outgoing {
            Outgoing::Line(line) => Some(serde_json::from_str(&line).unwrap()),
            Outgoing::Exit => None,
        })
        .collect()
}

/// The params of the one `execution_stopped` of `lines`.
fn stopped(lines: &[Value]) -> Value {
    let found: Vec<&Value> = lines
        .iter()
        .filter(|line| line["method"] == "execution_stopped")
        .map(|line| &line["params"])
        .collect();
    assert_eq!(found.len(), 1, "{lines:#?}");
    found[0].clone()
}

/// `Bake` comes due as the run's first turn asks `Peek`'s guard, after
/// the choice read the clock: the turn fires nothing, and the run takes a
/// turn more, which fires `Bake`, then stops as it did, nothing waited
/// for.
#[test]
fn a_timed_transition_that_comes_due_as_the_turn_looks_fires_in_a_turn_more() {
    let mut h = H::load(baking, true);
    h.armed.store(true, Ordering::SeqCst);
    let (told, _) = h.start_counting("baking");
    assert_eq!(
        h.values("Bread"),
        [json!("1")],
        "Bake fired in a turn more: {told:#?}"
    );
    assert!(h.values("Dough").is_empty());
    let found = stopped(&told);
    assert_eq!(
        (&found["reason"], found.get("waiting")),
        (&json!("no_enabled_transitions"), None),
        "{found}"
    );
    assert!(!h.armed.load(Ordering::SeqCst), "Peek moved the clock");
}

/// `Charge`'s next try comes due as the run's first turn asks `Peek`'s
/// guard, after the turn launched the tries due and its choice read the
/// clock: the turn launches nothing, and the run takes a turn more, which
/// launches the try, paid.
#[test]
fn a_try_that_comes_due_as_the_turn_looks_launches_in_a_turn_more() {
    let mut h = H::load(charging, true);
    let tried = h.result("fire", json!({"transition": "Charge"}));
    assert_eq!(
        tried["firings"][0]["transition"], "Charge",
        "the first try: {tried}"
    );
    let state = h.result("get_state", json!({}));
    assert_eq!(
        state["transitions"]["Charge"]["between_tries"]
            .as_array()
            .map(Vec::len),
        Some(1),
        "{state}"
    );
    h.armed.store(true, Ordering::SeqCst);
    let (told, _) = h.start_counting("charging");
    assert_eq!(
        h.values("Paid"),
        [json!("7")],
        "the try launched in a turn more: {told:#?}"
    );
    let found = stopped(&told);
    assert_eq!(
        (&found["reason"], found.get("waiting")),
        (&json!("no_enabled_transitions"), None),
        "{found}"
    );
}

/// `Work`'s next try comes due with the system refusing its thread and
/// nothing in flight. On a clock that moves the run's first turn launches
/// nothing and reads that a turn more would launch the try, so it takes
/// one; that turn launches nothing either, and the run stops rather than
/// reading again: one turn more, never two in a row. On a clock that
/// stands still nothing comes due as a turn looks, so the run reads
/// nothing and stops at once. Either way it stops as it would have.
#[test]
fn a_turn_more_reads_where_the_clock_moves_and_never_twice_in_a_row() {
    for (moving, more) in [(true, 1), (false, 0)] {
        let case = format!("the clock moving: {moving}");
        REFUSING.store(false, Ordering::SeqCst);
        let mut h = H::load(|hand, _| refused(hand), moving);
        let tried = h.result("fire", json!({}));
        assert_eq!(tried["firings"][0]["transition"], "Work", "{case}: {tried}");
        h.wakes.take(1);
        settle(&mut h.owner, &h.wakes, Input::Returned, false);
        REFUSING.store(true, Ordering::SeqCst);
        if moving {
            h.hand.move_on(WAIT);
        } else {
            h.result("advance", json!({}));
        }
        let state = h.result("get_state", json!({}));
        assert_eq!(
            (
                state["transitions"]["Work"]["between_tries"]
                    .as_array()
                    .map(Vec::len),
                &state["clock"]["now"]
            ),
            (Some(1), &state["clock"]["next_due"]),
            "{case}: the try is due: {state}"
        );
        let (told, ticks) = h.start_counting(&case);
        assert_eq!(ticks, more, "{case}: turns more: {told:#?}");
        let found = stopped(&told);
        assert_eq!(
            (&found["reason"], found.get("waiting")),
            (&json!("no_enabled_transitions"), None),
            "{case}: {found}"
        );
        REFUSING.store(false, Ordering::SeqCst);
    }
}
