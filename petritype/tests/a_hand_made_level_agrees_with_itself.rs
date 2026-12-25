//! A level made by hand, to try a designer's function without a net: its
//! figures are whole numbers or reals and agree with one another as those of
//! a place do, a token place's or a quantitative place's (`Level`).

use petritype::{Level, LevelRefused};

/// The figures of a level, each stated: one that is `None` is left out.
#[derive(Clone, Copy)]
struct Figures<Q> {
    amount: Q,
    out: Q,
    coming: Q,
    minimum: Q,
    capacity: Option<Q>,
    available: Q,
    room: Option<Q>,
    reading: Option<Q>,
}

macro_rules! level_of {
    ($q:ty) => {
        impl Figures<$q> {
            fn level(self) -> Result<Level<$q>, LevelRefused<$q>> {
                let mut level = Level::of(self.amount)
                    .out(self.out)
                    .coming(self.coming)
                    .minimum(self.minimum)
                    .available(self.available);
                if let Some(capacity) = self.capacity {
                    level = level.capacity(capacity);
                }
                if let Some(room) = self.room {
                    level = level.room(room);
                }
                if let Some(reading) = self.reading {
                    level = level.reading(reading);
                }
                level.build()
            }

            fn refusal(self) -> String {
                self.level().expect_err("figures no place has").to_string()
            }
        }
    };
}
level_of!(i64);
level_of!(f64);

const KEG: Figures<f64> = Figures {
    amount: 1.5,
    out: 0.5,
    coming: 0.25,
    minimum: 0.5,
    capacity: Some(4.0),
    available: 1.0,
    room: Some(1.75),
    reading: None,
};
const OVERDRAFT: Figures<i64> = Figures {
    amount: -20,
    out: 3,
    coming: 1,
    minimum: -30,
    capacity: Some(-10),
    available: 10,
    room: Some(6),
    reading: None,
};

#[test]
fn a_level_in_reals_is_taken() {
    let level = KEG.level().expect("a keg");
    assert_eq!((level.amount, level.out, level.coming), (1.5, 0.5, 0.25));
    assert_eq!((level.minimum, level.capacity), (0.5, Some(4.0)));
    assert_eq!((level.available, level.room), (1.0, Some(1.75)));
    assert_eq!(level.reading, None);
}

#[test]
fn what_is_present_the_minimum_and_the_capacity_may_be_below_0() {
    let level = OVERDRAFT.level().expect("an overdraft");
    assert_eq!(
        (level.amount, level.minimum, level.capacity),
        (-20, -30, Some(-10))
    );
}

#[test]
fn a_capacity_of_0_is_a_capacity() {
    let closed = Level::of(0)
        .capacity(0)
        .room(0)
        .build()
        .expect("a closed place");
    assert_eq!(closed.room, Some(0));
}

#[test]
fn no_other_figure_may_be_below_0() {
    let below = -0.5;
    for (figures, words) in [
        (Figures { out: below, ..KEG }, "what is out"),
        (
            Figures {
                coming: below,
                ..KEG
            },
            "what is coming",
        ),
        (
            Figures {
                available: below,
                ..KEG
            },
            "what is available",
        ),
        (
            Figures {
                room: Some(below),
                ..KEG
            },
            "the room",
        ),
        (
            Figures {
                reading: Some(below),
                ..KEG
            },
            "what is being read",
        ),
    ] {
        assert_eq!(
            figures.refusal(),
            format!(
                "a level says that {words} is -0.5: only what is present, the minimum and the \
                 capacity may be below 0"
            )
        );
    }
}

#[test]
fn a_figure_that_is_not_finite_is_refused() {
    let nan = Figures {
        amount: f64::NAN,
        ..KEG
    };
    assert_eq!(
        nan.refusal(),
        "a level says that what is present is nan: a real number is finite"
    );
    let endless = Figures {
        capacity: Some(f64::INFINITY),
        ..KEG
    };
    assert_eq!(
        endless.refusal(),
        "a level says that the capacity is inf: a real number is finite"
    );
}

#[test]
fn the_figures_are_looked_at_in_their_order() {
    let both = Figures {
        out: -1.0,
        reading: Some(f64::NAN),
        ..KEG
    };
    let below_0 = "only what is present, the minimum and the capacity may be below 0";
    assert_eq!(
        both.refusal(),
        format!(
            "a level says that what is out is -1.0: {below_0}; also, a level says that what is \
             being read is nan: a real number is finite"
        )
    );
    let turned = Figures {
        out: f64::NAN,
        reading: Some(-1.0),
        ..KEG
    };
    assert_eq!(
        turned.refusal(),
        format!(
            "a level says that what is out is nan: a real number is finite; also, a level says \
             that what is being read is -1.0: {below_0}"
        )
    );
}

