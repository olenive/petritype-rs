//! A firing reads a fixed amount of a quantitative place and holds it until it
//! ends, surveys what is there and holds nothing, and is inhibited by an
//! amount: `read(5)`, `survey()` and `inhibit_from(5)` on the place's handle.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use petritype::control::Value;
use petritype::drivers::{self, Limits, Mode};
use petritype::{
    Amount, AmountArc, AnyAmount, Clock, Firing, FiringId, FixedAmountArc, Guard, HolderState,
    InhibitorArc, Lent, Level, NamedArc, Net, NetBuilder, NetError, NotEnabledReason, Priority,
    ReadArc, TakeArc, Timing, TokenUse, TransitionBuilder, TransitionId, Waiting,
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

fn blocked() -> Result<(), std::io::Error> {
    Err(std::io::Error::other("the gauge is broken"))
}

/// A transition whose function does nothing, inline.
fn moves<'b>(b: &'b mut NetBuilder, name: &str) -> TransitionBuilder<'b> {
    let mut transition = b.transition(name, (), (), || ());
    transition.inline();
    transition
}

/// One whose firings wait for their launch, up to 20 at once.
fn waits<'b>(b: &'b mut NetBuilder, name: &str) -> TransitionBuilder<'b> {
    let mut transition = moves(b, name);
    transition.waits_for_launch().auto_concurrency(20);
    transition
}

/// Whether it is enabled, its enabling degree, and whether it waits for a
/// free token.
fn enabling(net: &Net, transition: TransitionId) -> (bool, u32, bool) {
    let status = net.transition_status(transition).expect("its status");
    assert_eq!(status, all_statuses(net, transition));
    (
        status.enabled,
        status.enabling_degree,
        status.waiting_for_free_token,
    )
}

/// Its status among those of every transition, which one status agrees with.
fn all_statuses(net: &Net, transition: TransitionId) -> petritype::TransitionStatus {
    let mut every = net.transitions().zip(net.transition_statuses());
    let found = every.find(|((id, _), _)| *id == transition);
    found.expect("listed").1
}

const WAITING: (bool, u32, bool) = (true, 0, true);
const NOT_ENABLED: (bool, u32, bool) = (false, 0, false);

fn enabled(net: &Net, transition: TransitionId) -> bool {
    enabling(net, transition).0
}

fn fire(net: &mut Net, transition: TransitionId) -> Firing {
    let fired = net.fire(transition).expect("it can launch");
    fired.expect("a named fire launches or is refused")
}

fn launch(net: &mut Net, firing: FiringId) {
    net.launch(firing, Value::None).expect("it is reserved");
}

/// It has no binding, and no limit is said to hold it back.
fn no_binding(net: &mut Net, transition: TransitionId) {
    assert_eq!(enabling(net, transition), NOT_ENABLED);
    let status = net.transition_status(transition).unwrap();
    assert_eq!(status.held_back, None);
    let refused = net.fire(transition).unwrap_err();
    assert!(
        matches!(&refused, NetError::NotEnabled { reason, .. }
            if **reason == NotEnabledReason::NoBinding),
        "{refused}"
    );
}

/// The refusal to fire a transition that waits for a read.
#[derive(Debug, PartialEq)]
struct BeingRead {
    amount: AnyAmount,
    present: AnyAmount,
    reading: AnyAmount,
    reader: Option<(TransitionId, String)>,
    firing: Option<FiringId>,
    transition: Option<(TransitionId, String)>,
}

fn being_read(refused: &NetError) -> BeingRead {
    let NetError::AmountBeingRead {
        amount,
        present,
        reading,
        read_by,
        ..
    } = refused
    else {
        panic!("another refusal: {refused}")
    };
    let owned = |named: &Option<(TransitionId, Box<str>)>| {
        let (id, name) = named.as_ref()?;
        Some((*id, name.to_string()))
    };
    BeingRead {
        amount: *amount,
        present: *present,
        reading: *reading,
        reader: owned(&read_by.reader),
        firing: read_by.firing,
        transition: owned(&read_by.transition),
    }
}

// ----- a read ---------------------------------------------------------------------

/// Whether one arc, `$arc` of `Vat`, is met where that holds `$present` with
/// the limits `$limit`; a firing of it leaves the number as it is.
macro_rules! met {
    ($number:ty, |$vat:ident| $arc:expr, $present:expr $(, $limit:ident: $value:expr)*) => {{
        let mut b = NetBuilder::new();
        let $vat = b.quantitative_place::<$number>("Vat");
        b.seed_amount($vat, $present);
        $(b.$limit($vat, $value);)*
        let look = moves(&mut b, "Look").amount_arc($arc.named("gauge")).id();
        let mut net = b.build().unwrap();
        let met = enabled(&net, look);
        if met {
            assert_eq!(enabling(&net, look), (true, 1, false));
            fire(&mut net, look);
        } else {
            no_binding(&mut net, look);
        }
        let level = net.level($vat);
        assert_eq!((level.amount, level.out, level.reading), ($present, Default::default(), None));
        met
    }};
}

