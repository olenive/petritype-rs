//! What a net holds still is up to date at two moments of a step, or of a
//! fire with no transition named: as it makes its first offer, and as it
//! ends, after its last launch (`rules/nets-inside-nets.md` 21). A round of a
//! run does the same as a step. A step that a limit ends does both; one that
//! a failure ends keeps the holds of its first offer.
//!
//! The tests are of one net, a [scrapyard](Yard). Each is named as the Python
//! library's test of the same case is.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, SystemTime};

use petritype::control::Value;
use petritype::drivers::{self, DriverError, Limits, Mode, RunSummary};
use petritype::priority::{Offered, Priority, Selector};
use petritype::{
    BindingFunction, Candidates, Clock, Event, Filter, Firing, Guard, InhibitorArc, Inside, Launch,
    Lent, Loan, ManualTime, Net, NetBuilder, NetError, Observing, PathStep, PlaceRef, ReadArc,
    ResetArc, Stepping, SurveyArc, TakeArc, Timing, TransitionBuilder, TransitionId,
};

use crate::support;
use support::executors::{ByHand, Pool};
use support::gate::Gate;

/// The places a case declares transitions at, beside `Crush`.
#[derive(Clone, Copy)]
struct Places {
    yard: PlaceRef<Net>,
    street: PlaceRef<Net>,
    operators: PlaceRef<u32>,
    loads: PlaceRef<u32>,
}

/// What a case adds to the scrapyard.
type More<'m> = &'m dyn Fn(&mut NetBuilder, Places);

/// What a case adds to `Crush`.
type Declares<'m> = &'m dyn Fn(&mut TransitionBuilder<'_>, Places);

/// What a scrapyard starts with.
struct Shape<'m> {
    /// Whether car 1, idle, stands in the yard, before car 2, busy.
    idle_car: bool,
    /// Whether car 2 stands on the street instead, a passive place then.
    busy_on_the_street: bool,
    /// The operators, by number.
    operators: &'m [u32],
    /// The loads `Weigh` takes, by number.
    loads: &'m [u32],
    /// Whether `Remove radio` is async, so that no call on a thread is in
    /// flight while car 2 is busy.
    async_radio: bool,
    /// Whether `Crush`'s function runs on a thread, rather than inline.
    on_a_thread: bool,
    /// What `Crush` declares besides.
    crush: Declares<'m>,
    /// The arc by which `Crush` takes its operator.
    operator: &'m dyn Fn(PlaceRef<u32>) -> TakeArc<u32>,
    /// Declared before `Crush`, and so chosen before it.
    before: More<'m>,
    /// Declared after it.
    after: More<'m>,
}

fn nothing(_: &mut NetBuilder, _: Places) {}

impl Default for Shape<'_> {
    fn default() -> Self {
        Shape {
            idle_car: false,
            busy_on_the_street: false,
            operators: &[1, 2, 3],
            loads: &[],
            async_radio: false,
            on_a_thread: false,
            crush: &|_, _| {},
            operator: &TakeArc::new,
            before: &nothing,
            after: &nothing,
        }
    }
}

/// A scrapyard. Each car in `Yard`, or on `Street`, is a token that carries
/// its own net of jobs: `Remove radio`, whose function waits at the gate, and
/// `Drain oil`, inline. `Crush` consumes a car and an operator, and may fire
/// twice at once. The places of cars let the yard and the cars take turns,
/// the yard first. Car 2 is busy: `Remove radio` runs there.
struct Yard {
    net: Net,
    at: Places,
    crush: TransitionId,
    /// The id of car 2's net.
    busy: petritype::NetId,
    radio: Firing,
    gate: Gate,
    names: Names,
    seen: Seen,
    pool: Option<Pool>,
}

/// The names of the transitions of the yard, and of a car, as declared.
#[derive(Clone)]
struct Names {
    yard: Vec<String>,
    car: Vec<String>,
}

impl Names {
    fn of(net: &Net) -> Vec<String> {
        net.transitions()
            .map(|(_, info)| info.name.to_owned())
            .collect()
    }

    /// The name of `transition`, of the net at the end of `way` from the yard.
    fn name(&self, way: &[PathStep], transition: TransitionId) -> &str {
        let all = if way.is_empty() {
            &self.yard
        } else {
            &self.car
        };
        &all[transition.index() as usize]
    }
}

/// The name of each transition launched since the case began, in order.
type Seen = Arc<Mutex<Vec<String>>>;

