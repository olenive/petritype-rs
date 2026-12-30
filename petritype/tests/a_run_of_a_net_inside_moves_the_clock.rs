//! A run until an instant that is asked of a net inside another moves the
//! clock of the outermost net, where that stands still (`rules/time.md` 4,
//! 26). Here the outermost net is a scrapyard, whose place `Yard` holds
//! cars, each a net, and a scope lends the car the run is asked of. The run
//! goes to each due instant on its way and never past one at which something
//! is due that it cannot do. Around the car it can do nothing
//! (`rules/in-rust.md` 19), so a timed transition, a try or a deadline there
//! ends it, and it moves no clock while a firing is in flight there. Nor does
//! it move the clock past the horizon that the yard sets (`rules/time.md` 25).
//!
//! Each test's name begins with the letter of its case. The clock reads 09:00
//! as each begins, and nothing here waits by time.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use petritype::drivers::{self, Limits, Mode, RunSummary};
use petritype::{
    Clock, ExternalState, Guard, HorizonForRunsInside, Lent, ManualTime, Nested, Net, NetBuilder,
    NetError, NetId, PlaceRef, ReadArc, Stepping, TakeArc, Timing, Waiting,
};

use crate::support::gate::{Gate, Returns};

const MODES: [Mode; 2] = [Mode::Sequential, Mode::Concurrent];

/// 2027-01-15T09:00:00Z and `minutes` more.
fn at(minutes: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_799_971_200 + 9 * 3_600 + 60 * minutes)
}

fn minutes(n: u64) -> Duration {
    Duration::from_secs(60 * n)
}

fn until(minutes: u64) -> Limits {
    Limits {
        until: Some(at(minutes)),
        ..Limits::default()
    }
}

/// Adds, for each of `due`, a transition `Ring 4`, due that many minutes past
/// 09:00, once.
fn rings(b: &mut NetBuilder, due: &[u64]) {
    let rung = b.place::<u64>("Rung");
    for &minute in due {
        let bell = b.place::<u64>(&format!("Bell {minute}"));
        b.seed(bell, [minute]);
        b.transition(
            format!("Ring {minute}"),
            (TakeArc::new(bell).named("bell"),),
            (rung.named("rung"),),
            |bell: Lent<u64>| (*bell,),
        )
        .timing(Timing::after(minutes(minute)))
        .inline();
    }
}

/// The minutes past 09:00 at which `net` rang, in order.
fn rung(net: &Net) -> Vec<u64> {
    let rung = net.place_named("Rung").expect("a net that rings");
    net.tokens(rung)
        .map(|(_, token)| *token.downcast_ref::<u64>().expect("a minute"))
        .collect()
}

/// A builder of a car that rings at each of `due`.
fn car_builder(due: &[u64]) -> NetBuilder {
    let mut b = NetBuilder::new();
    b.exposed();
    rings(&mut b, due);
    b
}

fn car(due: &[u64]) -> Net {
    car_builder(due).build().expect("a car")
}

/// A builder of a scrapyard that rings at each of `due`, on a clock that
/// stands still at 09:00, and its place `Yard` of `cars`.
fn yard_builder(due: &[u64], cars: Vec<Net>) -> (NetBuilder, PlaceRef<Net>) {
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::simulated(at(0)));
    rings(&mut b, due);
    let yard = b.place_nested::<Net>("Yard");
    b.seed(yard, cars);
    (b, yard)
}

fn yard(due: &[u64], cars: Vec<Net>) -> Net {
    yard_builder(due, cars).0.build().expect("a yard")
}

/// `act` on car `number`, counted from 1, lent by a scope.
fn in_car<R>(net: &mut Net, number: usize, act: impl FnOnce(&mut Net) -> R) -> R {
    let yard = net.place_named("Yard").expect("Yard");
    let (token, _) = net.tokens(yard).nth(number - 1).expect("the car");
    net.nested_scope(yard, token, |nets| act(nets[0].1))
        .expect("a car nothing holds")
}

/// A run of car `number` within `limits`, and where the car rang.
fn local_run(net: &mut Net, number: usize, mode: Mode, limits: Limits) -> (RunSummary, Vec<u64>) {
    in_car(net, number, |car| {
        let summary = drivers::run(car, mode, limits).expect("it runs");
        (summary, rung(car))
    })
}

/// The next due instant of what a clock wait names.
fn waits_until(summary: &RunSummary) -> Option<(SystemTime, &str)> {
    match summary.waiting.as_ref()? {
        Waiting::Clock(clock) => Some((clock.at, &clock.name)),
        other => panic!("{other:?}"),
    }
}

// ----- A: the clock is moved ------------------------------------------------

#[test]
fn a1_a_run_of_a_net_inside_moves_the_clock_to_each_due_instant_and_to_its_own() {
    for mode in MODES {
        let mut net = yard(&[], vec![car(&[]), car(&[4, 8])]);
        let (summary, rung) = local_run(&mut net, 2, mode, until(10));
        assert_eq!(rung, [4, 8], "{mode:?}");
        assert_eq!(net.now(), at(10), "{mode:?}");
        assert!(summary.quiesced && summary.waiting.is_none(), "{mode:?}");
        assert_eq!(summary.counts.landed, 2, "{mode:?}");
    }
}

/// The same of a car's own engine, a subnet of the car, which scopes one in
/// the other lend.
#[test]
fn a1_so_does_a_run_of_a_net_that_two_scopes_lend() {
    for mode in MODES {
        let mut b = car_builder(&[]);
        b.subnet_place("Engine", car(&[4, 8]));
        let mut net = yard(&[], vec![b.build().unwrap()]);
        let summary = in_car(&mut net, 1, |car| {
            let engine = car.place_named("Engine").unwrap();
            car.subnet_scope(engine, |engine| {
                let summary = drivers::run(engine, mode, until(10)).expect("it runs");
                assert_eq!(rung(engine), [4, 8], "{mode:?}");
                summary
            })
            .unwrap()
        });
        assert!(summary.quiesced, "{mode:?}");
        assert_eq!(net.now(), at(10), "{mode:?}");
    }
}

