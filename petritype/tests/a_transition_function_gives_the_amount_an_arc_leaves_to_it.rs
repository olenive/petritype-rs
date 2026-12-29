//! An output arc into a quantitative place may leave its amount to the
//! transition function (`QuantityRef::put_by_function`): room for the most is
//! kept from the firing's first moment, the function gives the amount in the
//! arc's position or field, and what it does not use is free as the firing
//! lands.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::control::Value;
use petritype::drivers::{self, Limits, Mode};
use petritype::{
    Amount, AmountArc, AmountDoes, AmountsRefused, AnyAmount, AnyLevel, Clock, Event, FailureKind,
    Firing, FiringAmount, Lent, Level, LevelBuilder, Net, NetBuilder, NotEnabledReason, Outcome,
    OutputArc, OutputRefused, Outputs, PlaceId, QuantityRef, TakeArc, Timing, TransitionId,
};

use crate::support;
use support::gate::Gate;

/// `Dissolve` takes 1 of the 5 in `Gas` and dissolves in `Water` what `$gives`
/// answers, an `Option` of a number, along an arc of these limits.
macro_rules! dissolving {
    (
        $number:ty, $gives:expr, .$($call:ident($($bound:expr)?)).+
        $(, $limit:ident: $value:expr)* $(; $($option:ident($($with:expr)?)).+)?
    ) => {{
        let mut b = NetBuilder::new();
        b.exposed();
        let gas = b.quantitative_place::<$number>("Gas");
        b.seed_amount(gas, 5 as $number);
        let water = b.quantitative_place::<$number>("Water");
        $(b.$limit(water, $value);)*
        let gives = $gives;
        let dissolve = b
            .transition(
                "Dissolve",
                (),
                (water.put_by_function().$($call($($bound)?)).+.named("dissolved"),),
                move || -> (Option<$number>,) { (gives,) },
            )
            .amount_arc(gas.take(1 as $number).named("gas"))
            .inline()
            $($(.$option($($with)?))+)?
            .id();
        let mut net = b.build().expect("it is declared well");
        net.record_events(true);
        Dissolving { net, gas, water, dissolve }
    }};
}

struct Dissolving<Q> {
    net: Net,
    gas: QuantityRef<Q>,
    water: QuantityRef<Q>,
    dissolve: TransitionId,
}

/// What is present at a place, out and coming.
macro_rules! figures {
    ($net:expr, $place:expr) => {{
        let level = $net.level($place);
        (level.amount, level.out, level.coming)
    }};
}

fn fire(net: &mut Net, transition: TransitionId) -> Firing {
    let fired = net.fire(transition).expect("it can launch");
    fired.expect("a named fire launches or is refused")
}

fn launch(net: &mut Net, transition: TransitionId) -> Firing {
    net.launch(transition, Value::None)
        .expect("one is reserved")
}

fn landed(firing: &Firing) -> bool {
    matches!(firing.outcome(), Some(Outcome::Landed { .. }))
}

/// What a firing failed with, which is no failure of its function.
fn wrong(firing: &Firing) -> String {
    let outcome = firing.outcome().expect("it ended");
    let failed = outcome.failure().expect("it failed");
    assert_eq!(failed.kind, FailureKind::Unplaced);
    assert!(failed.error.is::<AmountsRefused>(), "{}", failed.error);
    failed.error.to_string()
}

fn put(net: &mut Net) -> Option<AnyAmount> {
    let last = net.drain_events().next_back();
    let Some(Event::Landed { amounts, .. }) = last else {
        panic!("{last:?}")
    };
    let put = amounts.iter().find(|each| each.does == AmountDoes::Put);
    put.map(|each| each.amount)
}

// ----- what it gives --------------------------------------------------------------