/// A car's net: `Radio` and `Oil` hold a token each where it has `jobs` left.
fn car(jobs: bool, async_radio: bool, gate: &Gate) -> Net {
    let mut b = NetBuilder::new();
    b.exposed();
    let radio = b.place::<u32>("Radio");
    let oil = b.place::<u32>("Oil");
    if jobs {
        b.seed(radio, [1]);
        b.seed(oil, [1]);
    }
    let held = gate.clone();
    if async_radio {
        b.transition_async(
            "Remove radio",
            (TakeArc::new(radio).named("radio"),),
            (),
            move |_: Loan<u32>| {
                let held = held.clone();
                async move { held.pass() }
            },
        );
    } else {
        b.transition(
            "Remove radio",
            (TakeArc::new(radio).named("radio"),),
            (),
            move |_: Lent<u32>| held.pass(),
        );
    }
    b.transition(
        "Drain oil",
        (TakeArc::new(oil).named("oil"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline();
    b.build().unwrap()
}

/// The scrapyard of `shape`, nothing held still yet: car 2's `Remove radio`
/// was fired by name, there.
fn scrapyard(shape: &Shape) -> Yard {
    let gate = Gate::new();
    let mut b = NetBuilder::new();
    b.exposed();
    let at = Places {
        yard: b.place_nested("Yard"),
        street: b.place_nested("Street"),
        operators: b.place("Operators"),
        loads: b.place("Loads"),
    };
    b.stepping(at.yard, Stepping::TakeTurns);
    b.stepping(at.street, Stepping::TakeTurns);
    b.seed(at.operators, shape.operators.iter().copied());
    b.seed(at.loads, shape.loads.iter().copied());
    let car_2 = car(true, shape.async_radio, &gate);
    let busy = car_2.id();
    if shape.idle_car {
        b.seed(at.yard, [car(false, false, &gate)]);
    }
    if shape.busy_on_the_street {
        b.stepping(at.street, Stepping::Passive);
        b.seed(at.street, [car_2]);
    } else {
        b.seed(at.yard, [car_2]);
    }
    (shape.before)(&mut b, at);
    let mut crush = b.transition(
        "Crush",
        (
            TakeArc::new(at.yard).named("car"),
            (shape.operator)(at.operators).named("operator"),
        ),
        (),
        |_: Lent<Net>, _: Lent<u32>| {},
    );
    crush.auto_concurrency(2);
    if !shape.on_a_thread {
        crush.inline();
    }
    (shape.crush)(&mut crush, at);
    let crush = crush.id();
    (shape.after)(&mut b, at);
    let mut net = b.build().unwrap();
    let pool = shape.async_radio.then(|| Pool::new(1));
    if let Some(pool) = &pool {
        net.set_spawner(pool.spawner()).unwrap();
    }
    let radio = in_car(&mut net, at, busy, |car| {
        let remove = car.transition_named("Remove radio").unwrap();
        car.fire(remove).unwrap().expect("named")
    })
    .expect("car 2 is there");
    gate.arrivals(1);
    let names = Names {
        yard: Names::of(&net),
        car: in_car(&mut net, at, busy, |car| Names::of(car)).expect("car 2 is there"),
    };
    let all_names = names.clone();
    let seen = Seen::default();
    let noted = Arc::clone(&seen);
    net.observe(move |event, way, _| {
        if let Event::Launched { transition, .. } = event {
            let name = names.name(way, *transition).to_owned();
            noted
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(name);
        }
    });
    Yard {
        net,
        at,
        crush,
        busy,
        radio,
        gate,
        names: all_names,
        seen,
        pool,
    }
}

/// `act` done in the net `id` of the car that carries it, in the yard or on
/// the street; `None` where no car there does.
fn in_car<R>(
    net: &mut Net,
    at: Places,
    id: petritype::NetId,
    act: impl FnOnce(&mut Net) -> R,
) -> Option<R> {
    let (place, token) = [at.yard, at.street].into_iter().find_map(|place| {
        net.tokens(place.id())
            .find(|(_, value)| {
                value
                    .downcast_ref::<Net>()
                    .is_some_and(|net| net.id() == id)
            })
            .map(|(token, _)| (place.id(), token))
    })?;
    Some(
        net.nested_scope(place, token, |nets| act(&mut *nets[0].1))
            .unwrap(),
    )
}

impl Yard {
    /// Whether car 2 is held still, for `Crush`: a step asked of it, every
    /// transition of it switched off, is refused.
    fn is_held(&mut self) -> bool {
        let crush = self.crush;
        in_car(&mut self.net, self.at, self.busy, |car| {
            let all: Vec<_> = car.transitions().map(|(id, _)| id).collect();
            for &each in &all {
                car.switch_off(each).unwrap();
            }
            let stepped = car.step();
            for &each in &all {
                car.switch_on(each).unwrap();
            }
            match stepped {
                Ok(launched) => {
                    assert_eq!(launched, []);
                    false
                }
                Err(NetError::NetHeld(held)) => {
                    assert_eq!(held.transition, crush);
                    true
                }
                Err(other) => panic!("{other}"),
            }
        })
        .expect("car 2 is there")
    }

    /// The names of the transitions launched since the last time this was
    /// asked, in order.
    fn launched(&self) -> Vec<String> {
        std::mem::take(&mut *self.seen.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Has `Remove radio` return once `name` has launched or was reserved,
    /// `Drain oil` in car 2 among them: what holds up the end of a run, which
    /// lands what is in flight.
    fn radio_returns_at(&mut self, name: &'static str) {
        let (gate, names) = (self.gate.clone(), self.names.clone());
        self.net.observe(move |event, way, _| {
            if let Event::Launched { transition, .. } | Event::Reserved { transition, .. } = event
                && names.name(way, *transition) == name
            {
                gate.open();
            }
        });
    }

    /// The same, once a firing of the yard's own `name` has landed: after the
    /// launch phase it launched in.
    fn radio_returns_once_landed(&mut self, name: &'static str) {
        let (gate, names) = (self.gate.clone(), self.names.clone());
        self.net.observe(move |event, way, _| {
            if let Event::Landed { transition, .. } = event
                && way.is_empty()
                && names.name(way, *transition) == name
            {
                gate.open();
            }
        });
    }

    /// Lands `Remove radio`, in car 2.
    fn remove_the_radio(&mut self) {
        self.gate.open();
        let radio = self.radio.clone();
        in_car(&mut self.net, self.at, self.busy, |car| {
            car.wait(&[radio]).map(drop)
        })
        .expect("car 2 is there")
        .unwrap();
    }

    fn run(&mut self, mode: Mode, limits: Limits) -> Result<RunSummary, DriverError> {
        drivers::run(&mut self.net, mode, limits)
    }

    /// A step, or a fire with no transition named.
    fn launches(&mut self, how: &str) {
        match how {
            "step" => drop(self.net.step().unwrap()),
            _ => drop(self.net.fire(None).unwrap()),
        }
    }

    /// A step, which launches `names`.
    fn step(&mut self, names: &[&str]) {
        self.net.step().unwrap();
        assert_eq!(self.launched(), names);
    }
}

/// A limit of `launches` on a run, which ends it without a failure.
fn stop_after(launches: u64) -> Limits {
    Limits {
        stop_after_n_firings: Some(launches),
        ..Limits::default()
    }
}

/// `Weigh`, inline, takes a load.
fn weigh(b: &mut NetBuilder, at: Places) {
    b.transition(
        "Weigh",
        (TakeArc::new(at.loads).named("load"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline();
}

/// The scrapyard of case A: car 1 idle, car 2 busy, and `Crush` offered at the
/// first offer, for car 1.
fn a_with<'m>(after: More<'m>) -> Shape<'m> {
    Shape {
        idle_car: true,
        after,
        ..Shape::default()
    }
}

/// The scrapyard of case C: `Crush` waits for car 2, and `Weigh` launches
/// first.
fn c_with<'m>(loads: &'m [u32], after: More<'m>) -> Shape<'m> {
    Shape {
        loads,
        before: &weigh,
        after,
        ..Shape::default()
    }
}

// ----- A: Crush takes car 1, then waits for car 2 -----------------------------------

#[test]
fn case_a_a_step_holds_the_car_that_crush_waits_for_after_its_launch() {
    for how in ["step", "fire"] {
        let mut yard = scrapyard(&a_with(&nothing));
        yard.launches(how);
        assert_eq!(yard.launched(), ["Crush"], "{how}");
        assert!(yard.is_held(), "{how}");
        assert_eq!(yard.net.fire(None).unwrap(), None, "{how}: no Drain oil");
    }
}

/// `Crush` waits for its launch: reserved with car 1, it then waits for car 2.
#[test]
fn case_a_a_reservation_counts_as_a_launch() {
    for how in ["step", "fire"] {
        let mut yard = scrapyard(&Shape {
            crush: &|crush, _| {
                crush.waits_for_launch();
            },
            ..a_with(&nothing)
        });
        yard.launches(how);
        assert_eq!(yard.net.in_flight_summary().reserved, 1, "{how}");
        assert!(yard.is_held(), "{how}");
    }
}

/// In the same round car 2 has its turn after the yard, and launches nothing.
#[test]
fn case_a_a_round_holds_the_car_that_crush_waits_for_before_the_car_has_its_turn() {
    for mode in [Mode::Concurrent, Mode::Sequential] {
        let mut yard = scrapyard(&a_with(&nothing));
        yard.radio_returns_once_landed("Crush");
        yard.run(mode, Limits::default()).unwrap();
        assert_eq!(
            yard.launched(),
            ["Crush", "Crush"],
            "{mode:?}: no Drain oil"
        );
    }
}

#[test]
fn case_a_a_round_that_the_limit_on_launches_ends_checks_after_its_launch() {
    for mode in [Mode::Concurrent, Mode::Sequential] {
        let mut yard = scrapyard(&a_with(&nothing));
        yard.radio_returns_at("Crush");
        let summary = yard.run(mode, stop_after(1)).unwrap();
        assert_eq!(summary.counts.launched, 1);
        assert_eq!(yard.launched(), ["Crush"], "{mode:?}: no Drain oil");
        assert!(yard.is_held(), "{mode:?}");
    }
}

// ----- B: Lunch takes the operator Crush waits with ---------------------------------

fn lunch(b: &mut NetBuilder, at: Places) {
    b.transition(
        "Lunch",
        (TakeArc::new(at.operators).named("operator"),),
        (),
        |_: Lent<u32>| {},
    )
    .inline();
}

/// One operator, whom `Lunch` takes.
fn b_shape() -> Shape<'static> {
    Shape {
        operators: &[1],
        before: &lunch,
        ..Shape::default()
    }
}

#[test]
fn case_b_the_car_is_let_go_as_lunch_takes_the_operator_that_crush_needs() {
    for how in ["step", "fire"] {
        let mut yard = scrapyard(&b_shape());
        yard.launches(how);
        assert_eq!(yard.launched(), ["Lunch"], "{how}");
        assert!(!yard.is_held(), "{how}");
    }
}

#[test]
fn case_b_a_hold_that_stood_ends_as_lunch_takes_the_operator() {
    let mut yard = scrapyard(&b_shape());
    let lunch = yard.net.transition_named("Lunch").unwrap();
    yard.net.switch_off(lunch).unwrap();
    yard.step(&[]);
    assert!(yard.is_held(), "Crush waits");
    yard.net.switch_on(lunch).unwrap();
    yard.step(&["Lunch"]);
    assert!(!yard.is_held());
}

/// Car 2 is let go in time for its turn in that round.
#[test]
fn case_b_the_car_starts_its_next_job_in_the_round_in_which_lunch_takes_the_operator() {
    let mut yard = scrapyard(&b_shape());
    yard.radio_returns_at("Drain oil");
    yard.run(Mode::Concurrent, Limits::default()).unwrap();
    assert_eq!(yard.launched(), ["Lunch", "Drain oil"]);
}

/// `Book` waits for its launch: a fire that reserves works the holds out as it
/// ends too.
#[test]
fn case_b_a_reservation_of_the_operator_counts_as_a_launch() {
    let book = |b: &mut NetBuilder, at: Places| {
        b.transition(
            "Book",
            (TakeArc::new(at.operators).named("operator"),),
            (),
            |_: Lent<u32>| {},
        )
        .waits_for_launch();
    };
    for act in ["fire", "step"] {
        let mut yard = scrapyard(&Shape {
            operators: &[1],
            before: &book,
            ..Shape::default()
        });
        let booked = match act {
            "fire" => yard.net.fire(None).unwrap().expect("Book can fire"),
            _ => yard.net.step().unwrap().remove(0),
        };
        assert!(booked.is_reserved());
        assert!(!yard.is_held(), "{act}: Crush has no operator");
    }
}

// ----- C: Crush waits for car 2 as something else launches --------------------------

#[test]
fn case_c_a_round_that_a_limit_ends_holds_the_car_that_crush_waits_for() {
    for mode in [Mode::Concurrent, Mode::Sequential] {
        let mut yard = scrapyard(&c_with(&[1, 2], &nothing));
        yard.radio_returns_at("Weigh");
        let summary = yard.run(mode, stop_after(1)).unwrap();
        assert_eq!(summary.counts.launched, 1);
        assert_eq!(yard.launched(), ["Weigh"], "{mode:?}: no Drain oil");
        assert!(yard.is_held(), "{mode:?}");
    }
}

/// Fire after fire, each of which launches one firing at most.
#[test]
fn case_c_repeated_fires_hold_the_car_until_crush_takes_it() {
    let mut yard = scrapyard(&c_with(&[1, 2, 3], &nothing));
    for _ in 0..3 {
        yard.net.fire(None).unwrap().expect("Weigh can fire");
        assert!(yard.is_held());
    }
    assert_eq!(yard.net.fire(None).unwrap(), None, "Crush waits");
    assert_eq!(yard.launched(), ["Weigh"; 3], "no Drain oil");
    yard.remove_the_radio();
    assert!(yard.is_held(), "nothing has offered Crush yet");
    yard.net.fire(None).unwrap().expect("Crush can fire");
    assert_eq!(yard.launched(), ["Crush"], "no Drain oil");
    assert_eq!(yard.net.count(yard.at.yard.id()), 0);
}

/// Run after run, each ended by a limit of one launch. The first lands
/// `Remove radio` as it ends, as every run lands what is in flight; car 2 is
/// held on, and the next run's launch takes it.
#[test]
fn case_c_repeated_runs_each_ended_by_a_limit_hold_the_car_until_crush_takes_it() {
    for mode in [Mode::Concurrent, Mode::Sequential] {
        let mut yard = scrapyard(&c_with(&[1], &nothing));
        yard.radio_returns_at("Weigh");
        yard.run(mode, stop_after(1)).unwrap();
        assert!(yard.is_held(), "{mode:?}");
        yard.run(mode, stop_after(1)).unwrap();
        assert_eq!(yard.launched(), ["Weigh", "Crush"], "{mode:?}");
    }
}

// ----- what the instant of a run and a thread refused do ----------------------------

const NINE: SystemTime = SystemTime::UNIX_EPOCH;

/// A run whose instant passes as a step goes, `Tick` taking the clock past it,
/// ends without a failure, and leaves car 2 held still. Its last round, which
/// comes after, works the holds out too.
#[test]
fn case_a_and_c_a_round_that_the_run_s_instant_ends_checks_after_its_launch() {
    for takes_car_1 in [true, false] {
        let hand = ManualTime::new(NINE);
        let ticks = |b: &mut NetBuilder, at: Places| {
            b.clock(Clock::simulated(NINE).rate(1.0).source(hand.clone()));
            let hand = hand.clone();
            b.transition(
                "Tick",
                (TakeArc::new(at.loads).named("load"),),
                (),
                move |_: Lent<u32>| hand.move_on(Duration::from_secs(15)),
            )
            .inline();
        };
        // With car 1 in the yard, Crush takes it before Tick has its turn.
        let shape = Shape {
            idle_car: takes_car_1,
            loads: &[1, 2],
            before: if takes_car_1 { &nothing } else { &ticks },
            after: if takes_car_1 { &ticks } else { &nothing },
            ..Shape::default()
        };
        let mut yard = scrapyard(&shape);
        yard.radio_returns_at("Tick");
        let limits = Limits {
            until: Some(NINE + Duration::from_secs(10)),
            ..Limits::default()
        };
        yard.run(Mode::Concurrent, limits).unwrap();
        let expected: &[&str] = if takes_car_1 {
            &["Crush", "Tick"]
        } else {
            &["Tick"]
        };
        assert_eq!(yard.launched(), expected);
        assert!(yard.is_held(), "{takes_car_1}");
    }
}

fn no_thread(_: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    Err(std::io::Error::other("no threads here"))
}

/// `Paint`, which needs a thread, takes an operator.
fn paint(b: &mut NetBuilder, at: Places) {
    b.transition(
        "Paint",
        (TakeArc::new(at.operators).named("operator"),),
        (),
        |_: Lent<u32>| {},
    );
}

/// Where the system refuses `Paint` a thread with no call on one in flight, a
/// step the program asks for answers what it launched, which is no failure.
#[test]
fn case_a_a_step_that_a_refused_thread_ends_after_a_launch_checks_after_it() {
    let mut yard = scrapyard(&Shape {
        async_radio: true,
        ..a_with(&paint)
    });
    yard.net.set_thread_starter(no_thread);
    yard.step(&["Crush"]);
    assert!(yard.is_held());
    yard.gate.open();
    drop(yard.pool.take());
}

// ----- D: Tow moves car 2 ------------------------------------------------------------

/// `Tow` passes a car on from the yard to the street.
fn tow(b: &mut NetBuilder, at: Places) {
    b.transition(
        "Tow",
        (TakeArc::new(at.yard).named("car"),),
        (at.street.named("towed").passing_on("car"),),
        |car: Lent<Net>| (car.pass_on(),),
    )
    .inline();
}

fn d_shape() -> Shape<'static> {
    Shape {
        before: &tow,
        ..Shape::default()
    }
}

#[test]
fn case_d_a_car_that_tow_moves_is_not_held() {
    for how in ["step", "fire"] {
        let mut yard = scrapyard(&d_shape());
        yard.launches(how);
        assert_eq!(yard.net.count(yard.at.street.id()), 1, "{how}");
        assert!(!yard.is_held(), "{how}");
    }
}

#[test]
fn case_d_a_car_that_tow_moves_in_a_round_is_not_held() {
    for mode in [Mode::Concurrent, Mode::Sequential] {
        let mut yard = scrapyard(&d_shape());
        yard.radio_returns_at("Drain oil");
        yard.run(mode, Limits::default()).unwrap();
        assert_eq!(yard.launched(), ["Tow", "Drain oil"], "{mode:?}");
        assert!(!yard.is_held(), "{mode:?}");
    }
}

// ----- E: a fire by name -------------------------------------------------------------

#[test]
fn case_e_a_fire_by_name_applies_no_hold() {
    let mut yard = scrapyard(&c_with(&[1, 2], &nothing));
    let weigh = yard.net.transition_named("Weigh").unwrap();
    yard.net.fire(weigh).unwrap();
    assert!(!yard.is_held(), "Crush waits, and none stood");
}

#[test]
fn case_e_a_fire_by_name_releases_no_hold() {
    let mut yard = f_held(&[1, 2]);
    // Crush waits no more: it is no longer firable.
    yard.net.switch_off(yard.crush).unwrap();
    let weigh = yard.net.transition_named("Weigh").unwrap();
    yard.net.fire(weigh).unwrap();
    assert!(yard.is_held(), "one stood");
    yard.step(&["Weigh", "Weigh"]);
    assert!(!yard.is_held(), "a step releases it");
}

// ----- F: a hold that stands ---------------------------------------------------------

/// Car 2 held still for `Crush`, `loads` of `Weigh` left.
fn f_held(loads: &[u32]) -> Yard {
    let mut yard = scrapyard(&c_with(loads, &nothing));
    let weigh = yard.net.transition_named("Weigh").unwrap();
    yard.net.switch_off(weigh).unwrap();
    yard.step(&[]);
    yard.net.switch_on(weigh).unwrap();
    assert!(yard.is_held());
    yard
}

#[test]
fn case_f_a_hold_stays_while_crush_waits() {
    for loads in [&[][..], &[1]] {
        let mut yard = f_held(loads);
        yard.net.step().unwrap();
        assert!(yard.is_held(), "{loads:?}");
        yard.net.fire(None).unwrap();
        assert!(yard.is_held(), "{loads:?}");
        let mut yard = f_held(&[1, 2]);
        yard.radio_returns_once_landed("Weigh");
        yard.run(Mode::Concurrent, Limits::default()).unwrap();
        assert!(yard.launched().iter().all(|name| name != "Drain oil"));
        assert_eq!(yard.net.count(yard.at.yard.id()), 0, "Crush took car 2");
    }
}

#[test]
fn case_f_a_hold_is_released_once_crush_waits_no_more() {
    for act in ["step", "fire", "run", "run one at a time"] {
        // No longer firable.
        let mut yard = f_held(&[]);
        yard.net.switch_off(yard.crush).unwrap();
        yard.radio_returns_at("Drain oil");
        match act {
            "step" => drop(yard.net.step().unwrap()),
            "fire" => drop(yard.net.fire(None).unwrap()),
            "run" => drop(yard.run(Mode::Concurrent, Limits::default()).unwrap()),
            _ => drop(yard.run(Mode::Sequential, Limits::default()).unwrap()),
        }
        assert!(!yard.is_held(), "{act}");
    }
}

/// `Crush` is offered beside `Weigh`, which is chosen: car 2 is free from then on.
#[test]
fn case_f_a_hold_ends_as_crush_is_offered_though_weigh_is_chosen() {
    for act in ["fire", "limit"] {
        let mut yard = f_held(&[1]);
        yard.remove_the_radio();
        assert!(yard.is_held(), "{act}: nothing has offered Crush yet");
        match act {
            "fire" => drop(yard.net.fire(None).unwrap()),
            _ => drop(yard.run(Mode::Concurrent, stop_after(1)).unwrap()),
        }
        assert_eq!(yard.launched(), ["Weigh"], "{act}");
        assert!(!yard.is_held(), "{act}");
    }
}

// ----- before anything lands ---------------------------------------------------------

/// The holds are worked out after the last launch and before an inline firing
/// lands: `Hire` puts the operator `Crush` lacks as it lands, and the next step
/// holds car 2 still for it.
#[test]
fn what_an_inline_firing_puts_as_it_lands_is_for_the_next_step() {
    let hire = |b: &mut NetBuilder, at: Places| {
        b.transition(
            "Hire",
            (TakeArc::new(at.loads).named("load"),),
            (at.operators.named("operator"),),
            |load: Lent<u32>| (*load,),
        )
        .inline();
    };
    for act in ["step", "fire"] {
        let mut yard = scrapyard(&Shape {
            operators: &[],
            loads: &[1],
            before: &hire,
            ..Shape::default()
        });
        match act {
            "step" => drop(yard.net.step().unwrap()),
            _ => drop(yard.net.fire(None).unwrap()),
        }
        assert_eq!(yard.launched(), ["Hire"], "{act}");
        assert_eq!(yard.net.count(yard.at.operators.id()), 1, "{act}");
        assert!(!yard.is_held(), "{act}");
        yard.step(&[]);
        assert!(yard.is_held(), "{act}");
    }
}

// ----- a failure keeps the holds of the first offer ----------------------------------

/// How a call on the yard fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fails {
    Guard,
    Filter,
    BindingFunction,
    PriorityPanics,
    PriorityIsNoNumber,
    Timing,
    SelectorDeclines,
    SelectorPanics,
    SelectorAnswersAnother,
    NoSpawner,
    /// A failing limit on launches, of a run alone.
    Fuse,
    Observer,
}

impl Fails {
    const IN_A_STEP: [Fails; 10] = [
        Fails::Guard,
        Fails::Filter,
        Fails::BindingFunction,
        Fails::PriorityPanics,
        Fails::PriorityIsNoNumber,
        Fails::SelectorDeclines,
        Fails::SelectorPanics,
        Fails::SelectorAnswersAnother,
        Fails::NoSpawner,
        Fails::Observer,
    ];
    /// Declares what fails: `Inspect`, which takes the number a launch before
    /// it leaves at `from`, 2 or more, or the net's selector, asked again
    /// once a launch leaves it `Inspect` alone to choose.
    fn declare(self, b: &mut NetBuilder, from: PlaceRef<u32>, crush: &Arc<OnceLock<TransitionId>>) {
        let first = |number: &u32| {
            assert_eq!(*number, 1, "no answer today");
            true
        };
        if self == Fails::NoSpawner {
            b.transition_async(
                "Inspect",
                (TakeArc::new(from).named("number"),),
                (),
                |_: Loan<u32>| async {},
            );
            return;
        }
        if self == Fails::BindingFunction {
            b.transition(
                "Inspect",
                (ResetArc::new(from).at_least(1).named("numbers"),),
                (),
                |_: Vec<Lent<u32>>| {},
            )
            .inline()
            .binding_function(BindingFunction::function(
                "every",
                ("numbers",),
                ("numbers",),
                one_list(|numbers| {
                    assert_eq!(*numbers[0], 1, "no answer today");
                    Some((numbers.to_vec(),))
                }),
            ));
            return;
        }
        let mut arc = TakeArc::new(from);
        if self == Fails::Filter {
            arc = arc.filter(Filter::function("first", first));
        }
        let mut inspect = b.transition("Inspect", (arc.named("number"),), (), |_: Lent<u32>| {});
        inspect.inline();
        match self {
            Fails::Guard => {
                inspect.guard(Guard::function("first", ("number",), first));
            }
            Fails::PriorityPanics | Fails::PriorityIsNoNumber => {
                inspect.priority(Priority::function(
                    "first",
                    ("number",),
                    move |number: &u32| match number {
                        1 => 0.0,
                        _ if self == Fails::PriorityPanics => panic!("no answer today"),
                        _ => f64::NAN,
                    },
                ));
            }
            _ => {}
        }
        let crush = Arc::clone(crush);
        let choose = move |offered: &[Offered]| {
            if offered.len() > 1 {
                return Some(offered[0].transition);
            }
            assert!(self != Fails::SelectorPanics, "no answer today");
            crush
                .get()
                .copied()
                .filter(|_| self == Fails::SelectorAnswersAnother)
        };
        if matches!(
            self,
            Fails::SelectorDeclines | Fails::SelectorPanics | Fails::SelectorAnswersAnother
        ) {
            b.selector(Selector::function("the first of two", (), choose));
        }
    }

    /// The words the failure says.
    fn says(self) -> &'static str {
        match self {
            Fails::PriorityIsNoNumber => "NaN",
            Fails::SelectorDeclines => "chose nothing",
            Fails::SelectorAnswersAnother => "answers with one of them",
            Fails::NoSpawner => "no spawner",
            Fails::Fuse => "1",
            _ => "no answer today",
        }
    }

    /// Prepares the net that was built for this failure.
    fn prepare(self, yard: &mut Yard) {
        if self == Fails::Observer {
            yard.net.observe_with(
                |event, way, _| {
                    let launched = matches!(event, Event::Launched { .. }) && way.is_empty();
                    assert!(!launched, "no answer today");
                },
                Observing {
                    inside: Inside::Yes,
                    stop_on_failure: true,
                },
            );
        }
    }

    /// Asserts that `call` fails as this says, with an error or a panic.
    fn meets(self, call: impl FnOnce() -> Result<(), String>) {
        let said = match catch_unwind(AssertUnwindSafe(call)) {
            Ok(ended) => ended.expect_err("the call fails"),
            Err(panic) => panic
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| panic.downcast_ref::<&str>().map(|&said| said.to_owned()))
                .unwrap_or_default(),
        };
        assert!(said.contains(self.says()), "{self:?}: {said}");
    }
}

/// Ties what a binding function answers to what it is handed.
fn one_list<F>(f: F) -> F
where
    F: for<'a> Fn(Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)>,
{
    f
}

/// Case A or case C, ended by each failure once `first` has launched: whether
/// car 2 is held still afterwards. A thread refused a run with none in flight
/// is tested beside the driver, which can be given no worker.
fn ended_by_a_failure(first: &'static str, act: &str, kinds: &[Fails], held: bool) {
    for &fails in kinds {
        let crush = Arc::new(OnceLock::new());
        // Inspect takes what the first launch takes, so that it is asked again
        // of the next.
        let fail = |b: &mut NetBuilder, at: Places| {
            let from = if first == "Crush" {
                at.operators
            } else {
                at.loads
            };
            fails.declare(b, from, &crush);
        };
        let shape = if first == "Crush" {
            a_with(&fail)
        } else {
            c_with(&[1, 2], &fail)
        };
        let mut yard = scrapyard(&shape);
        crush.set(yard.crush).unwrap();
        yard.radio_returns_at(first);
        fails.prepare(&mut yard);
        fails.meets(|| match act {
            "step" => yard.net.step().map(drop).map_err(|error| error.to_string()),
            _ => {
                let limits = Limits {
                    error_after_n_firings: (fails == Fails::Fuse).then_some(1),
                    ..Limits::default()
                };
                yard.run(Mode::Concurrent, limits)
                    .map(drop)
                    .map_err(|error| error.to_string())
            }
        });
        assert_eq!(yard.launched(), [first], "{fails:?}, {act}");
        assert_eq!(yard.is_held(), held, "{fails:?}, {act}");
    }
}

/// `Crush` was offered at the first offer, and so held nothing.
#[test]
fn case_a_a_step_that_ends_in_a_failure_holds_nothing() {
    ended_by_a_failure("Crush", "step", &Fails::IN_A_STEP, false);
}

#[test]
fn case_a_a_round_that_ends_in_a_failure_holds_nothing() {
    ended_by_a_failure("Crush", "run", &Fails::IN_A_STEP, false);
}

#[test]
fn case_a_a_round_that_the_run_s_failing_limit_ends_holds_nothing() {
    ended_by_a_failure("Crush", "run", &[Fails::Fuse], false);
}

#[test]
fn case_c_a_step_that_ends_in_a_failure_holds_the_car_by_its_first_check() {
    ended_by_a_failure("Weigh", "step", &Fails::IN_A_STEP, true);
}

#[test]
fn case_c_a_round_that_ends_in_a_failure_holds_the_car_by_its_first_check() {
    ended_by_a_failure("Weigh", "run", &Fails::IN_A_STEP, true);
}

#[test]
fn case_c_a_round_that_the_run_s_failing_limit_ends_holds_the_car_by_its_first_check() {
    ended_by_a_failure("Weigh", "run", &[Fails::Fuse], true);
}

/// No function is on a thread and nothing was launched, so the refusal is an
/// error: the car is held by the first offer.
#[test]
fn case_c_a_step_refused_its_first_thread_holds_the_car_by_its_first_check() {
    for how in ["step", "fire"] {
        let mut yard = scrapyard(&Shape {
            async_radio: true,
            after: &paint,
            ..Shape::default()
        });
        yard.net.set_thread_starter(no_thread);
        let refused = match how {
            "step" => yard.net.step().map(drop),
            _ => yard.net.fire(None).map(drop),
        };
        assert!(
            matches!(refused, Err(NetError::ThreadUnavailable(_))),
            "{how}"
        );
        assert_eq!(yard.launched(), [""; 0], "{how}");
        assert!(yard.is_held(), "{how}");
        yard.gate.open();
        drop(yard.pool.take());
    }
}

/// A fire has one launch, so what fails after its first offer is its choice,
/// the start of its function, or an observer told of the launch.
#[test]
fn a_fire_that_ends_in_a_failure_keeps_the_holds_of_its_first_offer() {
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Ends {
        Selector,
        NoSpawner,
        WouldBlock,
        Observer,
    }
    for (ends, takes_car_1) in [
        Ends::Selector,
        Ends::NoSpawner,
        Ends::WouldBlock,
        Ends::Observer,
    ]
    .into_iter()
    .flat_map(|ends| [(ends, true), (ends, false)])
    {
        let more = |b: &mut NetBuilder, at: Places| match ends {
            Ends::Selector => {
                b.selector(Selector::function("none", (), |_: &[Offered]| None));
            }
            Ends::NoSpawner | Ends::WouldBlock => {
                b.transition_async(
                    "Send",
                    (TakeArc::new(at.loads).named("load"),),
                    (),
                    |_: Loan<u32>| async {},
                );
                b.selector(Selector::function("last", (), |offered: &[Offered]| {
                    offered.last().map(|offered| offered.transition)
                }));
            }
            Ends::Observer => {}
        };
        let mut yard = scrapyard(&Shape {
            idle_car: takes_car_1,
            before: if takes_car_1 { &nothing } else { &weigh },
            loads: &[1],
            after: &more,
            ..Shape::default()
        });
        let executor = ByHand::new();
        let launch = match ends {
            Ends::WouldBlock => {
                yard.net.set_spawner(executor.spawner()).unwrap();
                Launch::WAIT
            }
            _ => Launch::default(),
        };
        if ends == Ends::Observer {
            Fails::Observer.prepare(&mut yard);
        }
        let failed = catch_unwind(AssertUnwindSafe(|| yard.net.fire_with(None, launch)));
        assert!(!matches!(failed, Ok(Ok(_))), "{ends:?}");
        assert_eq!(yard.is_held(), !takes_car_1, "{ends:?}");
    }
}

/// A step or a fire whose first offer cannot be made changes nothing.
#[test]
fn a_step_whose_first_offer_fails_changes_no_hold() {
    let refuses = |b: &mut NetBuilder, at: Places| {
        b.transition(
            "Inspect",
            (TakeArc::new(at.loads).named("load"),),
            (),
            |_: Lent<u32>| {},
        )
        .inline()
        .guard(Guard::function("never", ("load",), |_: &u32| {
            panic!("no answer today")
        }));
    };
    for act in ["step", "fire", "run"] {
        for stands in [false, true] {
            let mut yard = scrapyard(&Shape {
                after: &refuses,
                ..Shape::default()
            });
            if stands {
                yard.step(&[]);
            }
            yard.net.put(yard.at.loads, 1);
            if stands {
                // It would be released, were the offer made.
                yard.net.switch_off(yard.crush).unwrap();
            }
            let gate = yard.gate.clone();
            Fails::Guard.meets(|| match act {
                "step" => yard.net.step().map(drop).map_err(|error| error.to_string()),
                "fire" => yard
                    .net
                    .fire(None)
                    .map(drop)
                    .map_err(|error| error.to_string()),
                _ => {
                    gate.open();
                    yard.run(Mode::Concurrent, Limits::default())
                        .map(drop)
                        .map_err(|error| error.to_string())
                }
            });
            assert_eq!(yard.is_held(), stands, "{act}");
        }
    }
}

/// What a function of a transition fails as, asked of an operator but the first.
const OF_AN_OPERATOR: [Fails; 5] = [
    Fails::Guard,
    Fails::Filter,
    Fails::BindingFunction,
    Fails::PriorityPanics,
    Fails::PriorityIsNoNumber,
];

/// The operators each function that judges them was asked of, in order.
type Asked = Arc<Mutex<Vec<u32>>>;

/// What takes the operator of `Crush`, or of `Press` where `PRESS`: an arc whose
/// filter fails of any but the first, where that is what `fails`, and notes whom
/// it is asked of.
fn operator_arc<const PRESS: bool>(
    fails: Fails,
    asked: &Asked,
    from: PlaceRef<u32>,
) -> TakeArc<u32> {
    let arc = TakeArc::new(from);
    if fails != Fails::Filter {
        return arc;
    }
    let judge = judge::<PRESS>(asked);
    arc.filter(Filter::function(
        name::<PRESS>(fails),
        move |number: &u32| judge(*number),
    ))
}

/// The name of a function, each kind of each transition another function.
fn name<const PRESS: bool>(fails: Fails) -> String {
    format!("{fails:?} of {}", if PRESS { "Press" } else { "Crush" })
}

/// Notes whom it is asked of, and fails of any operator but the first.
fn judge<const PRESS: bool>(asked: &Asked) -> impl Fn(u32) -> bool + Send + Sync + use<PRESS> {
    let asked = Arc::clone(asked);
    move |number| {
        asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(number);
        assert_eq!(number, 1, "no answer today");
        true
    }
}

/// Declares, but for a filter, the function of `transition` that `fails` so, asked
/// of its arc `operator`.
fn judges<const PRESS: bool>(transition: &mut TransitionBuilder<'_>, fails: Fails, asked: &Asked) {
    let judge = judge::<PRESS>(asked);
    let name = name::<PRESS>(fails);
    match fails {
        Fails::Guard => {
            let ask = move |number: &u32| judge(*number);
            transition.guard(Guard::function(name, ("operator",), ask));
        }
        Fails::BindingFunction => {
            transition.binding_function(BindingFunction::function(
                name,
                ("operator",),
                ("operator",),
                one_list(move |operators| {
                    judge(*operators[0]);
                    Some((vec![operators[0]],))
                }),
            ));
        }
        Fails::PriorityPanics => {
            let ask = move |number: &u32| f64::from(u8::from(!judge(*number)));
            transition.priority(Priority::function(name, ("operator",), ask));
        }
        Fails::PriorityIsNoNumber => {
            let asked = Arc::clone(asked);
            let ask = move |number: &u32| {
                asked.lock().unwrap().push(*number);
                if *number == 1 { 0.0 } else { f64::NAN }
            };
            transition.priority(Priority::function(name, ("operator",), ask));
        }
        Fails::Timing => {
            transition.timing(Timing::function(name, (), move |start| {
                judge(2);
                Some(start)
            }));
        }
        _ => {}
    }
}

/// Every act that chooses for itself.
const ACTS: [&str; 4] = ["step", "fire", "run", "run one at a time"];

impl Yard {
    /// `act`, a failure in its words.
    fn acts(&mut self, act: &str, limits: Limits) -> Result<(), String> {
        let said = |error: NetError| error.to_string();
        match act {
            "step" => self.net.step().map(drop).map_err(said),
            "fire" => self.net.fire(None).map(drop).map_err(said),
            "run" => (self.run(Mode::Concurrent, limits).map(drop)).map_err(|e| e.to_string()),
            _ => (self.run(Mode::Sequential, limits).map(drop)).map_err(|e| e.to_string()),
        }
    }

    /// A scrapyard with two operators, of whom `Lunch` takes the first, and
    /// whose `Crush` has a function that `fails` of the second.
    fn with_lunch(fails: Fails, asked: &Asked) -> Yard {
        let mut yard = scrapyard(&Shape {
            operators: &[1, 2],
            before: &lunch,
            crush: &|crush, _| judges::<false>(crush, fails, asked),
            operator: &|from| operator_arc::<false>(fails, asked, from),
            ..Shape::default()
        });
        yard.net.check_kept_answers(false);
        yard
    }
}

/// `Lunch` takes the operator `Crush` waits with, and a function of `Crush` fails
/// of the other as the holds are worked out: the act fails with that, `Lunch`
/// having launched and landed. Car 2 is held as by the first offer, and the next
/// step asks again only what failed, and fails too.
#[test]
fn a_function_that_fails_in_the_check_after_the_last_launch_fails_the_step_there() {
    for fails in OF_AN_OPERATOR {
        for act in ACTS {
            let asked = Asked::default();
            let mut yard = Yard::with_lunch(fails, &asked);
            yard.radio_returns_at("Lunch");
            fails.meets(|| yard.acts(act, Limits::default()));
            assert_eq!(yard.launched(), ["Lunch"], "{fails:?}, {act}");
            assert_eq!(yard.net.counts().landed, 1, "{fails:?}, {act}");
            assert_eq!(
                yard.net.count(yard.at.operators.id()),
                1,
                "{fails:?}, {act}"
            );
            assert!(yard.is_held(), "{fails:?}, {act}: by the first offer");
            for times in 1..3 {
                let so_far = [&[1][..], &[2].repeat(times)].concat();
                assert_eq!(*asked.lock().unwrap(), so_far, "{fails:?}, {act}");
                fails.meets(|| yard.acts("step", Limits::default()));
                assert_eq!(yard.launched(), [""; 0], "{fails:?}, {act}");
                assert!(yard.is_held(), "{fails:?}, {act}");
            }
        }
    }
}

/// `Lunch` and `Weigh` can launch, and the priority of `Crush`, which waits for car 2,
/// fails for the operator that `Lunch` leaves. The step launches both of them, and
/// then fails in the check, which needs that priority.
#[test]
fn a_step_launches_all_it_can_before_the_priority_of_a_waiting_transition_fails_it() {
    for fails in [Fails::PriorityPanics, Fails::PriorityIsNoNumber] {
        let asked = Asked::default();
        let lunch_and_weigh = |b: &mut NetBuilder, at: Places| {
            lunch(b, at);
            weigh(b, at);
        };
        let mut yard = scrapyard(&Shape {
            operators: &[1, 2],
            loads: &[1],
            before: &lunch_and_weigh,
            crush: &|crush, _| judges::<false>(crush, fails, &asked),
            ..Shape::default()
        });
        yard.net.check_kept_answers(false);
        fails.meets(|| yard.acts("step", Limits::default()));
        assert_eq!(yard.launched(), ["Lunch", "Weigh"], "{fails:?}");
        assert_eq!(*asked.lock().unwrap(), [1, 2], "{fails:?}: once each");
        assert!(yard.is_held(), "{fails:?}: by the first offer");
    }
}

/// `Crush`, whose timing fails, held back by the last load, which `Weigh` takes.
fn where_a_timing_fails(asked: &Asked) -> Yard {
    let mut yard = scrapyard(&Shape {
        crush: &|crush, at| {
            crush.inhibitor(InhibitorArc::new(at.loads).named("loads"));
            judges::<false>(crush, Fails::Timing, asked);
        },
        ..c_with(&[1], &nothing)
    });
    yard.net.check_kept_answers(false);
    yard
}

/// The same of a timing, which is asked as a launch enables its transition, and
/// again by the next step.
#[test]
fn a_timing_that_fails_in_the_check_after_the_last_launch_fails_the_step_there() {
    for act in ACTS {
        let asked = Asked::default();
        let mut yard = where_a_timing_fails(&asked);
        yard.radio_returns_at("Weigh");
        Fails::Timing.meets(|| yard.acts(act, Limits::default()));
        assert_eq!(yard.launched(), ["Weigh"], "{act}");
        assert_eq!(yard.net.count(yard.at.loads.id()), 0, "{act}: landed");
        assert!(
            !yard.is_held(),
            "{act}: Crush was not enabled at the first offer"
        );
        assert_eq!(asked.lock().unwrap().len(), 1, "{act}");
        Fails::Timing.meets(|| yard.acts("step", Limits::default()));
        assert_eq!(asked.lock().unwrap().len(), 2, "{act}");
    }
}

/// Two operators, `Lunch` as `declares` says, and `Crush`, whose guard fails of the
/// second operator.
fn with_a_bad_operator_left(declares: More) -> Yard {
    let asked = Asked::default();
    scrapyard(&Shape {
        operators: &[1, 2],
        before: declares,
        crush: &|crush, _| judges::<false>(crush, Fails::Guard, &asked),
        ..Shape::default()
    })
}

/// `Lunch` fails as it lands, which is told beside the check's failure.
#[test]
fn a_check_after_the_last_launch_that_fails_lands_what_has_returned() {
    let breaks = |b: &mut NetBuilder, at: Places| {
        let arcs = (TakeArc::new(at.operators).named("operator"),);
        b.transition("Lunch", arcs, (), |_: Lent<u32>| {
            Err::<(), _>(std::io::Error::other("closed"))
        })
        .inline();
    };
    for act in ACTS {
        let mut yard = with_a_bad_operator_left(&breaks);
        yard.radio_returns_at("Lunch");
        Fails::Guard.meets(|| yard.acts(act, Limits::default()));
        assert_eq!(yard.launched(), ["Lunch"], "{act}");
        let told: Vec<String> = (yard.net.failed_beside_call_error().iter())
            .map(|failed| failed.error.to_string())
            .collect();
        assert_eq!(told, ["closed"], "{act}");
        assert_eq!(yard.net.counts().failed, 1, "{act}");
        assert_eq!(
            yard.net.count(yard.at.operators.id()),
            2,
            "{act}: it is back"
        );
        assert!(yard.is_held(), "{act}: by the first offer");
    }
}

/// The first try of `Lunch` fails, and its next is due at once: a later call's.
#[test]
fn a_check_after_the_last_launch_that_fails_launches_no_try_more() {
    for act in STEP_AND_FIRE {
        let tried = Arc::new(AtomicUsize::new(0));
        let breaks = |b: &mut NetBuilder, at: Places| {
            let tried = Arc::clone(&tried);
            let arcs = (TakeArc::new(at.operators).named("operator"),);
            b.transition("Lunch", arcs, (), move |_: Lent<u32>| {
                tried.fetch_add(1, Ordering::SeqCst);
                Err::<(), _>(std::io::Error::other("closed"))
            })
            .inline()
            .tries(2)
            .wait_between_tries(Timing::after(Duration::ZERO));
        };
        let mut yard = with_a_bad_operator_left(&breaks);
        Fails::Guard.meets(|| yard.acts(act, Limits::default()));
        assert_eq!(tried.load(Ordering::SeqCst), 1, "{act}");
    }
}

#[test]
fn a_check_after_the_last_launch_that_fails_waits_for_no_function_still_running() {
    for act in STEP_AND_FIRE {
        let held = Gate::new();
        let eats = |b: &mut NetBuilder, at: Places| {
            let held = held.clone();
            let arcs = (TakeArc::new(at.operators).named("operator"),);
            b.transition("Lunch", arcs, (), move |_: Lent<u32>| held.pass());
        };
        let mut yard = with_a_bad_operator_left(&eats);
        Fails::Guard.meets(|| yard.acts(act, Limits::default()));
        assert_eq!(yard.launched(), ["Lunch"], "{act}");
        assert_eq!(yard.net.firings_in_flight().len(), 1, "{act}: at lunch");
        assert!(yard.net.failed_beside_call_error().is_empty(), "{act}");
        held.open();
    }
}

/// The limit on launches ends no round whose check after its last launch fails:
/// the run gives that failure.
#[test]
fn a_run_that_reaches_its_limit_on_launches_fails_where_the_check_after_its_last_launch_fails() {
    for mode in [Mode::Concurrent, Mode::Sequential] {
        for fails in OF_AN_OPERATOR.into_iter().chain([Fails::Timing]) {
            let asked = Asked::default();
            let (mut yard, launches) = match fails {
                Fails::Timing => (where_a_timing_fails(&asked), "Weigh"),
                _ => (Yard::with_lunch(fails, &asked), "Lunch"),
            };
            yard.radio_returns_at(launches);
            fails.meets(|| {
                let ended = yard.run(mode, stop_after(1));
                ended.map(drop).map_err(|error| error.to_string())
            });
            assert_eq!(yard.launched(), [launches], "{mode:?}, {fails:?}");
            assert_eq!(
                yard.is_held(),
                fails != Fails::Timing,
                "{mode:?}, {fails:?}"
            );
        }
    }
}

/// The error of a priority that is no number has the summary of the run. A guard
/// that panics ends the run with its panic, which has none, and the net has the
/// count.
#[test]
fn the_error_of_a_run_counts_the_firing_that_its_failed_round_launched() {
    for mode in [Mode::Concurrent, Mode::Sequential] {
        for fails in [Fails::Guard, Fails::PriorityIsNoNumber] {
            let mut yard = Yard::with_lunch(fails, &Asked::default());
            yard.radio_returns_at("Lunch");
            let mut counted = None;
            fails.meets(|| match yard.run(mode, Limits::default()) {
                Err(DriverError::SelectionFailed { summary, error }) => {
                    counted = Some(summary.counts.launched);
                    Err(error.to_string())
                }
                other => other.map(drop).map_err(|error| error.to_string()),
            });
            let summed = (fails == Fails::PriorityIsNoNumber).then_some(1);
            assert_eq!(counted, summed, "{mode:?}, {fails:?}");
            assert_eq!(yard.net.counts().launched, 1, "{mode:?}, {fails:?}");
            assert_eq!(yard.launched(), ["Lunch"], "{mode:?}, {fails:?}");
            assert!(yard.is_held(), "{mode:?}, {fails:?}");
        }
    }
}

/// `Crush` and `Press` each take a car and an operator, and a function of each
/// fails of the second: the first declared fails the act, and the other is asked
/// nothing.
#[test]
fn the_check_after_the_last_launch_stops_at_the_first_failure_in_the_order_declared() {
    for crush_first in [true, false] {
        for (of_crush, of_press) in OF_AN_OPERATOR
            .into_iter()
            .flat_map(|one| OF_AN_OPERATOR.map(|other| (one, other)))
        {
            for act in ["step", "fire"] {
                let (crush_asked, press_asked) = (Asked::default(), Asked::default());
                let press = |b: &mut NetBuilder, at: Places| {
                    let arcs = (
                        TakeArc::new(at.yard).named("car"),
                        operator_arc::<true>(of_press, &press_asked, at.operators)
                            .named("operator"),
                    );
                    let mut press =
                        b.transition("Press", arcs, (), |_: Lent<Net>, _: Lent<u32>| {});
                    judges::<true>(press.inline(), of_press, &press_asked);
                };
                let first = |b: &mut NetBuilder, at: Places| {
                    lunch(b, at);
                    if !crush_first {
                        press(b, at);
                    }
                };
                let last = |b: &mut NetBuilder, at: Places| {
                    if crush_first {
                        press(b, at);
                    }
                };
                let mut yard = scrapyard(&Shape {
                    operators: &[1, 2],
                    before: &first,
                    after: &last,
                    crush: &|crush, _| judges::<false>(crush, of_crush, &crush_asked),
                    operator: &|from| operator_arc::<false>(of_crush, &crush_asked, from),
                    ..Shape::default()
                });
                yard.net.check_kept_answers(false);
                let case = format!("{of_crush:?}, {of_press:?}, {crush_first}, {act}");
                let (fails, first, other) = if crush_first {
                    (of_crush, &crush_asked, &press_asked)
                } else {
                    (of_press, &press_asked, &crush_asked)
                };
                fails.meets(|| yard.acts(act, Limits::default()));
                assert_eq!(yard.launched(), ["Lunch"], "{case}");
                assert_eq!(*first.lock().unwrap(), [1, 2], "{case}");
                assert_eq!(*other.lock().unwrap(), [1], "{case}");
            }
        }
    }
}

/// A transition beside `Crush` that takes no car, and is enabled by the launch
/// of `Haul`, which takes the last load: the check is the first to ask it.
#[derive(Debug, Clone, Copy)]
struct Beside {
    name: &'static str,
    /// Its priority, a number, or a function that answers one.
    rank: Rank,
    /// Whether its delay, of nothing, has it due at once.
    timed: bool,
    /// Which of its functions fails, its guard or its priority, if one does.
    fails: Option<Fails>,
}

#[derive(Debug, Clone, Copy)]
enum Rank {
    Number(f64),
    Function(f64),
}

impl Beside {
    fn declare(self, b: &mut NetBuilder, at: Places, asked: &AskedOf) {
        let Beside {
            name, rank, fails, ..
        } = self;
        let permits = b.place::<u32>(format!("Permits of {name}"));
        b.seed(permits, [1]);
        let arcs = (TakeArc::new(permits).named("permit"),);
        let mut beside = b.transition(name, arcs, (), |_: Lent<u32>| {});
        let noted = Arc::clone(asked);
        beside
            .inline()
            .inhibitor(InhibitorArc::new(at.loads).named("loads"))
            .guard(Guard::function("any", ("permit",), move |_: &u32| {
                noted
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(name);
                assert!(fails != Some(Fails::Guard), "{name} has no answer today");
                true
            }));
        if self.timed {
            beside.timing(Timing::after(Duration::ZERO));
        }
        match rank {
            Rank::Number(number) => beside.priority(number),
            Rank::Function(number) => {
                beside.priority(Priority::function("rank", ("permit",), move |_: &u32| {
                    assert!(fails.is_none(), "{name} has no answer today");
                    number
                }))
            }
        };
    }
}

/// The names of the transitions whose guard was asked, in order.
type AskedOf = Arc<Mutex<Vec<&'static str>>>;

/// The yard in which `Haul` takes an operator and the last load, which leaves
/// `Crush` waiting for car 2 and enables what is declared `before` it and `after`.
fn hauling(crush: Declares, (before, after): (&[Beside], &[Beside]), asked: &AskedOf) -> Yard {
    let first = |b: &mut NetBuilder, at: Places| {
        let arcs = (
            TakeArc::new(at.operators).named("operator"),
            TakeArc::new(at.loads).named("load"),
        );
        b.transition("Haul", arcs, (), |_: Lent<u32>, _: Lent<u32>| {})
            .inline();
        before.iter().for_each(|each| each.declare(b, at, asked));
    };
    let last = |b: &mut NetBuilder, at: Places| {
        after.iter().for_each(|each| each.declare(b, at, asked));
    };
    let mut yard = scrapyard(&Shape {
        operators: &[1, 2],
        loads: &[1],
        before: &first,
        after: &last,
        crush,
        ..Shape::default()
    });
    yard.net.check_kept_answers(false);
    yard
}

/// What the check comes to in that yard: the words of its failure, or whether car 2
/// is held; and whom it asked.
fn beside_crush(
    act: &str,
    crush: Declares,
    besides: (&[Beside], &[Beside]),
) -> (Result<bool, String>, Vec<&'static str>) {
    let asked = AskedOf::default();
    let mut yard = hauling(crush, besides, &asked);
    let ended = catch_unwind(AssertUnwindSafe(|| yard.acts(act, Limits::default())));
    let ended = ended.unwrap_or_else(|panic| Err(panic.downcast_ref::<String>().unwrap().clone()));
    assert_eq!(yard.launched(), ["Haul"]);
    let asked = asked.lock().unwrap_or_else(PoisonError::into_inner).clone();
    if ended.is_err() {
        assert!(yard.is_held(), "by the first offer");
    }
    (ended.map(|()| yard.is_held()), asked)
}

const STEP_AND_FIRE: [&str; 2] = ["step", "fire"];

/// `Haul` takes an operator and the last load, which leaves `Crush` waiting and
/// enables the others. The check asks, of those that could outrank
/// `Crush`, first each whose priority is a function, in the order declared, and
/// then the others from the highest number down, until one is found to.
#[test]
fn the_check_after_the_last_launch_asks_for_a_waiting_transition_what_could_come_before_it() {
    let beside = |name, rank, fails| Beside {
        name,
        rank,
        timed: false,
        fails,
    };
    let guard = Some(Fails::Guard);
    let (number, function) = (Rank::Number, Rank::Function);
    let plain: Declares = &|_, _| {};
    let fails_itself: Declares = &|crush, _| {
        crush.guard(Guard::function("first", ("operator",), |operator: &u32| {
            assert_eq!(*operator, 1, "Crush has no answer today");
            true
        }));
    };
    type Case<'c> = (
        &'c str,
        Declares<'c>,
        &'c [Beside],
        &'c [Beside],
        Result<bool, &'c str>,
        &'c [&'c str],
    );
    let cases: &[Case] = &[
        (
            "one that ranks above",
            plain,
            &[],
            &[beside("Scan", number(1.0), guard)],
            Err("Scan"),
            &["Scan"],
        ),
        (
            "one of a priority that is a function",
            plain,
            &[],
            &[beside("Scan", function(-1.0), guard)],
            Err("Scan"),
            &["Scan"],
        ),
        (
            "a priority that fails",
            plain,
            &[],
            &[beside("Scan", function(-1.0), Some(Fails::PriorityPanics))],
            Err("Scan"),
            &["Scan"],
        ),
        (
            "a timed one that ranks above, due before it",
            plain,
            &[],
            &[Beside {
                timed: true,
                ..beside("Scan", number(1.0), guard)
            }],
            Err("Scan"),
            &["Scan"],
        ),
        (
            "a function's before a number's",
            plain,
            &[beside("Sort", number(5.0), guard)],
            &[beside("Scan", function(0.0), guard)],
            Err("Scan"),
            &["Scan"],
        ),
        (
            "the highest number first",
            plain,
            &[beside("Sort", number(1.0), guard)],
            &[beside("Scan", number(2.0), guard)],
            Err("Scan"),
            &["Scan"],
        ),
        (
            "none below one found to outrank it",
            plain,
            &[beside("Sort", number(1.0), guard)],
            &[beside("Scan", number(2.0), None)],
            Ok(false),
            &["Scan"],
        ),
        (
            "its own first",
            fails_itself,
            &[beside("Sort", number(1.0), guard)],
            &[beside("Scan", function(0.0), guard)],
            Err("Crush"),
            &[],
        ),
    ];
    for &(what, crush, before, after, comes_to, asks) in cases {
        for act in STEP_AND_FIRE {
            let (ended, asked) = beside_crush(act, crush, (before, after));
            match (&ended, comes_to) {
                (Err(said), Err(whose)) => assert!(
                    said.contains(&format!("{whose} has no answer today")),
                    "{what}, {act}: {said}"
                ),
                (Ok(held), Ok(holds)) => assert_eq!(*held, holds, "{what}, {act}"),
                _ => panic!("{what}, {act}: {ended:?}"),
            }
            assert_eq!(asked, asks, "{what}, {act}");
        }
    }
}

