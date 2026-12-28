//! A real quantitative place always has two tolerances: an absolute one, in
//! the place's own unit, 0 unless declared, and a relative one, a share, 1e-9
//! unless declared. What may be declared, and what is refused, in whole
//! messages (`NetBuilder::absolute_tolerance`, `NetBuilder::relative_tolerance`).
//! One on a whole place or a place of tokens does not compile
//! (`tests/ui/fail_tolerance_on_a_place_that_is_not_real.rs`).

use petritype::{BuildError, NetBuilder, QuantityRef};

/// What is declared of a real place named `Syrup`.
#[derive(Clone, Copy, Default)]
struct Declared {
    number: f64,
    minimum: f64,
    capacity: Option<f64>,
    absolute: Option<f64>,
    relative: Option<f64>,
}

impl Declared {
    fn on(self, b: &mut NetBuilder) -> QuantityRef<f64> {
        let syrup = b.quantitative_place("Syrup");
        b.seed_amount(syrup, self.number);
        b.minimum(syrup, self.minimum);
        if let Some(capacity) = self.capacity {
            b.capacity(syrup, capacity);
        }
        if let Some(tolerance) = self.absolute {
            b.absolute_tolerance(syrup, tolerance);
        }
        if let Some(tolerance) = self.relative {
            b.relative_tolerance(syrup, tolerance);
        }
        syrup
    }

    /// The absolute and the relative tolerance of the place built, or why it is
    /// refused, in words after its name.
    fn kept(self) -> Result<[f64; 2], String> {
        let mut b = NetBuilder::new();
        let syrup = self.on(&mut b);
        match b.build() {
            Ok(net) => {
                let level = net.level(syrup);
                let both = [level.absolute_tolerance, level.relative_tolerance];
                Ok(both.map(|tolerance| tolerance.expect("a real place has it")))
            }
            Err(refused @ BuildError::QuantitativePlaceRefused { .. }) => {
                let words = refused.to_string();
                let words = words.strip_prefix("quantitative place \"Syrup\": ");
                Err(words.expect("it names the place").to_owned())
            }
            Err(other) => panic!("another refusal: {other}"),
        }
    }
}

fn absolute(tolerance: f64) -> Declared {
    Declared {
        absolute: Some(tolerance),
        ..Declared::default()
    }
}

fn relative(tolerance: f64) -> Declared {
    Declared {
        relative: Some(tolerance),
        ..Declared::default()
    }
}

/// Why no place of these limits has these tolerances.
fn too_large(
    [absolute, relative]: [&str; 2],
    allowed: &str,
    [capacity, minimum]: [&str; 2],
) -> String {
    format!(
        "the absolute tolerance {absolute} and the relative tolerance {relative} allow a \
         difference of {allowed} at the capacity {capacity} and the minimum {minimum}, which is \
         not less than half of what lies between them, so that one number could be the same \
         amount as both: count from another origin"
    )
}

#[test]
fn a_real_place_has_both_where_it_declares_neither_and_a_whole_one_has_neither() {
    assert_eq!(Declared::default().kept(), Ok([0.0, 1e-9]));
    let mut b = NetBuilder::new();
    let bottles = b.quantitative_place::<i64>("Bottles");
    let level = b.build().expect("a net").level(bottles);
    assert_eq!(level.absolute_tolerance, None);
    assert_eq!(level.relative_tolerance, None);
}

#[test]
fn a_place_keeps_what_it_declares_and_a_second_word_replaces_the_first() {
    for tolerance in [0.0, 1e-6, 1.0, 5e-324, f64::MAX] {
        assert_eq!(absolute(tolerance).kept(), Ok([tolerance, 1e-9]));
    }
    for tolerance in [1e-9, 1e-6, 0.5, 1.0_f64.next_down()] {
        assert_eq!(relative(tolerance).kept(), Ok([0.0, tolerance]));
    }
    let kept = absolute(-0.0).kept().expect("0");
    assert!(kept[0].is_sign_positive(), "minus zero is kept as zero");
    let mut b = NetBuilder::new();
    let unfit = Declared {
        relative: Some(2.0),
        ..absolute(f64::NAN)
    };
    let syrup = unfit.on(&mut b);
    b.absolute_tolerance(syrup, 0.25);
    b.relative_tolerance(syrup, 0.125);
    let level = b.build().expect("a net").level(syrup);
    assert_eq!(level.absolute_tolerance, Some(0.25));
    assert_eq!(level.relative_tolerance, Some(0.125));
}

#[test]
fn a_tolerance_that_cannot_hold_is_refused_naming_the_place() {
    for (declared, words) in [
        (
            absolute(-0.1),
            "the absolute tolerance is -0.1: it is 0 or more",
        ),
        (
            absolute(f64::INFINITY),
            "the absolute tolerance is inf: a real number is finite",
        ),
        (
            absolute(f64::NAN),
            "the absolute tolerance is nan: a real number is finite",
        ),
        (
            relative(0.0),
            "the relative tolerance is 0.0: it is no less than 1e-09",
        ),
        (
            relative(1e-9_f64.next_down()),
            "the relative tolerance is 9.999999999999999e-10: it is no less than 1e-09",
        ),
        (
            relative(1.0),
            "the relative tolerance is 1.0: it is a share, less than 1",
        ),
        (
            relative(f64::NEG_INFINITY),
            "the relative tolerance is -inf: a real number is finite",
        ),
    ] {
        assert_eq!(declared.kept(), Err(words.to_owned()));
    }
}

