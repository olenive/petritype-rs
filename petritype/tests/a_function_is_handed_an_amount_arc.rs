//! A guard, a priority function and the transition function that name an arc
//! on a quantitative place are each handed one `AmountArc`: the arc's amount,
//! and the level of its place as the transition's own arcs there leave it.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::control::Value;
use petritype::{
    Amount, AmountArc, Clock, Guard, Inputs, Lent, Level, Net, NetBuilder, Priority, QuantityRef,
    TakeArc, Timing, TransitionBuilder, TransitionId,
};

use crate::support;

fn nine() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

/// Who was asked and what each was handed, in order.
type Asked<Q> = Arc<Mutex<Vec<(&'static str, AmountArc<Q>)>>>;

struct Pouring<Q> {
    net: Net,
    vat: QuantityRef<Q>,
    pour: TransitionId,
    asked: Asked<Q>,
}

/// `Pour` takes 2 from `Vat`, which holds 7 of 10 and keeps 1, and puts 3
/// back; its guard, its priority function and its transition function note
/// what they are handed.
macro_rules! pouring {
    ($number:ty, $declare:expr) => {{
        let asked: Asked<$number> = Arc::default();
        let noted = |who: &'static str| {
            let asked = Arc::clone(&asked);
            move |syrup: &AmountArc<$number>| asked.lock().unwrap().push((who, *syrup))
        };
        let (guard, priority, function) = (noted("guard"), noted("priority"), noted("function"));
        let mut b = NetBuilder::new();
        b.exposed();
        let vat = b.quantitative_place::<$number>("Vat");
        b.seed_amount(vat, 7 as $number);
        b.minimum(vat, 1 as $number);
        b.capacity(vat, 10 as $number);
        let mut pour = b.transition(
            "Pour",
            (Amount::<$number>::named("syrup"),),
            (),
            move |syrup: AmountArc<$number>| function(&syrup),
        );
        pour.amount_arc(vat.take(2 as $number).named("syrup"))
            .amount_arc(vat.put(3 as $number).named("back"))
            .guard(Guard::function(
                "guard",
                ("syrup",),
                move |syrup: &AmountArc<$number>| {
                    guard(syrup);
                    true
                },
            ))
            .priority(Priority::function(
                "priority",
                ("syrup",),
                move |syrup: &AmountArc<$number>| {
                    priority(syrup);
                    syrup.level.amount as f64
                },
            ))
            .inline();
        let declare: fn(&mut TransitionBuilder<'_>) = $declare;
        declare(&mut pour);
        let pour = pour.id();
        Pouring {
            net: b.build().unwrap(),
            vat,
            pour,
            asked,
        }
    }};
}

/// `asked` as it is where each question is asked once: a net that checks every
/// answer it keeps asks some again, which are left out here, each after its
/// first.
fn once<T: PartialEq>(net: &Net, asked: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut found: Vec<T> = Vec::new();
    for each in asked {
        if !net.checks_kept_answers() || !found.contains(&each) {
            found.push(each);
        }
    }
    found
}

/// What was asked since it was last read.
fn read<Q>(asked: &Asked<Q>) -> Vec<(&'static str, AmountArc<Q>)> {
    std::mem::take(&mut asked.lock().unwrap())
}

macro_rules! each_is_handed_the_same {
    ($number:ty) => {{
        let Pouring {
            mut net,
            vat,
            pour,
            asked,
        } = pouring!($number, |_| {});
        net.fire(pour).unwrap();
        let level = Level::of(5 as $number)
            .coming(1 as $number)
            .minimum(1 as $number)
            .capacity(10 as $number)
            .build()
            .unwrap();
        assert_eq!(
            (level.available, level.room),
            (4 as $number, Some(4 as $number))
        );
        let shape = AmountArc {
            arc_amount: Some(2 as $number),
            level,
            at_least: 0 as $number,
            at_most: None,
        };
        assert_eq!(
            once(&net, read(&asked)),
            [("guard", shape), ("priority", shape), ("function", shape)],
            "each asked once"
        );
        assert_eq!(net.level(vat).amount, 8 as $number);
    }};
}

#[test]
fn each_is_handed_the_same_with_its_own_arcs_counted() {
    each_is_handed_the_same!(i64);
    each_is_handed_the_same!(f64);
}

#[test]
fn each_further_firing_of_the_enabling_degree_is_judged_with_the_earlier_ones_out() {
    let pouring = pouring!(i64, |pour| {
        pour.auto_concurrency(9);
    });
    let status = pouring.net.transition_status(pouring.pour).unwrap();
    assert_eq!(status.enabling_degree, 3);
    let levels: Vec<_> = read(&pouring.asked)
        .into_iter()
        .filter(|(who, _)| *who == "guard")
        .map(|(_, handed)| (handed.level.amount, handed.level.out, handed.level.coming))
        .collect();
    let levels = once(&pouring.net, levels);
    assert_eq!(levels, [(5, 0, 1), (3, 2, 2), (1, 4, 3)]);
}

#[test]
fn a_guard_is_asked_again_once_a_figure_of_its_level_has_changed_and_not_before() {
    let mut pouring = pouring!(i64, |_| {});
    // An answer worked out afresh to check the one kept asks each time.
    let checked = pouring.net.checks_kept_answers();
    let enabled =
        |pouring: &Pouring<i64>| pouring.net.transition_status(pouring.pour).unwrap().enabled;
    assert!(enabled(&pouring) && enabled(&pouring));
    let amounts = |pouring: &Pouring<i64>| -> Vec<i64> {
        let asked = read(&pouring.asked).into_iter();
        asked.map(|(_, handed)| handed.level.amount).collect()
    };
    let first = amounts(&pouring);
    assert!(
        checked || first == [5, 5],
        "the guard and the priority, once each"
    );
    pouring.net.add_amount(pouring.vat, 1).unwrap();
    assert!(enabled(&pouring));
    let then = amounts(&pouring);
    assert!(if checked {
        then.iter().all(|amount| *amount == 6)
    } else {
        then == [6, 6]
    });
}

#[test]
fn a_guard_by_the_level_lets_an_amount_move_only_while_the_place_is_half_full() {
    fn half_full(water: &AmountArc<f64>) -> bool {
        let capacity = water.level.capacity.expect("the tank has one");
        water.level.amount >= capacity / 2.0
    }
    let mut b = NetBuilder::new();
    let tank = b.quantitative_place::<f64>("Tank");
    b.seed_amount(tank, 4.0);
    b.capacity(tank, 4.0);
    let drain = b
        .transition("Drain", (), (), || ())
        .amount_arc(tank.take(0.75).named("water"))
        .guard(Guard::function("half_full", ("water",), half_full))
        .auto_concurrency(9)
        .inline()
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(net.transition_status(drain).unwrap().enabling_degree, 2);
    let fired: usize = (0..9).map(|_| net.step().unwrap().len()).sum();
    assert_eq!(fired, 2);
    assert_eq!(net.level(tank).amount, 2.5);
}

/// A token refused at one level is offered again at the next, within one
/// enabling degree.
#[test]
fn a_guard_of_a_token_and_a_level_forgets_a_refusal_as_the_level_changes() {
    let mut b = NetBuilder::new();
    let orders = b.place::<i64>("Orders");
    b.seed(orders, [1, 2, 3]);
    let tank = b.quantitative_place::<i64>("Tank");
    b.seed_amount(tank, 4);
    let fill = b
        .transition(
            "Fill",
            (TakeArc::new(orders).named("order"),),
            (),
            |_: Lent<i64>| (),
        )
        .amount_arc(tank.take(1).named("water"))
        .guard(Guard::function(
            "deep_enough",
            ("order", "water"),
            |order: &i64, water: &AmountArc<i64>| *order >= water.level.amount,
        ))
        .auto_concurrency(9)
        .inline()
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(
        net.transition_status(fill).unwrap().enabling_degree,
        3,
        "3 at 3 left, 2 at 2 left, 1 at 1 left"
    );
    net.fire(fill).unwrap();
    let left: Vec<i64> = net
        .tokens(orders.id())
        .map(|(_, order)| *order.downcast_ref().unwrap())
        .collect();
    assert_eq!(left, [1, 2]);
}

#[test]
fn every_try_is_handed_the_level_of_the_first_moment() {
    let handed: Arc<Mutex<Vec<AmountArc<i64>>>> = Arc::default();
    let noted = Arc::clone(&handed);
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::simulated(nine()));
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 7);
    let pour = b
        .transition(
            "Pour",
            (Amount::<i64>::named("syrup"),),
            (),
            move |syrup: AmountArc<i64>| {
                let mut noted = noted.lock().unwrap();
                noted.push(syrup);
                if noted.len() < 2 {
                    return Err(std::io::Error::other("the pump is blocked"));
                }
                Ok(())
            },
        )
        .amount_arc(vat.take(2).named("syrup"))
        .tries(2)
        .wait_between_tries(Timing::after(Duration::from_secs(1)))
        .inline()
        .id();
    let mut net = b.build().unwrap();
    net.fire(pour).unwrap();
    net.add_amount(vat, 50).unwrap();
    net.advance().unwrap();
    net.catch_up().unwrap();
    let level = Level::of(5).build().unwrap();
    let shape = AmountArc {
        arc_amount: Some(2),
        level,
        at_least: 0,
        at_most: None,
    };
    assert_eq!(*handed.lock().unwrap(), [shape, shape]);
}