#[test]
fn all_part_or_none_of_the_most_lands_and_the_rest_is_free() {
    for (gives, lands) in [
        (Some(2.0), 2.0),
        (Some(0.5), 0.5),
        (Some(0.0), 0.0),
        (None, 0.0),
        (Some(-0.0), 0.0),
    ] {
        let mut of = dissolving!(f64, gives, .at_most(2.0), capacity: 3.0; waits_for_launch());
        fire(&mut of.net, of.dissolve);
        assert_eq!(figures!(of.net, of.water), (0.0, 0.0, 2.0));
        assert_eq!(of.net.level(of.water).room, Some(1.0));
        assert!(landed(&launch(&mut of.net, of.dissolve)));
        assert_eq!(figures!(of.net, of.water), (lands, 0.0, 0.0));
        assert_eq!(of.net.level(of.water).room, Some(3.0 - lands));
        assert_eq!(figures!(of.net, of.gas), (4.0, 0.0, 0.0));
        let Some(AnyAmount::Real(told)) = put(&mut of.net) else {
            panic!("the put is told, also one of nothing")
        };
        for number in [told, of.net.level(of.water).amount] {
            assert_eq!(number.to_bits(), f64::to_bits(lands), "never minus zero");
        }
    }
    for (gives, lands) in [(Some(2), 2), (Some(1), 1), (Some(0), 0), (None, 0)] {
        let mut of = dissolving!(i64, gives, .at_most(2), capacity: 3; waits_for_launch());
        fire(&mut of.net, of.dissolve);
        assert_eq!(figures!(of.net, of.water), (0, 0, 2));
        assert!(landed(&launch(&mut of.net, of.dissolve)));
        assert_eq!(figures!(of.net, of.water), (lands, 0, 0));
        assert_eq!(put(&mut of.net), Some(AnyAmount::Whole(lands)));
    }
}

#[test]
fn the_room_kept_while_it_runs_holds_another_put_back() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let water = b.quantitative_place::<f64>("Water");
    b.capacity(water, 3.0);
    let dissolve = b
        .transition(
            "Dissolve",
            (),
            (water.put_by_function().at_most(2.0).named("dissolved"),),
            move || {
                held.pass();
                (0.5,)
            },
        )
        .id();
    let top_up = b
        .transition_no_function("Top up")
        .amount_arc(water.put(1.5).named("water"))
        .id();
    let mut net = b.build().unwrap();
    let firing = fire(&mut net, dissolve);
    let status = net.transition_status(top_up).unwrap();
    assert!(
        matches!(
            status.held_back,
            Some(NotEnabledReason::NoRoomForAmount {
                asked: AnyAmount::Real(1.5),
                had: AnyAmount::Real(1.0),
                ..
            })
        ),
        "{status:?}"
    );
    gate.open();
    net.wait(&[firing]).unwrap();
    assert_eq!(figures!(net, water), (0.5, 0.0, 0.0));
    assert!(net.transition_status(top_up).unwrap().enabled);
}

#[test]
fn it_is_enabled_only_while_there_is_room_for_the_most() {
    let mut of = dissolving!(f64, Some(0.0), .at_most(2.0), seed_amount: 1.5, capacity: 3.0);
    let status = of.net.transition_status(of.dissolve).unwrap();
    assert!(
        matches!(
            &status.held_back,
            Some(NotEnabledReason::NoRoomForAmount { arc, name, asked, had, .. })
                if arc == "dissolved" && name == "Water"
                    && (*asked, *had) == (AnyAmount::Real(2.0), AnyAmount::Real(1.5))
        ),
        "{status:?}"
    );
    // A change of the room is seen by what was kept.
    of.net.remove_amount(of.water, 0.5).unwrap();
    assert!(of.net.transition_status(of.dissolve).unwrap().enabled);
    let roomy = dissolving!(f64, Some(0.0), .at_most(2.0), capacity: 9.0; auto_concurrency(9));
    let status = roomy.net.transition_status(roomy.dissolve).unwrap();
    assert_eq!(
        status.enabling_degree, 4,
        "each firing ahead keeps the most"
    );
}

