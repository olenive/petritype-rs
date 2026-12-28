//! A batch firing moves each fixed amount of its transition as many times as
//! it does the transition, in one multiplication: `times` is the most for
//! which the whole firing fits, worked out from the limits, together with what
//! its tokens allow.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::control::Value;
use petritype::{
    Amount, AmountArc, AmountDoes, AnyAmount, AnyLevel, AskFiring, Clock, Event, FiringAmount,
    FiringInfo, Lent, Level, Net, NetBuilder, NetError, NotEnabledReason, PlaceId, PlaceRef,
    Priority, QuantityRef, TakeArc, Timing, TransitionBuilder, TransitionId,
};

/// 2027-01-15T08:00:00Z.
fn eight() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

/// The largest whole number a place holds, and the most times of a batch.
const TOP: i64 = i64::MAX;

/// `Syrup` in a new net, which holds `$present`.
macro_rules! syrup {
    ($b:expr, $present:expr) => {{
        let vat = $b.quantitative_place("Syrup");
        $b.seed_amount(vat, $present);
        vat
    }};
}

/// `Crates`, which holds 4 of 9.
fn crates(b: &mut NetBuilder) -> QuantityRef<i64> {
    let crates = b.quantitative_place::<i64>("Crates");
    b.seed_amount(crates, 4);
    b.capacity(crates, 9);
    crates
}

/// The transition `name`, whose function does nothing, inline.
fn moves<'b>(b: &'b mut NetBuilder, name: &str) -> TransitionBuilder<'b> {
    let mut transition = b.transition(name, (), (), || ());
    transition.inline();
    transition
}

/// `Bottle`, a batch transition.
fn bottle(b: &mut NetBuilder) -> TransitionBuilder<'_> {
    let mut bottle = moves(b, "Bottle");
    bottle.batch();
    bottle
}

/// One whose firings wait for their launch, up to 20 at once.
fn waiting(b: &mut NetBuilder) -> TransitionBuilder<'_> {
    let mut waiting = bottle(b);
    waiting.waits_for_launch().auto_concurrency(20);
    waiting
}

fn built(b: NetBuilder) -> Net {
    let mut net = b.build().expect("it builds");
    net.record_events(true);
    net
}

/// What is present at a place, out of it and coming.
macro_rules! figures {
    ($net:expr, $place:expr) => {{
        let level = $net.level($place);
        (level.amount, level.out, level.coming)
    }};
}

/// The times that one firing by name tells at its first moment.
fn fire(net: &mut Net, transition: TransitionId) -> Option<u64> {
    let _ = net.drain_events().count();
    net.fire(transition).expect("it can launch");
    match net.drain_events().next().expect("its first moment") {
        Event::Reserved { times, .. } | Event::Launched { times, .. } => times,
        other => panic!("another event: {other:?}"),
    }
}

/// Whether it is enabled, and its enabling degree.
fn degree(net: &Net, transition: TransitionId) -> (bool, u32) {
    let status = net.transition_status(transition).expect("its status");
    (status.enabled, status.enabling_degree)
}

fn held_back(net: &Net, transition: TransitionId) -> Option<NotEnabledReason> {
    let status = net.transition_status(transition).expect("its status");
    status.held_back
}

/// `Orders`, which holds `count`.
fn orders(b: &mut NetBuilder, count: u32) -> PlaceRef<u32> {
    let orders = b.place::<u32>("Orders");
    b.seed(orders, 0..count);
    orders
}

// ----- how many times -------------------------------------------------------------

/// One firing of `Bottle`, which takes `$amount` a time of the `$present` in
/// `Syrup`: its times and what is left.
macro_rules! alone {
    ($present:expr, $amount:expr $(, $limit:ident: $value:expr)*) => {{
        let mut b = NetBuilder::new();
        let vat = syrup!(b, $present);
        $(b.$limit(vat, $value);)*
        let bottle = bottle(&mut b).amount_arc(vat.take($amount).named("syrup")).id();
        let mut net = built(b);
        let times = fire(&mut net, bottle).expect("a batch tells its times");
        assert_eq!(degree(&net, bottle), (false, 0), "no time more fits");
        let (amount, out, coming) = figures!(net, vat);
        assert!(out + out == out && coming == out, "nothing is held");
        (times, amount)
    }};
}

#[test]
fn an_amount_alone_is_moved_the_most_times_that_fit() {
    assert_eq!(alone!(0.7, 0.1), (7, 0.0));
    assert_eq!(alone!(0.69, 0.1), (6, 0.69 - 6.0 * 0.1));
    assert_eq!(alone!(700, 100), (7, 0));
    assert_eq!(alone!(0.3, 0.1), (3, 0.0));
    // One time is larger than the difference allowed, and that counts once.
    assert_eq!(alone!(1.25, 0.5, absolute_tolerance: 0.25), (3, 0.0));
    assert_eq!(alone!(1.0, 0.5, absolute_tolerance: 0.499), (2, 0.0));
    assert_eq!(alone!(10, 2, minimum: 1), (4, 2));
    assert_eq!(alone!(-20, 3, minimum: -30), (3, -29));
    assert_eq!(alone!(TOP, 1), (TOP.unsigned_abs(), 0));
}