/// What is due around the car holds a run of the car's own engine too, and
/// what is due in the car.
#[test]
fn a2_so_does_a_run_of_a_net_that_two_scopes_lend() {
    for (in_the_yard, in_the_car) in [(6, 7), (7, 6)] {
        let mut b = car_builder(&[in_the_car]);
        b.subnet_place("Engine", car(&[4, 8]));
        let mut net = yard(&[in_the_yard], vec![b.build().unwrap()]);
        in_car(&mut net, 1, |car| {
            let engine = car.place_named("Engine").unwrap();
            car.subnet_scope(engine, |engine| {
                ran(engine, until(10));
                assert_eq!(rung(engine), [4]);
            })
            .unwrap();
        });
        assert_eq!(net.now(), at(6));
    }
}

#[test]
fn a2_it_ends_at_an_instant_at_which_something_is_due_in_the_net_around() {
    for mode in MODES {
        let mut net = yard(&[6], vec![car(&[]), car(&[4, 8])]);
        let (summary, rang) = local_run(&mut net, 2, mode, until(10));
        assert_eq!(rang, [4], "{mode:?}");
        assert_eq!(net.now(), at(6), "{mode:?}");
        assert_eq!(rung(&net), [] as [u64; 0], "{mode:?}: not the run's");
        assert!(!summary.quiesced, "{mode:?}");
        // What the car itself waits for: the summary names nothing around it.
        assert_eq!(waits_until(&summary), Some((at(8), "Ring 8")), "{mode:?}");
        // The yard's is due still, and a run of the yard goes on with it.
        assert_eq!(net.next_due(), Some(at(6)), "{mode:?}");
        drivers::run(&mut net, mode, until(10)).expect("it runs");
        assert_eq!(rung(&net), [6], "{mode:?}");
        assert_eq!(in_car(&mut net, 2, |car| rung(car)), [4, 8], "{mode:?}");
        assert_eq!(net.now(), at(10), "{mode:?}");
    }
}

/// What is due in the car at that very instant is done first.
#[test]
fn a2_at_that_instant_it_does_what_is_due_where_it_fires() {
    for mode in MODES {
        let mut net = yard(&[6], vec![car(&[4, 6, 8])]);
        let (_, rung) = local_run(&mut net, 1, mode, until(10));
        assert_eq!((rung, net.now()), (vec![4, 6], at(6)), "{mode:?}");
    }
}

#[test]
fn a3_it_does_not_move_the_clock_from_an_instant_at_which_something_is_due_around() {
    for mode in MODES {
        let mut net = yard(&[0], vec![car(&[]), car(&[0, 4])]);
        let (summary, rung) = local_run(&mut net, 2, mode, until(10));
        assert_eq!((rung, net.now()), (vec![0], at(0)), "{mode:?}");
        assert!(!summary.quiesced, "{mode:?}");
        assert_eq!(waits_until(&summary), Some((at(4), "Ring 4")), "{mode:?}");
    }
}

#[test]
fn a4_it_ends_at_an_instant_at_which_something_is_due_in_a_net_beside() {
    for mode in MODES {
        let mut net = yard(&[], vec![car(&[5]), car(&[4, 8])]);
        let (_, rang) = local_run(&mut net, 2, mode, until(10));
        assert_eq!((rang, net.now()), (vec![4], at(5)), "{mode:?}");
        assert_eq!(in_car(&mut net, 1, |car| rung(car)), [] as [u64; 0]);
    }
}

#[test]
fn a5_it_fires_what_is_due_in_a_net_inside_its_own() {
    for mode in MODES {
        let mut b = car_builder(&[]);
        let boot = b.place_nested::<Net>("Boot");
        b.seed(boot, [car(&[3])]);
        let mut net = yard(&[], vec![car(&[]), b.build().unwrap()]);
        let radio = in_car(&mut net, 2, |car| {
            let summary = drivers::run(car, mode, until(10)).expect("it runs");
            assert!(summary.quiesced, "{mode:?}");
            let (token, _) = car.tokens(boot.id()).next().unwrap();
            rung(car.nested(boot.id(), token).unwrap()[0].1)
        });
        assert_eq!((radio, net.now()), (vec![3], at(10)), "{mode:?}");
    }
}

/// A run of the outermost net ends there too, which
/// `what_is_due_where_no_step_goes_holds_a_run_given_until` holds.
#[test]
fn a6_it_ends_at_what_is_due_in_a_passive_place_s_net_inside_its_own() {
    for mode in MODES {
        let mut b = car_builder(&[8]);
        let boot = b.place_nested::<Net>("Boot");
        b.stepping(boot, Stepping::Passive);
        b.seed(boot, [car(&[3])]);
        let mut net = yard(&[], vec![car(&[]), b.build().unwrap()]);
        let (summary, rung) = local_run(&mut net, 2, mode, until(10));
        assert_eq!((rung, net.now()), (vec![], at(3)), "{mode:?}");
        assert!(!summary.quiesced, "{mode:?}");
        assert_eq!(waits_until(&summary), Some((at(3), "Ring 3")), "{mode:?}");
    }
}

/// A car with two timers due at 09:04, of which `Paint` waits for the badge
/// that `Inspect`, reserved, reads.
fn car_whose_paint_waits() -> NetBuilder {
    let mut b = car_builder(&[4, 8]);
    let badge = b.place::<u64>("Badge");
    let painted = b.place::<u64>("Painted");
    b.seed(badge, [1]);
    b.transition(
        "Inspect",
        (ReadArc::new(badge).named("badge"),),
        (),
        |_: &u64| {},
    )
    .waits_for_launch()
    .priority(1.0);
    b.transition(
        "Paint",
        (TakeArc::new(badge).named("badge"),),
        (painted.named("painted"),),
        |badge: Lent<u64>| (*badge,),
    )
    .timing(Timing::after(minutes(4)))
    .inline();
    b
}