#[test]
fn with_a_take_at_the_same_place_the_larger_of_the_two_is_held() {
    for (take, coming) in [(0.5, 1.5), (2.0, 0.0), (2.5, 0.0)] {
        let seen: Arc<Mutex<Vec<AmountArc<f64>>>> = Arc::default();
        let sees = Arc::clone(&seen);
        let start = if take < 2.0 { 1.5 } else { 3.0 };
        let mut b = NetBuilder::new();
        let tank = b.quantitative_place::<f64>("Tank");
        b.seed_amount(tank, start);
        b.capacity(tank, 3.0);
        let turn = b
            .transition(
                "Turn",
                (Amount::<f64>::named("old"),),
                (tank.put_by_function().at_most(2.0).named("new"),),
                move |old: AmountArc<f64>| {
                    sees.lock().unwrap().push(old);
                    (0.5,)
                },
            )
            .amount_arc(tank.take(take).named("old"))
            .waits_for_launch()
            .inline()
            .id();
        let mut net = b.build().unwrap();
        fire(&mut net, turn);
        assert_eq!(figures!(net, tank), (start - take, take, coming));
        assert!(seen.lock().unwrap().is_empty(), "the function has not run");
        launch(&mut net, turn);
        assert_eq!(figures!(net, tank), (start - take + 0.5, 0.0, 0.0));
        // The level counts the most, beyond what is taken, in what is coming.
        let level = Level::of(start - take).coming(coming).capacity(3.0);
        assert_eq!(
            *seen.lock().unwrap(),
            [AmountArc {
                arc_amount: Some(take),
                level: level.build().unwrap(),
                at_least: 0.0,
                at_most: None,
            }]
        );
    }
}

#[derive(Outputs)]
struct Printed {
    page: petritype::PassOn<String>,
    ink: f64,
    spilt: Option<f64>,
}

/// In a tuple by its position, on either side of a token's, and in a struct by
/// its field.
#[test]
fn an_amount_goes_by_its_position_or_its_field_beside_tokens() {
    for named in [false, true] {
        let mut b = NetBuilder::new();
        let papers = b.place::<String>("Papers");
        b.seed(papers, ["A4".to_owned()]);
        let pages = b.place::<String>("Pages");
        let ink = b.quantitative_place::<f64>("Ink");
        let floor = b.quantitative_place::<f64>("Floor");
        let paper = (TakeArc::new(papers).named("paper"),);
        let (inked, spilt) = (
            ink.put_by_function().at_most(1.0),
            floor.put_by_function().at_most_any(),
        );
        let print = if named {
            let arcs = PrintedArcs {
                page: OutputArc::new(pages).passing_on("paper"),
                ink: inked,
                spilt,
            };
            b.transition("Print", paper, arcs, |paper: Lent<String>| Printed {
                page: paper.pass_on(),
                ink: 0.25,
                spilt: Some(3.5),
            })
        } else {
            let arcs = (
                spilt.named("spilt"),
                pages.named("page").passing_on("paper"),
                inked.named("ink"),
            );
            b.transition("Print", paper, arcs, |paper: Lent<String>| {
                (Some(3.5), paper.pass_on(), 0.25)
            })
        }
        .inline()
        .id();
        let mut net = b.build().unwrap();
        let firing = fire(&mut net, print);
        let Some(Outcome::Landed { produced, .. }) = firing.outcome() else {
            panic!("{firing:?}")
        };
        let went: Vec<_> = produced
            .iter()
            .map(|token| (token.arc, token.place))
            .collect();
        assert_eq!(
            went,
            [(0, pages.id())],
            "the arc's index among those of tokens"
        );
        assert_eq!(net.count(pages.id()), 1);
        assert_eq!(
            (net.level(ink).amount, net.level(floor).amount),
            (0.25, 3.5)
        );
    }
}

