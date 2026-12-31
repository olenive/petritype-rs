//! A launch that goes wrong once its transition is chosen loses no token and
//! leaves no firing that never begins (`rules/firing.md` 2): either no firing
//! was launched and every token is where it was, or the firing fails and puts
//! its tokens back, or, of one that was reserved, the reservation stands.
//!
//! `Load` takes a van and a trailer, each of which carries a net, and a box,
//! and is handed the parameter `limit`. Python's test has the same name, with
//! `test_` before it.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use petritype::control::Value;
use petritype::drivers::{self, Limits, Mode};
use petritype::{
    Firing, FiringId, Launch, Lent, Loan, Nested, Net, NetBuilder, Outcome, Param, PlaceRef,
    TakeArc, Timing, TokenId, TransitionId,
};

use crate::support;
use support::executors::Pool;

/// What goes wrong at one launch of `Load`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wrong {
    /// The copy of `limit` panics.
    Copy,
    /// `Nested::nets_mut` of the trailer panics, the van's net marked as the
    /// firing's already.
    NetsOfTheSecond,
    /// The function of the deadline panics.
    Deadline,
    /// The function of the deadline answers no instant.
    NoDeadline,
}

const WRONG: [Wrong; 4] = [
    Wrong::Copy,
    Wrong::NetsOfTheSecond,
    Wrong::Deadline,
    Wrong::NoDeadline,
];

/// Where the function of `Load` runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Runs {
    Inline,
    Thread,
    Async,
}

#[derive(Debug, Clone, Copy)]
enum Act {
    Fire,
    FireLoad,
    Step,
    Run(Mode),
}

#[derive(Debug, Clone)]
struct Breaks {
    wrong: Wrong,
    now: Arc<AtomicBool>,
}

impl Breaks {
    fn is(&self, wrong: Wrong) -> bool {
        self.wrong == wrong && self.now.load(Ordering::SeqCst)
    }
}

#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
struct Limit {
    #[cfg_attr(feature = "serde", serde(skip))]
    breaks: Option<Breaks>,
}

impl Clone for Limit {
    fn clone(&self) -> Limit {
        let breaks = self.breaks.clone();
        assert!(
            !breaks.as_ref().is_some_and(|breaks| breaks.is(Wrong::Copy)),
            "no copy"
        );
        Limit { breaks }
    }
}

#[derive(Debug)]
struct Trailer {
    net: Net,
    breaks: Breaks,
}

impl Nested for Trailer {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("net", &self.net)]
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        assert!(!self.breaks.is(Wrong::NetsOfTheSecond), "no nets");
        vec![("net", &mut self.net)]
    }
}