/// `Open`, inline, takes the last load.
fn open(b: &mut NetBuilder, at: Places) {
    let arcs = (TakeArc::new(at.loads).named("load"),);
    b.transition("Open", arcs, (), |_: Lent<u32>| {}).inline();
}

/// `name`, which takes no car, enabled once a launch has the last load, and whose
/// function `fails` of its one token. A `rank` is its number.
fn another(
    b: &mut NetBuilder,
    at: Places,
    (name, fails, rank): (&str, Fails, Option<f64>),
    asked: &Asked,
) {
    let form = b.place::<u32>(format!("{name} form"));
    b.seed(form, [2]);
    let arcs = (operator_arc::<true>(fails, asked, form).named("operator"),);
    let mut another = b.transition(name, arcs, (), |_: Lent<u32>| {});
    another
        .inline()
        .inhibitor(InhibitorArc::new(at.loads).named("loads"));
    if let Some(rank) = rank {
        another.priority(rank);
    }
    judges::<true>(&mut another, fails, asked);
}

/// `Open` enables `Inspect`, of number 1 or whose priority is a function.
#[test]
fn each_function_of_one_that_could_outrank_a_waiting_transition_can_fail_the_check_after_the_last_launch()
 {
    for fails in OF_AN_OPERATOR.into_iter().chain([Fails::Timing]) {
        let by_function = matches!(fails, Fails::PriorityPanics | Fails::PriorityIsNoNumber);
        let rank = (!by_function).then_some(1.0);
        let asked = Asked::default();
        let inspect = |b: &mut NetBuilder, at: Places| {
            open(b, at);
            another(b, at, ("Inspect", fails, rank), &asked);
        };
        let mut yard = scrapyard(&Shape {
            loads: &[1],
            after: &inspect,
            ..Shape::default()
        });
        yard.net.check_kept_answers(false);
        fails.meets(|| yard.acts("step", Limits::default()));
        assert_eq!(yard.launched(), ["Open"], "{fails:?}");
        assert_eq!(*asked.lock().unwrap(), [2], "{fails:?}");
        assert!(yard.is_held(), "{fails:?}: by the first offer");
    }
}

