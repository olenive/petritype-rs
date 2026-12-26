//! Where a fixed amount does not fit, the transition's status and the refusal
//! to fire it tell the place, the arc, which limit, the amount asked and the
//! figure it was compared with.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use petritype::{
    AmountArc, AnyAmount, BindingFunction, Candidates, Guard, Lent, Net, NetBuilder, NetError,
    NotEnabledReason, ResetArc, TakeArc, TransitionId,
};

/// The status's reason, and the words of the refusal to fire it.
fn told(net: &mut Net, transition: TransitionId) -> (Option<NotEnabledReason>, String) {
    let status = net.transition_status(transition).unwrap();
    assert!(!status.enabled);
    let refused = net.fire(transition).unwrap_err();
    let NetError::NotEnabled { reason, .. } = refused else {
        panic!("another refusal: {refused}")
    };
    if let Some(held_back) = &status.held_back {
        assert_eq!(held_back, &*reason);
        assert_eq!(net.why_held_back(transition).as_ref(), Some(held_back));
    }
    (status.held_back, reason.to_string())
}

/// Which limit, the arc, the amount asked, the figure had, and whether
/// rounding alone is between them.
fn figures(reason: &NotEnabledReason) -> (&str, &str, AnyAmount, AnyAmount, bool) {
    match reason {
        NotEnabledReason::AmountKeepsMinimum {
            arc,
            asked,
            had,
            rounding,
            ..
        } => ("minimum", arc, *asked, *had, *rounding),
        NotEnabledReason::NoRoomForAmount {
            arc,
            asked,
            had,
            rounding,
            ..
        } => ("room", arc, *asked, *had, *rounding),
        other => panic!("another reason: {other:?}"),
    }
}

/// The limit and the arc, of a place of tokens or of an amount.
fn limit(reason: Option<&NotEnabledReason>) -> Option<(&str, &str)> {
    Some(match reason? {
        NotEnabledReason::KeepsMinimum { arc, .. } => ("minimum", arc),
        NotEnabledReason::NoRoom { arc, .. } => ("room", arc),
        other => {
            let (limit, arc, ..) = figures(other);
            (limit, arc)
        }
    })
}

const fn whole(number: i64) -> AnyAmount {
    AnyAmount::Whole(number)
}

const fn real(number: f64) -> AnyAmount {
    AnyAmount::Real(number)
}

#[test]
fn a_minimum_is_told_with_what_is_available() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    b.seed_amount(vat, 1.5);
    b.minimum(vat, 1.0);
    let low = b.quantitative_place::<i64>("Low");
    b.seed_amount(low, 1);
    b.minimum(low, 4);
    let pour = b
        .transition("Pour", (), (), || ())
        .amount_arc(vat.take(0.75).named("syrup"))
        .id();
    let drain = b
        .transition("Drain", (), (), || ())
        .amount_arc(low.take(2).named("syrup"))
        .id();
    let mut net = b.build().unwrap();
    let (reason, words) = told(&mut net, pour);
    let reason = reason.unwrap();
    assert_eq!(
        figures(&reason),
        ("minimum", "syrup", real(0.75), real(0.5), false)
    );
    assert!(matches!(
        &reason,
        NotEnabledReason::AmountKeepsMinimum { place, name, .. } if *place == vat.id() && name == "Vat"
    ));
    assert_eq!(
        words,
        "place \"Vat\" keeps 1.0 and holds 1.5, so 0.5 may be taken and not the 0.75 of input arc \
         \"syrup\""
    );
    let (reason, words) = told(&mut net, drain);
    assert_eq!(
        figures(&reason.unwrap()),
        ("minimum", "syrup", whole(2), whole(0), false)
    );
    assert!(words.starts_with("place \"Low\" keeps 4 and holds 1, so 0 may be"));
}

#[test]
fn room_is_told_with_what_the_firing_and_others_hold_there() {
    // What `Tank` holds, its capacity, what is taken first, and what is put.
    let tank = |present, capacity, taken: Option<i64>, put| {
        let mut b = NetBuilder::new();
        let tank = b.quantitative_place::<i64>("Tank");
        b.seed_amount(tank, present);
        b.capacity(tank, capacity);
        let mut pour = b.transition("Pour", (), (), || ());
        pour.waits_for_launch().auto_concurrency(5);
        if let Some(taken) = taken {
            pour.amount_arc(tank.take(taken).named("old"));
        }
        let pour = pour.amount_arc(tank.put(put).named("mix")).id();
        (b.build().unwrap(), pour)
    };
    let (mut net, pour) = tank(3, 5, None, 3);
    let (reason, words) = told(&mut net, pour);
    assert_eq!(
        figures(&reason.unwrap()),
        ("room", "mix", whole(3), whole(2), false)
    );
    assert_eq!(
        words,
        "place \"Tank\" has a capacity of 5 and holds 3, so it has room for 2 and not for the 3 of \
         output arc \"mix\""
    );
    let (mut net, pour) = tank(4, 5, Some(1), 3);
    let (reason, words) = told(&mut net, pour);
    assert_eq!(
        figures(&reason.unwrap()),
        ("room", "mix", whole(3), whole(2), false)
    );
    assert_eq!(
        words,
        "place \"Tank\" has a capacity of 5 and holds 3 once the firing has taken 1, so it has room \
         for 2 and not for the 3 of output arc \"mix\""
    );
    let (mut net, pour) = tank(3, 9, Some(1), 5);
    net.fire(pour).unwrap();
    assert_eq!(
        told(&mut net, pour).1,
        "place \"Tank\" has a capacity of 9 and holds 1 once the firing has taken 1, with 1 out and \
         4 coming by firings reserved, in flight or between tries, so it has room for 3 and not for \
         the 5 of output arc \"mix\""
    );
}

