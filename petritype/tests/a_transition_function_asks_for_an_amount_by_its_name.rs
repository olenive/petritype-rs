//! A transition function asks for an amount its binding function gave by the
//! amount's name, and is handed the number (`rules/quantitative-places.md` 27),
//! as it may ask for an arc that moves it, by the arc's name.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use petritype::control::Value;
use petritype::{
    Amount, AmountArc, AmountByName, BindingFunction, Clock, Inputs, Lent, NetBuilder, Outcome,
    Param, TakeArc, Timing,
};

use crate::support;

/// The binding function that gives this `extent` whatever `Vat` holds.
macro_rules! gives {
    ($number:ty, $extent:expr) => {{
        let give = |_: &AmountArc<$number>| Some(($extent as $number,));
        BindingFunction::function("gives", ("vat",), ("extent",), give)
    }};
}

/// A whole amount is an `i64` and a real one an `f64`, the number each arc
/// that names it moves, beside a token, a parameter and the arc itself.
#[test]
fn a_whole_amount_is_handed_as_an_i64_and_a_real_one_as_an_f64() {
    macro_rules! hands {
        ($number:ty, $holds:expr, $extent:expr, $left:expr) => {{
            let mut b = NetBuilder::new();
            let orders = b.place::<u32>("Orders");
            b.seed(orders, [3]);
            let vat = b.quantitative_place::<$number>("Vat");
            b.seed_amount(vat, $holds);
            let tank = b.quantitative_place::<$number>("Tank");
            b.param("unit", "l".to_owned());
            let notes = b.place::<(u32, $number, String, Option<$number>)>("Notes");
            let pour = b
                .transition(
                    "Pour",
                    (
                        TakeArc::new(orders).named("order"),
                        AmountByName::<$number>::named("extent"),
                        Param::<String>::named("unit"),
                        Amount::<$number>::named("vat"),
                    ),
                    (notes.named("note"),),
                    |order: Lent<u32>, extent: $number, unit: String, vat: AmountArc<$number>| {
                        ((*order, extent, unit, vat.arc_amount),)
                    },
                )
                .amount_arc(vat.take_named("extent").named("vat"))
                .amount_arc(tank.put_named("extent").named("tank"))
                .binding_function(gives!($number, $extent))
                .inline()
                .id();
            let mut net = b.build().unwrap();
            net.fire(pour).unwrap();
            let (_, note) = net.tokens(notes.id()).next().unwrap();
            let expected: (u32, $number, String, Option<$number>) =
                (3, $extent, "l".to_owned(), Some($extent));
            assert_eq!(note.downcast_ref(), Some(&expected));
            assert_eq!(
                (net.level(vat).amount, net.level(tank).amount),
                ($left, $extent)
            );
        }};
    }
    hands!(i64, 7, 2, 5);
    hands!(f64, 1.5, 0.25, 1.25);
}

/// An amount that output arcs alone name is one of the transition too, and a
/// struct of inputs has it in a field of the number's type.
#[test]
fn an_amount_named_by_an_output_arc_alone_fills_a_field() {
    #[derive(Inputs)]
    struct Fill {
        litres: f64,
    }
    let mut b = NetBuilder::new();
    b.exposed();
    let tank = b.quantitative_place::<f64>("Tank");
    b.capacity(tank, 3.0);
    let notes = b.place::<f64>("Notes");
    let room = |tank: &AmountArc<f64>| tank.level.room.map(|room| (room / 2.0,));
    let fill = b
        .transition(
            "Fill",
            (FillArcs {
                litres: AmountByName::named("extent"),
            },),
            (notes.named("note"),),
            |Fill { litres }: Fill| (litres,),
        )
        .amount_arc(tank.put_named("extent").named("tank"))
        .binding_function(BindingFunction::function(
            "half",
            ("tank",),
            ("extent",),
            room,
        ))
        .waits_for_launch()
        .id();
    let mut net = b.build().unwrap();
    net.fire(fill).unwrap();
    // What the reservation began with, whatever has come since.
    net.add_amount(tank, 1.0).unwrap();
    let firing = net.launch(fill, Value::None).unwrap();
    net.wait(&[firing]).unwrap();
    let (_, note) = net.tokens(notes.id()).next().unwrap();
    assert_eq!(note.downcast_ref(), Some(&1.5));
    assert_eq!(net.level(tank).amount, 2.5);
}

