//! A level tells the two tolerances of its place, beside figures that they do
//! not widen, so that a designer's function may judge as the engine does
//! (`Level::absolute_tolerance`, `Level::relative_tolerance`).

use petritype::{Level, LevelRefusal, LevelRefused, NetBuilder};

/// A level of 1.5 present, 0.5 out and 0.25 coming, from 0.5 to 4.0.
fn keg(absolute: Option<f64>, relative: Option<f64>) -> Result<Level<f64>, LevelRefused<f64>> {
    let mut keg = Level::of(1.5)
        .out(0.5)
        .coming(0.25)
        .minimum(0.5)
        .capacity(4.0);
    if let Some(tolerance) = absolute {
        keg = keg.absolute_tolerance(tolerance);
    }
    if let Some(tolerance) = relative {
        keg = keg.relative_tolerance(tolerance);
    }
    keg.build()
}

#[test]
fn a_level_read_from_a_net_has_the_tolerances_of_its_place() {
    let mut b = NetBuilder::new();
    let syrup = b.quantitative_place("Syrup");
    b.seed_amount(syrup, 0.7);
    b.absolute_tolerance(syrup, 1e-6);
    b.relative_tolerance(syrup, 1e-3);
    let air = b.quantitative_place::<f64>("Air");
    let bottles = b.quantitative_place::<i64>("Bottles");
    let net = b.build().expect("a net");
    let expected = Level::of(0.7)
        .absolute_tolerance(1e-6)
        .relative_tolerance(1e-3);
    assert_eq!(Ok(net.level(syrup)), expected.build());
    assert_eq!(Ok(net.level(air)), Level::of(0.0).build());
    assert_eq!(net.level(air).absolute_tolerance, Some(0.0));
    assert_eq!(net.level(air).relative_tolerance, Some(1e-9));
    assert_eq!(net.level(bottles).absolute_tolerance, None);
    assert_eq!(net.level(bottles).relative_tolerance, None);
}

#[test]
fn a_hand_made_level_in_reals_has_both_whether_stated_or_not() {
    let of = |absolute, relative| {
        let keg = keg(absolute, relative).expect("a keg");
        (keg.absolute_tolerance, keg.relative_tolerance)
    };
    assert_eq!(of(None, None), (Some(0.0), Some(1e-9)));
    assert_eq!(of(Some(0.25), None), (Some(0.25), Some(1e-9)));
    assert_eq!(of(Some(0.0), Some(0.25)), (Some(0.0), Some(0.25)));
    let shelf = Level::of(3).coming(1).capacity(5).build();
    let shelf = shelf.expect("a shelf");
    assert_eq!(shelf.absolute_tolerance, None);
    assert_eq!(shelf.relative_tolerance, None);
}

#[test]
fn a_tolerance_no_place_could_have_is_refused() {
    for (absolute, relative, words) in [
        (
            Some(-0.25),
            None,
            "a level says that the absolute tolerance is -0.25: only what is present, the \
             minimum and the capacity may be below 0",
        ),
        (
            Some(f64::NAN),
            None,
            "a level says that the absolute tolerance is nan: a real number is finite",
        ),
        (
            None,
            Some(f64::INFINITY),
            "a level says that the relative tolerance is inf: a real number is finite",
        ),
        (
            None,
            Some(1e-10),
            "a level says that the relative tolerance is 1e-10: it is no less than 1e-09",
        ),
        (
            None,
            Some(1.0),
            "a level says that the relative tolerance is 1.0: it is a share, less than 1",
        ),
        (
            Some(1.75),
            None,
            "a level says that the absolute tolerance 1.75 and the relative tolerance 1e-09 \
             allow a difference of 1.750000004 at the capacity 4.0 and the minimum 0.5, which is \
             not less than half of what lies between them, so that one number could be the same \
             amount as both: count from another origin",
        ),
    ] {
        let refused = keg(absolute, relative).expect_err("no place has it");
        assert_eq!(refused.to_string(), words);
    }
    assert!(keg(Some(1.7499), None).is_ok());
    let refused = keg(Some(1.0), Some(0.25)).expect_err("2.0 is allowed");
    assert_eq!(
        refused.reasons,
        [LevelRefusal::TolerancesTooLarge {
            absolute_tolerance: 1.0,
            relative_tolerance: 0.25,
            allowed: 2.0,
            capacity: 4.0,
            minimum: 0.5,
        }]
    );
}

#[test]
fn they_are_looked_at_after_what_is_coming_and_before_what_is_available() {
    let said = |coming, available| {
        let level = Level::of(1.5)
            .coming(coming)
            .minimum(0.5)
            .available(available)
            .relative_tolerance(0.0);
        level.build().expect_err("its contradictions").to_string()
    };
    let coming = "a level without a capacity has 0.25 coming: room is reserved under a capacity \
                  alone";
    let tolerance = "a level says that the relative tolerance is 0.0: it is no less than 1e-09";
    let available = "a level of 1.5 present and minimum 0.5 has 1.0 available, what is present \
                     above its minimum, not 9.0";
    assert_eq!(said(0.25, 1.0), format!("{coming}; also, {tolerance}"));
    assert_eq!(said(0.0, 9.0), format!("{tolerance}; also, {available}"));
}