/// The net of a van or of a trailer, whose `Check` is inline.
fn carried() -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let lights = b.place::<u32>("Lights");
    b.seed(lights, [1]);
    b.transition(
        "Check",
        (TakeArc::new(lights).named("light"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline();
    b.build().unwrap()
}

struct Yard {
    net: Net,
    breaks: Breaks,
    load: TransitionId,
    vans: PlaceRef<Net>,
    trailers: PlaceRef<Trailer>,
    boxes: PlaceRef<u32>,
}

fn yard(wrong: Wrong, runs: Runs, reserved: bool, pool: &Pool) -> Yard {
    let breaks = Breaks {
        wrong,
        now: Arc::default(),
    };
    let mut b = NetBuilder::new();
    b.exposed();
    let limit = Limit {
        breaks: Some(breaks.clone()),
    };
    b.param("limit", limit);
    let vans = b.place_nested::<Net>("Vans");
    // Only the program fires the nets that these tokens carry.
    b.autonomous(vans, false);
    b.seed(vans, [carried(), carried()]);
    let trailers = b.place_nested::<Trailer>("Trailers");
    b.autonomous(trailers, false);
    let trailer = || Trailer {
        net: carried(),
        breaks: breaks.clone(),
    };
    b.seed(trailers, [trailer(), trailer()]);
    let boxes = b.place::<u32>("Boxes");
    b.seed(boxes, [7, 8]);
    let arcs = (
        TakeArc::new(vans).named("van"),
        TakeArc::new(trailers).named("trailer"),
        TakeArc::new(boxes).named("box"),
        Param::<Limit>::named("limit"),
    );
    let mut load = if runs == Runs::Async {
        b.transition_async(
            "Load",
            arcs,
            (),
            |_: Loan<Net>, _: Loan<Trailer>, _: Loan<u32>, _: Limit| async {},
        )
    } else {
        b.transition(
            "Load",
            arcs,
            (),
            |_: Lent<Net>, _: Lent<Trailer>, _: Lent<u32>, _: Limit| {},
        )
    };
    if runs == Runs::Inline {
        load.inline();
    }
    if reserved {
        load.waits_for_launch();
    }
    if matches!(wrong, Wrong::Deadline | Wrong::NoDeadline) {
        let breaks = breaks.clone();
        load.net_time_deadline(Timing::function("soon", (), move |launch: SystemTime| {
            assert!(!breaks.is(Wrong::Deadline), "no deadline");
            (!breaks.is(Wrong::NoDeadline)).then(|| launch + std::time::Duration::from_secs(3600))
        }));
    }
    let load = load.id();
    let mut net = b.build().unwrap();
    net.set_spawner(pool.spawner()).unwrap();
    Yard {
        net,
        breaks,
        load,
        vans,
        trailers,
        boxes,
    }
}

impl Yard {
    /// The ids of the tokens of each place, in order.
    fn tokens(&self) -> [Vec<TokenId>; 3] {
        [self.vans.id(), self.trailers.id(), self.boxes.id()]
            .map(|place| self.net.tokens(place).map(|(id, _)| id).collect())
    }

    /// The firings reserved, in flight and between tries, and the abandoned
    /// functions, in the tree.
    fn under_way(&self) -> [usize; 4] {
        let now = self.net.in_flight_summary();
        [
            now.reserved,
            now.in_flight,
            now.between_tries,
            now.abandoned,
        ]
    }

    /// Calls `act` as something breaks: whether it went wrong.
    fn goes_wrong(&mut self, act: impl FnOnce(&mut Net) -> bool) -> bool {
        self.breaks.now.store(true, Ordering::SeqCst);
        let called = catch_unwind(AssertUnwindSafe(|| act(&mut self.net)));
        self.breaks.now.store(false, Ordering::SeqCst);
        !called.unwrap_or(false)
    }

    /// Each token's net can be fired still, and `Load` takes the tokens.
    fn goes_on(mut self, loads: usize, case: &str) {
        let (van, _) = self.net.tokens(self.vans.id()).next().unwrap();
        let (trailer, _) = self.net.tokens(self.trailers.id()).next().unwrap();
        for (place, token) in [(self.vans.id(), van), (self.trailers.id(), trailer)] {
            let fired = self.net.nested_scope(place, token, |nets| {
                let (_, net) = &mut nets[0];
                net.fire(None).unwrap().is_some()
            });
            assert!(fired.unwrap(), "{case}: `Check` fires in {place:?}");
        }
        for _ in 0..loads {
            let fired = self.net.fire_with(self.load, Launch::WAIT).unwrap();
            let fired = fired.unwrap_or_else(|| panic!("{case}: `Load` is enabled"));
            assert!(landed(&fired), "{case}");
        }
        assert_eq!(self.under_way(), [0; 4], "{case}");
    }
}

fn landed(firing: &Firing) -> bool {
    firing.outcome().is_some_and(Outcome::landed)
}

#[test]
fn a_launch_that_goes_wrong_half_way_loses_no_token() {
    let pool = Pool::new(1);
    let acts = [
        Act::Fire,
        Act::FireLoad,
        Act::Step,
        Act::Run(Mode::Sequential),
        Act::Run(Mode::Concurrent),
    ];
    for wrong in WRONG {
        for runs in [Runs::Inline, Runs::Thread, Runs::Async] {
            for act in acts {
                let case = format!("{wrong:?}, {runs:?}, {act:?}");
                let mut yard = yard(wrong, runs, false, &pool);
                let load = yard.load;
                let before = yard.tokens();
                let wronged = yard.goes_wrong(|net| match act {
                    Act::Fire => {
                        let fired = net.fire_with(None, Launch::WAIT);
                        fired.is_ok_and(|fired| landed(&fired.unwrap()))
                    }
                    Act::FireLoad => {
                        let fired = net.fire_with(load, Launch::WAIT);
                        fired.is_ok_and(|fired| landed(&fired.unwrap()))
                    }
                    Act::Step => {
                        let stepped = net.step_with(Launch::WAIT);
                        stepped.is_ok_and(|firings| firings.iter().all(landed))
                    }
                    Act::Run(mode) => drivers::run(net, mode, Limits::default()).is_ok(),
                });
                assert!(wronged, "{case}: the call tells it");
                assert_eq!(yard.tokens(), before, "{case}: every token where it was");
                assert_eq!(yard.under_way(), [0; 4], "{case}: no firing is left");
                yard.goes_on(2, &case);
            }
        }
    }
}

/// The launch of a firing that was reserved: where the parameter's copy panics
/// it stays reserved, and can be launched after; where its deadline fails, it
/// was launched, and fails.
#[test]
fn a_launch_of_a_reserved_firing_that_goes_wrong_loses_no_token() {
    let pool = Pool::new(1);
    for wrong in [Wrong::Copy, Wrong::Deadline, Wrong::NoDeadline] {
        for runs in [Runs::Inline, Runs::Thread, Runs::Async] {
            let case = format!("{wrong:?}, {runs:?}");
            let mut yard = yard(wrong, runs, true, &pool);
            let before = yard.tokens();
            let reserved: FiringId = yard.net.fire(yard.load).unwrap().unwrap().id();
            let left = yard.tokens();
            assert_eq!(yard.under_way(), [1, 0, 0, 0], "{case}");
            let launch = |net: &mut Net| net.launch_with(reserved, Value::None, Launch::WAIT);
            let wronged = yard.goes_wrong(|net| launch(net).is_ok_and(|fired| landed(&fired)));
            assert!(wronged, "{case}: the call tells it");
            if wrong == Wrong::Copy {
                assert_eq!(yard.tokens(), left, "{case}: the reservation stands");
                assert_eq!(yard.under_way(), [1, 0, 0, 0], "{case}");
                assert!(landed(&launch(&mut yard.net).unwrap()), "{case}");
            } else {
                assert_eq!(yard.tokens(), before, "{case}: every token where it was");
            }
            assert_eq!(yard.under_way(), [0; 4], "{case}: no firing is left");
            assert_eq!(
                yard.tokens()[2].len(),
                if wrong == Wrong::Copy { 1 } else { 2 }
            );
        }
    }
}