#[test]
fn a_read_enables_while_at_least_its_amount_is_present_whatever_the_minimum() {
    assert!(met!(i64, |vat| vat.read(5), 5));
    assert!(!met!(i64, |vat| vat.read(5), 4));
    assert!(met!(i64, |vat| vat.read(5), 5, minimum: 4));
    assert!(met!(i64, |vat| vat.read(5), 5, minimum: 9));
    assert!(met!(f64, |vat| vat.read(0.3), 0.3));
    assert!(met!(f64, |vat| vat.read(0.300_000_000_000_000_04), 0.3));
    assert!(!met!(f64, |vat| vat.read(0.300_000_001), 0.3));
    assert!(met!(f64, |vat| vat.read(0.3), 0.299_999_999_999_999_93, absolute_tolerance: 0.01));
    assert!(met!(f64, |vat| vat.read(0.75), 0.5, absolute_tolerance: 0.25));
    assert!(!met!(f64, |vat| vat.read(0.75), 0.499_999, absolute_tolerance: 0.25));
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Ends {
    Lands,
    Fails,
    Cancelled,
}

macro_rules! a_read_ends {
    ($number:ty, $ends:expr) => {{
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<$number>("Vat");
        b.seed_amount(vat, 7 as $number);
        b.minimum(vat, 1 as $number);
        let fails = $ends == Ends::Fails;
        let look = b
            .transition(
                "Look",
                (),
                (),
                move || if fails { blocked() } else { Ok(()) },
            )
            .amount_arc(vat.read(5 as $number).named("gauge"))
            .waits_for_launch()
            .inline()
            .id();
        let pour = moves(&mut b, "Pour")
            .amount_arc(vat.take(3 as $number).named("taken"))
            .id();
        let mut net = b.build().unwrap();
        let reader = fire(&mut net, look).id();
        let level = net.level(vat);
        assert_eq!(
            (level.amount, level.out, level.reading, level.available),
            (7 as $number, 0 as $number, Some(5 as $number), 2 as $number)
        );
        assert_eq!(enabling(&net, pour), WAITING);
        if $ends == Ends::Cancelled {
            net.cancel(reader).unwrap();
        } else {
            launch(&mut net, reader);
        }
        let level = net.level(vat);
        assert_eq!(
            (level.amount, level.reading, level.available),
            (7 as $number, None, 6 as $number)
        );
        assert_eq!(enabling(&net, pour), (true, 1, false));
        fire(&mut net, pour);
        assert_eq!(net.level(vat).amount, 4 as $number);
    }};
}

#[test]
fn a_read_is_held_from_the_firing_s_first_moment_until_it_ends() {
    for ends in [Ends::Lands, Ends::Fails, Ends::Cancelled] {
        a_read_ends!(i64, ends);
        a_read_ends!(f64, ends);
    }
}

#[test]
fn a_read_that_ends_leaves_a_number_near_a_limit_as_it_is() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    b.seed_amount(vat, 1.875);
    b.capacity(vat, 2.0);
    b.absolute_tolerance(vat, 0.25);
    let look = waits(&mut b, "Look")
        .amount_arc(vat.read(1.0).named("gauge"))
        .id();
    let mut net = b.build().unwrap();
    let reader = fire(&mut net, look).id();
    assert_eq!(net.level(vat).reading, Some(1.0));
    launch(&mut net, reader);
    assert_eq!(net.level(vat).amount, 1.875);
}

#[test]
fn reads_are_shared_and_the_largest_is_held_and_not_the_sum() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 6);
    let low = waits(&mut b, "Low")
        .amount_arc(vat.read(2).named("gauge"))
        .id();
    let high = waits(&mut b, "High")
        .amount_arc(vat.read(5).named("gauge"))
        .id();
    let pour = moves(&mut b, "Pour")
        .amount_arc(vat.take(1).named("taken"))
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(enabling(&net, high).1, 20, "every firing reads the same");
    let low = fire(&mut net, low).id();
    let highs = [fire(&mut net, high).id(), fire(&mut net, high).id()];
    assert_eq!(net.level(vat).reading, Some(5));
    fire(&mut net, pour);
    assert_eq!(enabling(&net, pour), WAITING);
    launch(&mut net, highs[1]);
    assert_eq!(enabling(&net, pour), WAITING, "the other still reads 5");
    launch(&mut net, highs[0]);
    assert_eq!(net.level(vat).reading, Some(2));
    assert_eq!(enabling(&net, pour), (true, 1, false));
    launch(&mut net, low);
    assert_eq!(net.level(vat).reading, None);
}

#[test]
fn every_try_keeps_what_a_firing_reads_while_others_wait() {
    let tried: Arc<Mutex<Vec<AmountArc<i64>>>> = Arc::default();
    let noted = Arc::clone(&tried);
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    b.exposed();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 7);
    let pour = waits(&mut b, "Pour")
        .amount_arc(vat.take(3).named("taken"))
        .id();
    let look = b
        .transition(
            "Look",
            (Amount::<i64>::named("gauge"),),
            (),
            move |gauge: AmountArc<i64>| {
                let mut tried = noted.lock().unwrap();
                tried.push(gauge);
                if tried.len() < 3 { blocked() } else { Ok(()) }
            },
        )
        .amount_arc(vat.read(5).named("gauge"))
        .tries(3)
        .wait_between_tries(Timing::after(secs(9)))
        .inline()
        .id();
    let mut net = b.build().unwrap();
    fire(&mut net, look);
    assert_eq!(
        enabling(&net, pour),
        WAITING,
        "between tries it still reads"
    );
    net.add_amount(vat, 10).unwrap();
    assert_eq!(
        enabling(&net, pour),
        (true, 4, false),
        "17, and 5 are to stay"
    );
    for later in [9, 18] {
        assert_eq!(net.level(vat).reading, Some(5));
        net.advance_to(nine() + secs(later)).unwrap();
        net.catch_up().unwrap();
    }
    let level = Level::of(7).reading(5).build().unwrap();
    let first = AmountArc {
        arc_amount: Some(5),
        level,
        at_least: 0,
        at_most: None,
    };
    assert_eq!(
        *tried.lock().unwrap(),
        [first; 3],
        "the level of the first moment"
    );
    assert_eq!(net.level(vat).reading, None);
}

#[test]
fn what_an_abandoned_function_s_firing_read_is_free_at_once() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 5);
    let pour = moves(&mut b, "Pour")
        .amount_arc(vat.take(3).named("taken"))
        .id();
    let look = b
        .transition("Look", (), (), move || held.pass())
        .amount_arc(vat.read(5).named("gauge"))
        .id();
    let mut net = b.build().unwrap();
    fire(&mut net, look);
    assert_eq!(enabling(&net, pour), WAITING);
    net.cancel_in_flight();
    assert_eq!(net.abandoned().len(), 1, "it runs on");
    assert_eq!(
        enabling(&net, pour),
        (true, 1, false),
        "a function is handed numbers, which are copies"
    );
    gate.open();
    while !net.abandoned().is_empty() {
        net.catch_up().unwrap();
        std::thread::yield_now();
    }
}

#[test]
fn a_take_and_a_read_of_one_transition_at_one_place_add_up() {
    for (present, enables) in [(8, true), (7, false)] {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<i64>("Vat");
        b.seed_amount(vat, present);
        b.minimum(vat, 1);
        let taste = waits(&mut b, "Taste")
            .amount_arc(vat.take(3).named("taken"))
            .amount_arc(vat.read(5).named("gauge"))
            .id();
        let mut net = b.build().unwrap();
        assert_eq!(enabled(&net, taste), enables);
        if !enables {
            no_binding(&mut net, taste);
        }
    }
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 7);
    b.minimum(vat, 6);
    let taste = moves(&mut b, "Taste")
        .amount_arc(vat.take(1).named("taken"))
        .amount_arc(vat.read(5).named("gauge"))
        .id();
    let mut net = b.build().unwrap();
    fire(&mut net, taste);
    assert_eq!(
        net.level(vat).amount,
        6,
        "the minimum is left where it is the larger"
    );
}

