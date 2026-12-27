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
//!
//! Two numbers of a place are compared with the tolerance it declares in one
//! place ([`QuantityLimits::no_more`]), and only what ends at the place's
//! number is brought to a limit within it.
//!
//! `tests/quantity_vectors.json`, written by the Python library, holds
//! questions with its answers, and the tests below replay every one.

// Named amounts and batch firings of amounts are not called yet: the piece
// that calls the last of them removes this one attribute.
#![cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "arcs of a fixed amount and surveys are the only ones built"
    )
)]

use std::fmt;
use std::ops::{Add, Sub};

use crate::binding_function::Level;
use crate::quantity_place::{
    AnyAmount, AnyLevel, AnyQuantity, Given, LimitNumber, QuantityKind, QuantityPlace,
};

// ----- the numbers ----------------------------------------------------------------

/// The type of number a quantitative place holds: `i64`, a whole number, or
/// `f64`, a real, and no other.
#[diagnostic::on_unimplemented(
    message = "a quantitative place holds an `i64` or an `f64`, not `{Self}`",
    label = "neither `i64`, a whole number, nor `f64`, a real",
    note = "tokens of any type go in a place of tokens: `NetBuilder::place`"
)]
pub trait Quantity: QuantitySealed + LimitNumber {}

impl Quantity for i64 {}
impl Quantity for f64 {}

/// The arithmetic half of [`Quantity`], which seals it.
pub trait QuantitySealed: Copy + PartialOrd + fmt::Debug + Send + Sync + 'static {
    /// What sums and differences are reckoned in: wide enough for every
    /// whole one, and `f64` itself for reals.
    type Reckoned: Copy
        + PartialOrd
        + fmt::Debug
        + Send
        + Sync
        + 'static
        + Add<Output = Self::Reckoned>
        + Sub<Output = Self::Reckoned>;

    /// Which of the two types it is.
    const KIND: QuantityKind;
    /// 0.
    const ZERO: Self;
    /// The upper end of the range.
    const HIGHEST: Self;
    /// Whether sums are reckoned exactly: of whole numbers, and not of
    /// reals, which round.
    const ADDS_EXACTLY: bool;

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

    /// `times` times this amount, one multiplication, so not what as many
    /// additions give in reals. It may pass the range.
    fn multiplied(self, times: u64) -> Self::Reckoned;

    /// [`multiplied`](Self::multiplied) as an amount; `None` where that passes
    /// the range, and so fits at no place.
    fn times(self, times: u64) -> Option<Self>;

    /// How often this amount, above 0, goes into `left`, one division, up to
    /// `limit`; 0 where `left` is below 0.
    fn goes_into(self, left: Self::Reckoned, limit: u64) -> u64;

    /// Whether two figures are as close as rounding leaves two sums of the
    /// same amounts: reals no more than a part of 1e-09 of the larger apart,
    /// the test of Python's `math.isclose`. Whole numbers are not rounded.
    fn close(first: Self::Reckoned, second: Self::Reckoned) -> bool;

    /// This number in writing: a whole number's digits, and a real as
    /// Python's `repr` writes it, the fewest digits that read back as the
    /// same `f64`.
    fn text(self) -> String;

    /// `figure` in writing, as [`text`](Self::text) writes a number, also
    /// where it is past the range.
    fn reckoned_text(figure: Self::Reckoned) -> String;

    /// This number, its type set aside.
    fn any(self) -> AnyAmount;

    /// What is `given` for `what` as a number of this type, or why it is
    /// none, in words that begin with `what`: a whole number serves for a real
    /// where an `f64` holds it exactly, and a real never for a whole number.
    fn serve(given: Given, what: &str) -> Result<Self, String>;

    /// The number of this type that `any` is, `None` for one of the other.
    fn of_any(any: AnyAmount) -> Option<Self>;

    /// `level`, its type set aside.
    fn any_level(level: Level<Self>) -> AnyLevel;

    /// What a batch transition does at a place of this type, whichever that is.
    fn batch(at: BatchAmountsAt<Self>) -> AnyBatchAmounts
    where
        Self: Quantity;

    /// `place`, its type set aside, as a net keeps it.
    fn kept(place: QuantityPlace<Self>) -> AnyQuantity;

    /// The place of this type that `any` is, `None` for one of the other.
    fn of(any: &AnyQuantity) -> Option<&QuantityPlace<Self>>;

    /// [`of`](Self::of), to change it.
    fn of_mut(any: &mut AnyQuantity) -> Option<&mut QuantityPlace<Self>>;
}

/// The functions of [`QuantitySealed`] that tell the types apart.
macro_rules! told_apart {
    ($own:ident, $other:ident) => {
        fn any(self) -> AnyAmount {
            AnyAmount::$own(self)
        }

        fn of_any(any: AnyAmount) -> Option<Self> {
            match any {
                AnyAmount::$own(number) => Some(number),
                AnyAmount::$other(_) => None,
            }
        }

        fn any_level(level: Level<Self>) -> AnyLevel {
            AnyLevel::$own(level)
        }

        fn batch(at: BatchAmountsAt<Self>) -> AnyBatchAmounts
        where
            Self: Quantity,
        {
            AnyBatchAmounts::$own(at)
        }

        fn kept(place: QuantityPlace<Self>) -> AnyQuantity {
            AnyQuantity::$own(place)
        }

        fn of(any: &AnyQuantity) -> Option<&QuantityPlace<Self>> {
            match any {
                AnyQuantity::$own(place) => Some(place),
                AnyQuantity::$other(_) => None,
            }
        }

        fn of_mut(any: &mut AnyQuantity) -> Option<&mut QuantityPlace<Self>> {
            match any {
                AnyQuantity::$own(place) => Some(place),
                AnyQuantity::$other(_) => None,
            }
        }
    };
}

impl QuantitySealed for i64 {
    type Reckoned = i128;

    const KIND: QuantityKind = QuantityKind::Whole;
    const ZERO: Self = 0;
    const HIGHEST: Self = i64::MAX;
    const ADDS_EXACTLY: bool = true;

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

    fn multiplied(self, times: u64) -> i128 {
        i128::from(self) * i128::from(times)
    }

    fn times(self, times: u64) -> Option<Self> {
        i64::try_from(self.multiplied(times)).ok()
    }

    fn goes_into(self, left: i128, limit: u64) -> u64 {
        let times = left.max(0) / i128::from(self);
        u64::try_from(times).map_or(limit, |times| times.min(limit))
    }

    fn close(_: i128, _: i128) -> bool {
        false
    }

    fn text(self) -> String {
        self.to_string()
    }

    fn reckoned_text(figure: i128) -> String {
        figure.to_string()
    }

    fn serve(given: Given, what: &str) -> Result<Self, String> {
        match given {
            Given::Whole(whole) => i64::try_from(whole).map_err(|_| {
                format!("{what} is {whole}, past the range of a whole number, 64 bits signed")
            }),
            Given::Real(real) => Err(format!(
                "{what} is {}, a real number, not a whole number, which is an i64",
                real.text()
            )),
            #[cfg(feature = "serde")]
            Given::Spelt(whole) => Self::serve(Given::Whole(whole), what),
            #[cfg(feature = "serde")]
            Given::NoNumber(kind) => Err(format!("{what} is {kind}, not a whole number")),
        }
    }

    told_apart!(Whole, Real);
}

impl QuantitySealed for f64 {
    type Reckoned = f64;

    const KIND: QuantityKind = QuantityKind::Real;
    const ZERO: Self = 0.0;
    const HIGHEST: Self = f64::MAX;
    const ADDS_EXACTLY: bool = false;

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

    fn multiplied(self, times: u64) -> f64 {
        times as f64 * self
    }

    fn times(self, times: u64) -> Option<Self> {
        Some(self.multiplied(times)).filter(|product| product.is_finite())
    }

    fn goes_into(self, left: f64, limit: u64) -> u64 {
        // The cast cuts the part of a time off, and gives 0 for what is below it
        // and the end of the range for what is past it.
        ((left / self) as u64).min(limit)
    }

    fn close(first: f64, second: f64) -> bool {
        let finite = first.is_finite() && second.is_finite();
        first == second || finite && (first - second).abs() <= 1e-9 * first.abs().max(second.abs())
    }

    fn text(self) -> String {
        if self.is_nan() {
            return "nan".to_owned();
        }
        let real = self + 0.0; // minus zero is written as zero
        if real.is_infinite() {
            return format!("{real}"); // "inf" or "-inf"
        }
        let (digits, exponent) = shortest_digits(real.abs());
        let sign = if real < 0.0 { "-" } else { "" };
        if !(-4..16).contains(&exponent) {
            let (first, rest) = digits.split_at(1);
            let point = if rest.is_empty() { "" } else { "." };
            return format!("{sign}{first}{point}{rest}e{exponent:+03}");
        }
        let whole = usize::try_from(exponent + 1).unwrap_or(0);
        if whole == 0 {
            let zeros = exponent.unsigned_abs() as usize - 1;
            format!("{sign}0.{}{digits}", "0".repeat(zeros))
        } else if digits.len() <= whole {
            format!("{sign}{digits:0<whole$}.0")
        } else {
            let (whole, rest) = digits.split_at(whole);
            format!("{sign}{whole}.{rest}")
        }
    }

    fn reckoned_text(figure: f64) -> String {
        figure.text()
    }

    fn serve(given: Given, what: &str) -> Result<Self, String> {
        match given {
            Given::Real(real) => Ok(real),
            Given::Whole(whole) => real_from_whole(whole).ok_or_else(|| {
                format!(
                    "{what} is {whole}, a whole number that no f64 holds exactly: a whole number \
                     serves for a real one only where one does"
                )
            }),
            // The cast takes the nearest.
            #[cfg(feature = "serde")]
            Given::Spelt(whole) => Ok(whole as f64),
            #[cfg(feature = "serde")]
            Given::NoNumber(kind) => Err(format!("{what} is {kind}, not a real number")),
        }
    }

    told_apart!(Real, Whole);
}

/// The fewest digits that read back as `real`, finite and 0 or more, those
/// nearest to it where several do, and the exponent of the first: `("15", 0)`
/// for 1.5. Of two as near the even one, as Python's `repr` takes: the
/// standard library's shortest form takes the larger, and its form of a given
/// length the even one, which is no less near but may read back as a
/// neighbour.
fn shortest_digits(real: f64) -> (String, i32) {
    let shortest = format!("{real:e}");
    let digits = shortest.split('e').next().map_or(0, str::len);
    let rounded = format!("{real:.*e}", digits.saturating_sub(2));
    let written = if rounded.parse() == Ok(real) {
        rounded
    } else {
        shortest
    };
    let (digits, exponent) = written.split_once('e').expect("an exponent");
    let exponent = exponent.parse().expect("a whole exponent");
    (digits.replace('.', ""), exponent)
}

/// A real as Python's `repr` writes it ([`QuantitySealed::text`]). Hidden:
/// for the drawings.
#[doc(hidden)]
pub fn text_of_a_real(real: f64) -> String {
    real.text()
}

/// `whole` as a real, for which a whole number serves where an `f64` holds
/// it exactly; `None` where none does.
pub(crate) fn real_from_whole(whole: i128) -> Option<f64> {
    let real = whole as f64;
    (real as i128 == whole).then_some(real)
}

/// The larger of two figures.
pub(crate) fn larger<T: PartialOrd>(first: T, second: T) -> T {
    if second > first { second } else { first }
}

/// The smaller of two figures.
fn smaller<T: PartialOrd>(first: T, second: T) -> T {
    if second < first { second } else { first }
}

/// `amount` less `floor`, within the range, 0 where that is below 0.
pub(crate) fn above<Q: Quantity>(amount: Q::Reckoned, floor: Q) -> Q {
    larger(Q::within(amount - floor.reckoned()), Q::ZERO)
}

/// `top`, the most a place may hold, less what is present, less what is out,
/// less what is coming, in that order, within the range, 0 where that is
/// below 0.
pub(crate) fn room<Q: Quantity>(
    top: Q,
    amount: Q::Reckoned,
    out: Q::Reckoned,
    coming: Q::Reckoned,
) -> Q {
    let room = Q::step(top.reckoned() - amount);
    let room = Q::step(room - out);
    larger(Q::within(room - coming), Q::ZERO)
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
    /// A place's tolerance is 0 or below.
    ToleranceNotAboveZero { tolerance: Q },
    /// A place's tolerance is not less than half of its capacity less its
    /// minimum.
    ToleranceTooLarge {
        tolerance: Q,
        capacity: Q,
        minimum: Q,
    },
    /// "As much as fits" is given no arc that names its amount.
    NoArc,
    /// The least of "as much as fits" is below 0.
    LeastBelowZero { least: Q },
    /// The most of "as much as fits" is 0 or below.
    MostNotAboveZero { most: Q },
    /// The least of "as much as fits" is above its most.
    LeastAboveMost { least: Q, most: Q },
    /// "As much as fits" is given no most, and no place bounds its amount.
    Unbounded,
    /// An amount to add or remove from outside is 0 or below.
    NotAboveZero { amount: Q },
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
            Self::ToleranceNotAboveZero { tolerance } => {
                write!(f, "the tolerance is {}: it is above 0", tolerance.text())
            }
            Self::ToleranceTooLarge {
                tolerance,
                capacity,
                minimum,
            } => write!(
                f,
                "the tolerance {} is not less than half the difference between the capacity {} \
                 and the minimum {}, so that one number could be within it of both limits",
                tolerance.text(),
                capacity.text(),
                minimum.text()
            ),
            Self::NoArc => f.write_str("as much as fits is given no arc that names its amount"),
            Self::LeastBelowZero { least } => write!(
                f,
                "the least of as much as fits is {}: it is 0 or more",
                least.text()
            ),
            Self::MostNotAboveZero { most } => write!(
                f,
                "the most of as much as fits is {}: it is above 0",
                most.text()
            ),
            Self::LeastAboveMost { least, most } => write!(
                f,
                "the least of as much as fits, {}, is above its most, {}",
                least.text(),
                most.text()
            ),
            Self::Unbounded => {
                f.write_str("as much as fits is given no most, and no place bounds its amount")
            }
            Self::NotAboveZero { amount } => write!(
                f,
                "the amount is {}: an amount added or removed is above 0",
                amount.text()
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

/// Why `tolerance` is none that a place with these limits may declare,
/// `None` where it is one: a finite number above 0, and, where a capacity is
/// declared, less than half of the capacity less the minimum, so that no
/// number is within it of both limits. Twice the tolerance, one addition, is
/// compared with their difference, one subtraction, and either may be an
/// infinity.
pub(crate) fn tolerance_contradiction<Q: Quantity>(
    tolerance: Q,
    minimum: Q,
    capacity: Option<Q>,
) -> Option<QuantityContradiction<Q>> {
    if let Err(not_finite) = settled_number(tolerance, "the tolerance") {
        return Some(not_finite);
    }
    if tolerance <= Q::ZERO {
        return Some(QuantityContradiction::ToleranceNotAboveZero { tolerance });
    }
    let capacity = capacity?;
    let twice = tolerance.reckoned() + tolerance.reckoned();
    (twice >= capacity.reckoned() - minimum.reckoned()).then_some(
        QuantityContradiction::ToleranceTooLarge {
            tolerance,
            capacity,
            minimum,
        },
    )
}

// ----- comparing ------------------------------------------------------------------

/// The one place where two numbers of a quantitative place are compared
/// with the tolerance it declares: whoever judges an amount there asks
/// these. No number given is a NaN, which is refused wherever one enters.
impl<Q: Quantity> QuantityLimits<Q> {
    /// Whether `first` is no more than `second`, more by no more than the
    /// tolerance included; exactly where the place declares none, as a place
    /// of whole numbers never does.
    ///
    /// The difference, one subtraction, is compared with the tolerance, and
    /// neither number is moved by it: where the numbers are huge, moving one
    /// may leave it as it was or move it a whole step. A difference past the
    /// range is an infinity, more than any tolerance.
    pub(crate) fn no_more(&self, first: Q::Reckoned, second: Q::Reckoned) -> bool {
        match self.tolerance {
            None => first <= second,
            Some(tolerance) => first - second <= tolerance.reckoned(),
        }
    }

    /// Whether `first` is less than `second`, by more than the tolerance.
    fn less(&self, first: Q::Reckoned, second: Q::Reckoned) -> bool {
        !self.no_more(second, first)
    }

    /// Whether the two are the same amount: neither is less.
    fn same(&self, first: Q::Reckoned, second: Q::Reckoned) -> bool {
        self.no_more(first, second) && self.no_more(second, first)
    }

    /// Whether `amount`, 0 or more, is the same amount as 0: no more than the
    /// tolerance, and 0 alone where none is declared. Such an amount always
    /// fits, and what it moves may be undone by a landing at a limit, so it
    /// is not moved alone.
    fn is_nothing(&self, amount: Q) -> bool {
        self.no_more(amount.reckoned(), Q::ZERO.reckoned())
    }

    /// Whether `asked`, which did not fit against `had`, missed it by no more
    /// than rounding leaves ([`QuantitySealed::close`]). Never where a
    /// tolerance is declared, which says what is close there. It explains a
    /// comparison and changes none.
    fn fails_by_rounding(&self, asked: Q::Reckoned, had: Q::Reckoned) -> bool {
        self.tolerance.is_none() && Q::close(asked, had)
    }
}

/// Why `amount`, called `what`, is refused at the place named `place`, of this
/// `tolerance`, where it is nothing there.
pub(crate) fn nothing_words(
    place: &str,
    amount: AnyAmount,
    tolerance: AnyAmount,
    what: &str,
) -> String {
    format!(
        "{what} {amount} is no more than the tolerance {tolerance} of quantitative place \
         {place:?}, and so is nothing there"
    )
}

/// What a message adds to a reason whose two figures only rounding stands
/// between: that they are that close, and what a designer may do.
pub(crate) fn rounding_words<Q: Quantity>(asked: Q, had: Q) -> String {
    format!(
        "{} and {} are as close as rounding leaves them, and this place compares them exactly: a \
         tolerance declared on it would take them as the same amount",
        asked.text(),
        had.text()
    )
}

// ----- a place's declaration ------------------------------------------------------

/// What bounds the number of a quantitative place, as the place declares it:
/// its minimum, which may be below 0, and its capacity, `None` where it
/// declares none. The minimum is no more than the capacity, which may then
/// be 0 or below. The numbers declared are compared with each other exactly.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct QuantityLimits<Q> {
    pub(crate) minimum: Q,
    pub(crate) capacity: Option<Q>,
    /// How far apart two amounts there may be and still be the same amount
    /// ([`tolerance_contradiction`]), `None` where the place declares none.
    /// Only a real place declares one
    /// ([`declare_tolerance`](Self::declare_tolerance)).
    tolerance: Option<Q>,
}

impl QuantityLimits<f64> {
    pub(crate) fn declare_tolerance(&mut self, tolerance: f64) {
        self.tolerance = Some(tolerance);
    }
}

impl<Q: Quantity> QuantityLimits<Q> {
    /// Limits as they are being declared, with no tolerance and not judged
    /// yet ([`contradictions`](Self::contradictions)).
    pub(crate) fn declared(minimum: Q, capacity: Option<Q>) -> Self {
        Self {
            minimum,
            capacity,
            tolerance: None,
        }
    }

    pub(crate) fn declare_minimum(&mut self, minimum: Q) {
        self.minimum = minimum;
    }

    pub(crate) fn declare_capacity(&mut self, capacity: Q) {
        self.capacity = Some(capacity);
    }

    /// These limits as a place keeps them, or the first contradiction among
    /// them.
    pub(crate) fn settled(&self) -> Result<Self, QuantityContradiction<Q>> {
        let (minimum, capacity) = self.settled_bounds()?;
        let tolerance = self.tolerance;
        match tolerance.and_then(|tolerance| tolerance_contradiction(tolerance, minimum, capacity))
        {
            Some(found) => Err(found),
            None => Ok(Self {
                minimum,
                capacity,
                tolerance,
            }),
        }
    }

    /// The minimum and the capacity as a place keeps them, or the first
    /// contradiction between them.
    fn settled_bounds(&self) -> Result<(Q, Option<Q>), QuantityContradiction<Q>> {
        let minimum = settled_number(self.minimum, "the minimum")?;
        let capacity = self
            .capacity
            .map(|capacity| settled_number(capacity, "the capacity"))
            .transpose()?;
        match capacity {
            Some(capacity) if minimum > capacity => {
                Err(QuantityContradiction::MinimumAboveCapacity { minimum, capacity })
            }
            _ => Ok((minimum, capacity)),
        }
    }

    /// Everything that contradicts itself in what a place declares, none for
    /// one that may be built: its minimum and its capacity, or else the one
    /// above the other; its tolerance; and then `number`, its initial number.
    /// A figure that is not finite is compared with no other, and the
    /// tolerance only with limits that agree with each other.
    pub(crate) fn contradictions(&self, number: Q) -> Vec<QuantityContradiction<Q>> {
        let capacity = self
            .capacity
            .map(|capacity| settled_number(capacity, "the capacity"));
        let finite = capacity.and_then(Result::ok);
        let mut found = Vec::new();
        found.extend(settled_number(self.minimum, "the minimum").err());
        found.extend(capacity.and_then(Result::err));
        if found.is_empty() {
            found.extend(self.settled_bounds().err());
        }
        if let Some(tolerance) = self.tolerance {
            let limits_agree = found.is_empty();
            let capacity = self.capacity.filter(|_| limits_agree);
            found.extend(tolerance_contradiction(tolerance, self.minimum, capacity));
        }
        found.extend(Self::declared(self.minimum, finite).initial(number).err());
        found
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
    pub(crate) fn top(&self) -> Q {
        self.capacity.unwrap_or(Q::HIGHEST)
    }

    /// `number`, a sum that ends at the place's number, within the place's
    /// limits: what rounding alone would carry past a limit is at the limit.
    /// It is lifted to the minimum only where an amount was `taken_from` the
    /// place, since a place may stand below its minimum. At a place with a
    /// tolerance what then ends within it of the minimum or the capacity, on
    /// either side, is at that limit, and no number is within it of both
    /// ([`tolerance_contradiction`]); what ends elsewhere is not rounded.
    fn at_rest(&self, number: Q::Reckoned, taken_from: bool) -> Q {
        let capped = smaller(Q::within(number), self.top());
        let kept = if taken_from {
            larger(capped, self.minimum)
        } else {
            capped
        };
        if self.tolerance.is_none() {
            return kept;
        }
        [Some(self.minimum), self.capacity]
            .into_iter()
            .flatten()
            .find(|limit| self.same(kept.reckoned(), limit.reckoned()))
            .unwrap_or(kept)
    }

    /// The number once the firing of `hold` lands and gives `put` there:
    /// less its take and then plus the put. What it took before a set is no
    /// longer in the number, so it only adds its put. One that moves nothing
    /// in the number, that only reads there for one, leaves it as it is.
    pub(crate) fn landed(&self, number: Q, hold: &QuantityHold<Q>, put: Option<Q>) -> Q {
        let take = if hold.before_set { Q::ZERO } else { hold.take };
        if take == Q::ZERO && put.is_none_or(|put| put == Q::ZERO) {
            return number;
        }
        let left = Q::step(number.reckoned() - take.reckoned());
        self.at_rest(left + or_zero(put), take > Q::ZERO)
    }

    /// The number once the firing of `hold` fails: untouched, but for what
    /// it took before a set, which comes back, added.
    pub(crate) fn failed(&self, number: Q, hold: &QuantityHold<Q>) -> Q {
        if hold.before_set {
            self.at_rest(number.reckoned() + hold.take.reckoned(), false)
        } else {
            number
        }
    }

    /// The number a save writes: the number, with the total of what was
    /// taken before a set added, and so the exact number where there was no
    /// set.
    pub(crate) fn saved<'a>(
        &self,
        number: Q,
        holds: impl IntoIterator<Item = &'a QuantityHold<Q>>,
    ) -> Q
    where
        Q: 'a,
    {
        let mut taken = holds
            .into_iter()
            .filter(|hold| hold.before_set)
            .map(|hold| hold.take)
            .peekable();
        if taken.peek().is_none() {
            return number;
        }
        self.at_rest(number.reckoned() + total(taken), false)
    }

    /// The refusal of an `amount` added or removed that is nothing here,
    /// whatever stands at the place. It has no other reason, since such an
    /// amount fits every limit. Its sentence is [`nothing_words`].
    fn within_tolerance(&self, amount: Q) -> Option<QuantityRefusal<Q>> {
        let tolerance = self.tolerance?;
        self.is_nothing(amount).then_some(QuantityRefusal {
            reason: QuantityRefusalReason::WithinTolerance,
            asked: amount,
            had: tolerance,
            rounding: false,
        })
    }

    /// The refusal for `reason` of what asked for `asked`, where that is more
    /// than `had`.
    fn past(
        &self,
        reason: QuantityRefusalReason,
        asked: Q::Reckoned,
        had: Q,
    ) -> Option<QuantityRefusal<Q>> {
        (!self.no_more(asked, had.reckoned())).then(|| QuantityRefusal {
            reason,
            asked: Q::within(asked),
            had,
            rounding: self.fails_by_rounding(asked, had.reckoned()),
        })
    }

    /// The number after `amount` is added from outside: `WithinTolerance`
    /// where it is no more than the tolerance, and `PlaceFull` where it is
    /// more than the room.
    pub(crate) fn added<'a>(
        &self,
        number: Q,
        holds: impl IntoIterator<Item = &'a QuantityHold<Q>> + Clone,
        amount: Q,
    ) -> Result<Q, Vec<QuantityRefusal<Q>>>
    where
        Q: 'a,
    {
        let room = QuantityStanding::new(*self, number, holds).room();
        let full = || self.past(QuantityRefusalReason::PlaceFull, amount.reckoned(), room);
        if let Some(refused) = self.within_tolerance(amount).or_else(full) {
            return Err(vec![refused]);
        }
        Ok(self.at_rest(number.reckoned() + amount.reckoned(), false))
    }

    /// The number after `amount` is removed from outside: `WithinTolerance`
    /// where it is no more than the tolerance, `BelowMinimum` where it is
    /// more than what is present above the minimum, and `AmountBeingRead`
    /// where it is more than what is present above the most that is being
    /// read.
    pub(crate) fn removed<'a>(
        &self,
        number: Q,
        holds: impl IntoIterator<Item = &'a QuantityHold<Q>> + Clone,
        amount: Q,
    ) -> Result<Q, Vec<QuantityRefusal<Q>>>
    where
        Q: 'a,
    {
        if let Some(refused) = self.within_tolerance(amount) {
            return Err(vec![refused]);
        }
        let standing = QuantityStanding::new(*self, number, holds);
        let refused: Vec<_> = [
            (QuantityRefusalReason::BelowMinimum, Some(self.minimum)),
            (QuantityRefusalReason::AmountBeingRead, standing.reading),
        ]
        .into_iter()
        .filter_map(|(reason, floor)| self.past(reason, amount.reckoned(), standing.above(floor?)))
        .collect();
        if !refused.is_empty() {
            return Err(refused);
        }
        Ok(self.at_rest(number.reckoned() - amount.reckoned(), true))
    }

    /// The number after what is present is set to `value` from outside, that
    /// or the limit it is within the tolerance of, what firings had taken
    /// staying out beside it
    /// ([`QuantityHold::as_a_set_leaves`]). `PlaceFull` where `value`, plus
    /// what is out, plus what is coming, added in that order, passes the
    /// capacity: that sum was asked. `BelowMinimum` where `value` is less
    /// than is present, compared exactly, and less than the minimum.
    /// `AmountBeingRead` while any firing reads the place. A `value` within the tolerance of what is
    /// present is set like any other: it says what is there, and is no amount
    /// moved.
    pub(crate) fn set_to<'a>(
        &self,
        number: Q,
        holds: impl IntoIterator<Item = &'a QuantityHold<Q>> + Clone,
        value: Q,
    ) -> Result<Q, Vec<QuantityRefusal<Q>>>
    where
        Q: 'a,
    {
        let standing = QuantityStanding::new(*self, number, holds);
        let in_all = value.reckoned() + standing.out + standing.coming;
        let mut refused = Vec::new();
        refused.extend(self.past(QuantityRefusalReason::PlaceFull, in_all, self.top()));
        let (asked, minimum) = (value.reckoned(), self.minimum.reckoned());
        // Exactly: with the tolerance, a place below its minimum could be set
        // down a tolerance at a time.
        if asked < standing.amount && self.less(asked, minimum) {
            refused.push(QuantityRefusal {
                reason: QuantityRefusalReason::BelowMinimum,
                asked: value,
                had: self.minimum,
                rounding: self.fails_by_rounding(asked, minimum),
            });
        }
        if let Some(reading) = standing.reading {
            refused.push(QuantityRefusal {
                reason: QuantityRefusalReason::AmountBeingRead,
                asked: value,
                had: reading,
                rounding: false,
            });
        }
        if refused.is_empty() {
            Ok(self.at_rest(value.reckoned(), false))
        } else {
            Err(refused)
        }
    }
}