/// `Look`, reserved with idle car 1, which it reads: `Crush`, with no other car in
/// the yard, waits for that reservation alone.
fn look(b: &mut NetBuilder, at: Places) {
    let arcs = (ReadArc::new(at.yard).named("car"),);
    b.transition("Look", arcs, (), |_: &Net| {})
        .inline()
        .waits_for_launch();
}

/// A yard with a function that fails whose answer no hold needs. An act on it, a run
/// at its limit of one launch, ends without a failure.
struct NoHoldNeeds {
    what: String,
    yard: Yard,
    /// What the act launches.
    launches: &'static str,
    /// Whether car 2 is then held.
    held: bool,
    /// How often the function has failed by now.
    failures: Box<dyn Fn() -> usize>,
    /// How often it has as the act ends: once for a timing, which is asked as its
    /// transition is enabled.
    by_then: usize,
}

/// Each function that fails, where no hold needs its answer.
fn no_hold_needs() -> Vec<NoHoldNeeds> {
    let mut cases = Vec::new();
    for rank in [0.0, -1.0] {
        for before in [true, false] {
            let asked = AskedOf::default();
            let scan = [Beside {
                name: "Scan",
                rank: Rank::Number(rank),
                timed: false,
                fails: Some(Fails::Guard),
            }];
            let besides = if before {
                (&scan[..], &[][..])
            } else {
                (&[][..], &scan[..])
            };
            cases.push(NoHoldNeeds {
                what: format!("Scan, of number {rank}, before Crush: {before}"),
                yard: hauling(&|_, _| {}, besides, &asked),
                launches: "Haul",
                held: true,
                failures: Box::new(move || {
                    asked.lock().unwrap_or_else(PoisonError::into_inner).len()
                }),
                by_then: 0,
            });
        }
    }
    let mut case = |what: &str, launches, held, shape: Shape, asked: &Asked| {
        let mut yard = scrapyard(&shape);
        yard.net.check_kept_answers(false);
        let asked = Arc::clone(asked);
        cases.push(NoHoldNeeds {
            what: what.to_owned(),
            yard,
            launches,
            held,
            failures: Box::new(move || {
                let asked = asked.lock().unwrap_or_else(PoisonError::into_inner);
                asked.iter().filter(|&&operator| operator != 1).count()
            }),
            by_then: usize::from(what.ends_with("Timing")),
        });
    };
    for fails in [Fails::Filter, Fails::BindingFunction, Fails::Timing] {
        let asked = Asked::default();
        let paint = |b: &mut NetBuilder, at: Places| {
            open(b, at);
            another(b, at, ("Paint", fails, Some(-1.0)), &asked);
        };
        let shape = Shape {
            loads: &[1],
            after: &paint,
            ..Shape::default()
        };
        let what = format!("Paint, of number -1, its {fails:?}");
        case(&what, "Open", true, shape, &asked);
    }
    let asked = Asked::default();
    let shape = Shape {
        idle_car: true,
        operators: &[1, 2],
        before: &lunch,
        // Lower than `Lunch`'s, so that `Crush` is no part of the step.
        crush: &|crush, _| {
            let judge = judge::<false>(&asked);
            let rank = move |number: &u32| -f64::from(u8::from(judge(*number)));
            crush.priority(Priority::function("rank", ("operator",), rank));
        },
        ..Shape::default()
    };
    let what = "Crush can launch, its priority";
    case(what, "Lunch", false, shape, &asked);
    let asked = Asked::default();
    let looks_and_eats = |b: &mut NetBuilder, at: Places| {
        look(b, at);
        lunch(b, at);
    };
    let shape = Shape {
        idle_car: true,
        busy_on_the_street: true,
        operators: &[1, 2],
        before: &looks_and_eats,
        crush: &|crush, _| judges::<false>(crush, Fails::PriorityPanics, &asked),
        ..Shape::default()
    };
    let what = "Crush waits for a reservation, its priority";
    case(what, "Lunch", false, shape, &asked);
    let asked = Asked::default();
    let looks_and_opens = |b: &mut NetBuilder, at: Places| {
        look(b, at);
        open(b, at);
        another(b, at, ("Inspect", Fails::Guard, Some(1.0)), &asked);
    };
    let shape = Shape {
        idle_car: true,
        busy_on_the_street: true,
        loads: &[1],
        after: &looks_and_opens,
        ..Shape::default()
    };
    let what = "Crush waits for a reservation, one that could outrank it";
    case(what, "Open", false, shape, &asked);
    cases
}