#[test]
fn a7_it_ends_at_what_is_due_in_its_own_net_and_cannot_launch() {
    for mode in MODES {
        let mut net = yard(
            &[],
            vec![car(&[]), car_whose_paint_waits().build().unwrap()],
        );
        let (summary, rung) = local_run(&mut net, 2, mode, until(10));
        assert_eq!((rung, net.now()), (vec![4], at(4)), "{mode:?}");
        let Some(Waiting::Launch(launch)) = &summary.waiting else {
            panic!("{mode:?}: {:?}", summary.waiting);
        };
        let clock = launch.clock.as_ref().expect("the clock beside it");
        assert_eq!(
            (clock.at, clock.name.as_str()),
            (at(4), "Paint"),
            "{mode:?}"
        );
    }
}

#[test]
fn a7_so_does_a_run_of_the_outermost_net() {
    for mode in MODES {
        let mut b = car_whose_paint_waits();
        b.clock(Clock::simulated(at(0)));
        let mut net = b.build().unwrap();
        let summary = drivers::run(&mut net, mode, until(10)).expect("it runs");
        assert_eq!((rung(&net), net.now()), (vec![4], at(4)), "{mode:?}");
        assert!(matches!(&summary.waiting, Some(Waiting::Launch(launch))
            if launch.clock.as_ref().is_some_and(|clock| clock.name == "Paint")));
    }
}

#[test]
fn a8_without_an_instant_it_moves_nothing_and_waits_for_the_clock() {
    for mode in MODES {
        let mut net = yard(&[], vec![car(&[]), car(&[0, 4])]);
        let (summary, rung) = local_run(&mut net, 2, mode, Limits::default());
        assert_eq!((rung, net.now()), (vec![0], at(0)), "{mode:?}");
        assert!(!summary.quiesced, "{mode:?}");
        assert_eq!(waits_until(&summary), Some((at(4), "Ring 4")), "{mode:?}");
    }
}

/// That `refused` refuses `act` of the net `id`, inside another, in the words
/// of the Python library.
#[track_caller]
fn refused_inside<T: std::fmt::Debug>(id: NetId, act: &str, refused: Result<T, NetError>) {
    let refusal = refused.expect_err("refused");
    assert!(
        matches!(&refusal, NetError::NotOutermost { net, act: told, .. }
        if (*net, *told) == (id, act))
    );
    assert_eq!(
        refusal.to_string(),
        format!(
            "{act} of the net {id:?} is refused: the net is inside another and goes by the clock \
             of the outermost net, which is moved through that net"
        )
    );
}

#[test]
fn a9_the_program_s_own_moves_of_the_clock_stay_refused_at_a_net_inside() {
    let mut net = yard(&[], vec![car(&[4])]);
    in_car(&mut net, 1, |car| {
        let id = car.id();
        let clock = Clock::simulated(at(0));
        refused_inside(id, "advancing the clock", car.advance());
        refused_inside(id, "advancing the clock", car.advance_to(at(1)));
        refused_inside(id, "advancing the clock", car.advance_by(minutes(1)));
        refused_inside(id, "setting the clock's rate", car.set_clock_rate(1.0));
        refused_inside(id, "setting the clock", car.set_clock(clock));
    });
    assert_eq!(net.now(), at(0));
}

#[test]
fn a10_a_run_of_the_outermost_net_launches_all_that_is_due_in_its_tree() {
    for mode in MODES {
        let mut net = yard(&[6], vec![car(&[5]), car(&[4, 8])]);
        let summary = drivers::run(&mut net, mode, until(10)).expect("it runs");
        assert!(summary.quiesced, "{mode:?}");
        assert_eq!((rung(&net), net.now()), (vec![6], at(10)), "{mode:?}");
        assert_eq!(in_car(&mut net, 1, |car| rung(car)), [5], "{mode:?}");
        assert_eq!(in_car(&mut net, 2, |car| rung(car)), [4, 8], "{mode:?}");
    }
}

/// A recheck around it is due as a timed transition is.
#[test]
fn a2_it_ends_at_a_recheck_that_is_due_in_the_net_around() {
    for mode in MODES {
        let (mut b, _) = yard_builder(&[], vec![car(&[4, 8])]);
        let look = looking(&mut b);
        let mut net = b.build().unwrap();
        assert!(!net.transition_status(look).unwrap().enabled, "asked");
        assert_eq!(net.next_due(), Some(at(3)));
        let (_, rung) = local_run(&mut net, 1, mode, until(10));
        assert_eq!((rung, net.now()), (vec![], at(3)), "{mode:?}");
    }
}

// ----- what a scope lends keeps up with the nets around ----------------------

/// What is due in a car is looked at again once the car has changed: a scope
/// opened after a change of one car lends another with what is due now.
#[test]
fn a4_a_run_goes_by_what_is_due_beside_it_as_its_scope_opens() {
    for mode in MODES {
        let (b, yard) = yard_builder(&[], vec![car(&[5]), car(&[]), car(&[7])]);
        let mut net = b.build().unwrap();
        local_run(&mut net, 2, mode, until(3));
        assert_eq!(net.now(), at(3), "{mode:?}");
        // Car 1 no longer has anything due; car 3 has.
        in_car(&mut net, 1, |car| {
            let bell = car.place_named("Bell 5").unwrap();
            let (token, _) = car.tokens(bell).next().unwrap();
            car.remove(bell, token).unwrap();
        });
        local_run(&mut net, 2, mode, until(10));
        assert_eq!(net.now(), at(7), "{mode:?}");
        // Car 3 rings, and then nothing around is due.
        local_run(&mut net, 3, mode, until(8));
        assert_eq!(net.now(), at(8), "{mode:?}");
        // A car put into the yard starts its wait there.
        net.put(yard, car(&[4]));
        local_run(&mut net, 2, mode, until(20));
        assert_eq!(net.now(), at(12), "{mode:?}");
        // Taken out, it holds nothing back.
        let (token, _) = net.tokens(yard.id()).nth(3).unwrap();
        net.remove(yard.id(), token).unwrap();
        local_run(&mut net, 2, mode, until(20));
        assert_eq!(net.now(), at(20), "{mode:?}");
    }
}

