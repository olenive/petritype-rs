//! A launch that fails before a firing is launched or reserved leaves every
//! record of turns where it was: the round of each net it passed through, and
//! the round robin of the net whose transition was to launch among its own
//! transitions (`rules/nets-inside-nets.md` 23).
//!
//! `Yard` holds the vans `Van 1` and `Van 2`, and `Van 1` holds `Cabin`. Each
//! net has two transitions, chosen by round robin. In one of the nets a
//! designer's function, a copy or a thread fails for one call. What launches
//! after that call is what launches in the same yard where nothing failed.
//! Python's test has the same name, with `test_` before it.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, DriverError, Limits, Mode};
use petritype::priority::{Offered, Selector};
use petritype::{
    BindingFunction, Candidates, Clock, Counts, Event, Filter, Guard, Launch, Lent, Loan, Nested,
    Net, NetBuilder, NetError, NetId, Param, Priority, TakeArc, TieBreak, Timing,
};

use crate::support;
use support::executors::{ByHand, Pool};

/// More than any net here fires.
const MANY: usize = 12;
const FIRES: usize = 16;

/// 2026-12-30T09:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_798_621_200)
}

/// What fails in one net, for one call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fails {
    /// The copy of the parameter that the transition function is handed.
    Parameter,
    /// `Nested::nets_mut` of the token taken, as the firing marks its nets.
    NetsMut,
    /// The same, for a firing that is reserved.
    NetsMutOfAReservation,
    /// `Nested::nets` of the token.
    Nets,
    Guard,
    Filter,
    Priority,
    BindingFunction,
    Timing,
    Selector,
    SelectorDeclines,
    SelectorAnswersNoneOffered,
    /// The system refuses a thread, with none in use.
    Thread,
    /// No executor for an async function.
    Executor,
    /// The call waits for an async function whose executor runs on its thread.
    Wait,
    /// A run whose fuse is spent.
    Fuse,
}

const FAILS: [Fails; 16] = [
    Fails::Parameter,
    Fails::NetsMut,
    Fails::NetsMutOfAReservation,
    Fails::Nets,
    Fails::Guard,
    Fails::Filter,
    Fails::Priority,
    Fails::BindingFunction,
    Fails::Timing,
    Fails::Selector,
    Fails::SelectorDeclines,
    Fails::SelectorAnswersNoneOffered,
    Fails::Thread,
    Fails::Executor,
    Fails::Wait,
    Fails::Fuse,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Fire,
    Step,
    SequentialRun,
    ConcurrentRun,
}

const WAYS: [Way; 4] = [Way::Fire, Way::Step, Way::SequentialRun, Way::ConcurrentRun];

/// Whether `fails` can fail a call made in this way.
fn can_fail(fails: Fails, way: Way) -> bool {
    match fails {
        Fails::Fuse => matches!(way, Way::SequentialRun | Way::ConcurrentRun),
        // A concurrent run hires threads of its own.
        Fails::Thread => way != Way::ConcurrentRun,
        Fails::Wait => way == Way::Fire,
        _ => true,
    }
}

/// What can fail in a net, and whether it does now.
#[derive(Debug, Clone)]
struct Breaks {
    fails: Fails,
    broken: Arc<AtomicBool>,
}

impl Breaks {
    fn new(fails: Fails) -> Breaks {
        let broken = Arc::default();
        Breaks { fails, broken }
    }

    fn now(&self, fails: Fails) -> bool {
        self.fails == fails && self.broken.load(Ordering::SeqCst)
    }

    /// Panics where `fails` is what is broken now.
    fn ask(&self, fails: Fails) {
        assert!(!self.now(fails), "it is broken");
    }
}

/// A token that carries no net.
#[derive(Debug)]
struct Crate(Breaks);

impl Nested for Crate {
    fn nets(&self) -> Vec<(&str, &Net)> {
        self.0.ask(Fails::Nets);
        Vec::new()
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        self.0.ask(Fails::NetsMut);
        self.0.ask(Fails::NetsMutOfAReservation);
        Vec::new()
    }
}