impl<Q: Quantity> QuantityLimits<Q> {
    /// These, as `amount`, one that a function gave, is compared: with no
    /// tolerance where that takes the amount as nothing, so that one so small is
    /// not moved out of an empty place, or into a full one, a little at a time.
    fn to_judge(self, amount: Q) -> Self {
        QuantityLimits {
            tolerance: self.tolerance.filter(|_| !self.is_nothing(amount)),
            ..self
        }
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

/// What the firings at one place hold, added up in the order of their holds,
/// each figure from 0 and one addition after another, as [`total`] adds. One
/// more that comes last may be added to them ([`and_one_more`]), which gives
/// the same number to the bit as adding all of them afresh; once one leaves or
/// changes they are added up afresh, never taken from.
///
/// [`and_one_more`]: QuantityTotals::and_one_more
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct QuantityTotals<Q: QuantitySealed> {
    /// What they took that is still in the place's number.
    taken: Q::Reckoned,
    /// All they took, before a set of the number too.
    out: Q::Reckoned,
    coming: Q::Reckoned,
    /// The most that any of them reads, `None` where none does.
    reading: Option<Q>,
}

impl<Q: Quantity> QuantityTotals<Q> {
    /// `holds` added up in the order given.
    pub(crate) fn of<'a>(holds: impl IntoIterator<Item = &'a QuantityHold<Q>>) -> Self
    where
        Q: 'a,
    {
        let nothing = Self {
            taken: Q::ZERO.reckoned(),
            out: Q::ZERO.reckoned(),
            coming: Q::ZERO.reckoned(),
            reading: None,
        };
        holds.into_iter().fold(nothing, Self::and_one_more)
    }

    /// These with `hold`, which comes after every hold in them.
    pub(crate) fn and_one_more(self, hold: &QuantityHold<Q>) -> Self {
        Self {
            taken: if hold.before_set {
                self.taken
            } else {
                self.taken + hold.take.reckoned()
            },
            out: self.out + hold.take.reckoned(),
            coming: self.coming + hold.coming.reckoned(),
            reading: self.reading.into_iter().chain(hold.read).reduce(larger),
        }
    }
}

// ----- the level ------------------------------------------------------------------

/// What stands at a quantitative place, as its limits judge it. `out` and
/// `coming` may be past the range, and `coming` is counted also where no
/// capacity is declared, since the range then bounds the place.
/// [`level`](Self::level) gives the figures to hand on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct QuantityStanding<Q: Quantity> {
    pub(crate) limits: QuantityLimits<Q>,
    /// What is present.
    pub(crate) amount: Q::Reckoned,
    /// What firings took.
    pub(crate) out: Q::Reckoned,
    /// The room they reserved beyond that.
    pub(crate) coming: Q::Reckoned,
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
        Self::of_totals(limits, number, &QuantityTotals::of(holds))
    }

    /// [`new`](Self::new), what the firings hold added up already.
    pub(crate) fn of_totals(
        limits: QuantityLimits<Q>,
        number: Q,
        totals: &QuantityTotals<Q>,
    ) -> Self {
        Self {
            limits,
            amount: Q::step(number.reckoned() - totals.taken),
            out: totals.out,
            coming: totals.coming,
            reading: totals.reading,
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
        above(self.amount, floor)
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
        room(self.limits.top(), self.amount, self.out, self.coming)
    }

    /// The figures as they are handed on, one that would pass the range as
    /// its end. They are not checked again as a hand-made level's are: every
    /// place whose firings fitted has figures that check accepts.
    pub(crate) fn level(&self) -> Level<Q> {
        let QuantityLimits {
            minimum,
            capacity,
            tolerance,
        } = self.limits;
        Level {
            amount: Q::within(self.amount),
            out: Q::within(self.out),
            coming: capacity.map_or(Q::ZERO, |_| Q::within(self.coming)),
            minimum,
            capacity,
            available: self.available(),
            room: capacity.map(|_| self.room()),
            reading: self.reading,
            tolerance,
        }
    }
}

// ----- judging --------------------------------------------------------------------

/// What holds an amount back, and so what it was compared with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuantityBound {
    /// A take, against what is present above the minimum.
    Minimum,
    /// A take, against what is present above what its own transition reads.
    OwnRead,
    /// A take, against what is present above the most other firings read.
    Read,
    /// A put less a named take of its firing there, against the room.
    Room,
    /// A read, against what is present.
    Present,
    /// The least a survey arc asks for, against what it would hand.
    AtLeast,
    /// An inhibitor's amount, against what is present, as much or more.
    Inhibitor,
}

/// One reason an amount does not fit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct QuantityHeldBack<Q> {
    pub(crate) by: QuantityBound,
    /// The amount asked, as it was compared.
    pub(crate) asked: Q,
    /// The figure it was compared with.
    pub(crate) had: Q,
    /// Whether only rounding stands between the two, at a place that declares
    /// no tolerance. Never at an inhibitor, which two equal figures hold back
    /// too.
    pub(crate) rounding: bool,
}

/// Judges an amount against what stands at its place. Every amount is judged
/// against every limit and never adjusted, and is compared with the figure
/// handed, so an answer of exactly that figure fits, and at a place with a
/// tolerance one within it of that figure. Each function answers why the
/// amount does not fit, nothing where it fits.
impl<Q: Quantity> QuantityStanding<Q> {
    /// What holds back `asked`, which `by` lets be no more than `had`.
    fn held_back(&self, by: QuantityBound, asked: Q, had: Q) -> Option<QuantityHeldBack<Q>> {
        self.held_back_as(&self.limits, by, asked, had)
    }

    /// [`held_back`](Self::held_back), the two compared as at a place of the
    /// limits `compares`.
    fn held_back_as(
        &self,
        compares: &QuantityLimits<Q>,
        by: QuantityBound,
        asked: Q,
        had: Q,
    ) -> Option<QuantityHeldBack<Q>> {
        let (first, second) = (asked.reckoned(), had.reckoned());
        (!compares.no_more(first, second)).then(|| QuantityHeldBack {
            by,
            asked,
            had,
            rounding: self.limits.fails_by_rounding(first, second),
        })
    }

    /// Judges a take of `asked`, fixed or named, by what stands before any
    /// arc of its own firing, which reads `own_read` there. It fits where it
    /// is no more than what is available, that read counted. Where it does
    /// not, each of the minimum, its own read and the others' reads that it
    /// would break is told, in that order, with what is present above that
    /// one: the smallest of them is what is available.
    pub(crate) fn judge_take(&self, asked: Q, own_read: Option<Q>) -> Vec<QuantityHeldBack<Q>> {
        self.judge_take_as(&self.limits, asked, own_read)
    }

    /// [`judge_take`](Self::judge_take), of an amount that a function gave
    /// ([`QuantityLimits::to_judge`]).
    pub(crate) fn judge_given_take(
        &self,
        asked: Q,
        own_read: Option<Q>,
    ) -> Vec<QuantityHeldBack<Q>> {
        self.judge_take_as(&self.limits.to_judge(asked), asked, own_read)
    }

    fn judge_take_as(
        &self,
        compares: &QuantityLimits<Q>,
        asked: Q,
        own_read: Option<Q>,
    ) -> Vec<QuantityHeldBack<Q>> {
        [
            (QuantityBound::Minimum, Some(self.limits.minimum)),
            (QuantityBound::OwnRead, own_read),
            (QuantityBound::Read, self.reading),
        ]
        .into_iter()
        .filter_map(|(by, floor)| self.held_back_as(compares, by, asked, self.above(floor?)))
        .collect()
    }

    /// Judges a put of `asked`, fixed, named or the most left to the
    /// transition function, by what stands once its firing's own fixed take
    /// there has left and before the put itself is counted
    /// ([`as_own_arcs_leave`](Self::as_own_arcs_leave) with the take alone).
    /// It fits where, less `named_take`, a named take of the firing there,
    /// it is no more than the room.
    pub(crate) fn judge_put(&self, asked: Q, named_take: Option<Q>) -> Option<QuantityHeldBack<Q>> {
        self.judge_put_as(&self.limits, asked, named_take)
    }

    /// [`judge_put`](Self::judge_put), of an amount that a function gave
    /// ([`QuantityLimits::to_judge`]).
    pub(crate) fn judge_given_put(
        &self,
        asked: Q,
        named_take: Option<Q>,
    ) -> Option<QuantityHeldBack<Q>> {
        self.judge_put_as(&self.limits.to_judge(asked), asked, named_take)
    }

    fn judge_put_as(
        &self,
        compares: &QuantityLimits<Q>,
        asked: Q,
        named_take: Option<Q>,
    ) -> Option<QuantityHeldBack<Q>> {
        let asked = Q::within(asked.reckoned() - or_zero(named_take));
        self.held_back_as(compares, QuantityBound::Room, asked, self.room())
    }

    /// Judges a read of `asked`: it fits where it is no more than what is
    /// present, whatever the minimum. What its firing takes there as well is
    /// judged with it by [`judge_take`](Self::judge_take).
    pub(crate) fn judge_read(&self, asked: Q) -> Option<QuantityHeldBack<Q>> {
        self.held_back(QuantityBound::Present, asked, Q::within(self.amount))
    }

    /// What a survey arc hands: what is present less its firing's own
    /// `take`, less its firing's own `read` there, in that order.
    pub(crate) fn surveyed(&self, take: Option<Q>, read: Option<Q>) -> Q {
        Q::within(Q::step(self.amount - or_zero(take)) - or_zero(read))
    }

    /// Judges a survey arc: it enables only while what it hands
    /// ([`surveyed`](Self::surveyed)) is at least its `at_least`. One with
    /// none never holds its transition back, a number below 0 included.
    pub(crate) fn judge_survey(
        &self,
        at_least: Option<Q>,
        take: Option<Q>,
        read: Option<Q>,
    ) -> Option<QuantityHeldBack<Q>> {
        self.held_back(QuantityBound::AtLeast, at_least?, self.surveyed(take, read))
    }

    /// Judges an inhibitor arc by what stands before the firing: it enables
    /// only while less than `asked` is present, by more than the tolerance.
    /// What is out is not counted; what is read or would be taken is.
    pub(crate) fn judge_inhibitor(&self, asked: Q) -> Option<QuantityHeldBack<Q>> {
        let had = Q::within(self.amount);
        let enables = self.limits.less(had.reckoned(), asked.reckoned());
        (!enables).then_some(QuantityHeldBack {
            by: QuantityBound::Inhibitor,
            asked,
            had,
            rounding: false,
        })
    }
}

/// Whether a take that `held_back` was answered for fits but for what other
/// firings read. A fixed take then waits: its transition is enabled with
/// degree 0. A named take never waits for a read.
pub(crate) fn waits_for_a_read<Q>(held_back: &[QuantityHeldBack<Q>]) -> bool {
    !held_back.is_empty()
        && held_back
            .iter()
            .all(|reason| reason.by == QuantityBound::Read)
}

// ----- the amounts of arcs --------------------------------------------------------

/// `amount`, declared by an arc that takes from the place named `place`, of
/// these `limits`, or that `puts` into it, as the place keeps it; or why no
/// such arc may declare it, in words. It is a finite number above 0, more than
/// the place's tolerance ([`fixed_amount_contradiction`]), and no more than
/// the capacity less the minimum, one subtraction, compared exactly as every
/// figure declared is. On a batch transition this last is asked of its `least`
/// times the amount, 1 on any other.
pub(crate) fn declared_amount<Q: Quantity>(
    place: &str,
    limits: &QuantityLimits<Q>,
    amount: Q,
    puts: bool,
    least: u64,
) -> Result<Q, String> {
    let amount = declared_above_0(place, limits, amount, "an arc moves more than 0")?;
    let never = if puts {
        FITS_BELOW_THE_MINIMUM
    } else {
        NEVER_TAKEN
    };
    let whole = amount.multiplied(least);
    let shown = if least > 1 {
        each_time_and_at_the_least(amount, least)
    } else {
        amount.text()
    };
    match more_than_the_limits_leave(limits, whole, ("the amount", &shown), never) {
        Some(more) => Err(more),
        None => Ok(amount),
    }
}

/// `3 each time, 12 at its least of 4 times`: what an arc of a batch
/// transition moves of `amount`.
pub(crate) fn each_time_and_at_the_least<Q: Quantity>(amount: Q, least: u64) -> String {
    format!(
        "{} each time, {} at its least of {least} times",
        amount.text(),
        Q::reckoned_text(amount.multiplied(least))
    )
}

/// Why no arc may take more than the capacity less the minimum.
const NEVER_TAKEN: &str = "no firing could take it";

/// Why no arc may put more than the capacity less the minimum.
const FITS_BELOW_THE_MINIMUM: &str = "it would fit only while the place stands below its minimum";

/// Why `value`, declared as `what` and written as `shown`, which has to fit
/// between the limits, `never` does, one subtraction, compared exactly; `None`
/// where it does.
fn more_than_the_limits_leave<Q: Quantity>(
    limits: &QuantityLimits<Q>,
    value: Q::Reckoned,
    (what, shown): (&str, &str),
    never: &str,
) -> Option<String> {
    let capacity = limits.capacity?;
    let more = value > capacity.reckoned() - limits.minimum.reckoned();
    more.then(|| {
        format!(
            "{what} is {shown}, more than the capacity {} less the minimum {}: {never}",
            capacity.text(),
            limits.minimum.text()
        )
    })
}

/// Who chooses the amount of an arc at each firing, and what the arc does with
/// it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChosenBy {
    /// The transition function gives what an output arc puts, and a firing
    /// keeps room for the most.
    TransitionFunction,
    /// The binding function gives what an input arc takes.
    NamedTake,
    /// The binding function gives what an output arc puts.
    NamedPut,
}

/// The limits `at_least` and `at_most` that an arc on the place named `place`,
/// of these `limits`, declares for an amount chosen `by` one of a transition's
/// functions, as the place keeps them; or every reason it may not, in words.
/// The least is 0 or more; the most is above 0, more than the place's
/// tolerance and no more than the capacity less the minimum, since the place
/// could never give or take more, and neither is a least of its own that has no
/// most beside it; and the least is no more than the most, asked only where each
/// alone is sound. A most of `None` is any of an amount left to the transition
/// function, only where no capacity is declared, since a firing keeps room for
/// the most, and no most at all of a named one. They are compared exactly, as
/// every figure declared is.
pub(crate) fn declared_limits<Q: Quantity>(
    place: &str,
    limits: &QuantityLimits<Q>,
    by: ChosenBy,
    [at_least, at_most]: [LimitRead<'_, Q>; 2],
) -> Result<(Q, Option<Q>), Vec<String>> {
    let (the_least, the_most) = (at_least.said("at_least"), at_most.said("at_most"));
    let finite = |number: Q, what: &str| {
        let unfit = || format!("{what} is {}: a real number is finite", number.text());
        number.settled().ok_or_else(unfit)
    };
    let named = by != ChosenBy::TransitionFunction;
    let never = if by == ChosenBy::NamedTake {
        NEVER_TAKEN
    } else {
        FITS_BELOW_THE_MINIMUM
    };
    let least = match at_least.number {
        Err(why) => Err(why),
        Ok(least) => finite(least.unwrap_or(Q::ZERO), &the_least).and_then(|least| {
            if least < Q::ZERO {
                let does = if by == ChosenBy::NamedTake {
                    "takes"
                } else {
                    "puts"
                };
                let least = least.text();
                return Err(format!("{the_least} is {least}: an arc {does} 0 or more"));
            }
            // One that is a parameter may be set to a least that fits.
            let alone = named && at_most.number == Ok(None) && at_least.from.is_none();
            let more = alone.then(|| {
                let least = (least.reckoned(), &*least.text());
                more_than_the_limits_leave(limits, least.0, (&the_least, least.1), never)
            });
            more.flatten().map_or(Ok(least), Err)
        }),
    };
    let most = match (at_most.number, limits.capacity) {
        (Err(why), _) => Err(why),
        (Ok(None), Some(capacity)) if !named => Err(format!(
            "the at_most is \"any\", and the place has a capacity of {}: a firing keeps room for \
             the most its transition function may give, so declare a number",
            capacity.text()
        )),
        (Ok(None), _) => Ok(None),
        (Ok(Some(most)), _) => finite(most, &the_most).and_then(|most| {
            if most <= Q::ZERO {
                let most = most.text();
                return Err(format!("{the_most} is {most}: an arc's most is above 0"));
            }
            let nothing = limits
                .tolerance
                .filter(|_| limits.is_nothing(most))
                .map(|within| nothing_words(place, most.any(), within.any(), &the_most));
            let more = || {
                let shown = (&*the_most, &*most.text());
                more_than_the_limits_leave(limits, most.reckoned(), shown, never)
            };
            nothing.or_else(more).map_or(Ok(Some(most)), Err)
        }),
    };
    match (least, most) {
        (Ok(least), Ok(Some(most))) if least > most => Err(vec![format!(
            "{the_least} is {}, above {the_most}{} {}",
            least.text(),
            if at_most.from.is_some() { "," } else { "" },
            most.text()
        )]),
        (Ok(least), Ok(most)) => Ok((least, most)),
        (least, most) => Err(least.err().into_iter().chain(most.err()).collect()),
    }
}

/// A limit an arc declares for an amount chosen at each firing, as it stands.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LimitRead<'n, Q> {
    /// The net parameter it is read from, `None` for a number of its own.
    pub(crate) from: Option<&'n str>,
    /// The number, `None` for no such limit, or why the parameter holds none,
    /// in words.
    pub(crate) number: Result<Option<Q>, String>,
}