#[test]
fn what_they_allow_at_the_limits_is_less_than_half_of_what_lies_between() {
    let within = |tolerances: Declared, minimum, capacity| {
        let declared = Declared {
            minimum,
            capacity: Some(capacity),
            number: minimum,
            ..tolerances
        };
        declared.kept()
    };
    let refused = [
        (
            within(absolute(1.0), 0.0, 2.0),
            too_large(["1.0", "1e-09"], "1.000000002", ["2.0", "0.0"]),
        ),
        (
            within(relative(0.5), 0.0, 2.0),
            too_large(["0.0", "0.5"], "1.0", ["2.0", "0.0"]),
        ),
        (
            within(Declared::default(), 1e9, 1e9 + 2.0),
            too_large(
                ["0.0", "1e-09"],
                "1.0000000020000002",
                ["1000000002.0", "1000000000.0"],
            ),
        ),
    ];
    for (declared, words) in refused {
        assert_eq!(declared, Err(words));
    }
    assert!(within(absolute(0.999), 0.0, 2.0).is_ok());
    assert!(within(relative(0.499), 0.0, 2.0).is_ok());
    assert!(within(Declared::default(), 1e9, 1e9 + 3.0).is_ok());
    assert!(within(Declared::default(), 0.0, 2.0).is_ok(), "from 0");
    for limit in [0.0, 5.0, -1e9] {
        let alone = within(absolute(0.25), limit, limit);
        assert_eq!(alone, Ok([0.25, 1e-9]), "nothing lies between equal ones");
    }
    // The limits are further apart than an `f64` holds, or twice what is
    // allowed is.
    assert!(within(Declared::default(), f64::MIN, f64::MAX).is_ok());
    assert!(within(absolute(f64::MAX), f64::MIN, f64::MAX).is_err());
}

#[test]
fn they_are_told_after_the_limits_and_before_the_initial_number() {
    let declared = |tolerances: Declared, minimum, capacity, number| Declared {
        number,
        minimum,
        capacity: Some(capacity),
        ..tolerances
    };
    let both = Declared {
        relative: Some(1.0),
        ..absolute(-1.0)
    };
    assert_eq!(
        declared(both, 0.0, f64::INFINITY, 3.0).kept(),
        Err(
            "the capacity is inf: a real number is finite; also, the absolute tolerance is \
             -1.0: it is 0 or more; also, the relative tolerance is 1.0: it is a share, less \
             than 1"
                .to_owned()
        )
    );
    assert_eq!(
        declared(absolute(1.0), 0.0, 2.0, 3.0).kept(),
        Err(format!(
            "{}; also, the initial number 3.0 is above the capacity 2.0",
            too_large(["1.0", "1e-09"], "1.000000002", ["2.0", "0.0"])
        ))
    );
    assert_eq!(
        declared(absolute(0.5), 2.0, 1.0, 0.0).kept(),
        Err("the minimum 2.0 is above the capacity 1.0".to_owned()),
        "limits that contradict each other are compared with no tolerance"
    );
    let mut b = NetBuilder::new();
    let nameless = b.quantitative_place("");
    b.absolute_tolerance(nameless, -1.0);
    assert_eq!(
        b.build().expect_err("two reasons").to_string(),
        "quantitative place \"\": the absolute tolerance is -1.0: it is 0 or more; also, it is \
         named by the empty string; a name holds at least one character"
    );
}

/// A tolerance is for what is measured as the net runs, not for what is
/// written down.
#[test]
fn the_declared_numbers_are_compared_exactly() {
    let above = 0.1 + 0.2;
    let number = Declared {
        number: above,
        capacity: Some(0.3),
        ..absolute(1e-6)
    };
    let said = "the initial number 0.30000000000000004 is above the capacity 0.3";
    assert_eq!(number.kept(), Err(said.to_owned()));
    let minimum = Declared {
        minimum: above,
        capacity: Some(0.3),
        ..absolute(1e-6)
    };
    let said = "the minimum 0.30000000000000004 is above the capacity 0.3";
    assert_eq!(minimum.kept(), Err(said.to_owned()));
}

#[test]
#[should_panic(expected = "absolute_tolerance: this handle points at place #0 of net #")]
fn another_builder_s_handle_is_refused_as_it_is_used() {
    let syrup = NetBuilder::new().quantitative_place::<f64>("Syrup");
    NetBuilder::new().absolute_tolerance(syrup, 0.1);
}

#[test]
#[should_panic(expected = "relative_tolerance: this handle points at place #0 of net #")]
fn another_builder_s_handle_is_refused_for_the_relative_one_too() {
    let syrup = NetBuilder::new().quantitative_place::<f64>("Syrup");
    NetBuilder::new().relative_tolerance(syrup, 0.1);
}