/// A parameter whose copy fails while it is broken.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Limit {
    #[cfg_attr(feature = "serde", serde(skip))]
    breaks: Option<Breaks>,
}

impl Clone for Limit {
    fn clone(&self) -> Limit {
        if let Some(breaks) = &self.breaks {
            breaks.ask(Fails::Parameter);
        }
        Limit {
            breaks: self.breaks.clone(),
        }
    }
}

/// A closure as a binding function of one arc of one token and a parameter.
fn deciding<F>(f: F) -> F
where
    F: for<'a> Fn(Candidates<'a, Crate>, &u32) -> Option<(Vec<&'a Crate>,)>,
{
    f
}

/// A net whose `name A` and `name B` each take a crate, and which holds `nets`.
/// Each designer's function reads the parameter `setting`, so that setting
/// that has it asked again.
fn built(name: &str, breaks: &Breaks, nets: Vec<Net>) -> Net {
    let fails = breaks.fails;
    let mut b = NetBuilder::new();
    b.exposed().tie_break(TieBreak::RoundRobin);
    b.clock(Clock::simulated(nine()));
    b.param("setting", 0_u32);
    let limit = Limit {
        breaks: Some(breaks.clone()),
    };
    b.param("limit", limit);
    let crates = b.place_nested::<Crate>("Crates");
    b.seed(crates, (0..MANY).map(|_| Crate(breaks.clone())));
    let inside = b.place_nested::<Net>("Inside");
    b.seed(inside, nets);
    if matches!(
        fails,
        Fails::Selector | Fails::SelectorDeclines | Fails::SelectorAnswersNoneOffered
    ) {
        let key = b.place::<()>("Key");
        let lock_up = b.transition(
            "Lock up",
            (TakeArc::new(key).named("key"),),
            (),
            |_: Lent<()>| {},
        );
        let lock_up = Some(lock_up.id());
        let breaks = breaks.clone();
        b.selector(Selector::function(
            "first",
            ("setting",),
            move |offered: &[Offered], _: &u32| {
                breaks.ask(Fails::Selector);
                if breaks.now(Fails::SelectorDeclines) {
                    return None;
                }
                if breaks.now(Fails::SelectorAnswersNoneOffered) {
                    // `Lock up`, which is not enabled.
                    return lock_up;
                }
                offered.first().map(|each| each.transition)
            },
        ));
    }
    for which in ["A", "B"] {
        let named = format!("{name} {which}");
        let arc = || {
            let take = TakeArc::new(crates);
            if fails != Fails::Filter {
                return take.named("crate");
            }
            let breaks = breaks.clone();
            let fits = move |_: &Crate| {
                breaks.ask(Fails::Filter);
                true
            };
            take.filter(Filter::function(format!("fits {which}"), fits))
                .named("crate")
        };
        let limit = Param::<Limit>::named("limit");
        let mut transition = if matches!(fails, Fails::Executor | Fails::Wait) {
            b.transition_async(
                named,
                (arc(), limit),
                (),
                |_: Loan<Crate>, _: Limit| async {},
            )
        } else {
            b.transition(named, (arc(), limit), (), |_: Lent<Crate>, _: Limit| {})
        };
        let breaks = breaks.clone();
        match fails {
            Fails::Thread | Fails::Executor | Fails::Wait => {}
            _ => {
                transition.inline();
            }
        }
        match fails {
            Fails::NetsMutOfAReservation => {
                transition.waits_for_launch().auto_concurrency(MANY as u32);
            }
            Fails::Guard => {
                transition.guard(Guard::function(
                    format!("guards {which}"),
                    ("crate", "setting"),
                    move |_: &Crate, _: &u32| {
                        breaks.ask(Fails::Guard);
                        true
                    },
                ));
            }
            Fails::Priority => {
                transition.priority(Priority::function(
                    format!("ranks {which}"),
                    ("crate", "setting"),
                    move |_: &Crate, _: &u32| {
                        breaks.ask(Fails::Priority);
                        1.0
                    },
                ));
            }
            Fails::BindingFunction => {
                transition.binding_function(BindingFunction::function(
                    format!("binds {which}"),
                    ("crate", "setting"),
                    ("crate",),
                    deciding(move |crates: Candidates<'_, Crate>, _: &u32| {
                        breaks.ask(Fails::BindingFunction);
                        Some((vec![crates.first()?],))
                    }),
                ));
            }
            Fails::Timing => {
                transition.timing(Timing::function(
                    format!("times {which}"),
                    ("setting",),
                    move |start: SystemTime, _: &u32| {
                        breaks.ask(Fails::Timing);
                        Some(start)
                    },
                ));
            }
            _ => {}
        }
    }
    b.build().unwrap()
}

