//! Minus zero is kept as zero in every figure of a level made by hand, as it
//! is wherever else a number of a quantitative place enters: stated, worked
//! out, and in the words of a refusal.

use petritype::{Level, LevelBuilder, LevelRefusal};

/// Every figure a level has, but for its relative tolerance, which is never 0.
fn figures(level: &Level<f64>) -> Vec<f64> {
    let always = [
        level.amount,
        level.out,
        level.coming,
        level.minimum,
        level.available,
    ];
    let some = [
        level.capacity,
        level.room,
        level.reading,
        level.absolute_tolerance,
    ];
    always
        .into_iter()
        .chain(some.into_iter().flatten())
        .collect()
}

fn all_are_zero(made: LevelBuilder<f64>) {
    let level = made.build().expect("a level");
    for figure in figures(&level) {
        assert_eq!(figure.to_bits(), 0.0_f64.to_bits(), "{level:?}");
    }
}

#[test]
fn each_figure_stated_as_minus_zero_is_zero() {
    let empty = || Level::of(0.0).capacity(0.0);
    all_are_zero(Level::of(-0.0).capacity(0.0));
    all_are_zero(empty().out(-0.0));
    all_are_zero(empty().coming(-0.0));
    all_are_zero(empty().minimum(-0.0));
    all_are_zero(empty().capacity(-0.0));
    all_are_zero(empty().available(-0.0));
    all_are_zero(empty().room(-0.0));
    all_are_zero(empty().reading(-0.0));
    all_are_zero(empty().absolute_tolerance(-0.0));
}

#[test]
fn every_figure_at_once_and_those_worked_out_are_zero() {
    let stated = Level::of(-0.0)
        .out(-0.0)
        .coming(-0.0)
        .minimum(-0.0)
        .capacity(-0.0)
        .available(-0.0)
        .room(-0.0)
        .reading(-0.0);
    all_are_zero(stated);
    all_are_zero(Level::of(-0.0).minimum(-0.0).capacity(-0.0));
}

#[test]
fn a_refusal_tells_it_as_zero() {
    let refused = Level::of(-0.0)
        .available(1.0)
        .relative_tolerance(-0.0)
        .build();
    let refused = refused.expect_err("nothing is available");
    assert_eq!(
        refused.to_string(),
        "a level says that the relative tolerance is 0.0: it is no less than 1e-09; also, a level \
         of 0.0 present and minimum 0.0 has 0.0 available, what is present above its minimum, not \
         1.0"
    );
    let [
        _,
        LevelRefusal::AvailableDiffers {
            amount, expected, ..
        },
    ] = refused.reasons[..]
    else {
        panic!("{refused:?}")
    };
    assert_eq!([amount, expected].map(f64::to_bits), [0, 0]);
}

#[test]
fn a_number_below_0_stays_as_it_is() {
    let least = -f64::from_bits(1);
    let level = Level::of(least).minimum(-1.0).build().expect("a level");
    assert_eq!(level.amount.to_bits(), least.to_bits());
}
