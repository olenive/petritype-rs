//! How a round of a concurrent run goes through the nets inside its net
//! (`rules/firing.md` 4 and `rules/nets-inside-nets.md` 23): what each net
//! lands, and in which order.
//!
//! In each net here the one transition is named after the net, and takes a
//! token from `In`. No test waits by time: a function on a thread waits at a
//! gate, and a function or an observer waits until it is told of a return.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, DriverError, Limits, Mode, RunSignal, RunSummary};
use petritype::{
    Clock, Event, InhibitorArc, Lent, ManualTime, Net, NetBuilder, PlaceId, Stepping, TakeArc,
    Timing, TransitionBuilder, TransitionId,
};

use crate::support;
use support::gate::{Deadline, Gate, PATIENCE, patiently};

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
    /// While it lands `Quick`, of the net around: they wait for the next
    /// round, `A` as well, though the round comes to its net after.
    AsTheRoundLands,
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
        Home::AsTheRoundLands,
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
    does(&mut b, "Quick", 0, || {}).inline();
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
    // What the observer below hears end.
    let ends = match home {
        Home::AsTheRoundLands => "Quick",
        _ => "Last",
    };
    match home {
        Home::AsTheRoundLaunches => feed(&mut net, Some(firsts), "First"),
        Home::AsTheRoundLands => feed(&mut net, None, "Quick"),
        _ => feed(&mut net, Some(last), "Last"),
    }
    let told = Told::by(&mut net);
    let (opens, waits) = (gate.clone(), returns.clone());
    net.observe(move |event, _, inside| {
        let transition = match event {
            Event::Landed { transition, .. } | Event::Failed { transition, .. } => transition,
            _ => return,
        };
        if named(inside, *transition) != ends {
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

// ----- which net launches when ------------------------------------------------

/// What the functions of a net's transition do.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Does {
    /// On a thread, they wait until the gate is open.
    Waits,
    /// They run as they launch, and the `n`th opens the gate.
    Opens(usize),
    /// They run as they launch.
    Nothing,
}

/// A transition of `b`, or of a net of its own.
#[derive(Clone, Copy)]
struct Part(&'static str, u32, Does);

impl Part {
    fn of(self, b: &mut NetBuilder, gate: &Gate) {
        let Part(name, tokens, what) = self;
        let (gate, fired) = (gate.clone(), AtomicUsize::new(0));
        let mut transition = does(b, name, tokens, move || {
            let nth = fired.fetch_add(1, Ordering::SeqCst) + 1;
            match what {
                Does::Waits => gate.pass(),
                Does::Opens(n) if n == nth => gate.open(),
                Does::Opens(_) | Does::Nothing => {}
            }
        });
        transition.real_time_limit(HOUR);
        if what != Does::Waits {
            transition.inline();
        }
    }
}

/// A net with the transitions `own`, and each of `inside` in a place of its
/// own, under its rule.
fn around(own: &[Part], inside: Vec<(Stepping, Net)>, gate: &Gate) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    for part in own {
        part.of(&mut b, gate);
    }
    for (at, (stepping, inner)) in inside.into_iter().enumerate() {
        holds(&mut b, &format!("Nets {at}"), stepping, inner);
    }
    b.build().unwrap()
}

/// `inside` of [`around`], each a net of one transition.
fn alone(each: &[(Stepping, Part)], gate: &Gate) -> Vec<(Stepping, Net)> {
    each.iter()
        .map(|&(stepping, part)| (stepping, around(&[part], Vec::new(), gate)))
        .collect()
}

/// What a run of `net` tells, but for the landings of `slow`, whose
/// functions return when they do.
fn story(mut net: Net, mode: Mode, slow: &str) -> Vec<String> {
    let told = Told::by(&mut net);
    patiently("the run", &mut net, move |net| {
        drivers::run(net, mode, Limits::default())
    })
    .unwrap();
    let mut story = told.list().clone();
    story.retain(|each| *each != format!("landed {slow}"));
    story
}

/// A slow function in an inner-first net is launched first, and the net
/// around launches beside it in the next round, which begins at once. Only
/// the net around opens the gate, so a run in which it waited for the
/// function would never end.
#[test]
fn the_net_around_launches_beside_a_slow_function_of_an_inner_first_net() {
    let gate = Gate::new();
    let own = Part("Own", 2, Does::Opens(2));
    let slow = Part("Slow", 2, Does::Waits);
    let inside = alone(&[(Stepping::InnerFirst, slow)], &gate);
    let net = around(&[own], inside, &gate);
    let story = story(net, Mode::Concurrent, "Slow");
    let first = [
        "launched Slow",
        "launched Own",
        "landed Own",
        "launched Own",
    ];
    assert_eq!(story[..4], first);
    // The second token of `Slow` launches once the first has landed.
    assert_eq!(story.len(), 6, "{story:?}");
}

/// So with the inner-first net two levels down: in each round the nets
/// inside give way one level, `Mid` in the second and `Own` in the third.
#[test]
fn each_net_around_launches_in_the_round_after_the_nets_inside_it_did() {
    let gate = Gate::new();
    let slow = alone(
        &[(Stepping::InnerFirst, Part("Slow", 1, Does::Waits))],
        &gate,
    );
    let mid = around(&[Part("Mid", 1, Does::Nothing)], slow, &gate);
    let own = [Part("Own", 1, Does::Opens(1))];
    let net = around(&own, vec![(Stepping::InnerFirst, mid)], &gate);
    assert_eq!(
        story(net, Mode::Concurrent, "Slow"),
        [
            "launched Slow",
            "launched Mid",
            "landed Mid",
            "launched Own",
            "landed Own"
        ]
    );
}

/// The three groups of one net, each in the round after the one before it
/// launched, beside a slow function of the first.
#[test]
fn a_later_group_launches_in_the_round_after_an_earlier_one_did() {
    let gate = Gate::new();
    let inside = alone(
        &[
            (Stepping::OuterFirst, Part("Outer first", 1, Does::Opens(1))),
            (Stepping::TakeTurns, Part("Turns", 1, Does::Nothing)),
            (Stepping::InnerFirst, Part("Slow", 1, Does::Waits)),
        ],
        &gate,
    );
    let own = [Part("Own", 1, Does::Nothing)];
    assert_eq!(
        story(around(&own, inside, &gate), Mode::Concurrent, "Slow"),
        [
            "launched Slow",
            "launched Own",
            "launched Turns",
            "landed Own",
            "landed Turns",
            "launched Outer first",
            "landed Outer first"
        ]
    );
}

/// A firing reserved in an inner-first net is no launch, and holds no later
/// group back a round (`rules/firing.md` 4): `Own` launches in the round that
/// reserves it.
#[test]
fn a_firing_reserved_in_an_inner_first_net_postpones_no_later_group() {
    let gate = Gate::new();
    let mut waits = NetBuilder::new();
    waits.exposed();
    does(&mut waits, "Waits", 1, || {}).waits_for_launch();
    let inside = vec![(Stepping::InnerFirst, waits.build().unwrap())];
    let mut net = around(&[Part("Own", 1, Does::Nothing)], inside, &gate);
    let told = Told::by(&mut net);
    let signal = RunSignal::new();
    let _deadline = Deadline::on(&signal);
    drivers::run_indefinitely(&mut net, Mode::Concurrent, None, &signal, |_| {
        let mut story = told.list();
        if story.iter().any(|each| each == "landed Own") {
            signal.stop();
        }
        story.push("a round begins".to_owned());
    })
    .unwrap();
    let first = ["a round begins", "launched Own", "landed Own"];
    assert_eq!(told.list()[..3], first);
    assert_eq!(net.in_flight_summary().reserved, 1, "Waits is reserved");
}

/// Nor does an outer-first net wait for a slow function of the net around
/// or of a take-turns net.
#[test]
fn an_outer_first_net_launches_beside_a_slow_function_of_the_ring() {
    let slow = Part("Slow", 1, Does::Waits);
    let last = (Stepping::OuterFirst, Part("Last", 1, Does::Opens(1)));
    for of_its_own in [false, true] {
        let gate = Gate::new();
        let (own, inside) = if of_its_own {
            (vec![slow], alone(&[last], &gate))
        } else {
            let turns = (Stepping::TakeTurns, slow);
            (Vec::new(), alone(&[last, turns], &gate))
        };
        assert_eq!(
            story(around(&own, inside, &gate), Mode::Concurrent, "Slow"),
            ["launched Slow", "launched Last", "landed Last"],
            "of the net around {of_its_own}"
        );
    }
}

/// With inline functions alone a concurrent run fires as a run of one firing
/// at a time: what a landing in an earlier group makes possible there goes
/// before a later group, since it lands in the round that launched it.
#[test]
fn with_inline_functions_alone_the_groups_go_as_in_a_sequential_run() {
    let made = |name: &'static str, tells: &'static str| {
        let mut b = NetBuilder::new();
        let [raw, made] = ["Raw", "Made"].map(|name| b.place::<u32>(name));
        b.seed(raw, [1]);
        let take = TakeArc::new(raw).named("x");
        b.transition(name, (take,), (made.named("made"),), |x: Lent<u32>| (*x,))
            .inline();
        let take = TakeArc::new(made).named("x");
        b.transition(tells, (take,), (), |_: Lent<u32>| {}).inline();
        b
    };
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let mut b = made("Own makes", "Own uses");
        let inner = |makes, uses| made(makes, uses).build().unwrap();
        let last = inner("Last makes", "Last uses");
        holds(&mut b, "Lasts", Stepping::OuterFirst, last);
        let first = inner("First makes", "First uses");
        holds(&mut b, "Firsts", Stepping::InnerFirst, first);
        let told = story(b.build().unwrap(), mode, "");
        let fired = ["First makes", "First uses", "Own makes", "Own uses"];
        let fired = fired.iter().chain(&["Last makes", "Last uses"]);
        let expected: Vec<String> = fired
            .flat_map(|name| [format!("launched {name}"), format!("landed {name}")])
            .collect();
        assert_eq!(told, expected, "{mode:?}");
    }
}

/// `Due`, in an inner-first net, comes due as `First` launches in the net
/// around. The round goes over the nets again and launches it, and then not
/// `Second`, which `First` made possible: that waits for the next round, as
/// an earlier group has launched in this one.
#[test]
fn an_earlier_group_that_launches_late_in_a_round_holds_the_later_ones_back() {
    let hand = ManualTime::new(SystemTime::UNIX_EPOCH);
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::real().source(hand.clone()));
    let [before, from] = ["Ones", "Twos"].map(|name| b.place::<u32>(name));
    b.seed(before, [1]);
    b.seed(from, [1]);
    let take = TakeArc::new(before).named("x");
    b.transition("First", (take,), (), move |_: Lent<u32>| hand.move_on(HOUR))
        .inline()
        .real_time_limit(2 * HOUR);
    let take = TakeArc::new(from).named("x");
    b.transition("Second", (take,), (), |_: Lent<u32>| {})
        .inhibitor(InhibitorArc::new(before).named("ones"))
        .inline();
    let mut inner = NetBuilder::new();
    does(&mut inner, "Due", 1, || {})
        .inline()
        .timing(Timing::after(HOUR));
    holds(&mut b, "Nets", Stepping::InnerFirst, inner.build().unwrap());
    assert_eq!(
        story(b.build().unwrap(), Mode::Concurrent, ""),
        [
            "launched First",
            "launched Due",
            "landed First",
            "landed Due",
            "launched Second",
            "landed Second"
        ]
    );
}