/// The yard, what breaks in one of its nets, that net's id, and what launches
/// or is reserved in it from now on, by its transition's name.
struct Yard {
    net: Net,
    breaks: Breaks,
    broken: NetId,
    heard: Arc<Mutex<Vec<String>>>,
}

const NETS: [&str; 3] = ["Yard", "Van 1", "Cabin"];

fn yard(fails: Fails, place: &str, pool: &Pool) -> Yard {
    let (breaks, whole) = (Breaks::new(fails), Breaks::new(fails));
    let of = |name: &str| if name == place { &breaks } else { &whole };
    let cabin = built("Cabin", of("Cabin"), Vec::new());
    let cabin_id = cabin.id();
    let van = built("Van 1", of("Van 1"), vec![cabin]);
    let van_id = van.id();
    let vans = vec![van, built("Van 2", of("Van 2"), Vec::new())];
    let mut net = built("Yard", of("Yard"), vans);
    net.set_spawner(pool.spawner()).unwrap();
    let heard: Arc<Mutex<Vec<String>>> = Arc::default();
    let hears = Arc::clone(&heard);
    net.observe(move |event, _, net| {
        if let Event::Reserved { transition, .. }
        | Event::Launched {
            transition,
            tokens: Some(_),
            ..
        } = event
        {
            let mut transitions = net.transitions();
            let (_, info) = transitions.find(|(id, _)| id == transition).unwrap();
            hears.lock().unwrap().push(info.name.to_owned());
        }
    });
    let broken = match place {
        "Yard" => net.id(),
        "Van 1" => van_id,
        _ => cabin_id,
    };
    Yard {
        net,
        breaks,
        broken,
        heard,
    }
}

impl Yard {
    fn fires(&mut self, count: usize) {
        for _ in 0..count {
            let fired = self.net.fire_with(None, Launch::WAIT).unwrap();
            fired.expect("each net has crates");
        }
    }

    fn heard(&self) -> Vec<String> {
        self.heard.lock().unwrap().clone()
    }

    fn at_the_broken<R>(&mut self, act: impl FnOnce(&mut Net) -> R) -> R {
        self.net.net_in_tree_scope(self.broken, act).unwrap()
    }

    fn counts(&self) -> [Counts; 2] {
        let broken = self.net.net_in_tree(self.broken).unwrap();
        [self.net.counts(), broken.net.counts()]
    }

    /// The call that fails, and the words it fails with.
    fn call(&mut self, way: Way, fails: Fails) -> String {
        let limits = Limits {
            error_after_n_firings: (fails == Fails::Fuse).then_some(0),
            ..Limits::default()
        };
        let launch = Launch {
            wait: fails == Fails::Wait,
            ..Launch::default()
        };

        let called = catch_unwind(AssertUnwindSafe(|| match way {
            Way::Fire => {
                let fired = self.net.fire_with(None, launch);
                fired
                    .map(drop)
                    .map_err(|failed: NetError| failed.to_string())
            }
            Way::Step => {
                let stepped = self.at_the_broken(Net::step);
                stepped.map(drop).map_err(|failed| failed.to_string())
            }
            Way::SequentialRun | Way::ConcurrentRun => {
                let mode = match way {
                    Way::SequentialRun => Mode::Sequential,
                    _ => Mode::Concurrent,
                };
                let ran = drivers::run(&mut self.net, mode, limits);
                ran.map(drop)
                    .map_err(|failed: DriverError| failed.to_string())
            }
        }));
        match called {
            Ok(Ok(())) => "the call succeeded".to_owned(),
            Ok(Err(words)) => words,
            Err(panic) => {
                let words = panic
                    .downcast_ref::<&str>()
                    .map(|words| (*words).to_owned());
                words
                    .or_else(|| panic.downcast_ref::<String>().cloned())
                    .expect("a panic with words")
            }
        }
    }
}