#[test]
fn a_run_gives_what_the_room_allows() {
    for mode in [Mode::Sequential, Mode::Concurrent] {
        let mut b = NetBuilder::new();
        let gas = b.quantitative_place::<f64>("Gas");
        b.seed_amount(gas, 5.0);
        let water = b.quantitative_place::<f64>("Water");
        b.capacity(water, 2.0);
        let air = b.quantitative_place::<f64>("Air");
        b.transition(
            "Split",
            (Amount::<f64>::named("gas"),),
            (
                water.put_by_function().at_most(1.0).named("water"),
                air.put_by_function().at_most_any().named("air"),
            ),
            |gas: AmountArc<f64>| {
                (
                    gas.arc_amount.map(|gas| gas / 2.0),
                    gas.arc_amount.map(|gas| gas / 2.0),
                )
            },
        )
        .amount_arc(gas.take(1.0).named("gas"));
        let mut net = b.build().unwrap();
        let summary = drivers::run(&mut net, mode, Limits::default()).unwrap();
        assert_eq!(summary.counts.landed, 3);
        let left = [gas, water, air].map(|place| net.level(place).amount);
        assert_eq!(left, [2.0, 1.5, 1.5]);
    }
}

// ----- what is told ---------------------------------------------------------------

fn amount(
    arc: &str,
    place: PlaceId,
    does: AmountDoes,
    amount: f64,
    level: LevelBuilder<f64>,
) -> FiringAmount {
    FiringAmount {
        arc: arc.to_owned(),
        place,
        does,
        amount: AnyAmount::Real(amount),
        level: AnyLevel::Real(level.build().unwrap()),
    }
}

/// The amounts of each event so far.
fn told(net: &mut Net) -> Vec<Vec<FiringAmount>> {
    net.drain_events()
        .map(|event| match event {
            Event::Launched { amounts, .. }
            | Event::Landed { amounts, .. }
            | Event::Failed { amounts, .. } => amounts,
            other => panic!("{other:?}"),
        })
        .collect()
}

#[test]
fn an_observer_is_told_the_most_and_then_what_landed() {
    let mut of = dissolving!(f64, Some(0.5), .at_most(2.0), capacity: 3.0);
    fire(&mut of.net, of.dissolve);
    let (gas, water) = (of.gas.id(), of.water.id());
    let gas = |level| amount("gas", gas, AmountDoes::Take, 1.0, level);
    let dissolved = |put, level| amount("dissolved", water, AmountDoes::Put, put, level);
    assert_eq!(
        told(&mut of.net),
        [
            vec![
                gas(Level::of(4.0).out(1.0)),
                dissolved(2.0, Level::of(0.0).coming(2.0).capacity(3.0)),
            ],
            vec![
                gas(Level::of(4.0)),
                dissolved(0.5, Level::of(0.5).capacity(3.0)),
            ],
        ]
    );
}

#[test]
fn of_a_most_of_any_nothing_is_told_until_it_lands() {
    let mut of = dissolving!(f64, Some(2.5), .at_most_any());
    fire(&mut of.net, of.dissolve);
    let water = of.water.id();
    let [launched, landed] = &told(&mut of.net)[..] else {
        panic!("two events")
    };
    let arcs: Vec<&str> = launched.iter().map(|each| &*each.arc).collect();
    assert_eq!(arcs, ["gas"]);
    let put = amount("dissolved", water, AmountDoes::Put, 2.5, Level::of(2.5));
    assert_eq!(landed[1], put);
}

// ----- what is wrong --------------------------------------------------------------

/// What `$gives` fails a firing with, after the arc's limits; `None` for one
/// that lands.
macro_rules! gave {
    ($number:ty, $gives:expr, .$($call:ident($bound:expr)).+ $(, $limit:ident: $value:expr)*) => {{
        let mut of = dissolving!($number, $gives, .$($call($bound)).+ $(, $limit: $value)*; tries(3));
        let firing = fire(&mut of.net, of.dissolve);
        let zero = 0 as $number;
        if landed(&firing) {
            None
        } else {
            let said = wrong(&firing);
            // Everything is back, whatever tries remain, and the most is told,
            // whose room is free.
            assert_eq!(figures!(of.net, of.water), (zero, zero, zero));
            assert_eq!(figures!(of.net, of.gas), (5 as $number, zero, zero));
            assert!(!firing.is_between_tries());
            let events = told(&mut of.net);
            let failed: Vec<String> = events[1].iter().map(|each| each.amount.to_string()).collect();
            assert_eq!(failed, [(1 as $number), (2 as $number)].map(|each| {
                format!("{each:?}")
            }));
            let before = "transition \"Dissolve\": output arc \"dissolved\" to place \"Water\" declares ";
            Some(said.strip_prefix(before).expect("it names the arc").to_owned())
        }
    }};
}

