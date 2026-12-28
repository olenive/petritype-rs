//! How a round of a concurrent run goes through the nets inside its net
//! (`rules/firing.md` 4 and `rules/nets-inside-nets.md` 23): what each net
//! lands, and in which order.
//!
//! In each net here the one transition is named after the net, and takes a
//! token from `In`. No test waits by time: a function on a thread waits at a
//! gate, and a function or an observer waits until it is told of a return.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, DriverError, Limits, Mode, RunSummary};
use petritype::{
    Clock, Event, InhibitorArc, Lent, ManualTime, Net, NetBuilder, PlaceId, Stepping, TakeArc,
    Timing, TransitionBuilder, TransitionId,
};

use crate::support;
use support::gate::{Gate, PATIENCE, patiently};

const HOUR: Duration = Duration::from_secs(3_600);

/// What an observer of the net run was told: `launched A`, `landed A`,
/// `failed A`, in order, whichever net `A` is in.
#[derive(Clone, Default)]
struct Told(Arc<Mutex<Vec<String>>>);

impl Told {
    /// All that `net` tells from now on.
    fn by(net: &mut Net) -> Told {
        let told = Told::default();
        let tells = told.clone();
        net.observe(move |event, _, inside| {
            let (what, transition) = match event {
                Event::Launched { transition, .. } => ("launched", transition),
                Event::Landed { transition, .. } => ("landed", transition),
                Event::Failed { transition, .. } => ("failed", transition),
                Event::TryFailed { transition, .. } => ("try failed", transition),
                Event::TryLaunched { transition, .. } => ("tried again", transition),
                _ => return,
            };
            let name = named(inside, *transition);
            tells.list().push(format!("{what} {name}"));
        });
        told
    }

    fn list(&self) -> std::sync::MutexGuard<'_, Vec<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What was told so far of `what`, `"landed"` say, of the transitions
    /// `of`: their names, in order.
    fn of(&self, what: &str, of: &[&str]) -> Vec<String> {
        let told = self.list();
        let names = told.iter().filter_map(|each| {
            let (did, name) = each.rsplit_once(' ')?;
            (did == what && of.contains(&name)).then(|| name.to_owned())
        });
        names.collect()
    }
}

/// The name of `transition`, of `net`.
fn named(net: &Net, transition: TransitionId) -> &str {
    let found = net.transitions().find(|(id, _)| *id == transition);
    found.expect("a transition of the net").1.name
}

/// A transition `name` of `b`, which takes from a place of its own, seeded
/// with `tokens`, and does `act`.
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

/// A net whose one transition is `name`.
fn net_of(name: &str, tokens: u32, inline: bool, act: impl Fn() + Send + Sync + 'static) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let mut transition = does(&mut b, name, tokens, act);
    if inline {
        transition.inline();
    }
    b.build().unwrap()
}

/// `inner` in a place of its own of `b`, `name`, under `stepping`.
fn holds(b: &mut NetBuilder, name: &str, stepping: Stepping, inner: Net) -> PlaceId {
    let place = b.place_nested::<Net>(name);
    b.stepping(place, stepping);
    b.seed(place, [inner]);
    place.id()
}

/// Puts a token in `In name`, of the net in `place`, or of `net` itself.
fn feed(net: &mut Net, place: Option<PlaceId>, name: &str) {
    let put = |net: &mut Net| {
        let from = net.place_ref::<u32>(&format!("In {name}")).unwrap();
        net.put(from, 9);
    };
    match place {
        None => put(net),
        Some(place) => {
            let token = net.tokens(place).next().expect("the net inside").0;
            net.nested_scope(place, token, |nets| put(&mut *nets[0].1))
                .unwrap();
        }
    }
}

fn run(net: &mut Net) -> Result<RunSummary, DriverError> {
    patiently("the run", net, |net| {
        drivers::run(net, Mode::Concurrent, Limits::default())
    })
}