// ----- a take that waits for a read -----------------------------------------------

#[test]
fn a_take_that_fits_but_for_a_read_waits_and_launches_when_the_read_ends() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 6);
    let low = waits(&mut b, "Low")
        .amount_arc(vat.read(2).named("gauge"))
        .id();
    let high = waits(&mut b, "High")
        .amount_arc(vat.read(5).named("gauge"))
        .id();
    let pour = moves(&mut b, "Pour")
        .amount_arc(vat.take(3).named("taken"))
        .auto_concurrency(9)
        .id();
    let mut net = b.build().unwrap();
    let first = fire(&mut net, low).id();
    let second = fire(&mut net, high).id();
    let third = fire(&mut net, high).id();
    assert_eq!(enabling(&net, pour), WAITING);
    let status = net.transition_status(pour).unwrap();
    assert_eq!((status.held_back, status.firable), (None, true));

    let refused = net.fire(pour).unwrap_err();
    assert_eq!(
        being_read(&refused),
        BeingRead {
            amount: AnyAmount::Whole(3),
            present: AnyAmount::Whole(6),
            reading: AnyAmount::Whole(5),
            reader: Some((high, "High".to_owned())),
            firing: Some(second),
            transition: Some((pour, "Pour".to_owned())),
        },
        "the firing that reads most, the lowest id of several"
    );
    assert_eq!(
        refused.message_naming(None, None),
        format!(
            "transition \"Pour\" waits for a read to end: firing {second} of transition \"High\" \
             reads 5 of the 6 that place \"Vat\" holds, until it lands, so 1 may be taken and not \
             the 3 of input arc \"taken\". Fire it again once that firing has landed"
        )
    );
    assert_eq!(net.level(vat).amount, 6);
    for firing in [first, second] {
        launch(&mut net, firing);
        assert_eq!(enabling(&net, pour), WAITING);
    }
    launch(&mut net, third);
    assert_eq!(enabling(&net, pour), (true, 2, false));
    fire(&mut net, pour);
    assert_eq!(net.level(vat).amount, 3);
}

#[test]
fn a_net_says_that_it_waits_for_an_amount_being_read() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 6);
    let pour = moves(&mut b, "Pour")
        .amount_arc(vat.take(3).named("taken"))
        .id();
    let look = b
        .transition("Look", (), (), move || held.pass())
        .amount_arc(vat.read(5).named("gauge"))
        .id();
    let mut net = b.build().unwrap();
    let reading = fire(&mut net, look);
    let firing = reading.id();
    let Some(Waiting::FreeToken(free)) = net.waiting() else {
        panic!("it waits for something else: {:?}", net.waiting())
    };
    assert_eq!(
        free.words,
        format!(
            "transition \"Pour\" waits for a read to end: firing {firing} of transition \"Look\" \
             reads 5 of the 6 that place \"Vat\" holds, until it lands, so 1 may be taken and not \
             the 3 of input arc \"taken\". Fire it again once that firing has landed"
        )
    );
    assert_eq!((free.transition, free.path.len()), (pour, 0));
    assert_eq!((&free.token, free.token_use), (&None, TokenUse::Take));
    let amount = free.amount.expect("the amount it would take");
    assert_eq!(
        (amount.place, &*amount.name, amount.subnet, amount.amount),
        (vat.id(), "Vat", None, AnyAmount::Whole(3))
    );
    let holder = free.holder.expect("the firing that reads");
    assert_eq!(
        (holder.firing, holder.transition, &*holder.name),
        (firing, look, "Look")
    );
    assert_eq!(
        (holder.path, holder.state, holder.cancel_asked),
        (Some(Vec::new()), HolderState::Reads, false)
    );
    gate.open();
    net.wait(&[reading]).unwrap();
    fire(&mut net, pour);
    fire(&mut net, pour);
    assert_eq!(
        net.level(vat).amount,
        0,
        "once the read ended both takes went"
    );
}

/// A net inside is told with the way to it, where a deep step would enter it.
#[test]
fn a_net_inside_that_waits_for_an_amount_being_read_is_told_where_it_is() {
    let gate = Gate::new();
    let held = gate.clone();
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 6);
    moves(&mut b, "Pour").amount_arc(vat.take(3).named("taken"));
    b.transition("Look", (), (), move || held.pass())
        .amount_arc(vat.read(5).named("gauge"));
    let cellar = b.build().unwrap();
    let mut b = NetBuilder::new();
    let seat = b.subnet_place("Cellar", cellar);
    let mut net = b.build().unwrap();
    let reading = net.subnet_scope(seat.id(), |cellar| {
        let look = cellar.transition_named("Look").unwrap();
        fire(cellar, look)
    });
    let Some(Waiting::FreeToken(free)) = net.waiting() else {
        panic!("it waits for something else: {:?}", net.waiting())
    };
    assert_eq!(free.path.len(), 1);
    let holder = free.holder.expect("the firing that reads");
    assert_eq!(holder.path, Some(free.path.clone()));
    assert!(
        free.words.contains("waits for a read to end"),
        "{}",
        free.words
    );
    assert!(
        free.words
            .ends_with("(in the net of the subnet place \"Cellar\")"),
        "{}",
        free.words
    );
    gate.open();
    net.subnet_scope(seat.id(), |cellar| cellar.wait(&[reading.unwrap()]))
        .unwrap()
        .unwrap();
}

#[test]
fn a_take_that_only_rounding_stands_between_and_a_read_waits_for_nothing() {
    for (takes, waiting) in [(0.2, false), (0.2001, true)] {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<f64>("Vat");
        b.seed_amount(vat, 0.3);
        let look = waits(&mut b, "Look")
            .amount_arc(vat.read(0.1).named("gauge"))
            .id();
        let pour = moves(&mut b, "Pour")
            .amount_arc(vat.take(takes).named("taken"))
            .id();
        let mut net = b.build().unwrap();
        fire(&mut net, look);
        assert!(net.level(vat).available < 0.2);
        assert_eq!(enabling(&net, pour) == WAITING, waiting);
        if waiting {
            let words = net.fire(pour).unwrap_err().to_string();
            let ends = "so 0.19999999999999998 may be taken and not the 0.2001 of input arc \
                        \"taken\". Fire it again once that firing has landed";
            assert!(words.ends_with(ends), "{words}");
        } else {
            fire(&mut net, pour);
            assert_eq!(net.level(vat).amount, 0.3 - 0.2);
        }
    }
}