impl<Q> LimitRead<'_, Q> {
    /// It, as a refusal calls the limit named `limit`.
    fn said(&self, limit: &str) -> String {
        match self.from {
            Some(name) => format!("the {limit} from parameter {name:?}"),
            None => format!("the {limit}"),
        }
    }
}

/// Which limit of its arc an amount that a transition function gave passes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PassedLimit<Q> {
    /// The least, or else the most.
    pub(crate) least: bool,
    pub(crate) limit: Q,
    /// Whether only rounding stands between the two, as for
    /// [`QuantityHeldBack::rounding`].
    pub(crate) rounding: bool,
}

/// Which of the arc's limits `amount` passes, 0 or more, that a transition
/// function gave at a place of these `limits`: less than `at_least`, or more
/// than `at_most`, `None` for any. They are compared with the place's
/// tolerance, but exactly where that takes the amount as nothing, as an amount
/// that small is compared wherever it moves beside others.
pub(crate) fn passed_limit<Q: Quantity>(
    limits: &QuantityLimits<Q>,
    amount: Q,
    at_least: Q,
    at_most: Option<Q>,
) -> Option<PassedLimit<Q>> {
    let compares = limits.to_judge(amount);
    let passed = |least, limit: Q| PassedLimit {
        least,
        limit,
        rounding: limits.fails_by_rounding(amount.reckoned(), limit.reckoned()),
    };
    if compares.less(amount.reckoned(), at_least.reckoned()) {
        return Some(passed(true, at_least));
    }
    at_most
        .filter(|most| !compares.no_more(amount.reckoned(), most.reckoned()))
        .map(|most| passed(false, most))
}

/// `amount`, a fixed one that an arc on the place named `place`, of these
/// `limits`, declares, whatever the arc does with it, as the place keeps it;
/// or why it may not: it is a finite number above 0, for which `above_0` is
/// the reason, and more than the place's tolerance.
fn declared_above_0<Q: Quantity>(
    place: &str,
    limits: &QuantityLimits<Q>,
    amount: Q,
    above_0: &str,
) -> Result<Q, String> {
    let amount = settled_number(amount, "the amount").map_err(|unfit| unfit.to_string())?;
    if amount <= Q::ZERO {
        return Err(format!("the amount is {}: {above_0}", amount.text()));
    }
    match fixed_amount_contradiction(place, limits, amount) {
        Some(nothing) => Err(nothing),
        None => Ok(amount),
    }
}

/// `value`, declared as `what`, which has to be present for a firing; or why
/// it never is, compared exactly: it is more than the capacity.
fn within_the_capacity<Q: Quantity>(
    limits: &QuantityLimits<Q>,
    value: Q,
    what: &str,
    never: &str,
) -> Result<Q, String> {
    match limits.capacity {
        Some(capacity) if value > capacity => Err(format!(
            "{what} is {}, more than the capacity {}: {never}",
            value.text(),
            capacity.text()
        )),
        _ => Ok(value),
    }
}

/// [`declared_amount`], of an arc that reads the place: no more than the
/// capacity, whatever the minimum.
pub(crate) fn declared_read<Q: Quantity>(
    place: &str,
    limits: &QuantityLimits<Q>,
    amount: Q,
) -> Result<Q, String> {
    let amount = declared_above_0(place, limits, amount, "an arc reads more than 0")?;
    within_the_capacity(limits, amount, "the amount", "no firing could read it")
}

/// [`declared_amount`], of an inhibitor arc on the place. It is not judged
/// against the limits.
pub(crate) fn declared_inhibitor<Q: Quantity>(
    place: &str,
    limits: &QuantityLimits<Q>,
    amount: Q,
) -> Result<Q, String> {
    declared_above_0(
        place,
        limits,
        amount,
        "an inhibitor arc's amount is above 0",
    )
}

/// `at_least`, the least a survey arc on a place of these `limits` declares,
/// as the place keeps it, or why it may not: a finite number, 0 or below
/// included, no more than the capacity. It is a threshold and no amount
/// moved, so a tolerance may cover it.
pub(crate) fn declared_least<Q: Quantity>(
    limits: &QuantityLimits<Q>,
    at_least: Q,
) -> Result<Q, String> {
    let at_least = settled_number(at_least, "the at_least").map_err(|unfit| unfit.to_string())?;
    within_the_capacity(
        limits,
        at_least,
        "the at_least",
        "no firing could survey it",
    )
}

/// An arc of a transition that no firing could satisfy beside the others the
/// transition has at the place, even with the place full.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum LeavesTooLittle<Q> {
    /// Its read, for which its take leaves too little.
    ForTheRead,
    /// Its survey, for which its take and its read leave no more than this.
    ForTheSurvey(Q),
}

/// Which arc of a transition that takes `take` from a place of these
/// `limits`, reads `read` there and surveys at least `at_least`, each a number
/// it may declare alone, no firing could satisfy beside the others. Subtracted
/// as a firing is judged and compared exactly.
pub(crate) fn leaves_too_little<Q: Quantity>(
    limits: &QuantityLimits<Q>,
    take: Option<Q>,
    read: Option<Q>,
    at_least: Option<Q>,
) -> Option<LeavesTooLittle<Q>> {
    let capacity = limits.capacity?;
    if let (Some(take), Some(read)) = (take, read)
        && take.reckoned() > Q::step(capacity.reckoned() - read.reckoned())
    {
        return Some(LeavesTooLittle::ForTheRead);
    }
    let left = QuantityStanding::new(*limits, capacity, &[]).surveyed(take, read);
    (at_least? > left).then_some(LeavesTooLittle::ForTheSurvey(left))
}

/// Why no arc on the place named `place`, of these `limits`, may declare the
/// fixed `amount`, a number above 0, in words; `None` where one may. At a
/// place with a tolerance it is more than that, one time's amount on a batch
/// transition too, since a smaller one is nothing there.
pub(crate) fn fixed_amount_contradiction<Q: Quantity>(
    place: &str,
    limits: &QuantityLimits<Q>,
    amount: Q,
) -> Option<String> {
    let tolerance = limits.tolerance?;
    let nothing = limits.is_nothing(amount);
    nothing.then(|| nothing_words(place, amount.any(), tolerance.any(), "the amount"))
}

/// An amount a firing takes or puts, with the limits of its place. One
/// firing may move whole numbers and reals.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum AmountMoved {
    Whole(QuantityLimits<i64>, i64),
    Real(QuantityLimits<f64>, f64),
}

/// Whether a firing that takes and puts the amounts `moved` moves none: each
/// is nothing at its own place, 0 where that declares no tolerance. Where one
/// is more, the others move with it as given. What a firing reads it does not
/// move. Whoever asks looks at the firing's tokens, and at what is left to
/// its transition function.
pub(crate) fn moves_nothing(moved: impl IntoIterator<Item = AmountMoved>) -> bool {
    moved.into_iter().all(|moved| match moved {
        AmountMoved::Whole(limits, amount) => limits.is_nothing(amount),
        AmountMoved::Real(limits, amount) => limits.is_nothing(amount),
    })
}

/// What the arcs of a batch transition move at one place, each `None` where
/// there is no such arc.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BatchAmountsAt<Q: Quantity> {
    /// What stands there before any arc of the firing.
    pub(crate) standing: QuantityStanding<Q>,
    /// The fixed amount one time takes.
    pub(crate) take: Option<Q>,
    /// The fixed amount one time puts.
    pub(crate) put: Option<Q>,
    /// What the whole firing reads, once.
    pub(crate) read: Option<Q>,
    /// The least its survey asks for, of what every time leaves.
    pub(crate) at_least: Option<Q>,
}

impl<Q: Quantity> BatchAmountsAt<Q> {
    /// Whether a firing of `times` times fits here. Its whole take is judged
    /// as one take, and its whole put as one put beside what that take
    /// leaves.
    pub(crate) fn fits(&self, times: u64) -> bool {
        let whole = |amount: Option<Q>| match amount {
            Some(one) => one.times(times).map(Some),
            None => Some(None),
        };
        let (Some(take), Some(put)) = (whole(self.take), whole(self.put)) else {
            return false; // past the range, which bounds every place
        };
        let standing = &self.standing;
        let left = standing.as_own_arcs_leave(take, None, None);
        take.is_none_or(|take| standing.judge_take(take, self.read).is_empty())
            && self
                .read
                .is_none_or(|read| standing.judge_read(read).is_none())
            && standing
                .judge_survey(self.at_least, take, self.read)
                .is_none()
            && put.is_none_or(|put| left.judge_put(put, None).is_none())
    }

    /// About the most times, up to `limit`, that a firing fits here: what each
    /// limit leaves, divided by what one time takes from it, the smallest. A
    /// tolerance, less than any fixed amount, adds one time at the most.
    fn about(&self, limit: u64) -> u64 {
        let standing = &self.standing;
        let mut about = limit;
        if let Some(take) = self.take {
            let floors = [standing.reading, self.read].into_iter().flatten();
            let floor = floors.fold(standing.limits.minimum, larger);
            about = about.min(take.goes_into(standing.above(floor).reckoned(), limit));
            if let Some(at_least) = self.at_least {
                let surveyed = standing.surveyed(None, self.read);
                let left = surveyed.reckoned() - at_least.reckoned();
                about = about.min(take.goes_into(left, limit));
            }
        }
        if let Some(put) = self.put {
            let more = put.reckoned() - or_zero(self.take);
            if more > Q::ZERO.reckoned() {
                let each = Q::within(more);
                about = about.min(each.goes_into(standing.room().reckoned(), limit));
            }
        }
        about
    }
}

/// A [`BatchAmountsAt`] of either type.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AnyBatchAmounts {
    Whole(BatchAmountsAt<i64>),
    Real(BatchAmountsAt<f64>),
}

impl AnyBatchAmounts {
    /// [`BatchAmountsAt::fits`].
    fn fits(&self, times: u64) -> bool {
        match self {
            AnyBatchAmounts::Whole(at) => at.fits(times),
            AnyBatchAmounts::Real(at) => at.fits(times),
        }
    }

    /// [`BatchAmountsAt::about`].
    fn about(&self, limit: u64) -> u64 {
        match self {
            AnyBatchAmounts::Whole(at) => at.about(limit),
            AnyBatchAmounts::Real(at) => at.about(limit),
        }
    }

    /// Whether rounding may let more times fit here where fewer do not: a real
    /// place that is both taken from and put into.
    pub(crate) fn rounds(&self) -> bool {
        matches!(self, AnyBatchAmounts::Real(at) if at.take.is_some() && at.put.is_some())
    }

    /// This, or, where rounding may let more times fit, what is taken here
    /// alone, which bounds the times as at any other place.
    fn that_bounds(&self) -> AnyBatchAmounts {
        match self {
            AnyBatchAmounts::Real(at) if self.rounds() => {
                AnyBatchAmounts::Real(BatchAmountsAt { put: None, ..*at })
            }
            _ => *self,
        }
    }
}

/// The most times, up to `limit`, what the transition's other arcs and its
/// own bounds allow, for which the whole firing fits at every one of `places`
/// ([`BatchAmountsAt::fits`]), 0 where not even once does. It is worked out
/// from what stands there, and never by asking of one number of times after
/// another.
///
/// At a place that is taken from or put into, not both, a firing of more times
/// never fits where one of fewer does not, and at one of whole numbers nothing
/// is rounded. There the most is what a division gives, put right by the
/// numbers beside it ([`most_by_division`]).
///
/// At a real place that is both, rounding may make one number of times miss
/// and a larger one fit: a full place that is given back as much as is taken.
/// There the range from 0 to `limit` is halved until one number is left: the
/// middle, the higher of two, is kept where it fits, and it and all above it
/// are dropped where it does not. The Python library so comes to the same
/// number. The answer always fits, and may be less than the most, but is at
/// least `least`, the fewest times of the batch, where that fits.
pub(crate) fn most_times(places: &[AnyBatchAmounts], limit: u64, least: u64) -> u64 {
    most_times_judged(places, limit, least, &AnyBatchAmounts::fits)
}

/// [`most_times`], by `fits`, which a test counts.
fn most_times_judged(
    places: &[AnyBatchAmounts],
    limit: u64,
    least: u64,
    fits: &dyn Fn(&AnyBatchAmounts, u64) -> bool,
) -> u64 {
    let bounding: Vec<AnyBatchAmounts> = places.iter().map(AnyBatchAmounts::that_bounds).collect();
    let most = most_by_division(&bounding, limit, fits);
    if !places.iter().any(AnyBatchAmounts::rounds) {
        return most;
    }
    let rounded = places.iter().filter(|place| place.rounds());
    let all_fit = |times| times <= most && rounded.clone().all(|place| fits(place, times));
    let (mut low, mut high) = (0, limit);
    while low < high {
        let middle = high - (high - low) / 2;
        if all_fit(middle) {
            low = middle;
        } else {
            high = middle - 1;
        }
    }
    if low < least && all_fit(least) {
        least
    } else {
        low
    }
}

/// [`most_times`] at `places` where a firing of more times never fits where
/// one of fewer does not. The smallest number that a division gives
/// ([`BatchAmountsAt::about`]) is tried, and the one above it or below it: past
/// 2^53, where a real no longer holds every whole number, the division may be
/// further out, and the step to the next number tried is then doubled each time
/// and what is left halved.
fn most_by_division(
    places: &[AnyBatchAmounts],
    limit: u64,
    fits: &dyn Fn(&AnyBatchAmounts, u64) -> bool,
) -> u64 {
    let all_fit = |times| places.iter().all(|place| fits(place, times));
    if limit < 1 || !all_fit(1) {
        return 0;
    }
    let about = places.iter().map(|place| place.about(limit));
    let about = about.fold(limit, u64::min).max(1);
    // `low` fits, and `high` does not, or is past the limit.
    let (mut low, mut high, mut step) = (1, limit.saturating_add(1), 1_u64);
    if about == 1 || all_fit(about) {
        low = about;
        while low + 1 < high {
            let above = low.saturating_add(step).min(limit);
            if !all_fit(above) {
                high = above;
                break;
            }
            (low, step) = (above, step.saturating_mul(2));
        }
    } else {
        high = about;
        while low < high.saturating_sub(step) {
            if all_fit(high - step) {
                low = high - step;
                break;
            }
            (high, step) = (high - step, step.saturating_mul(2));
        }
    }
    while low + 1 < high {
        let middle = low + (high - low) / 2;
        if all_fit(middle) {
            low = middle;
        } else {
            high = middle;
        }
    }
    low
}

// ----- "as much as fits" ----------------------------------------------------------

/// A place at which arcs of one transition name one amount.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct NamedAmountAt<Q: Quantity> {
    /// What stands there as the transition's own fixed amounts leave it
    /// ([`QuantityStanding::as_own_arcs_leave`]).
    pub(crate) standing: QuantityStanding<Q>,
    /// Whether an arc that takes names it there.
    pub(crate) takes: bool,
    /// Whether an arc that puts names it there.
    pub(crate) puts: bool,
}

impl<Q: Quantity> NamedAmountAt<Q> {
    /// The most the amount may be here, `None` where no arc names it. One
    /// that puts back where the amount is taken from sets no bound of its
    /// own, since the put less the take is 0.
    fn bound(&self) -> Option<Q> {
        if self.takes {
            Some(self.standing.available())
        } else {
            self.puts.then(|| self.standing.room())
        }
    }
}

/// The first contradiction in what "as much as fits" is given. Its least, 0
/// or more, is no more than its most, above 0. No most is needed where a
/// place bounds the amount: one it is taken from, or one with a capacity
/// that it is put into.
pub(crate) fn check_as_much_as_fits<Q: Quantity>(
    places: &[NamedAmountAt<Q>],
    least: Q,
    most: Option<Q>,
) -> Result<(), QuantityContradiction<Q>> {
    if !places.iter().any(|place| place.takes || place.puts) {
        return Err(QuantityContradiction::NoArc);
    }
    let least = settled_number(least, "the least of as much as fits")?;
    let most = most
        .map(|most| settled_number(most, "the most of as much as fits"))
        .transpose()?;
    if least < Q::ZERO {
        return Err(QuantityContradiction::LeastBelowZero { least });
    }
    match most {
        Some(most) if most <= Q::ZERO => Err(QuantityContradiction::MostNotAboveZero { most }),
        Some(most) if least > most => Err(QuantityContradiction::LeastAboveMost { least, most }),
        Some(_) => Ok(()),
        None => places
            .iter()
            .any(|place| place.takes || (place.puts && place.standing.limits.capacity.is_some()))
            .then_some(())
            .ok_or(QuantityContradiction::Unbounded),
    }
}

/// The standard binding function that gives a named amount: the largest that
/// fits at every arc naming it, up to its `most`, or `None`, that nothing
/// can move, where that is below its `least`, which is judged with the
/// tolerance of the place whose figure bounds the amount, the first where two
/// bound it alike. A fixed put beside a named take may still not fit, and is
/// judged as every amount is.
pub(crate) fn as_much_as_fits<Q: Quantity>(
    places: &[NamedAmountAt<Q>],
    least: Q,
    most: Option<Q>,
) -> Result<Option<Q>, QuantityContradiction<Q>> {
    check_as_much_as_fits(places, least, most)?;
    let of_places = places.iter();
    let of_places = of_places.filter_map(|at| Some((at.bound()?, Some(&at.standing.limits))));
    let bounds = of_places.chain(most.map(|most| (most, None)));
    // The first of several that bound it alike.
    let first = bounds.reduce(|first, next| if next.0 < first.0 { next } else { first });
    Ok(first.and_then(|(fits, limits)| {
        let less = match limits {
            Some(limits) => limits.less(fits.reckoned(), least.reckoned()),
            None => fits < least,
        };
        (!less).then_some(fits)
    }))
}

// ----- writes from outside --------------------------------------------------------

/// Why a write from outside is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuantityRefusalReason {
    /// An amount added or removed is no more than the tolerance, and so is
    /// nothing there. Told alone.
    WithinTolerance,
    /// It would pass the capacity, or the range where none is declared.
    PlaceFull,
    /// It would leave less than the minimum, and less than before.
    BelowMinimum,
    /// A firing reads what it would take away.
    AmountBeingRead,
}

/// One reason a write from outside is refused. It is refused whole, every
/// reason told, those of the place's own limits first.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct QuantityRefusal<Q> {
    pub(crate) reason: QuantityRefusalReason,
    /// The figure that does not fit.
    pub(crate) asked: Q,
    /// The figure it was compared with.
    pub(crate) had: Q,
    /// Whether only rounding stands between the two, as in
    /// [`QuantityHeldBack`]. Never where a set is refused because the place is
    /// read, which compares nothing.
    pub(crate) rounding: bool,
}