/// Adds `Look`, whose guard refuses and is asked again three minutes after.
fn looking(b: &mut NetBuilder) -> petritype::TransitionId {
    let sky = b.place::<u64>("Sky");
    b.seed(sky, [1]);
    b.transition(
        "Look",
        (TakeArc::new(sky).named("sky"),),
        (),
        |_: Lent<u64>| {},
    )
    .guard(Guard::function("clear", ("sky",), |_: &u64| false))
    .reads_external_state(ExternalState::new().recheck_every(minutes(3)))
    .id()
}

/// A recheck beside it is set again as it is asked, which changes no net.
#[test]
fn a4_a_run_goes_by_a_recheck_that_was_asked_again_beside_it() {
    let mut beside = car_builder(&[]);
    let look = looking(&mut beside);
    let (b, yard) = yard_builder(&[], vec![car(&[]), beside.build().unwrap()]);
    let mut net = b.build().unwrap();
    let asked = |net: &Net| {
        let (token, _) = net.tokens(yard.id()).nth(1).unwrap();
        let beside = net.nested(yard.id(), token).unwrap()[0].1;
        assert!(!beside.transition_status(look).unwrap().enabled);
    };
    for ends_at in [3, 6, 9] {
        asked(&net);
        local_run(&mut net, 1, Mode::Sequential, until(10));
        assert_eq!(net.now(), at(ends_at));
    }
}

/// Another clock starts every wait over, those of the nets beside the run's
/// too.
#[test]
fn a4_a_run_goes_by_the_waits_that_another_clock_started_over() {
    let mut net = yard(&[], vec![car(&[5]), car(&[])]);
    local_run(&mut net, 2, Mode::Sequential, until(3));
    net.set_clock(Clock::simulated(at(30))).unwrap();
    local_run(&mut net, 2, Mode::Sequential, until(60));
    assert_eq!(net.now(), at(35));
}

/// What a scope lends asks nothing: a guard that reads external state, of a
/// timed transition around the car or in a car beside it, is asked by no
/// scope, and the run goes by what it last answered.
#[test]
fn a2_a_scope_asks_no_guard_of_the_nets_around() {
    let asked = Arc::new(AtomicUsize::new(0));
    let sirens = |b: &mut NetBuilder| {
        let sky = b.place::<u64>("Sky");
        b.seed(sky, [1]);
        let asked = Arc::clone(&asked);
        b.transition(
            "Sound",
            (TakeArc::new(sky).named("sky"),),
            (),
            |_: Lent<u64>| {},
        )
        .guard(Guard::function("raid", ("sky",), move |_: &u64| {
            asked.fetch_add(1, Ordering::SeqCst);
            true
        }))
        .reads_external_state(ExternalState::new())
        .timing(Timing::after(minutes(6)));
    };
    let mut beside = car_builder(&[]);
    sirens(&mut beside);
    let (mut b, _) = yard_builder(&[], vec![car(&[4, 8]), beside.build().unwrap()]);
    sirens(&mut b);
    let mut net = b.build().unwrap();
    assert_eq!(net.next_due(), Some(at(4)));
    let before = asked.load(Ordering::SeqCst);
    for _ in 0..3 {
        in_car(&mut net, 1, |car| assert_eq!(car.now(), at(0)));
    }
    let (_, rung) = local_run(&mut net, 1, Mode::Sequential, until(10));
    assert_eq!(asked.load(Ordering::SeqCst), before);
    assert_eq!((rung, net.now()), (vec![4], at(6)));
}

/// A net whose token a firing around has taken is around the run's net too.
#[test]
fn a4_it_ends_at_what_is_due_in_a_net_that_a_firing_around_has_taken() {
    for mode in MODES {
        let (mut b, place) = yard_builder(&[], vec![car(&[3]), car(&[2, 8])]);
        let tow = b
            .transition(
                "Tow",
                (TakeArc::new(place).named("car"),),
                (),
                |_: Lent<Net>| {},
            )
            .waits_for_launch()
            .id();
        let mut net = b.build().unwrap();
        net.fire(tow).unwrap().expect("reserved");
        // The first car is taken, so the second is the first at rest.
        let (_, rung) = local_run(&mut net, 1, mode, until(10));
        assert_eq!((rung, net.now()), (vec![2], at(3)), "{mode:?}");
    }
}

/// A car that a closure took out of its scope, and that is an outermost net
/// later, lends its own engine as any outermost net does.
#[test]
fn a1_so_does_a_run_in_a_car_that_was_once_taken_out_of_its_scope() {
    let mut b = car_builder(&[]);
    b.subnet_place("Engine", car(&[4, 8]));
    let mut net = yard(&[], vec![b.build().unwrap()]);
    let mut taken = None;
    let swapped = catch_unwind(AssertUnwindSafe(|| {
        in_car(&mut net, 1, |lent| {
            taken = Some(std::mem::replace(lent, car(&[])));
        });
    }));
    assert!(swapped.is_err(), "a scope keeps the net it lent");
    let (lot, place) = yard_builder(&[], vec![]);
    let mut lot = lot.build().unwrap();
    lot.put(place, taken.unwrap());
    let mut car = lot.take(place, 1).pop().unwrap();
    let engine = car.place_named("Engine").unwrap();
    car.subnet_scope(engine, |engine| ran(engine, until(10)))
        .unwrap();
    assert_eq!(car.now(), at(10));
}