/// The check asks nothing that no hold needs: of a transition with no arc at a
/// place of nets that cannot outrank `Crush`, `Scan` or `Paint`; and where `Crush`
/// can launch, or waits for a reservation alone, neither its own priority nor
/// `Inspect`, which could outrank it. The next step meets each.
#[test]
fn a_function_that_no_hold_needs_fails_nothing_in_the_check_after_the_last_launch() {
    for act in ACTS {
        for case in no_hold_needs() {
            let what = format!("{}, {act}", case.what);
            let mut yard = case.yard;
            if let Some(look) = yard.net.transition_named("Look") {
                yard.net.fire(look).unwrap();
            }
            yard.radio_returns_at(case.launches);
            let failures = case.by_then;
            yard.acts(act, stop_after(1)).unwrap();
            assert_eq!(yard.launched(), [case.launches], "{what}");
            assert_eq!(yard.is_held(), case.held, "{what}");
            assert_eq!((case.failures)(), failures, "{what}");
            Fails::Guard.meets(|| yard.acts("step", Limits::default()));
            assert_eq!((case.failures)(), failures + 1, "{what}: and asks it once");
        }
    }
}

/// Nothing is in flight in a car, so none is held still and nothing is asked.
#[test]
fn a_function_of_a_transition_at_the_cars_fails_nothing_in_the_check_while_no_car_is_busy() {
    for act in STEP_AND_FIRE {
        let asked = Asked::default();
        let mut yard = scrapyard(&Shape {
            operators: &[1, 2],
            before: &lunch,
            crush: &|crush, _| {
                judges::<false>(crush.priority(-1.0), Fails::Guard, &asked);
            },
            ..Shape::default()
        });
        yard.net.check_kept_answers(false);
        yard.remove_the_radio();
        yard.acts(act, Limits::default()).unwrap();
        assert_eq!(yard.launched(), ["Lunch"], "{act}");
        assert!(!asked.lock().unwrap().contains(&2), "{act}");
        Fails::Guard.meets(|| yard.acts("step", Limits::default()));
    }
}

