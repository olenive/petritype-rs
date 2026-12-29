//! A step, or a fire with no transition named, ends a hold once it finds
//! the transition that made it offered to the selector or no longer firable
//! (`rules/nets-inside-nets.md` 21), however it goes on from there: cut
//! short by a run's limit on launches, its fuse or its instant, ended by a
//! choice that cannot be made or a function that has nowhere to run, or
//! left by a panic. A hold whose transition still waits goes on.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, DriverError, Limits, Mode};
use petritype::priority::{Offered, Priority, Selector};
use petritype::{
    Clock, Event, Firing, Guard, Inside, Lent, Loan, ManualTime, Net, NetBuilder, NetError,
    Observing, PlaceRef, TakeArc, TransitionBuilder, TransitionId,
};

use crate::support;
use support::gate::Gate;

/// Has an observer that panics stop what it was told of.
const STOPS: Observing = Observing {
    inside: Inside::Yes,
    stop_on_failure: true,
};

/// A yard whose `Drive`, inline, takes an order and the car that stands on
/// `Yard`, and puts the car on `Road` by an arc that says how many it passes
/// on, so that `Drive` waits for the work in the car. In the car `Sit` is in
/// flight and `Rest`, inline, can fire.
struct Yard {
    net: Net,
    orders: PlaceRef<u32>,
    extras: PlaceRef<u32>,
    yard: PlaceRef<Net>,
    road: PlaceRef<Net>,
    drive: TransitionId,
    rest: TransitionId,
    sitting: Firing,
    gate: Gate,
}

