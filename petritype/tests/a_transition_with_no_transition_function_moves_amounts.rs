//! A transition with no transition function, `b.transition_no_function(name)`,
//! moves the amounts its arcs declare: its firing takes no thread and lands
//! within the call that launches it, as an inline firing does, and cannot
//! fail.

use std::num::NonZeroUsize;
use std::time::{Duration, SystemTime};

use petritype::control::Value;
use petritype::drivers::{self, Limits, Mode};
use petritype::{
    AmountDoes, AnyAmount, AnyLevel, Clock, Command, CommandError, Does, Event, FailureKind,
    Filter, FiringAmount, Guard, Launch, Level, LevelBuilder, ManualTime, Net, NetBuilder, Outcome,
    PlaceId, QuantityRef, ReadArc, ResetArc, SurveyArc, TakeArc, Timing, TransitionId,
};

use crate::support;
use support::gate::Gate;

/// 2027-01-15T08:00:00Z.
fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// Has a net start no thread: a launch that asks for one is refused.
fn no_thread(_: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    Err(std::io::Error::other("no thread is to be had"))
}

struct Garden {
    well: QuantityRef<i64>,
    butt: QuantityRef<i64>,
}

/// `Well`, which holds `well`, and `Butt`, empty, with this capacity.
fn garden(b: &mut NetBuilder, well: i64, capacity: i64) -> Garden {
    let places = Garden {
        well: b.quantitative_place("Well"),
        butt: b.quantitative_place("Butt"),
    };
    b.seed_amount(places.well, well);
    b.capacity(places.butt, capacity);
    places
}

