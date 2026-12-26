//! Whether a transition waits for a thread asks that transition and those
//! whose priority could be above its own, no others, as its status and a
//! fire that names it do (`rules/enabling.md` 13): one whose guard or
//! priority function panics is asked, and its panic goes on, only where it
//! could outrank the one asked about. Each designer's function records its
//! call; the one thread is held by a firing at a gate.

use crate::support;
use support::gate::Gate;

use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use petritype::{
    Clock, ExternalState, Firing, Guard, Lent, Net, NetBuilder, Priority, ReadArc, TakeArc, Timing,
    TransitionId,
};

/// The calls of the net's functions, each written `name(argument)`, in
/// order.
#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<String>>>);

impl Asked {
    fn record(&self, call: String) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(call);
    }

    /// The calls recorded since the last take.
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// What ranks `T`: a number, or `t_rank`, which answers the number given
/// or panics for none.
#[derive(Clone, Copy, Debug)]
enum Ranks {
    Number(f64),
    Function(Option<f64>),
}

/// `U`, of priority 0, whose guard `u_guard` lets it take the 1 in `A`, and
/// `T`, whose guard `t_guard` lets it take the 10 in `B`, or panics with
/// `t_fails`. Both need a thread, and the one there is runs `Hold`, which
/// waits at the gate. With `timed`, both are timed, due at once, `T` reading
/// external state, so that a choice notes it again in each piece of work;
/// and so is `Tick`, which asks nothing, due in an hour.
struct Depot {
    net: Net,
    u: TransitionId,
    t: TransitionId,
    held: Firing,
    gate: Gate,
    asked: Asked,
}

fn depot(ranks: Ranks, t_fails: bool, timed: bool) -> Depot {
    let asked = Asked::default();
    let gate = Gate::new();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000),
    ));
    let [a, bb, c, ticks] = ["A", "B", "C", "Ticks"].map(|name| b.place::<u32>(name));
    for (place, token) in [(a, 1), (bb, 10), (c, 0), (ticks, 0)] {
        b.seed(place, [token]);
    }
    let guards = asked.clone();
    let mut u = b.transition("U", (TakeArc::new(a).named("x"),), (), |_: Lent<u32>| {});
    u.guard(Guard::function("u_guard", ("x",), move |x: &u32| {
        guards.record(format!("u_guard({x})"));
        true
    }));
    if timed {
        u.timing(Timing::after(Duration::ZERO));
    }
    let u = u.id();
    let guards = asked.clone();
    let mut t = b.transition("T", (TakeArc::new(bb).named("x"),), (), |_: Lent<u32>| {});
    t.guard(Guard::function("t_guard", ("x",), move |x: &u32| {
        guards.record(format!("t_guard({x})"));
        assert!(!t_fails, "T's guard fails");
        true
    }));
    match ranks {
        Ranks::Number(number) => {
            t.priority(number);
        }
        Ranks::Function(answer) => {
            let calls = asked.clone();
            t.priority(Priority::function("t_rank", ("x",), move |x: &u32| {
                calls.record(format!("t_rank({x})"));
                answer.expect("T's priority function fails")
            }));
        }
    }
    if timed {
        t.timing(Timing::after(Duration::ZERO))
            .reads_external_state(ExternalState::new());
    }
    let t = t.id();
    if timed {
        b.transition(
            "Tick",
            (TakeArc::new(ticks).named("x"),),
            (),
            |_: Lent<u32>| {},
        )
        .timing(Timing::after(Duration::from_secs(3600)))
        .inline();
    }
    let held = gate.clone();
    let hold = b
        .transition(
            "Hold",
            (TakeArc::new(c).named("x"),),
            (),
            move |_: Lent<u32>| held.pass(),
        )
        .priority(-9.0)
        .id();
    let mut net = b.build().expect("the depot builds");
    net.check_kept_answers(false);
    net.set_thread_limit(NonZeroUsize::MIN);
    // Nothing outranks `Hold` while the others are switched off.
    for each in [u, t] {
        net.switch_off(each).expect("the net's own");
    }
    let held = net.fire(hold).expect("Hold fires").expect("named");
    for each in [u, t] {
        net.switch_on(each).expect("the net's own");
    }
    asked.take();
    Depot {
        net,
        u,
        t,
        held,
        gate,
        asked,
    }
}

impl Depot {
    /// Whether `transition` waits for a thread, `None` where asking panics,
    /// and what was asked.
    fn waits(&self, transition: TransitionId) -> (Option<bool>, Vec<String>) {
        let answered = catch_unwind(AssertUnwindSafe(|| {
            self.net.is_waiting_for_thread(transition)
        }));
        (answered.ok(), self.asked.take())
    }

    /// Lets `Hold` go, and ends the test with nothing in flight.
    fn end(mut self) {
        self.gate.open();
        self.net.wait(&[self.held]).expect("Hold lands");
    }
}