#[test]
fn a_put_beside_a_take_bounds_it() {
    let mut b = NetBuilder::new();
    let (vat, crates) = (syrup!(b, 20), crates(&mut b));
    let filled = bottle(&mut b)
        .amount_arc(vat.take(3).named("syrup"))
        .amount_arc(crates.put(2).named("crate"))
        .id();
    let mut net = built(b);
    assert_eq!(fire(&mut net, filled), Some(2));
    assert_eq!(figures!(net, vat), (14, 0, 0));
    assert_eq!(figures!(net, crates), (8, 0, 0));

    let mut b = NetBuilder::new();
    let vat = syrup!(b, 8);
    b.capacity(vat, 9);
    let topped = bottle(&mut b)
        .amount_arc(vat.take(1).named("syrup"))
        .amount_arc(vat.put(2).named("crate"))
        .id();
    let mut net = built(b);
    assert_eq!(fire(&mut net, topped), Some(1));
    assert_eq!(figures!(net, vat), (9, 0, 0));
}

/// What a function that asks for an order, the syrup and its firing was handed.
type Handed = (Vec<u32>, AmountArc<i64>, Option<u64>);

struct Bottling {
    net: Net,
    vat: QuantityRef<i64>,
    crates: QuantityRef<i64>,
    orders: PlaceRef<u32>,
    bottle: TransitionId,
    /// What the function was handed: the orders, the syrup and its times.
    handed: Arc<Mutex<Vec<Handed>>>,
}