#[test]
fn a_reservation_s_function_is_handed_the_level_of_the_reservation() {
    let mut pouring = pouring!(i64, |pour| {
        pour.waits_for_launch();
    });
    pouring.net.fire(pouring.pour).unwrap();
    pouring.net.add_amount(pouring.vat, 1).unwrap();
    pouring.net.launch(pouring.pour, Value::None).unwrap();
    let asked = read(&pouring.asked);
    let (_, handed) = asked.iter().find(|(who, _)| *who == "function").unwrap();
    assert_eq!(handed.level.amount, 5);
}

/// A function is asked once for the same question, and another level is
/// another question.
#[test]
fn two_transitions_that_share_a_function_are_each_answered_for_their_own_amount() {
    let asked: Arc<Mutex<Vec<AmountArc<i64>>>> = Arc::default();
    let noted = Arc::clone(&asked);
    let fullest = Priority::function("fullest", ("water",), move |water: &AmountArc<i64>| {
        noted.lock().unwrap().push(*water);
        water.level.amount as f64
    });
    let deep = Guard::function("deep", ("water",), |water: &AmountArc<i64>| {
        water.level.amount >= 5
    });
    let mut b = NetBuilder::new();
    let places = [("A", 3), ("B", 9), ("C", 9)].map(|(name, number)| {
        let place = b.quantitative_place::<i64>(name);
        b.seed_amount(place, number);
        place
    });
    let drains = [0, 1, 2].map(|at| {
        b.transition(format!("Drain {at}"), (), (), || ())
            .amount_arc(places[at].take(1).named("water"))
            .priority(fullest.clone())
            .id()
    });
    let taps = [0, 1].map(|at| {
        b.transition(format!("Tap {at}"), (), (), || ())
            .amount_arc(places[at].take(1).named("water"))
            .guard(deep.clone())
            .id()
    });
    let net = b.build().unwrap();
    // Within one piece of work, as a listing of every status is.
    let statuses = net.transition_statuses();
    let status = |id: TransitionId| {
        let at = net.transitions().position(|(each, _)| each == id).unwrap();
        &statuses[at]
    };
    assert_eq!(
        drains.map(|drain| status(drain).priority),
        [Some(2.0), Some(8.0), Some(8.0)]
    );
    assert_eq!(taps.map(|tap| status(tap).enabled), [false, true]);
    if !net.checks_kept_answers() {
        assert_eq!(
            asked.lock().unwrap().len(),
            2,
            "B and C are the same question"
        );
    }
}

