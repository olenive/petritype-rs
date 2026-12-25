//! A level tells the tolerance of its place, beside figures that it does not
//! widen, so that a designer's function may judge as the engine does
//! (`Level::tolerance`).

use petritype::{Level, LevelRefusal, NetBuilder};

/// A level of 1.5 present, 0.5 out and 0.25 coming, from 0.5 to 4.0.
fn keg(tolerance: Option<f64>) -> Result<Level<f64>, LevelRefusal<f64>> {
    Level::new(
        1.5,
        0.5,
        0.25,
        0.5,
        Some(4.0),
        1.0,
        Some(1.75),
        None,
        tolerance,
    )
}

fn shelf(tolerance: Option<i64>) -> Result<Level<i64>, LevelRefusal> {
    Level::new(3, 0, 1, 0, Some(5), 3, Some(1), None, tolerance)
}

#[test]
fn a_level_read_from_a_net_has_the_tolerance_its_place_declares() {
    let mut b = NetBuilder::new();
    let syrup = b.quantitative_place("Syrup");
    b.seed_amount(syrup, 0.7);
    b.tolerance(syrup, 1e-6);
    let air = b.quantitative_place::<f64>("Air");
    let bottles = b.quantitative_place::<i64>("Bottles");
    let net = b.build().expect("a net");
    let expected = Level::new(0.7, 0.0, 0.0, 0.0, None, 0.7, None, None, Some(1e-6));
    assert_eq!(Ok(net.level(syrup)), expected);
    assert_eq!(net.level(air).tolerance, None);
    assert_eq!(net.level(bottles).tolerance, None);
}

#[test]
fn a_hand_made_level_may_have_one_or_none() {
    assert_eq!(keg(Some(0.25)).expect("a keg").tolerance, Some(0.25));
    assert_eq!(keg(None).expect("a keg").tolerance, None);
    assert_eq!(shelf(None).expect("a shelf").tolerance, None);
}

#[test]
fn a_tolerance_no_place_could_have_is_refused() {
    for (tolerance, words) in [
        (0.0, "a level says that the tolerance is 0.0: it is above 0"),
        (
            -0.25,
            "a level says that the tolerance is -0.25: only what is present, the minimum and the \
             capacity may be below 0",
        ),
        (
            f64::NAN,
            "a level says that the tolerance is nan: a real number is finite",
        ),
        (
            f64::INFINITY,
            "a level says that the tolerance is inf: a real number is finite",
        ),
        (
            1.75,
            "a level says that the tolerance 1.75 is not less than half the difference between \
             the capacity 4.0 and the minimum 0.5, so that one number could be within it of both \
             limits",
        ),
    ] {
        let refused = keg(Some(tolerance)).expect_err("no place has it");
        assert_eq!(refused.to_string(), words);
    }
    assert!(keg(Some(1.75_f64.next_down())).is_ok());
}

#[test]
fn a_level_in_whole_numbers_has_none_and_is_refused_for_it_before_all_else() {
    for tolerance in [1, 0, -1] {
        let words = format!(
            "a level in whole numbers has a tolerance of {tolerance}: only one in reals may have \
             one"
        );
        let refused = shelf(Some(tolerance)).expect_err("whole numbers");
        assert_eq!(refused.to_string(), words);
        let also_below_0 = Level::new(3, -1, 1, 0, Some(5), 3, Some(1), None, Some(tolerance));
        let refused = also_below_0.expect_err("whole numbers");
        assert_eq!(refused.to_string(), words);
    }
}

#[test]
fn it_is_looked_at_after_what_is_coming_and_before_what_is_available() {
    let said = |coming, available| {
        let level = Level::new(
            1.5,
            0.0,
            coming,
            0.5,
            None,
            available,
            None,
            None,
            Some(0.0),
        );
        level.expect_err("two contradictions").to_string()
    };
    assert!(said(0.25, 1.0).contains("0.25 coming"));
    assert!(said(0.0, 9.0).contains("the tolerance is 0.0"));
}