impl Garden {
    /// `Pump`, or another name: 2 out of `Well` and into `Butt`.
    fn pump(
        &self,
        b: &mut NetBuilder,
        name: &str,
        declare: impl FnOnce(&mut Pump<'_>),
    ) -> TransitionId {
        self.moving(b, name, 2, declare)
    }

    fn moving(
        &self,
        b: &mut NetBuilder,
        name: &str,
        amount: i64,
        declare: impl FnOnce(&mut Pump<'_>),
    ) -> TransitionId {
        let mut pump = b.transition_no_function(name);
        pump.amount_arc(self.well.take(amount).named("out_of"))
            .amount_arc(self.butt.put(amount).named("into"));
        declare(&mut pump);
        pump.id()
    }

    fn present(&self, net: &Net) -> (i64, i64) {
        (net.level(self.well).amount, net.level(self.butt).amount)
    }
}

type Pump<'b> = petritype::TransitionBuilder<'b, petritype::NoFunction>;

/// The garden of 10 in `Well` and room for 7 in `Butt`, with one `Pump`.
fn pumping(declare: impl FnOnce(&mut Pump<'_>)) -> (Net, Garden, TransitionId) {
    let mut b = NetBuilder::new();
    let places = garden(&mut b, 10, 7);
    let pump = places.pump(&mut b, "Pump", declare);
    let mut net = b.build().unwrap();
    net.record_events(true);
    (net, places, pump)
}

fn landed(firing: &petritype::Firing) -> bool {
    matches!(firing.outcome(), Some(Outcome::Landed { produced, .. }) if produced.is_empty())
}

// ----- one firing -----------------------------------------------------------------

#[test]
fn a_firing_by_name_has_landed_as_the_call_returns_and_took_no_thread() {
    let (mut net, places, pump) = pumping(|_| {});
    net.set_thread_starter(no_thread);
    let firing = net.fire(pump).expect("it needs no thread").expect("named");
    assert!(landed(&firing));
    assert_eq!(places.present(&net), (8, 2));
    assert!(net.in_flight().is_empty());
}

#[test]
fn an_observer_is_told_what_a_firing_with_a_function_tells() {
    let told = |has_function: bool| {
        let mut b = NetBuilder::new();
        let places = garden(&mut b, 10, 7);
        let pump = if has_function {
            b.transition("Pump", (), (), || ())
                .amount_arc(places.well.take(2).named("out_of"))
                .amount_arc(places.butt.put(2).named("into"))
                .inline()
                .id()
        } else {
            places.pump(&mut b, "Pump", |_| {})
        };
        let mut net = b.build().unwrap();
        net.record_events(true);
        net.fire(pump).unwrap();
        let events: Vec<Event> = net.drain_events().collect();
        let [
            Event::Launched {
                firing,
                tokens,
                amounts: launched,
                deadline_at,
                ..
            },
            Event::Landed {
                firing: landed,
                produced,
                note,
                amounts,
                ..
            },
        ] = &events[..]
        else {
            panic!("{events:?}")
        };
        assert_eq!((firing, *deadline_at), (landed, None));
        assert_eq!((tokens, note), (&Some(Vec::new()), &None));
        assert!(produced.is_empty());
        (launched.clone(), amounts.clone(), places)
    };
    let (launched, landed, places) = told(false);
    let (launched_with, landed_with, _) = told(true);
    let amount = |arc: &str, place: PlaceId, does, level: LevelBuilder<i64>| FiringAmount {
        arc: arc.to_owned(),
        place,
        does,
        amount: AnyAmount::Whole(2),
        level: AnyLevel::Whole(level.build().unwrap()),
    };
    let both = |well, butt| {
        [
            amount("out_of", places.well.id(), AmountDoes::Take, well),
            amount("into", places.butt.id(), AmountDoes::Put, butt),
        ]
    };
    assert_eq!(
        launched,
        both(Level::of(8).out(2), Level::of(0).coming(2).capacity(7))
    );
    assert_eq!(landed, both(Level::of(8), Level::of(2).capacity(7)));
    assert_eq!((launched, landed), (launched_with, landed_with));
}

#[test]
fn it_takes_and_reads_tokens_and_reads_surveys_and_is_inhibited_by_amounts() {
    let mut b = NetBuilder::new();
    let orders = b.place::<String>("Orders");
    b.seed(orders, ["ale", "stout"].map(String::from));
    let licence = b.place::<String>("Licence");
    b.seed(licence, ["valid".to_owned()]);
    let keg = b.quantitative_place::<f64>("Keg");
    b.seed_amount(keg, 5.0);
    let tray = b.quantitative_place::<f64>("Tray");
    let serve = b
        .transition_no_function("Serve")
        .input_arc(TakeArc::new(orders).named("order"))
        .input_arc(ReadArc::new(licence).named("licence"))
        .amount_arc(keg.take(0.5).named("beer"))
        .amount_arc(keg.read(1.0).named("kept"))
        .amount_arc(keg.survey().at_least(2.0).named("rest"))
        .amount_arc(tray.inhibit_from(1.0).named("full"))
        .amount_arc(tray.put(0.5).named("glass"))
        .guard(Guard::function("no_stout", ("order",), |order: &String| {
            order != "stout"
        }))
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    assert!(landed(&net.fire(serve).unwrap().unwrap()));
    assert_eq!((net.count(orders.id()), net.count(licence.id())), (1, 1));
    assert_eq!((net.level(keg).amount, net.level(tray).amount), (4.5, 0.5));
    let events: Vec<Event> = net.drain_events().collect();
    let [
        Event::Launched {
            tokens: Some(tokens),
            ..
        },
        Event::Landed { amounts, .. },
    ] = &events[..]
    else {
        panic!("{events:?}")
    };
    let told: Vec<_> = tokens.iter().map(|token| (token.arc, token.does)).collect();
    assert_eq!(told, [(0, Does::Take), (1, Does::Read)]);
    let told: Vec<_> = amounts
        .iter()
        .map(|each| (&*each.arc, each.does, each.amount))
        .collect();
    let real = AnyAmount::Real;
    assert_eq!(
        told,
        [
            ("beer", AmountDoes::Take, real(0.5)),
            ("kept", AmountDoes::Read, real(1.0)),
            ("glass", AmountDoes::Put, real(0.5)),
        ]
    );
    let status = net.transition_status(serve).unwrap();
    assert!(!status.enabled, "the stout is refused by the guard");
}

#[test]
fn a_take_alone_and_a_put_alone_are_firings() {
    let mut b = NetBuilder::new();
    let places = garden(&mut b, 10, 7);
    let leak = b
        .transition_no_function("Leak")
        .amount_arc(places.well.take(3).named("lost"))
        .id();
    let rain = b
        .transition_no_function("Rain")
        .amount_arc(places.butt.put(4).named("rain"))
        .id();
    let mut net = b.build().unwrap();
    net.fire(leak).unwrap();
    net.fire(rain).unwrap();
    assert_eq!(places.present(&net), (7, 4));
    net.fire(None).unwrap();
    assert_eq!(places.present(&net), (4, 4), "a second Rain has no room");
}

#[test]
fn it_takes_several_tokens_and_all_of_them() {
    let mut b = NetBuilder::new();
    let bottles = b.place::<u32>("Bottles");
    b.seed(bottles, [1, 2, 3]);
    let corks = b.place::<u32>("Corks");
    b.seed(corks, [7, 8]);
    let shelf = b.quantitative_place::<i64>("Shelf");
    let rack = b
        .transition_no_function("Rack")
        .input_arc(TakeArc::new(bottles).list_of(2).named("two"))
        .input_arc(ResetArc::new(corks).named("every"))
        .input_arc(SurveyArc::new(bottles).named("left"))
        .amount_arc(shelf.put(2).named("racked"))
        .id();
    let mut net = b.build().unwrap();
    net.fire(rack).unwrap();
    let (left, _) = net.tokens(bottles.id()).next().expect("one is left");
    assert_eq!(net.token(bottles.id(), left), Some(&3_u32));
    assert_eq!((net.count(bottles.id()), net.count(corks.id())), (1, 0));
    assert_eq!(net.level(shelf).amount, 2);
}

/// The oldest bottle is the only one the second arc accepts, so the first takes
/// the next.
#[test]
fn two_arcs_of_it_at_one_place_choose_their_tokens_together() {
    let mut b = NetBuilder::new();
    let bottles = b.place::<u32>("Bottles");
    b.seed(bottles, [1, 2]);
    let shelf = b.quantitative_place::<i64>("Shelf");
    let oldest = Filter::function("the_first", |bottle: &u32| *bottle == 1);
    let pair = b
        .transition_no_function("Pair")
        .input_arc(TakeArc::new(bottles).named("any"))
        .input_arc(TakeArc::new(bottles).filter(oldest).named("one"))
        .amount_arc(shelf.put(2).named("racked"))
        .id();
    let mut net = b.build().unwrap();
    net.fire(pair).expect("each arc has a bottle");
    assert_eq!((net.count(bottles.id()), net.level(shelf).amount), (0, 2));
}

/// It changes no net it takes, and the engine still cancels what is reserved
/// there where an arc says so.
#[test]
fn it_takes_a_token_whose_net_has_a_firing_reserved_where_its_arc_cancels_it() {
    for cancels in [false, true] {
        let mut b = NetBuilder::new();
        let places = garden(&mut b, 10, 7);
        let pump = places.pump(&mut b, "Pump", |pump| {
            pump.waits_for_launch();
        });
        let inner = b.build().unwrap();
        let mut b = NetBuilder::new();
        let gardens = b.place_nested::<Net>("Gardens");
        b.exposed();
        let sold = b.quantitative_place::<i64>("Sold");
        let arc = TakeArc::new(gardens);
        let arc = if cancels { arc.cancels_reserved() } else { arc };
        let sell = b
            .transition_no_function("Sell")
            .input_arc(arc.named("garden"))
            .amount_arc(sold.put(1).named("sale"))
            .id();
        let mut net = b.build().unwrap();
        let garden = net.put(gardens, inner);
        net.nested_scope(gardens.id(), garden, |nets| {
            nets[0].1.fire(pump).unwrap();
        })
        .unwrap();
        assert_eq!(net.fire(sell).is_ok(), cancels);
        assert_eq!(net.count(gardens.id()), usize::from(!cancels));
    }
}

// ----- by a step and by a run -----------------------------------------------------

#[test]
fn in_a_step_it_lands_after_the_step_s_last_launch_and_in_launch_order() {
    let mut b = NetBuilder::new();
    let places = garden(&mut b, 10, 7);
    let first = places.moving(&mut b, "First", 1, |_| {});
    let second = b
        .transition("Second", (), (), || ())
        .amount_arc(places.well.take(1).named("water"))
        .inline()
        .id();
    let third = places.pump(&mut b, "Third", |third| {
        third.auto_concurrency(2);
    });
    let mut net = b.build().unwrap();
    net.record_events(true);
    let launched = net.step().unwrap();
    let names = [first, second, third, third];
    let fired: Vec<_> = launched.iter().map(|firing| firing.transition()).collect();
    assert_eq!(fired, names);
    assert!(launched.iter().all(landed));
    let told: Vec<_> = net
        .drain_events()
        .map(|event| match event {
            Event::Launched { transition, .. } => ("launched", transition),
            Event::Landed { transition, .. } => ("landed", transition),
            other => panic!("{other:?}"),
        })
        .collect();
    let all = |what| names.map(|name| (what, name));
    assert_eq!(told, [all("launched"), all("landed")].concat());
    assert_eq!(places.present(&net), (4, 5));
}

#[test]
fn a_run_moves_all_that_fits_and_ends_in_every_mode() {
    for mode in [
        Mode::Sequential,
        Mode::Concurrent,
        Mode::ConcurrentWith {
            threads: NonZeroUsize::MIN,
        },
    ] {
        let mut b = NetBuilder::new();
        let places = garden(&mut b, 100, 61);
        places.pump(&mut b, "Pump", |pump| {
            pump.auto_concurrency(2);
        });
        let mut net = b.build().unwrap();
        net.set_thread_starter(no_thread);
        let summary = drivers::run(&mut net, mode, Limits::default()).expect("no thread is asked");
        assert_eq!((summary.counts.landed, summary.quiesced), (30, true));
        assert_eq!(places.present(&net), (40, 60));
    }
}

#[test]
fn one_a_command_fires_lands_before_the_next_command() {
    let mut b = NetBuilder::new();
    let places = garden(&mut b, 2, 2);
    b.exposed();
    let pump = places.pump(&mut b, "Pump", |_| {});
    let mut net = b.build().unwrap();
    for command in [
        Command::fire(pump),
        Command::remove_amount(places.butt, 2),
        Command::add_amount(places.well, 2),
        Command::fire(pump),
    ] {
        net.apply(command).expect("the one before it is whole");
    }
    assert_eq!(places.present(&net), (0, 2));
}

#[test]
fn one_in_a_net_inside_fires_as_the_outer_net_runs() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let mut b = NetBuilder::new();
        let places = garden(&mut b, 6, 9);
        places.pump(&mut b, "Pump", |_| {});
        let inner = b.build().unwrap();
        let mut b = NetBuilder::new();
        let gardens = b.subnet_place("Garden", inner);
        let sky = b.quantitative_place::<i64>("Sky");
        b.seed_amount(sky, 3);
        b.transition_no_function("Rain")
            .amount_arc(sky.take(1).named("cloud"));
        let mut net = b.build().unwrap();
        drivers::run(&mut net, mode, Limits::default()).unwrap();
        let inner = net.subnet(gardens.id()).unwrap();
        assert_eq!((places.present(inner), net.level(sky).amount), ((0, 6), 0));
    }
}

#[test]
fn it_launches_while_every_thread_is_in_use() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let places = garden(&mut b, 10, 7);
    let pump = places.pump(&mut b, "Pump", |_| {});
    let slow = b
        .transition("Slow", (), (), move || held.pass())
        .amount_arc(places.well.take(1).named("water"))
        .id();
    let mut net = b.build().unwrap();
    let one = Launch {
        threads: NonZeroUsize::new(1),
        ..Launch::default()
    };
    let waited = net.fire_with(slow, one).unwrap().unwrap();
    assert!(waited.outcome().is_none());
    let firing = net.fire_with(pump, one).expect("it needs none").unwrap();
    assert!(landed(&firing));
    gate.open();
    net.wait(&[waited]).unwrap();
    assert_eq!(places.present(&net), (7, 2));
}