#[test]
fn the_end_of_the_range_holds_a_put_back_as_a_capacity_does() {
    let mut b = NetBuilder::new();
    let tank = b.quantitative_place::<i64>("Tank");
    b.seed_amount(tank, i64::MAX - 1);
    let pour = b
        .transition("Pour", (), (), || ())
        .amount_arc(tank.put(2).named("mix"))
        .id();
    let mut net = b.build().unwrap();
    let (reason, words) = told(&mut net, pour);
    assert_eq!(
        figures(&reason.unwrap()),
        ("room", "mix", whole(2), whole(1), false)
    );
    assert_eq!(
        words,
        "place \"Tank\" may hold at most 9223372036854775807, the end of the range of a whole \
         number, and holds 9223372036854775806, so it has room for 1 and not for the 2 of output arc \
         \"mix\""
    );
}

#[test]
fn rounding_alone_is_told_and_a_tolerance_named() {
    let mut b = NetBuilder::new();
    let vat = b.quantitative_place::<f64>("Vat");
    b.seed_amount(vat, 0.3);
    b.minimum(vat, 0.1);
    let pour = b
        .transition("Pour", (), (), || ())
        .amount_arc(vat.take(0.2).named("syrup"))
        .id();
    let mut net = b.build().unwrap();
    let (reason, words) = told(&mut net, pour);
    assert_eq!(
        figures(&reason.unwrap()),
        (
            "minimum",
            "syrup",
            real(0.2),
            real(0.19999999999999998),
            true
        )
    );
    assert!(
        words.ends_with(
            ". 0.2 and 0.19999999999999998 are as close as rounding leaves them, and this place \
             compares them exactly: a tolerance declared on it would take them as the same amount"
        ),
        "{words}"
    );
}

#[test]
fn a_minimum_goes_before_room_and_each_in_the_order_declared() {
    let mut b = NetBuilder::new();
    let [a, second, c, d] = ["A", "B", "C", "D"].map(|name| {
        let place = b.quantitative_place::<i64>(name);
        b.seed_amount(place, 1);
        b.capacity(place, 2);
        place
    });
    let pour = b
        .transition("Pour", (), (), || ())
        .amount_arc(c.put(2).named("c"))
        .amount_arc(a.take(1).named("a"))
        .amount_arc(second.take(2).named("b"))
        .id();
    // `D` is among the places first, for its take, and `C`'s arc before its.
    let fill = b
        .transition("Fill", (), (), || ())
        .amount_arc(d.take(1).named("from"))
        .amount_arc(c.put(2).named("c"))
        .amount_arc(d.put(2).named("d"))
        .amount_arc(a.put(2).named("a"))
        .id();
    let mut net = b.build().unwrap();
    assert_eq!(
        limit(told(&mut net, pour).0.as_ref()),
        Some(("minimum", "b"))
    );
    assert_eq!(limit(told(&mut net, fill).0.as_ref()), Some(("room", "c")));
}