struct Held {
    net: Net,
    pour: TransitionId,
}

/// `Vat` holds 6 and keeps `minimum`, and a firing reads 5; `declare` makes
/// `Pour`, which is given the arc that takes 3.
fn beside_a_read(
    minimum: i64,
    declare: impl FnOnce(&mut NetBuilder, NamedArc<FixedAmountArc<i64>>) -> TransitionId,
) -> Held {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 6);
    b.minimum(vat, minimum);
    let look = waits(&mut b, "Look")
        .amount_arc(vat.read(5).named("gauge"))
        .id();
    let pour = declare(&mut b, vat.take(3).named("taken"));
    let mut net = b.build().unwrap();
    fire(&mut net, look);
    assert_eq!(net.level(vat).reading, Some(5));
    Held { net, pour }
}

#[test]
fn a_waiting_take_that_a_minimum_a_room_or_a_missing_token_holds_back_too_is_not_enabled() {
    let full = beside_a_read(0, |b, taken| {
        let tank = b.quantitative_place::<i64>("Tank");
        b.seed_amount(tank, 4);
        b.capacity(tank, 5);
        moves(b, "Pour")
            .amount_arc(taken)
            .amount_arc(tank.put(2).named("mix"))
            .id()
    });
    assert_eq!(enabling(&full.net, full.pour), NOT_ENABLED);
    let status = full.net.transition_status(full.pour).unwrap();
    assert!(
        matches!(&status.held_back, Some(NotEnabledReason::NoRoomForAmount { arc, .. })
            if arc == "mix"),
        "{:?}",
        status.held_back
    );
    let mut short = beside_a_read(0, |b, taken| {
        let slips = b.place::<u32>("Slips");
        let slip = (TakeArc::new(slips).named("slip"),);
        b.transition("Pour", slip, (), |_: Lent<u32>| ())
            .amount_arc(taken)
            .inline()
            .id()
    });
    no_binding(&mut short.net, short.pour);
    let low = beside_a_read(4, |b, taken| moves(b, "Pour").amount_arc(taken).id());
    assert_eq!(enabling(&low.net, low.pour), NOT_ENABLED);
}

#[test]
fn a_token_in_use_is_named_before_an_amount_being_read() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 6);
    let slips = b.place::<u32>("Slips");
    b.seed(slips, [1]);
    let slip = (ReadArc::new(slips).named("slip"),);
    let look = b
        .transition("Look", slip, (), |_: &u32| ())
        .amount_arc(vat.read(5).named("gauge"))
        .waits_for_launch()
        .inline()
        .id();
    let slip = (TakeArc::new(slips).named("slip"),);
    let pour = b
        .transition("Pour", slip, (), |_: Lent<u32>| ())
        .amount_arc(vat.take(3).named("taken"))
        .inline()
        .id();
    let mut net = b.build().unwrap();
    fire(&mut net, look);
    assert_eq!(net.level(vat).reading, Some(5));
    assert_eq!(enabling(&net, pour), WAITING);
    let refused = net.fire(pour).unwrap_err();
    assert!(
        matches!(refused, NetError::TokensBeingRead { .. }),
        "{refused}"
    );
}

#[test]
fn a_waiting_take_s_delay_counts_and_it_holds_lower_priorities_back() {
    let mut b = NetBuilder::new();
    b.clock(Clock::simulated(nine()));
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 6);
    let look = waits(&mut b, "Look")
        .amount_arc(vat.read(5).named("gauge"))
        .id();
    let pour = moves(&mut b, "Pour")
        .amount_arc(vat.take(3).named("taken"))
        .timing(Timing::after(secs(300)))
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(net.next_due(), Some(nine() + secs(300)));
    net.advance_to(nine() + secs(100)).unwrap();
    fire(&mut net, look);
    assert_eq!(enabling(&net, pour), WAITING);
    assert_eq!(
        net.next_due(),
        Some(nine() + secs(300)),
        "it is not begun again"
    );

    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 6);
    let slips = b.place::<u32>("Slips");
    b.seed(slips, [1]);
    let look = waits(&mut b, "Look")
        .amount_arc(vat.read(5).named("gauge"))
        .priority(9.0)
        .id();
    moves(&mut b, "Pour")
        .amount_arc(vat.take(3).named("taken"))
        .priority(5.0);
    let slip = (TakeArc::new(slips).named("slip"),);
    let bin = b
        .transition("Bin", slip, (), |_: Lent<u32>| ())
        .inline()
        .id();
    let mut net = b.build().unwrap();
    fire(&mut net, look);
    assert_eq!(net.level(vat).reading, Some(5));
    let status = net.transition_status(bin).unwrap();
    assert!(status.outranked_by.is_some());
}

#[test]
fn a_further_firing_of_the_enabling_degree_leaves_what_the_earlier_ones_read() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 10);
    let taste = moves(&mut b, "Taste")
        .amount_arc(vat.take(2).named("taken"))
        .amount_arc(vat.read(5).named("gauge"))
        .auto_concurrency(9)
        .id();
    let net = b.build().unwrap();
    assert_eq!(
        enabling(&net, taste),
        (true, 2, false),
        "they leave 8 and 6, and a third would leave 4"
    );

    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 1);
    b.capacity(vat, 6);
    let fill = moves(&mut b, "Fill")
        .amount_arc(vat.read(1).named("gauge"))
        .amount_arc(vat.put(2).named("new"))
        .auto_concurrency(9)
        .id();
    let net = b.build().unwrap();
    assert_eq!(
        enabling(&net, fill),
        (true, 2, false),
        "and what each puts is counted too"
    );
}

/// As many firings as auto-concurrency lets may read, and they are not
/// counted one by one.
#[test]
fn a_transition_that_only_reads_has_the_degree_its_auto_concurrency_leaves() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 6);
    let look = moves(&mut b, "Look")
        .amount_arc(vat.read(5).named("gauge"))
        .amount_arc(vat.survey().named("rest"))
        .amount_arc(vat.inhibit_from(7).named("full"))
        .auto_concurrency(u32::MAX)
        .id();
    let net = b.build().unwrap();
    assert_eq!(enabling(&net, look), (true, u32::MAX, false));
}