#[test]
fn a_wrong_amount_fails_the_firing_whatever_tries_remain() {
    let more = "to let it put more, declare a higher at_most on the arc";
    let less = "to let it put less, declare a lower at_least on the arc, 0 for nothing";
    let of = |limits: &str, gave: &str, why: &str| {
        Some(format!(
            "{limits} for each firing, and this firing gave {gave} along it: {why}"
        ))
    };
    assert_eq!(
        gave!(f64, Some(2.0_f64.next_up()), .at_most(2.0), capacity: 3.0),
        None,
        "a step more is the same amount"
    );
    let wrong = [
        (
            gave!(f64, Some(2.5), .at_most(2.0), capacity: 3.0),
            of("0.0..2.0", "2.5", more),
        ),
        (
            gave!(f64, Some(2.000_001), .at_most(2.0), capacity: 3.0),
            of("0.0..2.0", "2.000001", more),
        ),
        (
            gave!(f64, Some(0.25), .at_least(0.5).at_most(2.0), capacity: 3.0),
            of("0.5..2.0", "0.25", less),
        ),
        (
            gave!(f64, None, .at_least(0.5).at_most(2.0), capacity: 3.0),
            of("0.5..2.0", "nothing", less),
        ),
        (
            gave!(f64, Some(-0.5), .at_most(2.0), capacity: 3.0),
            of("0.0..2.0", "-0.5", "an arc puts 0 or more"),
        ),
        (
            gave!(f64, Some(f64::NAN), .at_most(2.0), capacity: 3.0),
            of(
                "0.0..2.0",
                "nan",
                "the amount is nan: a real number is finite",
            ),
        ),
        (
            gave!(f64, Some(f64::INFINITY), .at_most(2.0), capacity: 3.0),
            of(
                "0.0..2.0",
                "inf",
                "the amount is inf: a real number is finite",
            ),
        ),
        (
            gave!(i64, Some(3), .at_most(2), capacity: 3),
            of("0..2", "3", more),
        ),
        (
            gave!(i64, Some(0), .at_least(1).at_most(2), capacity: 3),
            of("1..2", "0", less),
        ),
    ];
    let unlike: Vec<_> = wrong.iter().filter(|(said, words)| said != words).collect();
    assert!(unlike.is_empty(), "{unlike:#?}");
}

#[test]
fn every_wrong_amount_is_told_at_once_with_a_wrong_token_in_the_order_declared() {
    let mut b = NetBuilder::new();
    let water = b.quantitative_place::<i64>("Water");
    let air = b.quantitative_place::<i64>("Air");
    let slips = b.place::<String>("Slips");
    let split = b
        .transition(
            "Split",
            (),
            (
                water.put_by_function().at_most(2).named("water"),
                // The two tokens are one too many as well.
                slips.named("slip").at_most(1),
                air.put_by_function().at_most(2).named("air"),
            ),
            || (3, vec!["done".to_owned(), "again".to_owned()], -1),
        )
        .inline()
        .id();
    let mut net = b.build().unwrap();
    let water_words = "output arc \"water\" to place \"Water\" declares 0..2 for each firing, and \
                       this firing gave 3 along it: to let it put more, declare a higher at_most on \
                       the arc";
    let air_words = "output arc \"air\" to place \"Air\" declares 0..2 for each firing, and this \
                     firing gave -1 along it: an arc puts 0 or more";
    let told = wrong(&fire(&mut net, split));
    let each: Vec<&str> = told.split("; also, ").collect();
    assert_eq!(each.len(), 3, "{each:#?}");
    assert_eq!(each[0], format!("transition \"Split\": {water_words}"));
    let slip = "output arc \"slip\" of transition \"Split\" carries 0 to 1 token, and the firing \
                produced 2: ";
    assert!(each[1].starts_with(slip), "{each:#?}");
    assert_eq!(each[2], format!("transition \"Split\": {air_words}"));
    assert_eq!(net.count(slips.id()), 0);

    // The wrong amounts alone are one error's, which says its transition once.
    let mut b = NetBuilder::new();
    let water = b.quantitative_place::<i64>("Water");
    let air = b.quantitative_place::<i64>("Air");
    let split = b
        .transition(
            "Split",
            (),
            (
                water.put_by_function().at_most(2).named("water"),
                air.put_by_function().at_most(2).named("air"),
            ),
            || (3, -1),
        )
        .inline()
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(
        wrong(&fire(&mut net, split)),
        format!("transition \"Split\": {water_words}; also, {air_words}")
    );
}

