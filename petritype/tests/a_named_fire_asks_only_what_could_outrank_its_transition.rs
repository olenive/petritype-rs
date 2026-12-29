//! A fire that names a transition asks its own transition and those whose
//! priority could be above its own, no others (`rules/enabling.md` 13,
//! `rules/firing.md` 3): a transition whose guard, binding function or
//! priority function panics is asked, and its panic ends the fire, only
//! where it could outrank the one named; one that cannot, at an equal or a
//! lower declared priority, is never asked, and the transition named
//! fires, whether or not a timed transition is in the net. A launch of a
//! firing reserved asks nothing of the net's functions. Each designer's
//! function records its call, and every transition function is inline, as
//! in the Python library's twin of this file.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use petritype::control::Value;
use petritype::{
    BindingFunction, Candidates, Clock, Counts, ExternalState, Guard, Lent, Net, NetBuilder,
    NetError, PlaceId, PlaceRef, Priority, ResetArc, TakeArc, Timing, TransitionId,
};

/// The calls of the net's functions, each written `name(arguments)`, in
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

    /// The calls recorded since the last take, written in one line.
    fn take(&self) -> String {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner)).join(" ")
    }
}

/// The words a panic of `call` carried, or `None` where it did not panic.
fn panicked<R>(call: impl FnOnce() -> R) -> Option<String> {
    catch_unwind(AssertUnwindSafe(call)).err().map(|payload| {
        payload
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| {
                payload
                    .downcast_ref::<&str>()
                    .map(|words| (*words).to_owned())
            })
            .unwrap_or_default()
    })
}

/// What of `T` panics.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Fails {
    Guard,
    Binding,
    Priority,
    Nothing,
}

impl Fails {
    /// What asking `T` calls, until it fails: its guard, then its binding
    /// function, then its priority function where it has one.
    fn asked_of_t(self, ranked_by_function: bool) -> &'static str {
        match (self, ranked_by_function) {
            (Fails::Guard, _) => "t_guard(10)",
            (Fails::Binding, _) | (Fails::Nothing, false) => "t_guard(10) t_bind(10, [20, 30])",
            (Fails::Priority, _) | (Fails::Nothing, true) => {
                "t_guard(10) t_bind(10, [20, 30]) t_rank(10)"
            }
        }
    }

    fn words(self) -> &'static str {
        match self {
            Fails::Guard => "T's guard fails",
            Fails::Binding => "T's binding function fails",
            Fails::Priority => "T's priority function fails",
            Fails::Nothing => "nothing fails",
        }
    }
}

/// `T`'s priority: a number, or its priority function `t_rank`, which
/// answers 9.
#[derive(Debug, Clone, Copy, PartialEq)]
enum TPriority {
    Number(f64),
    Function,
}

/// How the depot is built beside what fails and `T`'s priority.
#[derive(Debug, Clone, Copy, Default)]
struct Shape {
    /// Whether `B` starts empty, so that `T` has no binding.
    b_empty: bool,
    /// Whether `U`'s firings wait for their launch.
    u_waits: bool,
    /// Whether the net has `Tick` too: of priority 0, timed, due an hour
    /// after it became enabled, taking from `Ticks`, which holds one token,
    /// and asking no designer's function.
    timed: bool,
}

/// A closure shaped as `t_bind`: handed `x` and the candidates of `crates`.
fn bind_shape<F>(f: F) -> F
where
    F: for<'a> Fn(&'a u32, Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)>,
{
    f
}

/// The depot, its transitions and places, and the record of its calls.
struct Depot {
    net: Net,
    u: TransitionId,
    t: TransitionId,
    b: PlaceRef<u32>,
    out: PlaceId,
    asked: Asked,
}

impl Depot {
    /// The tokens in `Out`, oldest first.
    fn out(&self) -> Vec<u32> {
        self.net
            .tokens(self.out)
            .map(|(token, _)| *self.net.token::<u32>(self.out, token).expect("a number"))
            .collect()
    }
}