#[test]
fn a_timed_one_fires_once_it_is_due() {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let places = garden(&mut b, 10, 7);
    let pump = places.pump(&mut b, "Pump", |pump| {
        pump.timing(Timing::after(secs(300)));
    });
    let mut net = b.build().unwrap();
    assert!(net.fire(pump).is_err(), "it is not due");
    net.advance_by(secs(300)).unwrap();
    net.fire(pump).expect("it is due");
    assert_eq!(places.present(&net), (8, 2));
}

// ----- it waits for its launch ----------------------------------------------------

#[test]
fn it_may_wait_for_its_launch_and_a_launch_value_is_then_refused() {
    let (mut net, places, pump) = pumping(|pump| {
        pump.waits_for_launch();
    });
    let firing = net.fire(pump).unwrap().unwrap();
    assert!(firing.is_reserved());
    assert_eq!(places.present(&net), (8, 0));
    let refused = "hands a value, and transition \"Pump\" has no transition function to hand it \
                   to: launch it with no value";
    for value in [
        Value::Number(3.0),
        Value::Bool(false),
        Value::Text(String::new()),
    ] {
        let error = net
            .launch(pump, value)
            .expect_err("there is nothing to hand it to");
        assert_eq!(error.to_string(), format!("launching \"Pump\" {refused}"));
    }
    let error = net
        .launch(firing.id(), Value::Number(3.0))
        .expect_err("nor by its id");
    assert_eq!(error.to_string(), format!("launching firing 1 {refused}"));
    // Before anything else the launch is refused for.
    net.switch_off(pump).unwrap();
    let error = net.launch(pump, Value::Bool(true)).expect_err("refused");
    assert_eq!(error.to_string(), format!("launching \"Pump\" {refused}"));
    net.switch_on(pump).unwrap();
    assert!(firing.is_reserved(), "the reservation stands");
    net.launch(pump, Value::None).unwrap();
    assert!(landed(&firing));
    assert_eq!(places.present(&net), (8, 2));
    let told: Vec<_> = net
        .drain_events()
        .filter(|event| !matches!(event, Event::Switched { .. }))
        .collect();
    assert!(
        matches!(
            told[..],
            [
                Event::Reserved { .. },
                Event::Launched { .. },
                Event::Landed { .. }
            ]
        ),
        "{told:?}"
    );
}