// ----- the order of landing ---------------------------------------------------

/// The returns the net tells of, each function's one.
#[derive(Clone)]
struct Returns(Arc<Mutex<Receiver<()>>>);

impl Returns {
    /// Waits for the next `calls`.
    fn next(&self, calls: usize) {
        let returns = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        for _ in 0..calls {
            returns.recv_timeout(PATIENCE).expect("a function returns");
        }
    }

    /// Lets go of those told so far.
    fn forget(&self) {
        let returns = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        returns.try_iter().for_each(drop);
    }
}

/// When the functions a round launched return.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Home {
    /// While the round that launched them still launches.
    AsTheRoundLaunches,
    /// After it has landed what it lands: the next round begins with them.
    AsTheNextRoundBegins,
    /// After a failure has ended the run, which lands what is in flight.
    AsTheRunEnds,
    /// Never: they are out of time as a failure ends the run.
    Never,
}

/// The nets inside, in the order they launch, and then the net around.
const LAUNCHED: [&str; 4] = ["A", "B", "C", "Own"];

/// The same, in the order they land.
const LANDED: [&str; 4] = ["Own", "A", "B", "C"];

/// `A`, `B` and `C`, each in a net inside, are launched before `Own`, in the
/// net around them, and all have ended by the time the first lands. `Own`
/// lands first: a net before the nets inside it, whenever they returned.
#[test]
fn firings_land_net_by_net_whenever_their_functions_return() {
    for home in [
        Home::AsTheRoundLaunches,
        Home::AsTheNextRoundBegins,
        Home::AsTheRunEnds,
        Home::Never,
    ] {
        // What the run lands as it ends it keeps in no order of its own.
        for _ in 0..4 {
            lands_net_by_net(home);
        }
    }
}

fn lands_net_by_net(home: Home) {
    let hand = ManualTime::new(SystemTime::UNIX_EPOCH);
    let gate = Gate::new();
    let (returned, returns) = mpsc::channel();
    let returns = Returns(Arc::new(Mutex::new(returns)));

    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::real().source(hand.clone()));
    let held = gate.clone();
    does(&mut b, "Own", 0, move || held.pass()).real_time_limit(HOUR);
    // `First` fires alone before the run, so that the nets after it have the
    // next turns, then `Own`, and `First` itself the last of the round.
    let (opens, waits, fired) = (gate.clone(), returns.clone(), AtomicBool::new(false));
    let first = net_of("First", 1, true, move || {
        if fired.swap(true, Ordering::SeqCst) {
            opens.open();
            waits.next(LAUNCHED.len());
        }
    });
    let firsts = holds(&mut b, "Firsts", Stepping::TakeTurns, first);
    let inside = ["A", "B", "C"].map(|name| {
        let mut inner = NetBuilder::new();
        inner.exposed();
        let held = gate.clone();
        does(&mut inner, name, 0, move || held.pass()).real_time_limit(HOUR);
        let place = format!("{name}s");
        let place = holds(&mut b, &place, Stepping::TakeTurns, inner.build().unwrap());
        (name, place)
    });
    let fails = matches!(home, Home::AsTheRunEnds | Home::Never);
    let last = net_of("Last", 0, true, move || assert!(!fails, "it fails"));
    let last = holds(&mut b, "Lasts", Stepping::TakeTurns, last);
    let mut net = b.build().unwrap();

    net.fire(None).unwrap().expect("First");
    net.wake_on_return(move || {
        let _ = returned.send(());
    });
    feed(&mut net, None, "Own");
    for (name, place) in inside {
        feed(&mut net, Some(place), name);
    }
    if home == Home::AsTheRoundLaunches {
        feed(&mut net, Some(firsts), "First");
    } else {
        feed(&mut net, Some(last), "Last");
    }
    let told = Told::by(&mut net);
    let (opens, waits) = (gate.clone(), returns.clone());
    net.observe(move |event, _, inside| {
        let transition = match event {
            Event::Landed { transition, .. } | Event::Failed { transition, .. } => transition,
            _ => return,
        };
        if named(inside, *transition) != "Last" {
            return;
        }
        if home == Home::Never {
            opens.arrivals(LAUNCHED.len());
            hand.move_on(HOUR);
        } else {
            waits.forget();
            opens.open();
            waits.next(LAUNCHED.len());
        }
    });

    let ran = run(&mut net);
    gate.open();
    assert_eq!(ran.is_err(), fails, "{home:?}: {ran:?}");
    assert_eq!(told.of("launched", &LAUNCHED), LAUNCHED, "{home:?}");
    let how = if home == Home::Never {
        "failed"
    } else {
        "landed"
    };
    assert_eq!(told.of(how, &LAUNCHED), LANDED, "{home:?}");
}