/// `U`, of priority 0, takes a parcel from `A`, holding 1, where its guard
/// `u_guard` lets it. `T` takes `x` from `B`, holding 10, where its guard
/// `t_guard` lets it, and every crate of `C`, holding 20 and 30, which its
/// binding function `t_bind` decides, the oldest. `fails` says what of `T`
/// panics. No place is shared, and `B` is a port, for a test to put into.
/// The net does not check what it keeps, since the check asks the
/// functions too.
fn depot(fails: Fails, t_priority: TPriority, shape: Shape) -> Depot {
    let asked = Asked::default();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000),
    ));
    let a = b.place::<u32>("A");
    let bb = b.place::<u32>("B");
    let c = b.place::<u32>("C");
    let out = b.place::<u32>("Out");
    b.port(bb);
    b.seed(a, [1]);
    if !shape.b_empty {
        b.seed(bb, [10]);
    }
    b.seed(c, [20, 30]);
    let record = asked.clone();
    let mut u = b.transition(
        "U",
        (TakeArc::new(a).named("parcel"),),
        (out.named("y").passing_on("parcel"),),
        |parcel: Lent<u32>| (parcel.pass_on(),),
    );
    u.guard(Guard::function(
        "u_guard",
        ("parcel",),
        move |parcel: &u32| {
            record.record(format!("u_guard({parcel})"));
            true
        },
    ))
    .inline();
    if shape.u_waits {
        u.waits_for_launch();
    }
    let u = u.id();
    let (guard, bind, rank) = (asked.clone(), asked.clone(), asked.clone());
    let mut t = b.transition(
        "T",
        (
            TakeArc::new(bb).named("x"),
            ResetArc::new(c).named("crates"),
        ),
        (out.named("y").passing_on("x"),),
        |x: Lent<u32>, _: Vec<Lent<u32>>| (x.pass_on(),),
    );
    t.guard(Guard::function("t_guard", ("x",), move |x: &u32| {
        guard.record(format!("t_guard({x})"));
        assert!(fails != Fails::Guard, "T's guard fails");
        true
    }))
    .binding_function(BindingFunction::function(
        "t_bind",
        ("x", "crates"),
        ("crates",),
        bind_shape(move |x, crates| {
            let listed: Vec<u32> = crates.iter().map(|crate_| **crate_).collect();
            bind.record(format!("t_bind({x}, {listed:?})"));
            assert!(fails != Fails::Binding, "T's binding function fails");
            Some((crates.iter().copied().take(1).collect(),))
        }),
    ))
    .inline();
    match t_priority {
        TPriority::Number(number) => {
            t.priority(number);
        }
        TPriority::Function => {
            t.priority(Priority::function("t_rank", ("x",), move |x: &u32| {
                rank.record(format!("t_rank({x})"));
                assert!(fails != Fails::Priority, "T's priority function fails");
                9.0
            }));
        }
    }
    let t = t.id();
    if shape.timed {
        let ticks = b.place::<u32>("Ticks");
        b.seed(ticks, [0]);
        b.transition(
            "Tick",
            (TakeArc::new(ticks).named("tick"),),
            (),
            |_: Lent<u32>| (),
        )
        .timing(Timing::after(Duration::from_secs(3600)))
        .inline();
    }
    let mut net = b.build().expect("the depot builds");
    net.check_kept_answers(false);
    asked.take();
    Depot {
        net,
        u,
        t,
        b: bb,
        out: out.id(),
        asked,
    }
}

const NO_COUNTS: Counts = Counts {
    reserved: 0,
    launched: 0,
    landed: 0,
    failed: 0,
};

/// With and without a timed transition in the net, which no transition's
/// priority being the same leaves the choice to ask in full.
const SHAPES: [Shape; 2] = [
    Shape {
        b_empty: false,
        u_waits: false,
        timed: false,
    },
    Shape {
        b_empty: false,
        u_waits: false,
        timed: true,
    },
];

#[test]
fn a_named_fire_fires_its_transition_asking_nothing_of_one_that_cannot_outrank_it() {
    for fails in [Fails::Guard, Fails::Binding] {
        for (t_priority, said) in [(0.0, "equal"), (-1.0, "lower")] {
            for shape in SHAPES {
                let case = format!("{fails:?} fails, T {said}, timed {}", shape.timed);
                let mut depot = depot(fails, TPriority::Number(t_priority), shape);
                let fired = depot
                    .net
                    .fire(depot.u)
                    .unwrap_or_else(|refused| panic!("{case}: {refused}"))
                    .expect("named");
                assert_eq!(fired.transition(), depot.u, "{case}");
                assert_eq!(
                    depot.asked.take(),
                    "u_guard(1)",
                    "{case}: T's functions are not called at all"
                );
                assert_eq!(depot.out(), [1], "{case}");
                assert_eq!(depot.net.transition_counts(depot.t), NO_COUNTS, "{case}");
            }
        }
    }
}

/// `T`, declared above `U` or ranked by a function, which could answer
/// above it, must be asked whether it holds `U` back: its panic ends the
/// fire, and nothing fires.
#[test]
fn a_named_fire_meets_the_failure_of_a_transition_that_could_outrank_it() {
    for fails in [Fails::Guard, Fails::Binding] {
        for (t_priority, said) in [
            (TPriority::Number(5.0), "above"),
            (TPriority::Function, "function"),
        ] {
            for shape in SHAPES {
                let case = format!("{fails:?} fails, T {said}, timed {}", shape.timed);
                let mut depot = depot(fails, t_priority, shape);
                let u = depot.u;
                let words = panicked(|| depot.net.fire(u));
                assert_eq!(words.as_deref(), Some(fails.words()), "{case}");
                assert_eq!(
                    depot.asked.take(),
                    format!("u_guard(1) {}", fails.asked_of_t(false)),
                    "{case}"
                );
                assert_eq!(
                    (
                        depot.net.transition_counts(depot.u),
                        depot.net.transition_counts(depot.t)
                    ),
                    (NO_COUNTS, NO_COUNTS),
                    "{case}"
                );
            }
        }
    }
}

