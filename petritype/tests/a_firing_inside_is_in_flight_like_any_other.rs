//! A firing in a net inside is a firing in flight like any other
//! (`rules/firing.md` 2, 4 and 27, `rules/nets-inside-nets.md` 22,
//! `rules/in-rust.md` 18 and 19): a fire that leaves the choice to the net
//! answers as it launches there, a wait asked of a net serves a firing of any
//! net of its tree, and a run that fires one firing at a time waits for the
//! firing it launched inside.
//!
//! The net is a scrapyard. Each test but the last two is named as the Python
//! library's test of the same case is.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use petritype::control::Value;
use petritype::drivers::{self, Limits, Mode};
use petritype::{
    Clock, Event, Firing, Launch, Lent, Loan, ManualTime, Net, NetBuilder, NetError, NetId,
    Outcome, PlaceId, PlaceRef, TakeArc, Timing, TokenId, TransitionBuilder, TransitionId,
    WaitWouldBlock, Waited,
};

use crate::support;
use support::executors::ByHand;
use support::gate::{Gate, Returns, patiently};

const MINUTE: Duration = Duration::from_secs(60);

fn start() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

// ----- the scrapyard -----------------------------------------------------------------------

/// What a transition function of a car's net does, by the number of its call,
/// the first 1.
type Does = Arc<dyn Fn(u32) -> Result<(), std::io::Error> + Send + Sync>;

/// A function that waits at `gate`.
fn at(gate: &Gate) -> Does {
    let gate = gate.clone();
    Arc::new(move |_| {
        gate.pass();
        Ok(())
    })
}

/// A function that does nothing.
fn nothing() -> Does {
    Arc::new(|_| Ok(()))
}

/// A function whose first call fails.
fn fails_once() -> Does {
    Arc::new(|call| match call {
        1 => Err(std::io::Error::other("the bolt is stuck")),
        _ => Ok(()),
    })
}