/// A wrong token along an arc declared before that of a wrong amount leads, and
/// the error is of its kind.
#[test]
fn a_wrong_token_declared_first_leads_the_wrong_amount() {
    let mut b = NetBuilder::new();
    let water = b.quantitative_place::<i64>("Water");
    let slips = b.place::<String>("Slips");
    let split = b
        .transition(
            "Split",
            (),
            (
                slips.named("slip").at_most(1),
                water.put_by_function().at_most(2).named("water"),
            ),
            || (vec!["done".to_owned(), "again".to_owned()], 3),
        )
        .inline()
        .id();
    let mut net = b.build().unwrap();
    let firing = fire(&mut net, split);
    let failed = firing
        .outcome()
        .and_then(Outcome::failure)
        .expect("it failed");
    assert_eq!(failed.kind, FailureKind::Unplaced);
    let refused = failed.error.downcast_ref::<OutputRefused>().expect("leads");
    assert_eq!(refused.also.len(), 1, "{refused}");
    assert!(
        refused.also[0].to_string().starts_with(
            "transition \"Split\": output arc \"water\" to place \"Water\" declares 0..2"
        ),
        "{refused}"
    );
}

#[test]
fn a_wrong_token_beside_a_right_amount_leaves_both_places_as_they_were() {
    let mut b = NetBuilder::new();
    let water = b.quantitative_place::<i64>("Water");
    b.seed_amount(water, 1);
    let slips = b.place::<String>("Slips");
    let split = b
        .transition(
            "Split",
            (),
            (
                water.put_by_function().at_most(2).named("water"),
                slips.named("slip").at_most(1),
            ),
            || (2, vec!["done".to_owned(), "again".to_owned()]),
        )
        .inline()
        .id();
    let mut net = b.build().unwrap();
    net.record_events(true);
    let firing = fire(&mut net, split);
    let failed = firing
        .outcome()
        .and_then(Outcome::failure)
        .expect("it failed");
    let refused = failed.error.downcast_ref::<petritype::OutputRefused>();
    assert_eq!(refused.expect("the token is at fault").arc, "slip");
    assert_eq!(
        (figures!(net, water), net.count(slips.id())),
        ((1, 0, 0), 0)
    );
    let failed = told(&mut net).pop().expect("it failed");
    assert_eq!(failed[0].amount, AnyAmount::Whole(2));
}

// ----- the difference allowed --------------------------------------------------------

#[test]
fn with_an_absolute_tolerance_an_amount_is_judged_as_every_other_there() {
    let lands = |least: f64, gives: f64| {
        let mut of = dissolving!(
            f64, Some(gives), .at_least(least).at_most(2.0), capacity: 3.0, absolute_tolerance: 0.1
        );
        let firing = fire(&mut of.net, of.dissolve);
        landed(&firing).then(|| of.net.level(of.water).amount)
    };
    let judged = [
        (0.0, 2.05, Some(2.05)),
        (0.0, 2.15, None),
        (0.5, 0.45, Some(0.45)),
        (0.5, 0.35, None),
        // An amount no more than what is allowed is compared exactly, so that
        // nothing never serves for a least.
        (0.15, 0.1, None),
        (0.15, 0.0, None),
        (0.15, 0.11, Some(0.11)),
        (0.0, 0.05, Some(0.05)),
        (0.05, 0.05, Some(0.05)),
        (0.05, 0.01, None),
    ];
    let unlike = judged
        .into_iter()
        .map(|(least, gives, expected)| (least, gives, expected, lands(least, gives)));
    let unlike: Vec<_> = unlike
        .filter(|(.., expected, got)| expected != got)
        .collect();
    assert!(unlike.is_empty(), "{unlike:#?}");
}