/// A token that carries two nets, which one scope lends together.
#[derive(Debug)]
struct Rig {
    cab: Net,
    trailer: Net,
}

impl Nested for Rig {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("cab", &self.cab), ("trailer", &self.trailer)]
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("cab", &mut self.cab), ("trailer", &mut self.trailer)]
    }
}

/// `act` on the cab and the trailer of a rig, lent together, and what the
/// clock reads after it.
fn in_rig(cab: Net, trailer: Net, act: impl FnOnce(&mut Net, &mut Net)) -> SystemTime {
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::simulated(at(0)));
    let rigs = b.place_nested::<Rig>("Rigs");
    b.seed(rigs, [Rig { cab, trailer }]);
    let mut net = b.build().unwrap();
    let (token, _) = net.tokens(rigs.id()).next().unwrap();
    net.nested_scope(rigs.id(), token, |nets| {
        let [(_, cab), (_, trailer)] = nets else {
            panic!("two nets");
        };
        act(cab, trailer);
    })
    .unwrap();
    net.now()
}

fn ran(net: &mut Net, limits: Limits) {
    drivers::run(net, Mode::Sequential, limits).expect("it runs");
}

/// The nets of one token are around each other, and the program can change
/// one before it runs the other.
#[test]
fn a4_a_run_goes_by_what_is_due_in_a_net_lent_beside_its_own() {
    let now = in_rig(car(&[4, 8]), car(&[6]), |cab, _| ran(cab, until(10)));
    assert_eq!(now, at(6), "the trailer's is due");

    let now = in_rig(car(&[4, 8]), car(&[6]), |cab, trailer| {
        ran(cab, until(10));
        ran(trailer, Limits::default());
        assert_eq!(rung(trailer), [6]);
        ran(cab, until(10));
        assert_eq!(rung(cab), [4, 8]);
    });
    assert_eq!(now, at(10), "the trailer rang, and nothing there is due");

    let now = in_rig(car(&[4]), car(&[6]), |cab, trailer| {
        let ring = trailer.transition_named("Ring 6").unwrap();
        trailer.switch_off(ring).unwrap();
        ran(cab, until(3));
        trailer.switch_on(ring).unwrap();
        ran(cab, until(10));
    });
    assert_eq!(now, at(9), "switched on at 09:03, it waits from there");

    let mut b = car_builder(&[]);
    looking(&mut b);
    let now = in_rig(car(&[]), b.build().unwrap(), |cab, trailer| {
        assert!(trailer.fire(None).unwrap().is_none());
        ran(cab, until(10));
    });
    assert_eq!(now, at(3), "a fire that fired nothing set a recheck");
}

/// Whatever a call does there: a try that failed has its next one due, and a
/// call that fails has done what it did.
#[test]
fn c5_a_run_goes_by_a_try_due_in_a_net_lent_beside_its_own() {
    let mut b = car_builder(&[]);
    slipping(&mut b);
    let trailer = b.build().unwrap();
    let now = in_rig(car(&[4]), trailer, |cab, trailer| {
        let tow = trailer.transition_named("Tow").unwrap();
        let firing = trailer.fire(tow).unwrap().expect("named");
        assert!(firing.is_between_tries());
        ran(cab, until(10));
        assert_eq!((cab.now(), rung(cab)), (at(5), vec![4]));
        trailer.catch_up().expect("nothing is refused");
        assert!(firing.outcome().is_some());
        ran(cab, until(7));
        assert_eq!(cab.now(), at(7));
    });
    assert_eq!(now, at(7));

    let mut b = car_builder(&[]);
    slipping(&mut b);
    let trailer = b.build().unwrap();
    let now = in_rig(car(&[]), trailer, |cab, trailer| {
        let tow = trailer.transition_named("Tow").unwrap();
        let firing = trailer.fire(tow).unwrap().expect("named");
        trailer.cancel(firing.id()).expect("it is between tries");
        assert!(firing.outcome().is_some());
        ran(cab, until(10));
    });
    assert_eq!(now, at(10));
}

/// Adds `Tow`, inline, whose tries fail, the next due five minutes after.
fn slipping(b: &mut NetBuilder) {
    let order = b.place::<u64>("Order");
    b.seed(order, [1]);
    b.transition(
        "Tow",
        (TakeArc::new(order).named("order"),),
        (),
        |_: Lent<u64>| -> Result<(), std::io::Error> { Err(std::io::Error::other("slipped")) },
    )
    .tries(2)
    .wait_between_tries(Timing::after(minutes(5)))
    .inline();
}

#[test]
fn c1_a_firing_in_flight_in_a_net_lent_beside_its_own_holds_the_clock() {
    let gate = Gate::new();
    let mut b = car_builder(&[]);
    let strip = strip(&mut b, &gate);
    let now = in_rig(car(&[4]), b.build().unwrap(), |cab, trailer| {
        let returned = Returns::of(trailer);
        let firing = trailer.fire(strip).unwrap().expect("named");
        ran(cab, until(10));
        assert_eq!((cab.now(), trailer.is_in_flight(strip)), (at(0), true));
        gate.open();
        returned.next();
        trailer
            .wait(std::slice::from_ref(&firing))
            .expect("it lands");
        ran(cab, until(10));
    });
    assert_eq!(now, at(10));
}