/// Each try is handed the number the firing began with.
#[test]
fn every_try_is_handed_the_same_number() {
    let handed: Arc<Mutex<Vec<i64>>> = Arc::default();
    let noted = Arc::clone(&handed);
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::simulated(std::time::SystemTime::UNIX_EPOCH));
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 7);
    let half = |vat: &AmountArc<i64>| Some((vat.level.available / 2,));
    let asks = (AmountByName::<i64>::named("extent"),);
    let pour = b
        .transition("Pour", asks, (), move |extent: i64| {
            let mut noted = noted.lock().unwrap();
            noted.push(extent);
            match noted.len() {
                1 => Err(std::io::Error::other("the pump is blocked")),
                _ => Ok(()),
            }
        })
        .amount_arc(vat.take_named("extent").named("vat"))
        .binding_function(BindingFunction::function(
            "half",
            ("vat",),
            ("extent",),
            half,
        ))
        .tries(2)
        .wait_between_tries(Timing::after(Duration::from_secs(1)))
        .inline()
        .id();
    let mut net = b.build().unwrap();
    net.fire(pour).unwrap();
    net.add_amount(vat, 50).unwrap();
    net.advance().unwrap();
    net.catch_up().unwrap();
    assert_eq!(*handed.lock().unwrap(), [3, 3]);
    assert_eq!(net.level(vat).amount, 54);
}

#[test]
fn an_async_function_is_handed_it_too() {
    let handed: Arc<Mutex<Vec<f64>>> = Arc::default();
    let noted = Arc::clone(&handed);
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    b.seed_amount(vat, 1.5);
    let asks = (AmountByName::<f64>::named("extent"),);
    let pour = b
        .transition_async("Pour", asks, (), move |extent: f64| {
            noted.lock().unwrap().push(extent);
            async {}
        })
        .amount_arc(vat.take_named("extent").named("vat"))
        .binding_function(gives!(f64, 0.5))
        .id();
    let mut net = b.build().unwrap();
    let hand = support::executors::ByHand::new();
    net.set_spawner(hand.spawner()).unwrap();
    let firing = net.fire(pour).unwrap().expect("it launched");
    hand.run_until_stalled();
    net.catch_up().unwrap();
    assert!(matches!(firing.outcome(), Some(Outcome::Landed { .. })));
    assert_eq!(*handed.lock().unwrap(), [0.5]);
}

/// Refused as the net is built: a name that is no amount of the transition,
/// an arc's name included, and a number of the other type. Each is told where
/// its part stands among the net's other faults.
#[test]
fn a_name_that_is_no_amount_and_a_number_of_the_other_type_are_refused_in_their_order() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    let tank = b.quantitative_place::<f64>("Tank");
    b.capacity(tank, -1.0);
    let asks = (
        AmountByName::<i64>::named("extent"),
        AmountByName::<f64>::named("extant"),
        AmountByName::<f64>::named("vat"),
    );
    b.transition("Pour", asks, (), |_: i64, _: f64, _: f64| ())
        .amount_arc(vat.take_named("extent").at_least(-2.0).named("vat"))
        .binding_function(gives!(f64, 0.5))
        .tries(0);
    let refused = b.build().expect_err("it is refused").to_string();
    let asks = "the transition function of transition \"Pour\" asks for the amount";
    let no_amount = "by its name, and no arc of the transition names an amount so";
    let faults = [
        "quantitative place \"Tank\": the minimum 0.0 is above the capacity -1.0".to_owned(),
        "the initial number 0.0 is above the capacity -1.0".to_owned(),
        format!("{asks} \"extant\" {no_amount}"),
        format!("{asks} \"vat\" {no_amount}"),
        "transition \"Pour\" has 0 tries: a firing has 1 try or more".to_owned(),
        "input arc \"vat\" of transition \"Pour\" on place \"Vat\": the at_least is -2.0: an arc \
         takes 0 or more"
            .to_owned(),
        "transition \"Pour\" names the amount \"extent\", along input arc \"vat\": the transition \
         function asks for it as AmountByName::<i64>, and it is a real number: ask with \
         AmountByName::<f64>"
            .to_owned(),
    ];
    let told: Vec<&str> = refused.split("; also, ").collect();
    assert_eq!(told, faults);
}

/// An amount that moves between a whole place and a real one is of neither
/// type: it is refused for that alone.
#[test]
fn an_amount_of_both_types_is_refused_once() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    let tank = b.quantitative_place::<i64>("Tank");
    let asks = (AmountByName::<i64>::named("extent"),);
    b.transition("Pour", asks, (), |_: i64| ())
        .amount_arc(vat.take_named("extent").named("vat"))
        .amount_arc(tank.put_named("extent").named("tank"))
        .binding_function(gives!(f64, 0.5));
    let refused = b.build().expect_err("it is refused").to_string();
    assert_eq!(
        refused,
        "transition \"Pour\" moves the amount \"extent\" along input arc \"vat\", at a place of \
         real numbers, and output arc \"tank\", at a place of whole numbers: one amount is of one \
         kind"
    );
}

#[test]
fn it_is_written_as_it_is_asked_for() {
    let asks = AmountByName::<f64>::named("extent");
    assert_eq!(
        format!("{:?}", asks.clone()),
        "AmountByName<f64>(\"extent\")"
    );
}