#[test]
fn what_lands_the_same_amount_as_the_capacity_lands_at_it() {
    let mut of = dissolving!(
        f64, Some(2.05), .at_most(2.0), seed_amount: 1.0, capacity: 3.0, absolute_tolerance: 0.1
    );
    assert!(landed(&fire(&mut of.net, of.dissolve)));
    assert_eq!(figures!(of.net, of.water), (3.0, 0.0, 0.0));
}

// ----- a most of any --------------------------------------------------------------

/// `Turn` takes 4 from `Tank`, which holds `start`, where `takes`, and puts
/// back what `given` says, any amount; `Fill` puts 1.
fn turning(start: i64, takes: bool, given: i64) -> (Net, QuantityRef<i64>, [TransitionId; 2]) {
    let mut b = NetBuilder::new();
    b.exposed();
    let tank = b.quantitative_place::<i64>("Tank");
    b.seed_amount(tank, start);
    let mut turn = b.transition(
        "Turn",
        (),
        (tank.put_by_function().at_most_any().named("back"),),
        move || (given,),
    );
    turn.waits_for_launch().auto_concurrency(9).inline();
    if takes {
        turn.amount_arc(tank.take(4).named("turn"));
    }
    let turn = turn.id();
    let fill = b
        .transition_no_function("Fill")
        .amount_arc(tank.put(1).named("fill"))
        .waits_for_launch()
        .auto_concurrency(2)
        .id();
    (b.build().unwrap(), tank, [turn, fill])
}

const TOP: i64 = i64::MAX;

#[test]
fn with_any_for_its_most_no_room_is_kept_and_the_range_bounds_it() {
    let (mut net, tank, [turn, _]) = turning(TOP - 10, false, 10);
    fire(&mut net, turn);
    assert_eq!(figures!(net, tank), (TOP - 10, 0, 0));
    assert!(landed(&launch(&mut net, turn)));
    assert_eq!(figures!(net, tank), (TOP, 0, 0));
    let status = net.transition_status(turn).unwrap();
    assert!(status.enabled, "a firing may give nothing");
    assert_eq!(
        status.enabling_degree, 9,
        "and leaves the next as much room"
    );
    fire(&mut net, turn);
    assert_eq!(
        wrong(&launch(&mut net, turn)),
        format!(
            "transition \"Turn\": output arc \"back\" to place \"Tank\" declares 0..any for each \
             firing, and this firing gave 10 along it: place \"Tank\" may hold at most {TOP}, the \
             end of the range of a whole number, and has room for 0"
        )
    );
    assert_eq!(figures!(net, tank), (TOP, 0, 0));
}

#[test]
fn with_any_for_its_most_what_others_hold_and_its_own_take_are_counted() {
    for (given, lands) in [(7, true), (8, false)] {
        let (mut net, tank, [turn, fill]) = turning(TOP - 5, true, given);
        for transition in [fill, turn, fill] {
            fire(&mut net, transition);
        }
        let firing = launch(&mut net, turn);
        assert_eq!(landed(&firing), lands, "{given}");
        let left = if lands { TOP - 5 - 4 + 7 } else { TOP - 5 };
        assert_eq!(figures!(net, tank), (left, 0, 0));
        if !lands {
            assert!(
                wrong(&firing).ends_with("and has room for 3 beyond the 4 the firing took there")
            );
        }
    }
}

#[test]
fn with_any_for_its_most_a_take_made_before_a_set_is_no_room() {
    let (mut net, tank, [turn, _]) = turning(9, true, 5);
    fire(&mut net, turn);
    net.set_amount(tank, TOP - 4).unwrap();
    let said = wrong(&launch(&mut net, turn));
    assert!(said.ends_with("and has room for 4"), "{said}");
}

// ----- failures and tries ---------------------------------------------------------