/// A net inside one of them changes under a scope of its own, while the other
/// runs.
#[test]
fn a4_a_run_goes_by_a_change_deep_in_a_net_lent_beside_its_own() {
    let mut b = car_builder(&[]);
    let winch = b.subnet_place("Winch", car(&[6]));
    let now = in_rig(car(&[8]), b.build().unwrap(), |cab, trailer| {
        trailer
            .subnet_scope(winch.id(), |winch| {
                ran(cab, until(10));
                assert_eq!(cab.now(), at(6));
                ran(winch, Limits::default());
                ran(cab, until(7));
                assert_eq!(cab.now(), at(7));
            })
            .unwrap();
        ran(cab, until(10));
        assert_eq!(rung(cab), [8]);
    });
    assert_eq!(now, at(10));
}

// ----- C: firings around the run's net ----------------------------------------

/// `Strip`, whose function waits at `gate` on a thread, its deadline five
/// minutes after its launch.
fn strip(b: &mut NetBuilder, gate: &Gate) -> petritype::TransitionId {
    let gate = gate.clone();
    let wreck = b.place::<u64>("Wreck");
    let parts = b.place::<u64>("Parts");
    b.seed(wreck, [1]);
    b.transition(
        "Strip",
        (TakeArc::new(wreck).named("wreck"),),
        (parts.named("parts"),),
        move |wreck: Lent<u64>| {
            gate.pass();
            (*wreck,)
        },
    )
    .net_time_deadline(Timing::after(minutes(5)))
    .id()
}

#[test]
fn c1_a_firing_in_flight_in_the_net_around_holds_the_clock() {
    for mode in MODES {
        let gate = Gate::new();
        let (mut b, _) = yard_builder(&[], vec![car(&[]), car(&[0, 8])]);
        let strip = strip(&mut b, &gate);
        let mut net = b.build().unwrap();
        let returns = Returns::of(&mut net);
        let firing = net.fire(strip).unwrap().expect("named");
        let (summary, rang) = local_run(&mut net, 2, mode, until(10));
        assert_eq!((rang, net.now()), (vec![0], at(0)), "{mode:?}");
        assert!(
            net.is_in_flight(strip),
            "{mode:?}: not failed by its deadline"
        );
        assert!(!summary.quiesced, "{mode:?}");
        assert_eq!(waits_until(&summary), Some((at(8), "Ring 8")), "{mode:?}");
        gate.open();
        returns.next();
        // Returned and not landed, it is in flight still: the scope reaches
        // nothing around the car.
        local_run(&mut net, 2, mode, until(10));
        assert_eq!(net.now(), at(0), "{mode:?}");
        net.wait(std::slice::from_ref(&firing)).expect("it lands");
        local_run(&mut net, 2, mode, until(10));
        assert_eq!(net.now(), at(10), "{mode:?}");
        let parts = net.place_named("Parts").unwrap();
        assert_eq!(net.count(parts), 1, "{mode:?}");
    }
}

/// `Tow`, inline, whose tries fail, the next due five minutes after, and its
/// deadline `deadline` minutes after its launch. With `car`, it reads the car
/// it tows.
fn tow(net: NetBuilder, yard: PlaceRef<Net>, car: bool, deadline: u64) -> Net {
    let mut b = net;
    let order = b.place::<u64>("Order");
    b.seed(order, [1]);
    let slipped = || -> Result<(), std::io::Error> { Err(std::io::Error::other("slipped")) };
    let order = TakeArc::new(order).named("order");
    let mut tow = if car {
        b.transition(
            "Tow",
            (order, ReadArc::new(yard).named("car")),
            (),
            move |_: Lent<u64>, _: &Net| slipped(),
        )
    } else {
        b.transition("Tow", (order,), (), move |_: Lent<u64>| slipped())
    };
    tow.tries(2)
        .wait_between_tries(Timing::after(minutes(5)))
        .net_time_deadline(Timing::after(minutes(deadline)))
        .inline();
    b.build().expect("a yard that tows")
}

/// C2, C3 and C4 do not arise: a firing between tries that holds the car
/// refuses the scope, so no run is asked of it (`rules/in-rust.md` 19).
#[test]
fn c2_c3_c4_a_firing_around_that_holds_the_car_refuses_the_scope_of_a_run() {
    let (b, yard) = yard_builder(&[], vec![car(&[4])]);
    let mut net = tow(b, yard, true, 60);
    let tow = net.transition_named("Tow").unwrap();
    let firing = net.fire(tow).unwrap().expect("named");
    assert!(firing.is_between_tries());
    let (token, _) = net.tokens(yard.id()).next().unwrap();
    for limits in [until(10), until(3), Limits::default()] {
        let refused = net.nested_scope(yard.id(), token, |nets| {
            drivers::run(nets[0].1, Mode::Sequential, limits).map(|_| ())
        });
        assert!(matches!(refused, Err(NetError::BeingRead { .. })));
    }
    assert_eq!(net.now(), at(0));
}

#[test]
fn c5_a_try_due_in_the_net_around_ends_it_and_waits_for_a_call_there() {
    for mode in MODES {
        let (b, yard) = yard_builder(&[], vec![car(&[]), car(&[4, 8])]);
        let mut net = tow(b, yard, false, 60);
        let tow = net.transition_named("Tow").unwrap();
        let firing = net.fire(tow).unwrap().expect("named");
        let (summary, rang) = local_run(&mut net, 2, mode, until(10));
        assert_eq!((rang, net.now()), (vec![4], at(5)), "{mode:?}");
        assert!(!summary.quiesced, "{mode:?}");
        assert_eq!(waits_until(&summary), Some((at(8), "Ring 8")), "{mode:?}");
        assert!(firing.is_between_tries(), "{mode:?}: not launched");
        net.catch_up().expect("nothing is refused");
        assert!(firing.outcome().is_some(), "{mode:?}: tried, and failed");
        local_run(&mut net, 2, mode, until(10));
        assert_eq!(net.now(), at(10), "{mode:?}");
    }
}