/// One of equal or lower declared priority cannot outrank `U`, and is not
/// asked, so a guard of its own that panics keeps nothing from being told.
#[test]
fn a_transition_that_cannot_outrank_it_is_not_asked() {
    for priority in [0.0, -1.0] {
        for timed in [false, true] {
            let depot = depot(Ranks::Number(priority), true, timed);
            // Timed, `U` was asked as it was noted, switched on, and `T` is
            // not noted again.
            let asked = if timed { &[][..] } else { &["u_guard(1)"] };
            let asked: Vec<String> = asked.iter().map(|&call| call.to_owned()).collect();
            assert_eq!(
                depot.waits(depot.u),
                (Some(true), asked),
                "T of {priority}, timed {timed}"
            );
            depot.end();
        }
    }
}

/// One declared above, or ranked by a function, is asked: it holds `U` back
/// where it is above, and a function of its own that panics goes on.
#[test]
fn a_transition_that_could_outrank_it_is_asked() {
    let guard = "t_guard(10)";
    let rank = "t_rank(10)";
    for (ranks, fails, answer, of_t) in [
        (Ranks::Number(5.0), false, Some(false), &[guard][..]),
        (Ranks::Number(5.0), true, None, &[guard]),
        (
            Ranks::Function(Some(5.0)),
            false,
            Some(false),
            &[guard, rank],
        ),
        (
            Ranks::Function(Some(-5.0)),
            false,
            Some(true),
            &[guard, rank],
        ),
        (Ranks::Function(Some(5.0)), true, None, &[guard]),
        (Ranks::Function(None), false, None, &[guard, rank]),
        // No finite priority: no choice can be made, and none waits.
        (
            Ranks::Function(Some(f64::NAN)),
            false,
            Some(false),
            &[guard, rank],
        ),
    ] {
        let depot = depot(ranks, fails, false);
        let asked: Vec<&str> = ["u_guard(1)"].iter().chain(of_t).copied().collect();
        assert_eq!(
            depot.waits(depot.u),
            (answer, asked.into_iter().map(str::to_owned).collect()),
            "T {ranks:?}, fails {fails}"
        );
        depot.end();
    }
}

/// Asked about, a transition's own function that panics goes on, asking
/// nothing of one that could not outrank it; and one that could not launch
/// anyway, switched off, waits for no thread, whatever the others say.
#[test]
fn a_transition_is_asked_first_of_all() {
    let failing = depot(Ranks::Number(5.0), true, false);
    assert_eq!(
        failing.waits(failing.t),
        (None, vec!["t_guard(10)".to_owned()])
    );
    failing.end();

    let mut starved = depot(Ranks::Number(5.0), true, false);
    starved.net.switch_off(starved.u).expect("the net's own");
    starved.asked.take();
    assert_eq!(starved.waits(starved.u), (Some(false), vec![]));
    starved.end();
}

/// `U` is enabled, and the one token it would take is read by the firing
/// that holds the thread: it waits for the token first, so for no thread,
/// and `T`, above it, is not asked.
#[test]
fn a_transition_that_waits_for_a_free_token_waits_for_no_thread() {
    let asked = Asked::default();
    let gate = Gate::new();
    let mut b = NetBuilder::new();
    let a = b.place::<u32>("A");
    let bb = b.place::<u32>("B");
    let c = b.place::<u32>("C");
    b.seed(a, [1]);
    b.seed(bb, [10]);
    b.seed(c, [0]);
    let guards = |name: &'static str| {
        let asked = asked.clone();
        Guard::function(name, ("x",), move |x: &u32| {
            asked.record(format!("{name}({x})"));
            true
        })
    };
    let held = gate.clone();
    let hold = b
        .transition(
            "Hold",
            (TakeArc::new(c).named("x"), ReadArc::new(a).named("read")),
            (),
            move |_: Lent<u32>, _: &u32| held.pass(),
        )
        .priority(-9.0)
        .id();
    let u = b
        .transition("U", (TakeArc::new(a).named("x"),), (), |_: Lent<u32>| {})
        .guard(guards("u_guard"))
        .id();
    let t = b
        .transition("T", (TakeArc::new(bb).named("x"),), (), |_: Lent<u32>| {})
        .guard(guards("t_guard"))
        .priority(5.0)
        .id();
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    net.set_thread_limit(NonZeroUsize::MIN);
    for each in [u, t] {
        net.switch_off(each).expect("the net's own");
    }
    let hold = net.fire(hold).expect("Hold fires").expect("named");
    for each in [u, t] {
        net.switch_on(each).expect("the net's own");
    }
    asked.take();
    assert!(!net.is_waiting_for_thread(u));
    assert_eq!(asked.take(), ["u_guard(1)"]);
    let status = net.transition_status(u).expect("the net's own");
    assert!(
        status.enabled && status.waiting_for_free_token,
        "{status:?}"
    );
    gate.open();
    net.wait(&[hold]).expect("Hold lands");
}