/// `amount` as one to add or remove from outside: a number above 0.
pub(crate) fn written_amount<Q: Quantity>(amount: Q) -> Result<Q, QuantityContradiction<Q>> {
    let amount = settled_number(amount, "the amount")?;
    if amount > Q::ZERO {
        Ok(amount)
    } else {
        Err(QuantityContradiction::NotAboveZero { amount })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LARGEST: f64 = f64::MAX;

    fn limits<Q: Quantity>(minimum: Q, capacity: Option<Q>) -> QuantityLimits<Q> {
        let declared = QuantityLimits::declared(minimum, capacity);
        declared.settled().expect("limits a place may have")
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
            assert_eq!(real_from_whole(i128::from(whole)), real, "{whole}");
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
            // Halfway between two texts of as many digits: the even one.
            (32_345_327_831_117.0 / 32.0, "1010791494722.4062"),
            (-642_147_115_928_537.0 / 8.0, "-80268389491067.12"),
            (1_864_927_124_118_369.0 / 8.0, "233115890514796.12"),
            (6_760_242_883_325_293.0 / 4.0, "1690060720831323.2"),
            // A power of 2, whose nearest text of as many digits reads back
            // as its neighbour below.
            (9_007_199_254_740_992.0, "9007199254740992.0"),
            (2.0_f64.powi(-1022), "2.2250738585072014e-308"),
            (2.0_f64.powi(-44), "5.684341886080802e-14"),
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
            QuantityLimits::declared(minimum, capacity)
                .settled()
                .unwrap_err()
                .to_string()
        };
        let whole = QuantityLimits::declared(0, Some(-18));
        assert_eq!(
            whole.settled().unwrap_err().to_string(),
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
    ) -> Level<Q> {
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
            Level {
                amount: 7,
                out: 3,
                coming: 3,
                minimum: 1,
                capacity: Some(20),
                available: 3,
                room: Some(7),
                reading: Some(4),
                tolerance: None,
            }
        );
        assert_eq!(
            level(limits(0.5, None), 2.0, &[put(1.0)]),
            Level {
                amount: 2.0,
                out: 0.0,
                coming: 0.0,
                minimum: 0.5,
                capacity: None,
                available: 1.5,
                room: None,
                reading: None,
                tolerance: None,
            },
            "without a capacity nothing is coming and no room is told"
        );
    }

    #[test]
    fn a_level_whose_takes_pass_the_range_agrees_with_itself() {
        let place = limits(i64::MIN, Some(i64::MAX));
        let there = level(place, i64::MAX, &[take(i64::MAX), take(5)]);
        assert_eq!((there.amount, there.out), (-5, i64::MAX));
        assert_eq!(there.contradictions(), []);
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
            Level {
                amount: 4,
                out: 0,
                coming: 1,
                minimum: 1,
                capacity: Some(10),
                available: 3,
                room: Some(5),
                reading: Some(1),
                tolerance: None,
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

    // ----- judging -----

    fn back<Q>(by: QuantityBound, asked: Q, had: Q) -> QuantityHeldBack<Q> {
        QuantityHeldBack {
            by,
            asked,
            had,
            rounding: false,
        }
    }

    /// `Wine`, whole, of minimum 1, and what `Taste` holds there.
    fn wine(number: i64, tastes: usize) -> QuantityStanding<i64> {
        let taste = QuantityHold::of_firing(Some(2), None, Some(5));
        standing(limits(1, None), number, &vec![taste; tastes])
    }

    #[test]
    fn a_take_of_exactly_what_is_available_fits_and_one_more_is_held_back_by_the_minimum() {
        assert_eq!(wine(10, 0).judge_take(9, None), []);
        assert_eq!(
            wine(10, 0).judge_take(10, None),
            [back(QuantityBound::Minimum, 10, 9)]
        );
        assert_eq!(
            wine(0, 0).judge_take(1, None),
            [back(QuantityBound::Minimum, 1, 0)]
        );
        assert_eq!(wine(0, 0).judge_take(0, None), []);
    }

    #[test]
    fn a_take_and_a_read_of_one_firing_add_up() {
        assert_eq!(wine(7, 0).judge_take(2, Some(5)), []);
        let short = wine(6, 0).judge_take(2, Some(5));
        assert_eq!(short, [back(QuantityBound::OwnRead, 2, 1)]);
        assert!(
            !waits_for_a_read(&short),
            "no other firing's end would let it fit"
        );
    }

    #[test]
    fn a_take_that_fits_but_for_what_others_read_is_told_apart() {
        let pour = wine(10, 1).judge_take(3, None);
        assert_eq!(pour, []);
        assert!(!waits_for_a_read(&pour));
        let waiting = wine(10, 2).judge_take(3, None);
        assert_eq!(waiting, [back(QuantityBound::Read, 3, 1)]);
        assert!(waits_for_a_read(&waiting));
    }

    #[test]
    fn a_take_that_breaks_several_is_told_each_the_minimum_first() {
        let every = wine(10, 2).judge_take(6, Some(2));
        assert_eq!(
            every,
            [
                back(QuantityBound::Minimum, 6, 5),
                back(QuantityBound::OwnRead, 6, 4),
                back(QuantityBound::Read, 6, 1)
            ]
        );
        assert!(!waits_for_a_read(&every));
        assert_eq!(wine(10, 2).available(), 1, "the smallest told");
    }

    #[test]
    fn a_balance_may_be_taken_below_0_to_its_minimum() {
        let balance = standing(limits(-500, None), 100, &[]);
        assert_eq!(balance.judge_take(600, None), []);
        assert_eq!(
            balance.judge_take(601, None),
            [back(QuantityBound::Minimum, 601, 600)]
        );
        assert_eq!(balance.surveyed(Some(600), None), -500);
        assert_eq!(balance.judge_survey(None, Some(600), None), None);
        assert_eq!(
            balance.judge_survey(Some(0), Some(600), None),
            Some(back(QuantityBound::AtLeast, 0, -500))
        );
    }

    #[test]
    fn a_put_of_exactly_the_room_fits_and_one_more_is_held_back_by_it() {
        let crates = standing(limits(0, Some(9)), 4, &[put(1)]);
        assert_eq!(crates.judge_put(4, None), None);
        assert_eq!(
            crates.judge_put(5, None),
            Some(back(QuantityBound::Room, 5, 4))
        );
    }

    #[test]
    fn a_put_beside_a_take_of_its_firing_is_judged_less_that_take() {
        let full = standing(limits(0, Some(9)), 9, &[]);
        let left = full.as_own_arcs_leave(Some(2), None, None);
        assert_eq!(left.judge_put(2, None), None);
        assert_eq!(
            left.judge_put(3, None),
            Some(back(QuantityBound::Room, 3, 2))
        );
        assert_eq!(full.judge_put(2, Some(2)), None);
        assert_eq!(full.judge_put(1, Some(2)), None);
        assert_eq!(
            full.judge_put(3, Some(2)),
            Some(back(QuantityBound::Room, 1, 0))
        );
    }

    #[test]
    fn the_range_holds_a_put_where_no_capacity_is_declared() {
        let place = limits(0, None);
        let nearly = i64::MAX - 807;
        assert_eq!(standing(place, nearly, &[]).judge_put(500, None), None);
        assert_eq!(
            standing(place, nearly, &[put(500)]).judge_put(500, None),
            Some(back(QuantityBound::Room, 500, 307))
        );
    }

    #[test]
    fn a_read_needs_its_amount_present_whatever_the_minimum() {
        assert_eq!(standing(limits(8, None), 5, &[]).judge_read(5), None);
        assert_eq!(
            standing(limits(0, None), 7, &[take(3)]).judge_read(5),
            Some(back(QuantityBound::Present, 5, 4))
        );
        assert_eq!(wine(10, 1).judge_read(8), None, "reads are shared");
    }

    #[test]
    fn a_survey_hands_what_its_firing_s_own_take_and_then_its_read_leave() {
        assert_eq!(wine(10, 0).surveyed(Some(2), Some(5)), 3);
        assert_eq!(wine(10, 1).surveyed(Some(2), Some(5)), 1);
        assert_eq!(wine(10, 1).surveyed(None, None), 8, "others' reads count");
        assert_eq!(wine(10, 1).judge_survey(Some(1), Some(2), Some(5)), None);
        assert_eq!(
            wine(10, 1).judge_survey(Some(2), Some(2), Some(5)),
            Some(back(QuantityBound::AtLeast, 2, 1))
        );
        let real = standing(limits(0.0, None), 1.0, &[]);
        assert_eq!(
            real.surveyed(Some(0.7), Some(0.1)),
            0.200_000_000_000_000_04
        );
        assert_eq!((1.0 - 0.1) - 0.7, 0.200_000_000_000_000_07);
    }

    #[test]
    fn an_inhibitor_counts_what_is_present_and_not_what_is_out() {
        let place = limits(0.0, None);
        assert_eq!(
            standing(place, 2.4, &[take(1.0)]).judge_inhibitor(1.5),
            None
        );
        assert_eq!(
            standing(place, 1.5, &[]).judge_inhibitor(1.5),
            Some(back(QuantityBound::Inhibitor, 1.5, 1.5))
        );
        assert_eq!(wine(3, 0).judge_inhibitor(4), None);
        assert_eq!(
            wine(6, 0).judge_inhibitor(4),
            Some(back(QuantityBound::Inhibitor, 4, 6))
        );
    }

    // ----- "as much as fits" -----

    fn takes<Q: Quantity>(standing: QuantityStanding<Q>) -> NamedAmountAt<Q> {
        NamedAmountAt {
            standing,
            takes: true,
            puts: false,
        }
    }

    fn puts<Q: Quantity>(standing: QuantityStanding<Q>) -> NamedAmountAt<Q> {
        NamedAmountAt {
            standing,
            takes: false,
            puts: true,
        }
    }

    #[test]
    fn as_much_as_fits_is_the_smallest_of_what_each_arc_allows_and_its_most() {
        let tank = takes(wine(10, 0));
        let trough = puts(standing(limits(0, Some(9)), 3, &[]));
        let anywhere = puts(standing(limits(0, None), 0, &[]));
        let nearly_full = puts(standing(limits(0, None), i64::MAX - 5, &[]));
        assert_eq!(as_much_as_fits(&[tank], 0, None), Ok(Some(9)));
        assert_eq!(as_much_as_fits(&[tank, trough], 0, None), Ok(Some(6)));
        assert_eq!(as_much_as_fits(&[tank, trough], 0, Some(4)), Ok(Some(4)));
        assert_eq!(as_much_as_fits(&[tank, trough], 6, None), Ok(Some(6)));
        assert_eq!(as_much_as_fits(&[tank, trough], 7, None), Ok(None));
        assert_eq!(as_much_as_fits(&[tank, trough], 4, Some(4)), Ok(Some(4)));
        assert_eq!(as_much_as_fits(&[tank, anywhere], 0, None), Ok(Some(9)));
        assert_eq!(as_much_as_fits(&[nearly_full], 0, Some(9)), Ok(Some(5)));
        assert_eq!(as_much_as_fits(&[takes(wine(1, 0))], 0, None), Ok(Some(0)));
        let back_again = NamedAmountAt {
            puts: true,
            ..takes(standing(limits(0, Some(9)), 9, &[]))
        };
        assert_eq!(as_much_as_fits(&[back_again], 0, None), Ok(Some(9)));
    }

    #[test]
    fn as_much_as_fits_counts_the_transition_s_own_read() {
        let own = wine(10, 0).as_own_arcs_leave(None, None, Some(5));
        assert_eq!(as_much_as_fits(&[takes(own)], 0, None), Ok(Some(5)));
        assert_eq!(wine(10, 0).judge_take(5, Some(5)), []);
    }

    #[test]
    fn as_much_as_fits_with_a_least_and_a_most_over_an_enabling_degree() {
        let fits = |most, earlier: &[i64]| {
            let holds: Vec<_> = earlier.iter().map(|&amount| take(amount)).collect();
            as_much_as_fits(
                &[takes(standing(limits(0, None), 10, &holds))],
                3,
                Some(most),
            )
        };
        assert_eq!(fits(4, &[]), Ok(Some(4)));
        assert_eq!(fits(4, &[4]), Ok(Some(4)));
        assert_eq!(fits(4, &[4, 4]), Ok(None));
        assert_eq!(fits(10, &[]), Ok(Some(10)));
        assert_eq!(fits(10, &[10]), Ok(None));
    }

    #[test]
    fn what_contradicts_itself_is_refused_in_words() {
        let one = standing(limits(0, None), 1, &[]);
        let unnamed = NamedAmountAt {
            takes: false,
            ..takes(one)
        };
        let words = |places: &[NamedAmountAt<i64>], least, most| {
            let refused = as_much_as_fits(places, least, most).unwrap_err();
            refused.to_string()
        };
        let no_arc = "as much as fits is given no arc that names its amount";
        assert_eq!(words(&[], 0, None), no_arc);
        assert_eq!(words(&[unnamed], 0, Some(5)), no_arc);
        assert_eq!(
            words(&[takes(one)], -1, None),
            "the least of as much as fits is -1: it is 0 or more"
        );
        assert_eq!(
            words(&[takes(one)], 0, Some(0)),
            "the most of as much as fits is 0: it is above 0"
        );
        assert_eq!(
            words(&[takes(one)], 5, Some(4)),
            "the least of as much as fits, 5, is above its most, 4"
        );
        assert_eq!(
            words(&[puts(one)], 0, None),
            "as much as fits is given no most, and no place bounds its amount"
        );
        let real = takes(standing(limits(0.0, None), 1.0, &[]));
        let refused = |least, most| {
            check_as_much_as_fits(&[real], least, most)
                .unwrap_err()
                .to_string()
        };
        assert_eq!(
            refused(0.0, Some(f64::INFINITY)),
            "the most of as much as fits is inf: a real number is finite"
        );
        assert_eq!(
            refused(f64::NAN, None),
            "the least of as much as fits is nan: a real number is finite"
        );
    }

    #[test]
    fn no_most_is_needed_where_a_place_bounds_the_amount() {
        let anywhere = puts(standing(limits(0.0, None), 1.0, &[]));
        let vat = takes(standing(limits(0.0, None), 1.0, &[]));
        let water = puts(standing(limits(0.0, Some(2.0)), 1.0, &[]));
        for place in [vat, water] {
            assert_eq!(check_as_much_as_fits(&[place, anywhere], 0.0, None), Ok(()));
        }
    }

    // ----- a landing and a failure -----

    #[test]
    fn a_landing_takes_and_then_puts() {
        let whole = QuantityHold::of_firing(Some(3), Some(5), None);
        assert_eq!(limits(0, Some(9)).landed(7, &whole, Some(5)), 9);
        let real = QuantityHold::of_firing(Some(0.1), Some(0.1), None);
        assert_eq!(limits(0.0, None).landed(0.3, &real, Some(0.1)), 0.3);
        assert_eq!((0.3 + 0.1) - 0.1, 0.300_000_000_000_000_04);
    }

    #[test]
    fn what_is_left_to_the_transition_function_frees_what_it_does_not_use() {
        let place = limits(0.0, Some(3.0));
        let up_to_2 = put(2.0);
        assert_eq!(level(place, 0.0, &[up_to_2]).room, Some(1.0));
        let number = place.landed(0.0, &up_to_2, Some(0.5));
        assert_eq!(level(place, number, &[]).room, Some(2.5));
    }

    #[test]
    fn filling_a_place_that_rounding_would_carry_past_its_capacity_lands_at_it() {
        let dissolved = limits(0.0, Some(0.9));
        let room = level(dissolved, 0.3, &[]).room.unwrap();
        assert_eq!(room, 0.600_000_000_000_000_1);
        assert_eq!(0.3 + room, 0.900_000_000_000_000_1);
        let fits = as_much_as_fits(&[puts(standing(dissolved, 0.3, &[]))], 0.0, None);
        assert_eq!(fits, Ok(Some(room)));
        assert_eq!(dissolved.landed(0.3, &put(room), Some(room)), 0.9);
        assert_eq!(dissolved.added(0.3, &[], room), Ok(0.9));
    }

    #[test]
    fn emptying_a_place_that_rounding_would_carry_below_its_minimum_lands_at_it() {
        let vat = limits(0.1, None);
        let fits = as_much_as_fits(&[takes(standing(vat, 0.7, &[]))], 0.0, None);
        assert_eq!(fits, Ok(Some(0.6)));
        let out = take(0.6);
        assert_eq!(level(vat, 0.7, &[out]).amount, 0.099_999_999_999_999_98);
        assert_eq!(vat.landed(0.7, &out, None), 0.1);
        assert_eq!(vat.removed(0.7, &[], 0.6), Ok(0.1));
    }

    #[test]
    fn ten_takes_of_a_tenth_in_flight_at_once() {
        let place = limits(0.0, None);
        let tenths = [take(0.1); 10];
        for already in 0..10 {
            let there = standing(place, 1.0, &tenths[..already]);
            assert_eq!(there.judge_take(0.1, None), []);
        }
        let handed = level(place, 1.0, &tenths);
        assert_eq!(handed.out, 0.999_999_999_999_999_9);
        assert_eq!(handed.amount, 1.110_223_024_625_156_5e-16);
        let number = tenths
            .iter()
            .fold(1.0, |number, tenth| place.landed(number, tenth, None));
        assert_eq!(number, 1.387_778_780_781_445_7e-16);
    }

    #[test]
    fn a_put_beside_a_fixed_take_lands_at_the_capacity() {
        let mix = limits(0.0, Some(0.5));
        let left = standing(mix, 0.3, &[]).as_own_arcs_leave(Some(0.1), None, None);
        let room = 0.300_000_000_000_000_04;
        assert_eq!(left.level().amount, 0.199_999_999_999_999_98);
        assert_eq!(left.level().room, Some(room));
        assert_eq!(as_much_as_fits(&[puts(left)], 0.0, None), Ok(Some(room)));
        assert_eq!(left.judge_put(room, None), None);
        let stir = QuantityHold::of_firing(Some(0.1), Some(room), None);
        assert_eq!(mix.landed(0.3, &stir, Some(room)), 0.5);
    }

    #[test]
    fn a_put_beside_a_named_take_that_its_function_made_by_adding_misses_by_a_step() {
        let mix = standing(limits(0.0, Some(0.5)), 0.3, &[]);
        assert_eq!((mix.available(), mix.room()), (0.3, 0.2));
        assert_eq!(mix.judge_take(0.1, None), []);
        assert_eq!(
            mix.judge_put(0.1 + 0.2, Some(0.1)),
            Some(QuantityHeldBack {
                rounding: true,
                ..back(QuantityBound::Room, 0.200_000_000_000_000_04, 0.2)
            })
        );
    }

    #[test]
    fn the_order_firings_land_in_can_change_a_real_by_a_step() {
        let vessel = limits(0.0, Some(1.0));
        let coming = level(vessel, 0.0, &[put(0.3), put(0.2), put(0.1)]);
        assert_eq!((coming.coming, coming.room), (0.6, Some(0.4)));
        let landed_in = |order: [f64; 3]| {
            let number = order.iter().fold(0.0, |number, &amount| {
                vessel.landed(number, &put(amount), Some(amount))
            });
            let there = standing(vessel, number, &[]);
            (number, there.room(), there.judge_put(0.4, None).is_none())
        };
        assert_eq!(landed_in([0.3, 0.2, 0.1]), (0.6, 0.4, true));
        assert_eq!(
            landed_in([0.1, 0.2, 0.3]),
            (0.600_000_000_000_000_1, 0.399_999_999_999_999_9, false)
        );
    }

    #[test]
    fn a_landing_may_end_a_step_short_of_the_limit_it_was_handed() {
        let place = limits(0.0, Some(0.9));
        assert_eq!(standing(place, 0.2, &[]).room(), 0.7);
        let number = place.landed(0.2, &put(0.7), Some(0.7));
        assert_eq!(number, 0.899_999_999_999_999_9);
    }

    #[test]
    fn a_landing_lifts_to_the_minimum_only_a_place_it_took_from() {
        let low = limits(5, None);
        assert_eq!(low.landed(2, &put(1), Some(1)), 3);
        let took_nothing = QuantityHold::of_firing(Some(0), Some(1), None);
        assert_eq!(low.landed(2, &took_nothing, Some(1)), 3);
        assert_eq!(low.landed(2, &take(1).as_a_set_leaves(), Some(1)), 3);
        assert_eq!(low.added(2, &[], 1), Ok(3));
    }

    #[test]
    fn a_failure_does_not_touch_the_number() {
        let place = limits(0.0, None);
        assert_eq!(place.failed(0.9, &take(0.2)), 0.9);
        assert_eq!((0.9 - 0.2) + 0.2, 0.899_999_999_999_999_9);
    }

    #[test]
    fn a_landing_ends_at_the_range_where_no_capacity_is_declared() {
        let more = put(LARGEST);
        assert_eq!(
            limits(0.0, None).landed(LARGEST, &more, Some(LARGEST)),
            LARGEST
        );
        assert_eq!(limits(0, None).landed(i64::MAX, &put(5), Some(5)), i64::MAX);
        // Past the range between the take and the put.
        let both = QuantityHold::of_firing(Some(LARGEST), Some(LARGEST), None);
        let lowest = limits(-LARGEST, None);
        assert_eq!(lowest.landed(-LARGEST, &both, Some(LARGEST)), 0.0);
    }

    // ----- writes from outside, and a save -----

    fn refused<Q: Quantity, const N: usize>(
        reasons: [(QuantityRefusalReason, Q, Q); N],
    ) -> Result<Q, Vec<QuantityRefusal<Q>>> {
        Err(reasons
            .map(|(reason, asked, had)| QuantityRefusal {
                reason,
                asked,
                had,
                rounding: false,
            })
            .to_vec())
    }

    use QuantityRefusalReason::{AmountBeingRead, BelowMinimum, PlaceFull, WithinTolerance};

    #[test]
    fn a_set_makes_what_is_present_the_number_set() {
        let tank = limits(1.0, Some(10.0));
        let holds = [take(2.5), put(3.0)];
        let before = level(tank, 6.0, &holds);
        assert_eq!((before.amount, before.out), (3.5, 2.5));
        assert_eq!((before.coming, before.room), (3.0, Some(1.0)));
        assert_eq!(tank.set_to(6.0, &holds, 4.0), Ok(4.0));
        let since = holds.map(QuantityHold::as_a_set_leaves);
        let after = level(tank, 4.0, &since);
        assert_eq!((after.amount, after.room), (4.0, Some(0.5)));
        assert_eq!(tank.saved(4.0, &since), 6.5);
        let [drain, fill] = since;
        assert_eq!(tank.failed(4.0, &drain), 6.5);
        assert_eq!(tank.landed(4.0, &drain, None), 4.0);
        assert_eq!(tank.landed(6.5, &fill, Some(3.0)), 9.5);
        assert_eq!(tank.landed(4.0, &fill, Some(3.0)), 7.0);
    }

    #[test]
    fn a_set_is_refused_past_the_capacity_below_the_minimum_or_while_the_place_is_read() {
        let tank = limits(1.0, Some(10.0));
        let quiet = [take(2.5), put(3.0)];
        let gauged = [take(2.5), put(3.0), read(1.0)];
        assert_eq!(tank.set_to(6.0, &quiet, 4.5), Ok(4.5));
        assert_eq!(tank.set_to(6.0, &quiet, 1.0), Ok(1.0));
        let too_much = (PlaceFull, 10.5, 10.0);
        let too_little = (BelowMinimum, 0.5, 1.0);
        for (value, alone) in [(5.0, too_much), (0.5, too_little)] {
            assert_eq!(tank.set_to(6.0, &quiet, value), refused([alone]));
            assert_eq!(
                tank.set_to(6.0, &gauged, value),
                refused([alone, (AmountBeingRead, value, 1.0)])
            );
        }
        assert_eq!(
            tank.set_to(6.0, &gauged, 4.0),
            refused([(AmountBeingRead, 4.0, 1.0)])
        );
    }

    #[test]
    fn a_set_adds_what_is_out_and_then_what_is_coming_to_the_number_set() {
        assert_eq!(0.1 + (0.2 + 0.3), 0.6);
        assert_eq!(
            limits(0.0, Some(0.6)).set_to(0.2, &[take(0.2), put(0.3)], 0.1),
            Err(vec![QuantityRefusal {
                reason: PlaceFull,
                asked: 0.600_000_000_000_000_1,
                had: 0.6,
                rounding: true,
            }])
        );
    }

    #[test]
    fn a_set_past_the_range_is_refused_where_no_capacity_is_declared() {
        const TOP: i64 = i64::MAX;
        let place = limits(0, None);
        assert_eq!(place.set_to(10, &[take(10)], TOP - 10), Ok(TOP - 10));
        assert_eq!(
            place.set_to(10, &[take(10)], TOP - 9),
            refused([(PlaceFull, TOP, TOP)])
        );
        assert_eq!(
            limits(0.0, None).set_to(LARGEST, &[take(LARGEST)], LARGEST),
            refused([(PlaceFull, LARGEST, LARGEST)])
        );
    }

    #[test]
    fn a_set_below_the_minimum_may_raise_a_place_that_stands_lower() {
        let low = limits(5, None);
        assert_eq!(low.set_to(2, &[], 3), Ok(3));
        assert_eq!(low.set_to(2, &[], 2), Ok(2));
        assert_eq!(low.set_to(2, &[], 1), refused([(BelowMinimum, 1, 5)]));
    }

    #[test]
    fn a_set_to_what_is_present_is_done_though_that_shows_a_step_below_the_minimum() {
        let place = limits(-0.1, Some(1.0));
        let out = [take(0.1 + 0.2)];
        let present = level(place, 0.2, &out).amount;
        assert_eq!(present, -0.100_000_000_000_000_03);
        assert_eq!(place.set_to(0.2, &out, present), Ok(present));
        assert_eq!(place.landed(0.2, &out[0], None), -0.1);
    }

    #[test]
    fn what_comes_back_after_a_set_ends_at_the_capacity() {
        let place = limits(0.0, Some(0.9));
        let taken = [take(0.600_000_000_000_000_1).as_a_set_leaves()];
        assert_eq!(place.failed(0.3, &taken[0]), 0.9);
        assert_eq!(place.saved(0.3, &taken), 0.9);
        let low = limits(5, None).failed(2, &take(1).as_a_set_leaves());
        assert_eq!(low, 3, "and is not lifted to the minimum");
    }

    #[test]
    fn a_save_writes_the_exact_number_and_adds_the_total_of_what_a_set_left_out() {
        let place = limits(0.0, None);
        let holds = [take(0.2), take(0.3)];
        assert_eq!(place.saved(0.7, &holds), 0.7);
        let since = holds.map(QuantityHold::as_a_set_leaves);
        assert_eq!(place.saved(0.1, &since), 0.6);
        assert_eq!((0.1 + 0.2) + 0.3, 0.600_000_000_000_000_1);
        assert_eq!(limits(5, None).saved(2, &[]), 2, "never lifted");
    }

    #[test]
    fn an_amount_past_the_room_is_not_added() {
        let place = limits(0, Some(10));
        assert_eq!(place.added(5, &[put(3)], 2), Ok(7));
        assert_eq!(place.added(5, &[put(3)], 3), refused([(PlaceFull, 3, 2)]));
        assert_eq!(
            limits(0, None).added(i64::MAX - 1, &[], 2),
            refused([(PlaceFull, 2, 1)])
        );
    }

    #[test]
    fn an_amount_that_a_read_or_the_minimum_keeps_is_not_removed() {
        let wine = limits(1, None);
        let taste = [QuantityHold::of_firing(Some(2), None, Some(5))];
        assert_eq!(wine.removed(10, &taste, 3), Ok(7));
        assert_eq!(
            wine.removed(10, &taste, 4),
            refused([(AmountBeingRead, 4, 3)])
        );
        assert_eq!(
            wine.removed(10, &taste, 8),
            refused([(BelowMinimum, 8, 7), (AmountBeingRead, 8, 3)])
        );
        assert_eq!(
            wine.set_to(10, &taste, 9),
            refused([(AmountBeingRead, 9, 5)])
        );
        assert_eq!(
            limits(5, None).removed(3, &[], 1),
            refused([(BelowMinimum, 1, 0)])
        );
    }

    #[test]
    fn an_amount_added_or_removed_is_above_0() {
        assert_eq!(written_amount(1), Ok(1));
        assert_eq!(written_amount(0.1), Ok(0.1));
        let words = |refused: QuantityContradiction<f64>| refused.to_string();
        assert_eq!(
            written_amount(0).unwrap_err().to_string(),
            "the amount is 0: an amount added or removed is above 0"
        );
        assert_eq!(
            written_amount(-0.5).map_err(words),
            Err("the amount is -0.5: an amount added or removed is above 0".to_owned())
        );
        assert_eq!(
            written_amount(f64::NAN).map_err(words),
            Err("the amount is nan: a real number is finite".to_owned())
        );
    }

    // ----- a tolerance: two numbers -----

    /// Limits with a tolerance, as a real place declares them.
    fn tolerant(minimum: f64, capacity: Option<f64>, tolerance: f64) -> QuantityLimits<f64> {
        let mut declared = QuantityLimits::declared(minimum, capacity);
        declared.declare_tolerance(tolerance);
        declared.settled().expect("limits a place may have")
    }

    /// A place from 0.0 without a capacity, with `tolerance`, or none.
    fn of_tolerance(tolerance: Option<f64>) -> QuantityLimits<f64> {
        tolerance.map_or(limits(0.0, None), |tolerance| {
            tolerant(0.0, None, tolerance)
        })
    }

    #[test]
    fn two_numbers_are_the_same_amount_or_one_is_less() {
        use std::cmp::Ordering::{self, Equal, Greater, Less};
        let huge = 1e16;
        for (first, second, tolerance, outcome) in [
            // The tolerance apart, and a step of a number to each side.
            (1.0, 1.5, Some(0.5), Equal),
            (1.5, 1.0, Some(0.5), Equal),
            (1.0, 1.5_f64.next_up(), Some(0.5), Less),
            (1.0, 1.5_f64.next_down(), Some(0.5), Equal),
            (1.0, 1.5, Some(0.5_f64.next_down()), Less),
            (1.0, 1.5, Some(0.5_f64.next_up()), Equal),
            (1.5_f64.next_up(), 1.0, Some(0.5), Greater),
            // Below 0, and across it.
            (-1.5, -1.0, Some(0.5), Equal),
            (-1.5, -1.0, Some(0.25), Less),
            (-0.25, 0.25, Some(0.5), Equal),
            (-0.25, 0.5, Some(0.5), Less),
            // Tiny.
            (0.0, 5e-324, Some(5e-324), Equal),
            (0.0, 1e-323, Some(5e-324), Less),
            (1e-300, 2e-300, Some(1e-300), Equal),
            // Huge: the tolerance is less than the numbers' own step.
            (huge, huge, Some(1e-6), Equal),
            (huge, huge + 2.0, Some(1e-6), Less),
            (huge + 2.0, huge, Some(1.5), Greater),
            (huge, huge + 2.0, Some(2.0), Equal),
            // Their difference passes the range.
            (-LARGEST, LARGEST, Some(LARGEST), Less),
            (LARGEST, -LARGEST, Some(LARGEST), Greater),
            (f64::INFINITY, LARGEST, Some(LARGEST), Greater),
            // None: exact.
            (0.1 + 0.2, 0.3, None, Greater),
            (0.3, 0.3, None, Equal),
        ] {
            let place = of_tolerance(tolerance);
            let found = |first, second| -> Ordering {
                match (place.less(first, second), place.same(first, second)) {
                    (true, false) => Less,
                    (false, true) => Equal,
                    (false, false) => Greater,
                    (true, true) => panic!("less and the same: {first} {second}"),
                }
            };
            let said = format!("{first} and {second}, {tolerance:?}");
            assert_eq!(found(first, second), outcome, "{said}");
            assert_eq!(found(second, first), outcome.reverse(), "{said}");
            assert_eq!(place.no_more(first, second), outcome != Greater, "{said}");
            assert_eq!(place.no_more(second, first), outcome != Less, "{said}");
        }
    }

    #[test]
    fn a_tolerance_is_compared_with_the_difference_and_added_to_neither_number() {
        assert_eq!(1e16 + 1.5, 1e16 + 2.0, "added, 1.5 is rounded up");
        let there = standing(tolerant(0.0, None, 1.5), 1e16, &[]);
        assert_eq!(there.judge_take(1e16 + 2.0, None).len(), 1);
    }

    #[test]
    fn whole_numbers_that_no_f64_tells_apart_are_compared_exactly() {
        let most = 1_i64 << 53;
        assert_eq!((most + 1) as f64, most as f64);
        let balance = limits(0, Some(most));
        let there = standing(balance, most, &[]);
        assert_eq!(there.judge_take(most, None), []);
        assert_eq!(there.judge_take(most + 1, None).len(), 1);
        assert!(balance.set_to(0, &[], most + 1).is_err());
    }

    // ----- a tolerance: judging -----

    #[test]
    fn a_take_within_the_tolerance_of_what_is_available_fits() {
        let short = 0.099_999_999_999_999_92;
        let at = |number, tolerance| standing(tolerant(0.0, None, tolerance), number, &[]);
        assert_eq!(at(short, 1e-6).judge_take(0.1, None), []);
        assert_eq!(at(0.25, 0.25).judge_take(0.5, None), []);
        let past = 0.5_f64.next_up();
        assert_eq!(
            at(0.25, 0.25).judge_take(past, None),
            [back(QuantityBound::Minimum, past, 0.25)]
        );
        let below_0 = standing(tolerant(-2.5, None, 0.25), -2.0, &[]);
        assert_eq!(below_0.judge_take(0.75, None), []);
    }

    #[test]
    fn a_take_is_judged_with_the_tolerance_against_its_own_read_and_others_too() {
        let there = standing(tolerant(0.5, None, 0.25), 2.0, &[read(1.0)]);
        assert_eq!(there.judge_take(1.25, Some(1.0)), []);
        assert_eq!(
            there.judge_take(1.5, Some(1.0)),
            [
                back(QuantityBound::OwnRead, 1.5, 1.0),
                back(QuantityBound::Read, 1.5, 1.0)
            ]
        );
        assert!(waits_for_a_read(&there.judge_take(1.5, None)));
    }

    #[test]
    fn a_put_within_the_tolerance_of_the_room_fits() {
        let mix = standing(tolerant(0.0, Some(0.5), 1e-9), 0.3, &[]);
        assert_eq!(mix.judge_put(0.1 + 0.2, Some(0.1)), None);
        let half_full = standing(tolerant(0.0, Some(2.0), 0.25), 1.0, &[]);
        assert_eq!(half_full.judge_put(1.25, None), None);
        let past = 1.25_f64.next_up();
        assert_eq!(
            half_full.judge_put(past, None),
            Some(back(QuantityBound::Room, past, 1.0))
        );
    }

    #[test]
    fn eight_puts_of_a_tenth_are_enough_for_a_read_and_a_survey_of_0_8() {
        let eight = total([0.1; 8]);
        assert_eq!(eight, 0.799_999_999_999_999_9);
        let at = |number, tolerance| standing(tolerant(0.0, None, tolerance), number, &[]);
        let survey = |there: QuantityStanding<f64>, asked| there.judge_survey(asked, None, None);
        assert_eq!(at(eight, 1e-6).judge_read(0.8), None);
        assert_eq!(survey(at(eight, 1e-6), Some(0.8)), None);
        assert_eq!(at(0.5, 0.25).judge_read(0.75), None);
        assert_eq!(survey(at(0.5, 0.25), Some(0.75)), None);
        let past = 0.75_f64.next_up();
        assert_eq!(
            at(0.5, 0.25).judge_read(past),
            Some(back(QuantityBound::Present, past, 0.5))
        );
        assert_eq!(
            survey(at(0.5, 0.25), Some(past)),
            Some(back(QuantityBound::AtLeast, past, 0.5))
        );
    }

    #[test]
    fn an_inhibitor_enables_only_below_its_amount_by_more_than_the_tolerance() {
        let eight = 0.799_999_999_999_999_9;
        assert_eq!(
            standing(limits(0.0, None), eight, &[]).judge_inhibitor(0.8),
            None
        );
        let at = |number, tolerance| standing(tolerant(0.0, None, tolerance), number, &[]);
        assert_eq!(
            at(eight, 1e-6).judge_inhibitor(0.8),
            Some(back(QuantityBound::Inhibitor, 0.8, eight))
        );
        assert!(at(0.5, 0.25).judge_inhibitor(0.75).is_some());
        assert_eq!(at(0.5, 0.25).judge_inhibitor(0.75_f64.next_up()), None);
    }

    #[test]
    fn of_a_read_and_an_inhibitor_of_one_amount_exactly_one_enables() {
        for (present, amount, tolerance) in [
            (0.799_999_999_999_999_9, 0.8, Some(1e-6)),
            (1e16, 1e16 + 2.0, Some(1.5)),
            (0.3, 0.1 + 0.2, None),
            (0.5, 0.6, Some(0.1)),
            (0.6, 0.5, Some(0.1)),
            (1.1, 1.2, Some(0.1)),
            (0.7, 0.8, Some(0.1)),
            (LARGEST, 1.0, Some(1e300)),
        ] {
            let there = standing(of_tolerance(tolerance), present, &[]);
            let reads = there.judge_read(amount).is_none();
            let inhibits = there.judge_inhibitor(amount).is_some();
            assert_eq!(reads, inhibits, "{present} {amount} {tolerance:?}");
        }
    }

    #[test]
    fn a_write_is_judged_with_the_tolerance() {
        let place = tolerant(1.0, Some(2.0), 0.25);
        let past = 0.75_f64.next_up();
        assert!(place.added(1.5, &[], 0.75).is_ok());
        assert!(place.removed(1.5, &[], 0.75).is_ok());
        assert_eq!(
            place.added(1.5, &[], past),
            refused([(PlaceFull, past, 0.5)])
        );
        assert_eq!(
            place.removed(1.5, &[], past),
            refused([(BelowMinimum, past, 0.5)])
        );
        let drain = [take(0.25)];
        assert!(place.set_to(1.5, &drain, 2.0).is_ok(), "2.25 in all");
        let more = 2.0_f64.next_up();
        assert_eq!(
            place.set_to(1.5, &drain, more),
            refused([(PlaceFull, more + 0.25, 2.0)])
        );
        assert!(place.set_to(1.5, &[], 0.75).is_ok());
        let less = 0.75_f64.next_down();
        assert_eq!(
            place.set_to(1.5, &[], less),
            refused([(BelowMinimum, less, 1.0)])
        );
        assert_eq!(
            place.set_to(0.625, &[], 0.5),
            refused([(BelowMinimum, 0.5, 1.0)]),
            "it stands lower, and 0.5 is less than before, compared exactly"
        );
        assert_eq!(place.set_to(0.625, &[], 0.625), Ok(0.625));
    }

    #[test]
    fn a_sum_past_the_range_is_past_the_capacity_whatever_the_tolerance() {
        assert_eq!(
            tolerant(0.0, None, 1e300).set_to(LARGEST, &[take(LARGEST)], LARGEST),
            refused([(PlaceFull, LARGEST, LARGEST)])
        );
    }

    // ----- a tolerance: an amount that is nothing -----

    #[test]
    fn an_amount_is_nothing_up_to_exactly_the_tolerance_and_0_alone_with_none() {
        for tolerance in [0.25, 0.1, 1e-6, 5e-324, 1e300] {
            let place = tolerant(0.0, None, tolerance);
            for nothing in [tolerance, tolerance.next_down(), 0.0] {
                assert!(place.is_nothing(nothing), "{nothing} at {tolerance}");
            }
            assert!(!place.is_nothing(tolerance.next_up()), "{tolerance}");
        }
        assert!(limits(0.0, None).is_nothing(0.0) && !limits(0.0, None).is_nothing(5e-324));
        assert!(limits(0, None).is_nothing(0) && !limits(0, None).is_nothing(1));
    }

    #[test]
    fn an_amount_added_or_removed_that_is_nothing_is_refused_for_that_alone() {
        let to_4 = tolerant(0.0, Some(4.0), 0.25);
        let held = QuantityHold::of_firing(Some(1.0), Some(3.0), None);
        for (place, number, holds) in [
            (to_4, 2.0, vec![]),
            (to_4, 0.0, vec![]),
            (to_4, 4.0, vec![]),
            (tolerant(5.0, None, 0.25), 2.0, vec![]),
            (tolerant(0.0, None, 0.25), 2.0, vec![read(2.0)]),
            (to_4, 2.0, vec![held]),
            (tolerant(-3.0, Some(-1.0), 0.25), -2.0, vec![]),
        ] {
            for amount in [0.25, 0.25_f64.next_down(), 5e-324] {
                let alone = refused([(WithinTolerance, amount, 0.25)]);
                assert_eq!(place.added(number, &holds, amount), alone);
                assert_eq!(place.removed(number, &holds, amount), alone);
            }
            let more = 0.25_f64.next_up();
            for outcome in [
                place.added(number, &holds, more),
                place.removed(number, &holds, more),
            ] {
                let told = outcome.err().unwrap_or_default();
                assert!(told.iter().all(|told| told.reason != WithinTolerance));
            }
        }
    }

    #[test]
    fn one_step_more_than_the_tolerance_is_added_and_removed() {
        let (place, more) = (tolerant(0.0, Some(4.0), 0.25), 0.25_f64.next_up());
        assert_eq!(place.added(2.0, &[], more), Ok(2.0 + more));
        assert_eq!(place.removed(2.0, &[], more), Ok(2.0 - more));
        assert!(2.0 - more < 2.0 && 2.0 < 2.0 + more);
    }

    /// It would fit each time, and the place would land at 0 again.
    #[test]
    fn an_empty_place_gives_nothing_away_a_little_at_a_time() {
        let empty = tolerant(0.0, None, 0.1);
        assert_eq!(standing(empty, 0.0, &[]).judge_take(0.05, None), []);
        assert!(empty.removed(0.0, &[], 0.05).is_err());
        assert!(tolerant(5.0, None, 0.1).removed(2.0, &[], 0.05).is_err());
    }

    #[test]
    fn without_a_tolerance_any_amount_above_0_moves() {
        let real = limits(0.0, None);
        assert_eq!(real.added(0.0, &[], 5e-324), Ok(5e-324));
        assert_eq!(real.removed(5e-324, &[], 5e-324), Ok(0.0));
        assert_eq!(limits(0, None).added(0, &[], 1), Ok(1));
        assert_eq!(limits(0, None).removed(1, &[], 1), Ok(0));
    }

    /// It says what is there, and is no amount moved.
    #[test]
    fn a_set_to_about_what_is_present_is_done() {
        for value in [2.0, 2.05, 1.95, 2.1] {
            let place = tolerant(0.0, Some(4.0), 0.1);
            assert_eq!(place.set_to(2.0, &[], value), Ok(value));
        }
    }

    #[test]
    fn a_fixed_amount_that_is_nothing_is_refused_on_an_arc_in_whole_words() {
        let place = tolerant(0.0, None, 0.1);
        assert_eq!(
            fixed_amount_contradiction("Syrup", &place, 0.05).as_deref(),
            Some(
                "the amount 0.05 is no more than the tolerance 0.1 of quantitative place \
                 \"Syrup\", and so is nothing there"
            )
        );
        assert!(fixed_amount_contradiction("Syrup", &place, 0.1).is_some());
        let more = 0.1_f64.next_up();
        assert_eq!(fixed_amount_contradiction("Syrup", &place, more), None);
        let exact = limits(0.0, None);
        assert_eq!(fixed_amount_contradiction("Syrup", &exact, 5e-324), None);
        let bottles = limits(0, None);
        assert_eq!(fixed_amount_contradiction("Bottles", &bottles, 1), None);
    }

    #[test]
    fn a_firing_moves_nothing_where_each_amount_is_nothing_at_its_own_place() {
        let at = |tolerance, amount| AmountMoved::Real(of_tolerance(tolerance), amount);
        let coarse = |amount| at(Some(0.25), amount);
        let fine = |amount| at(Some(0.01), amount);
        let exact = |amount| at(None, amount);
        let whole = |amount| AmountMoved::Whole(limits(0, None), amount);
        for nothing in [
            vec![coarse(0.25)],
            vec![coarse(0.25), fine(0.01)],
            vec![exact(0.0), coarse(0.25), whole(0)],
            vec![],
        ] {
            assert!(moves_nothing(nothing.clone()), "{nothing:?}");
        }
        for something in [
            vec![coarse(0.25_f64.next_up())],
            // One amount from the one place to the other.
            vec![coarse(0.05), fine(0.05)],
            vec![fine(0.05), coarse(0.05)],
            vec![exact(5e-324), coarse(0.25)],
            vec![coarse(0.25), whole(1)],
        ] {
            assert!(!moves_nothing(something.clone()), "{something:?}");
        }
    }

    // ----- a tolerance: the number at rest -----

    #[test]
    fn a_landing_within_the_tolerance_of_a_limit_on_either_side_lands_at_it() {
        let vat = tolerant(1.0, Some(3.0), 0.125);
        let (above, below) = (1.125_f64.next_up(), 2.875_f64.next_down());
        for (ends, kept) in [
            (1.125, 1.0),
            (above, above),
            (1.0625, 1.0),
            (1.0, 1.0),
            (0.875, 1.0),
            (2.0, 2.0),
            (2.875, 3.0),
            (below, below),
            (3.0, 3.0),
            (3.125, 3.0),
        ] {
            if ends < 3.0 {
                assert_eq!(3.0 - (3.0 - ends), ends);
                assert_eq!(vat.landed(3.0, &take(3.0 - ends), None), kept, "{ends}");
            }
            let more = ends - 0.75;
            assert_eq!(0.75 + more, ends);
            assert_eq!(vat.landed(0.75, &put(more), Some(more)), kept, "{ends}");
        }
    }

    #[test]
    fn a_place_emptied_a_tenth_at_a_time_ends_empty() {
        let emptied = |place: QuantityLimits<f64>| {
            let mut numbers = vec![0.7];
            for _ in 0..7 {
                let last = numbers[numbers.len() - 1];
                numbers.push(place.landed(last, &take(0.1), None));
            }
            numbers
        };
        let exactly = emptied(limits(0.0, None));
        let syrup = emptied(tolerant(0.0, None, 1e-6));
        assert_eq!(exactly[..7], syrup[..7], "nothing between is rounded");
        assert_eq!((exactly[7], syrup[7]), (2.775_557_561_562_891_4e-17, 0.0));
    }

    #[test]
    fn a_firing_may_be_handed_more_than_stood_there_by_the_tolerance() {
        let syrup = tolerant(0.0, None, 1e-6);
        let number = syrup.landed(syrup.landed(0.3, &take(0.1), None), &take(0.1), None);
        assert_eq!(number, 0.099_999_999_999_999_98);
        let out = level(syrup, number, &[take(0.1)]);
        assert_eq!((out.amount, out.available), (number - 0.1, 0.0));
        assert!(out.amount < 0.0);
        assert_eq!(syrup.landed(number, &take(0.1), None), 0.0);
    }

    #[test]
    fn a_landing_short_of_the_capacity_lands_at_it_where_a_tolerance_is_declared() {
        let dissolved = tolerant(0.0, Some(0.9), 1e-9);
        assert_eq!(dissolved.landed(0.2, &put(0.7), Some(0.7)), 0.9);
    }

    #[test]
    fn a_place_below_its_minimum_is_lifted_to_it_by_the_tolerance_alone() {
        let low = tolerant(5.0, None, 0.125);
        assert_eq!(low.landed(2.0, &put(1.0), Some(1.0)), 3.0);
        assert_eq!(low.landed(2.0, &put(2.875), Some(2.875)), 5.0);
    }

    /// The number a place is built with may stand within the tolerance of a
    /// limit.
    #[test]
    fn a_firing_that_moves_nothing_there_does_not_touch_the_number() {
        let vat = tolerant(1.0, Some(3.0), 0.125);
        assert_eq!(vat.landed(2.9375, &read(1.0), None), 2.9375);
        assert_eq!(vat.landed(2.9375, &put(0.5), Some(0.0)), 2.9375);
        let set_since = take(1.0).as_a_set_leaves();
        assert_eq!(vat.landed(2.9375, &set_since, None), 2.9375);
        assert_eq!(vat.failed(2.9375, &take(1.0)), 2.9375);
        assert_eq!(vat.saved(2.9375, &[take(1.0)]), 2.9375, "no set");
    }

    #[test]
    fn a_write_lands_at_a_limit_too() {
        let vat = tolerant(1.0, Some(3.0), 0.125);
        for (amount, full, empty) in [(1.125, 3.0, 1.0), (0.875, 3.0, 1.0), (0.75, 2.75, 1.25)] {
            assert_eq!(vat.added(2.0, &[], amount), Ok(full));
            assert_eq!(vat.removed(2.0, &[], amount), Ok(empty));
        }
        for (value, kept) in [
            (3.125, 3.0),
            (2.875, 3.0),
            (2.5, 2.5),
            (1.125, 1.0),
            (0.875, 1.0),
        ] {
            assert_eq!(vat.set_to(2.0, &[], value), Ok(kept));
        }
        let low = tolerant(5.0, None, 0.125);
        assert_eq!(low.set_to(2.0, &[], 3.0), Ok(3.0), "below, as before");
    }

    #[test]
    fn what_comes_back_after_a_set_lands_at_a_limit_too_and_a_save_says_so() {
        let vat = tolerant(1.0, Some(3.0), 0.125);
        let taken = take(1.0).as_a_set_leaves();
        for (number, kept) in [(1.9375, 3.0), (2.0625, 3.0), (1.5, 2.5)] {
            assert_eq!(vat.failed(number, &taken), kept);
            assert_eq!(vat.saved(number, &[taken]), kept);
        }
    }

    /// Not even with the largest tolerance the limits allow: the number half
    /// way between them stays, and one a step from it lands on its side.
    #[test]
    fn no_number_is_within_the_tolerance_of_both_limits() {
        let half = 0.5_f64;
        let narrow = tolerant(0.0, Some(1.0), half.next_down());
        let rests = |number| narrow.at_rest(number, false);
        assert_eq!(
            [half.next_down(), half, half.next_up()].map(rests),
            [0.0, 0.5, 1.0]
        );
    }

    #[test]
    fn a_landing_at_limits_below_0_and_at_huge_ones() {
        let account = tolerant(-3.0, Some(-1.0), 0.125);
        assert_eq!(account.landed(-1.9375, &take(1.0), None), -3.0);
        assert_eq!(account.landed(-1.5, &take(1.0), None), -2.5);
        assert_eq!(account.landed(-2.0, &put(0.9375), Some(0.9375)), -1.0);
        let wide = tolerant(-1.7e308, Some(1.7e308), 1e-6);
        assert_eq!(wide.landed(0.0, &take(1.0), None), -1.0);
        // The step here is 2: only the limit is within the tolerance of it.
        let huge = tolerant(0.0, Some(1e16), 1.5);
        assert_eq!(huge.landed(1e16, &take(2.0), None), 1e16 - 2.0);
    }

    #[test]
    fn without_a_capacity_the_end_of_the_range_is_no_limit_to_land_at() {
        let place = tolerant(0.0, None, 1e300);
        let close = LARGEST.next_down();
        assert_eq!(place.landed(close, &put(1.0), Some(1.0)), close);
        assert_eq!(place.landed(LARGEST, &put(1e299), Some(1e299)), LARGEST);
    }

    // ----- where only rounding is in the way -----

    #[test]
    fn two_figures_are_as_close_as_rounding_leaves_them_by_a_part_of_the_larger() {
        for (asked, had, close) in [
            (0.1, 0.099_999_999_999_999_92, true),
            (0.8, 0.799_999_999_999_999_9, true),
            (0.6, 0.600_000_000_000_000_1, true),
            (1.000_000_000_9, 1.0, true),
            (1.000_000_001_1, 1.0, false),
            (0.1, 0.0999, false),
            (-1.0, -1.000_000_000_9, true),
            // Close to 0 is close to no other number.
            (1e-17, 0.0, false),
            (f64::INFINITY, LARGEST, false),
        ] {
            let exact = limits(0.0, None);
            assert_eq!(exact.fails_by_rounding(asked, had), close, "{asked} {had}");
            assert!(!tolerant(0.0, None, 1e-300).fails_by_rounding(asked, had));
        }
        assert!(!limits(0, None).fails_by_rounding(1_000_000_000_001, 1_000_000_000_000));
    }

    #[test]
    fn every_reason_of_an_amount_that_misses_by_rounding_says_so() {
        fn told(reasons: Vec<QuantityHeldBack<f64>>) -> Vec<(QuantityBound, bool)> {
            reasons
                .iter()
                .map(|each| (each.by, each.rounding))
                .collect()
        }
        let one = |reason: Option<_>| told(reason.into_iter().collect());
        let (tenth, eight) = (0.099_999_999_999_999_92, 0.799_999_999_999_999_9);
        let at = |number| standing(limits(0.0, None), number, &[]);
        assert_eq!(
            told(at(tenth).judge_take(0.1, None)),
            [(QuantityBound::Minimum, true)]
        );
        assert_eq!(
            told(at(tenth).judge_take(0.2, None)),
            [(QuantityBound::Minimum, false)]
        );
        let there = standing(limits(0.25, None), 0.3, &[read(0.2)]);
        assert_eq!(
            told(there.judge_take(0.1, Some(0.2))),
            [
                (QuantityBound::Minimum, false),
                (QuantityBound::OwnRead, true),
                (QuantityBound::Read, true)
            ],
            "each for its own two figures"
        );
        let mix = standing(limits(0.0, Some(0.5)), 0.3, &[]);
        assert_eq!(
            one(mix.judge_put(0.3, None)),
            [(QuantityBound::Room, false)]
        );
        assert_eq!(
            one(at(eight).judge_read(0.8)),
            [(QuantityBound::Present, true)]
        );
        assert_eq!(
            one(at(eight).judge_survey(Some(0.8), None, None)),
            [(QuantityBound::AtLeast, true)]
        );
        // Two equal figures hold an inhibitor back, so rounding explains
        // nothing there.
        for present in [0.8, 0.8_f64.next_up(), 0.9] {
            assert_eq!(
                one(at(present).judge_inhibitor(0.8)),
                [(QuantityBound::Inhibitor, false)]
            );
        }
    }

    #[test]
    fn a_refused_write_says_whether_it_misses_by_rounding() {
        let place = limits(0.1, Some(0.6));
        let told = |outcome: Result<f64, Vec<QuantityRefusal<f64>>>| {
            let refused = outcome.expect_err("refused");
            let each = refused.iter().map(|each| (each.reason, each.rounding));
            each.collect::<Vec<_>>()
        };
        assert_eq!(told(place.added(0.4, &[], 0.2)), [(PlaceFull, true)]);
        assert_eq!(told(place.added(0.4, &[], 0.3)), [(PlaceFull, false)]);
        assert_eq!(told(place.removed(0.3, &[], 0.2)), [(BelowMinimum, true)]);
        let holds = [take(0.2), put(0.3)];
        assert_eq!(told(place.set_to(0.4, &holds, 0.1)), [(PlaceFull, true)]);
        assert_eq!(told(place.set_to(0.4, &holds, 0.2)), [(PlaceFull, false)]);
        assert_eq!(
            told(place.set_to(0.4, &[], 0.1_f64.next_down())),
            [(BelowMinimum, true)]
        );
        assert_eq!(
            told(place.set_to(0.4, &[read(0.3)], 0.3)),
            [(AmountBeingRead, false)]
        );
    }

    #[test]
    fn the_words_of_rounding_name_both_figures_and_what_to_do() {
        assert_eq!(
            rounding_words(0.1, 0.099_999_999_999_999_92),
            "0.1 and 0.09999999999999992 are as close as rounding leaves them, and this place \
             compares them exactly: a tolerance declared on it would take them as the same amount"
        );
    }

    // ----- the times of a batch -----

    /// A place of `limits` that keeps `number`, and what one time takes and
    /// puts there.
    fn batch<Q: Quantity>(
        limits: QuantityLimits<Q>,
        number: Q,
        take: Option<Q>,
        put: Option<Q>,
    ) -> BatchAmountsAt<Q> {
        BatchAmountsAt {
            standing: standing(limits, number, &[]),
            take,
            put,
            read: None,
            at_least: None,
        }
    }

    /// The most times of any number, for `place` alone.
    fn most<Q: Quantity>(place: BatchAmountsAt<Q>) -> u64 {
        up_to(i64::MAX as u64, place)
    }

    /// The most times up to `limit`, for `place` alone.
    fn up_to<Q: Quantity>(limit: u64, place: BatchAmountsAt<Q>) -> u64 {
        most_times(&[Q::batch(place)], limit, 1)
    }

    #[test]
    fn what_several_times_come_to_is_one_multiplication() {
        assert_eq!(0.1_f64.times(3), Some(0.300_000_000_000_000_04));
        assert_eq!(0.1_f64.times(7), Some(0.700_000_000_000_000_1));
        assert_ne!(0.1_f64.times(7), Some(total([0.1; 7])));
        assert_eq!(LARGEST.times(2), None);
        assert_eq!(3_i64.times(5), Some(15));
        assert_eq!(2_i64.times(i64::MAX as u64), None);
        assert_eq!(i64::MIN.times(u64::MAX), None);
    }

    /// 0.7 for 7 bottles of 0.1, which come to 0.7000000000000001.
    #[test]
    fn syrup_a_tenth_at_a_time() {
        let one = |place, number| most(batch(place, number, Some(0.1), None));
        assert_eq!(one(limits(0.0, None), 0.7), 6);
        assert_eq!(one(tolerant(0.0, None, 1e-6), 0.7), 7);
        assert_eq!(one(limits(0.0, None), 0.3), 2);
        assert_eq!(most(batch(limits(0, None), 700, Some(100), None)), 7);
    }

    /// Each time takes 3 of 20, and puts 2.5 where there is room for 6.25:
    /// one firing may move whole numbers and reals.
    #[test]
    fn the_times_fit_at_every_place_whichever_its_type() {
        let crates = batch(limits(0, None), 20, Some(3), None);
        let syrup = batch(limits(0.0, Some(9.25)), 3.0, None, Some(2.5));
        let both = |limit| most_times(&[i64::batch(crates), f64::batch(syrup)], limit, 1);
        assert_eq!((both(5), both(1), both(0)), (2, 1, 0));
        assert_eq!(up_to(5, crates), 5);
        assert_eq!(most_times(&[], 5, 1), 5, "nothing else bounds it");
        let surveyed = BatchAmountsAt {
            at_least: Some(15),
            ..crates
        };
        assert_eq!(most(surveyed), 1, "17 are left");
    }

    #[test]
    fn a_read_and_a_survey_act_once_and_the_minimum_is_left_after_every_time() {
        let of = |number, minimum, take| batch(limits(minimum, None), number, take, None);
        let reads = |place, read| BatchAmountsAt { read, ..place };
        let up_to_4 = |place: BatchAmountsAt<i64>| up_to(4, place);
        assert_eq!(up_to_4(reads(of(5, 0, None), Some(5))), 4);
        assert_eq!(up_to_4(reads(of(4, 0, None), Some(5))), 0);
        assert_eq!(most(of(10, 1, Some(2))), 4);
        assert_eq!(most(reads(of(10, 1, Some(2)), Some(5))), 2);
        assert_eq!(most(of(-20, -30, Some(3))), 3);
    }

    #[test]
    fn a_put_is_judged_beside_what_the_whole_take_leaves() {
        let of =
            |number: i64, take, put| most(batch(limits(0, Some(9)), number, Some(take), Some(put)));
        assert_eq!(of(9, 2, 2), 4);
        assert_eq!(of(8, 1, 2), 1);
        assert_eq!(of(1, 1, 3), 1, "one more would leave less than 0");
    }

    #[test]
    fn the_tolerance_counts_once_for_the_firing_and_not_for_each_time() {
        let takes = |tolerance| {
            let place = tolerant(0.0, None, tolerance);
            most(batch(place, 1.0, Some(0.5), None))
        };
        assert_eq!((takes(0.5), takes(0.5_f64.next_down())), (3, 2));
        let puts = batch(tolerant(0.0, Some(2.0), 0.25), 1.0, None, Some(0.5));
        assert_eq!(most(puts), 2);
    }

    #[test]
    fn a_large_batch_is_worked_out_and_not_counted() {
        const TOP: i64 = i64::MAX;
        assert_eq!(most(batch(limits(0, None), TOP, Some(1), None)), TOP as u64);
        let filled = most(batch(limits(0, None), 0, None, Some(3)));
        assert_eq!(filled, TOP as u64 / 3, "the range holds a put");
        let real = limits(0.0, None);
        assert_eq!(most(batch(real, 1e300, Some(1.0), None)), TOP as u64);
        assert_eq!(most(batch(real, 0.0, None, Some(1e300))), 179_769_313);
        let fine = batch(tolerant(0.0, None, 1e-6), 1e9, Some(1e-3), None);
        assert_eq!(most(fine), 1_000_000_000_000);
    }

    /// A full place given back what is taken. The answer always fits; a
    /// tolerance makes it the most.
    #[test]
    fn rounding_may_make_one_number_of_times_miss_and_a_larger_one_fit() {
        let vat = batch(limits(0.0, Some(2.1)), 2.1, Some(0.1), Some(0.1));
        let fits: Vec<_> = (1..=5).map(|times| vat.fits(times)).collect();
        assert_eq!(fits, [true, false, true, false, true]);
        let most: Vec<_> = (1..=5).map(|limit| up_to(limit, vat)).collect();
        assert_eq!(most, [1, 1, 1, 1, 3], "always halved the same way");
        let near = tolerant(0.0, Some(2.1), 1e-9);
        let vat = batch(near, 2.1, Some(0.1), Some(0.1));
        assert_eq!(up_to(4, vat), 4);
    }

    #[test]
    fn beside_such_a_place_every_other_bounds_it_and_the_least_is_tried_where_halving_finds_less() {
        let vat = batch(limits(0.0, Some(2.1)), 2.1, Some(0.1), Some(0.1));
        assert_eq!(most(vat), 21, "all that is there");
        let of =
            |beside: AnyBatchAmounts| most_times(&[f64::batch(vat), beside], i64::MAX as u64, 1);
        let syrup = batch(limits(0.0, None), 0.7, Some(0.1), None);
        assert_eq!(
            of(f64::batch(syrup)),
            1,
            "6 would fit, and halving passes it by"
        );
        assert_eq!(
            of(i64::batch(batch(limits(0, None), 16, Some(1), None))),
            16
        );
        assert_eq!(up_to(4, vat), 1);
        assert_eq!(most_times(&[f64::batch(vat)], 4, 3), 3);
        assert_eq!(
            most_times(&[f64::batch(vat)], 4, 4),
            1,
            "4 times do not fit"
        );
    }

    /// Past 2^53 the division is some steps out, and those are not gone through
    /// one by one.
    #[test]
    fn it_takes_few_reckonings_whatever_the_number() {
        let takes = |number, take| batch(limits(0.0, None), number, Some(take), None);
        let surveyed = BatchAmountsAt {
            at_least: Some(3_409_721_626_161_520.5),
            ..takes(8_081_679_119_907_268.0, 0.000_776_196_898_258_947_8)
        };
        let whole = batch(limits(0, None), 1_000_000_000_000_000_000, Some(7), None);
        let read = BatchAmountsAt {
            read: Some(9e8),
            ..takes(1e9, 1.0)
        };
        let put_back = batch(
            limits(0, Some(1_000_000_000)),
            500_000_000,
            Some(1),
            Some(3),
        );
        let cases: [(AnyBatchAmounts, usize); 10] = [
            (f64::batch(read), 5),
            (i64::batch(put_back), 5),
            (f64::batch(takes(10.0, 1.0)), 5),
            (f64::batch(takes(1e9, 1.0)), 5),
            (
                i64::batch(batch(limits(0, None), 1_000_000_000, Some(1), None)),
                5,
            ),
            (f64::batch(takes(7e16, 0.3)), 24),
            (f64::batch(takes(7e16, 0.7)), 24),
            (f64::batch(takes(9e16, 0.3)), 24),
            (i64::batch(whole), 24),
            (f64::batch(surveyed), 24),
        ];
        for (place, few) in cases {
            let asked = std::cell::Cell::new(0);
            let fits = |place: &AnyBatchAmounts, times| {
                asked.set(asked.get() + 1);
                place.fits(times)
            };
            let times = most_times_judged(&[place], i64::MAX as u64, 1, &fits);
            assert!(place.fits(times) && !place.fits(times + 1), "{place:?}");
            assert!(asked.get() <= few, "{} for {place:?}", asked.get());
            for limit in times.saturating_sub(20)..=times {
                assert_eq!(most_times(&[place], limit, 1), limit, "{place:?}");
            }
        }
    }

    // ----- the story of one place -----

    /// `Taste` takes 2, reads 5 and surveys what is left; `Pour` takes 3;
    /// `Restock`, inhibited at 4, puts 7.
    #[test]
    fn wine_tasted_poured_and_restocked() {
        let place = limits(1, None);
        let tasting = |tastes| {
            let there = wine(10, tastes);
            let fits = there.judge_take(2, Some(5)).is_empty()
                && there.judge_survey(Some(1), Some(2), Some(5)).is_none();
            (fits, there.surveyed(Some(2), Some(5)))
        };
        assert_eq!((tasting(0), tasting(1)), ((true, 3), (true, 1)));
        assert!(!tasting(2).0);

        let one_out = wine(10, 1).level();
        assert_eq!((one_out.amount, one_out.out), (8, 2));
        assert_eq!((one_out.available, one_out.room), (3, None));
        let two_out = wine(10, 2).level();
        assert_eq!((two_out.amount, two_out.reading), (6, Some(5)));
        assert_eq!(two_out.available, 1);

        let taste = QuantityHold::of_firing(Some(2), None, Some(5));
        let tasted = place.landed(place.landed(10, &taste, None), &taste, None);
        assert_eq!(tasted, 6);
        assert!(wine(tasted, 0).judge_inhibitor(4).is_some());
        let poured = place.landed(tasted, &take(3), None);
        assert_eq!(poured, 3);
        assert_eq!(wine(poured, 0).judge_inhibitor(4), None);
        assert_eq!(place.landed(poured, &put(7), Some(7)), 10);
    }

    /// Up to 1.0 of acid reacts at each firing; its gas dissolves in
    /// proportion to the room left in the water, and the rest escapes.
    #[test]
    fn the_figures_of_a_reaction() {
        let (anywhere, water) = (limits(0.0, None), limits(0.0, Some(2.0)));
        let (mut acid, mut dissolved, mut escaped) = (3.0, 0.0, 0.0);
        let mut moved = Vec::new();
        loop {
            let extent = standing(anywhere, acid, &[]).available().min(1.0);
            if extent <= 0.0 {
                break;
            }
            let room = standing(water, dissolved, &[]).room();
            let into_water = (extent * room / 2.0).min(room);
            let into_air = extent - into_water;
            moved.push((into_water, into_air));
            acid = anywhere.landed(acid, &take(extent), None);
            dissolved = water.landed(dissolved, &put(into_water), Some(into_water));
            escaped = anywhere.landed(escaped, &put(into_air), Some(into_air));
        }
        assert_eq!(moved, [(1.0, 0.0), (0.5, 0.5), (0.25, 0.75)]);
        assert_eq!((acid, dissolved, escaped), (0.0, 1.75, 1.25));
    }
}

/// Replays `tests/quantity_vectors.json`, the questions the Python library
/// wrote with its answers; the docstring of its
/// `tests/write_quantity_vectors.py` is the format. The answer here is
/// written in the file's own form and compared whole, a real by its 64 bits
/// and its text. What a case holds and this reader does not expect fails, a
/// question it does not know among them.
#[cfg(all(test, feature = "serde"))]
mod vectors {
    use std::collections::BTreeMap;

    use serde_json::{Map, Value, json};

    use super::*;
    use crate::binding_function::LevelBuilder;

    /// A number as the file writes it.
    trait Written: Quantity {
        const WORD: &'static str;

        fn read(value: Value) -> Self;
        fn written(self) -> Value;
        fn total_written(total: Self::Reckoned) -> Value;
        /// What a program could give for a number of this kind, `None` where
        /// the type admits no such value.
        fn offered(form: &str, value: Value) -> Option<Self>;
        /// `limits` with the tolerance `value` declared, `None` where the
        /// type admits none.
        fn tolerant(limits: QuantityLimits<Self>, value: Value) -> Option<QuantityLimits<Self>>;
        /// `made` with the tolerance `value` stated, for which only a level
        /// in reals has a step.
        fn stating_tolerance(made: LevelBuilder<Self>, value: Value) -> LevelBuilder<Self>;
    }

    impl Written for i64 {
        const WORD: &'static str = "whole";

        fn read(value: Value) -> Self {
            value.as_i64().expect("a whole number")
        }

        fn written(self) -> Value {
            json!(self)
        }

        fn total_written(total: i128) -> Value {
            json!(i64::try_from(total).expect("a total the file can write"))
        }

        fn offered(form: &str, value: Value) -> Option<Self> {
            match form {
                "int" => value.as_str().expect("digits").parse().ok(),
                "float" => {
                    f64::read(value);
                    None
                }
                "bool" => None,
                _ => panic!("offered as {form}"),
            }
        }

        /// It does not compile
        /// (`tests/ui/fail_tolerance_on_a_place_that_is_not_real.rs`).
        fn tolerant(_: QuantityLimits<Self>, value: Value) -> Option<QuantityLimits<Self>> {
            assert!(value.is_i64() || f64::read(value).is_finite());
            None
        }

        fn stating_tolerance(_: LevelBuilder<Self>, value: Value) -> LevelBuilder<Self> {
            panic!("a tolerance of {value} in whole numbers, which does not compile")
        }
    }

    impl Written for f64 {
        const WORD: &'static str = "real";

        /// By its bits, held to its text.
        fn read(value: Value) -> Self {
            let mut fields = Fields::of(value);
            let bits = fields.take("bits");
            let bits = bits.as_str().filter(|bits| bits.len() == 16);
            let real = f64::from_bits(
                u64::from_str_radix(bits.expect("16 digits"), 16).expect("hexadecimal digits"),
            );
            // Only the text of minus zero, which no place keeps, is not ours.
            let text = if real.to_bits() == (-0.0_f64).to_bits() {
                "-0.0".to_owned()
            } else {
                real.text()
            };
            assert_eq!(fields.take("repr"), json!(text));
            fields.end();
            real
        }

        fn written(self) -> Value {
            json!({"bits": format!("{:016x}", self.to_bits()), "repr": self.text()})
        }

        fn total_written(total: f64) -> Value {
            total.written()
        }

        fn offered(form: &str, value: Value) -> Option<Self> {
            match form {
                "int" => real_from_whole(value.as_str().expect("digits").parse().ok()?),
                "float" => Some(f64::read(value)),
                "bool" => None,
                _ => panic!("offered as {form}"),
            }
        }

        fn tolerant(
            mut limits: QuantityLimits<Self>,
            value: Value,
        ) -> Option<QuantityLimits<Self>> {
            limits.declare_tolerance(f64::read(value));
            Some(limits)
        }

        fn stating_tolerance(made: LevelBuilder<Self>, value: Value) -> LevelBuilder<Self> {
            made.tolerance(f64::read(value))
        }
    }

    /// An object of the file, each field of which is to be taken.
    struct Fields(Map<String, Value>);

    impl Fields {
        fn of(value: Value) -> Self {
            match value {
                Value::Object(fields) => Self(fields),
                other => panic!("{other} is no object"),
            }
        }

        fn take(&mut self, name: &str) -> Value {
            self.0
                .remove(name)
                .unwrap_or_else(|| panic!("no {name} in {:?}", self.0))
        }

        fn end(self) {
            assert!(self.0.is_empty(), "not understood: {:?}", self.0);
        }

        fn flag(&mut self, name: &str) -> bool {
            self.take(name).as_bool().expect("true or false")
        }

        fn number<Q: Written>(&mut self, name: &str) -> Q {
            Q::read(self.take(name))
        }

        fn some<Q: Written>(&mut self, name: &str) -> Option<Q> {
            match self.take(name) {
                Value::Null => None,
                value => Some(Q::read(value)),
            }
        }

        fn list<T>(&mut self, name: &str, read: impl Fn(Value) -> T) -> Vec<T> {
            match self.take(name) {
                Value::Array(items) => items.into_iter().map(read).collect(),
                other => panic!("{other} is no list"),
            }
        }

        /// A place's limits as it declares them, `None` where its type admits
        /// no such declaration. A tolerance is written only where one is
        /// declared.
        fn declared<Q: Written>(&mut self) -> Option<QuantityLimits<Q>> {
            let limits = QuantityLimits::declared(self.number("minimum"), self.some("capacity"));
            match self.0.remove("tolerance") {
                Some(tolerance) => Q::tolerant(limits, tolerance),
                None => Some(limits),
            }
        }

        fn limits<Q: Written>(&mut self) -> QuantityLimits<Q> {
            let declared = self.declared::<Q>().expect("limits of its type");
            declared.settled().expect("limits a place may have")
        }

        /// The limits of a place known by its `tolerance` alone, `null` for
        /// none.
        fn of_tolerance<Q: Written>(&mut self) -> QuantityLimits<Q> {
            let limits = QuantityLimits::declared(Q::ZERO, None);
            let limits = match self.take("tolerance") {
                Value::Null => limits,
                tolerance => Q::tolerant(limits, tolerance).expect("one of its type"),
            };
            limits.settled().expect("a tolerance a place may have")
        }

        fn place<Q: Written>(&mut self) -> Place<Q> {
            let mut place = Fields::of(self.take("place"));
            let read = Place {
                limits: place.limits(),
                number: place.number("number"),
                holds: place.list("holds", hold),
            };
            place.end();
            read
        }
    }

    struct Place<Q> {
        limits: QuantityLimits<Q>,
        number: Q,
        holds: Vec<QuantityHold<Q>>,
    }

    impl<Q: Written> Place<Q> {
        fn standing(&self) -> QuantityStanding<Q> {
            QuantityStanding::new(self.limits, self.number, &self.holds)
        }
    }

    fn hold<Q: Written>(value: Value) -> QuantityHold<Q> {
        let mut fields = Fields::of(value);
        let hold = QuantityHold {
            take: fields.number("take"),
            coming: fields.number("coming"),
            read: fields.some("read"),
            before_set: fields.flag("before_set"),
        };
        fields.end();
        hold
    }

    fn some_written<Q: Written>(number: Option<Q>) -> Value {
        number.map_or(Value::Null, Q::written)
    }

    /// A reason as the file writes it, whether only rounding is in the way
    /// where the case is one that `tells` so.
    fn reason<Q: Written>(
        (name, code): (&str, &str),
        (asked, had, rounding): (Q, Q, bool),
        tells: bool,
    ) -> Value {
        let mut told = json!({"asked": asked.written(), "had": had.written()});
        told[name] = json!(code);
        if tells {
            told["rounding"] = json!(rounding);
        }
        told
    }

    fn held_back<Q: Written>(
        reasons: impl IntoIterator<Item = QuantityHeldBack<Q>>,
        tells: bool,
    ) -> Value {
        let told = reasons.into_iter().map(|held| {
            let QuantityHeldBack {
                by,
                asked,
                had,
                rounding,
            } = held;
            let by = match by {
                QuantityBound::Minimum => "minimum",
                QuantityBound::OwnRead => "own_read",
                QuantityBound::Read => "read",
                QuantityBound::Room => "room",
                QuantityBound::Present => "present",
                QuantityBound::AtLeast => "at_least",
                QuantityBound::Inhibitor => "inhibitor",
            };
            reason(("by", by), (asked, had, rounding), tells)
        });
        told.collect()
    }

    fn write<Q: Written>(outcome: Result<Q, Vec<QuantityRefusal<Q>>>, tells: bool) -> Value {
        let (number, refused) = match outcome {
            Ok(number) => (Some(number), Vec::new()),
            Err(refused) => (None, refused),
        };
        let told = refused.into_iter().map(|refusal| {
            let QuantityRefusal {
                reason: code,
                asked,
                had,
                rounding,
            } = refusal;
            let code = match code {
                QuantityRefusalReason::WithinTolerance => "within_tolerance",
                QuantityRefusalReason::PlaceFull => "place_full",
                QuantityRefusalReason::BelowMinimum => "below_minimum",
                QuantityRefusalReason::AmountBeingRead => "amount_being_read",
            };
            reason(("reason", code), (asked, had, rounding), tells)
        });
        json!({"number": some_written(number), "refused": told.collect::<Value>()})
    }

    fn level<Q: Written>(level: Level<Q>) -> Value {
        let mut told = json!({
            "amount": level.amount.written(),
            "out": level.out.written(),
            "coming": level.coming.written(),
            "minimum": level.minimum.written(),
            "capacity": some_written(level.capacity),
            "available": level.available.written(),
            "room": some_written(level.room),
            "reading": some_written(level.reading),
        });
        if let Some(tolerance) = level.tolerance {
            told["tolerance"] = tolerance.written();
        }
        told
    }

    /// A level made by hand of the `figures` stated and no others: the level,
    /// or every reason it is refused for, in words.
    fn by_hand<Q: Written>(figures: Value) -> Value {
        let mut figures = Fields::of(figures);
        let mut made = Level::of(figures.number::<Q>("amount"));
        for (figure, value) in std::mem::take(&mut figures.0) {
            made = match figure.as_str() {
                "out" => made.out(Q::read(value)),
                "coming" => made.coming(Q::read(value)),
                "minimum" => made.minimum(Q::read(value)),
                "capacity" => made.capacity(Q::read(value)),
                "available" => made.available(Q::read(value)),
                "room" => made.room(Q::read(value)),
                "reading" => made.reading(Q::read(value)),
                "tolerance" => Q::stating_tolerance(made, value),
                _ => panic!("no figure of a level: {figure}"),
            };
        }
        match made.build() {
            Ok(made) => {
                let mut told = level(made);
                told["tolerance"] = some_written(made.tolerance);
                json!({"level": told, "refused": []})
            }
            Err(refused) => {
                let words = refused.reasons.iter().map(ToString::to_string);
                json!({"level": null, "refused": words.collect::<Vec<_>>()})
            }
        }
    }

    /// An amount a firing moves, of a place of either kind.
    fn moved(value: Value) -> AmountMoved {
        let mut fields = Fields::of(value);
        let kind = fields.take("kind");
        let read = match kind.as_str().expect("a kind") {
            i64::WORD => AmountMoved::Whole(fields.of_tolerance(), fields.number("amount")),
            f64::WORD => AmountMoved::Real(fields.of_tolerance(), fields.number("amount")),
            other => panic!("no kind of number: {other}"),
        };
        fields.end();
        read
    }

    /// The answer to `question`, whose inputs are taken from `case`, one
    /// whose reasons `tell` whether only rounding is in the way or leave that
    /// out.
    fn answer<Q: Written>(question: &str, case: &mut Fields, tells: bool) -> Value {
        let held_back = |reasons: Vec<QuantityHeldBack<Q>>| held_back(reasons, tells);
        let one = |reason: Option<QuantityHeldBack<Q>>| held_back(reason.into_iter().collect());
        match question {
            "number" => {
                let mut offered = Fields::of(case.take("offered")).0.into_iter();
                let (form, value) = offered.next().expect("something offered");
                assert!(offered.next().is_none(), "more than one offered");
                some_written(Q::offered(&form, value).and_then(Q::settled))
            }
            "declaration" => {
                let amount = case.number("amount");
                let limits = case.declared::<Q>();
                json!(limits.is_some_and(|limits| limits.contradictions(amount).is_empty()))
            }
            "text" => json!(case.number::<Q>("number").text()),
            "total" => Q::total_written(total(case.list("amounts", Q::read))),
            "hold" => {
                let held = QuantityHold::<Q>::of_firing(
                    case.some("take"),
                    case.some("put"),
                    case.some("read"),
                );
                json!({
                    "take": held.take.written(),
                    "coming": held.coming.written(),
                    "read": some_written(held.read),
                    "before_set": held.before_set,
                })
            }
            "level" => {
                let standing = case.place::<Q>().standing();
                let mut own = Fields::of(case.take("own"));
                let left =
                    standing.as_own_arcs_leave(own.some("take"), own.some("put"), own.some("read"));
                own.end();
                level(left.level())
            }
            "level_by_hand" => by_hand::<Q>(case.take("figures")),
            "take" => {
                let standing = case.place::<Q>().standing();
                held_back(standing.judge_take(case.number("asked"), case.some("own_read")))
            }
            "put" => {
                let standing = case.place::<Q>().standing();
                let left = standing.as_own_arcs_leave(case.some("own_take"), None, None);
                one(left.judge_put(case.number("asked"), case.some("named_take")))
            }
            "read" => {
                let standing = case.place::<Q>().standing();
                one(standing.judge_read(case.number("asked")))
            }
            "survey" => {
                let standing = case.place::<Q>().standing();
                let (take, read) = (case.some("take"), case.some("read"));
                json!({
                    "hands": standing.surveyed(take, read).written(),
                    "held_back": one(standing.judge_survey(case.some("at_least"), take, read)),
                })
            }
            "inhibitor" => {
                let standing = case.place::<Q>().standing();
                one(standing.judge_inhibitor(case.number("asked")))
            }
            "as_much_as_fits" => {
                let places = case.list("places", |place| {
                    let mut at = Fields::of(place);
                    let read = NamedAmountAt::<Q> {
                        standing: at.place().standing(),
                        takes: at.flag("takes"),
                        puts: at.flag("puts"),
                    };
                    at.end();
                    read
                });
                let fits = as_much_as_fits(&places, case.number("least"), case.some("most"));
                some_written(fits.expect("no contradiction"))
            }
            "land" => {
                let limits = case.limits::<Q>();
                let hold = hold(case.take("hold"));
                limits
                    .landed(case.number("number"), &hold, case.some("put"))
                    .written()
            }
            "fail" => {
                let limits = case.limits::<Q>();
                let hold = hold(case.take("hold"));
                limits.failed(case.number("number"), &hold).written()
            }
            "save" => {
                let place = case.place::<Q>();
                place.limits.saved(place.number, &place.holds).written()
            }
            "add" | "remove" | "set" => {
                let place = case.place::<Q>();
                let Place {
                    limits,
                    number,
                    holds,
                } = &place;
                let asked = case.number("asked");
                let outcome = match question {
                    "add" => limits.added(*number, holds, asked),
                    "remove" => limits.removed(*number, holds, asked),
                    _ => limits.set_to(*number, holds, asked),
                };
                write(outcome, tells)
            }
            "compare" => {
                let limits = case.of_tolerance::<Q>();
                let [first, second] = ["first", "second"].map(|name| case.number::<Q>(name));
                let (first, second) = (first.reckoned(), second.reckoned());
                json!({
                    "no_more": limits.no_more(first, second),
                    "less": limits.less(first, second),
                    "same": limits.same(first, second),
                })
            }
            "fails_by_rounding" => {
                let limits = case.of_tolerance::<Q>();
                let [asked, had] = ["asked", "had"].map(|name| case.number::<Q>(name));
                json!(limits.fails_by_rounding(asked.reckoned(), had.reckoned()))
            }
            "times" => {
                let places = case.list("places", |place| {
                    let mut at = Fields::of(place);
                    let read = Q::batch(BatchAmountsAt {
                        standing: at.place().standing(),
                        take: at.some("take"),
                        put: at.some("put"),
                        read: at.some("read"),
                        at_least: at.some("at_least"),
                    });
                    at.end();
                    read
                });
                let limit = case.take("limit").as_u64().expect("a number of times");
                json!(most_times(&places, limit, 1))
            }
            "fixed_amount" => {
                let limits = case.of_tolerance::<Q>();
                let refused = fixed_amount_contradiction("Syrup", &limits, case.number("asked"));
                json!(refused.is_none())
            }
            "moves_nothing" => json!(moves_nothing(case.list("amounts", moved))),
            _ => panic!("no question of the arithmetic: {question}"),
        }
    }

    #[test]
    fn every_case_of_the_python_library_is_answered_alike_to_the_bit() {
        let file: Value =
            serde_json::from_str(include_str!("../tests/quantity_vectors.json")).unwrap();
        let mut file = Fields::of(file);
        assert!(file.take("seed").is_u64());
        let mut replayed = BTreeMap::<(String, String), usize>::new();
        let mut unlike = Vec::new();
        // From this case on every reason tells whether only rounding is in
        // the way; those before leave it out.
        const TELLS_ROUNDING: &str = "a tolerance: two numbers";
        let mut tells = false;
        for (at, case) in file.list("cases", |case| case).into_iter().enumerate() {
            let as_written = case.to_string();
            let mut case = Fields::of(case);
            // Only the cases worked by hand have a name.
            let name = case.0.remove("name");
            tells |= name.is_some_and(|name| name == TELLS_ROUNDING);
            let expected = case.take("answer");
            let question = case.take("question");
            let question = question.as_str().expect("a question");
            let kind = case.take("kind");
            let answered = match kind.as_str().expect("a kind") {
                i64::WORD => answer::<i64>(question, &mut case, tells),
                f64::WORD => answer::<f64>(question, &mut case, tells),
                other => panic!("no kind of number: {other}"),
            };
            case.end();
            if answered != expected {
                unlike.push(format!("case {at}: {as_written}\n  answered {answered}"));
            }
            let kind = kind.as_str().unwrap_or_default().to_owned();
            *replayed.entry((question.to_owned(), kind)).or_default() += 1;
        }
        file.end();
        assert!(unlike.is_empty(), "{}", unlike.join("\n"));

        // How many of each question, whole and real, the file is known to hold.
        let expected = [
            ("add", 7, 61),
            ("as_much_as_fits", 7, 16),
            ("compare", 3, 25),
            ("declaration", 7, 36),
            ("fail", 7, 18),
            ("fails_by_rounding", 1, 9),
            ("fixed_amount", 1, 15),
            ("hold", 7, 14),
            ("inhibitor", 9, 31),
            ("land", 7, 84),
            ("level", 18, 41),
            ("level_by_hand", 55, 50),
            ("moves_nothing", 3, 18),
            ("number", 7, 11),
            ("put", 8, 37),
            ("read", 7, 30),
            ("remove", 10, 61),
            ("save", 7, 19),
            ("set", 9, 52),
            ("survey", 10, 30),
            ("take", 12, 37),
            ("text", 1, 18),
            ("times", 11, 25),
            ("total", 7, 14),
        ];
        let expected = expected.into_iter().flat_map(|(question, whole, real)| {
            [(i64::WORD, whole), (f64::WORD, real)]
                .map(|(kind, count)| ((question.to_owned(), kind.to_owned()), count))
        });
        assert_eq!(replayed, expected.collect());
        assert_eq!(replayed.values().sum::<usize>(), 973);
    }
}

/// Properties over numbers drawn at random from a fixed seed, so every run
/// draws the same. `PROPTEST_CASES` sets how many.
#[cfg(test)]
mod properties {
    use proptest::prelude::*;
    use proptest::test_runner::{Config, FileFailurePersistence, RngSeed, TestRunner};

    use super::*;

    /// A number the properties draw and step through.
    trait Drawn: Quantity + 'static {
        const LOWEST: Self;

        /// Numbers to a million either way: small ones, and for a real tenths,
        /// where rounding shows most, beside any.
        fn near() -> BoxedStrategy<Self>;
        /// Numbers over the whole range, its ends among them.
        fn wide() -> BoxedStrategy<Self>;
        /// Its size, the end of the range where that would pass it.
        fn size(self) -> Self;
        /// The next number up.
        fn next(self) -> Self;
        /// `quarters` quarters of it.
        fn part(self, quarters: u8) -> Self;
        /// Whether `landed` is `limit`, or for a real no more than one
        /// rounding step at the largest of `figures` away.
        fn is_at(landed: Self, limit: Self, figures: [Self; 3]) -> bool;

        /// Amounts, 0 or more, to a million.
        fn amount() -> BoxedStrategy<Self> {
            Self::near().prop_map(Self::size).boxed()
        }
    }

    impl Drawn for i64 {
        const LOWEST: Self = i64::MIN;

        fn near() -> BoxedStrategy<Self> {
            prop_oneof![-30_i64..=30, -1_000_000_i64..=1_000_000].boxed()
        }

        fn wide() -> BoxedStrategy<Self> {
            prop_oneof![any::<i64>(), Just(i64::MIN), Just(i64::MAX), Self::near()].boxed()
        }

        fn size(self) -> Self {
            self.saturating_abs()
        }

        fn next(self) -> Self {
            self + 1
        }

        fn part(self, quarters: u8) -> Self {
            Self::within(i128::from(self) * i128::from(quarters) / 4)
        }

        fn is_at(landed: Self, limit: Self, _: [Self; 3]) -> bool {
            landed == limit
        }
    }

    impl Drawn for f64 {
        const LOWEST: Self = f64::MIN;

        fn near() -> BoxedStrategy<Self> {
            prop_oneof![
                2 => (-30_i32..=30).prop_map(|tenths| f64::from(tenths) / 10.0),
                1 => (-1_000_000_i32..=1_000_000).prop_map(|tenths| f64::from(tenths) / 10.0),
                1 => -1e6..=1e6,
            ]
            .prop_map(|real| real + 0.0)
            .boxed()
        }

        fn wide() -> BoxedStrategy<Self> {
            prop_oneof![
                proptest::num::f64::NORMAL,
                Just(f64::MIN),
                Just(f64::MAX),
                Self::near()
            ]
            .boxed()
        }

        fn size(self) -> Self {
            self.abs()
        }

        fn next(self) -> Self {
            self.next_up()
        }

        fn part(self, quarters: u8) -> Self {
            Self::within(self * (f64::from(quarters) / 4.0))
        }

        fn is_at(landed: Self, limit: Self, figures: [Self; 3]) -> bool {
            let largest = figures.into_iter().map(f64::abs).fold(0.0, f64::max);
            (landed - limit).abs() <= largest.next_up() - largest
        }
    }

    /// Holds `check` to every case `drawn` gives.
    fn hold<S: Strategy>(drawn: S, check: impl Fn(S::Value) -> Result<(), TestCaseError>) {
        let config = Config {
            failure_persistence: Some(Box::new(FileFailurePersistence::Off)),
            rng_seed: RngSeed::Fixed(20_261_224),
            ..Config::default()
        };
        if let Err(failed) = TestRunner::new(config).run(&drawn, check) {
            panic!("{failed}");
        }
    }

    fn some<Q: Drawn>(amount: BoxedStrategy<Q>) -> impl Strategy<Value = Option<Q>> {
        proptest::option::of(amount)
    }

    /// A place's limits, and a number it may keep, at or above its minimum.
    fn place<Q: Drawn>(number: BoxedStrategy<Q>) -> impl Strategy<Value = (QuantityLimits<Q>, Q)> {
        ([number.clone(), number.clone(), number], any::<bool>()).prop_map(
            |(mut numbers, bounded)| {
                numbers.sort_by(|first, second| first.partial_cmp(second).unwrap());
                let [minimum, number, capacity] = numbers;
                let limits = QuantityLimits::declared(minimum, bounded.then_some(capacity));
                let limits = limits.settled().unwrap();
                (limits, number)
            },
        )
    }

    /// Any holds, whether or not they would have fitted.
    fn holds<Q: Drawn>(amount: BoxedStrategy<Q>) -> impl Strategy<Value = Vec<QuantityHold<Q>>> {
        let each = (
            some(amount.clone()),
            some(amount.clone()),
            some(amount),
            any::<bool>(),
        );
        let each = each.prop_map(|(take, put, read, before_set)| QuantityHold {
            before_set,
            ..QuantityHold::of_firing(take, put, read)
        });
        proptest::collection::vec(each, 0..5)
    }

    #[test]
    fn no_figure_but_what_is_present_and_the_limits_is_below_0_and_none_passes_the_range() {
        fn of_kind<Q: Drawn>() {
            let amounts = Q::wide().prop_map(Q::size).boxed();
            let own = (
                some(amounts.clone()),
                some(amounts.clone()),
                some(amounts.clone()),
            );
            hold(
                (place(Q::wide()), holds(amounts), own),
                |((limits, number), holds, (take, put, read))| {
                    let standing = QuantityStanding::new(limits, number, &holds);
                    for standing in [standing, standing.as_own_arcs_leave(take, put, read)] {
                        let level = standing.level();
                        let never_below_0 =
                            [level.out, level.coming, level.available, standing.room()];
                        for figure in never_below_0
                            .into_iter()
                            .chain(level.room)
                            .chain(level.reading)
                        {
                            prop_assert!(figure >= Q::ZERO && figure <= Q::HIGHEST, "{level:?}");
                        }
                        prop_assert!(level.amount >= Q::LOWEST && level.amount <= Q::HIGHEST);
                    }
                    Ok(())
                },
            );
        }
        of_kind::<i64>();
        of_kind::<f64>();
    }

    /// Each figure in one expression of `i128`, over the whole range.
    #[test]
    fn whole_figures_agree_with_exact_arithmetic() {
        let amounts = i64::wide().prop_map(i64::size).boxed();
        hold(
            (place(i64::wide()), holds(amounts)),
            |((limits, number), holds)| {
                let level = QuantityStanding::new(limits, number, &holds).level();
                let sum = |of: fn(&QuantityHold<i64>) -> i64| {
                    holds.iter().map(|hold| i128::from(of(hold))).sum::<i128>()
                };
                let ended = |figure: i128| {
                    i64::try_from(figure).unwrap_or(if figure < 0 { i64::MIN } else { i64::MAX })
                };
                let out = sum(|hold| hold.take);
                let set_apart = sum(|hold| if hold.before_set { hold.take } else { 0 });
                let coming = sum(|hold| hold.coming);
                let number = i128::from(number);
                let present = number + set_apart - out;
                let floor = holds
                    .iter()
                    .filter_map(|hold| hold.read)
                    .fold(limits.minimum, i64::max);
                prop_assert_eq!(level.amount, ended(present));
                prop_assert_eq!(level.out, ended(out));
                prop_assert_eq!(level.available, ended((present - i128::from(floor)).max(0)));
                let room = |capacity: i64| {
                    ended((i128::from(capacity) - number - set_apart - coming).max(0))
                };
                prop_assert_eq!(level.room, limits.capacity.map(room));
                let declared = if limits.capacity.is_some() { coming } else { 0 };
                prop_assert_eq!(level.coming, ended(declared));
                Ok(())
            },
        );
    }

    #[test]
    fn a_take_of_exactly_what_is_available_fits_and_lands_at_the_minimum() {
        fn of_kind<Q: Drawn>() {
            hold(place(Q::near()), |(limits, number)| {
                let standing = QuantityStanding::new(limits, number, &[]);
                let available = standing.available();
                prop_assert_eq!(standing.judge_take(available, None), vec![]);
                prop_assert_eq!(standing.judge_take(available.next(), None).len(), 1);
                let out = QuantityHold::of_firing(Some(available), None, None);
                let landed = limits.landed(number, &out, None);
                prop_assert_eq!(limits.removed(number, &[], available), Ok(landed));
                prop_assert!(landed >= limits.minimum);
                let figures = [number, limits.minimum, available];
                prop_assert!(Q::is_at(landed, limits.minimum, figures), "{landed:?}");
                Ok(())
            });
        }
        of_kind::<i64>();
        of_kind::<f64>();
    }

    #[test]
    fn a_put_of_exactly_the_room_fits_and_lands_at_the_capacity() {
        fn of_kind<Q: Drawn>() {
            hold(place(Q::near()), |(limits, number)| {
                let Some(capacity) = limits.capacity else {
                    return Ok(());
                };
                let standing = QuantityStanding::new(limits, number, &[]);
                let room = standing.room();
                prop_assert_eq!(standing.judge_put(room, None), None);
                prop_assert!(standing.judge_put(room.next(), None).is_some());
                let coming = QuantityHold::of_firing(None, Some(room), None);
                let landed = limits.landed(number, &coming, Some(room));
                prop_assert_eq!(limits.added(number, &[], room), Ok(landed));
                prop_assert!(landed <= capacity);
                let figures = [number, capacity, room];
                prop_assert!(Q::is_at(landed, capacity, figures), "{landed:?}");
                Ok(())
            });
        }
        of_kind::<i64>();
        of_kind::<f64>();
    }

    #[test]
    fn as_much_as_fits_is_the_largest_amount_that_fits_at_every_arc() {
        fn of_kind<Q: Drawn>() {
            let held = || (place(Q::near()), holds(Q::amount()));
            let most = some(Q::amount()).prop_map(|most| most.filter(|&most| most > Q::ZERO));
            hold((held(), held(), most), |(source, target, most)| {
                let [source, target] = [source, target]
                    .map(|((limits, number), holds)| QuantityStanding::new(limits, number, &holds));
                let places =
                    [(source, true), (target, false)].map(|(standing, takes)| NamedAmountAt {
                        standing,
                        takes,
                        puts: !takes,
                    });
                let fits = as_much_as_fits(&places, Q::ZERO, most).unwrap().unwrap();
                let judged = |amount| {
                    source.judge_take(amount, None).is_empty()
                        && target.judge_put(amount, None).is_none()
                };
                prop_assert!(judged(fits));
                prop_assert!(most == Some(fits) || !judged(fits.next()));
                prop_assert!(most.is_none_or(|most| fits <= most));
                prop_assert_eq!(
                    as_much_as_fits(&places, fits.next(), None)
                        .unwrap()
                        .is_some(),
                    { judged(fits.next()) }
                );
                Ok(())
            });
        }
        of_kind::<i64>();
        of_kind::<f64>();
    }

    /// An act of the story below, each amount a number of quarters of what
    /// fits, so that five is one that does not.
    #[derive(Debug, Clone)]
    enum Act {
        Launch { take: u8, put: u8, read: u8 },
        Land(prop::sample::Index),
        Fail(prop::sample::Index),
        Add(u8),
        Remove(u8),
        Set { above: Option<u8> },
    }

    fn act() -> impl Strategy<Value = Act> {
        let quarters = || 0_u8..=5;
        prop_oneof![
            3 => (quarters(), quarters(), prop_oneof![3 => Just(0_u8), 1 => quarters()])
                .prop_map(|(take, put, read)| Act::Launch { take, put, read }),
            2 => any::<prop::sample::Index>().prop_map(Act::Land),
            1 => any::<prop::sample::Index>().prop_map(Act::Fail),
            1 => quarters().prop_map(Act::Add),
            1 => quarters().prop_map(Act::Remove),
            1 => proptest::option::of(quarters()).prop_map(|above| Act::Set { above }),
        ]
    }

    /// A story of acts at one place. The number kept is within the limits
    /// after each, but where a set to what was present put it a step below
    /// the minimum; a whole one is what exact arithmetic gives. The level is
    /// not checked as it is handed, so each is held here to the check a
    /// hand-made one meets.
    #[test]
    fn whatever_is_judged_to_fit_ends_within_the_limits_and_its_level_agrees_with_itself() {
        fn of_kind<Q: Drawn>(exact: impl Fn(Q) -> i128) {
            let places = prop_oneof![place(Q::near()), place(Q::wide())];
            let acts = proptest::collection::vec(act(), 1..18);
            hold((places, acts), |((limits, first), acts)| {
                let mut number = first;
                let mut kept = exact(first);
                let mut lowest = limits.minimum;
                let mut firings: Vec<(QuantityHold<Q>, Option<Q>)> = Vec::new();
                for act in acts {
                    let held: Vec<_> = firings.iter().map(|&(hold, _)| hold).collect();
                    let standing = QuantityStanding::new(limits, number, &held);
                    let part = |figure: Q, quarters| {
                        Some(figure.part(quarters)).filter(|&part| part > Q::ZERO)
                    };
                    match act {
                        Act::Launch { take, put, read } => {
                            let take = part(standing.available(), take);
                            let left = standing.as_own_arcs_leave(take, None, None);
                            let put = part(left.room(), put);
                            let read = part(left.available(), read);
                            let fits = take
                                .is_none_or(|take| standing.judge_take(take, read).is_empty())
                                && put.is_none_or(|put| left.judge_put(put, None).is_none())
                                && read.is_none_or(|read| standing.judge_read(read).is_none());
                            if fits {
                                let left = standing.as_own_arcs_leave(take, put, read);
                                prop_assert_eq!(left.level().contradictions(), []);
                                firings.push((QuantityHold::of_firing(take, put, read), put));
                            }
                        }
                        Act::Land(which) if !firings.is_empty() => {
                            let (hold, put) = firings.remove(which.index(held.len()));
                            number = limits.landed(number, &hold, put);
                            let take = if hold.before_set { Q::ZERO } else { hold.take };
                            kept += exact(put.unwrap_or(Q::ZERO)) - exact(take);
                        }
                        Act::Fail(which) if !firings.is_empty() => {
                            let (hold, _) = firings.remove(which.index(held.len()));
                            let before = number;
                            number = limits.failed(number, &hold);
                            if hold.before_set {
                                kept += exact(hold.take);
                            } else {
                                prop_assert_eq!(number, before);
                            }
                        }
                        Act::Land(_) | Act::Fail(_) => {}
                        Act::Add(quarters) => {
                            if let Some(amount) = part(standing.room(), quarters)
                                && let Ok(after) = limits.added(number, &held, amount)
                            {
                                number = after;
                                kept += exact(amount);
                            }
                        }
                        Act::Remove(quarters) => {
                            if let Some(amount) = part(standing.available(), quarters)
                                && let Ok(after) = limits.removed(number, &held, amount)
                            {
                                number = after;
                                kept -= exact(amount);
                            }
                        }
                        Act::Set { above } => {
                            let present = standing.level().amount;
                            let value = above.map_or(present, |quarters| {
                                let above = standing.above(limits.minimum).part(quarters);
                                Q::within(limits.minimum.reckoned() + above.reckoned())
                            });
                            if let Ok(after) = limits.set_to(number, &held, value) {
                                prop_assert_eq!(after, value);
                                number = after;
                                kept = exact(value);
                                lowest = smaller(limits.minimum, value);
                                for (hold, _) in &mut firings {
                                    *hold = hold.as_a_set_leaves();
                                }
                            }
                        }
                    }
                    prop_assert!(number >= lowest && number <= limits.top(), "{number:?}");
                    prop_assert_eq!(exact(number), kept);
                    let held: Vec<_> = firings.iter().map(|&(hold, _)| hold).collect();
                    let level = QuantityStanding::new(limits, number, &held).level();
                    prop_assert_eq!(level.contradictions(), []);
                }
                Ok(())
            });
        }
        of_kind::<i64>(i128::from);
        of_kind::<f64>(|_| 0); // a real is held to its limits alone
    }

    #[test]
    fn a_save_of_whole_numbers_writes_what_every_firing_failing_would_leave() {
        hold(
            (place(i64::near()), holds(i64::amount())),
            |((limits, number), holds)| {
                let left = holds
                    .iter()
                    .fold(number, |number, hold| limits.failed(number, hold));
                prop_assert_eq!(limits.saved(number, &holds), left);
                Ok(())
            },
        );
    }

    // ----- a tolerance -----

    /// A tolerance of one of a few sizes.
    fn tolerance() -> impl Strategy<Value = f64> {
        prop::sample::select(vec![1e-9, 1e-6, 0.001, 0.01, 0.25])
    }

    /// `real` moved by `steps` numbers, up or, below 0, down.
    fn stepped(real: f64, steps: i32) -> f64 {
        (0..steps.unsigned_abs()).fold(real, |real, _| {
            if steps > 0 {
                real.next_up()
            } else {
                real.next_down()
            }
        })
    }

    /// `real`, 0 or more, as whole numbers, with nothing rounded: the power
    /// of two and the 64 binary digits, the first of them 1, that make it up.
    /// The larger of two reals has the larger pair, and twice a real has the
    /// next power.
    fn exact(real: f64) -> (i32, u64) {
        assert!(real >= 0.0 && real.is_finite());
        let bits = real.to_bits();
        let (power, digits) = ((bits >> 52) as i32, bits & ((1 << 52) - 1));
        let (power, digits) = match (power, digits) {
            (0, 0) => return (i32::MIN, 0),
            (0, digits) => (1, digits),
            (power, digits) => (power, digits | 1 << 52),
        };
        let before = digits.leading_zeros();
        (power - before as i32, digits << before)
    }

    fn with_tolerance(limits: QuantityLimits<f64>, tolerance: f64) -> QuantityLimits<f64> {
        let mut declared = limits;
        declared.declare_tolerance(tolerance);
        declared.settled().expect("limits a place may have")
    }

    /// A real place with room for its tolerance many times over, and a number
    /// it may keep.
    fn tolerant_place() -> impl Strategy<Value = (QuantityLimits<f64>, f64)> {
        let height = prop_oneof![(20_i32..=300).prop_map(|n| f64::from(n) / 10.0), 2.0..1e6];
        (f64::near(), height, 0.0..=1.0, any::<bool>(), tolerance()).prop_map(
            |(minimum, height, part, bounded, tolerance)| {
                let capacity = minimum + height;
                let number = f64::clamp(minimum + height * part, minimum, capacity);
                let limits = QuantityLimits::declared(minimum, bounded.then_some(capacity));
                (with_tolerance(limits, tolerance), number)
            },
        )
    }

    /// Of the largest tolerances the limits allow and the first they do not,
    /// and the numbers about half way between them.
    #[test]
    fn no_number_is_within_a_tolerance_of_both_limits() {
        let real = || prop_oneof![f64::near(), f64::wide()];
        let height = prop_oneof![f64::near(), f64::wide(), Just(5e-324), Just(1e-323)];
        let drawn = (real(), height.prop_map(f64::abs), -4_i32..=2, -4_i32..=4);
        hold(drawn, |(minimum, height, more, aside)| {
            let capacity = (minimum + height).min(f64::MAX);
            let apart = capacity - minimum;
            let tolerance = stepped((apart / 2.0).min(f64::MAX), more).min(f64::MAX);
            let mut limits = QuantityLimits::declared(minimum, Some(capacity));
            limits.declare_tolerance(tolerance);
            let fits = limits.settled().is_ok();
            if apart.is_finite() && tolerance > 0.0 {
                let (power, digits) = exact(tolerance);
                prop_assert_eq!(fits, (power + 1, digits) < exact(apart));
            }
            if fits {
                let middle = stepped(minimum / 2.0 + capacity / 2.0, aside);
                let near = [minimum, capacity].map(|limit| limits.same(middle, limit));
                prop_assert_ne!(near, [true, true]);
            }
            prop_assert!(!fits || tolerance > 0.0);
            Ok(())
        });
    }

    /// And then for that alone, whatever stands at the place; so is a fixed
    /// amount of an arc, and a firing of such an amount moves nothing.
    #[test]
    fn an_amount_is_refused_as_nothing_up_to_the_tolerance_and_never_above_it() {
        let amount = f64::amount().prop_map(|amount| amount.min(2.0)).boxed();
        let part = prop::sample::select(vec![0.5, 1.0, 1.0, 1.0, 2.0]);
        let drawn = (tolerant_place(), holds(amount), part, -3_i32..=3);
        hold(drawn, |((limits, number), holds, part, steps)| {
            let tolerance = limits.tolerance.expect("one");
            let amount = stepped(part * tolerance, steps);
            let nothing = exact(amount) <= exact(tolerance);
            let plain = QuantityLimits::declared(limits.minimum, limits.capacity);
            let told = |limits: QuantityLimits<f64>| {
                let writes = [
                    limits.added(number, &holds, amount),
                    limits.removed(number, &holds, amount),
                ];
                writes.map(|outcome| -> Vec<_> {
                    let refused = outcome.err().unwrap_or_default();
                    refused.iter().map(|refused| refused.reason).collect()
                })
            };
            for reasons in told(limits) {
                let alone = reasons == [QuantityRefusalReason::WithinTolerance];
                let among = reasons.contains(&QuantityRefusalReason::WithinTolerance);
                prop_assert_eq!((alone, among), (nothing, nothing));
            }
            for reasons in told(plain) {
                prop_assert!(!reasons.contains(&QuantityRefusalReason::WithinTolerance));
            }
            let refused = fixed_amount_contradiction("Syrup", &limits, amount);
            prop_assert_eq!(refused.is_some(), nothing);
            let moved = [amount, 0.0].map(|amount| AmountMoved::Real(limits, amount));
            prop_assert_eq!(moves_nothing(moved), nothing);
            Ok(())
        });
    }

    /// With none every answer is the exact comparison's, and with one only
    /// what is asked within it of a figure is judged otherwise.
    #[test]
    fn an_amount_is_judged_otherwise_only_within_the_tolerance_of_its_figure() {
        let amount = f64::amount().prop_map(|amount| amount.min(2.0)).boxed();
        let near = (
            0_usize..3,
            prop::sample::select(vec![-1.0, 0.0, 1.0]),
            -2_i32..=2,
        );
        let drawn = (tolerant_place(), holds(amount.clone()), near, some(amount));
        hold(
            drawn,
            |((limits, number), holds, (at, sign, steps), read)| {
                let plain = QuantityLimits::declared(limits.minimum, limits.capacity);
                let tolerance = limits.tolerance.expect("one");
                let there = QuantityStanding::new(limits, number, &holds);
                let exactly = QuantityStanding::new(plain, number, &holds);
                let figure = [there.amount, there.available(), there.room()][at];
                let asked = stepped(figure + sign * tolerance, steps).abs().min(1e300);
                let judged = |there: QuantityStanding<f64>| {
                    let mut reasons = there.judge_take(asked, read);
                    reasons.extend(there.judge_put(asked, None));
                    reasons.extend(there.judge_read(asked));
                    reasons.extend(there.judge_survey(Some(asked), None, read));
                    reasons
                };
                let (lenient, exact) = (judged(there), judged(exactly));
                let expected: Vec<_> = exact
                    .iter()
                    .filter(|reason| reason.asked - reason.had > tolerance)
                    .map(|reason| QuantityHeldBack {
                        rounding: false,
                        ..*reason
                    })
                    .collect();
                prop_assert_eq!(lenient, expected);
                prop_assert!(exact.iter().all(|reason| reason.asked > reason.had));
                let inhibits = there.judge_inhibitor(asked).is_some();
                prop_assert_eq!(inhibits, there.judge_read(asked).is_none());
                Ok(())
            },
        );
    }

    /// A story of acts at one place, each amount more than the tolerance and
    /// up to the tolerance more or less than a part of what fits. The number
    /// is within the limits after each, not just short of one where it moved,
    /// and no further from the plain sum than the tolerance for each act and
    /// what rounding explains.
    #[test]
    fn the_number_at_rest_is_never_past_a_limit_nor_just_short_of_one() {
        let part = prop::sample::select(vec![0.25, 0.5, 1.0, 1.0]);
        let more = prop::sample::select(vec![-0.5, 0.0, 0.5, 1.0]);
        let act = (0_u8..7, (part, more), any::<prop::sample::Index>());
        let acts = proptest::collection::vec(act, 1..17);
        hold((tolerant_place(), acts), |((limits, first), acts)| {
            let tolerance = limits.tolerance.expect("one");
            let near = |figure: f64, (part, more)| {
                f64::clamp(figure * part + tolerance * more, 2.0 * tolerance, 1e7)
            };
            let (mut number, mut plain, mut moves) = (first, first, 0.0);
            let ends = [limits.minimum, limits.capacity.unwrap_or(0.0), first];
            let mut largest = ends.map(f64::abs).into_iter().fold(0.0, f64::max);
            let mut firings: Vec<(QuantityHold<f64>, Option<f64>)> = Vec::new();
            for (act, of, which) in acts {
                let held: Vec<_> = firings.iter().map(|&(hold, _)| hold).collect();
                let standing = QuantityStanding::new(limits, number, &held);
                let before = number;
                let mut moved = |after: f64, by: f64, amount: f64| {
                    number = after;
                    plain += by;
                    moves += 1.0;
                    largest = largest.max(amount);
                };
                match act {
                    0..=2 => {
                        let take = (act != 1).then(|| near(standing.available(), of));
                        let left = standing.as_own_arcs_leave(take, None, None);
                        let put = (act != 0).then(|| near(left.room(), of));
                        if take.is_none_or(|take| standing.judge_take(take, None).is_empty())
                            && put.is_none_or(|put| left.judge_put(put, None).is_none())
                        {
                            firings.push((QuantityHold::of_firing(take, put, None), put));
                        }
                    }
                    3 | 4 if !firings.is_empty() => {
                        let (hold, put) = firings.remove(which.index(held.len()));
                        if act == 3 {
                            let gave = put.unwrap_or(0.0);
                            let after = limits.landed(before, &hold, put);
                            moved(after, gave - hold.take, gave.max(hold.take));
                        } else {
                            prop_assert_eq!(limits.failed(before, &hold), before);
                        }
                    }
                    5 => {
                        let amount = near(standing.room(), of);
                        if let Ok(after) = limits.added(before, &held, amount) {
                            moved(after, amount, amount);
                        }
                    }
                    6 => {
                        let amount = near(standing.available(), of);
                        if let Ok(after) = limits.removed(before, &held, amount) {
                            moved(after, -amount, amount);
                        }
                    }
                    _ => {}
                }
                prop_assert!(number >= limits.minimum && number <= limits.top());
                if number != before {
                    for limit in [Some(limits.minimum), limits.capacity]
                        .into_iter()
                        .flatten()
                    {
                        prop_assert!(number == limit || !limits.same(number, limit), "{number}");
                    }
                }
                let step = largest.next_up() - largest;
                let strays = moves * (tolerance + 64.0 * step);
                prop_assert!((number - plain).abs() <= strays, "{number} and {plain}");
            }
            Ok(())
        });
    }

    /// The most times fits and one more does not, and no more are answered
    /// than are asked for.
    #[test]
    fn the_times_of_a_batch_are_the_most_that_fit() {
        let one = prop_oneof![(1_i32..=50).prop_map(|n| f64::from(n) / 10.0), 0.01..100.0];
        let drawn = (tolerant_place(), one, any::<bool>());
        hold(drawn, |((limits, number), one, takes)| {
            if limits.capacity.is_none() && !takes {
                return Ok(());
            }
            let standing = QuantityStanding::new(limits, number, &[]);
            let place = BatchAmountsAt {
                standing,
                take: takes.then_some(one),
                put: (!takes).then_some(one),
                read: None,
                at_least: None,
            };
            let most = |limit| most_times(&[f64::batch(place)], limit, 1);
            let times = most(1_000_000_000_000);
            prop_assert!((times == 0 || place.fits(times)) && !place.fits(times + 1));
            prop_assert_eq!(most(times.min(3)), times.min(3));
            let bound = if takes {
                standing.available()
            } else {
                standing.room()
            };
            let bound = bound + limits.tolerance.expect("one");
            let step = 4.0 * ((bound + one).next_up() - (bound + one));
            prop_assert!(times as f64 * one <= bound + step);
            prop_assert!((times + 1) as f64 * one > bound - step);
            Ok(())
        });
    }
}
