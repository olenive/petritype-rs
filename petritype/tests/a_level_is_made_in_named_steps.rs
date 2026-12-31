//! A level made by hand states what is present and each other figure by its
//! name, in any order; one left out is what a place that declares nothing
//! has, and what is available and the room are worked out from the others
//! (`Level::of`).

use petritype::{Level, LevelRefused, NetBuilder};

#[test]
fn a_syrup_tank_is_the_level_of_a_place_that_declares_as_much() {
    let made = Level::of(1.5)
        .capacity(2.0)
        .minimum(0.5)
        .absolute_tolerance(0.01)
        .build();
    let tank = made.expect("a tank");
    assert_eq!((tank.available, tank.room), (1.0, Some(0.5)));

    let mut b = NetBuilder::new();
    let syrup = b.quantitative_place("Syrup");
    b.seed_amount(syrup, 1.5);
    b.capacity(syrup, 2.0);
    b.minimum(syrup, 0.5);
    b.absolute_tolerance(syrup, 0.01);
    assert_eq!(b.build().expect("a net").level(syrup), tank);
}

#[test]
fn what_is_left_out_is_as_at_a_place_that_declares_nothing() {
    let level = Level::of(3).build().expect("3 present");
    assert_eq!((level.amount, level.out, level.coming), (3, 0, 0));
    assert_eq!((level.minimum, level.capacity), (0, None));
    assert_eq!((level.available, level.room), (3, None));
    assert_eq!(level.reading, None);
    assert_eq!(
        (level.absolute_tolerance, level.relative_tolerance),
        (None, None)
    );
    let level = Level::of(3.0).build().expect("3 present");
    assert_eq!(level.absolute_tolerance, Some(0.0));
    assert_eq!(level.relative_tolerance, Some(1e-9));
}

#[test]
fn each_step_states_the_figure_of_its_name_in_any_order() {
    let made = Level::of(8.0)
        .relative_tolerance(0.125)
        .absolute_tolerance(0.25)
        .reading(3.0)
        .room(9.0)
        .available(5.0)
        .capacity(20.0)
        .minimum(0.5)
        .coming(1.0)
        .out(2.0)
        .build();
    let level = made.expect("its figures agree");
    assert_eq!((level.amount, level.out, level.coming), (8.0, 2.0, 1.0));
    assert_eq!((level.minimum, level.capacity), (0.5, Some(20.0)));
    assert_eq!((level.available, level.room), (5.0, Some(9.0)));
    assert_eq!(level.reading, Some(3.0));
    assert_eq!(level.absolute_tolerance, Some(0.25));
    assert_eq!(level.relative_tolerance, Some(0.125));
}

#[test]
fn a_figure_stated_twice_is_the_last_as_a_place_s_limit_is() {
    let level = Level::of(3).capacity(1).capacity(5).build();
    assert_eq!(level.expect("room for 2").room, Some(2));
}

/// The larger of the minimum and what is being read stays: nothing read and
/// 0 read differ at a minimum below 0.
#[test]
fn what_is_available_is_worked_out_from_what_is_read_too() {
    let balance = Level::of(100).minimum(-500);
    let available = |made: Result<Level<i64>, LevelRefused>| made.expect("a balance").available;
    assert_eq!(available(balance.build()), 600);
    assert_eq!(available(balance.reading(0).build()), 100);
    assert_eq!(available(balance.reading(130).build()), 0);
}

/// What is present, then out, then coming: each other order of these three
/// ends at another real.
#[test]
fn the_room_is_worked_out_in_its_stated_order() {
    let tenths = Level::of(0.1).out(0.3).coming(0.4).capacity(1.0).build();
    assert_eq!(tenths.expect("tenths").room, Some(0.200_000_000_000_000_07));
}

/// 0.3 out of a full 0.9 leaves 0.6000000000000001, and the two add up to a
/// step past 0.9.
#[test]
fn no_room_is_left_where_rounding_carries_a_sum_of_reals_past_the_capacity() {
    let level = Level::of(0.9 - 0.3).out(0.3).capacity(0.9).build();
    assert_eq!(level.expect("a full place").room, Some(0.0));
}

