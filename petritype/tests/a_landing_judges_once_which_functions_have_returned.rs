//! A landing judges once, as it begins, which functions have returned, in
//! every net of its tree: a function that returns while the landing goes on
//! is landed by the next (`rules/firing.md` 2). So of the landing that
//! begins a call, and of the one that begins a round of a run.
//!
//! No test waits by time. A function waits at a gate, which an observer
//! opens as it is told of a landing, and goes on only once the function's
//! result is with its net: the function returns inside that landing, every
//! time.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use petritype::control::Value;
use petritype::drivers::{self, Limits, Mode};
use petritype::{
    Clock, Event, FailureKind, Firing, Guard, Launch, Lent, ManualTime, Net, NetBuilder, Outcome,
    Stepping, TakeArc, TransitionBuilder, TransitionId,
};

use crate::support;
use support::gate::{Gate, PATIENCE, patiently};

const HOUR: Duration = Duration::from_secs(3_600);

/// The returns the net tells of, each function's one.
#[derive(Clone)]
struct Returns(Arc<Mutex<Receiver<()>>>);

impl Returns {
    /// Has `net` tell this of each return in its tree from now on.
    fn of(net: &mut Net) -> Returns {
        let (tell, heard) = mpsc::channel();
        net.wake_on_return(move || {
            let _ = tell.send(());
        });
        Returns(Arc::new(Mutex::new(heard)))
    }

    /// Waits for the next `calls`.
    fn next(&self, calls: usize) {
        let returns = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        for _ in 0..calls {
            returns.recv_timeout(PATIENCE).expect("a function returns");
        }
    }
}

/// What an observer of the outermost net was told, `launched A`, `landed A`,
/// `failed A` and `returned A` of an abandoned function, whichever net `A`
/// is in.
#[derive(Clone, Default)]
struct Told(Arc<Mutex<Vec<String>>>);

impl Told {
    /// All that `net` tells from now on.
    fn by(net: &mut Net) -> Told {
        let told = Told::default();
        let tells = told.clone();
        net.observe(move |event, _, inside| {
            if let Some(words) = words(event, inside) {
                tells.list().push(words);
            }
        });
        told
    }

    fn list(&self) -> std::sync::MutexGuard<'_, Vec<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What was told since it was last asked.
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.list())
    }

    /// What was told of `what`, `"landed"` say: the names, in order.
    fn of(&self, what: &str) -> Vec<String> {
        let told = self.list();
        let names = told.iter().filter_map(|each| each.split_once(' '));
        names
            .filter(|(did, _)| *did == what)
            .map(|(_, name)| name.to_owned())
            .collect()
    }

    /// Where `words` was told among the rest.
    fn at(&self, words: &str) -> usize {
        let told = self.list();
        let found = told.iter().position(|each| each == words);
        found.unwrap_or_else(|| panic!("{words} was not told: {told:?}"))
    }
}

fn words(event: &Event, inside: &Net) -> Option<String> {
    let (what, transition) = match event {
        Event::Launched { transition, .. } => ("launched", transition),
        Event::Landed { transition, .. } => ("landed", transition),
        Event::Failed { transition, .. } => ("failed", transition),
        Event::FunctionReturned { transition, .. } => ("returned", transition),
        _ => return None,
    };
    Some(format!("{what} {}", named(inside, *transition)))
}

/// The name of `transition`, of `net`.
fn named(net: &Net, transition: TransitionId) -> &str {
    let found = net.transitions().find(|(id, _)| *id == transition);
    found.expect("a transition of the net").1.name
}

/// Has `act` called once, as `net` first tells `words`, inside the landing
/// that is told.
fn once_told(net: &mut Net, words: &str, act: impl FnOnce() + Send + 'static) {
    let (words, act) = (words.to_owned(), Mutex::new(Some(act)));
    net.observe(move |event, _, inside| {
        if self::words(event, inside).is_some_and(|told| told == words) {
            let act = act.lock().unwrap_or_else(PoisonError::into_inner).take();
            if let Some(act) = act {
                act();
            }
        }
    });
}