/// Tokens a firing takes beside what it reads still count each firing.
#[test]
fn a_firing_that_reads_an_amount_and_takes_a_token_counts_its_tokens() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 6);
    let slips = b.place::<u32>("Slips");
    b.seed(slips, [1, 2, 3]);
    let slip = (TakeArc::new(slips).named("slip"),);
    let look = b
        .transition("Look", slip, (), |_: Lent<u32>| ())
        .amount_arc(vat.read(5).named("gauge"))
        .auto_concurrency(9)
        .waits_for_launch()
        .inline()
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(enabling(&net, look), (true, 3, false));
    fire(&mut net, look);
    assert_eq!(enabling(&net, look), (true, 2, false));
    assert_eq!(net.level(vat).reading, Some(5));
}

// ----- a survey -------------------------------------------------------------------

macro_rules! a_survey_hands {
    ($number:ty) => {{
        type Handed = Arc<Mutex<Vec<($number, $number, $number)>>>;
        let handed: Handed = Arc::default();
        let noted = Arc::clone(&handed);
        let n = |whole: i64| whole as $number;
        let mut b = NetBuilder::new();
        b.exposed();
        let vat = b.quantitative_place::<$number>("Vat");
        b.seed_amount(vat, n(10));
        let asks = ["taken", "gauge", "rest"].map(Amount::<$number>::named);
        let [taken, gauge, rest] = asks;
        let taste = b
            .transition(
                "Taste",
                (taken, gauge, rest),
                (),
                move |taken: AmountArc<$number>,
                      gauge: AmountArc<$number>,
                      rest: AmountArc<$number>| {
                    assert_eq!((taken.level, gauge.level), (gauge.level, rest.level));
                    let numbers = (
                        taken.arc_amount.unwrap(),
                        gauge.arc_amount.unwrap(),
                        rest.arc_amount.unwrap(),
                    );
                    noted.lock().unwrap().push(numbers);
                },
            )
            .amount_arc(vat.take(n(2)).named("taken"))
            .amount_arc(vat.read(n(5)).named("gauge"))
            .amount_arc(vat.survey().named("rest"))
            .waits_for_launch()
            .auto_concurrency(20)
            .inline()
            .id();
        let look = waits(&mut b, "Look")
            .amount_arc(vat.survey().named("rest"))
            .id();
        let pour = moves(&mut b, "Pour")
            .amount_arc(vat.take(n(3)).named("taken"))
            .id();
        let mut net = b.build().unwrap();
        let firings = [fire(&mut net, taste).id(), fire(&mut net, taste).id()];
        for firing in firings {
            launch(&mut net, firing);
        }
        assert_eq!(
            *handed.lock().unwrap(),
            [(n(2), n(5), n(3)), (n(2), n(5), n(1))],
            "as each firing's first moment left it"
        );
        for _ in 0..3 {
            fire(&mut net, look);
        }
        let level = net.level(vat);
        assert_eq!((level.amount, level.out, level.reading), (n(6), n(0), None));
        assert_eq!(enabling(&net, pour), (true, 1, false));
        net.set_amount(vat, n(4))
            .expect("a survey refuses no write");
    }};
}

#[test]
fn a_survey_hands_what_the_firing_s_own_take_and_read_leave_and_holds_nothing() {
    a_survey_hands!(i64);
    a_survey_hands!(f64);
}

#[test]
fn a_survey_enables_while_it_hands_at_least_its_least() {
    assert!(met!(i64, |vat| vat.survey().at_least(3), 3));
    assert!(!met!(i64, |vat| vat.survey().at_least(3), 2));
    assert!(met!(i64, |vat| vat.survey(), 0));
    assert!(met!(i64, |vat| vat.survey().at_least(0), 0));
    assert!(met!(i64, |vat| vat.survey(), -500, minimum: -500));
    assert!(!met!(i64, |vat| vat.survey().at_least(0), -500, minimum: -500));
    assert!(met!(i64, |vat| vat.survey().at_least(-500), -500, minimum: -500));
    assert!(met!(
        f64,
        |vat| vat.survey().at_least(0.300_000_000_000_000_04),
        0.3
    ));
    assert!(!met!(f64, |vat| vat.survey().at_least(0.300_000_001), 0.3));
    assert!(met!(f64, |vat| vat.survey().at_least(0.75), 0.5, absolute_tolerance: 0.25));
    assert!(!met!(f64, |vat| vat.survey().at_least(0.75), 0.499_999, absolute_tolerance: 0.25));
}

#[test]
fn a_survey_s_least_counts_what_the_firing_s_own_arcs_leave() {
    for (at_least, enables) in [(1, true), (2, false)] {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<i64>("Vat");
        b.seed_amount(vat, 8);
        let taste = moves(&mut b, "Taste")
            .amount_arc(vat.take(2).named("taken"))
            .amount_arc(vat.read(5).named("gauge"))
            .amount_arc(vat.survey().at_least(at_least).named("rest"))
            .id();
        let net = b.build().unwrap();
        assert_eq!(enabled(&net, taste), enables);
    }
}

#[test]
fn a_balance_below_0_is_surveyed_once_a_take_has_gone() {
    let handed: Arc<Mutex<Vec<i64>>> = Arc::default();
    let bank = |amount: i64| {
        let noted = Arc::clone(&handed);
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<i64>("Vat");
        b.seed_amount(vat, 100);
        b.minimum(vat, -500);
        let pay = b
            .transition(
                "Pay",
                (Amount::<i64>::named("rest"),),
                (),
                move |rest: AmountArc<i64>| noted.lock().unwrap().push(rest.arc_amount.unwrap()),
            )
            .amount_arc(vat.take(amount).named("taken"))
            .amount_arc(vat.survey().named("rest"))
            .inline()
            .id();
        (b.build().unwrap(), pay)
    };
    let (mut net, pay) = bank(600);
    fire(&mut net, pay);
    assert_eq!(*handed.lock().unwrap(), [-500]);
    let (net, pay) = bank(601);
    let held_back = net.transition_status(pay).unwrap().held_back;
    let Some(NotEnabledReason::AmountKeepsMinimum {
        asked, had, also, ..
    }) = held_back
    else {
        panic!("another reason: {held_back:?}")
    };
    assert_eq!(
        (asked, had, also.len()),
        (AnyAmount::Whole(601), AnyAmount::Whole(600), 0)
    );
}

// ----- an inhibitor ---------------------------------------------------------------