/// Of a limit on tokens and one on an amount one is told: a minimum before
/// room, and the arcs of tokens, which the transition declares first, before
/// those of an amount. A shortage of tokens is neither.
#[test]
fn of_a_limit_on_tokens_and_one_on_an_amount_one_is_told() {
    for (stock, served, keg, tap, expected) in [
        (1, 0, 0, 0, Some(("minimum", "order"))),
        (2, 0, 0, 0, Some(("minimum", "beer"))),
        (2, 1, 0, 0, Some(("minimum", "beer"))),
        (2, 1, 1, 0, Some(("room", "served"))),
        (2, 1, 1, 1, Some(("room", "served"))),
        (2, 0, 1, 1, Some(("room", "drip"))),
        (1, 1, 1, 1, Some(("minimum", "order"))),
        (0, 0, 0, 0, None),
    ] {
        let mut b = NetBuilder::new();
        let orders = b.place::<u32>("Orders");
        b.seed(orders, 0..stock);
        b.minimum(orders, 1);
        let done = b.place::<u32>("Served");
        b.seed(done, 0..served);
        b.capacity(done, 1);
        let beer = b.quantitative_place::<i64>("Keg");
        b.seed_amount(beer, keg);
        let tray = b.quantitative_place::<i64>("Tray");
        b.seed_amount(tray, tap);
        b.capacity(tray, 1);
        let serve = b
            .transition(
                "Serve",
                (TakeArc::new(orders).named("order"),),
                (done.named("served"),),
                |order: Lent<u32>| (*order,),
            )
            .amount_arc(beer.take(1).named("beer"))
            .amount_arc(tray.put(1).named("drip"))
            .id();
        let mut net = b.build().unwrap();
        let (reason, words) = told(&mut net, serve);
        assert_eq!(limit(reason.as_ref()), expected);
        if expected.is_none() {
            assert_eq!(words, "no binding");
        }
    }
}

#[test]
fn a_guard_is_asked_what_would_hold_it_back_without_the_amount() {
    let build = |order: &str, guard: Guard| {
        let mut b = NetBuilder::new();
        let orders = b.place::<String>("Orders");
        b.seed(orders, [order.to_owned()]);
        let keg = b.quantitative_place::<i64>("Keg");
        let serve = b
            .transition(
                "Serve",
                (TakeArc::new(orders).named("order"),),
                (),
                |_: Lent<String>| (),
            )
            .amount_arc(keg.take(1).named("beer"))
            .guard(guard)
            .id();
        (b.build().unwrap(), serve)
    };
    let early = || Guard::function("early", ("order",), |order: &String| order == "ale");
    let (mut net, serve) = build("ale", early());
    let (reason, _) = told(&mut net, serve);
    assert_eq!(limit(reason.as_ref()), Some(("minimum", "beer")));
    let (mut net, serve) = build("stout", early());
    assert_eq!(
        told(&mut net, serve),
        (None, "no binding".to_owned()),
        "the guard refuses it, whatever the keg holds"
    );
    let asked = Arc::new(AtomicU32::new(0));
    let counted = Arc::clone(&asked);
    let by_level = Guard::function("by_level", ("beer",), move |_: &AmountArc<i64>| {
        counted.fetch_add(1, Ordering::SeqCst);
        true
    });
    let (mut net, serve) = build("ale", by_level);
    let (reason, _) = told(&mut net, serve);
    assert_eq!(limit(reason.as_ref()), Some(("minimum", "beer")));
    assert_eq!(
        asked.load(Ordering::SeqCst),
        0,
        "no guard is asked of an amount that does not fit"
    );
}

#[test]
fn a_binding_function_is_asked_what_would_hold_it_back_without_the_amount() {
    fn one<'a>(orders: Candidates<'a, u32>) -> Option<(Vec<&'a u32>,)> {
        Some((orders.iter().take(1).copied().collect(),))
    }
    let mut b = NetBuilder::new();
    let orders = b.place::<u32>("Orders");
    b.seed(orders, [1]);
    let keg = b.quantitative_place::<i64>("Keg");
    let serve = b
        .transition(
            "Serve",
            (ResetArc::new(orders).named("orders"),),
            (),
            |_: Vec<Lent<u32>>| (),
        )
        .binding_function(BindingFunction::function(
            "one",
            ("orders",),
            ("orders",),
            one,
        ))
        .amount_arc(keg.take(1).named("beer"))
        .id();
    let mut net = b.build().unwrap();
    let (reason, _) = told(&mut net, serve);
    assert_eq!(limit(reason.as_ref()), Some(("minimum", "beer")));
}

#[test]
fn of_two_puts_that_lack_room_the_first_declared_is_told_though_the_other_s_place_is_taken_from() {
    let mut b = NetBuilder::new();
    let jug = b.quantitative_place::<i64>("Jug");
    b.seed_amount(jug, 4);
    b.capacity(jug, 5);
    let cup = b.quantitative_place::<i64>("Cup");
    b.seed_amount(cup, 1);
    b.capacity(cup, 1);
    let pour = b
        .transition("Pour", (), (), || ())
        .amount_arc(jug.take(1).named("old"))
        .amount_arc(cup.put(1).named("cup"))
        .amount_arc(jug.put(3).named("jug"))
        .id();
    let mut net = b.build().unwrap();
    let (reason, words) = told(&mut net, pour);
    assert_eq!(
        figures(&reason.unwrap()),
        ("room", "cup", whole(1), whole(0), false)
    );
    assert_eq!(
        words,
        "place \"Cup\" has a capacity of 1 and holds 1, so it has room for 0 and not for the 1 of \
         output arc \"cup\""
    );
}