/// `Dissolve` with this function, up to 2 of the 3 `Water` may hold.
fn dissolve_with<E: std::error::Error + Send + Sync + 'static>(
    b: &mut NetBuilder,
    function: impl Fn() -> Result<(f64,), E> + Send + Sync + 'static,
) -> (QuantityRef<f64>, petritype::TransitionBuilder<'_>) {
    let water = b.quantitative_place::<f64>("Water");
    b.capacity(water, 3.0);
    let dissolved = water.put_by_function().at_most(2.0).named("dissolved");
    let mut dissolve = b.transition("Dissolve", (), (dissolved,), function);
    dissolve.inline();
    (water, dissolve)
}

fn blocked() -> std::io::Error {
    std::io::Error::other("the pump is blocked")
}

#[test]
fn a_failure_gives_the_room_back() {
    let mut b = NetBuilder::new();
    let (water, dissolve) = dissolve_with(&mut b, || Err(blocked()));
    let dissolve = dissolve.id();
    let mut net = b.build().unwrap();
    assert!(!landed(&fire(&mut net, dissolve)));
    assert_eq!(figures!(net, water), (0.0, 0.0, 0.0));
    assert_eq!(net.level(water).room, Some(3.0));
}

#[test]
fn the_room_is_kept_through_every_try_and_the_last_one_s_amount_lands() {
    let tried = Arc::new(AtomicU32::new(0));
    let tries = Arc::clone(&tried);
    let mut b = NetBuilder::new();
    b.exposed();
    b.clock(Clock::simulated(SystemTime::UNIX_EPOCH));
    let (water, mut dissolve) = dissolve_with(&mut b, move || {
        if tries.fetch_add(1, Ordering::SeqCst) == 0 {
            Err(blocked())
        } else {
            Ok((0.75,))
        }
    });
    let hour = Duration::from_secs(3600);
    dissolve.tries(2).wait_between_tries(Timing::after(hour));
    let dissolve = dissolve.id();
    let mut net = b.build().unwrap();
    let firing = fire(&mut net, dissolve);
    assert!(firing.is_between_tries());
    assert_eq!(figures!(net, water), (0.0, 0.0, 2.0));
    // The place changes meanwhile, and the room stands.
    net.add_amount(water, 1.0).unwrap();
    assert!(net.add_amount(water, 0.5).is_err(), "it is kept");
    net.advance().unwrap();
    net.catch_up().unwrap();
    assert_eq!(tried.load(Ordering::SeqCst), 2);
    assert!(landed(&firing));
    assert_eq!(figures!(net, water), (1.75, 0.0, 0.0));
}

/// One whose function met a refusal, and passed over it, fails for that, and a
/// wrong amount is told after.
#[test]
fn what_it_would_have_given_is_told_after_a_refusal_it_met() {
    let mut b = NetBuilder::new();
    let shelf = b.place::<u32>("Shelf");
    b.port(shelf);
    let rack = b.place::<u32>("Rack");
    b.port(rack);
    let inner = b.build().unwrap();
    let mut b = NetBuilder::new();
    let cellars = b.place_nested::<Net>("Cellars");
    b.seed(cellars, [inner]);
    let water = b.quantitative_place::<f64>("Water");
    let meddle = b
        .transition(
            "Meddle",
            (TakeArc::new(cellars).reaching(["Shelf"]).named("cellar"),),
            (water.put_by_function().at_most(2.0).named("dissolved"),),
            move |cellar: Lent<Net>| {
                assert!(cellar.net().put(rack, 7).is_err(), "no arc reaches it");
                (9.0,)
            },
        )
        .inline()
        .id();
    let mut net = b.build().unwrap();
    let firing = fire(&mut net, meddle);
    let failed = firing
        .outcome()
        .and_then(Outcome::failure)
        .expect("it failed");
    assert_eq!(failed.kind, FailureKind::TransitionFunction, "{failed:?}");
    let later = failed.later.as_ref().expect("a later failure");
    let said = later.error.to_string();
    assert!(said.contains("this firing gave 9.0 along it"), "{said}");
    assert_eq!(figures!(net, water), (0.0, 0.0, 0.0));
}