#[test]
fn a_value_goes_to_a_transition_that_has_a_function_beside_one_with_none() {
    let mut b = NetBuilder::new();
    let places = garden(&mut b, 10, 7);
    places.pump(&mut b, "Pump", |pump| {
        pump.waits_for_launch();
    });
    let drain = b
        .transition("Drain", (), (), || ())
        .amount_arc(places.well.take(1).named("water"))
        .waits_for_launch()
        .inline()
        .id();
    let mut net = b.build().unwrap();
    net.fire(drain).unwrap();
    let firing = net.launch(drain, Value::Number(3.0)).expect("it is handed");
    assert!(landed(&firing));
}

#[test]
fn a_launch_command_that_hands_it_a_value_is_refused() {
    let (mut net, _, pump) = pumping(|pump| {
        pump.waits_for_launch();
    });
    let firing = net.fire(pump).unwrap().unwrap();
    for command in [
        Command::launch(pump, Value::Number(3.0)),
        Command::launch(firing.id(), Value::Number(3.0)),
    ] {
        let refused = net.apply(command).expect_err("refused");
        assert!(
            matches!(&refused, CommandError::Net(error)
                if error.to_string().contains("has no transition function to hand it to")),
            "{refused:?}"
        );
    }
    assert!(firing.is_reserved());
}

