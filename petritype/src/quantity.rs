//! The arithmetic of a quantitative place, which holds one number in place
//! of tokens.
//!
//! Pure functions of numbers: no net, place or arc is read here. A number is
//! an `i64`, whole, or a finite `f64`, real ([`Quantity`]), settled as it
//! enters ([`QuantitySealed::settled`]), so that a real is never minus zero.
//!
//! The Python library works out the same figures and agrees with these to
//! the bit, so the order of every sum and difference is part of what a
//! function answers:
//!
//! - a whole number is reckoned exactly, in an `i128`, and only a figure
//!   handed on is brought within the range of an `i64`;
//! - a real is reckoned in `f64`, one operation after another, in the order
//!   the function states. A difference, or a sum that ends at a place's
//!   number, that passes the range is taken as its end before the next
//!   operation. No multiply and add is fused, and no sum compensates for
//!   rounding.

// The engine does not call this yet: the piece that first does removes this
// one attribute.
#![cfg_attr(
    not(test),
    expect(dead_code, reason = "the engine does not hold quantitative places yet")
)]

use std::fmt;
use std::ops::{Add, Sub};

// ----- the numbers ----------------------------------------------------------------

/// The type of number a quantitative place holds: `i64`, a whole number, or
/// `f64`, a real, and no other.
pub(crate) trait Quantity: QuantitySealed {}

impl Quantity for i64 {}
impl Quantity for f64 {}

/// The arithmetic half of [`Quantity`], which seals it.
pub(crate) trait QuantitySealed: Copy + PartialOrd + fmt::Debug {
    /// What sums and differences are reckoned in: wide enough for every
    /// whole one, and `f64` itself for reals.
    type Reckoned: Copy
        + PartialOrd
        + fmt::Debug
        + Add<Output = Self::Reckoned>
        + Sub<Output = Self::Reckoned>;

    /// 0.
    const ZERO: Self;
    /// The upper end of the range.
    const HIGHEST: Self;

    /// This number as a place keeps it, minus zero as zero; `None` for a
    /// real that is not finite.
    fn settled(self) -> Option<Self>;

    /// This number, to reckon with.
    fn reckoned(self) -> Self::Reckoned;

    /// `figure`, the outcome of one operation, as the next is given it: a
    /// whole number as it is, and a real within the range, so that no later
    /// one meets an infinity less an infinity.
    fn step(figure: Self::Reckoned) -> Self::Reckoned;

    /// `figure`, or the end of the range where it would pass it.
    fn within(figure: Self::Reckoned) -> Self;

    /// This number in writing: a whole number's digits, and a real as
    /// Python's `repr` writes it, the fewest digits that read back as the
    /// same `f64`.
    fn text(self) -> String;
}

impl QuantitySealed for i64 {
    type Reckoned = i128;

    const ZERO: Self = 0;
    const HIGHEST: Self = i64::MAX;

    fn settled(self) -> Option<Self> {
        Some(self)
    }

    fn reckoned(self) -> i128 {
        i128::from(self)
    }

    fn step(figure: i128) -> i128 {
        figure
    }

    fn within(figure: i128) -> Self {
        // Clamped to the range of an `i64`, so the cast loses nothing.
        figure.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
    }

    fn text(self) -> String {
        self.to_string()
    }
}

impl QuantitySealed for f64 {
    type Reckoned = f64;

    const ZERO: Self = 0.0;
    const HIGHEST: Self = f64::MAX;

    fn settled(self) -> Option<Self> {
        // Minus zero plus zero is zero, and every other number is itself.
        self.is_finite().then_some(self + 0.0)
    }

    fn reckoned(self) -> f64 {
        self
    }

    fn step(figure: f64) -> f64 {
        Self::within(figure)
    }

    fn within(figure: f64) -> Self {
        figure.clamp(f64::MIN, f64::MAX)
    }