#[test]
fn an_inhibitor_enables_while_less_than_its_amount_is_present() {
    assert!(met!(i64, |vat| vat.inhibit_from(1), 0));
    assert!(!met!(i64, |vat| vat.inhibit_from(1), 1));
    assert!(met!(i64, |vat| vat.inhibit_from(4), 3));
    assert!(!met!(i64, |vat| vat.inhibit_from(4), 4));
    assert!(met!(i64, |vat| vat.inhibit_from(1), -3, minimum: -5));
    assert!(met!(f64, |vat| vat.inhibit_from(1.5), 1.499_999_99));
    assert!(!met!(
        f64,
        |vat| vat.inhibit_from(1.5),
        1.499_999_999_999_999_8
    ));
    assert!(!met!(f64, |vat| vat.inhibit_from(1.5), 1.5));
    assert!(!met!(f64, |vat| vat.inhibit_from(1.5), 1.25, absolute_tolerance: 0.25));
    assert!(met!(f64, |vat| vat.inhibit_from(1.5), 1.249_999, absolute_tolerance: 0.25));
}

#[test]
fn an_inhibitor_is_asked_again_once_the_number_changes() {
    let mut b = NetBuilder::new();
    b.exposed();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 1);
    let pour = moves(&mut b, "Pour")
        .amount_arc(vat.take(1).named("taken"))
        .id();
    let fill = moves(&mut b, "Fill")
        .amount_arc(vat.inhibit_from(1).named("full"))
        .id();
    let mut net = b.build().unwrap();
    assert!(!enabled(&net, fill));
    fire(&mut net, pour);
    assert!(enabled(&net, fill));
    net.add_amount(vat, 1).unwrap();
    assert!(!enabled(&net, fill));
}

#[test]
fn an_inhibitor_counts_what_is_read_or_would_be_taken_and_not_what_is_out() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    b.seed_amount(vat, 2.4);
    let pour = waits(&mut b, "Pour")
        .amount_arc(vat.take(1.0).named("taken"))
        .id();
    let look = waits(&mut b, "Look")
        .amount_arc(vat.read(1.0).named("gauge"))
        .id();
    let fill = moves(&mut b, "Fill")
        .amount_arc(vat.inhibit_from(1.5).named("full"))
        .id();
    let swap = moves(&mut b, "Swap")
        .amount_arc(vat.take(1.0).named("taken"))
        .amount_arc(vat.inhibit_from(1.4).named("full"))
        .id();
    let mut net = b.build().unwrap();
    no_binding(&mut net, fill);
    let out = fire(&mut net, pour).id();
    assert_eq!(net.level(vat).amount, 1.4);
    assert!(enabled(&net, fill));
    fire(&mut net, look);
    assert!(enabled(&net, fill));
    assert!(
        !enabled(&net, swap),
        "what its own firing would take is still there before it"
    );
    net.cancel(out).unwrap();
    assert!(!enabled(&net, fill));
}

/// An inhibitor arc of tokens beside one of an amount: each is judged.
#[test]
fn an_inhibitor_of_tokens_and_one_of_an_amount_are_both_met_or_it_has_no_binding() {
    for (alarms_there, present, enables) in [(0, 0, true), (1, 0, false), (0, 4, false)] {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<i64>("Vat");
        b.seed_amount(vat, present);
        let alarms = b.place::<u32>("Alarms");
        b.seed(alarms, (0..alarms_there).collect::<Vec<u32>>());
        let fill = moves(&mut b, "Fill")
            .inhibitor(InhibitorArc::new(alarms).named("no_alarm"))
            .amount_arc(vat.inhibit_from(4).named("full"))
            .id();
        let mut net = b.build().unwrap();
        assert_eq!(enabled(&net, fill), enables);
        if !enables {
            no_binding(&mut net, fill);
        }
    }
}

// ----- the rules' own example -----------------------------------------------------

struct Cellar {
    net: Net,
    wine: petritype::QuantityRef<i64>,
    taste: TransitionId,
    pour: TransitionId,
    restock: TransitionId,
    handed: Arc<Mutex<Vec<i64>>>,
}

fn cellar() -> Cellar {
    let handed: Arc<Mutex<Vec<i64>>> = Arc::default();
    let noted = Arc::clone(&handed);
    let mut b = NetBuilder::new();
    b.exposed();
    let wine = b.quantitative_place::<i64>("Wine");
    b.seed_amount(wine, 10);
    b.minimum(wine, 1);
    let taste = b
        .transition(
            "Taste",
            (Amount::<i64>::named("rest"),),
            (),
            move |rest: AmountArc<i64>| noted.lock().unwrap().push(rest.arc_amount.unwrap()),
        )
        .amount_arc(wine.take(2).named("taken"))
        .amount_arc(wine.read(5).named("gauge"))
        .amount_arc(wine.survey().at_least(1).named("rest"))
        .waits_for_launch()
        .auto_concurrency(3)
        .inline()
        .id();
    let pour = moves(&mut b, "Pour")
        .amount_arc(wine.take(3).named("taken"))
        .id();
    let restock = moves(&mut b, "Restock")
        .amount_arc(wine.inhibit_from(4).named("full"))
        .amount_arc(wine.put(7).named("new"))
        .id();
    Cellar {
        net: b.build().unwrap(),
        wine,
        taste,
        pour,
        restock,
        handed,
    }
}

#[test]
fn wine_that_is_tasted_poured_and_restocked() {
    let Cellar {
        mut net,
        wine,
        taste,
        pour,
        restock,
        handed,
    } = cellar();
    assert_eq!(enabling(&net, taste), (true, 2, false));
    let first = fire(&mut net, taste).id();
    let level = Level::of(8).out(2).minimum(1).reading(5).build().unwrap();
    assert_eq!((net.level(wine), net.level(wine).available), (level, 3));
    assert_eq!(enabling(&net, pour), (true, 1, false));
    for refused in [net.remove_amount(wine, 4), net.set_amount(wine, 9)] {
        let refused = being_read(&refused.unwrap_err());
        assert_eq!(refused.firing, Some(first));
    }
    let second = fire(&mut net, taste).id();
    assert_eq!(net.level(wine).amount, 6);
    assert_eq!(enabling(&net, pour), WAITING);
    let refused = net.fire(pour).unwrap_err();
    assert_eq!(being_read(&refused).firing, Some(first));
    launch(&mut net, first);
    launch(&mut net, second);
    assert_eq!(*handed.lock().unwrap(), [3, 1]);
    assert_eq!(net.level(wine).amount, 6);
    assert!(!enabled(&net, restock));
    fire(&mut net, pour);
    fire(&mut net, restock);
    assert_eq!(net.level(wine).amount, 10);

    let mut one_out = cellar();
    fire(&mut one_out.net, one_out.taste);
    one_out.net.remove_amount(one_out.wine, 3).unwrap();
    assert_eq!(one_out.net.level(one_out.wine).amount, 5);
}