/// A transition `name` of `b`, which takes one of `tokens` from a place of
/// its own, and does `act`.
fn does<'b>(
    b: &'b mut NetBuilder,
    name: &str,
    tokens: u32,
    act: impl Fn() + Send + Sync + 'static,
) -> TransitionBuilder<'b> {
    let from = b.place::<u32>(format!("In {name}"));
    b.seed(from, 0..tokens);
    b.transition(
        name,
        (TakeArc::new(from).named("x"),),
        (),
        move |_: Lent<u32>| act(),
    )
}

/// One of the tree's functions held at a gate, by its transition's name,
/// and the places of nets on the way down to its net.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Held(&'static str, &'static [&'static str]);

/// Two in the outermost net, and one in each net inside, in the order a
/// landing walks down the tree: `C`'s net is inside `A`'s.
const HELD: [Held; 5] = [
    Held("First", &[]),
    Held("Own", &[]),
    Held("A", &["As"]),
    Held("C", &["As", "Cs"]),
    Held("B", &["Bs"]),
];

/// The tree of [`HELD`], each firing launched and its function at its gate.
/// Around them, `Other`, inline, and `Approve`, which waits for its launch.
struct Tree {
    net: Net,
    gates: Vec<Gate>,
    firings: Vec<Firing>,
    returns: Returns,
    told: Told,
}

fn tree(clock: Clock) -> Tree {
    let gates: Vec<Gate> = HELD.iter().map(|_| Gate::new()).collect();
    let held = |b: &mut NetBuilder, at: usize| {
        let gate = gates[at].clone();
        does(b, HELD[at].0, 1, move || gate.pass()).real_time_limit(HOUR);
    };
    let inner = |b: &mut NetBuilder, name: &str, net: Net| {
        let place = b.place_nested::<Net>(name);
        b.stepping(place, Stepping::Passive);
        b.seed(place, [net]);
    };
    let mut c = NetBuilder::new();
    held(&mut c, 3);
    let mut a = NetBuilder::new();
    held(&mut a, 2);
    inner(&mut a, "Cs", c.build().unwrap());
    let mut b = NetBuilder::new();
    held(&mut b, 4);
    let mut around = NetBuilder::new();
    around.exposed();
    around.clock(clock);
    held(&mut around, 0);
    held(&mut around, 1);
    does(&mut around, "Other", 1, || {}).inline();
    does(&mut around, "Approve", 1, || {})
        .inline()
        .waits_for_launch();
    inner(&mut around, "As", a.build().unwrap());
    inner(&mut around, "Bs", b.build().unwrap());
    let mut net = around.build().unwrap();
    let returns = Returns::of(&mut net);
    let firings = HELD
        .iter()
        .map(|held| {
            inside(&mut net, held.1, |net| {
                let transition = transition(net, held.0);
                net.fire(transition).unwrap().expect("named")
            })
        })
        .collect();
    // Each has begun: one abandoned or out of time before then would never
    // be called, and return at once.
    gates.iter().for_each(|gate| gate.arrivals(1));
    let told = Told::by(&mut net);
    Tree {
        net,
        gates,
        firings,
        returns,
        told,
    }
}

impl Tree {
    /// The function at `at` returns, its result with its net.
    fn returns(&self, at: usize) {
        self.gates[at].open();
        self.returns.next(1);
    }

    /// Has the function at `during` return as the landing of the one at
    /// `before` is told.
    fn returns_as_lands(&mut self, during: usize, before: usize) {
        let (gate, returns) = (self.gates[during].clone(), self.returns.clone());
        let landed = format!("landed {}", HELD[before].0);
        once_told(&mut self.net, &landed, move || {
            gate.open();
            returns.next(1);
        });
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        self.gates.iter().for_each(Gate::open);
    }
}

fn transition(net: &Net, name: &str) -> TransitionId {
    let found = net.transitions().find(|(_, each)| each.name == name);
    found.expect("a transition of the net").0
}