/// `Crush`, timed and due at 9:02, waits for car 2. `Wash`, due at 9:01, of the same
/// priority, takes a load, and a van that `Look`, reserved, reads. Once `Weigh` has
/// load 1, the guard of `Wash` fails for load 2. The check does not ask it: `Wash`
/// ranks no higher than `Crush`, which holds car 2. The next step meets it.
#[test]
fn a_failing_guard_of_a_timed_transition_due_earlier_fails_nothing_in_the_check_after_the_last_launch()
 {
    for act in ACTS {
        let hand = ManualTime::new(NINE);
        let asked = Asked::default();
        let washes = |b: &mut NetBuilder, at: Places| {
            b.clock(Clock::simulated(NINE).rate(1.0).source(hand.clone()));
            let vans = b.place::<u32>("Vans");
            b.seed(vans, [1]);
            b.transition("Look", (ReadArc::new(vans).named("van"),), (), |_: &u32| {})
                .inline()
                .waits_for_launch();
            let arcs = (
                TakeArc::new(vans).named("van"),
                TakeArc::new(at.loads).named("operator"),
            );
            let mut wash = b.transition("Wash", arcs, (), |_: Lent<u32>, _: Lent<u32>| {});
            wash.inline().timing(Timing::after(MINUTE));
            judges::<true>(&mut wash, Fails::Guard, &asked);
        };
        let mut yard = scrapyard(&Shape {
            crush: &|crush, _| {
                crush.timing(Timing::after(2 * MINUTE));
            },
            ..c_with(&[1, 2], &washes)
        });
        yard.net.check_kept_answers(false);
        let look = yard.net.transition_named("Look").unwrap();
        yard.net.fire(look).unwrap();
        hand.move_on(2 * MINUTE);
        yard.radio_returns_at("Weigh");
        yard.acts(act, stop_after(1)).unwrap();
        assert_eq!(yard.launched(), ["Weigh"], "{act}");
        assert!(yard.is_held(), "{act}");
        Fails::Guard.meets(|| yard.acts("step", Limits::default()));
    }
}

/// `Book`, which waits for its launch, is reserved with the first operator, and
/// a guard fails of the second: that of `Crush` in the check after the launch, or
/// that of `Inspect` as the step goes on. The reservation stands, and launches.
#[test]
fn a_call_that_fails_keeps_what_it_reserved() {
    let book = |b: &mut NetBuilder, at: Places| {
        b.transition(
            "Book",
            (TakeArc::new(at.operators).named("operator"),),
            (),
            |_: Lent<u32>| {},
        )
        .waits_for_launch();
    };
    let inspect =
        |b: &mut NetBuilder, at: Places| Fails::Guard.declare(b, at.operators, &Arc::default());
    let asked = Asked::default();
    let in_the_check: Declares = &|crush, _| judges::<false>(crush, Fails::Guard, &asked);
    let (plain, no_more, inspects): (Declares, More, More) = (&|_, _| {}, &nothing, &inspect);
    let as_it_launches = ["step", "run", "run one at a time"].map(|act| (act, plain, inspects));
    let cases = (ACTS.map(|act| (act, in_the_check, no_more)).into_iter()).chain(as_it_launches);
    for (act, crush, after) in cases {
        let mut yard = scrapyard(&Shape {
            operators: &[1, 2],
            before: &book,
            crush,
            after,
            ..Shape::default()
        });
        yard.radio_returns_at("Book");
        Fails::Guard.meets(|| yard.acts(act, Limits::default()));
        assert_eq!(yard.launched(), [""; 0], "{act}");
        assert!(yard.is_held(), "{act}: by the first offer");
        let reserved = yard.net.firings_reserved();
        assert_eq!(reserved.len(), 1, "{act}");
        assert_eq!(yard.net.count(yard.at.operators.id()), 1, "{act}");
        let book = yard.net.transition_named("Book").unwrap();
        assert_eq!(yard.net.in_flight_summary().reserved, 1, "{act}");
        let launch = yard.net.launch_with(book, Value::None, Launch::WAIT);
        let launched = launch.expect("it stands");
        assert_eq!(launched.id(), reserved[0].firing, "{act}");
        assert!(launched.outcome().is_some_and(petritype::Outcome::landed));
    }
}

// ----- what it costs ------------------------------------------------------------------

/// A designer's function is asked once for the same question, however many
/// steps work the holds out again: `Crush`'s filter once of car 2, its guard
/// once of the operator, its priority once of the binding.
#[test]
fn both_checks_of_every_step_ask_no_function_again() {
    let asked = [(); 3].map(|()| Arc::new(AtomicUsize::new(0)));
    let [filtered, guarded, ranked] = asked.clone();
    let press = move |b: &mut NetBuilder, at: Places| {
        let (filtered, guarded, ranked) = (filtered.clone(), guarded.clone(), ranked.clone());
        b.transition(
            "Press",
            (
                TakeArc::new(at.yard)
                    .filter(Filter::function("any car", move |_: &Net| {
                        filtered.fetch_add(1, Ordering::SeqCst);
                        true
                    }))
                    .named("car"),
                TakeArc::new(at.operators).named("operator"),
            ),
            (),
            |_: Lent<Net>, _: Lent<u32>| {},
        )
        .inline()
        .guard(Guard::function(
            "any operator",
            ("operator",),
            move |_: &u32| {
                guarded.fetch_add(1, Ordering::SeqCst);
                true
            },
        ))
        .priority(Priority::function("one", ("operator",), move |_: &u32| {
            ranked.fetch_add(1, Ordering::SeqCst);
            0.0
        }));
    };
    let mut yard = scrapyard(&c_with(&[1, 2, 3], &press));
    yard.net.check_kept_answers(false);
    let calls = || asked.each_ref().map(|count| count.load(Ordering::SeqCst));
    yard.step(&["Weigh"]);
    let once = calls();
    assert!(once.iter().all(|&count| count > 0), "{once:?}");
    yard.step(&["Weigh"]);
    yard.net.fire(None).unwrap();
    yard.net.fire(None).unwrap();
    assert_eq!(yard.launched(), ["Weigh"]);
    assert_eq!(calls(), once, "nothing they were asked of has changed");
}

/// What the end of a step asks, the next one does not ask again: `Crush`'s guard
/// is asked once of each operator that `Lunch` leaves it.
#[test]
fn the_next_step_asks_no_function_again_what_the_check_after_a_launch_asked() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let noted = Arc::clone(&asked);
    let guard = move |crush: &mut TransitionBuilder<'_>, _: Places| {
        let noted = Arc::clone(&noted);
        crush.guard(Guard::function(
            "any",
            ("operator",),
            move |operator: &u32| {
                noted.lock().unwrap().push(*operator);
                true
            },
        ));
    };
    let mut yard = scrapyard(&Shape {
        operators: &[1, 2, 3, 4],
        before: &lunch,
        crush: &guard,
        ..Shape::default()
    });
    yard.net.check_kept_answers(false);
    for last in [2, 3] {
        yard.step(&["Lunch"]);
        assert_eq!(*asked.lock().unwrap(), (1..=last).collect::<Vec<_>>());
    }
    let lunch = yard.net.transition_named("Lunch").unwrap();
    yard.net.switch_off(lunch).unwrap();
    yard.step(&[]);
    assert_eq!(*asked.lock().unwrap(), [1, 2, 3]);
    assert!(yard.is_held());
}

/// The end of a step asks nothing of a transition with no arc at a place of nets:
/// `Paint`, which `Weigh` lets by taking the last load.
#[test]
fn a_step_asks_a_transition_with_no_arc_at_a_place_of_nets_nothing_after_its_last_launch() {
    let asked = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&asked);
    let paint = move |b: &mut NetBuilder, at: Places| {
        let counted = Arc::clone(&counted);
        b.transition(
            "Paint",
            (TakeArc::new(at.operators).named("operator"),),
            (),
            |_: Lent<u32>| {},
        )
        .inhibitor(InhibitorArc::new(at.loads).named("loads"))
        .inline()
        .guard(Guard::function("any", ("operator",), move |_: &u32| {
            counted.fetch_add(1, Ordering::SeqCst);
            true
        }));
    };
    let mut yard = scrapyard(&c_with(&[1], &paint));
    yard.net.check_kept_answers(false);
    yard.step(&["Weigh"]);
    assert!(yard.is_held());
    assert_eq!(asked.load(Ordering::SeqCst), 0);
    yard.step(&["Paint"]);
}

/// A binding function is handed the level of `Operators` too, which the landing of
/// `Lunch` changes, so the step after it asks again, of something else.
#[test]
fn a_binding_function_is_asked_once_of_what_it_is_handed_by_both_checks() {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let noted = Arc::clone(&asked);
    let press = move |b: &mut NetBuilder, at: Places| {
        let noted = Arc::clone(&noted);
        b.transition(
            "Press",
            (
                TakeArc::new(at.yard).named("car"),
                ResetArc::new(at.operators).at_least(1).named("operators"),
            ),
            (),
            |_: Lent<Net>, _: Vec<Lent<u32>>| {},
        )
        .inline()
        .binding_function(BindingFunction::function(
            "all",
            ("operators",),
            ("operators",),
            one_list(move |operators| {
                let numbers: Vec<u32> = operators.iter().map(|each| **each).collect();
                noted.lock().unwrap().push((numbers, operators.level().out));
                Some((operators.to_vec(),))
            }),
        ));
    };
    let mut yard = scrapyard(&Shape {
        operators: &[1, 2, 3, 4],
        before: &lunch,
        after: &press,
        ..Shape::default()
    });
    yard.net.check_kept_answers(false);
    yard.net.switch_off(yard.crush).unwrap();
    yard.step(&["Lunch"]);
    yard.step(&["Lunch"]);
    let asked = asked.lock().unwrap().clone();
    let mut once = asked.clone();
    once.dedup();
    assert_eq!(asked, once);
    assert_eq!(asked.last().unwrap().0, [3, 4]);
}

/// `Inspect`, enabled by `Weigh`'s launch and waiting for an operator who is being
/// read, holds `Crush` back where it ranks above, and `Crush` then holds nothing.
#[test]
fn a_transition_that_a_launch_leaves_outranked_holds_nothing() {
    for function in [false, true] {
        for (rank, held) in [(1.0, false), (0.0, true), (-1.0, true)] {
            let inspect = move |b: &mut NetBuilder, at: Places| {
                let clear = b.place::<u32>("Clear");
                b.seed(clear, [1]);
                let mut inspect = b.transition(
                    "Inspect",
                    (TakeArc::new(clear).named("clear"),),
                    (),
                    |_: Lent<u32>| {},
                );
                inspect
                    .inline()
                    .inhibitor(InhibitorArc::new(at.loads).named("loads"));
                if function {
                    inspect.priority(Priority::function("rank", ("clear",), move |_: &u32| rank));
                } else {
                    inspect.priority(rank);
                }
            };
            let mut yard = scrapyard(&c_with(&[1], &inspect));
            yard.step(&["Weigh"]);
            assert_eq!(yard.is_held(), held, "{function}, {rank}");
        }
    }
}

/// Car 2 is free, and `Crush`, which held it, needs the one thread, which `Press`
/// has: `Weigh` launches, and the hold stands until `Crush` can launch.
#[test]
fn case_f_a_hold_stays_after_a_launch_while_crush_waits_for_a_thread() {
    for how in ["step", "fire"] {
        let pressed = Gate::new();
        let press = |b: &mut NetBuilder, _: Places| {
            let bales = b.place::<u32>("Bales");
            b.seed(bales, [1]);
            let pressed = pressed.clone();
            b.transition(
                "Press",
                (TakeArc::new(bales).named("bale"),),
                (),
                move |_: Lent<u32>| pressed.pass(),
            );
        };
        let mut yard = scrapyard(&Shape {
            on_a_thread: true,
            ..c_with(&[1], &press)
        });
        let one = Launch {
            threads: std::num::NonZeroUsize::new(1),
            ..Launch::default()
        };
        let named = |yard: &Yard, name| yard.net.transition_named(name).unwrap();
        let (weigh, press) = (named(&yard, "Weigh"), named(&yard, "Press"));
        let pressing = yard.net.fire(press).unwrap().expect("named");
        yard.net.switch_off(weigh).unwrap();
        assert_eq!(yard.net.step_with(one).unwrap(), []);
        yard.remove_the_radio();
        assert!(yard.is_held(), "{how}");
        yard.net.switch_on(weigh).unwrap();
        yard.launched();
        match how {
            "step" => drop(yard.net.step_with(one).unwrap()),
            _ => drop(yard.net.fire_with(None, one).unwrap()),
        }
        assert_eq!(yard.launched(), ["Weigh"], "{how}");
        assert!(yard.is_held(), "{how}");
        pressed.open();
        yard.net.wait(&[pressing]).unwrap();
        yard.net.fire_with(yard.crush, Launch::WAIT).unwrap();
        assert_eq!(yard.net.count(yard.at.yard.id()), 0, "{how}");
    }
}

