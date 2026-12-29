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
//! the test arms it, moves real time on by the wait at its first call, or
//! its first few: after the choice read the clock, and before the turn
//! ends.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petritype::{Clock, ExternalState, Guard, Lent, ManualTime, Net, NetBuilder, TakeArc, Timing};
use petritype_runner::protocol::Request;
use petritype_runner::{Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

use crate::gate;

use gate::{Gate, Wakes, settle};

/// The start of the simulated clock.
const START: &str = "2030-01-01T00:00:00.000Z";

/// How long `Bake` waits once enabled, and `Charge` between its tries.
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
/// no, and moves real time on by `WAIT` at each of its next `armed` calls.
fn peek(b: &mut NetBuilder, hand: &ManualTime, armed: &Arc<AtomicUsize>) {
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
        let left = armed.load(Ordering::SeqCst);
        if left > 0 {
            armed.store(left - 1, Ordering::SeqCst);
            hand.move_on(WAIT);
        }
        false
    }));
}

/// `Dough [1] -Bake-> Bread`, `Bake` inline and timed `after WAIT`, beside
/// `Peek`.
fn baking(hand: &ManualTime, armed: &Arc<AtomicUsize>) -> Result<Net, LoadError> {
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
fn charging(hand: &ManualTime, armed: &Arc<AtomicUsize>) -> Result<Net, LoadError> {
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

/// Three orders, `Order n [n] -Charge n-> Paid`, inline, each declined once
/// and its second try `n` times `WAIT` later, which moves real time on by
/// `WAIT` as it is paid; and `Crumbs [90, 91] -Sweep-> Paid`, inline, declared
/// first.
fn charging_in_turn(hand: &ManualTime, _: &Arc<AtomicUsize>) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let crumbs = b.place::<u32>("Crumbs");
    let paid = b.place::<u32>("Paid");
    b.seed(crumbs, [90, 91]);
    b.transition(
        "Sweep",
        (TakeArc::new(crumbs).named("crumb"),),
        (paid.named("paid").passing_on("crumb"),),
        |crumb: Lent<u32>| (crumb.pass_on(),),
    )
    .inline();
    for at in 1..=3_u32 {
        let order = b.place::<u32>(format!("Order {at}"));
        b.seed(order, [at]);
        let (source, declined) = (hand.clone(), Mutex::new(false));
        b.transition(
            format!("Charge {at}"),
            (TakeArc::new(order).named("order"),),
            (paid.named("paid").passing_on("order"),),
            move |order: Lent<u32>| -> Result<_, Refused> {
                if !std::mem::replace(&mut *declined.lock().unwrap(), true) {
                    return Err(Refused);
                }
                source.move_on(WAIT);
                Ok((order.pass_on(),))
            },
        )
        .inline()
        .tries(2)
        .wait_between_tries(Timing::after(at * WAIT));
    }
    Ok(b.build()?)
}

/// `Fades` and `Goes`, inline, enabled from the first and due once `WAIT`
/// and twice `WAIT` have passed, beside `Peek`. Each reads external state,
/// its guard saying yes only until it is due: the turn in which it comes
/// due, having asked it before, reads that a turn more would fire it, and
/// that turn's choice, asking again, does not bear it out.
fn fading(hand: &ManualTime, armed: &Arc<AtomicUsize>) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    for (name, waits) in [("Fades", WAIT), ("Goes", 2 * WAIT)] {
        let light = b.place::<u32>(format!("{name} from"));
        b.seed(light, [1]);
        let source = hand.clone();
        b.transition(
            name,
            (TakeArc::new(light).named("light"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .timing(Timing::after(waits))
        .reads_external_state(ExternalState::new().what("the light"))
        .guard(Guard::function("lit", ("light",), move |_: &u32| {
            source.elapsed() < waits
        }));
    }
    peek(&mut b, hand, armed);
    Ok(b.build()?)
}

struct H {
    owner: Owner,
    wakes: Wakes,
    armed: Arc<AtomicUsize>,
    hand: ManualTime,
    next: u64,
}

impl H {
    /// The net `make` builds on `hand`, `armed` arming `Peek`, loaded on a
    /// simulated clock that moves at rate 1 on `hand`, or stands still.
    fn load(
        make: impl Fn(&ManualTime, &Arc<AtomicUsize>) -> Result<Net, LoadError> + Send + Sync + 'static,
        moving: bool,
    ) -> H {
        let hand = ManualTime::new(start());
        let armed = Arc::new(AtomicUsize::new(0));
        let (arming, turning) = (Arc::clone(&armed), hand.clone());
        let entry = NetEntry::new("net", move |_: &Params| make(&turning, &arming));
        let mut owner = Owner::new(vec![entry], Default::default(), Duration::from_secs(30));
        let wakes = Wakes::of(&mut owner);
        let mut h = H {
            owner,
            wakes,
            armed,
            hand,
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

    /// What `method` is answered, and nothing it launched waited for.
    fn send_unsettled(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        lines(self.owner.handle(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        })))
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
    h.armed.store(1, Ordering::SeqCst);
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
    assert_eq!(h.armed.load(Ordering::SeqCst), 0, "Peek moved the clock");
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
    h.armed.store(1, Ordering::SeqCst);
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

/// `Fades` comes due as the run's first turn looks, and `Goes` as its
/// second does. The first turn fires nothing and reads that a turn more
/// would fire `Fades`, so it takes one; that turn fires nothing either,
/// and reads the same of `Goes`, but the run stops rather than going on
/// again: one turn more, never two in a row. On a clock that stands still
/// nothing comes due as a turn looks, so the run reads nothing and stops at
/// once, waiting for the clock.
#[test]
fn a_turn_more_reads_where_the_clock_moves_and_never_twice_in_a_row() {
    for (moving, more, reason) in [(true, 1, "no_enabled_transitions"), (false, 0, "waiting")] {
        let case = format!("the clock moving: {moving}");
        let mut h = H::load(fading, moving);
        h.armed.store(2, Ordering::SeqCst);
        let (told, ticks) = h.start_counting(&case);
        assert_eq!(ticks, more, "{case}: turns more: {told:#?}");
        assert!(
            !told.iter().any(|line| line["method"] == "launched"),
            "{case}: {told:#?}"
        );
        let found = stopped(&told);
        assert_eq!(found["reason"], reason, "{case}: {found}");
        assert_eq!(
            h.armed.load(Ordering::SeqCst),
            1 - more,
            "{case}: each turn asked Peek once"
        );
    }
}

/// The second try of each `Charge` comes due as the one before it runs: a
/// started net launches them all before its turn chooses `Sweep`, declared
/// first (`rules/firing.md` 27).
#[test]
fn a_started_net_launches_every_try_that_has_come_due_before_it_chooses() {
    let mut h = H::load(charging_in_turn, true);
    for at in 1..=3 {
        h.result("fire", json!({"transition": format!("Charge {at}")}));
    }
    h.hand.move_on(WAIT);
    let (told, _) = h.start_counting("charging in turn");
    assert_eq!(
        h.values("Paid"),
        ["1", "2", "3", "90", "91"].map(|label| json!(label)),
        "{told:#?}"
    );
}

/// `Order 1 -Charge 1-> Paid`, inline, and `Order 2 -Charge 2-> Paid`, on a
/// thread, waiting at `gate`: each declined once, but `Charge 2` in the first of
/// its tries only where `declines`, `Charge 1`'s second try moving real time on
/// by `WAIT` as it is paid; and `Crumbs [90, 91] -Sweep-> Paid`, inline.
fn charging_beside(hand: &ManualTime, gate: &Gate, declines: bool) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let crumbs = b.place::<u32>("Crumbs");
    let paid = b.place::<u32>("Paid");
    b.seed(crumbs, [90, 91]);
    b.transition(
        "Sweep",
        (TakeArc::new(crumbs).named("crumb"),),
        (paid.named("paid").passing_on("crumb"),),
        |crumb: Lent<u32>| (crumb.pass_on(),),
    )
    .inline();
    for at in 1..=2_u32 {
        let order = b.place::<u32>(format!("Order {at}"));
        b.seed(order, [at]);
        let (source, gate) = (hand.clone(), gate.clone());
        let declined = Mutex::new(at == 2 && !declines);
        let mut charge = b.transition(
            format!("Charge {at}"),
            (TakeArc::new(order).named("order"),),
            (paid.named("paid").passing_on("order"),),
            move |order: Lent<u32>| -> Result<_, Refused> {
                if !std::mem::replace(&mut *declined.lock().unwrap(), true) {
                    return Err(Refused);
                }
                match at {
                    1 => source.move_on(WAIT),
                    _ => gate.pass(),
                }
                Ok((order.pass_on(),))
            },
        );
        if at == 1 {
            charge.inline();
        }
        charge.tries(2).wait_between_tries(Timing::after(at * WAIT));
    }
    Ok(b.build()?)
}

/// The transitions that `told` tells launched, a later try's too.
fn launched(told: &[Value]) -> Vec<&str> {
    let launches = ["launched", "try_launched"];
    told.iter()
        .filter(|line| launches.iter().any(|method| line["method"] == *method))
        .map(|line| line["params"]["transition"].as_str().expect("a name"))
        .collect()
}

/// A later try on a thread is in flight: a started net fires nothing new until
/// it has landed, whether the turn launched it, as the try before it ran or as
/// the turn began, or a request did before the net was started
/// (`rules/firing.md` 4).
#[test]
fn a_started_net_waits_for_a_later_try_on_a_thread_before_it_chooses() {
    for case in [
        "due as another runs",
        "due as the turn begins",
        "a request launched it",
    ] {
        let gate = Gate::new();
        let at = gate.clone();
        let mut h = H::load(move |hand, _| charging_beside(hand, &at, true), true);
        for name in ["Charge 1", "Charge 2"] {
            h.result("fire", json!({"transition": name}));
        }
        // `Charge 2`'s first try fails as its return is found.
        h.wakes.take(1);
        let failed = lines(h.owner.handle(Input::Tick));
        assert!(failed.iter().any(|line| line["method"] == "try_failed"));
        let mut expected = vec!["Charge 1", "Charge 2"];
        match case {
            "due as another runs" => h.hand.move_on(WAIT),
            "due as the turn begins" => h.hand.move_on(2 * WAIT),
            _ => {
                h.hand.move_on(2 * WAIT);
                let told = h.send_unsettled("fire", json!({"transition": "Sweep", "wait": false}));
                assert_eq!(launched(&told), ["Charge 1", "Charge 2", "Sweep"]);
                expected.clear();
            }
        }
        let sweeps = if expected.is_empty() { 1 } else { 2 };
        let (told, _) = h.start_counting(case);
        assert_eq!(launched(&told), expected, "{case}: {told:#?}");
        h.wakes.all_taken();
        gate.open();
        h.wakes.take(1);
        let mut told = lines(h.owner.handle(Input::Tick));
        while h.owner.wants_tick() {
            told.extend(lines(h.owner.handle(Input::Tick)));
        }
        assert_eq!(launched(&told), vec!["Sweep"; sweeps], "{case}: {told:#?}");
        assert_eq!(stopped(&told)["reason"], "no_enabled_transitions", "{case}");
    }
}

/// The first try of a firing that a request launched is not waited for: a
/// started net fires beside it.
#[test]
fn a_started_net_fires_beside_the_first_try_of_a_firing_a_request_launched() {
    let gate = Gate::new();
    let at = gate.clone();
    let mut h = H::load(move |hand, _| charging_beside(hand, &at, false), true);
    h.result("fire", json!({"transition": "Charge 1"}));
    let told = h.send_unsettled("fire", json!({"transition": "Charge 2", "wait": false}));
    assert_eq!(launched(&told), ["Charge 2"], "{told:#?}");
    let (told, _) = h.start_counting("beside");
    assert_eq!(launched(&told), ["Sweep", "Sweep"], "{told:#?}");
    gate.open();
    h.wakes.take(1);
}

/// A started net's last turn, the one that begins as the clock reads its
/// `until`, launches the later try due and fires nothing beside it, as any
/// turn does (`rules/time.md` 21), and the run ends there, `until_reached`,
/// with nothing left due and more to fire. The try lands after.
#[test]
fn a_run_at_its_until_launches_a_later_try_and_ends_without_choosing() {
    let gate = Gate::new();
    let at = gate.clone();
    let mut h = H::load(move |hand, _| charging_beside(hand, &at, true), true);
    h.result("fire", json!({"transition": "Charge 2"}));
    // Its first try fails as its return is found.
    h.wakes.take(1);
    let failed = lines(h.owner.handle(Input::Tick));
    assert!(failed.iter().any(|line| line["method"] == "try_failed"));
    h.hand.move_on(2 * WAIT);
    let until = json!({"until": "2030-01-01T00:00:20.000Z"});
    let mut told = h.send_unsettled("start", until);
    while h.owner.wants_tick() {
        told.extend(lines(h.owner.handle(Input::Tick)));
    }
    assert_eq!(launched(&told), ["Charge 2"], "{told:#?}");
    let end = stopped(&told);
    assert_eq!(end["reason"], "until_reached", "{end}");
    assert_eq!(end.get("waiting"), None, "{end}");
    gate.open();
    h.wakes.take(1);
    let after = lines(h.owner.handle(Input::Tick));
    assert_eq!(launched(&after), Vec::<&str>::new(), "{after:#?}");
    assert!(after.iter().any(|line| line["method"] == "landed"));
}