/// The yard, a step of it having begun the hold on the car for `Drive`,
/// `Sit` still in flight. `more` declares what else the net has, after
/// `Drive`, which the tie-break so chooses first: handed `Orders`, with
/// three orders, and `Extras`, empty. `drives` is done by `Drive`'s
/// function.
fn waiting(
    more: impl FnOnce(&mut NetBuilder, PlaceRef<u32>, PlaceRef<u32>),
    drives: impl Fn() + Send + Sync + 'static,
) -> Yard {
    let gate = Gate::new();
    let mut car = NetBuilder::new();
    car.exposed();
    let seats = car.place::<u32>("Seats");
    let naps = car.place::<u32>("Naps");
    car.seed(seats, [1]);
    car.seed(naps, [1]);
    let held = gate.clone();
    let sit = car
        .transition(
            "Sit",
            (TakeArc::new(seats).named("seat"),),
            (),
            move |_: Lent<u32>| held.pass(),
        )
        .real_time_limit(Duration::from_secs(600))
        .id();
    let rest = car
        .transition(
            "Rest",
            (TakeArc::new(naps).named("nap"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .id();

    let mut b = NetBuilder::new();
    b.exposed();
    let orders = b.place::<u32>("Orders");
    let extras = b.place::<u32>("Extras");
    let yard = b.place_nested::<Net>("Yard");
    let road = b.place_nested::<Net>("Road");
    b.seed(orders, [1, 2, 3]);
    b.seed(yard, [car.build().unwrap()]);
    let drive = b
        .transition(
            "Drive",
            (
                TakeArc::new(orders).named("order"),
                TakeArc::new(yard).named("car"),
            ),
            (road.named("gone").passing_on("car").count(1),),
            move |_: Lent<u32>, car: Lent<Net>| {
                drives();
                (vec![car.pass_on()],)
            },
        )
        .inline()
        .id();
    more(&mut b, orders, extras);
    let mut net = b.build().unwrap();
    let sitting = in_the_car(&mut net, yard, |car| car.fire(sit))
        .unwrap()
        .expect("named");
    gate.arrivals(1);
    assert_eq!(net.step().unwrap(), [], "Drive waits for the car");
    let mut yard = Yard {
        net,
        orders,
        extras,
        yard,
        road,
        drive,
        rest,
        sitting,
        gate,
    };
    assert!(yard.is_held(), "the step holds the car still");
    yard
}

/// The yard once `Sit` has landed: `Drive` can take the car, which is held
/// still until a step offers it.
fn held(
    more: impl FnOnce(&mut NetBuilder, PlaceRef<u32>, PlaceRef<u32>),
    drives: impl Fn() + Send + Sync + 'static,
) -> Yard {
    let mut yard = waiting(more, drives);
    yard.gate.open();
    let sitting = yard.sitting.clone();
    let ended = in_the_car(&mut yard.net, yard.yard, |car| car.wait(&[sitting])).unwrap();
    assert!(ended[0].landed());
    assert!(yard.is_held(), "nothing has offered Drive yet");
    yard
}

/// `act` done by the program in the car on `place`.
fn in_the_car<R>(net: &mut Net, place: PlaceRef<Net>, act: impl FnOnce(&mut Net) -> R) -> R {
    let token = net.tokens(place.id()).next().expect("the car").0;
    net.nested_scope(place.id(), token, |nets| act(&mut *nets[0].1))
        .unwrap()
}

impl Yard {
    /// Whether the car stands on `Road`, taken there by `Drive`.
    fn has_gone(&self) -> bool {
        self.net.count(self.road.id()) == 1
    }

    /// Whether the car is held still, which a step asked of it is refused
    /// for before it does anything: asked with `Rest` switched off, it
    /// launches nothing.
    fn is_held(&mut self) -> bool {
        let place = if self.has_gone() {
            self.road
        } else {
            self.yard
        };
        let (rest, drive) = (self.rest, self.drive);
        in_the_car(&mut self.net, place, |car| {
            car.switch_off(rest).unwrap();
            let stepped = car.step();
            car.switch_on(rest).unwrap();
            match stepped {
                Ok(launched) => {
                    assert_eq!(launched, []);
                    false
                }
                Err(NetError::NetHeld(held)) => {
                    assert_eq!(held.transition, drive);
                    true
                }
                Err(other) => panic!("{other}"),
            }
        })
    }

    /// A concurrent run within `limits`.
    fn run(&mut self, limits: Limits) -> Result<drivers::RunSummary, DriverError> {
        drivers::run(&mut self.net, Mode::Concurrent, limits)
    }

    /// Asserts that `Drive` has taken the car and that it is held still no
    /// more, and that the next fire with no transition named is the car's.
    fn assert_let_go(&mut self, case: &str) {
        assert!(self.has_gone(), "{case}: Drive took the car");
        assert!(!self.is_held(), "{case}: the car is held still for good");
    }
}

/// `Own`, inline, which takes an extra and an order.
fn own(b: &mut NetBuilder, orders: PlaceRef<u32>, extras: PlaceRef<u32>) -> TransitionBuilder<'_> {
    let mut own = b.transition(
        "Own",
        (
            TakeArc::new(extras).named("extra"),
            TakeArc::new(orders).named("order"),
        ),
        (),
        |_: Lent<u32>, _: Lent<u32>| {},
    );
    own.inline();
    own
}

/// `Own` as it is.
fn beside(b: &mut NetBuilder, orders: PlaceRef<u32>, extras: PlaceRef<u32>) {
    own(b, orders, extras);
}

fn nothing(_: &mut NetBuilder, _: PlaceRef<u32>, _: PlaceRef<u32>) {}

/// Asserts that `call` on the yard panics with words that hold `words`.
fn panics_with(words: &str, call: impl FnOnce()) {
    let panic = catch_unwind(AssertUnwindSafe(call)).expect_err(words);
    let said = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or_default();
    assert!(said.contains(words), "{said}");
}

/// The two calls that make a maximal step: a concurrent run and a step.
const STEPS: [&str; 2] = ["run", "step"];

impl Yard {
    /// A concurrent run, or a step, that fails.
    fn fails(&mut self, act: &str) -> String {
        match act {
            "run" => self.run(Limits::default()).unwrap_err().to_string(),
            _ => self.net.step().unwrap_err().to_string(),
        }
    }
}

/// The launch that takes the car is the run's last: the net around fires
/// nothing after it, and the car's next fire is its own.
#[test]
fn a_run_that_spends_its_limit_as_it_takes_the_held_car_lets_it_go() {
    let mut yard = held(nothing, || {});
    let limits = Limits {
        stop_after_n_firings: Some(1),
        ..Limits::default()
    };
    assert_eq!(yard.run(limits).unwrap().counts.launched, 1);
    yard.assert_let_go("the limit");
    let (road, rest) = (yard.road, yard.rest);
    let rested = in_the_car(&mut yard.net, road, |car| car.fire(rest)).unwrap();
    assert!(rested.expect("named").outcome().unwrap().landed());
}

/// The fire that follows such a run fires in the car, rather than pass it
/// over.
#[test]
fn the_fire_after_such_a_run_goes_into_the_car() {
    let mut yard = held(nothing, || {});
    let limits = Limits {
        stop_after_n_firings: Some(1),
        ..Limits::default()
    };
    yard.run(limits).unwrap();
    let fired = yard.net.fire(None).unwrap().expect("Rest can fire");
    assert_eq!((fired.transition(), fired.path().len()), (yard.rest, 1));
}

/// The fuse blows at the launch after the one that takes the car, or, of a
/// run that may launch nothing, at that one, which leaves the car where it
/// is.
#[test]
fn a_fuse_that_blows_once_the_held_car_was_offered_lets_it_go() {
    for (fuse, gone) in [(1, true), (0, false)] {
        for mode in [Mode::Concurrent, Mode::Sequential] {
            if fuse == 1 && matches!(mode, Mode::Sequential) {
                // Its fuse blows at a choice of its own, after the car's.
                continue;
            }
            let case = format!("{mode:?}, {fuse}");
            let mut yard = held(beside, || {});
            yard.net.put(yard.extras, 1);
            // Rest is the car's, which is inner first: switched off, it
            // leaves the choice to the net around.
            let (at, rest) = (yard.yard, yard.rest);
            in_the_car(&mut yard.net, at, |car| car.switch_off(rest)).unwrap();
            let limits = Limits {
                error_after_n_firings: Some(fuse),
                ..Limits::default()
            };
            let ended = drivers::run(&mut yard.net, mode, limits);
            assert!(
                matches!(ended, Err(DriverError::TooManyFirings { .. })),
                "{case}: {ended:?}"
            );
            assert_eq!(yard.has_gone(), gone, "{case}");
            assert!(!yard.is_held(), "{case}");
        }
    }
}

/// `Drive`'s function takes the clock past the instant the run goes until.
#[test]
fn a_run_whose_instant_passes_as_it_takes_the_held_car_lets_it_go() {
    let nine = SystemTime::UNIX_EPOCH + Duration::from_secs(1_797_066_000);
    let hand = ManualTime::new(nine);
    let (source, moves) = (hand.clone(), hand);
    let mut yard = held(
        |b, orders, extras| {
            b.clock(Clock::simulated(nine).rate(1.0).source(source));
            own(b, orders, extras);
        },
        move || moves.move_on(Duration::from_secs(15)),
    );
    yard.net.put(yard.extras, 1);
    let limits = Limits {
        until: Some(nine + Duration::from_secs(10)),
        ..Limits::default()
    };
    assert_eq!(yard.run(limits).unwrap().counts.launched, 1, "Drive alone");
    yard.assert_let_go("the instant");
}

/// `Own`'s guard, asked again of the order `Drive` left it, panics.
#[test]
fn a_guard_that_panics_after_the_held_car_was_offered_lets_it_go() {
    for act in STEPS {
        let mut yard = held(
            |b, orders, extras| {
                own(b, orders, extras).guard(Guard::function(
                    "first",
                    ("order",),
                    |order: &u32| {
                        assert_eq!(*order, 1, "no guard today");
                        true
                    },
                ));
            },
            || {},
        );
        yard.net.put(yard.extras, 1);
        panics_with("no guard today", || {
            yard.fails(act);
        });
        yard.assert_let_go(act);
    }
}

/// `Own`'s priority function, asked again of the order `Drive` left it,
/// panics, or answers with what is no priority.
#[test]
fn a_priority_that_fails_after_the_held_car_was_offered_lets_it_go() {
    for act in STEPS {
        for panics in [true, false] {
            let mut yard = held(
                |b, orders, extras| {
                    own(b, orders, extras).priority(Priority::function(
                        "first",
                        ("order",),
                        move |order: &u32| match order {
                            1 => 0.0,
                            _ if panics => panic!("no priority today"),
                            _ => f64::NAN,
                        },
                    ));
                },
                || {},
            );
            yard.net.put(yard.extras, 1);
            if panics {
                panics_with("no priority today", || {
                    yard.fails(act);
                });
            } else {
                let said = yard.fails(act);
                assert!(said.contains("priority"), "{said}");
            }
            yard.assert_let_go(act);
        }
    }
}

/// A selector that declines, or panics, offered `Drive`: in a step, in a
/// concurrent run and in a fire with no transition named, which nothing
/// then moves the car.
#[test]
fn a_selector_that_fails_as_it_is_offered_the_held_car_lets_it_go() {
    for act in ["run", "step", "fire"] {
        for panics in [true, false] {
            let mut yard = held(
                move |b, _, _| {
                    b.selector(Selector::function("none", (), move |_: &[Offered]| {
                        assert!(!panics, "no selection today");
                        None
                    }));
                },
                || {},
            );
            // Inner first: Rest switched off, the net around has its turn.
            let (at, rest) = (yard.yard, yard.rest);
            in_the_car(&mut yard.net, at, |car| car.switch_off(rest)).unwrap();
            let call = |yard: &mut Yard| match act {
                "fire" => yard.net.fire(None).unwrap_err().to_string(),
                _ => yard.fails(act),
            };
            if panics {
                panics_with("no selection today", || {
                    call(&mut yard);
                });
            } else {
                let said = call(&mut yard);
                assert!(said.contains("chose nothing"), "{said}");
            }
            assert!(!yard.has_gone(), "{act}, {panics}: nothing launched");
            assert!(!yard.is_held(), "{act}, {panics}");
        }
    }
}

/// `Send`, async in a tree with no spawner, chosen after `Drive`, or, by an
/// unnamed fire, beside it.
#[test]
fn a_function_with_nowhere_to_run_chosen_beside_the_held_car_lets_it_go() {
    for act in ["run", "step", "fire"] {
        let mut yard = held(
            |b, _, extras| {
                b.transition_async(
                    "Send",
                    (TakeArc::new(extras).named("extra"),),
                    (),
                    |_: Loan<u32>| async {},
                );
                b.selector(Selector::function(
                    "last",
                    (),
                    move |offered: &[Offered]| {
                        let each = if act == "fire" {
                            offered.last()
                        } else {
                            offered.first()
                        };
                        each.map(|each| each.transition)
                    },
                ));
            },
            || {},
        );
        yard.net.put(yard.extras, 1);
        let (at, rest) = (yard.yard, yard.rest);
        in_the_car(&mut yard.net, at, |car| car.switch_off(rest)).unwrap();
        let said = match act {
            "fire" => yard.net.fire(None).unwrap_err().to_string(),
            _ => yard.fails(act),
        };
        assert!(said.contains("no spawner"), "{said}");
        assert_eq!(yard.has_gone(), act != "fire", "{act}");
        assert!(!yard.is_held(), "{act}");
    }
}

/// An observer attached to stop panics as it is told that `Drive` launched.
#[test]
fn an_observer_that_panics_as_the_held_car_is_taken_lets_it_go() {
    for act in STEPS {
        let mut yard = held(nothing, || {});
        yard.net.observe_with(
            |event, _, _| assert!(!matches!(event, Event::Launched { .. }), "seen Launched"),
            STOPS,
        );
        panics_with("seen Launched", || {
            yard.fails(act);
        });
        yard.assert_let_go(act);
    }
}

/// `Drive`, switched off, is no longer firable: a step that finds it so
/// ends its hold, though the run's limit is spent by what else it launches.
#[test]
fn a_step_cut_short_ends_the_hold_of_a_transition_no_longer_firable() {
    let mut yard = waiting(beside, || {});
    yard.net.put(yard.extras, 1);
    yard.net.switch_off(yard.drive).unwrap();
    let limits = Limits {
        stop_after_n_firings: Some(1),
        ..Limits::default()
    };
    let gate = yard.gate.clone();
    let launched = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&launched);
    // The run lands what is in flight before it ends.
    yard.net.observe(move |event, _, _| {
        if matches!(event, Event::Launched { .. }) {
            counted.fetch_add(1, Ordering::SeqCst);
            gate.open();
        }
    });
    assert_eq!(yard.run(limits).unwrap().counts.launched, 1, "Own");
    assert_eq!(launched.load(Ordering::SeqCst), 1);
    assert!(!yard.has_gone());
    assert!(!yard.is_held());
}

/// `Drive` still waits for the car as `Own`'s launch spends the limit, so
/// the car stays held still.
#[test]
fn a_step_cut_short_leaves_the_hold_of_a_transition_that_still_waits() {
    let mut yard = waiting(beside, || {});
    yard.net.put(yard.extras, 1);
    let limits = Limits {
        stop_after_n_firings: Some(1),
        ..Limits::default()
    };
    let gate = yard.gate.clone();
    yard.net.observe(move |event, _, _| {
        if matches!(event, Event::Launched { .. }) {
            gate.open();
        }
    });
    assert_eq!(yard.run(limits).unwrap().counts.launched, 1, "Own");
    assert!(!yard.has_gone());
    assert!(yard.is_held(), "no step has offered Drive");
    assert_eq!(yard.net.count(yard.orders.id()), 2);
}