/// The one thread a call is given.
fn one_thread() -> Launch {
    Launch {
        threads: std::num::NonZeroUsize::new(1),
        ..Launch::default()
    }
}

/// The yard in which `holder`, `Crush` declared further by `crush` or a transition
/// that `more` declares, holds the busy car 2 and needs the one thread, which `Press`
/// has until the gate opens, as the idle car 3 comes: that gate, the firing of
/// `Press`, and the id of car 3's net. `Weigh` is switched off, and the parameter
/// `broken` is false.
fn with_an_idle_car_come(
    crush: Declares,
    more: More,
    holder: &str,
) -> (Yard, Gate, Firing, petritype::NetId) {
    let pressed = Gate::new();
    let press = |b: &mut NetBuilder, at: Places| {
        more(b, at);
        b.param("broken", false);
        let bales = b.place::<u32>("Bales");
        b.seed(bales, [1]);
        let pressed = pressed.clone();
        let arcs = (TakeArc::new(bales).named("bale"),);
        b.transition("Press", arcs, (), move |_: Lent<u32>| pressed.pass());
    };
    let mut yard = scrapyard(&Shape {
        async_radio: true, // so that Press alone has a thread
        on_a_thread: true,
        crush,
        ..c_with(&[1], &press)
    });
    yard.net.check_kept_answers(false);
    let named = |yard: &Yard, name| yard.net.transition_named(name).unwrap();
    let press = named(&yard, "Press");
    let pressing = yard.net.fire(press).unwrap().expect("named");
    let weigh = named(&yard, "Weigh");
    yard.net.switch_off(weigh).unwrap();
    if holder != "Crush" {
        yard.net.switch_off(yard.crush).unwrap();
        yard.crush = named(&yard, holder);
    }
    assert_eq!(yard.net.step_with(one_thread()).unwrap(), []);
    assert!(yard.is_held());
    yard.launched();
    let car_3 = car(false, false, &yard.gate);
    let id = car_3.id();
    yard.net.put(yard.at.yard, car_3);
    (yard, pressed, pressing, id)
}

impl Yard {
    /// Whether the car of the net `id` is held still.
    fn holds(&mut self, id: petritype::NetId) -> bool {
        let busy = std::mem::replace(&mut self.busy, id);
        let held = self.is_held();
        self.busy = busy;
        held
    }

    /// Lets an async `Remove radio` return, and the thread that polls it end.
    fn ends(mut self) {
        self.gate.open();
        drop(self.pool.take());
    }

    fn switch(&mut self, name: &str, on: bool) {
        let transition = self.net.transition_named(name).unwrap();
        match on {
            true => self.net.switch_on(transition).unwrap(),
            false => self.net.switch_off(transition).unwrap(),
        };
    }
}

/// Car 2 is still the car of its oldest binding, tokens in use counted: `Crush` holds
/// it, and not car 3, which a launch would take, before a launch and after one, until
/// it has a thread.
#[test]
fn case_f_crush_holds_the_busy_car_on_while_it_waits_for_a_thread_though_an_idle_car_comes() {
    // Else it would wait for car 2 anew, as it takes car 3.
    let once_at_a_time = |crush: &mut TransitionBuilder<'_>, _: Places| {
        crush.auto_concurrency(1);
    };
    for how in STEP_AND_FIRE {
        let (mut yard, pressed, pressing, car_3) =
            with_an_idle_car_come(&once_at_a_time, &nothing, "Crush");
        assert_eq!(yard.net.step_with(one_thread()).unwrap(), []);
        assert!(yard.is_held() && !yard.holds(car_3), "{how}");
        yard.switch("Weigh", true);
        match how {
            "step" => drop(yard.net.step_with(one_thread()).unwrap()),
            _ => drop(yard.net.fire_with(None, one_thread()).unwrap()),
        }
        assert_eq!(yard.launched(), ["Weigh"], "{how}");
        assert!(yard.is_held() && !yard.holds(car_3), "{how}");
        yard.switch("Weigh", false);
        pressed.open();
        yard.net.wait(&[pressing]).unwrap();
        let crushing = yard.net.step_with(one_thread()).unwrap();
        yard.net.wait(&crushing).unwrap();
        assert_eq!(yard.launched(), ["Crush"], "{how}");
        let left = yard.net.tokens(yard.at.yard.id()).next().unwrap().1;
        assert_eq!(left.downcast_ref::<Net>().unwrap().id(), yard.busy, "{how}");
        assert_eq!(yard.net.count(yard.at.yard.id()), 1, "{how}: car 3 is gone");
        assert!(!yard.is_held(), "{how}");
        yard.ends();
    }
}

/// A launch would take car 3, for which the guard passes. Which car is held on is for
/// car 2 to say, for which it fails, once, before anything launches.
#[test]
fn case_f_a_guard_that_fails_for_the_busy_car_alone_fails_the_step_and_keeps_the_hold() {
    let asked: Arc<Mutex<Vec<&'static str>>> = Arc::default();
    let judged: Declares = &|crush, _| {
        let noted = Arc::clone(&asked);
        crush.guard(Guard::function(
            "judge",
            ("car", "broken"),
            move |car: &Net, broken: &bool| {
                // Car 2 has oil left, and car 3 has none.
                let is_car_2 = car.count(car.place_named("Oil").unwrap()) > 0;
                let name = if is_car_2 { "car 2" } else { "car 3" };
                noted
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(name);
                assert!(!(is_car_2 && *broken), "no answer today");
                true
            },
        ));
    };
    let asks = || std::mem::take(&mut *asked.lock().unwrap_or_else(PoisonError::into_inner));
    let (mut yard, pressed, pressing, _) = with_an_idle_car_come(judged, &nothing, "Crush");
    let steps = |yard: &mut Yard| {
        let stepped = yard.net.step_with(one_thread());
        stepped.map(drop).map_err(|error| error.to_string())
    };
    yard.switch("Weigh", true);
    yard.net.set_param("broken", true).unwrap();
    asks();
    Fails::Guard.meets(|| steps(&mut yard));
    assert_eq!(yard.launched(), [""; 0]);
    assert_eq!(asks(), ["car 3", "car 2"]);
    assert!(yard.is_held());
    yard.switch("Weigh", false);
    yard.net.set_param("broken", false).unwrap();
    asks();
    steps(&mut yard).unwrap();
    assert_eq!(asks(), ["car 3", "car 2"]);
    steps(&mut yard).unwrap();
    assert_eq!(asks(), [""; 0], "nothing has changed");
    assert_eq!(yard.launched(), [""; 0]);
    assert!(yard.is_held());
    pressed.open();
    yard.net.wait(&[pressing]).unwrap();
    yard.ends();
}

/// `Clear` accepts a car that stands alone in the yard. Car 3 stands alone for a launch,
/// whose arcs pass over the busy car 2; with car 2 counted, neither car does.
#[test]
fn case_f_a_transition_with_no_binding_but_the_one_a_launch_would_take_holds_nothing() {
    let clear = |b: &mut NetBuilder, at: Places| {
        let arcs = (
            TakeArc::new(at.yard).named("car"),
            SurveyArc::new(at.yard).named("others"),
        );
        b.transition("Clear", arcs, (), |_: Lent<Net>, _: Vec<&Net>| {})
            .guard(Guard::function(
                "alone",
                ("others",),
                |others: &[&Net]| others.is_empty(),
            ));
    };
    let (mut yard, pressed, pressing, car_3) = with_an_idle_car_come(&|_, _| {}, &clear, "Clear");
    assert_eq!(yard.net.step_with(one_thread()).unwrap(), []);
    assert!(!yard.is_held() && !yard.holds(car_3));
    pressed.open();
    yard.net.wait(&[pressing]).unwrap();
    yard.ends();
}

// ----- a timed transition that one due earlier keeps off the offer --------------------

const MINUTE: Duration = Duration::from_secs(60);

/// A yard at 9:02 in which `Crush`, due at 9:02, and `Wash`, due at 9:01, are both
/// firable. `Wash` takes a van that `Look`, reserved, reads, and as many loads as
/// `each` says; so it cannot launch, and keeps `Crush` off the offer. `Weigh` and
/// `Sort`, chosen before `Crush`, take a load each.
fn with_wash(loads: &[u32], each: u32) -> Yard {
    with_wash_due(1, loads, each)
}

/// The same with `Wash` due so many `minutes` past 9.
fn with_wash_due(minutes: u32, loads: &[u32], each: u32) -> Yard {
    let hand = ManualTime::new(NINE);
    let washes = |b: &mut NetBuilder, at: Places| {
        b.clock(Clock::simulated(NINE).rate(1.0).source(hand.clone()));
        let vans = b.place::<u32>("Vans");
        b.seed(vans, [1]);
        b.transition("Look", (ReadArc::new(vans).named("van"),), (), |_: &u32| {})
            .inline()
            .waits_for_launch();
        let van = TakeArc::new(vans).named("van");
        if each == 0 {
            b.transition("Wash", (van,), (), |_: Lent<u32>| {})
        } else {
            let water = TakeArc::new(at.loads).list_of(each).named("water");
            b.transition(
                "Wash",
                (van, water),
                (),
                |_: Lent<u32>, _: Vec<Lent<u32>>| {},
            )
        }
        .inline()
        .timing(Timing::after(minutes * MINUTE));
    };
    let weighs_and_sorts = |b: &mut NetBuilder, at: Places| {
        weigh(b, at);
        let arcs = (TakeArc::new(at.loads).named("load"),);
        b.transition("Sort", arcs, (), |_: Lent<u32>| {}).inline();
    };
    let mut yard = scrapyard(&Shape {
        crush: &|crush, _| {
            crush.timing(Timing::after(2 * MINUTE));
        },
        before: &weighs_and_sorts,
        ..c_with(loads, &washes)
    });
    let look = yard.net.transition_named("Look").unwrap();
    yard.net.fire(look).unwrap();
    yard.net.switch_off(look).unwrap();
    hand.move_on(2 * MINUTE);
    yard
}

/// The same once `Crush` has held car 2, which was busy and is idle now.
fn with_wash_and_a_hold(loads: &[u32], each: u32) -> Yard {
    let mut yard = with_wash(loads, each);
    let others = ["Weigh", "Sort"].map(|name| yard.net.transition_named(name).unwrap());
    for other in others {
        yard.net.switch_off(other).unwrap();
    }
    yard.step(&[]);
    for other in others {
        yard.net.switch_on(other).unwrap();
    }
    yard.remove_the_radio();
    assert!(yard.is_held(), "nothing has offered Crush yet");
    yard
}

/// `Crush` is firable, waits for no token, and has not been offered: its hold goes
/// on, as the first offer is made and after a launch. Car 2 starts no new job.
#[test]
fn a_timed_transition_kept_off_the_offer_by_one_due_earlier_holds_its_net_on() {
    for act in ACTS {
        for loads in [&[][..], &[1]] {
            let what = format!("{act}, {loads:?}");
            let mut yard = with_wash_and_a_hold(loads, 0);
            for launches in [loads.len(), 0] {
                yard.acts(act, Limits::default()).unwrap();
                assert_eq!(yard.launched(), vec!["Weigh"; launches], "{what}");
                assert!(yard.is_held(), "{what}");
            }
            // The van is free: Wash launches, and then Crush, car 2 held until then.
            let look = yard.net.firings_reserved()[0].firing;
            yard.net.cancel(look).unwrap();
            for _ in 0..2 {
                yard.acts(act, Limits::default()).unwrap();
            }
            assert_eq!(yard.launched(), ["Wash", "Crush"], "{what}");
            assert_eq!(yard.net.count(yard.at.yard.id()), 0, "{what}");
        }
    }
}

/// `Weigh` is chosen before `Crush` where both are offered, so car 2 is let go though
/// `Crush` does not take it.
#[test]
fn a_hold_ends_as_the_timed_transition_is_offered() {
    // As the first offer is made: Wash is switched off.
    for act in ["fire", "run", "run one at a time"] {
        let mut yard = with_wash_and_a_hold(&[1, 2], 0);
        let wash = yard.net.transition_named("Wash").unwrap();
        yard.net.switch_off(wash).unwrap();
        yard.acts(act, stop_after(1)).unwrap();
        assert_eq!(yard.launched(), ["Weigh"], "{act}");
        assert!(!yard.is_held(), "{act}");
    }
    // Later in the step: Weigh takes a load that Wash needs, so that the second offer
    // has Crush, and Sort is chosen. A limit that ends the step before it leaves the
    // hold.
    for (launches, held) in [(&["Weigh"][..], true), (&["Weigh", "Sort"], false)] {
        let mut yard = with_wash_and_a_hold(&[1, 2], 2);
        let limit = stop_after(launches.len() as u64);
        yard.run(Mode::Concurrent, limit).unwrap();
        assert_eq!(yard.launched(), launches);
        assert_eq!(yard.is_held(), held, "{launches:?}");
    }
}

/// Car 2 was idle before `Crush` came due, so `Crush` never waited for a token in use.
/// `Wash` keeps it off the offer, and it holds nothing.
#[test]
fn a_timed_transition_kept_off_the_offer_takes_no_new_hold() {
    for act in ACTS {
        for loads in [&[][..], &[1]] {
            let mut yard = with_wash(loads, 0);
            yard.remove_the_radio();
            let own: &[&str] = if loads.is_empty() { &[] } else { &["Weigh"] };
            yard.acts(act, Limits::default()).unwrap();
            // A step is of the yard alone, and a fire launches one firing. Where car 2
            // has a turn, it starts its next job.
            let the_car: &[&str] = match act {
                "step" => &[],
                "fire" if !loads.is_empty() => &[],
                _ => &["Drain oil"],
            };
            assert_eq!(yard.launched(), [own, the_car].concat(), "{act}, {loads:?}");
            // In a run, Crush meets Drain oil in flight, and waits for that.
            if STEP_AND_FIRE.contains(&act) {
                assert!(!yard.is_held(), "{act}, {loads:?}");
            }
        }
    }
}