    fn text(self) -> String {
        if self.is_nan() {
            return "nan".to_owned();
        }
        let real = self + 0.0; // minus zero is written as zero
        let scientific = format!("{real:e}");
        let Some((digits, exponent)) = scientific
            .split_once('e')
            .and_then(|(digits, exponent)| Some((digits, exponent.parse::<i32>().ok()?)))
        else {
            return scientific; // an infinity: "inf" or "-inf"
        };
        if !(-4..16).contains(&exponent) {
            return format!("{digits}e{exponent:+03}");
        }
        let plain = real.to_string();
        if plain.contains('.') {
            plain
        } else {
            format!("{plain}.0")
        }
    }
}

/// `whole` as a real, for which a whole number serves where an `f64` holds
/// it exactly; `None` where none does.
pub(crate) fn real_from_whole(whole: i64) -> Option<f64> {
    let real = whole as f64;
    // Compared as `i128`: 2^63, the nearest to `i64::MAX`, is past an `i64`.
    (real as i128 == i128::from(whole)).then_some(real)
}

/// The larger of two figures.
fn larger<T: PartialOrd>(first: T, second: T) -> T {
    if second > first { second } else { first }
}

/// `amount`, to reckon with, 0 where there is none.
fn or_zero<Q: Quantity>(amount: Option<Q>) -> Q::Reckoned {
    amount.unwrap_or(Q::ZERO).reckoned()
}

/// Why numbers cannot serve as they are given. Its text is the Python
/// library's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum QuantityContradiction<Q> {
    /// `value`, given for `what`, is an infinity or not a number.
    NotFinite { what: &'static str, value: Q },
    /// A place's minimum is above its capacity.
    MinimumAboveCapacity { minimum: Q, capacity: Q },
    /// A place's initial number is above its capacity.
    NumberAboveCapacity { number: Q, capacity: Q },
}

impl<Q: Quantity> fmt::Display for QuantityContradiction<Q> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::NotFinite { what, value } => {
                write!(f, "{what} is {}: a real number is finite", value.text())
            }
            Self::MinimumAboveCapacity { minimum, capacity } => write!(
                f,
                "the minimum {} is above the capacity {}",
                minimum.text(),
                capacity.text()
            ),
            Self::NumberAboveCapacity { number, capacity } => write!(
                f,
                "the initial number {} is above the capacity {}",
                number.text(),
                capacity.text()
            ),
        }
    }
}

/// `value`, called `what` where it is refused, as a place keeps it.
pub(crate) fn settled_number<Q: Quantity>(
    value: Q,
    what: &'static str,
) -> Result<Q, QuantityContradiction<Q>> {
    value
        .settled()
        .ok_or(QuantityContradiction::NotFinite { what, value })
}

// ----- a place's declaration ------------------------------------------------------

/// What bounds the number of a quantitative place, as the place declares it:
/// its minimum, which may be below 0, and its capacity, `None` where it
/// declares none. The minimum is no more than the capacity, which may then
/// be 0 or below.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct QuantityLimits<Q> {
    minimum: Q,
    capacity: Option<Q>,
}

impl<Q: Quantity> QuantityLimits<Q> {
    /// The limits a place declares, or the first contradiction among them.
    pub(crate) fn new(minimum: Q, capacity: Option<Q>) -> Result<Self, QuantityContradiction<Q>> {
        let minimum = settled_number(minimum, "the minimum")?;
        let capacity = capacity
            .map(|capacity| settled_number(capacity, "the capacity"))
            .transpose()?;
        match capacity {
            Some(capacity) if minimum > capacity => {
                Err(QuantityContradiction::MinimumAboveCapacity { minimum, capacity })
            }
            _ => Ok(Self { minimum, capacity }),
        }
    }

    /// `number` as the initial number of a place with these limits: within
    /// the capacity, and it may be below the minimum.
    pub(crate) fn initial(&self, number: Q) -> Result<Q, QuantityContradiction<Q>> {
        let number = settled_number(number, "the initial number")?;
        match self.capacity {
            Some(capacity) if number > capacity => {
                Err(QuantityContradiction::NumberAboveCapacity { number, capacity })
            }
            _ => Ok(number),
        }
    }

    /// The most the place may hold: its capacity, or the upper end of the
    /// range where it declares none.
    fn top(&self) -> Q {
        self.capacity.unwrap_or(Q::HIGHEST)
    }
}

// ----- what firings hold ----------------------------------------------------------