/// `act` on the net the places `way` lead down to from `net`.
fn inside<R>(net: &mut Net, way: &[&str], act: impl FnOnce(&mut Net) -> R) -> R {
    let Some((place, way)) = way.split_first() else {
        return act(net);
    };
    let place = net.place_named(place).expect("a place of nets");
    let (token, _) = net.tokens(place).next().expect("the net inside");
    net.nested_scope(place, token, |nets| inside(&mut *nets[0].1, way, act))
        .expect("the net inside")
}

fn landed(firing: &Firing) -> bool {
    firing.outcome().is_some_and(Outcome::landed)
}

/// Every two of [`HELD`]: one whose function returns before a landing
/// begins, and one whose function returns while it goes on.
fn pairs() -> impl Iterator<Item = (usize, usize)> {
    let all = 0..HELD.len();
    all.clone()
        .flat_map(move |before| all.clone().map(move |during| (before, during)))
        .filter(|(before, during)| before != during)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Call {
    FireNamed,
    FireAny,
    Step,
    Launch,
    Wait,
    CatchUp,
    CatchUpDeep,
    CancelNamed,
}

/// Of two functions in any two nets of the tree, the one that returned
/// before a call began lands in it, and the one that returned as the call
/// landed the first is landed by the next call.
#[test]
fn a_function_that_returns_while_a_call_lands_is_landed_by_the_next_landing() {
    for call in [
        Call::FireNamed,
        Call::FireAny,
        Call::Step,
        Call::Launch,
        Call::Wait,
        Call::CatchUp,
        Call::CatchUpDeep,
        Call::CancelNamed,
    ] {
        for (before, during) in pairs() {
            let mut tree = tree(Clock::real());
            let case = format!("{call:?}, {:?} then {:?}", HELD[before], HELD[during]);
            let other = transition(&tree.net, "Other");
            let approve = transition(&tree.net, "Approve");
            let reserved = tree.net.fire(approve).unwrap().expect("named");
            tree.returns(before);
            tree.returns_as_lands(during, before);
            tree.told.take();
            let net = &mut tree.net;
            match call {
                Call::FireNamed => drop(net.fire(other).unwrap()),
                Call::FireAny => drop(net.fire(None).unwrap()),
                Call::Step => drop(net.step().unwrap()),
                Call::Launch => drop(net.launch(approve, Value::None).unwrap()),
                Call::Wait => drop(net.wait(std::slice::from_ref(&reserved)).unwrap()),
                Call::CatchUp => drop(net.catch_up().unwrap()),
                Call::CatchUpDeep => drop(net.catch_up_deep().unwrap()),
                Call::CancelNamed => drop(net.cancel(approve).unwrap()),
            }
            assert!(landed(&tree.firings[before]), "{case}");
            assert!(tree.firings[during].outcome().is_none(), "{case}");
            tree.net.catch_up().unwrap();
            assert!(landed(&tree.firings[during]), "{case}");
            let of = [HELD[before].0, HELD[during].0];
            let mut order = tree.told.of("landed");
            order.retain(|name| of.contains(&name.as_str()));
            assert_eq!(order, of, "{case}");
        }
    }
}

/// So too in a run, whose first round begins with the landing. A concurrent
/// round launches `Other` before it lands again; a sequential one lands
/// again as its fire begins, before it chooses.
#[test]
fn a_round_leaves_a_function_that_returns_as_it_lands_to_the_next_landing() {
    for mode in [Mode::Concurrent, Mode::Sequential] {
        for (before, during) in pairs() {
            let mut tree = tree(Clock::real());
            let case = format!("{mode:?}, {:?} then {:?}", HELD[before], HELD[during]);
            // The rest are out of the way.
            for at in (0..HELD.len()).filter(|at| ![before, during].contains(at)) {
                tree.returns(at);
            }
            tree.net.catch_up().unwrap();
            tree.returns(before);
            tree.returns_as_lands(during, before);
            tree.told.take();
            patiently("the run", &mut tree.net, move |net| {
                drivers::run(net, mode, Limits::default())
            })
            .unwrap();
            let told = &tree.told;
            let first = told.at(&format!("landed {}", HELD[before].0));
            let other = told.at("launched Other");
            let second = told.at(&format!("landed {}", HELD[during].0));
            assert!(first < second && first < other, "{case}");
            if mode == Mode::Concurrent {
                assert!(other < second, "{case}: {:?}", told.list());
            }
        }
    }
}

/// A cancel of all in flight lands what had returned as it began, and
/// cancels the rest, a function that returned as it landed among them.
#[test]
fn a_cancel_of_all_in_flight_cancels_what_returns_while_it_lands() {
    for (before, during) in pairs() {
        let mut tree = tree(Clock::real());
        let case = format!("{:?} then {:?}", HELD[before], HELD[during]);
        tree.returns(before);
        tree.returns_as_lands(during, before);
        assert_eq!(tree.net.cancel_in_flight().len(), HELD.len(), "{case}");
        assert!(landed(&tree.firings[before]), "{case}");
        let ended = tree.firings[during].outcome().and_then(Outcome::failure);
        let kind = ended.map(|failed| failed.kind);
        assert_eq!(kind, Some(FailureKind::Cancelled), "{case}");
    }
}

/// A call that itself fails lands, of what it launched, what had returned
/// as it began to: the second returns as the first lands, and is left to
/// the next call.
#[test]
fn a_call_that_fails_lands_only_what_had_returned_as_it_failed() {
    let gates = [Gate::new(), Gate::new()];
    let returns: Arc<Mutex<Option<Returns>>> = Arc::default();
    let mut b = NetBuilder::new();
    let parcels = b.place::<usize>("Parcels");
    let shipped = b.place::<usize>("Shipped");
    b.seed(parcels, [0, 1, 2]);
    let (held, first, heard) = (gates.clone(), gates[0].clone(), Arc::clone(&returns));
    let ship = b
        .transition(
            "Ship",
            (TakeArc::new(parcels).named("parcel"),),
            (shipped.named("shipped").passing_on("parcel"),),
            move |parcel: Lent<usize>| {
                held[*parcel].pass();
                (parcel.pass_on(),)
            },
        )
        .auto_concurrency(3)
        // Asked of the third once the step has launched two.
        .guard(Guard::function(
            "guard",
            ("parcel",),
            move |parcel: &usize| {
                if *parcel == 2 {
                    first.open();
                    let returns = heard.lock().unwrap_or_else(PoisonError::into_inner);
                    returns.as_ref().expect("told of").next(1);
                    panic!("the guard fails");
                }
                true
            },
        ))
        .id();
    let mut net = b.build().unwrap();
    let hears = Returns::of(&mut net);
    *returns.lock().unwrap() = Some(hears.clone());
    let told = Told::by(&mut net);
    once_told(&mut net, "landed Ship", move || {
        gates[1].open();
        hears.next(1);
    });
    let failed = catch_unwind(AssertUnwindSafe(|| net.step()));
    assert!(!matches!(failed, Ok(Ok(_))), "the step fails");
    let shipped = |net: &Net| -> Vec<usize> {
        let tokens = net.tokens(shipped.id());
        tokens
            .map(|(id, _)| *net.token(shipped.id(), id).expect("its value"))
            .collect()
    };
    assert_eq!(
        told.take(),
        ["launched Ship", "launched Ship", "landed Ship"]
    );
    assert_eq!(shipped(&net), [0]);
    net.switch_off(ship).unwrap();
    net.catch_up().unwrap();
    assert_eq!(shipped(&net), [0, 1]);
}

// ----- out of time, and abandoned ----------------------------------------------

/// A function that returns as a landing goes on, in time, is left to the
/// next landing though its limit has passed as the landing comes to it, and
/// lands there. One that returns late has run out of time, and the same
/// landing fails it, as it fails every firing out of time.
#[test]
fn a_function_that_returns_late_while_the_landing_goes_on_fails_by_its_limit_in_that_landing() {
    for late in [false, true] {
        for (before, during) in pairs() {
            let case = format!("late {late}, {:?} then {:?}", HELD[before], HELD[during]);
            let hand = ManualTime::new(SystemTime::UNIX_EPOCH + HOUR);
            let mut tree = tree(Clock::real().source(hand.clone()));
            tree.returns(before);
            let (gate, returns) = (tree.gates[during].clone(), tree.returns.clone());
            let words = format!("landed {}", HELD[before].0);
            once_told(&mut tree.net, &words, move || {
                if late {
                    hand.move_on(HOUR);
                }
                gate.open();
                returns.next(1);
                if !late {
                    hand.move_on(HOUR);
                }
            });
            tree.net.catch_up().unwrap();
            // What is out of time fails where the landing has yet to come.
            let to_come = HELD[during].1 == HELD[before].1 || during > before;
            let ended = tree.firings[during].outcome().is_some();
            assert_eq!(ended, late && to_come, "{case}");
            tree.net.catch_up().unwrap();
            let outcome = tree.firings[during].outcome().expect("it has ended");
            let kind = outcome.failure().map(|failed| failed.kind);
            assert_eq!(kind, late.then_some(FailureKind::TimedOut), "{case}");
        }
    }
}

/// The return of a function the engine abandoned is told by a landing that
/// began once it had returned.
#[test]
fn the_return_of_an_abandoned_function_while_a_landing_goes_on_is_told_by_the_next() {
    for (before, during) in pairs() {
        let mut tree = tree(Clock::real());
        let case = format!("{:?} then {:?}", HELD[before], HELD[during]);
        // A net's cancel ends what is in the nets inside it too.
        let below = |at: usize| HELD[at].1.starts_with(HELD[during].1);
        if below(before) {
            continue;
        }
        inside(&mut tree.net, HELD[during].1, Net::cancel_in_flight);
        tree.returns(before);
        tree.returns_as_lands(during, before);
        tree.told.take();
        tree.net.catch_up().unwrap();
        assert_eq!(
            tree.told.take(),
            [format!("landed {}", HELD[before].0)],
            "{case}"
        );
        tree.net.catch_up().unwrap();
        assert_eq!(
            tree.told.take(),
            [format!("returned {}", HELD[during].0)],
            "{case}"
        );
    }
}

/// So too in the net that lands two others: `Late`, abandoned at its limit,
/// returns as the first of them lands.
#[test]
fn a_net_that_lands_several_tells_no_return_that_comes_as_it_lands_the_first() {
    let hand = ManualTime::new(SystemTime::UNIX_EPOCH + HOUR);
    let gates = [Gate::new(), Gate::new(), Gate::new()];
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    for ((name, limit), gate) in [("Late", 1), ("One", 2), ("Two", 2)].iter().zip(&gates) {
        let gate = gate.clone();
        does(&mut b, name, 1, move || gate.pass()).real_time_limit(HOUR * *limit);
    }
    let mut net = b.build().unwrap();
    let returns = Returns::of(&mut net);
    assert_eq!(net.step().unwrap().len(), 3);
    gates.iter().for_each(|gate| gate.arrivals(1));
    hand.move_on(HOUR);
    net.catch_up().unwrap();
    assert_eq!(net.abandoned().len(), 1, "Late runs on");
    let told = Told::by(&mut net);
    let [late, one, two] = gates;
    one.open();
    two.open();
    returns.next(2);
    once_told(&mut net, "landed One", move || {
        late.open();
        returns.next(1);
    });
    net.catch_up().unwrap();
    assert_eq!(told.take(), ["landed One", "landed Two"]);
    net.catch_up().unwrap();
    assert_eq!(told.take(), ["returned Late"]);
}

/// A net that leaves its tree, a function abandoned in it still running,
/// lands by itself from then on, and tells the return as it lands.
#[test]
fn a_net_that_left_its_tree_tells_the_return_of_a_function_abandoned_before() {
    let mut tree = tree(Clock::real());
    // Others of the tree return first.
    tree.returns(0);
    tree.returns(1);
    inside(&mut tree.net, HELD[4].1, Net::cancel_in_flight);
    let place = tree.net.place_ref::<Net>("Bs").expect("a place of nets");
    let mut alone = tree.net.take(place, 1).pop().expect("the net inside");
    let told = Told::by(&mut alone);
    alone.catch_up().unwrap();
    assert!(told.take().is_empty(), "it still runs");
    tree.returns(4);
    alone.catch_up().unwrap();
    assert_eq!(told.take(), ["returned B"]);
}

// ----- the study's nets --------------------------------------------------------

/// `Quick`, `Own` and, in a net inside, `WA`, each on a thread: `Own` and
/// `WA` return as `Quick` lands. They land in one order, `Quick`, `Own`,
/// `WA`, in calls and in a run, a net before the nets inside it.
#[test]
fn a_run_lands_what_returns_as_its_round_begins_at_its_next_landing_a_net_before_those_inside() {
    for run in [None, Some(Mode::Concurrent), Some(Mode::Sequential)] {
        let (quick, rest) = (Gate::new(), Gate::new());
        let mut a = NetBuilder::new();
        let gate = rest.clone();
        does(&mut a, "WA", 1, move || gate.pass());
        let mut b = NetBuilder::new();
        for (name, gate) in [("Own", &rest), ("Quick", &quick)] {
            let gate = gate.clone();
            does(&mut b, name, 1, move || gate.pass());
        }
        let ring = b.place_nested::<Net>("Ring A");
        b.stepping(ring, Stepping::TakeTurns);
        b.seed(ring, [a.build().unwrap()]);
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);
        let told = Told::by(&mut net);
        for name in ["Own", "Quick"] {
            net.fire(transition(&net, name)).unwrap();
        }
        inside(&mut net, &["Ring A"], |net| {
            net.fire(transition(net, "WA")).unwrap();
        });
        quick.open();
        returns.next(1);
        once_told(&mut net, "landed Quick", move || {
            rest.open();
            returns.next(2);
        });
        if let Some(mode) = run {
            patiently("the run", &mut net, move |net| {
                drivers::run(net, mode, Limits::default())
            })
            .unwrap();
        } else {
            net.catch_up().unwrap();
            assert_eq!(told.of("landed"), ["Quick"]);
            net.catch_up().unwrap();
        }
        assert_eq!(told.of("landed"), ["Quick", "Own", "WA"], "{run:?}");
    }
}