/// Each time takes an order and 3 of syrup and puts 2 where there is room for
/// 5.
fn bottling(waiting: u32, declare: impl FnOnce(&mut TransitionBuilder<'_>)) -> Bottling {
    let mut b = NetBuilder::new();
    let orders = orders(&mut b, waiting);
    let (vat, crates) = (syrup!(b, 20), crates(&mut b));
    let handed = Arc::<Mutex<Vec<_>>>::default();
    let noted = Arc::clone(&handed);
    let mut bottle = b.transition(
        "Bottle",
        (
            TakeArc::new(orders).list_of(1).named("order"),
            Amount::<i64>::named("syrup"),
            AskFiring,
        ),
        (),
        move |order: Vec<Lent<u32>>, syrup: AmountArc<i64>, firing: FiringInfo| {
            let order = order.iter().map(|order| **order).collect();
            noted.lock().unwrap().push((order, syrup, firing.times()));
        },
    );
    bottle
        .amount_arc(vat.take(3).named("syrup"))
        .amount_arc(crates.put(2).named("crate"))
        .batch()
        .inline();
    declare(&mut bottle);
    let bottle = bottle.id();
    Bottling {
        net: built(b),
        vat,
        crates,
        orders,
        bottle,
        handed,
    }
}

#[test]
fn whichever_of_tokens_and_amounts_allows_fewer_times_decides() {
    let mut it = bottling(5, |bottle| {
        bottle.waits_for_launch();
    });
    assert_eq!(fire(&mut it.net, it.bottle), Some(2), "room for 5 takes 4");
    assert_eq!(figures!(it.net, it.vat), (14, 6, 0));
    assert_eq!(figures!(it.net, it.crates), (4, 0, 4));
    assert_eq!(it.net.level(it.crates).room, Some(1));
    it.net.launch(it.bottle, Value::None).unwrap();
    assert_eq!(figures!(it.net, it.crates), (8, 0, 0));
    assert_eq!(it.net.count(it.orders.id()), 3);
    let whole = AmountArc {
        arc_amount: Some(6),
        level: Level::of(14).build().unwrap(),
        at_least: 0,
        at_most: None,
    };
    assert_eq!(
        *it.handed.lock().unwrap(),
        [(vec![0, 1], whole, Some(2))],
        "the function is handed the whole amount and the level as the firing leaves it"
    );
    let mut it = bottling(1, |_| ());
    assert_eq!(fire(&mut it.net, it.bottle), Some(1));
}

#[test]
fn a_token_kept_by_its_place_s_minimum_or_with_no_room_lowers_times() {
    let mut b = NetBuilder::new();
    let orders = orders(&mut b, 9);
    b.minimum(orders, 6);
    let slips = b.place::<u32>("Slips");
    b.capacity(slips, 2);
    let vat = syrup!(b, 20);
    let bottle = b
        .transition(
            "Bottle",
            (TakeArc::new(orders).list_of(1).named("order"),),
            (slips.named("slip").count(1),),
            |order: Vec<Lent<u32>>| (vec![7_u32; order.len()],),
        )
        .amount_arc(vat.take(3).named("syrup"))
        .batch()
        .inline()
        .id();
    let mut net = built(b);
    assert_eq!(fire(&mut net, bottle), Some(2));
    assert_eq!(figures!(net, vat), (14, 0, 0));
}

/// `Bottle` takes 1 of syrup and puts `count` slips a time into `Slips`, which
/// has this many and room for `room`.
fn slipping(present: i64, had: usize, capacity: Option<u32>, count: u32) -> (Net, TransitionId) {
    let mut b = NetBuilder::new();
    let vat = syrup!(b, present);
    let slips = b.place::<u32>("Slips");
    b.seed(slips, vec![0; had]);
    if let Some(capacity) = capacity {
        b.capacity(slips, capacity);
    }
    let bottle = b
        .transition(
            "Bottle",
            (AskFiring,),
            (slips.named("slip").count(count),),
            move |firing: FiringInfo| {
                let times = usize::try_from(firing.times().unwrap()).unwrap();
                (vec![7_u32; count as usize * times],)
            },
        )
        .amount_arc(vat.take(1).named("syrup"))
        .batch()
        .inline()
        .id();
    (built(b), bottle)
}

#[test]
fn tokens_put_with_none_taken_are_bounded_by_the_room() {
    let (mut net, bottle) = slipping(1_000_000_000, 1, Some(8), 2);
    let slips = net.place_named("Slips").unwrap();
    assert_eq!(fire(&mut net, bottle), Some(3));
    assert_eq!(net.count(slips), 7);
    assert_eq!(degree(&net, bottle), (false, 0));
    let held = held_back(&net, bottle);
    let room = NotEnabledReason::NoRoom {
        arc: "slip".into(),
        place: slips,
        name: "Slips".into(),
        room: 1,
        needs: 2,
    };
    assert_eq!(held, Some(room));

    let (mut net, bottle) = slipping(3, 0, None, 1);
    let slips = net.place_named("Slips").unwrap();
    assert_eq!(fire(&mut net, bottle), Some(3), "with no room to bound it");
    assert_eq!(net.count(slips), 3);
}

/// `Bottle` takes 1 a time of the 5 there, with these bounds.
fn five(declare: impl FnOnce(&mut TransitionBuilder<'_>)) -> (Net, TransitionId) {
    let mut b = NetBuilder::new();
    let vat = syrup!(b, 5);
    let mut bottle = bottle(&mut b);
    bottle.amount_arc(vat.take(1).named("syrup"));
    declare(&mut bottle);
    let bottle = bottle.id();
    (built(b), bottle)
}

#[test]
fn the_least_and_the_most_of_the_batch_bound_it() {
    let bounds: [(Option<u32>, Option<u32>, u64); 3] = [
        (None, Some(4), 4),
        (Some(5), None, 5),
        (Some(5), Some(5), 5),
    ];
    for (least, most, times) in bounds {
        let (mut net, bottle) = five(|bottle| {
            least.map(|least| bottle.batch_at_least(least));
            most.map(|most| bottle.batch_at_most(most));
        });
        assert_eq!(fire(&mut net, bottle), Some(times));
    }
}

#[test]
fn a_batch_below_its_least_is_refused_with_the_amounts_of_the_least() {
    let (mut net, bottle) = five(|bottle| {
        bottle.batch_at_least(6);
    });
    assert_eq!(degree(&net, bottle), (false, 0));
    let held = held_back(&net, bottle);
    let Some(NotEnabledReason::AmountKeepsMinimum { asked, had, .. }) = &held else {
        panic!("another reason: {held:?}");
    };
    assert_eq!((*asked, *had), (AnyAmount::Whole(6), AnyAmount::Whole(5)));
    let refused = net.fire(bottle).unwrap_err().to_string();
    let words = "keeps 0 and holds 5, so 5 may be taken and not the 6 of input arc \"syrup\"";
    assert!(refused.contains(words), "{refused}");
}

#[test]
fn a_batch_below_its_least_is_held_back_by_the_room_with_the_amount_of_the_least() {
    let least = |bottle: &mut TransitionBuilder<'_>| {
        bottle.batch_at_least(3);
    };
    let it = bottling(5, least);
    assert_eq!(degree(&it.net, it.bottle), (false, 0));
    let held = held_back(&it.net, it.bottle);
    let Some(NotEnabledReason::NoRoomForAmount {
        arc, asked, had, ..
    }) = &held
    else {
        panic!("another reason: {held:?}");
    };
    let figures = (arc.as_str(), *asked, *had);
    assert_eq!(figures, ("crate", AnyAmount::Whole(6), AnyAmount::Whole(5)));
    let it = bottling(2, least);
    let held = held_back(&it.net, it.bottle);
    assert_eq!(held, None, "too few orders hold it back, and no limit");
}

#[test]
fn of_an_amount_and_tokens_that_both_hold_back_the_least_a_minimum_is_told_before_room() {
    let mut b = NetBuilder::new();
    let orders = orders(&mut b, 9);
    b.minimum(orders, 7);
    let (vat, crates) = (syrup!(b, 20), crates(&mut b));
    let order = TakeArc::new(orders).list_of(1).named("order");
    let bottle = b
        .transition("Bottle", (order,), (), |_: Vec<Lent<u32>>| ())
        .amount_arc(vat.take(3).named("syrup"))
        .amount_arc(crates.put(2).named("crate"))
        .batch_at_least(3)
        .id();
    let held = held_back(&built(b), bottle);
    assert!(
        matches!(&held, Some(NotEnabledReason::KeepsMinimum { name, .. }) if name == "Orders"),
        "{held:?}"
    );
}

// ----- what acts once -------------------------------------------------------------

#[test]
fn a_read_holds_once_and_a_take_leaves_it_after_every_time() {
    let mut b = NetBuilder::new();
    let vat = syrup!(b, 10);
    b.minimum(vat, 1);
    let bottle = waiting(&mut b)
        .amount_arc(vat.take(2).named("syrup"))
        .amount_arc(vat.read(5).named("gauge"))
        .id();
    let mut net = built(b);
    assert_eq!(fire(&mut net, bottle), Some(2));
    let level = net.level(vat);
    assert_eq!((level.amount, level.out), (6, 4));
    assert_eq!((level.reading, level.available), (Some(5), 1));
    assert_eq!(
        degree(&net, bottle),
        (false, 0),
        "a third time would leave 4"
    );
}

#[test]
fn an_inhibitor_is_judged_once_before_any_time_puts() {
    for (present, fires) in [(3, true), (4, false)] {
        let mut b = NetBuilder::new();
        let vat = syrup!(b, 20);
        let crates = b.quantitative_place::<i64>("Crates");
        b.seed_amount(crates, present);
        b.capacity(crates, 100);
        let bottle = bottle(&mut b)
            .amount_arc(vat.take(1).named("syrup"))
            .amount_arc(crates.put(2).named("crate"))
            .amount_arc(crates.inhibit_from(4).named("full"))
            .id();
        let mut net = built(b);
        if fires {
            assert_eq!(fire(&mut net, bottle), Some(20));
            assert_eq!(figures!(net, crates), (43, 0, 0));
        } else {
            assert_eq!(degree(&net, bottle), (false, 0));
            assert_eq!(held_back(&net, bottle), None);
        }
    }
}

/// The amount taken, the amount surveyed and what is present.
type Surveyed = (Option<i64>, Option<i64>, i64);

/// `Bottle` takes 3 a time of 20 and surveys what is left, `at_least` where
/// given: the net, and what its function was handed of each, the amount
/// and then the level.
fn surveying(at_least: Option<i64>) -> (Net, TransitionId, Arc<Mutex<Vec<Surveyed>>>) {
    let mut b = NetBuilder::new();
    let vat = syrup!(b, 20);
    let handed = Arc::<Mutex<Vec<_>>>::default();
    let noted = Arc::clone(&handed);
    let survey = match at_least {
        Some(least) => vat.survey().at_least(least),
        None => vat.survey(),
    };
    let bottle = b
        .transition(
            "Bottle",
            (Amount::<i64>::named("syrup"), Amount::<i64>::named("rest")),
            (),
            move |syrup: AmountArc<i64>, rest: AmountArc<i64>| {
                let seen = (syrup.arc_amount, rest.arc_amount, rest.level.amount);
                noted.lock().unwrap().push(seen);
            },
        )
        .amount_arc(vat.take(3).named("syrup"))
        .amount_arc(survey.named("rest"))
        .batch()
        .inline()
        .id();
    (built(b), bottle, handed)
}

#[test]
fn a_survey_hands_what_every_time_leaves_and_its_least_limits_times() {
    let (mut net, bottle, handed) = surveying(Some(15));
    assert_eq!(fire(&mut net, bottle), Some(1));
    assert_eq!(*handed.lock().unwrap(), [(Some(3), Some(17), 17)]);
    assert_eq!(degree(&net, bottle), (false, 0));
    assert_eq!(
        held_back(&net, bottle),
        None,
        "a survey not met is no limit"
    );
    let (mut net, bottle, handed) = surveying(None);
    assert_eq!(fire(&mut net, bottle), Some(6));
    assert_eq!(*handed.lock().unwrap(), [(Some(18), Some(2), 2)]);
}

#[test]
fn a_priority_function_is_handed_one_time_s_amount_and_a_survey_as_the_firing_reads_it() {
    let asked = Arc::<Mutex<Vec<_>>>::default();
    let noted = Arc::clone(&asked);
    let mut b = NetBuilder::new();
    let vat = syrup!(b, 20);
    let bottle = bottle(&mut b)
        .amount_arc(vat.take(3).named("syrup"))
        .amount_arc(vat.survey().named("rest"))
        .priority(Priority::function(
            "urgent",
            ("syrup", "rest"),
            move |syrup: &AmountArc<i64>, rest: &AmountArc<i64>| {
                let seen = (syrup.arc_amount, syrup.level.amount, rest.arc_amount);
                noted.lock().unwrap().push(seen);
                1.0
            },
        ))
        .id();
    let net = built(b);
    assert_eq!(net.transition_status(bottle).unwrap().priority, Some(1.0));
    let asked = asked.lock().unwrap();
    assert!(asked.iter().all(|each| *each == asked[0]));
    assert_eq!(asked[0], (Some(3), 17, Some(2)));
}

// ----- one firing -----------------------------------------------------------------

#[test]
fn its_events_tell_the_whole_amounts_beside_its_times() {
    let mut it = bottling(5, |_| ());
    it.net.fire(it.bottle).unwrap();
    let told: Vec<Event> = it.net.drain_events().collect();
    let [
        Event::Launched {
            times,
            tokens,
            amounts: launched,
            ..
        },
        Event::Landed { amounts, .. },
    ] = &told[..]
    else {
        panic!("other events: {told:?}");
    };
    assert_eq!((*times, tokens.as_ref().map(Vec::len)), (Some(2), Some(2)));
    let of = |arc: &str, place: PlaceId, does, amount, level: Level<i64>| FiringAmount {
        arc: arc.to_owned(),
        place,
        does,
        amount: AnyAmount::Whole(amount),
        level: AnyLevel::Whole(level),
    };
    let both = |vat: Level<i64>, crates: Level<i64>| {
        vec![
            of("syrup", it.vat.id(), AmountDoes::Take, 6, vat),
            of("crate", it.crates.id(), AmountDoes::Put, 4, crates),
        ]
    };
    let vat = Level::of(14).out(6).build().unwrap();
    let crates = Level::of(4).coming(4).capacity(9).build().unwrap();
    assert_eq!(*launched, both(vat, crates));
    let vat = Level::of(14).build().unwrap();
    let crates = Level::of(8).capacity(9).build().unwrap();
    assert_eq!(*amounts, both(vat, crates));
}

#[test]
fn a_failure_gives_every_amount_back_and_every_try_moves_the_same() {
    let tried = Arc::<Mutex<Vec<_>>>::default();
    let noted = Arc::clone(&tried);
    let mut b = NetBuilder::new();
    let vat = syrup!(b, 0.7);
    let crates = b.quantitative_place::<f64>("Crates");
    b.capacity(crates, 9.0);
    let bottle = b
        .transition(
            "Bottle",
            (Amount::<f64>::named("syrup"), AskFiring),
            (),
            move |syrup: AmountArc<f64>, firing: FiringInfo| {
                let seen = (syrup.arc_amount, firing.times());
                noted.lock().unwrap().push(seen);
                Err::<(), _>(std::io::Error::other("the bottle broke"))
            },
        )
        .amount_arc(vat.take(0.1).named("syrup"))
        .amount_arc(crates.put(0.2).named("crate"))
        .tries(2)
        .wait_between_tries(Timing::after(Duration::ZERO))
        .batch()
        .inline()
        .id();
    let mut net = built(b);
    net.fire(bottle).unwrap();
    net.catch_up().unwrap();
    let told: Vec<Event> = net.drain_events().collect();
    let Some(Event::Failed { amounts, .. }) = told.last() else {
        panic!("other events: {told:?}");
    };
    let moved: Vec<AnyAmount> = amounts.iter().map(|each| each.amount).collect();
    let whole = [7.0 * 0.1, 7.0 * 0.2];
    assert_eq!(moved, whole.map(AnyAmount::Real));
    assert_eq!(*tried.lock().unwrap(), [(Some(whole[0]), Some(7)); 2]);
    assert_eq!(figures!(net, vat), (0.7, 0.0, 0.0));
    assert_eq!(figures!(net, crates), (0.0, 0.0, 0.0));
}

#[test]
fn times_is_fixed_as_it_is_reserved() {
    let mut b = NetBuilder::new();
    b.exposed();
    let vat = syrup!(b, 5);
    let bottle = waiting(&mut b).amount_arc(vat.take(2).named("syrup")).id();
    let mut net = built(b);
    assert_eq!(fire(&mut net, bottle), Some(2));
    net.add_amount(vat, 10).unwrap();
    net.launch(bottle, Value::None).unwrap();
    assert_eq!(figures!(net, vat), (11, 0, 0));
}

#[test]
fn what_rounding_would_carry_past_the_capacity_lands_at_it() {
    let mut b = NetBuilder::new();
    let vat = syrup!(b, 10);
    let crates = b.quantitative_place::<f64>("Crates");
    b.seed_amount(crates, 0.3);
    b.capacity(crates, 0.9);
    let bottle = bottle(&mut b)
        .amount_arc(vat.take(1).named("syrup"))
        .amount_arc(crates.put(0.2).named("crate"))
        .id();
    let mut net = built(b);
    let past = 0.3 + 3.0 * 0.2 > 0.9;
    assert!(past, "the sum is a step past the capacity");
    assert_eq!(fire(&mut net, bottle), Some(3));
    assert_eq!(figures!(net, crates), (0.9, 0.0, 0.0));
}

/// Two steps of an `f64` below its capacity, where each time adds less than one:
/// 1 to 4 times and 6 fit, and not 5, and what fits is found by halving.
const AT_THE_EDGE: [f64; 3] = [0.9, 0.900_000_000_000_000_2, 0.100_000_000_000_000_06];

/// `Bottle` takes an order, and 0.1 of `Syrup`, which holds `number` of its
/// `capacity`, and puts `back` there.
fn stirring(
    waiting: u32,
    [number, capacity, back]: [f64; 3],
    declare: impl FnOnce(&mut TransitionBuilder<'_>),
) -> (Net, QuantityRef<f64>, PlaceRef<u32>, TransitionId) {
    let mut b = NetBuilder::new();
    b.exposed();
    let orders = orders(&mut b, waiting);
    let vat = syrup!(b, number);
    b.capacity(vat, capacity);
    let order = TakeArc::new(orders).list_of(1).named("order");
    let mut stir = b.transition("Bottle", (order,), (), |_: Vec<Lent<u32>>| ());
    stir.amount_arc(vat.take(0.1).named("syrup"))
        .amount_arc(vat.put(back).named("back"))
        .batch()
        .inline();
    declare(&mut stir);
    let stir = stir.id();
    (built(b), vat, orders, stir)
}

#[test]
fn at_a_full_place_given_back_what_is_taken_every_order_is_done() {
    for waiting in 1..=5 {
        let (mut net, vat, orders, stir) = stirring(waiting, [2.1, 2.1, 0.1], |_| ());
        assert_eq!(fire(&mut net, stir), Some(u64::from(waiting)));
        assert_eq!(figures!(net, vat).0, 2.1);
        assert_eq!(net.count(orders.id()), 0);
    }
}

#[test]
fn where_rounding_lets_one_number_of_times_miss_a_firing_always_fits() {
    for (waiting, times) in [(3, 3), (4, 4), (5, 4), (8, 6)] {
        let (mut net, vat, orders, stir) = stirring(waiting, AT_THE_EDGE, |_| ());
        assert_eq!(fire(&mut net, stir), Some(times), "{waiting} orders");
        assert!(figures!(net, vat).0 <= AT_THE_EDGE[1]);
        assert_eq!(net.count(orders.id()) as u64, u64::from(waiting) - times);
    }
}

#[test]
fn where_rounding_lets_the_least_miss_and_more_times_fit_more_are_done() {
    let mut b = NetBuilder::new();
    let [number, capacity, back] = AT_THE_EDGE;
    let vat = syrup!(b, number);
    b.capacity(vat, capacity);
    let stir = bottle(&mut b)
        .amount_arc(vat.take(0.1).named("syrup"))
        .amount_arc(vat.put(back).named("back"))
        .batch_at_least(5)
        .batch_at_most(8)
        .id();
    let mut net = built(b);
    assert_eq!(held_back(&net, stir), None);
    assert_eq!(fire(&mut net, stir), Some(6));
}

/// 0.5 is within what is allowed of 0.3, which one time's 0.25 more is too
/// small to be helped by.
#[test]
fn one_held_back_at_its_least_tells_what_every_time_adds() {
    let mut b = NetBuilder::new();
    let vat = syrup!(b, 9.7);
    b.capacity(vat, 10.0);
    b.absolute_tolerance(vat, 0.25);
    let stir = bottle(&mut b)
        .amount_arc(vat.take(1.0).named("syrup"))
        .amount_arc(vat.put(1.25).named("back"))
        .batch_at_least(2)
        .batch_at_most(2)
        .id();
    let held = held_back(&built(b), stir);
    let Some(NotEnabledReason::NoRoomForAmount { asked, had, .. }) = held else {
        panic!("{held:?}")
    };
    let figures = [AnyAmount::Real(0.5), AnyAmount::Real(10.0 - 9.7)];
    assert_eq!([asked, had], figures);
}

/// It is what one time moves that is too small, however many there are, and it
/// alone is no binding.
#[test]
fn an_amount_too_small_each_time_is_held_back_however_many_times() {
    for beside in [false, true] {
        let mut b = NetBuilder::new();
        let vat = syrup!(b, 1000.0);
        let crates = b.quantitative_place::<i64>("Crates");
        let mut bottle = bottle(&mut b);
        bottle
            .amount_arc(vat.take(0.000_000_000_000_05).named("syrup"))
            .batch_at_least(1000);
        if beside {
            bottle.amount_arc(crates.put(1).named("crate"));
        }
        let bottle = bottle.id();
        let net = built(b);
        assert_eq!(degree(&net, bottle), (false, 0));
        let held = held_back(&net, bottle);
        assert_eq!(held.is_some(), beside);
        if let Some(held) = held {
            assert_eq!(
                held.to_string(),
                "the 5e-14 of input arc \"syrup\" is too small to change the number 1000.0 of \
                 place \"Syrup\", and so is nothing there"
            );
        }
    }
}

/// What is asked and what there is, as what holds back a batch tells it, whose
/// least comes to more than the range; `None` where no limit is told.
fn past_the_range(net: &mut Net, transition: TransitionId) -> Option<[AnyAmount; 2]> {
    assert_eq!(degree(net, transition), (false, 0));
    let refused = net.fire(transition).unwrap_err().to_string();
    let held = held_back(net, transition)?;
    for words in [held.to_string(), refused] {
        let mut words = words.split(|c: char| !c.is_alphanumeric());
        assert!(!words.any(|word| ["inf", "NaN", "nan"].contains(&word)));
    }
    match held {
        NotEnabledReason::AmountKeepsMinimum { asked, had, .. }
        | NotEnabledReason::NoRoomForAmount { asked, had, .. } => Some([asked, had]),
        other => panic!("another reason: {other:?}"),
    }
}

/// Of a batch transition that does `$least` times or more what `$take` and `$put`
/// say at `Syrup`, which holds `$present` and keeps `$minimum`; it takes `Water`
/// where it takes nothing there.
macro_rules! least_past {
    ($present:expr, $minimum:expr, $take:expr, $put:expr, $least:expr) => {{
        let mut b = NetBuilder::new();
        let vat = syrup!(b, $present);
        b.minimum(vat, $minimum);
        let water = b.quantitative_place::<i64>("Water");
        b.seed_amount(water, TOP);
        let mut bottle = bottle(&mut b);
        bottle.batch_at_least($least).batch_at_most(1_000_000_000);
        match $take {
            Some(take) => bottle.amount_arc(vat.take(take).named("syrup")),
            None => bottle.amount_arc(water.take(1).named("water")),
        };
        if let Some(put) = $put {
            bottle.amount_arc(vat.put(put).named("crate"));
        }
        let bottle = bottle.id();
        past_the_range(&mut built(b), bottle)
    }};
}

#[test]
fn a_real_amount_past_the_range_at_the_least_of_a_batch_is_told_as_its_end() {
    const END: f64 = f64::MAX;
    const LEAST: u32 = 1_000_000_000;
    let (none, one, much) = (None::<f64>, Some(1.0), Some(1e300));
    let told = [
        least_past!(1e9, 0.0, much, none, LEAST),
        least_past!(END, 0.0, much, none, LEAST),
        least_past!(1e9, 0.0, none, much, LEAST),
        least_past!(0.0, 0.0, none, much, LEAST),
        least_past!(1e9, 0.0, one, much, LEAST),
        least_past!(1e9, 0.0, one, much, 179_769_314),
    ];
    let had = [1e9, END, END, END, END, END];
    let expected = had.map(|had| Some([END, had].map(AnyAmount::Real)));
    assert_eq!(told, expected);
}

/// In the last, what is added beyond the take, 1 << 62, has room, and the whole
/// put, 1 << 63, is no whole number of 64 bits.
#[test]
fn a_whole_amount_past_the_range_at_the_least_of_a_batch_is_told_as_its_end() {
    let (none, one, much) = (None::<i64>, Some(1), Some(1 << 62));
    let told = [
        least_past!(5, 0, much, none, 4),
        least_past!(TOP, 0, much, none, 4),
        least_past!(5, 0, none, much, 4),
        least_past!(0, 0, none, much, 4),
        least_past!(5, 0, one, much, 4),
        least_past!(0, i64::MIN, one, much, 4),
        least_past!(0, i64::MIN, Some(1 << 61), much, 2),
    ];
    let had = [5, TOP, TOP - 5, TOP, TOP - 5, TOP, TOP];
    let expected = had.map(|had| Some([TOP, had].map(AnyAmount::Whole)));
    assert_eq!(told, expected);
}

#[test]
fn a_batch_whose_whole_put_would_pass_the_range_does_the_times_that_do_not() {
    let mut b = NetBuilder::new();
    let vat = syrup!(b, 1e9);
    let bottle = bottle(&mut b)
        .amount_arc(vat.take(1.0).named("syrup"))
        .amount_arc(vat.put(1e300).named("crate"))
        .batch_at_most(1_000_000_000)
        .id();
    assert_eq!(fire(&mut built(b), bottle), Some(179_769_313));
}

#[test]
fn a_batch_does_no_time_more_than_there_is() {
    assert_eq!(alone!(1e9, 1.0), (1_000_000_000, 0.0));
}

#[test]
fn a_batch_transition_with_no_transition_function_lands_within_the_call() {
    let mut b = NetBuilder::new();
    let vat = syrup!(b, 20);
    let crates = b.quantitative_place::<i64>("Crates");
    b.capacity(crates, 9);
    let mut bottle = b.transition_no_function("Bottle");
    bottle
        .amount_arc(vat.take(3).named("syrup"))
        .amount_arc(crates.put(2).named("crate"))
        .batch();
    let bottle = bottle.id();
    let mut net = built(b);
    assert_eq!(fire(&mut net, bottle), Some(4));
    assert_eq!(figures!(net, vat), (8, 0, 0));
    assert_eq!(figures!(net, crates), (8, 0, 0));
}

#[test]
fn its_enabling_degree_counts_batch_firings() {
    for (most, found, why) in [
        (2, 3, "6, 6 and 6 of 20, and no fourth"),
        (4, 2, "12, and then the 6 of 2 times"),
    ] {
        let mut b = NetBuilder::new();
        let vat = syrup!(b, 20);
        let bottle = bottle(&mut b)
            .amount_arc(vat.take(3).named("syrup"))
            .batch_at_least(2)
            .batch_at_most(most)
            .auto_concurrency(9)
            .id();
        assert_eq!(degree(&built(b), bottle), (true, found), "{why}");
    }
    let mut b = NetBuilder::new();
    let vat = syrup!(b, 20);
    let slips = b.place::<u32>("Slips");
    b.capacity(slips, 3);
    let slip = slips.named("slip").count(1);
    let bottle = b
        .transition("Bottle", (), (slip,), || (vec![7_u32; 2],))
        .amount_arc(vat.take(3).named("syrup"))
        .batch_at_least(2)
        .batch_at_most(2)
        .auto_concurrency(9)
        .id();
    let found = degree(&built(b), bottle);
    assert_eq!(found, (true, 1), "room for 3 slips, 2 kept for the first");
}

#[test]
fn tokens_that_rounding_leaves_out_of_one_batch_are_there_for_the_next() {
    let (mut net, vat, orders, stir) = stirring(5, AT_THE_EDGE, |stir| {
        stir.waits_for_launch().auto_concurrency(20);
    });
    assert_eq!(degree(&net, stir), (true, 1), "4 times use up the room");
    assert_eq!(fire(&mut net, stir), Some(4));
    assert_eq!(degree(&net, stir), (false, 0));
    net.launch(stir, Value::None).unwrap();
    assert_eq!(net.count(orders.id()), 1);
    net.set_amount(vat, 0.5).unwrap();
    assert_eq!(fire(&mut net, stir), Some(1));
    assert_eq!(net.count(orders.id()), 0);
}

/// 6 times would fit and the least does not, and there are orders for no more
/// than the least: no one limit holds it back, and none is told, as in the
/// Python library.
#[test]
fn where_more_times_would_fit_than_there_are_tokens_no_limit_is_told() {
    let (net, _, orders, stir) = stirring(5, AT_THE_EDGE, |stir| {
        stir.batch_at_least(5).batch_at_most(8);
    });
    assert_eq!(degree(&net, stir), (false, 0));
    assert_eq!(held_back(&net, stir), None);
    assert_eq!(net.count(orders.id()), 5);
}

/// A place of tokens at its minimum is no reason while an inhibitor arc of an
/// amount is not met: there is no binding, whatever the limits.
#[test]
fn no_limit_of_tokens_is_told_while_an_inhibitor_arc_of_an_amount_is_not_met() {
    for (present, told) in [(3, true), (4, false)] {
        let mut b = NetBuilder::new();
        let orders = orders(&mut b, 2);
        b.minimum(orders, 2);
        let crates = b.quantitative_place::<i64>("Crates");
        b.seed_amount(crates, present);
        let order = TakeArc::new(orders).list_of(1).named("order");
        let bottle = b
            .transition("Bottle", (order,), (), |_: Vec<Lent<u32>>| ())
            .amount_arc(crates.inhibit_from(4).named("full"))
            .batch()
            .id();
        let held = held_back(&built(b), bottle);
        assert_eq!(held.is_some(), told, "{held:?}");
    }
}

/// `Bottle` takes 2 a time of 10, and `Taste` reads 5 until it is launched.
fn tasting(least: u32) -> (Net, TransitionId, TransitionId) {
    let mut b = NetBuilder::new();
    let vat = syrup!(b, 10);
    let bottle = bottle(&mut b)
        .amount_arc(vat.take(2).named("syrup"))
        .batch_at_least(least)
        .id();
    let taste = moves(&mut b, "Taste")
        .amount_arc(vat.read(5).named("gauge"))
        .waits_for_launch()
        .id();
    let mut net = built(b);
    net.fire(taste).unwrap();
    (net, bottle, taste)
}

#[test]
fn a_batch_whose_least_fits_but_for_what_others_read_waits() {
    let (mut net, bottle, taste) = tasting(3);
    assert_eq!(degree(&net, bottle), (true, 0));
    assert_eq!(held_back(&net, bottle), None);
    let refused = net.fire(bottle).unwrap_err();
    let NetError::AmountBeingRead {
        amount, reading, ..
    } = &refused
    else {
        panic!("another refusal: {refused}");
    };
    let figures = (*amount, *reading);
    assert_eq!(figures, (AnyAmount::Whole(6), AnyAmount::Whole(5)));
    net.launch(taste, Value::None).unwrap();
    assert_eq!(fire(&mut net, bottle), Some(5));

    let (mut net, bottle, _) = tasting(1);
    let times = fire(&mut net, bottle);
    assert_eq!(times, Some(2), "it takes what may be taken now");
}

#[test]
fn its_delay_counts_from_when_its_least_first_fits() {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(eight()));
    b.exposed();
    let vat = syrup!(b, 4);
    let bottle = bottle(&mut b)
        .amount_arc(vat.take(1).named("syrup"))
        .batch_at_least(6)
        .timing(Timing::after(secs(5)))
        .id();
    let mut net = built(b);
    net.advance_by(secs(10)).unwrap();
    let status = net.transition_status(bottle).unwrap();
    assert_eq!((status.enabled_since, status.due), (None, None));
    net.add_amount(vat, 2).unwrap();
    let status = net.transition_status(bottle).unwrap();
    assert!(status.enabled && !status.firable);
    assert_eq!(status.due, Some(eight() + secs(15)));
}

// ----- its size -------------------------------------------------------------------

/// The work of a firing does not grow with its times, or this would not end.
#[test]
fn a_large_batch_is_fired_as_a_small_one_is() {
    macro_rules! moved {
        ($present:expr, [$one:expr, $two:expr, $room:expr]) => {{
            let mut b = NetBuilder::new();
            let vat = syrup!(b, $present);
            let crates = b.quantitative_place("Crates");
            b.capacity(crates, $room);
            let bottle = bottle(&mut b)
                .amount_arc(vat.take($one).named("syrup"))
                .amount_arc(crates.put($two).named("crate"))
                .id();
            let mut net = built(b);
            (fire(&mut net, bottle), net.level(crates).amount)
        }};
    }
    for present in [10_u32, 1_000_000, 1_000_000_000] {
        let times = Some(u64::from(present));
        let whole = moved!(i64::from(present), [1, 2, 1_i64 << 40]);
        assert_eq!(whole, (times, 2 * i64::from(present)));
        let real = moved!(f64::from(present), [1.0, 2.0, 1e10]);
        assert_eq!(real, (times, 2.0 * f64::from(present)));
    }
}
