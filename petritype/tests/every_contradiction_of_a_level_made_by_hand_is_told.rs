//! A level made by hand is refused with every reason, in one order: each
//! figure refused for itself, and then what the others contradict
//! (`LevelBuilder::build`, `LevelRefused`). A figure refused for itself
//! judges no other, and a reason that follows from one told is left out.

use std::fmt::{Debug, Display};

use petritype::{Level, LevelRefusal, LevelRefused};

/// Holds that a level is refused for as many reasons as there are `words`,
/// each with its own in it, and that the refusal joins them.
fn refused_for<Q>(made: Result<Level<Q>, LevelRefused<Q>>, words: &[&str])
where
    Q: Debug,
    LevelRefusal<Q>: Display,
    LevelRefused<Q>: Display,
{
    let refused = made.expect_err("no place has it");
    let told: Vec<_> = refused.reasons.iter().map(ToString::to_string).collect();
    assert_eq!(refused.to_string(), told.join("; also, "));
    let alike = told
        .iter()
        .zip(words)
        .all(|(told, words)| told.contains(words));
    assert!(told.len() == words.len() && alike, "{told:#?}\n{words:#?}");
}

/// [`refused_for`] of the level these steps make.
macro_rules! holds {
    ($made:expr, $words:expr $(,)?) => {
        refused_for($made.build(), $words)
    };
}

#[test]
fn a_shelf_is_told_all_that_is_wrong_with_it_at_once() {
    let refused = Level::of(6).minimum(7).capacity(5).room(1).build();
    let refused: LevelRefused = refused.expect_err("three contradictions");
    assert_eq!(
        refused.reasons,
        [
            LevelRefusal::InvalidCapacity {
                capacity: 5,
                minimum: 7
            },
            LevelRefusal::PresentOverCapacity {
                amount: 6,
                capacity: 5
            },
            LevelRefusal::RoomDiffers {
                room: Some(1),
                expected: Some(0)
            },
        ]
    );
    assert_eq!(
        refused.to_string(),
        "a level of capacity 5 and minimum 7: no minimum is above the capacity; also, a level of \
         6 present is over its capacity of 5; also, a level has a room of 0, its capacity less \
         what is present, out and coming, not 1"
    );
}

#[test]
fn every_figure_refused_for_itself_is_told_in_their_order() {
    let made = Level::of(f64::NAN)
        .relative_tolerance(f64::NAN)
        .absolute_tolerance(-0.5)
        .reading(f64::INFINITY)
        .room(-0.5)
        .available(-2.0)
        .capacity(f64::NAN)
        .minimum(f64::NEG_INFINITY)
        .coming(-1.0)
        .out(-3.0);
    let words = [
        "what is present is nan",
        "what is out is -3.0",
        "what is coming is -1.0",
        "the minimum is -inf",
        "the capacity is nan",
        "what is available is -2.0",
        "the room is -0.5",
        "what is being read is inf",
        "the absolute tolerance is -0.5",
        "the relative tolerance is nan",
    ];
    holds!(made, &words);
}

#[test]
fn what_the_figures_contradict_is_told_in_its_order() {
    let full = Level::of(6.0)
        .minimum(4.0)
        .capacity(5.0)
        .absolute_tolerance(1.0);
    holds!(
        full.available(4.0).room(9.0),
        &[
            "6.0 present is over",
            "the absolute tolerance 1.0 and the relative tolerance 1e-09 allow",
            "has 2.0 available",
            "a room of 0.0",
        ],
    );
    // A room without a capacity follows from nothing coming there, nor the
    // other way round.
    holds!(
        Level::of(3).coming(1).minimum(1).available(3).room(1),
        &["has 1 coming", "has 2 available", "has a room of 1"],
    );
}

#[test]
fn a_figure_refused_for_itself_judges_no_other() {
    let nan = f64::NAN;
    holds!(
        Level::of(nan).minimum(7.0).capacity(5.0),
        &["what is present is nan", "capacity 5.0 and minimum 7.0"],
    );
    holds!(
        Level::of(nan).capacity(5.0).available(1.0).room(1.0),
        &["what is present is nan"],
    );
    holds!(
        Level::of(6).out(-1).capacity(5),
        &["what is out is -1", "6 present is over"],
    );
    holds!(
        Level::of(1).coming(-1).room(1),
        &["what is coming is -1", "has a room of 1"],
    );
    let unbounded = Level::of(1.0).minimum(f64::INFINITY).capacity(5.0);
    holds!(
        unbounded.absolute_tolerance(4.0).available(9.0),
        &["the minimum is inf"],
    );
    // One that is not finite is a capacity all the same.
    let endless = Level::of(1.0).coming(1.0).capacity(nan).room(1.0);
    holds!(endless.absolute_tolerance(4.0), &["the capacity is nan"]);
    holds!(
        Level::of(1).reading(-1).available(9),
        &["what is being read is -1"],
    );
    holds!(Level::of(1).capacity(5).room(-1), &["the room is -1"]);
    holds!(Level::of(1).available(-1), &["what is available is -1"]);
}

#[test]
fn a_reason_that_follows_from_one_told_is_left_out() {
    holds!(Level::of(6).out(1).capacity(5), &["6 present is over"]);
    let crossed = Level::of(1.0).minimum(7.0).capacity(5.0);
    holds!(
        crossed.absolute_tolerance(0.5),
        &["capacity 5.0 and minimum 7.0"]
    );
    // That it is no share follows from no limit, and it is told alone.
    holds!(
        crossed.absolute_tolerance(9.0).relative_tolerance(1.0),
        &[
            "capacity 5.0 and minimum 7.0",
            "the relative tolerance is 1.0"
        ],
    );
    holds!(
        Level::of(1.0)
            .capacity(5.0)
            .absolute_tolerance(9.0)
            .relative_tolerance(1.0),
        &["the relative tolerance is 1.0"],
    );
}