/// What the call that fails says of `fails`.
fn words(fails: Fails) -> &'static str {
    match fails {
        Fails::SelectorDeclines => "chose nothing",
        Fails::SelectorAnswersNoneOffered => "chose transition \"Lock up\"",
        Fails::Thread => "no threads here",
        Fails::Executor => "no spawner",
        Fails::Wait => "calling thread",
        Fails::Fuse => "about to launch",
        _ => "it is broken",
    }
}

/// The call comes when it is the turn of the net that breaks, in the round of
/// each net around it. The cases that went wrong are told together.
#[test]
fn a_launch_that_fails_before_it_takes_anything_takes_no_turn() {
    let pool = Pool::new(1);
    let by_hand = ByHand::new();
    let mut wrong = Vec::new();
    for fails in FAILS {
        for place in NETS {
            let mut untouched = yard(fails, place, &pool);
            untouched.fires(FIRES);
            let in_turn = untouched.heard();
            assert_eq!(in_turn.len(), FIRES);
            let before = (3..FIRES)
                .find(|&at| in_turn[at].starts_with(place))
                .expect("it has a turn");
            for way in WAYS.into_iter().filter(|&way| can_fail(fails, way)) {
                let case = format!("{fails:?} in {place}, {way:?}");
                let mut yard = yard(fails, place, &pool);
                yard.fires(before);
                // A timing is asked as what it reads changes, and a filter
                // about a token that it has not seen.
                if fails == Fails::Timing {
                    yard.breaks.broken.store(true, Ordering::SeqCst);
                }
                let another = Crate(yard.breaks.clone());
                yard.at_the_broken(|net| {
                    net.set_param("setting", 1_u32).unwrap();
                    let crates = net.place_ref::<Crate>("Crates").unwrap();
                    let (first, _) = net.tokens(crates.id()).next().unwrap();
                    net.replace(crates, first, another).unwrap();
                    if fails == Fails::Thread {
                        net.set_thread_starter(|_| Err(std::io::Error::other("no threads here")));
                    }
                });
                match fails {
                    Fails::Executor => yard.net.clear_spawner().unwrap(),
                    Fails::Wait => yard.net.set_spawner(by_hand.spawner()).unwrap(),
                    _ => {}
                }
                let counts = yard.counts();
                yard.breaks.broken.store(true, Ordering::SeqCst);
                let said = yard.call(way, fails);
                yard.breaks.broken.store(false, Ordering::SeqCst);
                assert!(said.contains(words(fails)), "{case}: {said}");
                // `Nested::nets` is asked again as the firing lands, which has
                // then launched and used the turn.
                let launched = yard.heard().len() - before;
                if fails != Fails::Nets || launched == 0 {
                    assert_eq!(yard.counts(), counts, "{case}: nothing launched");
                    assert_eq!(launched, 0, "{case}: nothing launched");
                }

                yard.at_the_broken(|net| {
                    net.set_thread_starter(|work| {
                        std::thread::spawn(work);
                        Ok(())
                    });
                });
                yard.net.set_spawner(pool.spawner()).unwrap();
                yard.fires(FIRES - before - launched);
                let heard = yard.heard();
                if heard != in_turn {
                    wrong.push(format!("{case}: {:?}", &heard[before..]));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "the turns go on as if the call had never been made, but not of\n{}",
        wrong.join("\n")
    );
}
