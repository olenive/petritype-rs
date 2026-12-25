//! A level tells the tolerance of its place, beside figures that it does not
//! widen, so that a designer's function may judge as the engine does
//! (`Level::tolerance`).

use petritype::{Level, LevelRefused, NetBuilder};

/// A level of 1.5 present, 0.5 out and 0.25 coming, from 0.5 to 4.0.
fn keg(tolerance: Option<f64>) -> Result<Level<f64>, LevelRefused<f64>> {
    let keg = Level::of(1.5)
        .out(0.5)
        .coming(0.25)
        .minimum(0.5)
        .capacity(4.0);
    tolerance
        .map_or(keg, |tolerance| keg.tolerance(tolerance))
        .build()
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
    let expected = Level::of(0.7).tolerance(1e-6).build();
    assert_eq!(Ok(net.level(syrup)), expected);
    assert_eq!(net.level(air).tolerance, None);
    assert_eq!(net.level(bottles).tolerance, None);
}

#[test]
fn a_hand_made_level_may_have_one_or_none() {
    assert_eq!(keg(Some(0.25)).expect("a keg").tolerance, Some(0.25));
    assert_eq!(keg(None).expect("a keg").tolerance, None);
    let shelf = Level::of(3).coming(1).capacity(5).build();
    assert_eq!(shelf.expect("a shelf").tolerance, None);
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
fn it_is_looked_at_after_what_is_coming_and_before_what_is_available() {
    let said = |coming, available| {
        let level = Level::of(1.5)
            .coming(coming)
            .minimum(0.5)
            .available(available)
            .tolerance(0.0);
        level.build().expect_err("its contradictions").to_string()
    };
    let coming = "a level without a capacity has 0.25 coming: room is reserved under a capacity \
                  alone";
    let tolerance = "a level says that the tolerance is 0.0: it is above 0";
    let available = "a level of 1.5 present and minimum 0.5 has 1.0 available, what is present \
                     above its minimum, not 9.0";
    assert_eq!(said(0.25, 1.0), format!("{coming}; also, {tolerance}"));
    assert_eq!(said(0.0, 9.0), format!("{tolerance}; also, {available}"));
}