/// Inline firings whose first tries fail are tried again at once, in the
/// order those tries ended: net by net.
#[test]
fn inline_firings_are_tried_again_net_by_net() {
    for _ in 0..4 {
        let declines = || {
            let declined = AtomicBool::new(false);
            move || assert!(declined.swap(true, Ordering::SeqCst), "declined once")
        };
        let mut b = NetBuilder::new();
        b.exposed();
        does(&mut b, "Own", 0, declines())
            .inline()
            .tries(2)
            .wait_between_tries(Timing::after(Duration::ZERO));
        holds(
            &mut b,
            "Firsts",
            Stepping::TakeTurns,
            net_of("First", 1, true, || {}),
        );
        let inside = ["A", "B", "C"].map(|name| {
            let mut inner = NetBuilder::new();
            inner.exposed();
            does(&mut inner, name, 0, declines())
                .inline()
                .tries(2)
                .wait_between_tries(Timing::after(Duration::ZERO));
            let place = format!("{name}s");
            let place = holds(&mut b, &place, Stepping::TakeTurns, inner.build().unwrap());
            (name, place)
        });
        let mut net = b.build().unwrap();
        net.fire(None).unwrap().expect("First");
        feed(&mut net, None, "Own");
        for (name, place) in inside {
            feed(&mut net, Some(place), name);
        }
        let told = Told::by(&mut net);
        run(&mut net).unwrap();
        assert_eq!(told.of("launched", &LAUNCHED), LAUNCHED);
        assert_eq!(told.of("tried again", &LAUNCHED), LANDED);
        assert_eq!(told.of("landed", &LAUNCHED), LANDED);
    }
}

// ----- between the launches of a round ----------------------------------------