#[test]
fn figures_that_contradict_each_other_are_refused_for_every_reason() {
    for (figures, words) in [
        (
            Figures {
                minimum: 5.0,
                ..KEG
            },
            "a level of capacity 4.0 and minimum 5.0: no minimum is above the capacity; also, a \
             level of 1.5 present and minimum 5.0 has 0.0 available, what is present above its \
             minimum, not 1.0",
        ),
        (
            Figures { amount: 4.5, ..KEG },
            "a level of 4.5 present is over its capacity of 4.0; also, a level of 4.5 present and \
             minimum 0.5 has 4.0 available, what is present above its minimum, not 1.0; also, a \
             level has a room of 0.0, its capacity less what is present, out and coming, not 1.75",
        ),
        (
            Figures {
                capacity: None,
                room: None,
                ..KEG
            },
            "a level without a capacity has 0.25 coming: room is reserved under a capacity alone",
        ),
        (
            Figures {
                available: 1.5,
                ..KEG
            },
            "a level of 1.5 present and minimum 0.5 has 1.0 available, what is present above its \
             minimum, not 1.5",
        ),
        (
            Figures {
                room: Some(1.5),
                ..KEG
            },
            "a level has a room of 1.75, its capacity less what is present, out and coming, not \
             1.5",
        ),
        (
            Figures {
                capacity: None,
                coming: 0.0,
                ..KEG
            },
            "a level without a capacity has a room of 1.75: room is under a capacity alone",
        ),
    ] {
        assert_eq!(figures.refusal(), words);
    }
    assert_eq!(
        Figures {
            out: 11,
            ..OVERDRAFT
        }
        .refusal(),
        "a level of -20 present and 11 out is over its capacity of -10: a place holds both within \
         it; also, a level has a room of 0, its capacity less what is present, out and coming, not \
         6"
    );
}

#[test]
fn what_is_read_leaves_less_available_where_it_is_above_the_minimum() {
    let read = |reading, available| Figures {
        reading: Some(reading),
        available,
        ..KEG
    };
    assert_eq!(read(1.25, 0.25).level().unwrap().reading, Some(1.25));
    assert!(read(0.25, 1.0).level().is_ok(), "the minimum is the larger");
    assert!(read(2.0, 0.0).level().is_ok());
    assert_eq!(
        read(1.25, 1.0).refusal(),
        "a level of 1.5 present, minimum 0.5 and 1.25 being read has 0.25 available, what is \
         present above its minimum and what is being read, not 1.0"
    );
}

#[test]
fn nothing_read_and_0_read_differ_at_a_minimum_below_0() {
    let balance = |available, reading: Option<i64>| {
        let level = Level::of(100).minimum(-500).available(available);
        reading
            .map_or(level, |reading| level.reading(reading))
            .build()
    };
    assert!(balance(600, None).is_ok());
    assert!(balance(100, Some(0)).is_ok());
    let said = |available, reading| balance(available, reading).unwrap_err().to_string();
    assert!(said(100, None).contains("has 600 available"));
    assert!(said(600, Some(0)).contains("has 100 available"));
}

#[test]
fn the_room_of_a_level_in_reals_is_reckoned_in_its_stated_order() {
    let with = |room| Figures {
        amount: 0.1,
        out: 0.1,
        coming: 0.1,
        minimum: 0.0,
        capacity: Some(0.5),
        available: 0.1,
        room: Some(room),
        reading: None,
    };
    assert!(with(0.200_000_000_000_000_04).level().is_ok());
    assert!(
        with(0.2)
            .refusal()
            .contains("has a room of 0.20000000000000004")
    );
}

/// 0.3 out of a full 0.9 leaves 0.6000000000000001, and the two add up to a
/// step past 0.9.
#[test]
fn what_is_present_and_out_may_pass_the_capacity_in_reals_as_rounding_makes_it() {
    let left = 0.9 - 0.3;
    assert!(left + 0.3 > 0.9);
    let level = Level::of(left).out(0.3).capacity(0.9).room(0.0).build();
    assert!(level.is_ok());
}

/// What firings took of a place that may go far below 0 can pass the range,
/// and is handed as its end, while the room is reckoned with all of it.
#[test]
fn a_count_handed_as_the_end_of_the_range_may_leave_less_room_than_it_shows() {
    let with_out = |out| {
        Level::of(i64::MIN)
            .out(out)
            .minimum(i64::MIN)
            .capacity(i64::MAX)
            .room(5)
            .build()
    };
    assert!(with_out(i64::MAX).is_ok());
    let refused = with_out(i64::MAX - 1).unwrap_err();
    assert!(refused.to_string().contains("has a room of"), "{refused}");
}
