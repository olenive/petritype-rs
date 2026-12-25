//! A real quantitative place may declare a tolerance, one number in the
//! place's own unit: two amounts no more than it apart are the same amount
//! there. What may be declared, and what is refused, in whole messages
//! (`NetBuilder::tolerance`). One on a whole place or a place of tokens does
//! not compile (`tests/ui/fail_tolerance_on_a_place_that_is_not_real.rs`).

use petritype::{BuildError, NetBuilder, QuantityRef};

/// What is declared of a real place named `Syrup`.
#[derive(Clone, Copy, Default)]
struct Declared {
    number: f64,
    minimum: f64,
    capacity: Option<f64>,
    tolerance: Option<f64>,
}

impl Declared {
    fn on(self, b: &mut NetBuilder) -> QuantityRef<f64> {
        let syrup = b.quantitative_place("Syrup");
        b.seed_amount(syrup, self.number);
        b.minimum(syrup, self.minimum);
        if let Some(capacity) = self.capacity {
            b.capacity(syrup, capacity);
        }
        if let Some(tolerance) = self.tolerance {
            b.tolerance(syrup, tolerance);
        }
        syrup
    }

    /// The tolerance of the place built, or why it is refused, in words.
    fn kept(self) -> Result<Option<f64>, String> {
        let mut b = NetBuilder::new();
        let syrup = self.on(&mut b);
        match b.build() {
            Ok(net) => Ok(net.level(syrup).tolerance),
            Err(refused @ BuildError::QuantitativePlaceRefused { .. }) => Err(refused.to_string()),
            Err(other) => panic!("another refusal: {other}"),
        }
    }
}

fn of(tolerance: f64) -> Declared {
    Declared {
        tolerance: Some(tolerance),
        ..Declared::default()
    }
}

#[test]
fn none_is_declared_unless_said() {
    assert_eq!(Declared::default().kept(), Ok(None));
    let mut b = NetBuilder::new();
    let bottles = b.quantitative_place::<i64>("Bottles");
    assert_eq!(b.build().expect("a net").level(bottles).tolerance, None);
}

#[test]
fn a_place_keeps_its_tolerance_and_a_second_word_on_it_replaces_the_first() {
    for tolerance in [1e-6, 1.0, 5e-324, f64::MAX] {
        assert_eq!(of(tolerance).kept(), Ok(Some(tolerance)));
    }
    let mut b = NetBuilder::new();
    let syrup = of(f64::NAN).on(&mut b);
    b.tolerance(syrup, 0.25);
    let level = b.build().expect("a net").level(syrup);
    assert_eq!(level.tolerance, Some(0.25));
}

#[test]
fn a_tolerance_that_cannot_hold_is_refused_naming_the_place() {
    let within = |tolerance, minimum, capacity| Declared {
        minimum,
        capacity: Some(capacity),
        number: minimum,
        ..of(tolerance)
    };
    for (declared, words) in [
        (of(0.0), "the tolerance is 0.0: it is above 0"),
        (of(-0.0), "the tolerance is 0.0: it is above 0"),
        (of(-0.1), "the tolerance is -0.1: it is above 0"),
        (
            of(f64::INFINITY),
            "the tolerance is inf: a real number is finite",
        ),
        (
            of(f64::NEG_INFINITY),
            "the tolerance is -inf: a real number is finite",
        ),
        (
            of(f64::NAN),
            "the tolerance is nan: a real number is finite",
        ),
        (
            within(1.0, 0.0, 2.0),
            "the tolerance 1.0 is not less than half the difference between the capacity 2.0 and \
             the minimum 0.0, so that one number could be within it of both limits",
        ),
        (
            within(0.75, 0.5, 2.0),
            "the tolerance 0.75 is not less than half the difference between the capacity 2.0 and \
             the minimum 0.5, so that one number could be within it of both limits",
        ),
        (
            within(1e-9, 0.0, 0.0),
            "the tolerance 1e-09 is not less than half the difference between the capacity 0.0 \
             and the minimum 0.0, so that one number could be within it of both limits",
        ),
    ] {
        assert_eq!(
            declared.kept(),
            Err(format!("quantitative place \"Syrup\": {words}"))
        );
    }
}