/// `Late` runs out of its real-time limit as `First` launches, in the net
/// around or in a net inside that the round comes to next, with a try left
/// or not. It fails once the round has launched `Second`, which can launch
/// only on the next way round the nets, and `Third`, in the net after it.
#[test]
fn nothing_fails_between_the_launches_of_a_round() {
    for inside in [false, true] {
        for tries in [1, 2] {
            let case = format!("in a net inside {inside}, tries {tries}");
            let hand = ManualTime::new(SystemTime::UNIX_EPOCH);
            let gate = Gate::new();
            let late = |b: &mut NetBuilder| {
                let held = gate.clone();
                let mut late = does(b, "Late", 1, move || held.pass());
                late.real_time_limit(HOUR);
                if tries > 1 {
                    late.tries(tries).wait_between_tries(Timing::after(HOUR));
                }
            };
            let mut b = NetBuilder::new();
            b.exposed();
            b.clock(Clock::real().source(hand.clone()));
            if !inside {
                late(&mut b);
            }
            let begun = gate.clone();
            let mut two = NetBuilder::new();
            let [before, from] = ["Ones", "Twos"].map(|name| two.place::<u32>(name));
            two.seed(before, [1]);
            two.seed(from, [1]);
            two.transition(
                "First",
                (TakeArc::new(before).named("x"),),
                (),
                move |_: Lent<u32>| {
                    begun.arrivals(1);
                    hand.move_on(HOUR);
                },
            )
            .real_time_limit(2 * HOUR)
            .inline();
            two.transition(
                "Second",
                (TakeArc::new(from).named("x"),),
                (),
                |_: Lent<u32>| {},
            )
            .inhibitor(InhibitorArc::new(before).named("ones"))
            .inline();
            let two = two.build().unwrap();
            holds(&mut b, "Twos", Stepping::TakeTurns, two);
            let mut inner = NetBuilder::new();
            inner.exposed();
            if inside {
                late(&mut inner);
            }
            let inner = holds(&mut b, "Lates", Stepping::TakeTurns, inner.build().unwrap());
            let third = net_of("Third", 1, true, || {});
            holds(&mut b, "Thirds", Stepping::TakeTurns, third);
            let mut net = b.build().unwrap();
            let told = Told::by(&mut net);
            if inside {
                let token = net.tokens(inner).next().unwrap().0;
                net.nested_scope(inner, token, |nets| nets[0].1.fire(None).unwrap())
                    .unwrap()
                    .expect("Late");
            }

            let ran = run(&mut net);
            gate.open();
            assert!(ran.is_err(), "{case}: {ran:?}");
            let ends = if tries == 1 { "failed" } else { "try failed" };
            let mut expected = vec![
                "launched Late".to_owned(),
                "launched First".to_owned(),
                "launched Third".to_owned(),
                "launched Second".to_owned(),
                "landed First".to_owned(),
                "landed Second".to_owned(),
            ];
            let lands = if inside { expected.len() } else { 4 };
            expected.insert(lands, format!("{ends} Late"));
            expected.push("landed Third".to_owned());
            assert_eq!(*told.list(), expected, "{case}");
        }
    }
}

/// A try due launches before anything new: `Late` runs out of its
/// real-time limit as `Again`'s lands, a try left, and its function runs
/// on. So the round launches nothing new, `New` among it, and the run ends.
#[test]
fn a_round_launches_nothing_new_once_a_try_due_left_a_function_abandoned() {
    let hand = ManualTime::new(SystemTime::UNIX_EPOCH);
    let gate = Gate::new();
    let mut b = NetBuilder::new();
    b.clock(Clock::real().source(hand.clone()));
    let held = gate.clone();
    does(&mut b, "Late", 1, move || held.pass())
        .real_time_limit(HOUR)
        .tries(2)
        .wait_between_tries(Timing::after(HOUR));
    let [from, made] = ["Asked", "Made"].map(|name| b.place::<u32>(name));
    b.seed(from, [1]);
    let (moves, declined) = (hand.clone(), AtomicBool::new(false));
    b.transition(
        "Again",
        (TakeArc::new(from).named("x"),),
        (made.named("made"),),
        move |_: Lent<u32>| {
            assert!(declined.swap(true, Ordering::SeqCst), "declined once");
            moves.move_on(HOUR);
            (1_u32,)
        },
    )
    .inline()
    .real_time_limit(2 * HOUR)
    .tries(2)
    .wait_between_tries(Timing::after(Duration::from_secs(60)));
    b.transition(
        "New",
        (TakeArc::new(made).named("x"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline();
    let mut net = b.build().unwrap();
    let told = Told::by(&mut net);
    for name in ["Late", "Again"] {
        let transition = net.transition_named(name).unwrap();
        net.fire(transition).unwrap().expect("named");
    }
    gate.arrivals(1);
    hand.move_on(Duration::from_secs(60));

    let ran = run(&mut net);
    gate.open();
    assert!(
        matches!(&ran, Err(DriverError::FunctionStillRunning { .. })),
        "{ran:?}"
    );
    assert_eq!(told.of("tried again", &["Again"]), ["Again"]);
    assert_eq!(told.of("try failed", &["Late"]), ["Late"]);
    assert_eq!(told.of("launched", &["New"]), [""; 0]);
}