/// Two arcs of other amounts are other questions, though their places stand
/// alike.
#[test]
fn a_function_is_asked_again_for_another_amount_at_the_same_level() {
    let largest = Priority::function("largest", ("water",), |water: &AmountArc<i64>| {
        water.arc_amount.unwrap() as f64
    });
    let mut b = NetBuilder::new();
    let drains = [(1, 9), (2, 10)].map(|(takes, holds)| {
        let place = b.quantitative_place::<i64>(format!("Tank {takes}"));
        b.seed_amount(place, holds);
        b.transition(format!("Drain {takes}"), (), (), || ())
            .amount_arc(place.take(takes).named("water"))
            .priority(largest.clone())
            .id()
    });
    let net = b.build().unwrap();
    let statuses = net.transition_statuses();
    let priorities: Vec<_> = statuses.iter().map(|status| status.priority).collect();
    assert_eq!((priorities, drains.len()), (vec![Some(1.0), Some(2.0)], 2));
}

/// A transition function wired by a struct of its inputs asks for one by a
/// field, beside its tokens.
#[test]
fn a_struct_of_inputs_has_an_amount_in_a_field() {
    #[derive(Inputs)]
    struct Pour<'a> {
        order: Lent<'a, u32>,
        syrup: AmountArc<f64>,
    }
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    b.seed(orders, [3]);
    let notes = b.place::<String>("Notes");
    let vat = b.quantitative_place::<f64>("Vat");
    b.seed_amount(vat, 1.5);
    let pour = b
        .transition(
            "Pour",
            (PourArcs {
                order: TakeArc::new(orders),
                syrup: Amount::named("water"),
            },),
            (notes.named("note"),),
            |Pour { order, syrup }: Pour| {
                (format!(
                    "{}: {} of {}",
                    *order,
                    syrup.arc_amount.unwrap(),
                    syrup.level.amount
                ),)
            },
        )
        .amount_arc(vat.take(0.5).named("water"))
        .inline()
        .id();
    let mut net = b.build().unwrap();
    net.fire(pour).unwrap();
    let (_, note) = net.tokens(notes.id()).next().unwrap();
    assert_eq!(note.downcast_ref::<String>().unwrap(), "3: 0.5 of 1");
}