/// What one firing, reserved, in flight or between tries, holds at one
/// quantitative place. Kept per firing and added up afresh, never as a
/// running total, which in reals would not return to where it was.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct QuantityHold<Q> {
    /// What it took, which is out.
    pub(crate) take: Q,
    /// The room it reserved beyond its take.
    pub(crate) coming: Q,
    /// What it reads until it ends, `None` for nothing.
    pub(crate) read: Option<Q>,
    /// Whether its take was made before the place's number was last set, so
    /// that the number no longer counts it.
    pub(crate) before_set: bool,
}

impl<Q: Quantity> QuantityHold<Q> {
    /// What a firing holds from its first moment: its `take` is out, room is
    /// reserved for its `put` and its `read` holds, each `None` where it has
    /// none. An amount left to the transition function is put as the most it
    /// may be.
    pub(crate) fn of_firing(take: Option<Q>, put: Option<Q>, read: Option<Q>) -> Self {
        Self {
            take: take.unwrap_or(Q::ZERO),
            coming: Q::within(reserved(take, put)),
            read,
            before_set: false,
        }
    }

    /// This hold once the place's number is set: what the firing had taken
    /// stays out beside the number set, no longer in it.
    pub(crate) fn as_a_set_leaves(self) -> Self {
        Self {
            before_set: true,
            ..self
        }
    }
}

/// The room a firing reserves in a place: its put less its take there, never
/// below 0, so that the larger of the two is held, not the sum.
fn reserved<Q: Quantity>(take: Option<Q>, put: Option<Q>) -> Q::Reckoned {
    larger(or_zero(put) - or_zero(take), Q::ZERO.reckoned())
}

/// `amounts` added up: from 0, in the order given, one addition after
/// another. Not `Iterator::sum`, whose start for reals may be minus zero. A
/// real total past the range is an infinity, which a difference then takes
/// to the end of the range ([`QuantitySealed::step`]).
pub(crate) fn total<Q: Quantity>(amounts: impl IntoIterator<Item = Q>) -> Q::Reckoned {
    amounts
        .into_iter()
        .fold(Q::ZERO.reckoned(), |total, amount| {
            total + amount.reckoned()
        })
}

// ----- the level ------------------------------------------------------------------

/// What stands at a quantitative place, as its limits judge it. `out` and
/// `coming` may be past the range, and `coming` is counted also where no
/// capacity is declared, since the range then bounds the place.
/// [`level`](Self::level) gives the figures to hand on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct QuantityStanding<Q: Quantity> {
    limits: QuantityLimits<Q>,
    /// What is present.
    amount: Q::Reckoned,
    /// What firings took.
    out: Q::Reckoned,
    /// The room they reserved beyond that.
    coming: Q::Reckoned,
    /// The most that is being read, `None` where nothing is.
    reading: Option<Q>,
}

/// The figures of a quantitative place's level. `amount`, `minimum` and
/// `capacity` may be below 0; no other may. A figure that would pass the
/// range is handed as its end. It has one figure more than the
/// [`Level`](crate::binding_function::Level) a binding function is handed:
/// `reading`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct QuantityLevel<Q> {
    /// What is present.
    pub(crate) amount: Q,
    /// What firings reserved, in flight or between tries took.
    pub(crate) out: Q,
    /// The room coming, 0 at a place without a capacity.
    pub(crate) coming: Q,
    pub(crate) minimum: Q,
    pub(crate) capacity: Option<Q>,
    /// `amount` less the minimum, or less the most that is being read there
    /// where something is and that is larger.
    pub(crate) available: Q,
    /// The capacity less `amount`, `out` and `coming`; `None` without a
    /// capacity.
    pub(crate) room: Option<Q>,
    /// The most that is being read, `None` where nothing is.
    pub(crate) reading: Option<Q>,
}