/// The largest that may be declared and the smallest that may not are a step
/// of an `f64` apart.
#[test]
fn it_is_less_than_half_of_the_capacity_less_the_minimum_by_any_step() {
    for (minimum, capacity, half) in [
        (0.0, 2.0, 1.0),
        (0.5, 2.0, 0.75),
        (-3.0, -1.0, 1.0),
        (0.0, 1e-323, 5e-324),
        (0.0, 1e300, 5e299),
    ] {
        let fits = |tolerance: f64| {
            let declared = Declared {
                number: minimum,
                minimum,
                capacity: Some(capacity),
                ..of(tolerance)
            };
            declared.kept().is_ok()
        };
        let below = f64::next_down(half);
        assert!(below == 0.0 || fits(below), "{below}");
        assert!(!fits(half) && !fits(half.next_up()), "{half}");
    }
}

/// The two limits are further apart than an `f64` holds, and so are two
/// tolerances above half of the range: such a one is refused, though it may
/// be a little less than half of them.
#[test]
fn twice_the_tolerance_or_the_limits_apart_may_be_past_the_range() {
    let half = f64::MAX / 2.0;
    for (tolerance, fits) in [(f64::MAX, false), (half.next_up(), false), (half, true)] {
        let declared = Declared {
            minimum: f64::MIN,
            capacity: Some(f64::MAX),
            ..of(tolerance)
        };
        assert_eq!(declared.kept().is_ok(), fits, "{tolerance}");
    }
}

#[test]
fn it_is_told_after_the_limits_and_before_the_initial_number() {
    let declared = |tolerance, minimum, capacity, number| Declared {
        number,
        minimum,
        capacity: Some(capacity),
        ..of(tolerance)
    };
    assert_eq!(
        declared(0.0, 0.0, f64::INFINITY, 3.0).kept(),
        Err(
            "quantitative place \"Syrup\": the capacity is inf: a real number is finite; also, \
             the tolerance is 0.0: it is above 0"
                .to_owned()
        )
    );
    assert_eq!(
        declared(1.0, 0.0, 2.0, 3.0).kept(),
        Err(
            "quantitative place \"Syrup\": the tolerance 1.0 is not less than half the \
             difference between the capacity 2.0 and the minimum 0.0, so that one number could \
             be within it of both limits; also, the initial number 3.0 is above the capacity 2.0"
                .to_owned()
        )
    );
    assert_eq!(
        declared(0.5, 2.0, 1.0, 0.0).kept(),
        Err("quantitative place \"Syrup\": the minimum 2.0 is above the capacity 1.0".to_owned()),
        "limits that contradict each other are compared with no tolerance"
    );
    let mut b = NetBuilder::new();
    let nameless = b.quantitative_place("");
    b.tolerance(nameless, -1.0);
    assert_eq!(
        b.build().expect_err("two reasons").to_string(),
        "quantitative place \"\": the tolerance is -1.0: it is above 0; also, it is named by the \
         empty string; a name holds at least one character"
    );
}

/// The tolerance is for what is measured as the net runs, not for what is
/// written down.
#[test]
fn the_declared_numbers_are_compared_exactly() {
    let above = 0.1 + 0.2;
    let number = Declared {
        number: above,
        capacity: Some(0.3),
        ..of(1e-6)
    };
    assert_eq!(
        number.kept(),
        Err(
            "quantitative place \"Syrup\": the initial number 0.30000000000000004 is above the \
             capacity 0.3"
                .to_owned()
        )
    );
    let minimum = Declared {
        minimum: above,
        capacity: Some(0.3),
        ..of(1e-6)
    };
    assert_eq!(
        minimum.kept(),
        Err(
            "quantitative place \"Syrup\": the minimum 0.30000000000000004 is above the capacity \
             0.3"
            .to_owned()
        )
    );
}

#[test]
#[should_panic(expected = "tolerance: this handle points at place #0 of net #")]
fn another_builder_s_handle_is_refused_as_it_is_used() {
    let syrup = NetBuilder::new().quantitative_place::<f64>("Syrup");
    NetBuilder::new().tolerance(syrup, 0.1);
}