#[test]
fn a_named_fire_meets_a_priority_function_that_fails() {
    for shape in SHAPES {
        let case = format!("timed {}", shape.timed);
        let mut depot = depot(Fails::Priority, TPriority::Function, shape);
        let u = depot.u;
        let words = panicked(|| depot.net.fire(u));
        assert_eq!(words.as_deref(), Some(Fails::Priority.words()), "{case}");
        assert_eq!(
            depot.asked.take(),
            format!("u_guard(1) {}", Fails::Priority.asked_of_t(true)),
            "{case}"
        );
    }
}

#[test]
fn a_named_fire_is_refused_as_outranked_by_a_transition_that_answers_above_it() {
    for (t_priority, by_priority) in [(TPriority::Number(5.0), 5.0), (TPriority::Function, 9.0)] {
        for shape in SHAPES {
            let case = format!("T {t_priority:?}, timed {}", shape.timed);
            let mut depot = depot(Fails::Nothing, t_priority, shape);
            let refused = depot.net.fire(depot.u).expect_err("outranked");
            let NetError::Outranked(outranked) = &refused else {
                panic!("{case}: {refused}");
            };
            assert_eq!(
                (
                    outranked.outranked_by.transition,
                    outranked.by_name.as_str(),
                    outranked.outranked_by.priority,
                    outranked.outranked_by.firing.is_some()
                ),
                (depot.t, "T", by_priority, false),
                "{case}"
            );
            assert_eq!(
                depot.asked.take(),
                format!(
                    "u_guard(1) {}",
                    Fails::Nothing.asked_of_t(t_priority == TPriority::Function)
                ),
                "{case}"
            );
        }
    }
}

#[test]
fn a_named_fire_of_the_transition_whose_function_fails_meets_its_own_failure() {
    for (t_priority, said) in [(0.0, "equal"), (5.0, "above")] {
        for shape in SHAPES {
            let case = format!("T {said}, timed {}", shape.timed);
            let mut depot = depot(Fails::Guard, TPriority::Number(t_priority), shape);
            let t = depot.t;
            let words = panicked(|| depot.net.fire(t));
            assert_eq!(words.as_deref(), Some(Fails::Guard.words()), "{case}");
            assert_eq!(
                depot.asked.take(),
                "t_guard(10)",
                "{case}: U, of no higher priority, is not asked"
            );
        }
    }
}

/// `U`'s firing is reserved while `T`, above it, has no token, so its guard
/// is never asked; once `T` has one, its guard would fail, and the launch of
/// `U`'s reservation asks nothing.
#[test]
fn a_launch_of_a_firing_reserved_asks_nothing_of_a_transition_that_fails() {
    let mut depot = depot(
        Fails::Guard,
        TPriority::Number(5.0),
        Shape {
            b_empty: true,
            u_waits: true,
            timed: false,
        },
    );
    let reserved = depot.net.fire(depot.u).expect("reserved").expect("named");
    assert_eq!(depot.asked.take(), "u_guard(1)");
    depot.net.put(depot.b, 10);
    let launched = depot
        .net
        .launch(reserved.id(), Value::None)
        .expect("launched");
    assert_eq!(launched.transition(), depot.u);
    assert_eq!(depot.asked.take(), "");
    assert_eq!(depot.out(), [1]);
}

/// `U` and `T` are timed and due at once, of priority 0, and `T` reads
/// external state, so a choice notes it again in each piece of work, asking
/// its guard: a fire that names `U` does not, `T` being unable to outrank
/// it.
#[test]
fn a_named_fire_notes_again_no_timed_transition_that_cannot_outrank_it() {
    let asked = Asked::default();
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000),
    ));
    let a = b.place::<u32>("A");
    let bb = b.place::<u32>("B");
    let out = b.place::<u32>("Out");
    b.seed(a, [1]);
    b.seed(bb, [10]);
    let guard = |name: &'static str| {
        let asked = asked.clone();
        Guard::function(name, ("parcel",), move |parcel: &u32| {
            asked.record(format!("{name}({parcel})"));
            true
        })
    };
    let pass = |parcel: Lent<u32>| (parcel.pass_on(),);
    let u = b
        .transition(
            "U",
            (TakeArc::new(a).named("parcel"),),
            (out.named("y").passing_on("parcel"),),
            pass,
        )
        .guard(guard("u_guard"))
        .timing(Timing::after(Duration::ZERO))
        .inline()
        .id();
    b.transition(
        "T",
        (TakeArc::new(bb).named("parcel"),),
        (out.named("y").passing_on("parcel"),),
        pass,
    )
    .guard(guard("t_guard"))
    .timing(Timing::after(Duration::ZERO))
    .reads_external_state(ExternalState::new())
    .inline();
    let mut net = b.build().expect("the net builds");
    net.check_kept_answers(false);
    assert_eq!(
        asked.take(),
        "u_guard(1) t_guard(10)",
        "both noted as the net is built"
    );
    let fired = net.fire(u).expect("U fires").expect("named");
    assert_eq!(fired.transition(), u);
    assert_eq!(asked.take(), "");
}
