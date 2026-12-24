//! A started net asleep looks again as a request's firing takes hold of a
//! net inside it, by the token that carries the net, taken or read, or at a
//! port, reserved or launched (`rules/time.md` 21): it wakes for that
//! firing's next try, or for its deadline between tries, though nothing else
//! wakes it, also where another firing holds the net already. What is due
//! in the held net waits, and happens in the turn that lets the net go.
//!
//! This is the only run of this library that a launch from outside can meet
//! asleep: a run of the library's borrows the net it runs, and one of a net
//! inside, the scope that lends it, until it ends
//! (`petritype/tests/a_run_and_a_firing_that_holds_its_net.rs`).
//!
//! No test sleeps or polls: the clock reads a source moved by hand, and
//! every function runs within the call that starts it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use petritype::{
    Clock, ExternalState, Guard, Lent, ManualTime, Net, NetBuilder, PlaceRef, ReadArc, TakeArc,
    Timing,
};
use petritype_runner::protocol::Request;
use petritype_runner::{Hosting, Input, LoadError, NetEntry, Outgoing, Owner, Params};
use serde_json::{Value, json};

fn secs(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

/// 2026-12-12T09:00:00Z.
fn nine() -> SystemTime {
    UNIX_EPOCH + secs(1_797_066_000)
}

/// How `Tend` holds the level.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Holds {
    TakesItsToken,
    ReadsItsToken,
    ReadsAtItsPort,
    TakesAtItsPort,
    PutsAtItsPort,
}

const HOLDS: [Holds; 5] = [
    Holds::TakesItsToken,
    Holds::ReadsItsToken,
    Holds::ReadsAtItsPort,
    Holds::TakesAtItsPort,
    Holds::PutsAtItsPort,
];

/// How `Tend` is declared beside its two tries, the second 5 seconds after
/// the first has failed.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Tend {
    Launched,
    WaitsForLaunch,
    /// Past its deadline 4 seconds after its launch.
    DeadlineFirst,
}

/// `Grind`, timed, due 3 seconds after nine, in the level or, `deep`, in the
/// net of its subnet `Cellar`; `Door`, a port of the level.
fn level(deep: bool) -> Net {
    let grinding = |b: &mut NetBuilder| {
        b.exposed();
        let sacks = b.place::<u32>("Sacks");
        b.seed(sacks, [1]);
        b.transition(
            "Grind",
            (TakeArc::new(sacks).named("sack"),),
            (),
            |_: Lent<u32>| (),
        )
        .inline()
        .timing(Timing::after(secs(3)));
    };
    let mut b = NetBuilder::new();
    if deep {
        let mut cellar = NetBuilder::new();
        grinding(&mut cellar);
        b.subnet_place("Cellar", cellar.build().expect("a cellar"));
    } else {
        grinding(&mut b);
    }
    b.exposed();
    let door = b.place::<u32>("Door");
    b.port(door);
    b.seed(door, [1]);
    b.build().expect("a level")
}

/// Whether `Watch` and `Tend` may fire, which their guards read outside the
/// net: opened by a test just before it fires one by name, so that the
/// started net, asleep, does not choose it itself.
#[derive(Clone, Default)]
struct Open(Arc<[AtomicBool; 2]>);

impl Open {
    fn guard(&self, which: usize) -> Guard {
        let open = Arc::clone(&self.0);
        Guard::function("open", ("day",), move |_: &u32| {
            open[which].load(Ordering::SeqCst)
        })
    }
}