#[test]
fn an_async_function_is_handed_one_too() {
    let handed: Arc<Mutex<Vec<AmountArc<f64>>>> = Arc::default();
    let noted = Arc::clone(&handed);
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    b.seed_amount(vat, 1.5);
    let pour = b
        .transition_async(
            "Pour",
            (Amount::<f64>::named("syrup"),),
            (),
            move |syrup: AmountArc<f64>| {
                noted.lock().unwrap().push(syrup);
                async {}
            },
        )
        .amount_arc(vat.take(0.5).named("syrup"))
        .id();
    let mut net = b.build().unwrap();
    let hand = support::executors::ByHand::new();
    net.set_spawner(hand.spawner()).unwrap();
    net.fire(pour).unwrap();
    hand.run_until_stalled();
    net.catch_up().unwrap();
    let level = Level::of(1.0).build().unwrap();
    let shape = AmountArc {
        arc_amount: Some(0.5),
        level,
        at_least: 0.0,
        at_most: None,
    };
    assert_eq!(*handed.lock().unwrap(), [shape]);
    assert_eq!(net.level(vat), level);
}

/// One made by hand, to test a function without a net, is its public fields.
#[test]
fn one_is_made_by_hand() {
    let level = Level::of(1.5).capacity(2.0).build().unwrap();
    let made = AmountArc {
        arc_amount: Some(0.5),
        level,
        at_least: 0.0,
        at_most: None,
    };
    assert_eq!((made.arc_amount, made.level.room), (Some(0.5), Some(0.5)));
    let asks = Amount::<f64>::named("syrup");
    assert_eq!(format!("{:?}", asks.clone()), "Amount<f64>(\"syrup\")");
}