#[test]
fn a_reserved_one_is_cancelled_and_gives_the_amounts_back() {
    let mut b = NetBuilder::new();
    let places = garden(&mut b, 10, 7);
    let pump = places.pump(&mut b, "Pump", |pump| {
        pump.waits_for_launch();
    });
    b.switched_off_when_failed(true);
    let mut net = b.build().unwrap();
    net.record_events(true);
    let firing = net.fire(pump).unwrap().unwrap();
    net.cancel(firing.id()).unwrap();
    let last = net.drain_events().next_back();
    assert!(
        matches!(
            last,
            Some(Event::Failed {
                kind: FailureKind::Cancelled,
                ..
            })
        ),
        "{last:?}"
    );
    assert_eq!(places.present(&net), (10, 0));
    assert!(net.is_switched_on(pump));
}

// ----- it cannot fail -------------------------------------------------------------

/// There is nothing to try again and nothing to time.
#[test]
fn the_net_s_tries_and_real_time_limit_say_nothing_of_it() {
    let hand = ManualTime::new(nine());
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()).source(hand.clone()));
    let places = garden(&mut b, 10, 7);
    let pump = places.pump(&mut b, "Pump", |_| {});
    let drop = b
        .transition("Drop", (), (), || ())
        .amount_arc(places.well.take(1).named("water"))
        .inline()
        .id();
    b.tries(3)
        .wait_between_tries(Timing::after(secs(1)))
        .switched_off_when_failed(true)
        .real_time_limit(secs(5));
    let mut net = b.build().unwrap();
    // Real time moves on past the limit between each launch and its landing.
    net.observe(move |event, _, _| {
        if matches!(event, Event::Launched { .. }) {
            hand.move_on(secs(60));
        }
    });
    let firing = net.fire(pump).unwrap().unwrap();
    assert!(landed(&firing));
    assert_eq!(places.present(&net), (8, 2));
    let inline = net.fire(drop).unwrap().unwrap();
    assert!(
        inline.is_between_tries(),
        "where an inline firing runs out of time"
    );
}

#[test]
fn a_token_that_cannot_be_cloned_is_taken_all_the_same() {
    let mut b = NetBuilder::new();
    let letters = b.place_no_clone::<Sealed>("Letters");
    b.seed(letters, [Sealed]);
    let stamps = b.quantitative_place::<i64>("Stamps");
    b.seed_amount(stamps, 3);
    let post = b
        .transition_no_function("Post")
        .input_arc(TakeArc::new(letters).named("letter"))
        .amount_arc(stamps.take(1).named("stamp"))
        .id();
    let mut net = b.build().unwrap();
    net.fire(post)
        .expect("a token that cannot be cloned is taken");
    assert_eq!((net.count(letters.id()), net.level(stamps).amount), (0, 2));
}

#[derive(Debug)]
struct Sealed;