/// `Tend`, whose first try is declined, and `Watch`, declared before it,
/// which reads where `Tend` holds the level and waits for its launch.
fn mill(
    holds: Holds,
    deep: bool,
    tend: Tend,
    (hand, open): (&ManualTime, &Open),
) -> Result<Net, LoadError> {
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::real().source(hand.clone()));
    let days = b.place::<u32>("Days");
    b.seed(days, [1, 2]);
    let day = |days: PlaceRef<u32>| TakeArc::new(days).named("day");
    let tried = AtomicBool::new(false);
    let declines = move || {
        if tried.swap(true, Ordering::SeqCst) {
            Ok(())
        } else {
            Err(std::io::Error::other("declined"))
        }
    };
    let mut tending = match holds {
        Holds::TakesItsToken | Holds::ReadsItsToken => {
            let levels = b.place_nested::<Net>("Levels");
            b.seed(levels, [level(deep)]);
            b.transition(
                "Watch",
                (ReadArc::new(levels).named("level"), day(days)),
                (),
                |_: &Net, _: Lent<u32>| (),
            )
            .waits_for_launch()
            .guard(open.guard(0))
            .reads_external_state(ExternalState::new());
            if holds == Holds::TakesItsToken {
                b.transition(
                    "Tend",
                    (TakeArc::new(levels).named("level"), day(days)),
                    (levels.named("out").passing_on("level"),),
                    move |level: Lent<Net>, _: Lent<u32>| declines().map(|()| (level.pass_on(),)),
                )
            } else {
                b.transition(
                    "Tend",
                    (ReadArc::new(levels).named("level"), day(days)),
                    (),
                    move |_: &Net, _: Lent<u32>| declines(),
                )
            }
        }
        _ => {
            let place = b.subnet_place("Level", level(deep));
            let door = b.port_of::<u32>(place, "Door");
            b.transition(
                "Watch",
                (ReadArc::new(door).named("door"), day(days)),
                (),
                |_: &u32, _: Lent<u32>| (),
            )
            .waits_for_launch()
            .guard(open.guard(0))
            .reads_external_state(ExternalState::new());
            match holds {
                Holds::ReadsAtItsPort => b.transition(
                    "Tend",
                    (ReadArc::new(door).named("door"), day(days)),
                    (),
                    move |_: &u32, _: Lent<u32>| declines(),
                ),
                Holds::TakesAtItsPort => b.transition(
                    "Tend",
                    (TakeArc::new(door).named("door"), day(days)),
                    (),
                    move |_: Lent<u32>, _: Lent<u32>| declines(),
                ),
                _ => b.transition(
                    "Tend",
                    (day(days),),
                    (door.named("door"),),
                    move |day: Lent<u32>| declines().map(|()| (*day,)),
                ),
            }
        }
    };
    tending
        .inline()
        .guard(open.guard(1))
        .reads_external_state(ExternalState::new())
        .tries(2)
        .wait_between_tries(Timing::after(secs(5)));
    match tend {
        Tend::Launched => {}
        Tend::WaitsForLaunch => {
            tending.waits_for_launch();
        }
        Tend::DeadlineFirst => {
            tending.net_time_deadline(Timing::after(secs(4)));
        }
    }
    Ok(b.build()?)
}

struct H {
    owner: Owner,
    hand: ManualTime,
    open: Open,
    next: u64,
}

impl H {
    /// The mill, started and asleep until `Grind` is due. It is a net that
    /// runs all day, so that a reservation left does not stop it.
    fn started(holds: Holds, deep: bool, tend: Tend) -> H {
        let (hand, open) = (ManualTime::new(nine()), Open::default());
        let (source, may) = (hand.clone(), open.clone());
        let entry = NetEntry::new("mill", move |_: &Params| {
            mill(holds, deep, tend, (&source, &may))
        })
        .hosting(Hosting::Continuous);
        let owner = Owner::new(vec![entry], Default::default(), secs(30));
        let mut h = H {
            owner,
            hand,
            open,
            next: 0,
        };
        h.ask("load", json!({"net": "mill"}));
        h.ask("start", json!({}));
        h.settle();
        assert_eq!(
            h.owner.wake_in(),
            Some(secs(3)),
            "asleep until Grind is due"
        );
        h
    }

    /// What `input` makes the owner tell.
    fn input(&mut self, input: Input) -> Vec<Value> {
        self.owner
            .handle(input)
            .into_iter()
            .filter_map(|outgoing| match outgoing {
                Outgoing::Line(line) => Some(serde_json::from_str(&line).expect("a line")),
                Outgoing::Exit => None,
            })
            .collect()
    }

    /// The started net's turns, until it sleeps.
    fn settle(&mut self) -> Vec<Value> {
        let mut lines = Vec::new();
        for _ in 0..20 {
            if !self.owner.wants_tick() {
                return lines;
            }
            lines.extend(self.input(Input::Tick));
        }
        panic!("it does not sleep: {lines:#?}");
    }

    /// The lines a request that is not refused is met with.
    fn ask(&mut self, method: &str, params: Value) -> Vec<Value> {
        self.next += 1;
        let lines = self.input(Input::Request(Request {
            id: self.next.to_string(),
            method: method.into(),
            params,
        }));
        assert!(
            lines.iter().all(|line| line.get("error").is_none()),
            "{method}: {lines:#?}"
        );
        lines
    }

    /// Fires `transition` by name as the started net sleeps.
    fn fires(&mut self, transition: &str) {
        assert!(!self.owner.wants_tick(), "asleep");
        let which = usize::from(transition == "Tend");
        self.open.0[which].store(true, Ordering::SeqCst);
        self.ask("fire", json!({ "transition": transition }));
        self.open.0[which].store(false, Ordering::SeqCst);
        self.settle();
    }

    /// Launches the oldest reservation of `transition` as the started net
    /// sleeps.
    fn launches(&mut self, transition: &str) {
        self.ask("launch", json!({ "transition": transition }));
        self.settle();
    }