/// The transitions of `Cellar`, run to the end by a driver.
#[test]
fn a_run_goes_on_until_no_take_leaves_what_is_read() {
    let mut b = NetBuilder::new();
    let wine = b.quantitative_place::<i64>("Wine");
    b.seed_amount(wine, 10);
    moves(&mut b, "Taste")
        .amount_arc(wine.take(2).named("taken"))
        .amount_arc(wine.read(5).named("gauge"));
    let mut net = b.build().unwrap();
    let summary = drivers::run(&mut net, Mode::Sequential, Limits::default()).unwrap();
    assert!(summary.quiesced);
    assert_eq!(net.level(wine).amount, 6);
}

// ----- writes and saves -----------------------------------------------------------

#[test]
fn a_set_waits_for_the_gauge() {
    let mut b = NetBuilder::new();
    b.exposed();
    let tank = b.quantitative_place::<f64>("Tank");
    b.seed_amount(tank, 6.0);
    b.minimum(tank, 1.0);
    b.capacity(tank, 10.0);
    let look = waits(&mut b, "Look")
        .amount_arc(tank.read(1.0).named("gauge"))
        .id();
    let mut net = b.build().unwrap();
    let reader = fire(&mut net, look).id();
    for number in [4.0, 6.0] {
        let refused = being_read(&net.set_amount(tank, number).unwrap_err());
        assert_eq!(
            (refused.firing, refused.reader, refused.transition),
            (Some(reader), Some((look, "Look".to_owned())), None)
        );
    }
    net.cancel(reader).unwrap();
    net.set_amount(tank, 4.0).unwrap();
}

#[test]
fn a_write_from_outside_leaves_what_firings_read() {
    let mut b = NetBuilder::new();
    b.exposed();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 7);
    b.minimum(vat, 6);
    let low = waits(&mut b, "Low")
        .amount_arc(vat.read(2).named("gauge"))
        .id();
    let look = waits(&mut b, "Look")
        .amount_arc(vat.read(5).named("gauge"))
        .id();
    let mut net = b.build().unwrap();
    fire(&mut net, low);
    let reader = fire(&mut net, look).id();
    let refused = net.remove_amount(vat, 3).unwrap_err();
    let NetError::AmountBelowMinimum { also, .. } = &refused else {
        panic!("another refusal: {refused}")
    };
    let [read] = &also[..] else {
        panic!("every reason: {refused}")
    };
    let read = being_read(read);
    assert_eq!(
        (read.firing, read.reader, read.reading),
        (
            Some(reader),
            Some((look, "Look".to_owned())),
            AnyAmount::Whole(5)
        )
    );
    net.add_amount(vat, 1).unwrap();
    net.remove_amount(vat, 2).unwrap();
    assert_eq!(net.level(vat).amount, 6);
}

#[cfg(feature = "serde")]
#[test]
fn a_copy_has_no_reader() {
    use petritype::{Params, Templates};

    let mut templates = Templates::new();
    templates.register("a vat", |_: &Params| {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<i64>("Vat");
        b.seed_amount(vat, 7);
        waits(&mut b, "Look").amount_arc(vat.read(5).named("gauge"));
        b.build()
    });
    let level = |net: &Net| {
        let vat = net.place_named("Vat").unwrap();
        match net.any_level(vat).unwrap() {
            petritype::AnyLevel::Whole(level) => (level.amount, level.reading),
            petritype::AnyLevel::Real(_) => unreachable!(),
        }
    };
    let mut net = templates.build("a vat", &Params::new()).unwrap();
    let look = net.transition_named("Look").unwrap();
    fire(&mut net, look);
    let other = net.duplicate().unwrap();
    assert_eq!((level(&net), level(&other)), ((7, Some(5)), (7, None)));
    assert_eq!(
        petritype::serde_json::to_value(net.export_marking().unwrap()).unwrap(),
        petritype::serde_json::json!({"Vat": 7})
    );
}

// ----- what a function is handed --------------------------------------------------

/// Who was asked, and what each was handed for `gauge` and for `rest`.
type Asked = Arc<Mutex<Vec<(&'static str, AmountArc<f64>, AmountArc<f64>)>>>;

#[test]
fn a_guard_a_priority_and_the_function_are_handed_the_one_shape() {
    let asked: Asked = Arc::default();
    let noted = |who: &'static str| {
        let asked = Arc::clone(&asked);
        move |gauge: &AmountArc<f64>, rest: &AmountArc<f64>| {
            asked.lock().unwrap().push((who, *gauge, *rest));
        }
    };
    let (guard, urgency, look) = (noted("guard"), noted("urgency"), noted("look"));
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    b.seed_amount(vat, 7.0);
    b.minimum(vat, 1.0);
    b.capacity(vat, 10.0);
    let asks = (Amount::<f64>::named("gauge"), Amount::<f64>::named("rest"));
    let look = b
        .transition(
            "Look",
            asks,
            (),
            move |gauge: AmountArc<f64>, rest: AmountArc<f64>| look(&gauge, &rest),
        )
        .amount_arc(vat.take(2.0).named("taken"))
        .amount_arc(vat.read(3.0).named("gauge"))
        .amount_arc(vat.survey().named("rest"))
        .amount_arc(vat.put(3.0).named("back"))
        .guard(Guard::function(
            "guard",
            ("gauge", "rest"),
            move |gauge: &AmountArc<f64>, rest: &AmountArc<f64>| {
                guard(gauge, rest);
                true
            },
        ))
        .priority(Priority::function(
            "urgency",
            ("gauge", "rest"),
            move |gauge: &AmountArc<f64>, rest: &AmountArc<f64>| {
                urgency(gauge, rest);
                1.0
            },
        ))
        .inline()
        .id();
    let mut net = b.build().unwrap();
    let checked = net.checks_kept_answers();
    fire(&mut net, look);
    let level = Level::of(5.0)
        .coming(1.0)
        .minimum(1.0)
        .capacity(10.0)
        .reading(3.0)
        .build()
        .unwrap();
    assert_eq!(level.available, 2.0);
    let (gauge, rest) = (
        AmountArc {
            arc_amount: Some(3.0),
            level,
            at_least: 0.0,
            at_most: None,
        },
        AmountArc {
            arc_amount: Some(2.0),
            level,
            at_least: 0.0,
            at_most: None,
        },
    );
    let mut asked = asked.lock().unwrap().clone();
    // Each once, but in the run where every kept answer is asked for again.
    if checked {
        asked.dedup();
        asked.truncate(2);
        asked.push(("look", gauge, rest));
    }
    assert_eq!(
        asked,
        ["guard", "urgency", "look"].map(|who| (who, gauge, rest))
    );
}