/// `Press` waits for car 2, and its guard refuses car 1, idle and younger, while a load
/// is there. `Weigh` takes the last load, so that `Press` could take car 1. It was no
/// part of the step, and has not been offered: it holds car 2 on.
#[test]
fn a_transition_that_a_launch_lets_launch_holds_on_until_it_is_offered() {
    let press = |b: &mut NetBuilder, at: Places| {
        let arcs = (
            TakeArc::new(at.yard).named("car"),
            SurveyArc::new(at.loads).named("loads"),
        );
        let with_jobs = |car: &Net| car.count(car.place_named("Oil").unwrap()) > 0;
        b.transition("Press", arcs, (), |_: Lent<Net>, _: Vec<&u32>| {})
            .inline()
            .guard(Guard::function(
                "jobs or no loads",
                ("car", "loads"),
                move |car: &Net, loads: &[&u32]| loads.is_empty() || with_jobs(car),
            ));
    };
    for act in STEP_AND_FIRE {
        let mut yard = scrapyard(&c_with(&[1], &press));
        yard.net.switch_off(yard.crush).unwrap();
        yard.crush = yard.net.transition_named("Press").unwrap();
        yard.net.put(yard.at.yard, car(false, false, &yard.gate));
        yard.acts(act, Limits::default()).unwrap();
        assert_eq!(yard.launched(), ["Weigh"], "{act}");
        assert!(yard.is_held(), "{act}");
        yard.acts(act, Limits::default()).unwrap();
        assert_eq!(yard.launched(), ["Press"], "{act}");
    }
}

/// `Crush` takes 3 of the 5 of `Water` besides, and holds car 2, which is idle now.
/// `Look`, in flight, `Pump`, between tries, or `Book`, reserved, reads some of the water.
/// The hold goes on where one that is not reserved reads so much that `Crush` waits for it.
#[test]
fn a_hold_goes_on_for_an_amount_that_a_launched_firing_reads() {
    let cases: [(&[(&str, i64)], bool); 6] = [
        (&[("Look", 4)], true),
        (&[("Look", 4), ("Book", 5)], true),
        (&[("Book", 4)], false),
        (&[("Look", 1), ("Book", 4)], false),
        (&[("Pump", 4)], true),
        (&[("Pump", 1), ("Book", 4)], false),
    ];
    for (readers, held) in cases {
        for act in STEP_AND_FIRE {
            let looked = Gate::new();
            let water = Cell::new(None);
            let reads = |b: &mut NetBuilder, _: Places| {
                let place = b.quantitative_place::<i64>("Water");
                b.seed_amount(place, 5);
                water.set(Some(place));
                for &(name, amount) in readers {
                    let looked = looked.clone();
                    let mut reader = match name {
                        "Look" => b.transition(name, (), (), move || looked.pass()),
                        "Pump" => b.transition(name, (), (), || refuses("no pressure")),
                        _ => b.transition(name, (), (), || {}),
                    };
                    reader.amount_arc(place.read(amount).named("water"));
                    match name {
                        "Pump" => fails_first(reader),
                        "Book" => {
                            reader.waits_for_launch();
                        }
                        _ => {}
                    }
                }
            };
            let mut yard = scrapyard(&Shape {
                before: &reads,
                crush: &|crush, _| {
                    crush.amount_arc(water.get().unwrap().take(3).named("water"));
                },
                ..Shape::default()
            });
            let names: Vec<_> = readers.iter().map(|&(name, _)| name).collect();
            holds_on_while(&mut yard, &names, held, act);
            looked.open();
        }
    }
}

/// `Crush` takes the one operator besides, and holds car 2, which is idle now. `Look`, in
/// flight, `Pump`, between tries, or `Book`, reserved, reads the operator. `Pump` is a
/// firing of the yard, which is not held still, so its next try comes, and the hold goes on
/// as it does for `Look`. Only one that reads as a reservation ends it.
#[test]
fn a_hold_goes_on_for_a_token_that_a_launched_firing_reads() {
    for (reader, held) in [("Look", true), ("Pump", true), ("Book", false)] {
        for act in STEP_AND_FIRE {
            let looked = Gate::new();
            let reads = |b: &mut NetBuilder, at: Places| {
                let looked = looked.clone();
                let operator = || (ReadArc::new(at.operators).named("operator"),);
                match reader {
                    "Look" => {
                        b.transition("Look", operator(), (), move |_: &u32| looked.pass());
                    }
                    "Pump" => fails_first(
                        b.transition("Pump", operator(), (), |_: &u32| refuses("no pressure")),
                    ),
                    _ => {
                        b.transition("Book", operator(), (), |_: &u32| {})
                            .waits_for_launch();
                    }
                }
            };
            let mut yard = scrapyard(&Shape {
                operators: &[1],
                before: &reads,
                ..Shape::default()
            });
            holds_on_while(&mut yard, &[reader], held, act);
            looked.open();
        }
    }
}

/// What a function that fails with `why` answers.
fn refuses(why: &str) -> Result<(), std::io::Error> {
    Err(std::io::Error::other(why))
}

/// Has a firing of `transition`, run inline, stay between tries once its first has failed.
fn fails_first(mut transition: TransitionBuilder<'_>) {
    let hour = Timing::after(Duration::from_secs(3600));
    transition.inline().tries(2).wait_between_tries(hour);
}

/// `Crush` holds car 2, whose radio is then out. Each of `readers` fires, by name, and stays
/// under way. `Crush` cannot launch, and whether it holds the car on after `act` is `held`:
/// a fire goes into a car that is let go.
fn holds_on_while(yard: &mut Yard, readers: &[&str], held: bool, act: &str) {
    for name in readers {
        yard.switch(name, false);
    }
    yard.step(&[]);
    assert!(yard.is_held(), "{readers:?}, {act}");
    yard.remove_the_radio();
    for name in readers {
        yard.switch(name, true);
        let reader = yard.net.transition_named(name).unwrap();
        let firing = yard.net.fire(reader).unwrap().expect("named");
        assert!(firing.outcome().is_none());
        assert_eq!(firing.is_between_tries(), *name == "Pump");
        yard.switch(name, false);
    }
    yard.launched();
    yard.acts(act, Limits::default()).unwrap();
    assert_eq!(yard.is_held(), held, "{readers:?}, {act}");
    let goes_in = act == "fire" && !held;
    let launched: &[&str] = if goes_in { &["Drain oil"] } else { &[] };
    assert_eq!(yard.launched(), launched, "{readers:?}, {act}");
}

/// `Patch`, in car 2, takes the car's spare or some of its fuel, and `Crush` holds the car
/// while its function runs. Its first try fails. The car, held still, would launch no next
/// try, so that both would wait for ever: the hold ends.
#[test]
fn a_hold_ends_where_a_firing_in_the_net_it_holds_is_between_tries() {
    for amount in [false, true] {
        for act in STEP_AND_FIRE {
            let what = format!("{amount}, {act}");
            let gate = Gate::new();
            let mut b = NetBuilder::new();
            b.exposed();
            let fuel = b.quantitative_place::<i64>("Fuel");
            b.seed_amount(fuel, 5);
            let spares = b.place::<u32>("Spares");
            b.seed(spares, [1]);
            let passed = gate.clone();
            let fails = move || {
                passed.pass();
                refuses("the patch came off")
            };
            let mut patch = match amount {
                true => b.transition("Patch", (), (), fails),
                false => b.transition(
                    "Patch",
                    (TakeArc::new(spares).named("spare"),),
                    (),
                    move |_: Lent<u32>| fails(),
                ),
            };
            if amount {
                patch.amount_arc(fuel.take(3).named("fuel"));
            }
            let hour = Timing::after(Duration::from_secs(3600));
            patch.tries(2).wait_between_tries(hour);
            let patch = patch.id();
            let car_2 = b.build().unwrap();

            // On a clock that stands still a wait is over once the try has failed.
            let still = |b: &mut NetBuilder, _: Places| {
                b.clock(Clock::simulated(NINE).rate(0.0));
            };
            let mut yard = scrapyard(&Shape {
                before: &still,
                ..Shape::default()
            });
            yard.remove_the_radio();
            let old = yard.net.tokens(yard.at.yard.id()).next().unwrap().0;
            yard.net.remove(yard.at.yard.id(), old).unwrap();
            yard.busy = car_2.id();
            yard.net.put(yard.at.yard, car_2);
            let in_car_2 = |yard: &mut Yard, act: &dyn Fn(&mut Net) -> Firing| {
                in_car(&mut yard.net, yard.at, yard.busy, act).expect("car 2 is there")
            };
            let patching = in_car_2(&mut yard, &|car| car.fire(patch).unwrap().expect("named"));
            yard.acts(act, Limits::default()).unwrap();
            assert!(yard.is_held(), "{what}");
            gate.open();
            let patched = in_car_2(&mut yard, &|car| {
                car.wait(std::slice::from_ref(&patching)).unwrap();
                patching.clone()
            });
            assert!(patched.is_between_tries(), "{what}");
            assert!(yard.is_held(), "{what}: until the next step or fire");
            yard.launched();
            yard.acts(act, Limits::default()).unwrap();
            assert_eq!(yard.launched(), [""; 0], "{what}");
            assert!(!yard.is_held(), "{what}");
        }
    }
}

/// `Crush` never held: its oldest binding has car 1, idle, and what it waits for is
/// the water that `Look` reads. It holds nothing, though car 2 is busy.
#[test]
fn an_amount_that_a_launched_firing_reads_begins_no_hold() {
    for act in STEP_AND_FIRE {
        let looked = Gate::new();
        let water = Cell::new(None);
        let looks = |b: &mut NetBuilder, _: Places| {
            let place = b.quantitative_place::<i64>("Water");
            b.seed_amount(place, 5);
            water.set(Some(place));
            let looked = looked.clone();
            b.transition("Look", (), (), move || looked.pass())
                .amount_arc(place.read(4).named("water"));
        };
        let mut yard = scrapyard(&Shape {
            idle_car: true,
            before: &looks,
            crush: &|crush, _| {
                crush.amount_arc(water.get().unwrap().take(3).named("water"));
            },
            ..Shape::default()
        });
        let look = yard.net.transition_named("Look").unwrap();
        yard.net.fire(look).unwrap();
        yard.launched();
        yard.acts(act, Limits::default()).unwrap();
        assert!(!yard.launched().contains(&"Crush".to_owned()), "{act}");
        let (_, car_1) = yard.net.tokens(yard.at.yard.id()).next().unwrap();
        let car_1 = car_1.downcast_ref::<Net>().unwrap().id();
        for car in [car_1, yard.busy] {
            yard.busy = car;
            assert!(!yard.is_held(), "{act}");
        }
        looked.open();
    }
}

/// `Wash`, due at 9:01, 9:02 or 9:03, waits for its van. Due earlier, it keeps `Crush`
/// off the offer, but `Crush` is firable, and holds the car it waits for, as the step
/// finds before `Weigh` launches and after.
#[test]
fn a_timed_transition_holds_a_net_still_though_one_due_earlier_is_firable() {
    for minutes in [1, 2, 3] {
        for loads in [&[][..], &[1]] {
            for how in STEP_AND_FIRE {
                let mut yard = with_wash_due(minutes, loads, 0);
                yard.launches(how);
                let what = format!("{minutes}, {loads:?}, {how}");
                assert_eq!(yard.launched(), vec!["Weigh"; loads.len()], "{what}");
                assert!(yard.is_held(), "{what}");
            }
        }
    }
}

/// `Crush`, due at 9:02, holds car 2. The car is idle now, and `Press` has the one
/// thread: `Crush` holds the car on, though `Wash`, due at 9:01, came first and waits
/// for a van that `Look`, reserved, reads.
#[test]
fn a_timed_transition_that_waits_for_a_thread_holds_on_though_one_due_earlier_is_firable() {
    let (hand, pressed) = (ManualTime::new(NINE), Gate::new());
    let washes_and_presses = |b: &mut NetBuilder, _: Places| {
        b.clock(Clock::simulated(NINE).rate(1.0).source(hand.clone()));
        let (vans, bales) = (b.place::<u32>("Vans"), b.place::<u32>("Bales"));
        b.seed(vans, [1]);
        b.seed(bales, [1]);
        let van = (TakeArc::new(vans).named("van"),);
        b.transition("Wash", van, (), |_: Lent<u32>| {})
            .inline()
            .timing(Timing::after(MINUTE));
        b.transition("Look", (ReadArc::new(vans).named("van"),), (), |_: &u32| {})
            .inline()
            .waits_for_launch();
        let (arcs, pressed) = ((TakeArc::new(bales).named("bale"),), pressed.clone());
        b.transition("Press", arcs, (), move |_: Lent<u32>| pressed.pass());
    };
    let mut yard = scrapyard(&Shape {
        on_a_thread: true,
        crush: &|crush, _| {
            crush.timing(Timing::after(2 * MINUTE));
        },
        ..c_with(&[1], &washes_and_presses)
    });
    let [look, press] = ["Look", "Press"].map(|name| yard.net.transition_named(name).unwrap());
    yard.net.fire(look).unwrap();
    let pressing = yard.net.fire(press).unwrap().expect("named");
    hand.move_on(2 * MINUTE);
    yard.switch("Weigh", false);
    assert_eq!(yard.net.step_with(one_thread()).unwrap(), []);
    yard.remove_the_radio();
    assert_eq!(yard.net.step_with(one_thread()).unwrap(), []);
    assert!(yard.is_held());
    yard.switch("Weigh", true);
    yard.launched();
    yard.net.step_with(one_thread()).unwrap();
    assert_eq!(yard.launched(), ["Weigh"]);
    assert!(yard.is_held());
    pressed.open();
    yard.net.wait(&[pressing]).unwrap();
}