    /// `seconds` go by, the owner ticked each time the wait it asked for is
    /// up: how long each of its waits was, and the lines.
    fn pass(&mut self, seconds: u64) -> (Vec<Duration>, Vec<Value>) {
        let mut left = secs(seconds);
        let (mut waits, mut lines) = (Vec::new(), Vec::new());
        while let Some(wait) = self.owner.wake_in().filter(|wait| *wait <= left) {
            assert!(waits.len() < 20, "it does not sleep: {waits:?}");
            self.hand.move_on(wait);
            left -= wait;
            waits.push(wait);
            lines.extend(self.input(Input::Tick));
            lines.extend(self.settle());
        }
        self.hand.move_on(left);
        (waits, lines)
    }
}

/// Each line told of `transition`, a net inside's too, by its method.
fn told<'a>(lines: &'a [Value], transition: &str) -> Vec<&'a str> {
    lines
        .iter()
        .map(|line| match line["method"].as_str() {
            Some("nested") => nested(&line["params"]["event"]),
            _ => line,
        })
        .filter(|line| line["params"]["transition"] == transition)
        .filter_map(|line| line["method"].as_str())
        .collect()
}

/// The event a net inside told, however deep it is.
fn nested(event: &Value) -> &Value {
    match event["method"].as_str() {
        Some("nested") => nested(&event["params"]["event"]),
        _ => event,
    }
}

/// Every way `Tend` holds the level, `Grind` in the level or in a net inside
/// it.
fn each_hold(mut test: impl FnMut(Holds, bool, String)) {
    for holds in HOLDS {
        for deep in [false, true] {
            test(holds, deep, format!("{holds:?}, deep {deep}"));
        }
    }
}

/// `Tend`'s second try, due 5 seconds after its first, wakes the started
/// net, and `Grind`, due 2 seconds sooner in the net held, launches once
/// that try has landed.
fn goes_on(mut h: H, case: &str) {
    let (waits, lines) = h.pass(4);
    assert!(waits.len() <= 1, "{case}: {waits:?}");
    assert!(told(&lines, "Grind").is_empty(), "{case}: held: {lines:#?}");
    assert_eq!(h.owner.wake_in(), Some(secs(1)), "{case}");
    let (_, lines) = h.pass(1);
    assert_eq!(told(&lines, "Tend"), ["try_launched", "landed"], "{case}");
    assert_eq!(told(&lines, "Grind"), ["launched", "landed"], "{case}");
}

#[test]
fn it_wakes_for_the_next_try_of_a_firing_that_took_hold_as_it_slept() {
    each_hold(|holds, deep, case| {
        let mut h = H::started(holds, deep, Tend::Launched);
        h.fires("Tend");
        goes_on(h, &case);
    });
}

#[test]
fn so_it_does_for_one_reserved_as_it_slept_and_launched_later() {
    each_hold(|holds, deep, case| {
        let mut h = H::started(holds, deep, Tend::WaitsForLaunch);
        h.fires("Tend");
        h.launches("Tend");
        goes_on(h, &case);
    });
}

/// `Watch`, reserved, holds the net first, and is cancelled as `Tend`'s try
/// lands.
#[test]
fn a_second_firing_that_comes_to_hold_a_net_held_already_counts_too() {
    each_hold(|holds, deep, case| {
        // A token one firing reads is taken by none.
        if matches!(holds, Holds::TakesItsToken | Holds::TakesAtItsPort) {
            return;
        }
        let mut h = H::started(holds, deep, Tend::Launched);
        h.fires("Watch");
        h.fires("Tend");
        let (_, lines) = h.pass(5);
        assert_eq!(told(&lines, "Tend"), ["try_launched", "landed"], "{case}");
        assert!(told(&lines, "Grind").is_empty(), "{case}: Watch holds it");
        let mut lines = h.ask("cancel", json!({"transition": "Watch"}));
        lines.extend(h.settle());
        assert_eq!(told(&lines, "Grind"), ["launched", "landed"], "{case}");
    });
}

#[test]
fn it_wakes_as_such_a_firing_passes_its_deadline_between_tries() {
    each_hold(|holds, deep, case| {
        let mut h = H::started(holds, deep, Tend::DeadlineFirst);
        h.fires("Tend");
        let (_, lines) = h.pass(3);
        assert!(told(&lines, "Tend").is_empty(), "{case}: {lines:#?}");
        assert_eq!(h.owner.wake_in(), Some(secs(1)), "{case}");
        let (_, lines) = h.pass(1);
        assert_eq!(told(&lines, "Tend"), ["failed"], "{case}: {lines:#?}");
    });
}