#[test]
fn a_figure_worked_out_past_the_range_is_its_end() {
    let whole = Level::of(i64::MAX).minimum(i64::MIN).build();
    assert_eq!(whole.expect("whole").available, i64::MAX);
    let real = Level::of(f64::MIN).minimum(f64::MIN).capacity(f64::MAX);
    assert_eq!(real.build().expect("real").room, Some(f64::MAX));
}

/// What is out may be more than the end of the range it is handed as: the
/// room left out is the most these figures leave, and less may be stated.
#[test]
fn the_room_beside_a_count_at_the_end_of_the_range_is_the_most_it_may_be() {
    let far = Level::of(i64::MIN)
        .minimum(i64::MIN)
        .capacity(i64::MAX)
        .out(i64::MAX);
    let most = far.build().expect("a place far below 0").room;
    assert_eq!(most, Some(i64::MAX));
    assert!(far.room(0).build().is_ok());
}

/// In reals too: and where what is present is the lower end of the range,
/// which stands for less, there may be more room than these figures leave.
#[test]
fn the_room_in_reals_beside_a_figure_at_an_end_of_the_range_may_differ() {
    const END: f64 = f64::MAX;
    let place = |amount| Level::of(amount).minimum(-END).capacity(END);
    let far = place(-1e308).out(END);
    let most = far.build().expect("a place far below 0").room;
    assert!(
        (most.expect("a capacity") - 1e308).abs() < 1e294,
        "{most:?}"
    );
    assert!(far.room(5e307).build().is_ok());
    let refused = far.room(1.1e308).build().expect_err("more than is left");
    assert!(refused.to_string().contains("a level has a room of"));
    let lowest = place(-END).out(1.5e308).coming(1.5e308);
    assert!(lowest.room(1e308).build().is_ok());
    assert!(lowest.room(0.0).build().is_err());
    assert!(place(-1e308).out(1e308).room(5e307).build().is_err());
    let whole = Level::of(i64::MIN).minimum(i64::MIN).capacity(i64::MIN + 5);
    assert!(whole.room(6).build().is_err());
}

#[test]
fn a_room_whose_steps_pass_the_range_is_worked_out() {
    let made = Level::of(-1e308)
        .coming(9e307)
        .minimum(-1e308)
        .capacity(1e308);
    let room = made.build().expect("its figures agree").room;
    assert!(
        (room.expect("a capacity") - 1.1e308).abs() < 1e294,
        "{room:?}"
    );
}

/// The capacity less what is present is twice the end of the range, and what is
/// out leaves the end of it: only the room itself is cut to the range
/// (`rules/quantitative-places.md` 6).
#[test]
fn a_room_is_not_less_because_a_step_passed_the_range() {
    let made = Level::of(f64::MIN).out(f64::MAX).capacity(f64::MAX);
    let room = made.build().expect("its figures agree").room;
    assert_eq!(room, Some(f64::MAX));
}

/// A refusal is of a figure that was stated, and never of one worked out
/// from it.
#[test]
fn a_figure_worked_out_is_never_what_a_level_is_refused_for() {
    let tank = Level::of(1.5).capacity(2.0);
    for (made, words) in [
        (Level::of(f64::NAN).capacity(2.0), "what is present is nan"),
        (tank.minimum(f64::NAN), "the minimum is nan"),
        (tank.capacity(f64::NAN), "the capacity is nan"),
        (tank.reading(f64::INFINITY), "what is being read is inf"),
        (tank.out(-3.0), "what is out is -3.0"),
    ] {
        let refused = made.build().expect_err("no place has it").to_string();
        let whole = format!("a level says that {words}");
        assert!(refused.starts_with(&whole), "{refused}");
        assert!(!refused.contains("; also, "), "{refused}");
    }
}