impl<Q: Quantity> QuantityStanding<Q> {
    /// What stands at a place that keeps `number` while firings hold
    /// `holds`, given in the order they are added in: that of the firings'
    /// ids, at a port those of the port's own net first and then those of
    /// the net around.
    ///
    /// What is present is the number less what is out, one subtraction of
    /// the total; what was taken before a set is out and no longer in the
    /// number. An earlier firing of an enabling degree is one of `holds`.
    pub(crate) fn new<'a>(
        limits: QuantityLimits<Q>,
        number: Q,
        holds: impl IntoIterator<Item = &'a QuantityHold<Q>> + Clone,
    ) -> Self
    where
        Q: 'a,
    {
        let each = || holds.clone().into_iter();
        let in_the_number = each().filter(|hold| !hold.before_set).map(|hold| hold.take);
        Self {
            limits,
            amount: Q::step(number.reckoned() - total(in_the_number)),
            out: total(each().map(|hold| hold.take)),
            coming: total(each().map(|hold| hold.coming)),
            reading: each().filter_map(|hold| hold.read).reduce(larger),
        }
    }

    /// This as a transition's own fixed amounts there leave it: its `take`
    /// gone from what is present and its room given back; its `put`, or the
    /// most it leaves to the transition function, less that take, added last
    /// to what is coming; and its `read` counted among the reads. A named
    /// amount is no part of this.
    pub(crate) fn as_own_arcs_leave(
        &self,
        take: Option<Q>,
        put: Option<Q>,
        read: Option<Q>,
    ) -> Self {
        Self {
            amount: Q::step(self.amount - or_zero(take)),
            coming: self.coming + reserved(take, put),
            reading: self.reading.into_iter().chain(read).reduce(larger),
            ..*self
        }
    }

    /// What is present above `floor`, 0 where that is below 0.
    fn above(&self, floor: Q) -> Q {
        larger(Q::within(self.amount - floor.reckoned()), Q::ZERO)
    }

    /// The most that may be taken: what is present less the larger of the
    /// minimum and the most that is being read, 0 where that is below 0.
    /// Where nothing is being read the minimum alone counts, also one below
    /// 0.
    pub(crate) fn available(&self) -> Q {
        let minimum = self.limits.minimum;
        self.above(self.reading.map_or(minimum, |read| larger(minimum, read)))
    }

    /// The most that may be put: the capacity less what is present, less
    /// what is out, less what is coming, in that order, 0 where that is
    /// below 0. Where no capacity is declared the upper end of the range
    /// bounds the place as a capacity does.
    pub(crate) fn room(&self) -> Q {
        let room = Q::step(self.limits.top().reckoned() - self.amount);
        let room = Q::step(room - self.out);
        larger(Q::within(room - self.coming), Q::ZERO)
    }

    /// The figures as they are handed on.
    pub(crate) fn level(&self) -> QuantityLevel<Q> {
        let QuantityLimits { minimum, capacity } = self.limits;
        QuantityLevel {
            amount: Q::within(self.amount),
            out: Q::within(self.out),
            coming: capacity.map_or(Q::ZERO, |_| Q::within(self.coming)),
            minimum,
            capacity,
            available: self.available(),
            room: capacity.map(|_| self.room()),
            reading: self.reading,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LARGEST: f64 = f64::MAX;

    fn limits<Q: Quantity>(minimum: Q, capacity: Option<Q>) -> QuantityLimits<Q> {
        QuantityLimits::new(minimum, capacity).expect("limits a place may have")
    }

    // ----- the numbers and a place's declaration -----

    #[test]
    fn a_whole_number_is_any_i64_and_a_real_any_finite_f64() {
        for whole in [0, 5, -7, i64::MAX, i64::MIN] {
            assert_eq!(whole.settled(), Some(whole));
        }
        for real in [0.0, 0.1, -1e308, 5e-324, LARGEST] {
            assert_eq!(real.settled(), Some(real));
        }
        for (value, words) in [
            (f64::INFINITY, "the amount is inf: a real number is finite"),
            (
                f64::NEG_INFINITY,
                "the amount is -inf: a real number is finite",
            ),
            (f64::NAN, "the amount is nan: a real number is finite"),
        ] {
            let refused = settled_number(value, "the amount").unwrap_err();
            assert_eq!(refused.to_string(), words);
        }
    }

    #[test]
    fn minus_zero_is_kept_as_zero_wherever_a_number_enters() {
        let zero = 0.0_f64.to_bits();
        assert_eq!((-0.0_f64).settled().map(f64::to_bits), Some(zero));
        let place = limits(-0.0, Some(-0.0));
        assert_eq!(place.minimum.to_bits(), zero);
        assert_eq!(place.capacity.map(f64::to_bits), Some(zero));
        assert_eq!(place.initial(-0.0).map(f64::to_bits), Ok(zero));
    }

    #[test]
    fn a_whole_number_serves_for_a_real_where_an_f64_holds_it_exactly() {
        for (whole, real) in [
            (0, Some(0.0)),
            (3, Some(3.0)),
            (-(1 << 53), Some(-9_007_199_254_740_992.0)),
            ((1 << 53) + 1, None),
            ((1 << 53) + 2, Some(9_007_199_254_740_994.0)),
            (i64::MIN, Some(-9_223_372_036_854_775_808.0)),
            (i64::MAX, None),
        ] {
            assert_eq!(real_from_whole(whole), real, "{whole}");
        }
    }

    #[test]
    fn a_number_is_written_as_python_s_repr_writes_it() {
        for (real, text) in [
            (0.1 + 0.2, "0.30000000000000004"),
            (0.0, "0.0"),
            (-0.0, "0.0"),
            (1.0, "1.0"),
            (-2.5, "-2.5"),
            (123_456_789_012_345.0, "123456789012345.0"),
            (9_999_999_999_999_998.0, "9999999999999998.0"),
            (1e16, "1e+16"),
            (123_456_789_012_345_680.0, "1.2345678901234568e+17"),
            (0.0001, "0.0001"),
            (0.000_099_9, "9.99e-05"),
            (1e-5, "1e-05"),
            (-1.5e-7, "-1.5e-07"),
            (1e100, "1e+100"),
            (LARGEST, "1.7976931348623157e+308"),
            (5e-324, "5e-324"),
        ] {
            assert_eq!(real.text(), text);
        }
        assert_eq!(100.text(), "100");
        assert_eq!(i64::MIN.text(), "-9223372036854775808");
    }

    #[test]
    fn a_minimum_is_no_more_than_the_capacity() {
        for (minimum, capacity) in [
            (0, None),
            (0, Some(0)),
            (-30, Some(-18)),
            (5, Some(5)),
            (5, None),
        ] {
            let place = limits(minimum, capacity);
            assert_eq!((place.minimum, place.capacity), (minimum, capacity));
        }
        let refused = |minimum, capacity| {
            QuantityLimits::new(minimum, capacity)
                .unwrap_err()
                .to_string()
        };
        assert_eq!(
            QuantityLimits::new(0, Some(-18)).unwrap_err().to_string(),
            "the minimum 0 is above the capacity -18"
        );
        assert_eq!(
            refused(0.1 + 0.2, Some(0.3)),
            "the minimum 0.30000000000000004 is above the capacity 0.3"
        );
        assert_eq!(
            refused(f64::NAN, None),
            "the minimum is nan: a real number is finite"
        );
        assert_eq!(
            refused(0.0, Some(f64::INFINITY)),
            "the capacity is inf: a real number is finite"
        );
    }

    #[test]
    fn an_initial_number_is_within_the_capacity_and_may_be_below_the_minimum() {
        assert_eq!(limits(5, None).initial(3), Ok(3));
        assert_eq!(limits(5, Some(10)).initial(10), Ok(10));
        assert_eq!(limits(-30, Some(-18)).initial(-20), Ok(-20));
        assert_eq!(
            limits(-30, Some(-18)).initial(0),
            Err(QuantityContradiction::NumberAboveCapacity {
                number: 0,
                capacity: -18
            }),
            "a capacity below 0 needs its number given"
        );
        let place = limits(0.0, Some(0.3));
        assert_eq!(
            place.initial(0.1 + 0.2).unwrap_err().to_string(),
            "the initial number 0.30000000000000004 is above the capacity 0.3"
        );
        assert_eq!(
            place.initial(f64::INFINITY).unwrap_err().to_string(),
            "the initial number is inf: a real number is finite"
        );
    }

    // ----- what firings hold, and the level -----

    fn take<Q: Quantity>(take: Q) -> QuantityHold<Q> {
        QuantityHold::of_firing(Some(take), None, None)
    }

    fn put<Q: Quantity>(put: Q) -> QuantityHold<Q> {
        QuantityHold::of_firing(None, Some(put), None)
    }

    fn read<Q: Quantity>(read: Q) -> QuantityHold<Q> {
        QuantityHold::of_firing(None, None, Some(read))
    }

    fn standing<Q: Quantity>(
        limits: QuantityLimits<Q>,
        number: Q,
        holds: &[QuantityHold<Q>],
    ) -> QuantityStanding<Q> {
        QuantityStanding::new(limits, number, holds)
    }

    fn level<Q: Quantity>(
        limits: QuantityLimits<Q>,
        number: Q,
        holds: &[QuantityHold<Q>],
    ) -> QuantityLevel<Q> {
        standing(limits, number, holds).level()
    }

    #[test]
    fn amounts_are_added_from_0_in_the_order_given_and_never_compensated() {
        assert_eq!(total([0.1; 10]), 0.999_999_999_999_999_9);
        assert_eq!(total([0.3, 0.2, 0.1]), 0.6);
        assert_eq!(total([0.1, 0.2, 0.3]), 0.600_000_000_000_000_1);
        assert_eq!(total([i64::MAX, i64::MAX]), 2 * i128::from(i64::MAX));
        let nothing: [f64; 0] = [];
        assert_eq!(total(nothing).to_bits(), 0.0_f64.to_bits());
    }

    #[test]
    fn a_firing_holds_its_take_the_room_its_put_needs_beyond_that_and_its_read() {
        for (taken, given, being_read, (out, coming)) in [
            (Some(2), None, None, (2, 0)),
            (None, Some(3), None, (0, 3)),
            (Some(2), Some(3), None, (2, 1)),
            (Some(3), Some(2), None, (3, 0)),
            (Some(2), None, Some(5), (2, 0)),
            (None, None, Some(5), (0, 0)),
        ] {
            assert_eq!(
                QuantityHold::of_firing(taken, given, being_read),
                QuantityHold {
                    take: out,
                    coming,
                    read: being_read,
                    before_set: false
                }
            );
        }
        let stirred = QuantityHold::of_firing(Some(0.1), Some(0.1 + 0.2), None);
        assert_eq!(stirred.coming, 0.200_000_000_000_000_04);
    }

    #[test]
    fn a_level_has_every_figure_of_the_place() {
        let holds = [QuantityHold::of_firing(Some(2), Some(5), Some(4)), take(1)];
        assert_eq!(
            level(limits(1, Some(20)), 10, &holds),
            QuantityLevel {
                amount: 7,
                out: 3,
                coming: 3,
                minimum: 1,
                capacity: Some(20),
                available: 3,
                room: Some(7),
                reading: Some(4),
            }
        );
        assert_eq!(
            level(limits(0.5, None), 2.0, &[put(1.0)]),
            QuantityLevel {
                amount: 2.0,
                out: 0.0,
                coming: 0.0,
                minimum: 0.5,
                capacity: None,
                available: 1.5,
                room: None,
                reading: None,
            },
            "without a capacity nothing is coming and no room is told"
        );
    }

    #[test]
    fn several_reads_hold_the_largest_and_not_the_sum() {
        let several = level(limits(1, None), 10, &[read(3), read(5), read(4)]);
        assert_eq!((several.available, several.reading), (5, Some(5)));
        let below_the_minimum = level(limits(5, None), 10, &[read(3)]);
        assert_eq!(below_the_minimum.available, 5, "the minimum is the larger");
    }

    #[test]
    fn available_and_room_are_0_where_they_would_be_below_0() {
        let low = level(limits(5, Some(10)), 3, &[put(8)]);
        assert_eq!((low.available, low.room), (0, Some(0)));
        assert_eq!(level(limits(1, None), 3, &[read(4)]).available, 0);
    }

    #[test]
    fn a_minimum_below_0_counts_alone_where_nothing_is_read() {
        let balance = limits(-500, None);
        let quiet = level(balance, 100, &[]);
        assert_eq!((quiet.available, quiet.reading), (600, None));
        assert_eq!(level(balance, 100, &[read(30)]).available, 70);
        let overdraft = level(limits(-10, Some(0)), -4, &[]);
        assert_eq!((overdraft.available, overdraft.room), (6, Some(4)));
    }

    #[test]
    fn the_room_is_reckoned_in_its_stated_order() {
        let there = level(limits(0.0, Some(0.5)), 0.2, &[take(0.1), put(0.1)]);
        assert_eq!((there.amount, there.out, there.coming), (0.1, 0.1, 0.1));
        assert_eq!(there.room, Some(0.200_000_000_000_000_04));
        assert_eq!(
            0.5 - 0.1 - (0.1 + 0.1),
            0.2,
            "another order, another number"
        );
    }

    #[test]
    fn a_transition_s_own_fixed_amounts_are_handed_as_gone() {
        let place = limits(1, Some(10));
        let left = standing(place, 6, &[]).as_own_arcs_leave(Some(2), Some(3), Some(1));
        assert_eq!(
            left.level(),
            QuantityLevel {
                amount: 4,
                out: 0,
                coming: 1,
                minimum: 1,
                capacity: Some(10),
                available: 3,
                room: Some(5),
                reading: Some(1),
            }
        );
        let beside = standing(place, 6, &[read(4)]).as_own_arcs_leave(None, None, Some(3));
        assert_eq!(beside.available(), 2, "the larger read holds");
    }

    #[test]
    fn an_own_take_leaves_what_is_present_less_it_and_not_the_number_less_a_new_total() {
        let place = limits(0.0, None);
        let handed = standing(place, 1.0, &[take(0.7)]).as_own_arcs_leave(Some(0.1), None, None);
        assert_eq!(handed.level().amount, 0.200_000_000_000_000_04);
        let launched = level(place, 1.0, &[take(0.7), take(0.1)]);
        assert_eq!(launched.amount, 0.200_000_000_000_000_07);
    }

    #[test]
    fn what_was_taken_before_a_set_is_out_and_no_longer_in_the_number() {
        let place = limits(1.0, Some(10.0));
        let mut holds = [take(2.5), put(3.0)]
            .map(QuantityHold::as_a_set_leaves)
            .to_vec();
        let after = level(place, 4.0, &holds);
        assert_eq!((after.amount, after.out), (4.0, 2.5));
        assert_eq!((after.coming, after.room), (3.0, Some(0.5)));
        holds.push(take(1.0));
        let later = level(place, 4.0, &holds);
        assert_eq!((later.amount, later.out), (3.0, 3.5));
    }

    #[test]
    fn a_whole_figure_past_the_range_is_handed_as_its_end_and_judged_by_what_it_is() {
        const TOP: i64 = i64::MAX;
        let place = limits(i64::MIN, None);
        let low = level(place, TOP, &[take(TOP), take(TOP)]);
        assert_eq!((low.amount, low.out, low.available), (-TOP, TOP, 1));
        assert_eq!(level(place, TOP, &[]).available, TOP);
        let wide = standing(limits(i64::MIN, Some(TOP)), i64::MIN, &[put(TOP), put(TOP)]);
        assert_eq!((wide.level().coming, wide.room()), (TOP, 1));
    }

    #[test]
    fn a_place_without_a_capacity_has_the_range_for_its_room() {
        let there = standing(limits(0, None), i64::MAX - 807, &[put(500)]);
        assert_eq!((there.room(), there.level().room), (307, None));
    }

    #[test]
    fn a_real_step_past_the_range_ends_at_it_and_never_gives_more_than_there_is() {
        let place = limits(-LARGEST, None);
        let emptied = standing(place, LARGEST, &[take(LARGEST), take(LARGEST)]);
        assert_eq!(emptied.out, f64::INFINITY);
        let handed = emptied.level();
        assert_eq!((handed.amount, handed.out), (-LARGEST, LARGEST));
        assert_eq!((handed.available, emptied.room()), (0.0, 0.0));
        let coming = standing(limits(0.0, None), 0.0, &[put(LARGEST), put(LARGEST)]);
        assert_eq!(coming.room(), 0.0);
        let lowest = standing(place, -LARGEST, &[]);
        let left = lowest.as_own_arcs_leave(Some(LARGEST), None, None);
        assert_eq!(left.level().amount, -LARGEST);
    }
}