#[test]
fn c5_so_does_the_deadline_of_a_firing_between_tries_around() {
    for mode in MODES {
        let (b, yard) = yard_builder(&[], vec![car(&[2, 8])]);
        let mut net = tow(b, yard, false, 3);
        let tow = net.transition_named("Tow").unwrap();
        let firing = net.fire(tow).unwrap().expect("named");
        let (_, rung) = local_run(&mut net, 1, mode, until(10));
        assert_eq!((rung, net.now()), (vec![2], at(3)), "{mode:?}");
        assert!(firing.is_between_tries(), "{mode:?}: not failed");
    }
}

/// A firing reserved around it is not in flight, and holds no clock still.
#[test]
fn c5_a_firing_reserved_around_it_does_not_end_it() {
    for mode in MODES {
        let (mut b, _) = yard_builder(&[], vec![car(&[4])]);
        let order = b.place::<u64>("Order");
        b.seed(order, [1]);
        let crush = b
            .transition(
                "Crush",
                (TakeArc::new(order).named("order"),),
                (),
                |_: Lent<u64>| {},
            )
            .waits_for_launch()
            .id();
        let mut net = b.build().unwrap();
        net.fire(crush).unwrap().expect("reserved");
        let (_, rung) = local_run(&mut net, 1, mode, until(10));
        assert_eq!((rung, net.now()), (vec![4], at(10)), "{mode:?}");
    }
}

// ----- B: the horizon ----------------------------------------------------------

use HorizonForRunsInside::{NotAtAll, ToAnyInstant, UpTo};

/// Car 2 rings at each of `due`, and its yard has the horizon `horizon`.
fn yard_with(horizon: HorizonForRunsInside, due: &[u64]) -> Net {
    let mut net = yard(&[], vec![car(&[]), car(due)]);
    net.set_horizon_for_runs_inside(horizon).unwrap();
    net
}

#[test]
fn b1_unless_the_net_says_otherwise_the_horizon_is_to_any_instant() {
    let net = yard(&[], vec![car(&[4, 8])]);
    assert_eq!(net.horizon_for_runs_inside().unwrap(), ToAnyInstant);
    assert_eq!(HorizonForRunsInside::default(), ToAnyInstant);
}

#[test]
fn b2_a_run_of_a_net_inside_ends_at_the_horizon() {
    for mode in MODES {
        let mut net = yard_with(UpTo(at(5)), &[4, 8]);
        let (summary, rang) = local_run(&mut net, 2, mode, until(10));
        assert_eq!((rang, net.now()), (vec![4], at(5)), "{mode:?}");
        assert!(!summary.quiesced, "{mode:?}");
        assert_eq!(waits_until(&summary), Some((at(8), "Ring 8")), "{mode:?}");
        // Set to a later instant, it lets the next run go on.
        net.set_horizon_for_runs_inside(UpTo(at(9))).unwrap();
        let (_, rung) = local_run(&mut net, 2, mode, until(10));
        assert_eq!((rung, net.now()), (vec![4, 8], at(9)), "{mode:?}");
    }
}

/// What is due at the horizon itself is done.
#[test]
fn b2_it_does_what_is_due_at_the_horizon() {
    for mode in MODES {
        let mut net = yard_with(UpTo(at(8)), &[4, 8, 9]);
        let (_, rung) = local_run(&mut net, 2, mode, until(10));
        assert_eq!((rung, net.now()), (vec![4, 8], at(8)), "{mode:?}");
    }
}

#[test]
fn b2_the_horizon_holds_for_a_net_that_two_scopes_lend() {
    let mut b = car_builder(&[]);
    b.subnet_place("Engine", car(&[4, 8]));
    let mut net = yard(&[], vec![b.build().unwrap()]);
    net.set_horizon_for_runs_inside(UpTo(at(5))).unwrap();
    in_car(&mut net, 1, |car| {
        let engine = car.place_named("Engine").unwrap();
        car.subnet_scope(engine, |engine| ran(engine, until(10)))
            .unwrap();
    });
    assert_eq!(net.now(), at(5));
}

#[test]
fn b3_a_later_horizon_lets_no_run_pass_its_own_instant() {
    for mode in MODES {
        let mut net = yard_with(UpTo(at(30)), &[4, 8, 12]);
        let (_, rung) = local_run(&mut net, 2, mode, until(10));
        assert_eq!((rung, net.now()), (vec![4, 8], at(10)), "{mode:?}");
    }
}

#[test]
fn b4_b5_with_no_horizon_ahead_a_run_does_what_is_due_and_moves_nothing() {
    for mode in MODES {
        for horizon in [NotAtAll, UpTo(at(0)), UpTo(at(0) - minutes(10))] {
            let mut net = yard_with(horizon, &[0, 4]);
            let (summary, rung) = local_run(&mut net, 2, mode, until(10));
            assert_eq!((rung, net.now()), (vec![0], at(0)), "{mode:?}, {horizon:?}");
            assert_eq!(waits_until(&summary), Some((at(4), "Ring 4")));
        }
    }
}

/// B6 and B7 do not arise: a scope borrows the net whose horizon it is until
/// it ends (`tests/ui/fail_the_horizon_is_set_during_a_run_inside.rs`), and
/// the net it lends is refused.
#[test]
fn b6_b7_b9_the_horizon_is_asked_and_set_at_the_outermost_net_alone() {
    let mut net = yard_with(UpTo(at(5)), &[4]);
    in_car(&mut net, 2, |car| {
        let id = car.id();
        let far = "how far a run of a net inside may move the clock";
        let asked = car.horizon_for_runs_inside();
        refused_inside(id, &format!("reading {far}"), asked);
        let set = car.set_horizon_for_runs_inside(NotAtAll);
        refused_inside(id, &format!("setting {far}"), set);
    });
    assert_eq!(net.horizon_for_runs_inside().unwrap(), UpTo(at(5)));
}