/// `Own` and, in a net inside, `WA` have two tokens each and fire one at a
/// time. `WA` returns as `Own` lands, in the landing that a round, or a
/// fire that names no transition, begins with. `WA` lands after the launch,
/// so `Own` gets it.
#[test]
fn what_returns_as_a_round_begins_makes_way_for_no_launch_of_that_round() {
    for run in [true, false] {
        let (own, inner) = (Gate::new(), Gate::new());
        let mut a = NetBuilder::new();
        let gate = inner.clone();
        does(&mut a, "WA", 2, move || gate.pass());
        let mut b = NetBuilder::new();
        does(&mut b, "Begin", 1, || {}).inline();
        let gate = own.clone();
        does(&mut b, "Own", 2, move || gate.pass());
        let ring = b.place_nested::<Net>("Ring A");
        b.stepping(ring, Stepping::TakeTurns);
        b.seed(ring, [a.build().unwrap()]);
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);
        let told = Told::by(&mut net);
        // `Own` returns as the step or the round that launched it lands
        // `Begin`, so that the next landing begins with it.
        let hears = returns.clone();
        once_told(&mut net, "landed Begin", move || {
            own.open();
            hears.next(1);
        });
        let gate = inner.clone();
        once_told(&mut net, "landed Own", move || {
            gate.open();
            returns.next(1);
        });
        if run {
            let limits = Limits {
                stop_after_n_firings: Some(4),
                ..Limits::default()
            };
            patiently("the run", &mut net, move |net| {
                let _ = drivers::run(net, Mode::Concurrent, limits);
            });
        } else {
            inside(&mut net, &["Ring A"], |net| {
                net.fire(transition(net, "WA")).unwrap();
            });
            net.step().unwrap();
            assert_eq!(told.of("landed"), ["Begin"]);
            let fired = net.fire_with(None, Launch::default()).unwrap();
            assert!(fired.is_some(), "one launches");
            assert_eq!(told.of("landed"), ["Begin", "Own"]);
        }
        let mut launched = told.of("launched");
        assert_eq!(launched.split_off(3), ["Own"], "run {run}");
        launched.sort_unstable();
        assert_eq!(launched, ["Begin", "Own", "WA"], "run {run}");
    }
}