/// A car's net. `Remove radio` calls `radio`, and is declared as `declare`
/// says besides; `Drain oil` is inline.
fn car(radio: Does, declare: &dyn Fn(&mut TransitionBuilder<'_>)) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let radios = b.place::<u32>("Radio");
    let oil = b.place::<u32>("Oil");
    b.seed(radios, [1]);
    b.seed(oil, [1]);
    let calls = Mutex::new(0);
    let mut remove = b.transition(
        "Remove radio",
        (TakeArc::new(radios).named("radio"),),
        (),
        move |_: Lent<u32>| {
            let call = {
                let mut calls = calls.lock().unwrap_or_else(PoisonError::into_inner);
                *calls += 1;
                *calls
            };
            radio(call)
        },
    );
    declare(&mut remove);
    b.transition(
        "Drain oil",
        (TakeArc::new(oil).named("oil"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline();
    b.build().unwrap()
}

/// The names of the transitions launched, landed and failed, in order:
/// `"Remove radio launched"`.
type Told = Arc<Mutex<Vec<String>>>;

/// A scrapyard that holds `cars`, which come before it in its round, and
/// `operators` operators. `Crush` takes a car and an operator, and
/// the operator comes back. `Lunch`, declared after it, takes an operator who
/// does not come back.
struct Yard {
    net: Net,
    cars: PlaceRef<Net>,
    street: PlaceRef<Net>,
    crush: TransitionId,
    told: Told,
}

fn yard(cars: Vec<Net>, operators: u32, clock: Clock) -> Yard {
    yard_with(cars, operators, clock, None)
}

/// A yard whose `Lunch` is timed, where `lunch` says so.
fn yard_with(cars: Vec<Net>, operators: u32, clock: Clock, lunch: Option<Timing>) -> Yard {
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(clock);
    let place = b.place_nested::<Net>("Cars");
    let street = b.place_nested::<Net>("Street");
    let free = b.place::<u32>("Operators");
    b.seed(place, cars);
    b.seed(free, 0..operators);
    let crush = b
        .transition(
            "Crush",
            (
                TakeArc::new(place).named("car"),
                TakeArc::new(free).named("operator"),
            ),
            (free.named("free").passing_on("operator"),),
            |_: Lent<Net>, operator: Lent<u32>| (operator.pass_on(),),
        )
        .inline()
        .id();
    let mut eats = b.transition(
        "Lunch",
        (TakeArc::new(free).named("operator"),),
        (),
        |_: Lent<u32>| {},
    );
    eats.inline();
    if let Some(lunch) = lunch {
        eats.timing(lunch);
    }
    b.transition(
        "Drive out",
        (TakeArc::new(place).named("car"),),
        (street.named("car").passing_on("car"),),
        |car: Lent<Net>| (car.pass_on(),),
    )
    .inline();
    let mut net = b.build().unwrap();
    net.had_its_turn();
    // Off, but where a test moves a car.
    net.switch_off(net.transition_named("Drive out").unwrap())
        .unwrap();
    let told = Told::default();
    let noted = Arc::clone(&told);
    net.observe(move |event, way, _| {
        let (transition, what) = match event {
            Event::Launched { transition, .. } => (*transition, "launched"),
            Event::TryLaunched { transition, .. } => (*transition, "tried again"),
            Event::Landed { transition, .. } => (*transition, "landed"),
            Event::TryFailed { transition, .. } => (*transition, "failed a try"),
            Event::Failed { transition, .. } => (*transition, "failed"),
            _ => return,
        };
        let names: &[&str] = match way {
            [] => &["Crush", "Lunch", "Drive out"],
            _ => &["Remove radio", "Drain oil"],
        };
        let name = names[transition.index() as usize];
        let mut told = noted.lock().unwrap_or_else(PoisonError::into_inner);
        told.push(format!("{name} {what}"));
    });
    Yard {
        net,
        cars: place,
        street,
        crush,
        told,
    }
}

impl Yard {
    /// What was told since the last time this was asked.
    fn told(&self) -> Vec<String> {
        std::mem::take(&mut *self.told.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// The names of the transitions launched since the last time what was told
    /// was asked for.
    fn launched(&self) -> Vec<String> {
        let told = self.told();
        let launched = told
            .iter()
            .filter_map(|each| each.strip_suffix(" launched"));
        launched.map(str::to_owned).collect()
    }
}

/// The one token of `place`, and the id of the net it carries.
fn the_token(net: &Net, place: PlaceId) -> (TokenId, NetId) {
    let (token, _) = net.tokens(place).next().expect("a token");
    let id = net.nested(place, token).expect("a place of nets")[0].1.id();
    (token, id)
}

/// `act` done in the net of the one token of `place`, lent by a scope.
fn inside<R>(net: &mut Net, place: PlaceId, act: impl FnOnce(&mut Net) -> R) -> R {
    let (token, _) = the_token(net, place);
    net.nested_scope(place, token, |nets| act(&mut *nets[0].1))
        .unwrap()
}

/// Fires `name` in `net`, which answers at launch.
fn fire(net: &mut Net, name: &str) -> Firing {
    let transition = net.transition_named(name).unwrap();
    net.fire(transition).unwrap().expect("named")
}

/// A clock that stands still.
fn still() -> Clock {
    Clock::simulated(start())
}

/// A clock that shows the time of day of `hand`, a source moved by hand.
fn moving(hand: &ManualTime) -> Clock {
    Clock::real().source(hand.clone())
}

/// A car's net whose `Remove radio` calls `radio`, and tries again a minute
/// after a try that failed.
fn car_that_tries_twice(radio: Does) -> Net {
    car(radio, &|remove| {
        remove.tries(2).wait_between_tries(Timing::after(MINUTE));
    })
}

/// Opens `gate` on a thread of its own once a function has come to it: what
/// lets a call go on that waits for that function.
fn opens_once_begun(gate: &Gate) {
    let gate = gate.clone();
    std::thread::spawn(move || {
        gate.arrivals(1);
        gate.open();
    });
}

/// A fire that leaves the choice to `net` and waits for the end.
fn fire_and_wait(net: &mut Net) -> Firing {
    let fired = patiently("the fire", net, |net| net.fire_with(None, Launch::WAIT));
    fired.unwrap().expect("something fires")
}

/// Has `hand` move a minute on at each try that fails in `net`'s tree.
fn moves_on_as_a_try_fails(net: &mut Net, hand: &ManualTime) {
    let hand = hand.clone();
    net.observe(move |event, _, _| {
        if matches!(event, Event::TryFailed { .. }) {
            hand.move_on(MINUTE);
        }
    });
}

// ----- a fire ------------------------------------------------------------------------------

#[test]
fn a_fire_that_leaves_the_choice_to_the_net_answers_at_launch_for_a_firing_inside() {
    let gate = Gate::new();
    let mut y = yard(vec![car(at(&gate), &|_| {})], 1, still());
    let (_, id) = the_token(&y.net, y.cars.id());
    let returns = Returns::of(&mut y.net);
    let firing = y.net.fire(None).unwrap().expect("the car's work");
    gate.arrivals(1);
    assert!(firing.outcome().is_none() && !firing.is_reserved() && !firing.is_between_tries());
    assert_eq!((firing.net(), firing.nested_ids()), (id, &[id][..]));
    let (remove, in_flight) = inside(&mut y.net, y.cars.id(), |car| {
        (car.transition_named("Remove radio"), car.in_flight())
    });
    assert_eq!(Some(firing.transition()), remove);
    assert_eq!(in_flight, [firing.transition()]);
    gate.open();
    returns.next();
    y.net.catch_up().unwrap();
    assert!(firing.outcome().is_some_and(Outcome::landed));
}

#[test]
fn an_inline_firing_inside_has_ended_its_first_try_when_the_fire_answers() {
    let inline = |radio: Does, tries: u32| {
        let car = car(radio, &|remove| {
            remove.inline();
            if tries > 1 {
                remove
                    .tries(tries)
                    .wait_between_tries(Timing::after(MINUTE));
            }
        });
        let mut y = yard(vec![car], 1, still());
        y.net.fire(None).unwrap().expect("the car's work")
    };
    let landed = inline(nothing(), 1);
    assert!(landed.outcome().is_some_and(Outcome::landed));
    let failed = inline(fails_once(), 1);
    let failure = failed.outcome().and_then(Outcome::failure).expect("failed");
    assert_eq!(failure.error.to_string(), "the bolt is stuck");
    let between = inline(fails_once(), 2);
    assert!(between.is_between_tries());
}

#[test]
fn a_firing_inside_that_waits_for_its_launch_is_handed_back_reserved() {
    for launch in [Launch::default(), Launch::WAIT] {
        let gate = Gate::new();
        let car = car(at(&gate), &|remove| {
            remove.waits_for_launch();
        });
        let mut y = yard(vec![car], 1, still());
        let firing = y.net.fire_with(None, launch).unwrap().expect("reserved");
        assert!(firing.is_reserved(), "{launch:?}");
        let waited = y.net.wait(std::slice::from_ref(&firing)).unwrap();
        assert_eq!(waited[0].reserved(), Some(&firing), "nor does a wait wait");

        // The reservation is launched on its own net.
        if launch.wait {
            opens_once_begun(&gate);
        }
        let cars = y.cars.id();
        let id = firing.id();
        let launched = patiently("the launch", &mut y.net, move |net| {
            inside(net, cars, |car| car.launch_with(id, Value::None, launch))
        });
        assert_eq!(launched.unwrap(), firing);
        gate.arrivals(1);
        assert_eq!(firing.outcome().is_some(), launch.wait, "{launch:?}");
        gate.open();
        assert!(y.net.wait(&[firing]).unwrap()[0].landed());
    }
}

#[test]
fn the_net_around_fires_while_a_function_of_a_net_inside_runs() {
    let gate = Gate::new();
    let mut y = yard(vec![car(at(&gate), &|_| {})], 2, still());
    let returns = Returns::of(&mut y.net);
    let expected: [&[&str]; 5] = [
        &["Remove radio"],
        &["Lunch"],
        // The car is held still: `Crush` waits for it while there is an
        // operator.
        &["Lunch"],
        &["Drain oil"],
        &[],
    ];
    for (at, names) in expected.into_iter().enumerate() {
        let fired = y.net.fire(None).unwrap();
        assert_eq!(fired.is_some(), !names.is_empty(), "fire {}", at + 1);
        assert_eq!(y.launched(), names, "fire {}", at + 1);
        gate.arrivals(1);
    }
    gate.open();
    returns.next();
    y.net.catch_up().unwrap();
    assert_eq!(y.told(), ["Remove radio landed"]);
    assert_eq!(y.net.fire(None).unwrap(), None, "no operator is left");
    assert_eq!(y.net.count(y.cars.id()), 1, "the car is never crushed");
}

#[test]
fn a_fire_that_waits_for_the_end_waits_for_a_firing_inside() {
    let gate = Gate::new();
    let mut y = yard(vec![car(at(&gate), &|_| {})], 2, still());
    opens_once_begun(&gate);
    let firing = fire_and_wait(&mut y.net);
    assert!(firing.outcome().is_some_and(Outcome::landed));
    assert_eq!(y.told(), ["Remove radio launched", "Remove radio landed"]);

    let mut y = yard(vec![car_that_tries_twice(fails_once())], 2, still());
    let firing = fire_and_wait(&mut y.net);
    assert!(firing.is_between_tries());
}

#[test]
fn a_step_or_a_launch_that_waits_for_the_end_behaves_as_a_wait_does() {
    for steps in [true, false] {
        for moves in [true, false] {
            let hand = ManualTime::new(start());
            let clock = if moves { moving(&hand) } else { still() };
            let car = car(fails_once(), &|remove| {
                remove.tries(2).wait_between_tries(Timing::after(MINUTE));
                if !steps {
                    remove.waits_for_launch();
                }
            });
            let mut y = yard(vec![car], 1, clock);
            moves_on_as_a_try_fails(&mut y.net, &hand);
            let cars = y.cars.id();
            let firing = patiently("the call", &mut y.net, move |net| {
                inside(net, cars, |car| {
                    if steps {
                        return car.step_with(Launch::WAIT).unwrap().remove(0);
                    }
                    let reserved = fire(car, "Remove radio");
                    car.launch_with(reserved.id(), Value::None, Launch::WAIT)
                        .unwrap()
                })
            });
            let landed = firing.outcome().is_some_and(Outcome::landed);
            assert_eq!(landed, moves, "steps {steps}, moves {moves}");
            assert_eq!(firing.is_between_tries(), !moves);
        }
    }
}

// ----- a wait ------------------------------------------------------------------------------

#[test]
fn a_wait_asked_of_a_net_serves_a_firing_of_any_net_in_its_tree() {
    // The firing that a fire on the yard launched in the car.
    let gate = Gate::new();
    let mut y = yard(vec![car(at(&gate), &|_| {})], 1, still());
    let firing = y.net.fire(None).unwrap().expect("the car's work");
    opens_once_begun(&gate);
    let asked = vec![firing];
    let waited = patiently("the wait", &mut y.net, move |net| net.wait(&asked));
    assert!(waited.unwrap()[0].landed());

    // A net two levels down, and a firing that a call on that net launched.
    let gate = Gate::new();
    let mut b = NetBuilder::new();
    b.exposed();
    let deck = b.place_nested::<Net>("Deck");
    b.seed(deck, [car(at(&gate), &|_| {})]);
    let mut y = yard(vec![b.build().unwrap()], 1, still());
    let firing = inside(&mut y.net, y.cars.id(), |transporter| {
        inside(transporter, deck.id(), |car| fire(car, "Remove radio"))
    });
    opens_once_begun(&gate);
    let asked = vec![firing];
    let waited = patiently("the wait", &mut y.net, move |net| net.wait(&asked));
    assert!(waited.unwrap()[0].landed());

    // A car driven out to the street, its net's firing in flight or between
    // tries: the wait finds the firing where the car's net now is.
    for between in [false, true] {
        let gate = Gate::new();
        let radio = if between { fails_once() } else { at(&gate) };
        let car = if between {
            car_that_tries_twice(radio)
        } else {
            car(radio, &|_| {})
        };
        let mut y = yard(vec![car], 1, still());
        let returns = Returns::of(&mut y.net);
        let firing = y.net.fire(None).unwrap().expect("the car's work");
        if between {
            returns.next();
            y.net.catch_up().unwrap();
            assert!(firing.is_between_tries());
        }
        let drive = y.net.transition_named("Drive out").unwrap();
        y.net.switch_on(drive).unwrap();
        y.net.fire(drive).unwrap();
        assert_eq!(y.net.count(y.street.id()), 1, "between {between}");
        if between {
            y.net.advance_by(MINUTE).unwrap();
        } else {
            opens_once_begun(&gate);
        }
        let asked = vec![firing];
        let waited = patiently("the wait", &mut y.net, move |net| net.wait(&asked));
        assert!(waited.unwrap()[0].landed(), "between {between}");
    }
}

#[test]
fn a_wait_for_a_firing_that_has_ended_answers_at_once_with_what_it_came_to() {
    for fails in [false, true] {
        let radio: Does = match fails {
            true => Arc::new(|_| Err(std::io::Error::other("the bolt is stuck"))),
            false => nothing(),
        };
        let mut y = yard(vec![car(radio, &|_| {})], 1, still());
        let returns = Returns::of(&mut y.net);
        let firing = inside(&mut y.net, y.cars.id(), |car| fire(car, "Remove radio"));
        returns.next();
        y.net.catch_up().unwrap();
        assert!(firing.outcome().is_some(), "it has ended");
        let came_to = |waited: Vec<Waited>| match &waited[..] {
            [Waited::Ended(Outcome::Landed { .. })] => None,
            [Waited::Ended(Outcome::Failed(failed))] => Some(failed.error.to_string()),
            other => panic!("{other:?}"),
        };
        let expected = fails.then(|| "the bolt is stuck".to_owned());
        let waited = y.net.wait(std::slice::from_ref(&firing)).unwrap();
        assert_eq!(came_to(waited), expected);
        let crushed = y.net.fire(y.crush).unwrap().expect("named");
        assert!(crushed.outcome().is_some_and(Outcome::landed));
        assert_eq!(
            y.net.count(y.cars.id()),
            0,
            "the car's net has left the tree"
        );
        let waited = y.net.wait(std::slice::from_ref(&firing)).unwrap();
        assert_eq!(came_to(waited), expected);
    }
}

#[test]
fn a_wait_for_a_firing_that_the_call_cannot_reach_is_refused() {
    let gate = Gate::new();
    let mut first = yard(vec![], 1, still());
    let mut second = yard(vec![car(at(&gate), &|_| {})], 1, still());
    let cars = second.cars.id();
    let firing = inside(&mut second.net, cars, |car| fire(car, "Remove radio"));
    let refused = first.net.wait(std::slice::from_ref(&firing)).unwrap_err();
    assert_eq!(
        refused.to_string(),
        format!(
            "a wait on the net {:?} cannot reach firing 1 of transition \"Remove radio\": its net \
             is in another tree; wait for it on a net of that tree",
            first.net.id()
        )
    );
    assert!(firing.outcome().is_none(), "it waited for nothing");
    gate.open();
    let waited = second.net.wait(&[firing]).unwrap();
    assert!(waited[0].landed(), "a net of its own tree waits for it");
}

#[test]
fn a_wait_on_a_lent_net_for_a_firing_around_it_that_has_not_ended_is_refused() {
    let gate = Gate::new();
    let mut b = NetBuilder::new();
    b.exposed();
    let cars = b.place_nested::<Net>("Cars");
    let loads = b.place::<u32>("Loads");
    b.seed(cars, [car(nothing(), &|_| {})]);
    b.seed(loads, [1]);
    let held = gate.clone();
    b.transition(
        "Weigh",
        (TakeArc::new(loads).named("load"),),
        (),
        move |_: Lent<u32>| held.pass(),
    );
    let mut net = b.build().unwrap();
    let firing = fire(&mut net, "Weigh");
    let (refused, car) = inside(&mut net, cars.id(), |car| {
        let refused = car.wait(std::slice::from_ref(&firing)).unwrap_err();
        (refused, car.id())
    });
    assert_eq!(
        refused.to_string(),
        format!(
            "a wait on the net {car:?} cannot reach firing 1 of transition \"Weigh\": its net is \
             around the net that this scope lends; wait for it once the scope has ended"
        )
    );
    gate.open();
    assert!(net.wait(std::slice::from_ref(&firing)).unwrap()[0].landed());
    let waited = inside(&mut net, cars.id(), |car| car.wait(&[firing]).unwrap());
    assert!(waited[0].landed(), "one that has ended answers at once");
}

// ----- a run -------------------------------------------------------------------------------

/// A run of `net` that fires one firing at a time, until nothing is left.
fn run(net: &mut Net) {
    let go = |net: &mut Net| drivers::run(net, Mode::Sequential, Limits::default());
    patiently("the run", net, go).unwrap();
}

#[test]
fn a_run_that_fires_one_firing_at_a_time_waits_for_the_firing_it_launched_inside() {
    let gate = Gate::new();
    let mut y = yard(vec![car(at(&gate), &|_| {})], 2, still());
    opens_once_begun(&gate);
    run(&mut y.net);
    assert_eq!(
        y.told(),
        [
            "Remove radio launched",
            "Remove radio landed",
            "Crush launched",
            "Crush landed",
            "Lunch launched",
            "Lunch landed",
            "Lunch launched",
            "Lunch landed",
        ]
    );
}

#[test]
fn a_run_that_fires_one_firing_at_a_time_goes_on_while_a_firing_inside_is_between_tries() {
    let gate = Gate::new();
    let held = gate.clone();
    let radio: Does = Arc::new(move |call| {
        if call == 1 {
            return Err(std::io::Error::other("the bolt is stuck"));
        }
        held.pass();
        Ok(())
    });
    // `Lunch` is due as the next try is.
    let lunch = Some(Timing::after(MINUTE));
    let mut y = yard_with(vec![car_that_tries_twice(radio)], 1, still(), lunch);
    opens_once_begun(&gate);
    let until = Limits {
        until: Some(start() + MINUTE),
        ..Limits::default()
    };
    let go = move |net: &mut Net| drivers::run(net, Mode::Sequential, until);
    patiently("the run", &mut y.net, go).unwrap();
    assert_eq!(
        y.told(),
        [
            "Remove radio launched",
            "Remove radio failed a try",
            // No try is due: the run goes on.
            "Drain oil launched",
            "Drain oil landed",
            // The try launches first, and the run waits for it.
            "Remove radio tried again",
            "Remove radio landed",
            "Crush launched",
            "Crush landed",
        ]
    );
}

#[test]
fn a_failure_of_a_firing_inside_is_told_by_the_call_that_lands_it() {
    let mut y = yard(vec![car(fails_once(), &|_| {})], 0, still());
    let (_, id) = the_token(&y.net, y.cars.id());
    let returns = Returns::of(&mut y.net);
    let firing = y.net.fire(None).unwrap().expect("the car's work");
    returns.next();
    assert!(firing.outcome().is_none(), "nothing has landed it");
    assert_eq!(y.told(), ["Remove radio launched"]);
    let next = y.net.fire(None).expect("a failure is no error of the call");
    assert_eq!(
        y.told()[0],
        "Remove radio failed",
        "before the call fires anything"
    );
    assert!(next.is_some());
    let failed = firing.outcome().and_then(Outcome::failure).expect("failed");
    assert_eq!(failed.error.to_string(), "the bolt is stuck");
    assert_eq!(failed.nested_ids, [id], "where from the yard");
}

// ----- an async function on the calling thread -----------------------------------------------

/// A yard with a car whose `Remove radio` is async, and the executor that the
/// test polls on its own thread.
fn yard_with_an_async_car() -> (Yard, ByHand) {
    let mut b = NetBuilder::new();
    b.exposed();
    let radios = b.place::<u32>("Radio");
    b.seed(radios, [1]);
    b.transition_async(
        "Remove radio",
        (TakeArc::new(radios).named("radio"),),
        (),
        |_: Loan<u32>| async {},
    );
    let mut y = yard(vec![b.build().unwrap()], 0, still());
    let by_hand = ByHand::new();
    y.net.set_spawner(by_hand.spawner()).unwrap();
    (y, by_hand)
}

#[test]
fn a_fire_launches_an_async_function_inside_whose_executor_runs_on_the_calling_thread() {
    let (mut y, by_hand) = yard_with_an_async_car();
    let firing = y.net.fire(None).unwrap().expect("the car's work");
    assert!(firing.outcome().is_none(), "nothing has polled it");
    by_hand.run_until_stalled();
    y.net.catch_up().unwrap();
    assert!(firing.outcome().is_some_and(Outcome::landed));
}

#[test]
fn a_fire_that_waits_is_refused_where_the_function_inside_would_need_the_calling_thread() {
    let (mut y, by_hand) = yard_with_an_async_car();
    let refused = y.net.fire_with(None, Launch::WAIT).unwrap_err();
    let NetError::WaitWouldBlock(WaitWouldBlock { firing, path, .. }) = &refused else {
        panic!("{refused}");
    };
    assert_eq!((*firing, path.len()), (None, 1));
    assert_eq!(y.told(), Vec::<String>::new(), "nothing launched");

    // A wait for one in flight there is refused so too, and says where.
    let firing = y.net.fire(None).unwrap().expect("the car's work");
    let refused = y.net.wait(std::slice::from_ref(&firing)).unwrap_err();
    let words = refused.to_string();
    assert!(words.contains("at place \"Cars\" carries"), "{words}");
    by_hand.run_until_stalled();
    assert!(y.net.wait(&[firing]).unwrap()[0].landed());
}