/// A horizon between two milliseconds is taken down to the one before
/// (`rules/time.md` 25), which the exact sum of the clock shows: 0.6
/// milliseconds more is less than the next. It is given back as it was set.
#[test]
fn b5_the_instant_of_a_horizon_is_taken_down_to_a_whole_millisecond() {
    let half = Duration::from_micros(500);
    for mode in MODES {
        let horizon = UpTo(at(5) + half);
        let mut net = yard_with(horizon, &[4, 8]);
        local_run(&mut net, 2, mode, until(10));
        assert_eq!(net.now(), at(5), "{mode:?}");
        assert_eq!(net.horizon_for_runs_inside().unwrap(), horizon);
        net.advance_by(Duration::from_micros(600)).unwrap();
        assert_eq!(net.now(), at(5), "{mode:?}");

        // Less than a millisecond ahead of the reading is not ahead.
        let mut net = yard_with(UpTo(at(0) + half), &[4]);
        local_run(&mut net, 2, mode, until(10));
        net.advance_by(half).unwrap();
        assert_eq!(net.now(), at(0), "{mode:?}");
    }
}

#[test]
fn b8_the_horizon_limits_no_run_nor_advance_of_the_outermost_net() {
    for mode in MODES {
        let mut net = yard_with(UpTo(at(5)), &[4, 8]);
        drivers::run(&mut net, mode, until(10)).expect("it runs");
        assert_eq!(in_car(&mut net, 2, |car| rung(car)), [4, 8], "{mode:?}");
        assert_eq!(net.now(), at(10), "{mode:?}");
        assert_eq!(net.advance_to(at(20)).unwrap(), at(20), "{mode:?}");
    }
}

#[test]
fn b10_the_net_keeps_its_horizon_as_it_is_given_another_clock() {
    let (mut b, _) = yard_builder(&[], vec![car(&[]), car(&[4, 8])]);
    b.horizon_for_runs_inside(UpTo(at(35)));
    let mut net = b.build().unwrap();
    assert_eq!(net.horizon_for_runs_inside().unwrap(), UpTo(at(35)));
    for clock in [Clock::real(), Clock::simulated(at(30))] {
        net.set_clock(clock).unwrap();
        assert_eq!(net.horizon_for_runs_inside().unwrap(), UpTo(at(35)));
    }
    let (_, rung) = local_run(&mut net, 2, Mode::Sequential, until(40));
    assert_eq!((rung, net.now()), (vec![4], at(35)));
}

/// A duplicate has the horizon of its original, as it has a copy of its clock;
/// one of a net inside another is an outermost net that nobody set one for.
/// A save holds none: a net restored has what its template builds it with.
#[cfg(feature = "serde")]
#[test]
fn b11_a_duplicate_has_the_horizon_and_a_save_holds_none() {
    use petritype::Templates;

    let mut templates = Templates::new();
    templates.register("lot", |_| {
        let mut b = NetBuilder::new();
        b.exposed();
        b.clock(Clock::simulated(at(0)));
        b.horizon_for_runs_inside(UpTo(at(7)));
        b.build()
    });
    let mut net = templates.build("lot", &Default::default()).unwrap();
    net.set_horizon_for_runs_inside(NotAtAll).unwrap();
    let copy = net.duplicate().unwrap();
    assert_eq!(copy.horizon_for_runs_inside().unwrap(), NotAtAll);
    let saved = net.to_json().unwrap();
    assert!(!saved.to_string().contains("orizon"));
    let restored = templates.restore(saved).unwrap();
    assert_eq!(restored.horizon_for_runs_inside().unwrap(), UpTo(at(7)));

    // One that no template built, and one inside another.
    let mut b = NetBuilder::new();
    b.horizon_for_runs_inside(NotAtAll);
    let office = b.subnet_place("Office", NetBuilder::new().build().unwrap());
    let mut net = b.build().unwrap();
    net.set_horizon_for_runs_inside(UpTo(at(5))).unwrap();
    let copy = net.duplicate().unwrap();
    assert_eq!(copy.horizon_for_runs_inside().unwrap(), UpTo(at(5)));
    let copy = net.subnet(office.id()).unwrap().duplicate().unwrap();
    assert_eq!(copy.horizon_for_runs_inside().unwrap(), ToAnyInstant);
}

#[test]
fn b12_a_car_taken_out_of_its_tree_has_the_horizon_to_any_instant() {
    let mut b = car_builder(&[4]);
    b.horizon_for_runs_inside(UpTo(at(1)));
    let (mut lot, yard) = yard_builder(&[], vec![b.build().unwrap()]);
    lot.horizon_for_runs_inside(NotAtAll);
    let mut net = lot.build().unwrap();
    let car = net.take(yard, 1).pop().unwrap();
    assert_eq!(car.horizon_for_runs_inside().unwrap(), ToAnyInstant);
    assert_eq!(net.horizon_for_runs_inside().unwrap(), NotAtAll);
}

// ----- D: a clock that moves -----------------------------------------------------

/// On a clock that moves the horizon does not count, nor does what is due
/// around the net. D2 does not arise: nothing sets the rate while a scope
/// lends, since the net whose clock it is is borrowed.
#[test]
fn d1_on_a_clock_that_moves_the_horizon_does_not_count() {
    for mode in MODES {
        let hand = ManualTime::new(at(0));
        let (mut lot, _) = yard_builder(&[2], vec![car(&[4])]);
        lot.clock(Clock::simulated(at(0)).rate(1.0).source(hand.clone()));
        lot.horizon_for_runs_inside(NotAtAll);
        let mut net = lot.build().unwrap();
        // The run sleeps until the time has come, whenever that is.
        let moving = std::thread::spawn(move || hand.move_on(minutes(10)));
        let (_, rung) = local_run(&mut net, 1, mode, until(10));
        moving.join().unwrap();
        assert_eq!((rung, net.now()), (vec![4], at(10)), "{mode:?}");
    }
}