#[test]
fn a_waiting_transition_s_guard_is_asked_with_the_read_counted() {
    let asked: Arc<Mutex<Vec<Level<i64>>>> = Arc::default();
    let noted = Arc::clone(&asked);
    let held = beside_a_read(0, |b, taken| {
        moves(b, "Pour")
            .amount_arc(taken)
            .guard(Guard::function(
                "noted",
                ("taken",),
                move |taken: &AmountArc<i64>| {
                    noted.lock().unwrap().push(taken.level);
                    true
                },
            ))
            .id()
    });
    assert_eq!(enabling(&held.net, held.pour), WAITING);
    let level = Level::of(3).reading(5).build().unwrap();
    assert_eq!(asked.lock().unwrap().last(), Some(&level));
}

/// A guard that names an amount that fits is asked though another does not,
/// so what it refuses has no binding, and one that names the other is not.
#[test]
fn a_guard_that_names_a_read_is_asked_though_another_amount_does_not_fit() {
    for (names, binds) in [("gauge", false), ("beer", true)] {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<i64>("Vat");
        b.seed_amount(vat, 6);
        let keg = b.quantitative_place::<i64>("Keg");
        let pour = moves(&mut b, "Pour")
            .amount_arc(keg.take(1).named("beer"))
            .amount_arc(vat.read(2).named("gauge"))
            .guard(Guard::function(
                "low",
                (names,),
                |gauge: &AmountArc<i64>| gauge.level.amount < -3,
            ))
            .id();
        let mut net = b.build().unwrap();
        let held_back = net.transition_status(pour).unwrap().held_back;
        assert_eq!(held_back.is_some(), binds, "{names}");
        if !binds {
            no_binding(&mut net, pour);
        }
    }
}

// ----- every reason ---------------------------------------------------------------

/// The status's reason, and the words of the refusal to fire it.
fn told(net: &mut Net, transition: TransitionId) -> (NotEnabledReason, String) {
    let status = net.transition_status(transition).unwrap();
    let refused = net.fire(transition).unwrap_err();
    let NetError::NotEnabled { reason, .. } = refused else {
        panic!("another refusal: {refused}")
    };
    let held_back = status.held_back.expect("a limit holds it back");
    assert_eq!(held_back, *reason);
    (held_back, reason.to_string())
}

/// Which limit each of a take's further reasons is, with its figures.
fn further(reason: &NotEnabledReason) -> Vec<(&str, &str, AnyAmount, AnyAmount)> {
    let NotEnabledReason::AmountKeepsMinimum { also, .. } = reason else {
        panic!("another reason: {reason:?}")
    };
    also.iter()
        .map(|each| match each {
            NotEnabledReason::AmountOwnRead {
                arc, asked, had, ..
            } => ("own_read", &**arc, *asked, *had),
            NotEnabledReason::AmountRead {
                arc, asked, had, ..
            } => ("read", &**arc, *asked, *had),
            other => panic!("another reason: {other:?}"),
        })
        .collect()
}

#[test]
fn a_take_that_the_minimum_and_reads_forbid_is_told_every_reason() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 6);
    b.minimum(vat, 4);
    let look = waits(&mut b, "Look")
        .amount_arc(vat.read(5).named("gauge"))
        .id();
    let pour = moves(&mut b, "Pour")
        .amount_arc(vat.take(3).named("taken"))
        .id();
    let taste = moves(&mut b, "Taste")
        .amount_arc(vat.take(3).named("taken"))
        .amount_arc(vat.read(6).named("gauge"))
        .id();
    let mut net = b.build().unwrap();
    fire(&mut net, look);
    let whole = AnyAmount::Whole;
    let others = ("read", "taken", whole(3), whole(1));

    let (held_back, words) = told(&mut net, pour);
    assert!(matches!(
        &held_back,
        NotEnabledReason::AmountKeepsMinimum {
            asked: AnyAmount::Whole(3),
            had: AnyAmount::Whole(2),
            ..
        }
    ));
    assert_eq!(further(&held_back), [others]);
    assert_eq!(
        words,
        "place \"Vat\" keeps 4 and holds 6, so 2 may be taken and not the 3 of input arc \
         \"taken\"; also, firings read 5 of the 6 that place \"Vat\" holds, so 1 may be taken and \
         not the 3 of input arc \"taken\""
    );

    let (held_back, words) = told(&mut net, taste);
    let own = ("own_read", "taken", whole(3), whole(0));
    assert_eq!(further(&held_back), [own, others]);
    assert_eq!(
        words.split("; also, ").nth(1),
        Some(
            "input arc \"gauge\" of the same transition reads 6 of the 6 that place \"Vat\" holds, \
             so 0 may be taken and not the 3 of input arc \"taken\""
        )
    );
}

#[test]
fn a_take_its_own_read_forbids_leaves_no_binding_whatever_a_minimum_elsewhere() {
    for keg_first in [true, false] {
        let mut b = NetBuilder::new();
        let keg = b.quantitative_place::<i64>("Keg");
        b.seed_amount(keg, 3);
        b.minimum(keg, 3);
        let vat = b.quantitative_place::<i64>("Vat");
        b.seed_amount(vat, 6);
        let mut taste = moves(&mut b, "Taste");
        if keg_first {
            taste.amount_arc(keg.take(1).named("beer"));
        }
        taste
            .amount_arc(vat.take(3).named("taken"))
            .amount_arc(vat.read(5).named("gauge"));
        if !keg_first {
            taste.amount_arc(keg.take(1).named("beer"));
        }
        let taste = taste.id();
        let mut net = b.build().unwrap();
        no_binding(&mut net, taste);
    }
}

#[test]
fn a_limit_alone_has_nothing_beside_it() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<i64>("Vat");
    b.seed_amount(vat, 2);
    let pour = moves(&mut b, "Pour")
        .amount_arc(vat.take(3).named("taken"))
        .id();
    let mut net = b.build().unwrap();
    let (held_back, words) = told(&mut net, pour);
    assert_eq!(further(&held_back), []);
    assert!(!words.contains("; also, "), "{words}");
}
