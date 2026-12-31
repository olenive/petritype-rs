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
//!   the function states. Where one passes the range in the reckoning of a
//!   figure of the level, or of a sum of what firings hold, the same
//!   operations are done on halves of the numbers and the outcome doubled, so
//!   that only the figure is cut to the range ([`QuantityHalves`]). In any
//!   other reckoning a difference, or a sum that ends at a place's number,
//!   that passes the range is taken as its end before the next operation. No
//!   multiply and add is fused, and no sum compensates for rounding.
//!
//! Two numbers of a place are compared with its two tolerances in one place
//! ([`QuantityLimits::no_more`]), and only what ends at the place's number is
//! brought to a limit it is the same amount as ([`QuantityLimits::at_rest`]).
//!
//! `tests/quantity_vectors.json`, written by the Python library, holds
//! questions with its answers, and the tests below replay every one.

// What only a save asks for is not called without the `serde` feature.
#![cfg_attr(
    not(test),
    expect(dead_code, reason = "a net is saved with the `serde` feature alone")
)]

use std::fmt;
use std::ops::{Add, Neg, Sub};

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
        + Sub<Output = Self::Reckoned>
        + Neg<Output = Self::Reckoned>;

    /// Which of the two types it is.
    const KIND: QuantityKind;
    /// 0.
    const ZERO: Self;
    /// 1.
    const ONE: Self;
    /// The upper end of the range.
    const HIGHEST: Self;
    /// The lower end of the range.
    const LOWEST: Self;
    /// Whether sums are reckoned exactly: of whole numbers, and not of
    /// reals, which round.
    const ADDS_EXACTLY: bool;
    /// The tolerances of a place that declares neither, the relative one also
    /// the least that one may declare; `None` for whole numbers, which have
    /// none.
    const TOLERANCES: Option<Tolerances<Self>>;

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

    /// Whether `figure`, the outcome of operations on numbers of this type,
    /// has passed the range on the way, and so is an infinity. Never true of
    /// whole numbers, which are exact whatever their size.
    fn passed(figure: Self::Reckoned) -> bool;

    /// Half of a real `figure`. No whole number is halved, since none has
    /// [`passed`](Self::passed) the range.
    fn half(figure: Self::Reckoned) -> Self::Reckoned;

    /// `times` times this amount, one multiplication, so not what as many
    /// additions give in reals. It may pass the range.
    fn multiplied(self, times: u64) -> Self::Reckoned;

    /// [`multiplied`](Self::multiplied) as an amount; `None` where that passes
    /// the range, and so fits at no place.
    fn times(self, times: u64) -> Option<Self>;

    /// How often this amount, above 0, goes into `left`, one division, up to
    /// `limit`; 0 where `left` is below 0.
    fn goes_into(self, left: Self::Reckoned, limit: u64) -> u64;

    /// The absolute tolerance plus the relative one times `largest`, 0 or
    /// more: one multiplication, then one addition. `largest` and the sum are
    /// each the end of the range where they pass it. 0 of whole numbers.
    fn difference(tolerances: Tolerances<Self>, largest: Self::Reckoned) -> Self::Reckoned;

    /// The next number below this one, which is above 0: for a whole number,
    /// which nothing rounds, itself.
    fn a_step_less(self) -> Self;

    /// This number in writing: a whole number's digits, and a real as
    /// Python's `repr` writes it, the fewest digits that read back as the
    /// same `f64`.
    fn text(self) -> String;

    /// This number, its type set aside.
    fn any(self) -> AnyAmount;

    /// What is `given` for `what` as a number of this type, or why it is
    /// none, in words that begin with `what`: a whole number serves for a real
    /// where an `f64` holds it exactly, or, written in JSON, as the nearest,
    /// and a real never for a whole number.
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
    const ONE: Self = 1;
    const HIGHEST: Self = i64::MAX;
    const LOWEST: Self = i64::MIN;
    const ADDS_EXACTLY: bool = true;
    const TOLERANCES: Option<Tolerances<Self>> = None;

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

    fn passed(_: i128) -> bool {
        false
    }

    fn half(figure: i128) -> i128 {
        figure / 2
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

    fn difference(_: Tolerances<Self>, _: i128) -> i128 {
        0
    }

    fn a_step_less(self) -> Self {
        self
    }

    fn text(self) -> String {
        self.to_string()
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
    const ONE: Self = 1.0;
    const HIGHEST: Self = f64::MAX;
    const LOWEST: Self = f64::MIN;
    const ADDS_EXACTLY: bool = false;
    const TOLERANCES: Option<Tolerances<Self>> = Some(Tolerances {
        absolute: 0.0,
        relative: 1e-9,
    });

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

    fn passed(figure: f64) -> bool {
        figure.is_infinite()
    }

    fn half(figure: f64) -> f64 {
        figure / 2.0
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

    fn difference(tolerances: Tolerances<Self>, largest: f64) -> f64 {
        let share = tolerances.relative * largest.min(f64::MAX);
        (tolerances.absolute + share).min(f64::MAX)
    }

    fn a_step_less(self) -> Self {
        self.next_down()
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

/// The two tolerances of a place, by which two amounts there may differ and
/// still be the same amount ([`QuantityLimits::allowed`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tolerances<Q> {
    /// An amount in the place's own unit, 0 or more.
    pub(crate) absolute: Q,
    /// A share of the largest number that a comparison uses.
    pub(crate) relative: Q,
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
/// below 0. Each is a number of the type, and where a step passes the range
/// the steps are made on halves ([`QuantityHalves::room`]).
pub(crate) fn room<Q: Quantity>(
    top: Q,
    amount: Q::Reckoned,
    out: Q::Reckoned,
    coming: Q::Reckoned,
) -> Q {
    let room = top.reckoned() - amount - out - coming;
    if Q::passed(room) {
        return QuantityHalves::<Q>::of(amount, out, coming).room(top);
    }
    larger(Q::within(room), Q::ZERO)
}

/// Half of what is present at a real place, `amount`, of what is `out` and of
/// what is `coming`, where a step of the reckoning of one of them has passed
/// the range. A step on halves reaches twice as far, and gives half of what the
/// step on the numbers would. `amount` is within the range; `out` and `coming`
/// are an infinity where a sum of halves passes the range too.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct QuantityHalves<Q: QuantitySealed> {
    amount: Q::Reckoned,
    out: Q::Reckoned,
    coming: Q::Reckoned,
}

impl<Q: Quantity> QuantityHalves<Q> {
    /// Half of each of these.
    fn of(amount: Q::Reckoned, out: Q::Reckoned, coming: Q::Reckoned) -> Self {
        let [amount, out, coming] = [amount, out, coming].map(Q::half);
        Self {
            amount,
            out,
            coming,
        }
    }

    /// [`room`] at the place of whose figures these are the halves.
    fn room(&self, top: Q) -> Q {
        let room = Q::step(Q::half(top.reckoned()) - self.amount);
        let room = Q::step(room - self.out);
        larger(doubled(room - self.coming), Q::ZERO)
    }
}

/// The figure that `half` is the half of, within the range.
fn doubled<Q: Quantity>(half: Q::Reckoned) -> Q {
    Q::within(half + half)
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
    /// A place's absolute tolerance is below 0.
    AbsoluteToleranceBelowZero { absolute: Q },
    /// A place's relative tolerance is less than the default.
    RelativeToleranceTooSmall { relative: Q, least: Q },
    /// A place's relative tolerance is 1 or more.
    RelativeToleranceNoShare { relative: Q },
    /// What a place's tolerances allow at its two limits is not less than half
    /// of its capacity less its minimum.
    TolerancesTooLarge {
        absolute: Q,
        relative: Q,
        /// The difference allowed at the two limits.
        allowed: Q,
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
            Self::AbsoluteToleranceBelowZero { absolute } => write!(
                f,
                "the absolute tolerance is {}: it is 0 or more",
                absolute.text()
            ),
            Self::RelativeToleranceTooSmall { relative, least } => write!(
                f,
                "the relative tolerance is {}: it is no less than {}",
                relative.text(),
                least.text()
            ),
            Self::RelativeToleranceNoShare { relative } => write!(
                f,
                "the relative tolerance is {}: it is a share, less than 1",
                relative.text()
            ),
            Self::TolerancesTooLarge {
                absolute,
                relative,
                allowed,
                capacity,
                minimum,
            } => write!(
                f,
                "the absolute tolerance {} and the relative tolerance {} allow a difference of {} \
                 at the capacity {} and the minimum {}, which is not less than half of what lies \
                 between them, so that one number could be the same amount as both: count from \
                 another origin",
                absolute.text(),
                relative.text(),
                allowed.text(),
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

/// Why `absolute` is no absolute tolerance that a place may declare, `None`
/// where it is one: a finite number, 0 or more.
pub(crate) fn absolute_contradiction<Q: Quantity>(absolute: Q) -> Option<QuantityContradiction<Q>> {
    let below = || {
        let below = absolute < Q::ZERO;
        below.then_some(QuantityContradiction::AbsoluteToleranceBelowZero { absolute })
    };
    let finite = settled_number(absolute, "the absolute tolerance");
    finite.err().or_else(below)
}

/// Why `relative` is no relative tolerance that a place may declare, `None`
/// where it is one: a share, no less than the default and less than 1.
pub(crate) fn relative_contradiction<Q: Quantity>(relative: Q) -> Option<QuantityContradiction<Q>> {
    let unfit = || {
        let least = Q::TOLERANCES?.relative;
        if relative < least {
            Some(QuantityContradiction::RelativeToleranceTooSmall { relative, least })
        } else {
            let no_share = relative >= Q::ONE;
            no_share.then_some(QuantityContradiction::RelativeToleranceNoShare { relative })
        }
    };
    let finite = settled_number(relative, "the relative tolerance");
    finite.err().or_else(unfit)
}

/// Why a place of these limits, the capacity no less than the minimum, may
/// not have `tolerances`, each one a place may declare; `None` where it may.
/// Where the capacity is above the minimum, what is allowed at those two is
/// less than half of the one less the other, so that no number is the same
/// amount as both: twice the difference allowed, one addition, is compared
/// with theirs, one subtraction, and either may be an infinity.
pub(crate) fn tolerances_contradiction<Q: Quantity>(
    minimum: Q,
    capacity: Q,
    tolerances: Tolerances<Q>,
) -> Option<QuantityContradiction<Q>> {
    if capacity <= minimum {
        return None;
    }
    let (minimum_is, capacity_is) = (minimum.reckoned(), capacity.reckoned());
    let allowed = Q::difference(tolerances, largest([minimum_is, capacity_is]));
    (allowed + allowed >= capacity_is - minimum_is).then_some(
        QuantityContradiction::TolerancesTooLarge {
            absolute: tolerances.absolute,
            relative: tolerances.relative,
            allowed: Q::within(allowed),
            capacity,
            minimum,
        },
    )
}

// ----- comparing ------------------------------------------------------------------

/// The size of `figure`, its sign left out.
fn size<R: Copy + PartialOrd + Neg<Output = R>>(figure: R) -> R {
    larger(figure, -figure)
}

/// The largest of `numbers`, one at least, each without its sign.
fn largest<R: Copy + PartialOrd + Neg<Output = R>, const N: usize>(numbers: [R; N]) -> R {
    let sizes = numbers.into_iter().map(size);
    sizes.reduce(larger).expect("a comparison uses a number")
}

/// The one place where two numbers of a quantitative place are compared:
/// whoever judges an amount there asks these, with the numbers that the
/// comparison uses, which say how far apart two amounts may be and still be the
/// same amount ([`allowed`](Self::allowed)). No number given is a NaN, which is
/// refused wherever one enters.
///
/// How far apart they are is their difference, one subtraction, compared with
/// what is allowed, and neither number is moved by it: where the numbers are
/// huge, moving one may leave it as it was or move it a whole step. A
/// difference past the range is an infinity, more than any that is allowed.
///
/// What is allowed helps only an amount larger than it, the one asked, or one
/// time's of a batch transition: any other is compared exactly, so that no
/// small amount is moved out of a place, or into one, again and again while its
/// number stands still. A number that is set is no amount moved, and has none.
impl<Q: Quantity> QuantityLimits<Q> {
    /// How far apart two amounts there may be and still be the same amount, in
    /// a comparison that uses `numbers`: the absolute tolerance plus the
    /// relative one times the largest of them, each without its sign; 0 at a
    /// place of whole numbers.
    fn allowed<const N: usize>(&self, numbers: [Q::Reckoned; N]) -> Q::Reckoned {
        match self.tolerances {
            None => Q::ZERO.reckoned(),
            Some(tolerances) => Q::difference(tolerances, largest(numbers)),
        }
    }

    /// Whether `first` is no more than `second`, more by no more than
    /// `numbers` allow included, where that helps `amount`, `None` for no
    /// amount moved.
    fn no_more<const N: usize>(
        &self,
        first: Q::Reckoned,
        second: Q::Reckoned,
        numbers: [Q::Reckoned; N],
        amount: Option<Q>,
    ) -> bool {
        first <= second || {
            let allowed = self.allowed(numbers);
            let helps = |amount: Q| amount.reckoned() > allowed;
            first - second <= allowed && amount.is_none_or(helps)
        }
    }

    /// Whether `first` is less than `second`, by more than `numbers` allow
    /// where that helps `amount`, as [`no_more`](Self::no_more) has it.
    fn less<const N: usize>(
        &self,
        first: Q::Reckoned,
        second: Q::Reckoned,
        numbers: [Q::Reckoned; N],
        amount: Option<Q>,
    ) -> bool {
        !self.no_more(second, first, numbers, amount)
    }

    /// Whether `amount`, 0 or more, is nothing there: 0, or no more than the
    /// absolute tolerance, in which the relative one has no part. Such an
    /// amount is not moved alone.
    fn is_nothing(&self, amount: Q) -> bool {
        amount <= self.absolute_tolerance().unwrap_or(Q::ZERO)
    }
}

/// Whether `change`, what is added to the `number` a place keeps, or, below 0,
/// taken from it, would leave that number as it stands, one addition, though
/// it is not 0: it is less than about half a step of a float there. Such an
/// amount does not fit, and is nothing there while that is so. Never true of
/// whole numbers.
pub(crate) fn too_small<Q: Quantity>(number: Q, change: Q::Reckoned) -> bool {
    change != Q::ZERO.reckoned() && number.reckoned() + change == number.reckoned()
}

/// What `put` adds beyond its firing's `own_take` there, one subtraction: below
/// 0 where it puts back less.
pub(crate) fn beyond<Q: Quantity>(put: Q, own_take: Option<Q>) -> Q {
    Q::within(put.reckoned() - or_zero(own_take))
}

/// Why `amount`, called `what`, is refused at the place named `place`, of this
/// absolute `tolerance`, where it is nothing there.
pub(crate) fn nothing_words(
    place: &str,
    amount: AnyAmount,
    tolerance: AnyAmount,
    what: &str,
) -> String {
    format!(
        "{what} {amount} is no more than the absolute tolerance {tolerance} of quantitative place \
         {place:?}, and so is nothing there"
    )
}

/// Why `amount`, in words, does not fit at `place`, in words, which keeps
/// `number`, where it is [`too_small`].
pub(crate) fn too_small_words<Q: Quantity>(amount: &str, number: Q, place: &str) -> String {
    format!(
        "{amount} is too small to change the number {} of {place}, and so is nothing there",
        number.text()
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
    /// Its two tolerances, which a real place always has and one of whole
    /// numbers never.
    tolerances: Option<Tolerances<Q>>,
}

impl QuantityLimits<f64> {
    pub(crate) fn declare_absolute_tolerance(&mut self, absolute: f64) {
        self.tolerances = self.tolerances.map(|it| Tolerances { absolute, ..it });
    }

    pub(crate) fn declare_relative_tolerance(&mut self, relative: f64) {
        self.tolerances = self.tolerances.map(|it| Tolerances { relative, ..it });
    }
}

impl<Q: Quantity> QuantityLimits<Q> {
    /// Limits as they are being declared, a real place's tolerances the
    /// defaults, and not judged yet ([`contradictions`](Self::contradictions)).
    pub(crate) fn declared(minimum: Q, capacity: Option<Q>) -> Self {
        Self {
            minimum,
            capacity,
            tolerances: Q::TOLERANCES,
        }
    }

    pub(crate) fn absolute_tolerance(&self) -> Option<Q> {
        self.tolerances.map(|tolerances| tolerances.absolute)
    }

    pub(crate) fn relative_tolerance(&self) -> Option<Q> {
        self.tolerances.map(|tolerances| tolerances.relative)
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
        match self.of_the_limits().into_iter().next() {
            Some(found) => Err(found),
            None => {
                let kept = |number: Q| number.settled().unwrap_or(number);
                Ok(Self {
                    minimum: kept(self.minimum),
                    capacity: self.capacity.map(kept),
                    tolerances: self.tolerances.map(|tolerances| Tolerances {
                        absolute: kept(tolerances.absolute),
                        relative: kept(tolerances.relative),
                    }),
                })
            }
        }
    }

    /// Every contradiction among the limits and the tolerances, in order: the
    /// minimum and the capacity that are not finite, or else the one above the
    /// other; each tolerance that no place may declare; and, where there is
    /// none of these, two that allow too much between the limits.
    pub(crate) fn of_the_limits(&self) -> Vec<QuantityContradiction<Q>> {
        let (minimum, capacity) = (self.minimum, self.capacity);
        let mut found = Vec::new();
        found.extend(settled_number(minimum, "the minimum").err());
        found.extend(capacity.and_then(|capacity| settled_number(capacity, "the capacity").err()));
        if let Some(capacity) = capacity
            && found.is_empty()
            && minimum > capacity
        {
            found.push(QuantityContradiction::MinimumAboveCapacity { minimum, capacity });
        }
        if let Some(tolerances) = self.tolerances {
            found.extend(absolute_contradiction(tolerances.absolute));
            found.extend(relative_contradiction(tolerances.relative));
            if let Some(capacity) = capacity
                && found.is_empty()
            {
                found.extend(tolerances_contradiction(minimum, capacity, tolerances));
            }
        }
        found
    }

    /// Everything that contradicts itself in what a place declares, none for
    /// one that may be built: its limits and its tolerances
    /// ([`of_the_limits`](Self::of_the_limits)), and then `number`, its initial
    /// number, compared with a capacity that is finite. They are compared
    /// exactly, whatever the tolerances.
    pub(crate) fn contradictions(&self, number: Q) -> Vec<QuantityContradiction<Q>> {
        let finite = self.capacity.and_then(Q::settled);
        let mut found = self.of_the_limits();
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

    /// `number`, a sum of the numbers `summed` that ends at the place's number,
    /// within the place's limits: one that has passed a limit is at the limit.
    /// The first of `summed` is the number the place kept, or the one a set
    /// gives. It is lifted to the minimum only where an amount was `taken_from`
    /// the place, since a place may stand below its minimum.
    ///
    /// At a real place what then ends the same amount as the minimum, or as the
    /// capacity, on either side, is at that limit: what is allowed goes by the
    /// numbers summed and that limit. But it is so only where each of `moves`,
    /// what is added there, below 0 for what is taken, none for a set, moved the
    /// number towards that limit and is more than what is allowed, so that no
    /// amount is lost at a limit again and again; and what is the same amount as
    /// both limits only where it has passed one, and then at that one. What ends
    /// elsewhere is not rounded.
    fn at_rest<const N: usize>(
        &self,
        number: Q::Reckoned,
        summed: [Q::Reckoned; N],
        moves: &[Q::Reckoned],
        taken_from: bool,
    ) -> Q {
        let minimum = self.minimum;
        let capped = smaller(Q::within(number), self.top());
        let kept = if taken_from {
            larger(capped, minimum)
        } else {
            capped
        };
        let at_a_limit = kept == minimum || self.capacity == Some(kept);
        let Some(tolerances) = self.tolerances.filter(|_| !at_a_limit) else {
            return kept;
        };
        let summed_most = largest(summed);
        let allowed_at =
            |limit: Q| Q::difference(tolerances, larger(summed_most, size(limit.reckoned())));
        let near = |limit: &Q| size(kept.reckoned() - limit.reckoned()) <= allowed_at(*limit);
        let near_minimum = Some(minimum).filter(near);
        let near_capacity = self.capacity.filter(near);
        let limit = match (near_minimum, near_capacity) {
            (None, None) => return kept,
            (Some(limit), None) | (None, Some(limit)) => limit,
            // The same amount as both: it has passed neither, or, below the
            // minimum still, that one.
            (Some(_), Some(_)) if kept > minimum => return kept,
            (Some(minimum), Some(_)) => minimum,
        };
        let (allowed, first, at) = (allowed_at(limit), summed[0], limit.reckoned());
        let towards = |&by: &Q::Reckoned| {
            if first < at {
                by > allowed
            } else {
                first > at && -by > allowed
            }
        };
        if moves.iter().all(towards) {
            limit
        } else {
            kept
        }
    }

    /// The number once the firing of `hold` lands and gives `put` there:
    /// less its take and then plus the put. What it took before a set is no
    /// longer in the number, so it only adds its put. One that puts back what
    /// it took, or more by too little to change the number ([`too_small`]), or
    /// that moves nothing, one that only reads there for one, does not touch
    /// it.
    pub(crate) fn landed(&self, number: Q, hold: &QuantityHold<Q>, put: Option<Q>) -> Q {
        let take = if hold.before_set { Q::ZERO } else { hold.take };
        let put = put.unwrap_or(Q::ZERO);
        let more = beyond(put, Some(take));
        if take == put || more > Q::ZERO && too_small(number, more.reckoned()) {
            return number;
        }
        let summed = [number, take, put].map(Q::reckoned);
        let left = Q::step(number.reckoned() - take.reckoned());
        self.at_rest(
            left + put.reckoned(),
            summed,
            &[more.reckoned()],
            take > Q::ZERO,
        )
    }

    /// The number once the firing of `hold` fails: untouched, but for what
    /// it took before a set, which comes back, added.
    pub(crate) fn failed(&self, number: Q, hold: &QuantityHold<Q>) -> Q {
        if !hold.before_set || hold.take == Q::ZERO {
            return number;
        }
        let (number, take) = (number.reckoned(), hold.take.reckoned());
        self.at_rest(number + take, [number, take], &[take], false)
    }

    /// The number a save writes: the number, with the total of what was
    /// taken before a set added, and so the exact number where there was no
    /// set. Each amount it adds is what one firing had taken.
    pub(crate) fn saved<'a>(
        &self,
        number: Q,
        holds: impl IntoIterator<Item = &'a QuantityHold<Q>>,
    ) -> Q
    where
        Q: 'a,
    {
        let before = holds.into_iter().filter(|hold| hold.before_set);
        let before: Vec<_> = before.filter(|hold| hold.take != Q::ZERO).collect();
        if before.is_empty() {
            return number;
        }
        let totals = QuantityTotals::of(before.iter().copied());
        let moves: Vec<_> = before.iter().map(|hold| hold.take.reckoned()).collect();
        let number = number.reckoned();
        let mut whole = number + totals.out;
        if Q::passed(whole) {
            whole = doubled::<Q>(Q::half(number) + totals.halves().out).reckoned();
        }
        self.at_rest(whole, [number, totals.out], &moves, false)
    }

    /// The refusal of an `amount` added or removed, `change` of the `number`
    /// the place keeps, that is nothing there, `None` where it is something: no
    /// more than the absolute tolerance, whatever stands there, with that
    /// tolerance ([`nothing_words`]); or [`too_small`], with that number
    /// ([`too_small_words`]). It has no other reason.
    fn nothing_there(
        &self,
        number: Q,
        amount: Q,
        change: Q::Reckoned,
    ) -> Option<QuantityRefusal<Q>> {
        let covers = |tolerance: &Q| *tolerance > Q::ZERO && self.is_nothing(amount);
        let had = self.absolute_tolerance().filter(covers);
        let had = had.or_else(|| too_small(number, change).then_some(number));
        had.map(|had| QuantityRefusal {
            reason: QuantityRefusalReason::WithinTolerance,
            asked: amount,
            had,
        })
    }

    /// The number after `amount` is added from outside: `WithinTolerance`
    /// where it is [nothing there](Self::nothing_there), and `PlaceFull` where
    /// it is more than the room, judged as a put is.
    pub(crate) fn added<'a>(
        &self,
        number: Q,
        holds: impl IntoIterator<Item = &'a QuantityHold<Q>> + Clone,
        amount: Q,
    ) -> Result<Q, Vec<QuantityRefusal<Q>>>
    where
        Q: 'a,
    {
        let change = amount.reckoned();
        if let Some(refused) = self.nothing_there(number, amount, change) {
            return Err(vec![refused]);
        }
        let standing = QuantityStanding::new(*self, number, holds);
        if let Some(QuantityHeldBack { asked, had, .. }) =
            standing.judge_put(amount.reckoned(), None, None)
        {
            return Err(vec![QuantityRefusal {
                reason: QuantityRefusalReason::PlaceFull,
                asked,
                had,
            }]);
        }
        let number = number.reckoned();
        Ok(self.at_rest(number + change, [number, change], &[change], false))
    }

    /// The number after `amount` is removed from outside: `WithinTolerance`
    /// where it is [nothing there](Self::nothing_there), `BelowMinimum` where it
    /// is more than what is present above the minimum, and `AmountBeingRead`
    /// where it is more than what is present above the most that is being
    /// read, judged as a take is.
    pub(crate) fn removed<'a>(
        &self,
        number: Q,
        holds: impl IntoIterator<Item = &'a QuantityHold<Q>> + Clone,
        amount: Q,
    ) -> Result<Q, Vec<QuantityRefusal<Q>>>
    where
        Q: 'a,
    {
        let change = -amount.reckoned();
        if let Some(refused) = self.nothing_there(number, amount, change) {
            return Err(vec![refused]);
        }
        let standing = QuantityStanding::new(*self, number, holds);
        let held_back = standing.judge_take(amount.reckoned(), None, None);
        if !held_back.is_empty() {
            let refused = held_back.into_iter().map(|held| QuantityRefusal {
                reason: match held.by {
                    QuantityBound::Read => QuantityRefusalReason::AmountBeingRead,
                    _ => QuantityRefusalReason::BelowMinimum,
                },
                asked: held.asked,
                had: held.had,
            });
            return Err(refused.collect());
        }
        let (number, amount) = (number.reckoned(), amount.reckoned());
        Ok(self.at_rest(number - amount, [number, amount], &[change], true))
    }

    /// The number after what is present is set to `value` from outside, that
    /// or the limit it is the same amount as, what firings had taken staying
    /// out beside it ([`QuantityHold::as_a_set_leaves`]). `PlaceFull` where
    /// `value`, plus what is out, plus what is coming, added in that order,
    /// passes the capacity ([`QuantityStanding::comes_to`]): that sum was asked,
    /// compared before it is cut to the range. `BelowMinimum` where `value` is
    /// less than is present, compared exactly, and less than the minimum.
    /// `AmountBeingRead` while any firing reads the place. A `value` that is the
    /// same amount as what is present is set like any other: it says what is
    /// there, and is no amount moved.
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
        let (out, coming) = (standing.out, standing.coming);
        let (asked, minimum) = (value.reckoned(), self.minimum.reckoned());
        let in_all = standing.comes_to(asked);
        let mut refused = Vec::new();
        let numbers = [asked, out, coming, or_zero(self.capacity)];
        if !self.no_more(in_all, self.top().reckoned(), numbers, None) {
            refused.push(QuantityRefusal {
                reason: QuantityRefusalReason::PlaceFull,
                asked: Q::within(in_all),
                had: self.top(),
            });
        }
        // Exactly: with a difference allowed, a place below its minimum could
        // be set down a little at a time.
        if asked < standing.amount && self.less(asked, minimum, [asked, minimum], None) {
            refused.push(QuantityRefusal {
                reason: QuantityRefusalReason::BelowMinimum,
                asked: value,
                had: self.minimum,
            });
        }
        if let Some(reading) = standing.reading {
            refused.push(QuantityRefusal {
                reason: QuantityRefusalReason::AmountBeingRead,
                asked: value,
                had: reading,
            });
        }
        if refused.is_empty() {
            Ok(self.at_rest(asked, [asked], &[], false))
        } else {
            Err(refused)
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
    /// Whether it may put any amount, for which no room is kept.
    pub(crate) any: bool,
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
            any: false,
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
/// real total past the range is an infinity.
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
    /// The first three added up from halves, `None` until one of them has
    /// passed the range of a real, and so is an infinity.
    on_halves: Option<HalfTotals<Q>>,
}

/// The sums of a [`QuantityTotals`] of a real place, on halves.
#[derive(Debug, Clone, Copy, PartialEq)]
struct HalfTotals<Q: QuantitySealed> {
    taken: Q::Reckoned,
    out: Q::Reckoned,
    coming: Q::Reckoned,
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
            on_halves: None,
        };
        holds.into_iter().fold(nothing, Self::and_one_more)
    }

    /// These sums on halves: as they were added up, or, where none has passed
    /// the range, half of each.
    fn halves(&self) -> HalfTotals<Q> {
        self.on_halves.unwrap_or_else(|| HalfTotals {
            taken: Q::half(self.taken),
            out: Q::half(self.out),
            coming: Q::half(self.coming),
        })
    }

    /// These with `hold`, which comes after every hold in them. From the hold
    /// with which a sum passes the range all three are added up on halves too.
    pub(crate) fn and_one_more(self, hold: &QuantityHold<Q>) -> Self {
        let (take, coming) = (hold.take.reckoned(), hold.coming.reckoned());
        let still_in = |taken, take| if hold.before_set { taken } else { taken + take };
        let mut sums = Self {
            taken: still_in(self.taken, take),
            out: self.out + take,
            coming: self.coming + coming,
            reading: self.reading.into_iter().chain(hold.read).reduce(larger),
            on_halves: None,
        };
        // What is taken is among what is out, and no sum comes back.
        if Q::passed(sums.out) || Q::passed(sums.coming) {
            let (half, take) = (self.halves(), Q::half(take));
            sums.on_halves = Some(HalfTotals {
                taken: still_in(half.taken, take),
                out: half.out + take,
                coming: half.coming + Q::half(coming),
            });
        }
        sums
    }
}

// ----- the level ------------------------------------------------------------------

/// What stands at a quantitative place, as its limits judge it. `out` and
/// `coming` may be past the range, a real one an infinity, and a real `amount`
/// past it is its end. `coming` is counted also where no capacity is declared,
/// since the range then bounds the place.
/// [`level`](Self::level) gives the figures to hand on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct QuantityStanding<Q: Quantity> {
    pub(crate) limits: QuantityLimits<Q>,
    /// The number the place keeps, what firings took still in it.
    pub(crate) number: Q,
    /// What is present.
    pub(crate) amount: Q::Reckoned,
    /// What firings took.
    pub(crate) out: Q::Reckoned,
    /// The room they reserved beyond that.
    pub(crate) coming: Q::Reckoned,
    /// The most that is being read, `None` where nothing is.
    pub(crate) reading: Option<Q>,
    /// Half of what is present, out and coming at a real place where one of them
    /// has passed the range, else `None`.
    halves: Option<QuantityHalves<Q>>,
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
        let mut amount = number.reckoned() - totals.taken;
        let mut halves = None;
        if totals.on_halves.is_some() || Q::passed(amount) {
            let half = totals.halves();
            let left = Q::step(Q::half(number.reckoned()) - half.taken);
            if Q::passed(amount) {
                amount = doubled::<Q>(left).reckoned();
            }
            halves = Some(QuantityHalves {
                amount: left,
                out: half.out,
                coming: half.coming,
            });
        }
        Self {
            limits,
            number,
            amount,
            out: totals.out,
            coming: totals.coming,
            reading: totals.reading,
            halves,
        }
    }

    /// Half of what is present, out and coming at a real place.
    fn halves(&self) -> QuantityHalves<Q> {
        self.halves
            .unwrap_or_else(|| QuantityHalves::of(self.amount, self.out, self.coming))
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
        let (take, reserved) = (or_zero(take), reserved(take, put));
        let (amount, coming) = (self.amount - take, self.coming + reserved);
        let passed = self.halves.is_some() || Q::passed(amount) || Q::passed(coming);
        let halves = passed.then(|| {
            let half = self.halves();
            QuantityHalves {
                amount: Q::step(half.amount - Q::half(take)),
                out: half.out,
                coming: half.coming + Q::half(reserved),
            }
        });
        Self {
            // Only ever past the lower end of the range, where it is that end.
            amount: Q::step(amount),
            coming,
            reading: self.reading.into_iter().chain(read).reduce(larger),
            halves,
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
        let top = self.limits.top();
        match &self.halves {
            Some(halves) => halves.room(top),
            None => room(top, self.amount, self.out, self.coming),
        }
    }

    /// `value`, plus what is out, plus what is coming, added in that order: an
    /// infinity where the sum itself, and not only a step to it, is past the
    /// range of a real.
    pub(crate) fn comes_to(&self, value: Q::Reckoned) -> Q::Reckoned {
        let whole = value + self.out + self.coming;
        if !Q::passed(whole) {
            return whole;
        }
        let half = self.halves();
        let whole = Q::half(value) + half.out + half.coming;
        whole + whole
    }

    /// Whether a completion criterion is met: what is present is `at_least` so much,
    /// and with what is out and what is coming `at_most` so much, each `None` for no
    /// such limit. Each is compared as a number that is set here is with the place's
    /// own limits: it moves no amount, so what is allowed helps a number of any size.
    pub(crate) fn meets(&self, at_least: Option<Q>, at_most: Option<Q>) -> bool {
        let present = Q::within(self.amount).reckoned();
        let enough = at_least.is_none_or(|least| {
            let least = least.reckoned();
            let numbers = [least, self.amount, self.out];
            self.limits.no_more(least, present, numbers, None)
        });
        enough
            && at_most.is_none_or(|most| {
                let most = most.reckoned();
                let numbers = [self.amount, self.out, self.coming, most];
                self.limits
                    .no_more(self.comes_to(self.amount), most, numbers, None)
            })
    }

    /// The figures as they are handed on, one that would pass the range as
    /// its end. They are not checked again as a hand-made level's are: every
    /// place whose firings fitted has figures that check accepts.
    pub(crate) fn level(&self) -> Level<Q> {
        let QuantityLimits {
            minimum, capacity, ..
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
            absolute_tolerance: self.limits.absolute_tolerance(),
            relative_tolerance: self.limits.relative_tolerance(),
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
    /// A put less its firing's own take there, against the room before that
    /// take.
    Room,
    /// A read, against what is present.
    Present,
    /// The least a survey arc asks for, against what it would hand.
    AtLeast,
    /// An inhibitor's amount, against what is present, as much or more.
    Inhibitor,
}

/// One reason an amount does not fit. A take or a put that is [`too_small`] to
/// change the number its place keeps has that number for `had`, and no other
/// reason.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct QuantityHeldBack<Q> {
    pub(crate) by: QuantityBound,
    /// The amount asked, as it was compared, or the end of the range where every
    /// time of a batch firing passes it.
    pub(crate) asked: Q,
    /// The figure it was compared with.
    pub(crate) had: Q,
}

/// Judges an amount against what stands at its place. Every amount is judged
/// against every limit and never adjusted. It is compared with the figure
/// handed, so an answer of exactly that figure fits, and at a real place one
/// that is the same amount as that figure and larger than the difference
/// allowed ([`QuantityLimits::no_more`]). What is allowed goes by the amount
/// asked, what is present, what firings took, and the limit compared with; for
/// a put by what is coming too. Each function answers why the amount does not
/// fit, nothing where it fits.
impl<Q: Quantity> QuantityStanding<Q> {
    /// Judges a take of `asked`, fixed or named, by what stands before any
    /// arc of its own firing, which reads `own_read` there. It fits where it
    /// is no more than what is available, that read counted; one that every time
    /// of a batch firing carries past the range never does. Where it does
    /// not, each of the minimum, its own read and the others' reads that it
    /// would break is told, in that order, with what is present above that
    /// one: the smallest of them is what is available. What is allowed helps
    /// `asked`, or, for the take of every time of a batch firing, `one_time`,
    /// where it is larger. One [`too_small`] to change the number of the place
    /// is told so alone, by the minimum.
    pub(crate) fn judge_take(
        &self,
        asked: Q::Reckoned,
        own_read: Option<Q>,
        one_time: Option<Q>,
    ) -> Vec<QuantityHeldBack<Q>> {
        let moved = one_time.unwrap_or_else(|| Q::within(asked));
        if too_small(self.number, -moved.reckoned()) {
            return vec![QuantityHeldBack {
                by: QuantityBound::Minimum,
                asked: moved,
                had: self.number,
            }];
        }
        let short = |(by, floor): (QuantityBound, Option<Q>)| {
            let floor = floor?;
            let had = self.above(floor);
            let numbers = [asked, self.amount, self.out, floor.reckoned()];
            let fits = self
                .limits
                .no_more(asked, had.reckoned(), numbers, Some(moved));
            let asked = Q::within(asked);
            (!fits).then_some(QuantityHeldBack { by, asked, had })
        };
        [
            (QuantityBound::Minimum, Some(self.limits.minimum)),
            (QuantityBound::OwnRead, own_read),
            (QuantityBound::Read, self.reading),
        ]
        .into_iter()
        .filter_map(short)
        .collect()
    }

    /// Judges a put of `asked`, fixed, named or the most left to the
    /// transition function, by what stands before any arc of its own firing,
    /// which takes `own_take` there. It fits where what it adds [`beyond`] that
    /// take is 0 or less, or where it is
    /// [within what the take leaves](Self::is_within_what_the_take_leaves); else
    /// what it adds is not [`too_small`] to change the number of the place, which
    /// is told alone, and no more than the room, and `asked`, the whole put of a
    /// batch firing, is within the range. What is allowed helps it, or,
    /// for the put of every time of a batch firing, `one_time`, what one time
    /// adds beyond its take, where that is larger; and it is what one time adds
    /// that may be too small.
    pub(crate) fn judge_put(
        &self,
        asked: Q::Reckoned,
        own_take: Option<Q>,
        one_time: Option<Q>,
    ) -> Option<QuantityHeldBack<Q>> {
        let moved = one_time.unwrap_or_else(|| Q::within(asked - or_zero(own_take)));
        if moved <= Q::ZERO {
            return None;
        }
        let held_back = if too_small(self.number, moved.reckoned()) {
            QuantityHeldBack {
                by: QuantityBound::Room,
                asked: moved,
                had: self.number,
            }
        } else {
            self.past_the_room(asked, own_take, moved)?
        };
        (!self.is_within_what_the_take_leaves(asked, own_take)).then_some(held_back)
    }

    /// Judges what a transition function gave along an arc whose most is any,
    /// `asked`, as [`judge_put`](Self::judge_put) does, but that one too small to
    /// change the number is taken, as 0 is: `self` is what stands there without
    /// its firing, which took `own_take`.
    pub(crate) fn judge_given_put(
        &self,
        asked: Q,
        own_take: Option<Q>,
    ) -> Option<QuantityHeldBack<Q>> {
        let (asked, moved) = (asked.reckoned(), beyond(asked, own_take));
        let held_back = self.past_the_room(asked, own_take, moved)?;
        (!self.is_within_what_the_take_leaves(asked, own_take)).then_some(held_back)
    }

    /// What a put of `asked` adds beyond its firing's `own_take`, where that is
    /// more than the room before that take; what is allowed helps `moved`. Where
    /// `asked` is past the range it never fits, and the end of the range is told.
    fn past_the_room(
        &self,
        asked: Q::Reckoned,
        own_take: Option<Q>,
        moved: Q,
    ) -> Option<QuantityHeldBack<Q>> {
        let (more, had) = (Q::step(asked - or_zero(own_take)), self.room());
        // The end of the range is no limit declared, and is not counted.
        let numbers = [
            asked,
            or_zero(own_take),
            self.amount,
            self.out,
            self.coming,
            or_zero(self.limits.capacity),
        ];
        let fits = self
            .limits
            .no_more(more, had.reckoned(), numbers, Some(moved));
        let past_the_range = asked > Q::HIGHEST.reckoned();
        (!fits || past_the_range).then_some(QuantityHeldBack {
            by: QuantityBound::Room,
            asked: Q::within(if past_the_range { asked } else { more }),
            had,
        })
    }

    /// Whether `put` is no more than the room once its firing's `own_take`
    /// there has gone, the room a binding function is told, compared exactly: a
    /// function that puts no more than it is told is so never held back. What it
    /// adds beyond the take may then be too small to change the number, which
    /// stays as it stood ([`QuantityLimits::landed`]). False where nothing is
    /// taken there.
    fn is_within_what_the_take_leaves(&self, put: Q::Reckoned, own_take: Option<Q>) -> bool {
        let took = own_take.filter(|take| *take != Q::ZERO);
        took.is_some_and(|take| {
            let left = self.as_own_arcs_leave(Some(take), None, None);
            put <= left.room().reckoned()
        })
    }

    /// Judges a read of `asked`: it fits where it is no more than what is
    /// present, whatever the minimum. What its firing takes there as well is
    /// judged with it by [`judge_take`](Self::judge_take).
    pub(crate) fn judge_read(&self, asked: Q) -> Option<QuantityHeldBack<Q>> {
        let had = Q::within(self.amount);
        let numbers = [asked.reckoned(), self.amount, self.out];
        let fits = self
            .limits
            .no_more(asked.reckoned(), had.reckoned(), numbers, Some(asked));
        (!fits).then_some(QuantityHeldBack {
            by: QuantityBound::Present,
            asked,
            had,
        })
    }

    /// What a survey arc hands: what is present less its firing's own
    /// `take`, less its firing's own `read` there, in that order.
    pub(crate) fn surveyed(&self, take: Option<Q>, read: Option<Q>) -> Q {
        Q::within(Q::step(self.amount - or_zero(take)) - or_zero(read))
    }

    /// Judges a survey arc: it enables only while what it hands
    /// ([`surveyed`](Self::surveyed)) is at least its `at_least`. One with
    /// none never holds its transition back, a number below 0 included. What is
    /// allowed goes by its firing's own take and read there too, and helps an
    /// `at_least` larger than it.
    pub(crate) fn judge_survey(
        &self,
        at_least: Option<Q>,
        take: Option<Q>,
        read: Option<Q>,
    ) -> Option<QuantityHeldBack<Q>> {
        let (asked, had) = (at_least?, self.surveyed(take, read));
        let first = asked.reckoned();
        let numbers = [first, self.amount, self.out, or_zero(take), or_zero(read)];
        let fits = self
            .limits
            .no_more(first, had.reckoned(), numbers, Some(asked));
        (!fits).then_some(QuantityHeldBack {
            by: QuantityBound::AtLeast,
            asked,
            had,
        })
    }

    /// Judges an inhibitor arc by what stands before the firing: it enables
    /// only while less than `asked` is present, by more than is allowed there
    /// where `asked` is larger than that. What is out is not counted; what is
    /// read or would be taken is.
    pub(crate) fn judge_inhibitor(&self, asked: Q) -> Option<QuantityHeldBack<Q>> {
        let had = Q::within(self.amount);
        let first = asked.reckoned();
        let numbers = [first, self.amount, self.out];
        let enables = self
            .limits
            .less(had.reckoned(), first, numbers, Some(asked));
        (!enables).then_some(QuantityHeldBack {
            by: QuantityBound::Inhibitor,
            asked,
            had,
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
/// the place's absolute tolerance ([`fixed_amount_contradiction`]), and no more than
/// the capacity less the minimum, one subtraction, compared exactly as every
/// figure declared is. On a batch transition this last is asked of its `least`
/// times the amount, 1 on any other, and those are within the range, whatever
/// the limits.
pub(crate) fn declared_amount<Q: Quantity>(
    place: &str,
    limits: &QuantityLimits<Q>,
    amount: Q,
    puts: bool,
    least: u64,
) -> Result<Q, String> {
    let amount = declared_above_0(place, limits, amount, "an arc moves more than 0")?;
    let whole = amount.multiplied(least);
    let past_the_range = whole > Q::HIGHEST.reckoned();
    let never = match (puts, past_the_range) {
        (false, _) => NEVER_TAKEN,
        (true, true) => NEVER_PUT,
        (true, false) => FITS_BELOW_THE_MINIMUM,
    };
    // Past the range it is no number of the place's kind to write.
    let all_told = if past_the_range {
        format!("past {},", end_of_the_range::<Q>())
    } else {
        Q::within(whole).text()
    };
    let shown = if least > 1 {
        each_time_and_at_the_least(amount, &all_told, least)
    } else {
        all_told
    };
    match more_than_the_limits_leave(limits, whole, ("the amount", &shown), never) {
        Some(more) => Err(more),
        None if past_the_range => Err(format!("the amount is {shown}: {never}")),
        None => Ok(amount),
    }
}

/// `3 each time, 12 at its least of 4 times`: what an arc of a batch
/// transition moves of `amount`, `whole` being the 12 in words.
pub(crate) fn each_time_and_at_the_least<Q: Quantity>(
    amount: Q,
    whole: &str,
    least: u64,
) -> String {
    format!(
        "{} each time, {whole} at its least of {least} times",
        amount.text()
    )
}

/// The end of the range of a place's kind of number, and that it is that.
pub(crate) fn end_of_the_range<Q: Quantity>() -> String {
    format!(
        "{}, the end of the range of a {} number",
        Q::HIGHEST.text(),
        Q::KIND.word()
    )
}

/// Why no arc may take more than the capacity less the minimum.
const NEVER_TAKEN: &str = "no firing could take it";

/// Why no arc may put an amount past the range.
const NEVER_PUT: &str = "no firing could put it";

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
/// absolute tolerance and no more than the capacity less the minimum, since the place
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
                .absolute_tolerance()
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
}

/// Which of the arc's limits `amount` passes, 0 or more, that one of a
/// transition's functions gave at a place of these `limits`: less than
/// `at_least`, or more than `at_most`, `None` for any. What is allowed goes by
/// the amount and that limit alone, and helps an amount larger than it.
pub(crate) fn passed_limit<Q: Quantity>(
    limits: &QuantityLimits<Q>,
    amount: Q,
    at_least: Q,
    at_most: Option<Q>,
) -> Option<PassedLimit<Q>> {
    let no_more = |first: Q, second: Q| {
        let (first, second) = (first.reckoned(), second.reckoned());
        limits.no_more(first, second, [first, second], Some(amount))
    };
    if !no_more(at_least, amount) {
        return Some(PassedLimit {
            least: true,
            limit: at_least,
        });
    }
    let most = at_most.filter(|most| !no_more(amount, *most));
    most.map(|limit| PassedLimit {
        least: false,
        limit,
    })
}

/// `amount`, a fixed one that an arc on the place named `place`, of these
/// `limits`, declares, whatever the arc does with it, as the place keeps it;
/// or why it may not: it is a finite number above 0, for which `above_0` is
/// the reason, and more than the place's absolute tolerance.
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
/// moved, so it may be no more than the absolute tolerance.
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
/// as a firing is judged and compared exactly, `take`, every time's of a batch
/// firing, as what it comes to.
pub(crate) fn leaves_too_little<Q: Quantity>(
    limits: &QuantityLimits<Q>,
    take: Option<Q::Reckoned>,
    read: Option<Q>,
    at_least: Option<Q>,
) -> Option<LeavesTooLittle<Q>> {
    let capacity = limits.capacity?;
    if let (Some(take), Some(read)) = (take, read)
        && take > Q::step(capacity.reckoned() - read.reckoned())
    {
        return Some(LeavesTooLittle::ForTheRead);
    }
    let mut full = QuantityStanding::new(*limits, capacity, &[]);
    if let Some(take) = take {
        full.amount = Q::step(full.amount - take);
    }
    let left = full.surveyed(None, read);
    (at_least? > left).then_some(LeavesTooLittle::ForTheSurvey(left))
}

/// Why no arc on the place named `place`, of these `limits`, may declare the
/// fixed `amount`, a number above 0, in words; `None` where one may. It is
/// more than the absolute tolerance of a real place, one time's amount on a
/// batch transition too, since a smaller one is nothing there.
pub(crate) fn fixed_amount_contradiction<Q: Quantity>(
    place: &str,
    limits: &QuantityLimits<Q>,
    amount: Q,
) -> Option<String> {
    let tolerance = limits.absolute_tolerance()?;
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
/// is nothing at its own place, 0 or no more than the absolute tolerance there.
/// Where one is more, the others move with it as given. What a firing reads it
/// does not move. Whoever asks looks at the firing's tokens, at what is left to
/// its transition function, and at what is [`too_small`] to change its place's
/// number, which moves nothing either.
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
    /// as one take, and its whole put as one put beside that take, and what is
    /// allowed helps neither unless one time's amount, or what one time adds
    /// beyond its take, is larger than it. Its read is made once, and its survey
    /// is handed what every time leaves.
    pub(crate) fn fits(&self, times: u64) -> bool {
        let whole = |amount: Option<Q>| match amount {
            Some(one) => one.times(times).map(Some),
            None => Some(None),
        };
        let (Some(take), Some(put)) = (whole(self.take), whole(self.put)) else {
            return false; // past the range, which bounds every place
        };
        let standing = &self.standing;
        let take_fits = |take: Q| {
            let short = standing.judge_take(take.reckoned(), self.read, self.take);
            short.is_empty()
        };
        let put_fits = |put: Q| {
            let one_time = self.put.map(|one| beyond(one, self.take));
            standing.judge_put(put.reckoned(), take, one_time).is_none()
        };
        take.is_none_or(take_fits)
            && self
                .read
                .is_none_or(|read| standing.judge_read(read).is_none())
            && standing
                .judge_survey(self.at_least, take, self.read)
                .is_none()
            && put.is_none_or(put_fits)
    }

    /// About the most times, up to `limit`, that a firing fits here: what each
    /// limit leaves, and the difference allowed besides where it helps, divided
    /// by what one time takes from it, the smallest.
    fn about(&self, limit: u64) -> u64 {
        let standing = &self.standing;
        // What is `left` by the limit `by`, `each` of which one time takes, and
        // the amount that is judged there.
        let times = |left: Q::Reckoned, each: Q, by: Q::Reckoned, amount: Q| {
            let numbers = [left, standing.amount, standing.out, standing.coming, by];
            let allowed = standing.limits.allowed(numbers);
            let more = if amount.reckoned() > allowed {
                allowed
            } else {
                Q::ZERO.reckoned()
            };
            each.goes_into(left + more, limit)
        };
        let mut about = limit;
        if let Some(take) = self.take {
            let floors = [standing.reading, self.read].into_iter().flatten();
            let floor = floors.fold(standing.limits.minimum, larger);
            let left = standing.above(floor).reckoned();
            about = about.min(times(left, take, floor.reckoned(), take));
            if let Some(at_least) = self.at_least {
                let surveyed = standing.surveyed(None, self.read);
                let left = surveyed.reckoned() - at_least.reckoned();
                about = about.min(times(left, take, at_least.reckoned(), at_least));
            }
        }
        if let Some(put) = self.put {
            let more = beyond(put, self.take);
            if more > Q::ZERO {
                let capacity = or_zero(standing.limits.capacity);
                about = about.min(times(standing.room().reckoned(), more, capacity, more));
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
/// At a real place that is both, one number of times may miss and a larger one
/// fit: for a figure within rounding of where the difference allowed ends, and
/// where what one time adds is no larger than that difference. There the range
/// from 0 to `limit` is halved until one number is left: the middle, the higher
/// of two, is kept where it fits, and it and all above it are dropped where it
/// does not. The Python library so comes to the same number. The answer always
/// fits, and may be less than the most, but is at least `least`, the fewest
/// times of the batch, where that fits.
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
    /// ([`QuantityStanding::as_own_arcs_leave`]), but for `fixed_take`, which is
    /// still in it.
    pub(crate) standing: QuantityStanding<Q>,
    /// Whether an arc that takes names it there.
    pub(crate) takes: bool,
    /// Whether an arc that puts names it there.
    pub(crate) puts: bool,
    /// The fixed amount the transition takes there beside a put that names it.
    pub(crate) fixed_take: Option<Q>,
}

impl<Q: Quantity> NamedAmountAt<Q> {
    /// The most the amount may be here, `None` where no arc names it. One
    /// that puts back where the amount is taken from sets no bound of its
    /// own, since the put less the take is 0.
    fn bound(&self) -> Option<Q> {
        if self.takes {
            Some(self.standing.available())
        } else {
            self.puts.then(|| self.most_put())
        }
    }

    /// The most that may be put here: the room and the fixed take, one
    /// addition, or the number a step below that where, less the take, it is
    /// more than the room; or the take alone where that is still held back, what
    /// it adds too small to change the number.
    fn most_put(&self) -> Q {
        let room = self.standing.room();
        let Some(take) = self.fixed_take else {
            return room;
        };
        let mut most = Q::within(room.reckoned() + take.reckoned());
        if most.reckoned() - take.reckoned() > room.reckoned() {
            most = most.a_step_less();
        }
        if self.holds_back(most) { take } else { most }
    }

    /// Whether a put of `amount` beside the fixed take does not fit here; false
    /// where there is no such take.
    fn holds_back(&self, amount: Q) -> bool {
        let judged = |_| {
            self.standing
                .judge_put(amount.reckoned(), self.fixed_take, None)
        };
        self.fixed_take.and_then(judged).is_some()
    }

    /// Whether an arc moves `amount` here, beside no fixed take, and it is
    /// [`too_small`] to change the number. Taken from here and put back, it is
    /// asked of the take.
    fn finds_too_small(&self, amount: Q) -> bool {
        let change = if self.takes {
            -amount.reckoned()
        } else {
            amount.reckoned()
        };
        let moved = (self.takes || self.puts) && self.fixed_take.is_none();
        moved && too_small(self.standing.number, change)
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
/// fits at every arc naming it, a put beside a take by what it adds beyond that
/// take, up to its `most`, or `None`, that nothing can move, where that is below
/// its `least`.
///
/// Where the smallest bound is still held back beside a fixed take, what it adds
/// there too small to change the number, it is that take, the largest of
/// several, asked again until every put beside one fits. Where what is then left
/// is too small to change the number of any place with no fixed take, the answer
/// is 0, and with a least above 0 nothing can move. A fixed put beside a named
/// take may still not fit, and is judged as every amount is. The least is
/// judged at the place whose figure bounds the amount, the first where two bound
/// it alike, as a take or a put of the least is judged there, and the answer is
/// that figure itself.
pub(crate) fn as_much_as_fits<Q: Quantity>(
    places: &[NamedAmountAt<Q>],
    least: Q,
    most: Option<Q>,
) -> Result<Option<Q>, QuantityContradiction<Q>> {
    check_as_much_as_fits(places, least, most)?;
    let of_places = places.iter();
    let of_places = of_places.filter_map(|at| Some((at.bound()?, Some(at))));
    let bounds = of_places.chain(most.map(|most| (most, None)));
    // The first of several that bound it alike.
    let first = bounds.reduce(|first, next| if next.0 < first.0 { next } else { first });
    let Some((mut fits, mut by)) = first else {
        return Ok(None);
    };
    // Each take is less than what it holds back, so this ends.
    while let Some((take, at)) = places
        .iter()
        .filter(|at| at.holds_back(fits))
        .filter_map(|at| Some((at.fixed_take?, at)))
        .reduce(|first, next| if next.0 > first.0 { next } else { first })
    {
        (fits, by) = (take, Some(at));
    }
    if places.iter().any(|at| at.finds_too_small(fits)) {
        return Ok((least <= Q::ZERO).then_some(Q::ZERO));
    }
    let too_little = least > fits
        && by.is_some_and(|at| {
            if at.takes {
                !at.standing
                    .judge_take(least.reckoned(), None, None)
                    .is_empty()
            } else {
                let judged = at.standing.judge_put(least.reckoned(), at.fixed_take, None);
                judged.is_some()
            }
        });
    Ok((!too_little).then_some(fits))
}

// ----- writes from outside --------------------------------------------------------

/// Why a write from outside is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuantityRefusalReason {
    /// An amount added or removed is no more than the absolute tolerance, or
    /// too small to change the number, and so is nothing there. Told alone.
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
                    before_set: false,
                    any: false,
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
                absolute_tolerance: None,
                relative_tolerance: None,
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
                absolute_tolerance: Some(0.0),
                relative_tolerance: Some(1e-9),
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
                absolute_tolerance: None,
                relative_tolerance: None,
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

    // ----- a step past the range -----

    /// Whether `told` is `right` but for rounding.
    fn about(told: f64, right: f64) -> bool {
        (told - right).abs() <= 1e-13 * right.abs()
    }

    fn before_a_set<Q: Quantity, const N: usize>(
        holds: [QuantityHold<Q>; N],
    ) -> [QuantityHold<Q>; N] {
        holds.map(QuantityHold::as_a_set_leaves)
    }

    /// Of numbers that are each some times 2^1000, so that no step rounds, each
    /// figure is what exact arithmetic gives, cut to the range: with what
    /// firings hold, a transition's own amounts, a set and a save.
    #[test]
    fn a_real_figure_is_cut_only_at_its_end() {
        const MOST: i128 = (1 << 24) - 1;
        let unit = 2.0_f64.powi(1000);
        let real = |units: i128| f64::within(units as f64 * unit);
        let mut state = 83_u64;
        let mut below = |most: i128| {
            // splitmix64
            state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut drawn = state;
            drawn = (drawn ^ (drawn >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            drawn = (drawn ^ (drawn >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            i128::from(drawn ^ (drawn >> 31)) % (most + 1)
        };
        let mut past = 0;
        for _ in 0..4000 {
            let (minimum, capacity) = (-MOST, below(2 * MOST) - MOST);
            let number = minimum + below(capacity - minimum);
            let place = limits(real(minimum), Some(real(capacity)));
            let (mut taken, mut out, mut coming) = (0, 0, 0);
            let mut holds = Vec::new();
            for _ in 0..below(4) {
                let (take, put, set) = (below(MOST), below(MOST), below(2) == 0);
                let hold = QuantityHold::of_firing(Some(real(take)), Some(real(put)), None);
                holds.push(QuantityHold {
                    before_set: set,
                    ..hold
                });
                taken += if set { 0 } else { take };
                out += take;
                coming += (put - take).max(0);
            }
            let there = standing(place, real(number), &holds);
            let (take, put) = (below(MOST), below(MOST));
            let left = there.as_own_arcs_leave(Some(real(take)), Some(real(put)), None);
            let amount = number - taken;
            for (told, amount, coming) in [
                (there, amount, coming),
                (left, amount - take, coming + (put - take).max(0)),
            ] {
                if amount < -MOST {
                    continue; // no takes that fitted leave so little
                }
                let level = told.level();
                let room = (capacity - amount - out - coming).max(0);
                let right = [amount, amount - minimum, out, coming, room].map(real);
                let told = [level.amount, level.available, level.out, level.coming];
                assert_eq!(told[..], right[..4], "{level:?}");
                assert_eq!(level.room, Some(right[4]), "{level:?}");
                past += usize::from((capacity - amount - out).abs() > MOST);
            }
            let value = below(2 * MOST) - MOST;
            let full = place.set_to(real(number), &holds, real(value)).err();
            let mut full = full.unwrap_or_default().into_iter();
            let full = full.find(|refusal| refusal.reason == PlaceFull);
            let whole = value + out + coming;
            // The difference allowed is less than one unit.
            let right = (whole > capacity).then(|| (real(whole), real(capacity)));
            assert_eq!(full.map(|full| (full.asked, full.had)), right);
            let saved = place.saved(real(number), &holds);
            assert_eq!(saved, real((number + out - taken).min(capacity)));
        }
        assert!(past > 200, "{past}");
    }

    /// Those added to one by one, those added up afresh, and in any mix of
    /// numbers too small for a half of them to be exact.
    #[test]
    fn a_sum_that_has_passed_the_range_is_kept_on_halves_from_the_hold_that_passes_it() {
        let holds = [
            take(0.1),
            take(1e308),
            take(5e-324),
            take(1.5e308),
            put(3.0),
        ];
        let totals = QuantityTotals::of(&holds);
        let half = totals.on_halves.expect("a sum past the range");
        assert_eq!(half.out, (0.1 + 1e308 + 5e-324) / 2.0 + 1.5e308 / 2.0);
        assert_eq!((half.taken, half.coming), (half.out, 1.5));
        assert_eq!(QuantityTotals::of(&holds[..3]).on_halves, None);
        let whole = QuantityTotals::of(&[take(i64::MAX), take(i64::MAX)]);
        assert_eq!(whole.on_halves, None, "a whole number is exact");
    }

    #[test]
    fn a_figure_whose_steps_stay_within_the_range_is_what_plain_steps_give() {
        let place = limits(-LARGEST, Some(LARGEST));
        let holds = [take(0.1), take(0.2), put(0.3), take(1e308), put(1.7e308)];
        let there = level(place, 0.7, &holds);
        let (out, coming) = (0.1 + 0.2 + 1e308, 0.3 + 1.7e308);
        assert_eq!((there.amount, there.out), (0.7 - out, out));
        assert_eq!(there.coming, coming);
        assert_eq!(there.available, 0.7 - out + LARGEST);
        // LARGEST - (0.7 - out) passes the range, and the others above do not.
        let room = there.room.expect("a capacity");
        assert!(about(room, LARGEST - 1.7e308), "{room}");
        // The least there is, which has no half.
        let least = f64::from_bits(1);
        let there = level(place, least, &before_a_set([take(1e308), take(1e308)]));
        assert_eq!((there.amount, there.out), (least, LARGEST));
    }

    #[test]
    fn what_fits_by_exact_arithmetic_is_not_held_back() {
        let place = limits(-LARGEST, Some(LARGEST));
        let drawn = standing(place, LARGEST, &[take(1e308), take(1e308)]);
        assert_eq!(drawn.judge_take(1.5e308, None, None), []);
        assert_eq!(
            drawn.judge_take(1.7e308, None, None),
            [back(QuantityBound::Minimum, 1.7e308, drawn.available())]
        );
        let low = standing(limits(-1e308, Some(1e308)), -1e308, &[put(9e307)]);
        assert_eq!(low.judge_put(1e308, None, None), None);
        assert!(low.judge_put(1.2e308, None, None).is_some());
        let batch = |standing, take, put| BatchAmountsAt {
            standing,
            take,
            put,
            read: None,
            at_least: None,
        };
        let times = |at| most_times(&[AnyBatchAmounts::Real(at)], 100, 1);
        assert_eq!(times(batch(drawn, Some(1e307), None)), 15);
        assert_eq!(times(batch(low, None, Some(1e307))), 11);
    }

    #[test]
    fn a_put_beside_a_take_is_judged_by_the_room_that_take_leaves_past_the_range_too() {
        let [set_before] = before_a_set([take(5e307)]);
        let place = limits(-LARGEST, Some(1e308));
        let there = standing(place, 0.0, &[set_before, put(5e307)]);
        assert_eq!(there.room(), 0.0);
        let left = there.as_own_arcs_leave(Some(1.5e308), None, None).room();
        assert!(about(left, 1.5e308), "{left}");
        assert_eq!(there.judge_put(left, Some(1.5e308), None), None);
    }

    /// What is present is then below the range, and is told as its end.
    #[test]
    fn a_take_that_a_tolerance_lets_past_the_range_is_counted_whole_in_the_room() {
        let mut place = limits(-LARGEST, Some(0.0));
        place.declare_absolute_tolerance(1e307);
        let there = standing(place, -1e308, &[put(3e307)]);
        assert_eq!(there.judge_take(8.5e307, None, None), []);
        let left = there.as_own_arcs_leave(Some(8.5e307), None, None);
        assert_eq!(left.level().amount, -LARGEST);
        assert!(about(left.room(), 1.55e308), "{}", left.room());
        let gone = level(place, -1e308, &[take(8.5e307)]);
        assert_eq!(gone.amount, -LARGEST);
        assert!(about(gone.room.expect("a capacity"), 1e308), "{gone:?}");
        assert_eq!(gone.contradictions(), []);
    }

    #[test]
    fn a_set_is_judged_by_its_sum_before_that_is_cut() {
        let holds = before_a_set([take(1e308), take(1e308)]);
        for (capacity, value, asked) in [
            (None, 0.0, LARGEST),
            (Some(LARGEST), LARGEST, LARGEST),
            (None, -1e307, LARGEST),
            (Some(1e307), -1e308, 1e308),
            (Some(5e307), -1.4e308, 6e307),
        ] {
            let place = limits(-LARGEST, capacity);
            let refused = place.set_to(-1e308, &holds, value).expect_err("too much");
            let [refused] = refused[..] else {
                panic!("{refused:?}")
            };
            assert_eq!((refused.reason, refused.had), (PlaceFull, place.top()));
            assert!(about(refused.asked, asked), "{refused:?}");
        }
        // One past the range by less than the difference allowed never fits.
        let much = limits(0.0, None).set_to(LARGEST, &[take(1e299)], LARGEST);
        assert_eq!(much, refused([(PlaceFull, LARGEST, LARGEST)]));
        let place = limits(-LARGEST, None);
        assert_eq!(place.set_to(-LARGEST, &holds, -1e308), Ok(-1e308));
        // Any other is compared by the difference allowed.
        let place = limits(-LARGEST, Some(1e308));
        let near = -9.999_999_999e307;
        assert_eq!(place.set_to(-1e308, &holds, near), Ok(near));
    }

    #[test]
    fn a_save_adds_what_was_taken_before_a_set_past_the_range_too() {
        let place = limits(-LARGEST, None);
        let holds = before_a_set([take(1e308), take(1e308)]);
        for (number, right) in [(-1e308, 1e308), (-1.7e308, 3e307), (0.0, LARGEST)] {
            let saved = place.saved(number, &holds);
            assert!(about(saved, right), "{saved}");
        }
    }

    // ----- judging -----

    fn back<Q>(by: QuantityBound, asked: Q, had: Q) -> QuantityHeldBack<Q> {
        QuantityHeldBack { by, asked, had }
    }

    /// `Wine`, whole, of minimum 1, and what `Taste` holds there.
    fn wine(number: i64, tastes: usize) -> QuantityStanding<i64> {
        let taste = QuantityHold::of_firing(Some(2), None, Some(5));
        standing(limits(1, None), number, &vec![taste; tastes])
    }

    #[test]
    fn a_take_of_exactly_what_is_available_fits_and_one_more_is_held_back_by_the_minimum() {
        assert_eq!(wine(10, 0).judge_take(9, None, None), []);
        assert_eq!(
            wine(10, 0).judge_take(10, None, None),
            [back(QuantityBound::Minimum, 10, 9)]
        );
        assert_eq!(
            wine(0, 0).judge_take(1, None, None),
            [back(QuantityBound::Minimum, 1, 0)]
        );
        assert_eq!(wine(0, 0).judge_take(0, None, None), []);
    }

    #[test]
    fn a_take_and_a_read_of_one_firing_add_up() {
        assert_eq!(wine(7, 0).judge_take(2, Some(5), None), []);
        let short = wine(6, 0).judge_take(2, Some(5), None);
        assert_eq!(short, [back(QuantityBound::OwnRead, 2, 1)]);
        assert!(
            !waits_for_a_read(&short),
            "no other firing's end would let it fit"
        );
    }

    #[test]
    fn a_take_that_fits_but_for_what_others_read_is_told_apart() {
        let pour = wine(10, 1).judge_take(3, None, None);
        assert_eq!(pour, []);
        assert!(!waits_for_a_read(&pour));
        let waiting = wine(10, 2).judge_take(3, None, None);
        assert_eq!(waiting, [back(QuantityBound::Read, 3, 1)]);
        assert!(waits_for_a_read(&waiting));
    }

    #[test]
    fn a_take_that_breaks_several_is_told_each_the_minimum_first() {
        let every = wine(10, 2).judge_take(6, Some(2), None);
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
        assert_eq!(balance.judge_take(600, None, None), []);
        assert_eq!(
            balance.judge_take(601, None, None),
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
        assert_eq!(crates.judge_put(4, None, None), None);
        assert_eq!(
            crates.judge_put(5, None, None),
            Some(back(QuantityBound::Room, 5, 4))
        );
    }

    #[test]
    fn a_put_beside_a_take_of_its_firing_is_judged_less_that_take() {
        let full = standing(limits(0, Some(9)), 9, &[]);
        assert_eq!(full.judge_put(2, Some(2), None), None);
        assert_eq!(full.judge_put(1, Some(2), None), None);
        assert_eq!(
            full.judge_put(3, Some(2), None),
            Some(back(QuantityBound::Room, 1, 0))
        );
    }

    #[test]
    fn the_range_holds_a_put_where_no_capacity_is_declared() {
        let place = limits(0, None);
        let nearly = i64::MAX - 807;
        assert_eq!(
            standing(place, nearly, &[]).judge_put(500, None, None),
            None
        );
        assert_eq!(
            standing(place, nearly, &[put(500)]).judge_put(500, None, None),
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
            fixed_take: None,
        }
    }

    fn puts<Q: Quantity>(standing: QuantityStanding<Q>) -> NamedAmountAt<Q> {
        NamedAmountAt {
            standing,
            takes: false,
            puts: true,
            fixed_take: None,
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
        assert_eq!(wine(10, 0).judge_take(5, Some(5), None), []);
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
            assert_eq!(there.judge_take(0.1, None, None), []);
        }
        let handed = level(place, 1.0, &tenths);
        assert_eq!(handed.out, 0.999_999_999_999_999_9);
        assert_eq!(handed.amount, 1.110_223_024_625_156_5e-16);
        let number = tenths
            .iter()
            .fold(1.0, |number, tenth| place.landed(number, tenth, None));
        assert_eq!(number, 0.0);
    }

    #[test]
    fn a_put_beside_a_fixed_take_lands_at_the_capacity() {
        let mix = limits(0.0, Some(0.5));
        let there = standing(mix, 0.3, &[]);
        let left = there.as_own_arcs_leave(Some(0.1), None, None);
        let room = 0.300_000_000_000_000_04;
        assert_eq!(left.level().amount, 0.199_999_999_999_999_98);
        assert_eq!(left.level().room, Some(room));
        assert_eq!(there.judge_put(room, Some(0.1), None), None);
        let stir = QuantityHold::of_firing(Some(0.1), Some(room), None);
        assert_eq!(mix.landed(0.3, &stir, Some(room)), 0.5);
        let beside = NamedAmountAt {
            fixed_take: Some(0.1),
            ..puts(there)
        };
        let fits = as_much_as_fits(&[beside], 0.0, None);
        assert_eq!(
            fits,
            Ok(Some(0.3)),
            "the room before the take, and the take"
        );
        assert_eq!(mix.landed(0.3, &stir, Some(0.3)), 0.5);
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
            (
                number,
                there.room(),
                there.judge_put(0.4, None, None).is_none(),
            )
        };
        assert_eq!(landed_in([0.3, 0.2, 0.1]), (0.6, 0.4, true));
        assert_eq!(
            landed_in([0.1, 0.2, 0.3]),
            (0.600_000_000_000_000_1, 0.399_999_999_999_999_9, true),
            "0.4 is that room but for rounding"
        );
    }

    #[test]
    fn a_landing_a_step_short_of_the_limit_it_was_handed_lands_at_it() {
        let place = limits(0.0, Some(0.9));
        assert_eq!(standing(place, 0.2, &[]).room(), 0.7);
        assert_eq!(0.2 + 0.7, 0.899_999_999_999_999_9);
        assert_eq!(place.landed(0.2, &put(0.7), Some(0.7)), 0.9);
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
        let both = QuantityHold::of_firing(Some(LARGEST), Some(LARGEST / 2.0), None);
        let lowest = limits(-LARGEST, None);
        let landed = lowest.landed(-LARGEST, &both, Some(LARGEST / 2.0));
        assert_eq!(landed, -LARGEST / 2.0);
    }

    // ----- writes from outside, and a save -----

    fn refused<Q: Quantity, const N: usize>(
        reasons: [(QuantityRefusalReason, Q, Q); N],
    ) -> Result<Q, Vec<QuantityRefusal<Q>>> {
        Err(reasons
            .map(|(reason, asked, had)| QuantityRefusal { reason, asked, had })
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
        let place = limits(0, Some(6));
        assert_eq!(
            place.set_to(2, &[take(2), put(3)], 2),
            refused([(PlaceFull, 7, 6)])
        );
        let there = [take(0.2), put(0.3)];
        assert_eq!(0.1 + 0.2 + 0.3, 0.600_000_000_000_000_1);
        assert_eq!(limits(0.0, Some(0.6)).set_to(0.2, &there, 0.1), Ok(0.1));
        assert_eq!(
            limits(0.0, Some(0.6)).set_to(0.2, &there, 0.2),
            refused([(PlaceFull, 0.2 + 0.2 + 0.3, 0.6)])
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
        assert_eq!(place.set_to(0.2, &out, present), Ok(-0.1));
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

    // ----- the difference allowed -----

    /// Limits with an absolute tolerance, as a real place declares them.
    fn tolerant(minimum: f64, capacity: Option<f64>, absolute: f64) -> QuantityLimits<f64> {
        with(minimum, capacity, absolute, 1e-9)
    }

    /// Limits with both tolerances.
    fn with(
        minimum: f64,
        capacity: Option<f64>,
        absolute: f64,
        relative: f64,
    ) -> QuantityLimits<f64> {
        let mut declared = QuantityLimits::declared(minimum, capacity);
        declared.declare_absolute_tolerance(absolute);
        declared.declare_relative_tolerance(relative);
        declared.settled().expect("limits a place may have")
    }

    #[test]
    fn a_real_place_always_has_both_tolerances_and_a_whole_one_neither() {
        let vat = limits(0.0, None);
        assert_eq!(vat.absolute_tolerance(), Some(0.0));
        assert_eq!(vat.relative_tolerance(), Some(1e-9));
        let till = limits(0, None);
        assert_eq!(till.absolute_tolerance(), None);
        assert_eq!(till.relative_tolerance(), None);
        assert_eq!(till.allowed([10_i128.pow(18), 3]), 0);
    }

    #[test]
    fn it_is_the_absolute_plus_the_relative_times_the_largest_without_its_sign() {
        let plain = limits(0.0, None);
        assert_eq!(plain.allowed([0.4, 0.1]), 0.4 * 1e-9);
        assert_eq!(plain.allowed([0.0, 0.0]), 0.0);
        assert_eq!(plain.allowed([-3.0, 2.0]), 3.0 * 1e-9);
        assert_eq!(with(0.0, None, 0.25, 0.5).allowed([1.0, -3.0]), 1.75);
        // What firings took may add up past the range, and is then its end.
        let half = with(0.0, None, 0.0, 0.5);
        assert_eq!(half.allowed([f64::INFINITY]), LARGEST * 0.5);
        // Past the range it is the end of it, so an infinity is never the same
        // amount as a number.
        let wide = with(0.0, None, 1.7e308, 0.5);
        assert_eq!(wide.allowed([f64::INFINITY, 1.0]), LARGEST);
        assert!(!wide.no_more(f64::INFINITY, LARGEST, [f64::INFINITY], None));
    }

    /// Each asks 500 more than there is, which one part in a thousand million
    /// of the number named allows, and of the others would not.
    #[test]
    fn the_numbers_a_comparison_uses_are_what_it_allows_by() {
        let far = 1e12;
        let at = |minimum, capacity, number, holds: &[_]| {
            standing(limits(minimum, capacity), number, holds)
        };
        let below = at(-far, None, -far + 4500.0, &[]);
        assert_eq!(below.judge_take(5000.0, None, None), [], "the minimum");
        let out = at(0.0, None, far + 4500.0, &[take(far)]);
        assert_eq!(out.judge_take(5000.0, None, None), [], "what is out");
        let nearly = at(0.0, Some(far), far - 4500.0, &[]);
        assert_eq!(nearly.judge_put(5000.0, None, None), None, "the capacity");
        let coming = at(0.0, Some(far), 0.0, &[put(far - 4500.0)]);
        assert_eq!(coming.judge_put(5000.0, None, None), None, "coming");
        let asked = at(-far, Some(0.0), -4500.0, &[]);
        let short = asked.judge_put(far + 5000.0, Some(far), None);
        assert_eq!(short, None, "the amount asked and the take");
        let present = at(0.0, None, far, &[]);
        assert_eq!(present.judge_read(far + 500.0), None);
        let short = present.judge_survey(Some(5000.0), Some(far - 4500.0), None);
        assert_eq!(short, None, "the firing's own take");
        let short = present.judge_survey(Some(5000.0), None, Some(far - 4500.0));
        assert_eq!(short, None, "the firing's own read");
    }

    #[test]
    fn a_number_the_comparison_does_not_use_allows_nothing() {
        let far = 1e12;
        let at = |minimum, capacity, number, holds: &[_]| {
            standing(limits(minimum, capacity), number, holds)
        };
        let short = |there: QuantityStanding<f64>| there.judge_take(5000.0, None, None).len();
        assert_eq!(short(at(5.0, Some(far), 4505.0, &[])), 1, "the capacity");
        assert_eq!(short(at(5.0, None, 4505.0, &[put(far)])), 1, "coming");
        let room = at(-far, Some(4.0), -4496.0, &[]).judge_put(5000.0, None, None);
        assert!(room.is_some(), "the minimum");
        let wide = at(-far, Some(far), 5.0, &[]);
        assert!(wide.judge_read(5.001).is_some());
        assert!(wide.judge_survey(Some(5.001), None, None).is_some());
        // What an account far below 0 allows says nothing of another's read.
        let account = at(-far, None, 10.0, &[read(5.0)]);
        let told = account.judge_take(5.001, None, None);
        assert_eq!(told, [back(QuantityBound::Read, 5.001, 5.0)]);
    }

    /// 1500 more than fits is within one part in a thousand million of 2e12,
    /// and not of the capacity.
    #[test]
    fn what_is_coming_counts_where_it_is_the_largest() {
        let place = limits(-1e12, Some(1e12));
        let filling = standing(place, -1e12, &[put(2e12 - 4000.0)]);
        assert_eq!(filling.judge_put(5500.0, None, None), None);
        assert!(filling.judge_put(6500.0, None, None).is_some());
        let set = |value| place.set_to(0.0, &[put(2e12)], value);
        assert_eq!(set(-1e12 + 1500.0), Ok(-1e12 + 1500.0));
        assert!(set(-1e12 + 2500.0).is_err());
    }

    #[test]
    fn a_difference_is_compared_and_added_to_neither_number() {
        assert_eq!(1e16 + 1.5, 1e16 + 2.0, "added, 1.5 is rounded up");
        let place = with(0.0, None, 1.5, 1e-9);
        assert!(!place.no_more(1e16 + 2.0, 1e16, [0.0], None));
        assert!(
            place.no_more(1e16 + 2.0, 1e16, [1e9], None),
            "2.5 is allowed"
        );
    }

    #[test]
    fn whole_numbers_that_no_f64_tells_apart_are_compared_exactly() {
        let most = 1_i64 << 53;
        assert_eq!((most + 1) as f64, most as f64);
        let balance = limits(0, Some(most));
        let there = standing(balance, most, &[]);
        assert_eq!(there.judge_take(most.reckoned(), None, None), []);
        assert_eq!(there.judge_take(most.reckoned() + 1, None, None).len(), 1);
        assert!(balance.set_to(0, &[], most + 1).is_err());
    }

    /// No number is the same amount as both limits: twice what is allowed at
    /// them is less than what lies between.
    #[test]
    fn tolerances_are_refused_alone_or_beside_the_limits() {
        let words = |minimum, capacity, absolute, relative| {
            let mut declared = QuantityLimits::declared(minimum, capacity);
            declared.declare_absolute_tolerance(absolute);
            declared.declare_relative_tolerance(relative);
            let told = declared.contradictions(minimum);
            told.iter().map(ToString::to_string).collect::<Vec<_>>()
        };
        let of = |absolute, relative| words(0.0, None, absolute, relative);
        assert!(of(0.0, 1e-9).is_empty() && of(1e300, 1.0_f64.next_down()).is_empty());
        let relative = "the relative tolerance is";
        assert_eq!(
            of(-0.5, 1e-10),
            [
                "the absolute tolerance is -0.5: it is 0 or more".to_owned(),
                format!("{relative} 1e-10: it is no less than 1e-09")
            ]
        );
        let no_share = format!("{relative} 1.0: it is a share, less than 1");
        assert_eq!(of(0.0, 1.0), [no_share]);
        assert_eq!(
            of(f64::INFINITY, f64::NAN),
            [
                "the absolute tolerance is inf: a real number is finite".to_owned(),
                format!("{relative} nan: a real number is finite")
            ]
        );
        assert_eq!(
            words(1e9, Some(1e9 + 2.0), 0.0, 1e-9),
            [
                "the absolute tolerance 0.0 and the relative tolerance 1e-09 allow a difference \
                 of 1.0000000020000002 at the capacity 1000000002.0 and the minimum 1000000000.0, which \
                 is not less than half of what lies between them, so that one number could be the \
                 same amount as both: count from another origin"
            ]
        );
        assert!(words(1e9, Some(1e9 + 3.0), 0.0, 1e-9).is_empty());
        assert!(words(5.0, Some(5.0), 0.25, 1e-9).is_empty(), "equal limits");
        assert_eq!(words(0.0, Some(1.0), 0.5, 1e-9).len(), 1);
        assert_eq!(words(3.0, Some(1.0), 0.5, 1e-9).len(), 2, "not compared");
    }

    // ----- an amount that it helps -----

    /// One microlitre of a cubic metre in litres, and all that 1000.0 allows.
    const SMALL: f64 = 0.000_001;

    #[test]
    fn what_is_allowed_helps_only_an_amount_larger_than_it() {
        for (present, asked, fits) in [
            // 0.25 is allowed, and a part in a thousand million of 1.0.
            (1.0, 1.25, true),
            (1.0, 1.2501, false),
            (0.1, 0.25, false),
            (0.1, 0.35, true),
            (0.2, 0.25, false),
            (0.25, 0.25, true),
        ] {
            let there = standing(tolerant(0.0, None, 0.25), present, &[]);
            assert_eq!(there.judge_take(asked, None, None).is_empty(), fits);
            assert_eq!(there.judge_read(asked).is_none(), fits);
            assert_eq!(there.judge_survey(Some(asked), None, None).is_none(), fits);
            assert_eq!(there.judge_inhibitor(asked).is_some(), fits);
            let full = standing(tolerant(0.0, Some(9.0), 0.25), 9.0 - present, &[]);
            assert_eq!(full.judge_put(asked, None, None).is_none(), fits);
        }
        let there = standing(tolerant(0.5, None, 0.25), 2.0, &[read(1.0)]);
        assert_eq!(there.judge_take(1.25, Some(1.0), None), []);
        assert!(waits_for_a_read(&there.judge_take(1.5, None, None)));
    }

    #[test]
    fn a_full_place_gives_out_a_small_amount_and_takes_none_in() {
        let tank = limits(0.0, Some(1000.0));
        let mut number = 1000.0;
        for _ in 0..1000 {
            let after = tank.removed(number, &[], SMALL).unwrap();
            assert!(after < number);
            number = after;
        }
        assert!((number - 999.999).abs() < 1e-9);
        assert_eq!(tank.landed(1000.0, &take(SMALL), None), 1000.0 - SMALL);
        let full = refused([(PlaceFull, SMALL, 0.0)]);
        assert_eq!(tank.added(1000.0, &[], SMALL), full);
        assert_eq!(tank.added(0.0, &[put(1000.0)], SMALL), full);
        assert_eq!(tank.added(999.0, &[], SMALL), Ok(999.0 + SMALL));
        assert_eq!(
            tank.removed(1000.0, &[read(1000.0)], SMALL),
            refused([(AmountBeingRead, SMALL, 0.0)])
        );
        let low = limits(1000.0, None);
        assert_eq!(
            low.removed(1000.0, &[], SMALL),
            refused([(BelowMinimum, SMALL, 0.0)])
        );
        let filled = low.landed(1000.0, &put(SMALL), Some(SMALL));
        assert_eq!(filled, 1000.0 + SMALL);
        assert_eq!(low.added(1000.0, &[], SMALL), Ok(filled));
    }

    /// What is left is rounded to exactly as far from the limit it stood at as is
    /// allowed.
    #[test]
    fn an_amount_just_above_what_is_allowed_moves_the_number_off_the_limit_it_stood_at() {
        let (full, low) = (limits(0.0, Some(1000.0)), limits(1000.0, None));
        for amount in [0.000_001_000_000_039_990_000_2, 0.000_001_000_000_054_3] {
            assert_eq!(full.removed(1000.0, &[], amount), Ok(1000.0 - amount));
            assert_eq!(low.added(1000.0, &[], amount), Ok(1000.0 + amount));
            let landed = low.landed(1000.0, &put(amount), Some(amount));
            assert_eq!(landed, 1000.0 + amount);
        }
    }

    /// 0.25 and a part in a thousand million of 0.25000000001 is more than
    /// 0.25000000001.
    #[test]
    fn an_amount_just_above_the_absolute_tolerance_is_compared_exactly_too() {
        let (vat, amount) = (tolerant(0.0, Some(10.0), 0.25), 0.250_000_000_01);
        assert_eq!(vat.added(0.0, &[], amount), Ok(amount));
        assert_eq!(
            vat.removed(0.0, &[], amount),
            refused([(BelowMinimum, amount, 0.0)])
        );
    }

    #[test]
    fn of_a_read_and_an_inhibitor_of_one_amount_exactly_one_enables() {
        for (present, amount, absolute) in [
            (0.799_999_999_999_999_9, 0.8, 0.0),
            (1e16, 1e16 + 2.0, 1.5),
            (0.3, 0.1 + 0.2, 0.0),
            (0.5, 0.6, 0.1),
            (0.05, 0.1, 0.1),
            (0.6, 0.5, 0.1),
            (LARGEST, 1.0, 1e300),
        ] {
            let there = standing(tolerant(0.0, None, absolute), present, &[]);
            let reads = there.judge_read(amount).is_none();
            let inhibits = there.judge_inhibitor(amount).is_some();
            assert_eq!(reads, inhibits, "{present} {amount} {absolute}");
        }
        // However much is out: what that allows is more than the amount itself.
        let emptied = standing(limits(0.0, None), 1000.0, &[take(1000.0)]);
        assert_eq!(emptied.judge_inhibitor(SMALL), None);
    }

    #[test]
    fn an_amount_a_function_gives_is_judged_by_its_own_size_and_that_limit() {
        let place = with(0.0, None, 0.25, 0.125);
        let passed = |amount, least, most| {
            passed_limit(&place, amount, least, most).map(|passed| passed.least)
        };
        assert_eq!(passed(0.25, 0.26, None), Some(true));
        assert_eq!(passed(0.28, 0.3, None), Some(true), "0.2875 is allowed");
        assert_eq!(passed(0.3, 0.31, None), None, "0.28875 is allowed");
        assert_eq!(passed(0.26, 0.0, Some(0.255)), Some(false));
        assert_eq!(passed(0.5, 0.0, Some(0.255)), None);
        let tank = limits(0.0, Some(1e12));
        assert_eq!(passed_limit(&tank, 0.1 + 0.2, 0.0, Some(0.3)), None);
        assert!(passed_limit(&tank, 5.001, 0.0, Some(5.0)).is_some());
        assert!(passed_limit(&tank, 0.0, 5e-324, None).is_some());
    }

    #[test]
    fn a_set_is_helped_whatever_its_size() {
        let vat = tolerant(0.0, Some(10.0), 0.25);
        assert_eq!(vat.set_to(5.0, &[], 0.125), Ok(0.0));
        assert_eq!(vat.set_to(5.0, &[], 9.875), Ok(10.0));
        assert_eq!(vat.set_to(5.0, &[], -0.2), Ok(0.0));
        for value in [5.0, 5.05, 4.95] {
            assert_eq!(vat.set_to(5.0, &[], value), Ok(value), "though as present");
        }
        let low = tolerant(1.0, Some(3.0), 0.25);
        assert_eq!(low.set_to(0.875, &[], 0.8), Ok(1.0));
        assert_eq!(
            low.set_to(0.625, &[], 0.5),
            refused([(BelowMinimum, 0.5, 1.0)])
        );
        assert_eq!(low.set_to(0.625, &[], 0.625), Ok(0.625));
        let out = [take(0.1), take(0.2)];
        assert!(total([0.1, 0.2]) > 0.3);
        assert_eq!(limits(0.0, Some(0.3)).set_to(0.3, &out, 0.0), Ok(0.0));
    }

    // ----- an amount that is nothing -----

    #[test]
    fn an_amount_is_nothing_up_to_exactly_the_absolute_tolerance() {
        for tolerance in [0.25, 0.1, 1e-6, 5e-324, 1e300] {
            let place = with(0.0, None, tolerance, 0.5);
            for nothing in [tolerance, tolerance.next_down(), 0.0] {
                assert!(place.is_nothing(nothing), "{nothing} at {tolerance}");
            }
            assert!(!place.is_nothing(tolerance.next_up()), "{tolerance}");
        }
        let tank = limits(0.0, Some(1e12));
        assert!(tank.is_nothing(0.0) && !tank.is_nothing(5e-324));
        assert!(limits(0, None).is_nothing(0) && !limits(0, None).is_nothing(1));
        assert_eq!(tank.added(0.0, &[], 5e-324), Ok(5e-324));
        assert_eq!(tank.removed(5e-324, &[], 5e-324), Ok(0.0));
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
    fn a_fixed_amount_that_is_nothing_is_refused_on_an_arc_in_whole_words() {
        let place = tolerant(0.0, None, 0.1);
        assert_eq!(
            fixed_amount_contradiction("Syrup", &place, 0.05).as_deref(),
            Some(
                "the amount 0.05 is no more than the absolute tolerance 0.1 of quantitative \
                 place \"Syrup\", and so is nothing there"
            )
        );
        assert!(fixed_amount_contradiction("Syrup", &place, 0.1).is_some());
        let more = 0.1_f64.next_up();
        assert_eq!(fixed_amount_contradiction("Syrup", &place, more), None);
        let plain = limits(0.0, Some(1e12));
        assert_eq!(fixed_amount_contradiction("Syrup", &plain, 5e-324), None);
        let bottles = limits(0, None);
        assert_eq!(fixed_amount_contradiction("Bottles", &bottles, 1), None);
    }

    #[test]
    fn a_firing_moves_nothing_where_each_amount_is_nothing_at_its_own_place() {
        let at = |tolerance, amount| AmountMoved::Real(tolerant(0.0, None, tolerance), amount);
        let coarse = |amount| at(0.25, amount);
        let fine = |amount| at(0.01, amount);
        let plain = |amount| at(0.0, amount);
        let whole = |amount| AmountMoved::Whole(limits(0, None), amount);
        for nothing in [
            vec![coarse(0.25)],
            vec![coarse(0.25), fine(0.01)],
            vec![plain(0.0), coarse(0.25), whole(0)],
            vec![],
        ] {
            assert!(moves_nothing(nothing.clone()), "{nothing:?}");
        }
        for something in [
            vec![coarse(0.25_f64.next_up())],
            // One amount from the one place to the other.
            vec![coarse(0.05), fine(0.05)],
            vec![fine(0.05), coarse(0.05)],
            vec![plain(5e-324), coarse(0.25)],
            vec![coarse(0.25), whole(1)],
        ] {
            assert!(!moves_nothing(something.clone()), "{something:?}");
        }
    }

    /// Less than half a step of 1000.0.
    const HALF_A_STEP: f64 = 0.000_000_000_000_05;

    #[test]
    fn an_amount_too_small_is_told_alone_and_judged_by_the_number_the_place_keeps() {
        // 100.0 is there with 900.0 out.
        let (tank, out) = (limits(0.0, Some(1000.0)), [take(900.0)]);
        let alone = refused([(WithinTolerance, HALF_A_STEP, 1000.0)]);
        assert_eq!(tank.removed(1000.0, &out, HALF_A_STEP), alone);
        assert_eq!(tank.added(1000.0, &out, HALF_A_STEP), alone);
        let less = 100.0 - HALF_A_STEP;
        assert_eq!(tank.removed(100.0, &[], HALF_A_STEP), Ok(less));
        assert_eq!(
            tolerant(0.0, None, 0.25).added(1e30, &[], 0.125),
            refused([(WithinTolerance, 0.125, 0.25)]),
            "the absolute tolerance covers it whatever stands there"
        );
        let there = standing(tank, 1000.0, &out);
        let told = there.judge_take(HALF_A_STEP, None, None);
        let small = |by| back(by, HALF_A_STEP, 1000.0);
        assert_eq!(told, [small(QuantityBound::Minimum)]);
        let roomy = standing(limits(0.0, Some(2000.0)), 1000.0, &out);
        for own_take in [None, Some(0.0)] {
            let told = roomy.judge_put(HALF_A_STEP, own_take, None);
            assert_eq!(told, Some(small(QuantityBound::Room)));
        }
        assert_eq!(
            there.judge_read(HALF_A_STEP),
            None,
            "a read moves nothing and is not asked"
        );
    }

    /// The step of an `f64` below 1024.0 is half the one above it.
    #[test]
    fn an_amount_is_too_small_by_the_way_it_moves_the_number() {
        let (tank, amount) = (limits(0.0, Some(2000.0)), 0.000_000_000_000_1);
        assert!(1024.0 + amount == 1024.0 && 1024.0 - amount < 1024.0);
        let there = standing(tank, 1024.0, &[]);
        assert_eq!(there.judge_take(amount, None, None), []);
        assert!(there.judge_put(amount, None, None).is_some());
        assert_eq!(tank.removed(1024.0, &[], amount), Ok(1024.0 - amount));
        assert!(tank.added(1024.0, &[], amount).is_err());
        assert!(!too_small(i64::MAX, 1) && !too_small(0.0, 0.0));
    }

    // ----- a put beside a take of its firing -----

    #[test]
    fn a_put_is_judged_by_what_it_adds_beyond_its_firing_s_take() {
        let full = standing(tolerant(0.0, Some(10.0), 0.25), 10.0, &[]);
        assert_eq!(
            full.judge_put(1.25, Some(1.0), None),
            Some(back(QuantityBound::Room, 0.25, 0.0))
        );
        assert_eq!(full.judge_put(1.0, Some(1.0), None), None);
        assert_eq!(full.judge_put(1.0, Some(1.25), None), None);
        let nearly = standing(tolerant(0.0, Some(10.0), 0.25), 9.75, &[]);
        assert_eq!(nearly.judge_put(1.5, Some(1.0), None), None);
        let tank = standing(limits(0.0, Some(1000.0)), 1000.0, &[]);
        assert_eq!(
            tank.judge_put(1.000_000_5, Some(1.0), None),
            Some(back(QuantityBound::Room, 1.000_000_5 - 1.0, 0.0))
        );
        assert_eq!(tank.judge_put(SMALL, Some(SMALL), None), None);
        let mix = standing(limits(0.0, Some(0.5)), 0.3, &[]);
        assert_eq!(mix.judge_put(0.1 + 0.2, Some(0.1), None), None);
    }

    /// 1000.0 less 0.1 leaves a room of 0.10000000000002274, which is less than
    /// half a step of 1000.0 more than was taken.
    #[test]
    fn a_put_of_the_room_its_take_leaves_fits_and_a_step_more_does_not() {
        let others = [take(60.0), put(40.0)];
        for (number, holds) in [(1000.0, &[][..]), (960.0, &others[..])] {
            let there = standing(limits(0.0, Some(1000.0)), number, holds);
            assert_eq!(there.room(), 0.0);
            let left = there.as_own_arcs_leave(Some(0.1), None, None).room();
            assert_eq!(left, 0.100_000_000_000_022_74);
            assert_eq!(there.judge_put(left, Some(0.1), None), None);
            let more = left.next_up();
            assert_eq!(
                there.judge_put(more, Some(0.1), None),
                Some(back(QuantityBound::Room, more - 0.1, number)),
                "too small to change it, which is told"
            );
        }
        // No difference is allowed there: 1.25 is within 0.25 of 1.0.
        let full = standing(tolerant(0.0, Some(10.0), 0.25), 10.0, &[]);
        assert!(full.judge_put(1.25, Some(1.0), None).is_some());
        // The end of the range bounds a place without a capacity.
        let open = standing(limits(0.0, None), 500.0, &[]);
        assert_eq!(open.judge_put(1.0_f64.next_up(), Some(1.0), None), None);
    }

    /// A place that the amount is put into beside a fixed take, with `out`
    /// taken by another firing.
    fn beside(capacity: f64, number: f64, out: f64, take_there: f64) -> NamedAmountAt<f64> {
        NamedAmountAt {
            fixed_take: Some(take_there),
            ..puts(standing(limits(0.0, Some(capacity)), number, &[take(out)]))
        }
    }

    #[test]
    fn as_much_as_fits_beside_a_fixed_take_fills_the_place_and_is_never_held_back() {
        for (capacity, number, take_there) in [
            (1000.0, 1000.0, 0.1),
            (0.7, 0.7, 0.2),
            (1000.0, 999.999_999_9, 0.1),
        ] {
            let place = NamedAmountAt {
                fixed_take: Some(take_there),
                ..puts(standing(limits(0.0, Some(capacity)), number, &[]))
            };
            let much = as_much_as_fits(&[place], 0.0, None).unwrap().unwrap();
            assert!(!place.holds_back(much));
            let stir = QuantityHold::of_firing(Some(take_there), Some(much), None);
            let landed = limits(0.0, Some(capacity)).landed(number, &stir, Some(much));
            assert_eq!(landed, capacity);
        }
        // 1.0 less 0.98 less 0.02 is a room of 1.7e-17, too small to change 1.0.
        let sipped = beside(1.0, 1.0, 0.02, 0.1);
        assert!(sipped.standing.room() > 0.0 && sipped.standing.room() < 1e-16);
        assert_eq!(as_much_as_fits(&[sipped], 0.0, None), Ok(Some(0.1)));
        let mix = NamedAmountAt {
            fixed_take: Some(0.1),
            ..puts(standing(limits(0.0, Some(0.5)), 0.3, &[]))
        };
        assert_eq!(as_much_as_fits(&[mix], 0.1 + 0.2, None), Ok(Some(0.3)));
        assert_eq!(as_much_as_fits(&[mix], 0.301, None), Ok(None));
    }

    #[test]
    fn as_much_as_fits_beside_a_take_at_each_of_two_places_is_held_back_at_neither() {
        let well = |number| takes(standing(limits(0.0, None), number, &[]));
        let either_way = |places: [NamedAmountAt<f64>; 3]| {
            let [first, second, third] = places;
            [[first, second, third], [third, second, first]]
                .map(|places| as_much_as_fits(&places, 0.0, None).unwrap().unwrap())
        };
        // Held back at the tank, and what the tank takes is then at the cup.
        let cup = beside(0.5, 0.499_999_999_999_999_94, 0.105, 0.03);
        let tank_takes = 0.030_000_000_000_000_016;
        let tank = beside(
            4.0,
            3.999_999_999_999_999_6,
            0.288_000_000_000_000_03,
            tank_takes,
        );
        let much = 0.030_000_000_000_000_04;
        assert!(!cup.holds_back(much) && tank.holds_back(much) && cup.holds_back(tank_takes));
        assert_eq!(either_way([cup, tank, well(much)]), [0.03; 2]);
        // Held back at both, and the larger take fits at both.
        let bowl = beside(1.0, 0.999_999_999_999_999_9, 0.47, 0.05);
        let keg_takes = 0.050_000_000_000_000_044;
        let keg = beside(4.0, 3.999_999_999_999_999_6, 0.28, keg_takes);
        let much = 0.050_000_000_000_000_05;
        assert!(bowl.holds_back(much) && keg.holds_back(much));
        assert_eq!(either_way([bowl, keg, well(much)]), [keg_takes; 2]);
        // Another place's bound of a sliver above the take: the take is given,
        // as the Python library gives it, though the bound itself would fit.
        let full = beside(4.0, 4.0, 0.53, 0.19);
        let much = 0.190_000_000_000_000_06;
        assert!(!full.holds_back(much));
        let fits = as_much_as_fits(&[full, well(much)], 0.0, None);
        assert_eq!(fits, Ok(Some(0.19)));
        // The well has the least, and the vat holds it back.
        let vat = beside(1.0, 0.999_999_999_999_999_9, 0.07, 0.1);
        let much = 0.100_000_000_000_000_05;
        let of = |least| as_much_as_fits(&[vat, well(much)], least, None);
        assert_eq!((of(0.1), of(much)), (Ok(Some(0.1)), Ok(None)));
    }

    /// `number` of `capacity`, `out` of it taken by another firing, and as much
    /// as fits put.
    fn filling(capacity: Option<f64>, number: f64, out: f64) -> NamedAmountAt<f64> {
        puts(standing(limits(0.0, capacity), number, &[take(out)]))
    }

    /// What `places` allow in the order given, and in the other.
    fn both_ways(places: &[NamedAmountAt<f64>], least: f64) -> [Option<f64>; 2] {
        let backwards: Vec<_> = places.iter().rev().copied().collect();
        [places, &backwards].map(|places| as_much_as_fits(places, least, None).unwrap())
    }

    /// The sliver may bound the amount where it is too small, or elsewhere, or
    /// come from its most.
    #[test]
    fn as_much_as_fits_is_0_where_any_place_finds_it_too_small() {
        let tank = |number, room| puts(standing(limits(0.0, Some(1.0)), number, &[put(room)]));
        let well = |out, minimum| takes(standing(limits(minimum, None), 1.0, &[take(out)]));
        let slivers = [
            tank(0.98, 0.02),
            tank(0.7, 0.3),
            well(0.98, 0.02),
            well(0.7, 0.3),
        ];
        let roomy = takes(standing(limits(0.0, None), 5.0, &[]));
        let full = beside(1.0, 1.0, 0.0, 0.1);
        for place in slivers {
            assert!(place.bound().unwrap() > 0.0);
            for places in [&[place][..], &[place, roomy], &[place, full]] {
                assert_eq!(both_ways(places, 0.0), [Some(0.0); 2]);
                // A step above what is allowed is the same amount as the sliver.
                for least in [1e-17, 1e-9_f64.next_up(), 0.1] {
                    assert_eq!(both_ways(places, least), [None; 2]);
                }
            }
        }
        let left = 0.1 + 0.2 - 0.3;
        let spring = takes(standing(limits(0.0, None), left, &[]));
        let half_full = tank(0.5, 0.1);
        assert_eq!(as_much_as_fits(&[spring], 0.0, None), Ok(Some(left)));
        assert_eq!(both_ways(&[spring, half_full], 0.0), [Some(0.0); 2]);
        assert_eq!(both_ways(&[spring, half_full], 1e-17), [None; 2]);
        let (cup, bowl) = (
            filling(Some(0.5), 0.499_999_999_999_999_94, 0.156),
            filling(Some(0.5), 0.5, 0.15),
        );
        assert_eq!(cup.bound(), bowl.bound());
        assert_eq!(both_ways(&[cup, bowl], 0.0), [Some(0.0); 2]);
        for place in [half_full, well(0.5, 0.1)] {
            assert_eq!(as_much_as_fits(&[place], 0.0, Some(1e-17)), Ok(Some(0.0)));
        }
    }

    /// The take that the amount is brought down to is what is asked about, not
    /// the bound it replaces.
    #[test]
    fn as_much_as_fits_asks_whether_it_is_too_small_once_the_takes_are_counted() {
        let vat = beside(1.0, 0.999_999_999_999_999_9, 0.875, 0.125);
        let much = 0.125_000_000_000_000_03;
        let spring = takes(standing(limits(0.0, None), much, &[]));
        let sea = filling(None, 1_125_899_906_842_624.0, 0.0);
        assert!(!too_small(sea.standing.number, much) && too_small(sea.standing.number, 0.125));
        assert_eq!(both_ways(&[vat, spring], 0.0), [Some(0.125); 2]);
        assert_eq!(both_ways(&[vat, spring, sea], 0.0), [Some(0.0); 2]);
        // 1.0 changes 1e17 by nothing, and beside it as a fixed take it is given.
        let brim = beside(1e17, 1e17, 0.0, 1.0);
        assert_eq!(as_much_as_fits(&[brim], 0.0, None), Ok(Some(1.0)));
    }

    #[test]
    fn as_much_as_fits_gives_what_changes_the_number_however_small() {
        let half_a_step = f64::EPSILON / 2.0;
        let nearly = filling(Some(1.0), 1.0 - half_a_step, 0.0);
        assert_eq!(as_much_as_fits(&[nearly], 0.0, None), Ok(Some(half_a_step)));
        let unnamed = NamedAmountAt {
            puts: false,
            ..filling(Some(2.0), 1.0, 0.1)
        };
        // No arc moves it at the other place.
        assert_eq!(both_ways(&[nearly, unnamed], 0.0), [Some(half_a_step); 2]);
        // An f64 has a smaller step below 1.0 than above it. Taken from there and
        // put back, the amount is judged as a take.
        let source = takes(standing(limits(1.0 - half_a_step, None), 1.0, &[]));
        let back = NamedAmountAt {
            puts: true,
            ..source
        };
        for place in [source, back] {
            assert_eq!(as_much_as_fits(&[place], 0.0, None), Ok(Some(half_a_step)));
        }
        let top = limits(0.0, Some(1.0 + f64::EPSILON));
        let target = puts(standing(top, 1.0, &[put(half_a_step)]));
        assert_eq!(target.bound(), Some(half_a_step));
        assert_eq!(as_much_as_fits(&[target], 0.0, None), Ok(Some(0.0)));
    }

    #[test]
    fn as_much_as_fits_judges_its_least_by_the_place_that_bounds_it() {
        let left = 0.3 - 0.2;
        let vat = takes(standing(limits(0.0, None), left, &[]));
        assert!(left < 0.1);
        assert_eq!(as_much_as_fits(&[vat], 0.1, None), Ok(Some(left)));
        assert_eq!(as_much_as_fits(&[vat], 0.1001, None), Ok(None));
        // One no more than what is allowed is compared exactly.
        let out = take(2000.0 - SMALL / 2.0);
        let vat = takes(standing(limits(0.0, None), 2000.0, &[out]));
        let left = vat.standing.available();
        assert!(0.0 < left && left < SMALL);
        assert_eq!(as_much_as_fits(&[vat], SMALL, None), Ok(None));
        assert_eq!(as_much_as_fits(&[vat], left, None), Ok(Some(left)));
    }

    // ----- the number at rest -----

    fn stirring(take: f64, put: f64) -> QuantityHold<f64> {
        QuantityHold::of_firing(Some(take), Some(put), None)
    }

    #[test]
    fn a_number_goes_onto_a_limit_only_by_an_amount_that_moved_it_towards_it() {
        let vat = tolerant(1.0, Some(3.0), 0.125);
        for (number, takes, puts, lands) in [
            (2.0, 0.9, 0.0, 1.0),
            (2.0, 0.0, 0.9, 3.0),
            // No more than what is allowed.
            (1.2, 0.125, 0.0, 1.2 - 0.125),
            (2.8, 0.0, 0.125, 2.8 + 0.125),
            (2.9375, 1.0, 1.03125, 2.96875),
            // Away from the limit it is near.
            (3.0, 0.126, 0.0, 3.0 - 0.126),
            (1.0, 0.0, 0.126, 1.126),
            // By what is put less what is taken.
            (2.0, 0.9, 0.01, 1.0),
            (2.5, 1.0, 1.4, 3.0),
            (1.5, 1.4, 1.0, 1.0),
            (1.1, 0.9, 0.8, 1.1 - 0.9 + 0.8),
            (1.0625, 0.0625, 1.0, 2.0),
            // From beyond a limit.
            (0.9375, 0.0, 0.5, 1.4375),
            (0.5, 0.0, 0.4375, 1.0),
            // Past a limit, whatever moved it.
            (1.0625, 0.5, 0.375, 1.0),
            (2.9375, 0.375, 0.5, 3.0),
        ] {
            let landed = vat.landed(number, &stirring(takes, puts), Some(puts));
            assert_eq!(landed, lands, "{number} less {takes} and plus {puts}");
        }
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
        assert_eq!(low.landed(2.0, &put(1.0), Some(1.0)), 3.0);
        assert_eq!(low.landed(2.0, &put(2.9), Some(2.9)), 5.0);
    }

    #[test]
    fn a_firing_that_puts_back_what_it_took_leaves_the_number_to_the_bit() {
        let place = limits(0.0, Some(2.0));
        assert_ne!((0.9 - 0.2) + 0.2, 0.9);
        assert_eq!(place.landed(0.9, &stirring(0.2, 0.2), Some(0.2)), 0.9);
        // More by too little to change it: the sum would end a step higher.
        let more = 0.21_f64.next_up();
        assert_eq!(0.9 + (more - 0.21), 0.9);
        assert_ne!((0.9 - 0.21) + more, 0.9);
        let there = standing(place, 0.9, &[]);
        assert_eq!(there.judge_put(more, Some(0.21), None), None);
        assert_eq!(place.landed(0.9, &stirring(0.21, more), Some(more)), 0.9);
        // Less by as little: less the take and then plus the put.
        let taken = 0.06_f64.next_up();
        let landed = place.landed(0.9, &stirring(taken, 0.06), Some(0.06));
        assert_eq!(landed, (0.9 - taken) + 0.06);
        assert_eq!(landed, 0.899_999_999_999_999_9);
    }

    /// The number a place is built with may stand near a limit.
    #[test]
    fn a_firing_that_moves_nothing_there_does_not_touch_the_number() {
        let vat = tolerant(1.0, Some(3.0), 0.125);
        assert_eq!(vat.landed(2.9375, &read(1.0), None), 2.9375);
        assert_eq!(vat.landed(2.9375, &put(0.5), Some(0.0)), 2.9375);
        let set_since = take(1.0).as_a_set_leaves();
        assert_eq!(vat.landed(2.9375, &set_since, None), 2.9375);
        assert_eq!(vat.failed(2.9375, &take(1.0)), 2.9375);
        assert_eq!(vat.saved(2.9375, &[take(1.0)]), 2.9375, "no set");
        let reads = read(1.0).as_a_set_leaves();
        assert_eq!(vat.failed(2.9375, &reads), 2.9375);
        assert_eq!(vat.saved(2.9375, &[reads]), 2.9375);
    }

    #[test]
    fn what_a_firing_took_before_a_set_comes_back_as_an_amount_it_moves() {
        let vat = tolerant(1.0, Some(3.0), 0.125);
        let [small, large] = [0.0625, 0.5].map(|amount| take(amount).as_a_set_leaves());
        assert_eq!(vat.failed(2.875, &small), 2.9375);
        assert_eq!(vat.failed(2.4375, &large), 3.0);
        let saved = vat.saved(2.75, &[small; 3]);
        assert_eq!(saved, 2.9375, "each firing's take, not their total");
        assert_eq!(vat.saved(2.4375, &[large]), 3.0);
    }

    /// 10 is allowed at 10000000000.0 below, more than lies between the limits.
    #[test]
    fn a_sum_that_is_the_same_amount_as_both_limits_lands_only_at_one_it_has_passed() {
        let (vat, low) = (limits(0.0, Some(1.0)), -10_000_000_000.0);
        for (amount, lands) in [
            (10_000_000_000.75, 0.75),
            (10_000_000_000.0, 0.0),
            (10_000_000_009.0, 1.0),
            (9_999_999_995.0, 0.0),
        ] {
            assert_eq!(vat.added(low, &[], amount), Ok(lands));
            assert_eq!(vat.landed(low, &put(amount), Some(amount)), lands);
        }
    }

    #[test]
    fn a_place_emptied_and_filled_a_tenth_at_a_time_ends_at_its_limits() {
        let vat = limits(0.0, Some(0.7));
        let mut number = 0.7;
        for _ in 0..7 {
            assert_eq!(standing(vat, number, &[]).judge_take(0.1, None, None), []);
            number = vat.landed(number, &take(0.1), None);
        }
        assert_eq!(number, 0.0);
        for _ in 0..7 {
            number = vat.landed(number, &put(0.1), Some(0.1));
        }
        assert_eq!(number, 0.7);
        // Such small amounts are told apart as large ones are.
        let dose = limits(0.0, Some(4e-10));
        let filled = (0..4).fold(0.0, |number, _| dose.added(number, &[], 1e-10).unwrap());
        assert_eq!(filled, 4e-10);
        let emptied = (0..4).fold(filled, |number, _| {
            dose.removed(number, &[], 1e-10).unwrap()
        });
        assert_eq!(emptied, 0.0);
    }

    #[test]
    fn a_firing_may_be_handed_a_step_more_than_stood_there() {
        let syrup = limits(0.0, None);
        let number = syrup.landed(syrup.landed(0.3, &take(0.1), None), &take(0.1), None);
        assert_eq!(number, 0.099_999_999_999_999_98);
        let out = level(syrup, number, &[take(0.1)]);
        assert_eq!((out.amount, out.available), (number - 0.1, 0.0));
        assert!(out.amount < 0.0);
        assert_eq!(syrup.landed(number, &take(0.1), None), 0.0);
    }

    #[test]
    fn a_landing_at_limits_below_0_and_at_huge_ones() {
        let account = tolerant(-3.0, Some(-1.0), 0.125);
        assert_eq!(account.landed(-1.9375, &take(1.0), None), -3.0);
        assert_eq!(account.landed(-1.5, &take(1.0), None), -2.5);
        assert_eq!(account.landed(-2.0, &put(0.9375), Some(0.9375)), -1.0);
        let wide = limits(-1.7e308, Some(1.7e308));
        assert_eq!(wide.landed(0.0, &take(1.0), None), -1.0);
        // The end of the range is no limit to land at.
        let open = with(0.0, None, 1e300, 0.5);
        let close = LARGEST.next_down();
        assert_eq!(open.landed(close, &put(1.0), Some(1.0)), close);
        assert_eq!(open.landed(LARGEST, &put(1e299), Some(1e299)), LARGEST);
        assert_eq!(
            tolerant(0.0, None, 1e300).set_to(LARGEST, &[take(LARGEST)], LARGEST),
            refused([(PlaceFull, LARGEST, LARGEST)])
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
        let one = |number| most(batch(limits(0.0, None), number, Some(0.1), None));
        assert_eq!([0.7, 0.3, 0.69].map(one), [7, 3, 6]);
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
    fn what_is_allowed_counts_once_for_the_firing_and_not_for_each_time() {
        let takes = |absolute| {
            let place = tolerant(0.0, None, absolute);
            most(batch(place, 1.25, Some(0.5), None))
        };
        assert_eq!((takes(0.25), takes(0.249_9)), (3, 2));
        let one = batch(tolerant(0.0, None, 0.5), 1.0, Some(0.5), None);
        assert_eq!(most(one), 2, "one time is no more than what is allowed");
        let surveyed = BatchAmountsAt {
            at_least: Some(0.5),
            ..batch(tolerant(0.0, None, 0.25), 1.0, Some(0.25), None)
        };
        assert_eq!(most(surveyed), 3);
        let puts = batch(tolerant(0.0, Some(2.0), 0.25), 1.2, None, Some(0.5));
        assert_eq!(most(puts), 2, "1.0 is within 0.25 of 0.8");
        assert_eq!(
            most(BatchAmountsAt {
                put: Some(0.26),
                ..puts
            }),
            4
        );
    }

    #[test]
    fn a_large_batch_is_worked_out_and_not_counted() {
        const TOP: i64 = i64::MAX;
        assert_eq!(most(batch(limits(0, None), TOP, Some(1), None)), TOP as u64);
        let filled = most(batch(limits(0, None), 0, None, Some(3)));
        assert_eq!(filled, TOP as u64 / 3, "the range holds a put");
        let real = limits(0.0, None);
        assert_eq!(most(batch(real, 1e300, Some(1e290), None)), 10_000_000_000);
        assert_eq!(most(batch(real, 1e300, Some(1.0), None)), 0, "too small");
        assert_eq!(most(batch(real, 0.0, None, Some(1e-12))), TOP as u64);
        assert_eq!(most(batch(real, 0.0, None, Some(1e300))), 179_769_313);
        // Past the range, a put fits beside no take, however small.
        let both = batch(real, 1e9, Some(1.0), Some(1e300));
        assert_eq!(up_to(1_000_000_000, both), 179_769_313);
        let fine = batch(tolerant(0.0, None, 1e-6), 1e9, Some(1e-3), None);
        assert_eq!(most(fine), 1_000_000_000_000);
    }

    /// Though what the put adds beyond the take has room, and though all of the
    /// range is there to take. The end of the range is told as asked.
    #[test]
    fn no_whole_amount_past_the_range_fits() {
        const TOP: i64 = i64::MAX;
        let deep = limits(i64::MIN, None);
        let both = batch(deep, 0, Some(1 << 61), Some(1 << 62));
        assert_eq!(
            [1, 2, 3].map(|times| both.fits(times)),
            [true, false, false]
        );
        assert_eq!(up_to(3, both), 1);
        assert_eq!(up_to(3, batch(deep, 0, None, Some(1 << 62))), 1);
        assert_eq!(up_to(3, batch(deep, TOP, Some(1 << 62), None)), 1);
        let one_less = batch(deep, 0, Some((1 << 62) - 2), Some((1 << 62) - 1));
        assert_eq!(up_to(3, one_less), 2);
        for take in [None, Some(1)] {
            assert_eq!(up_to(3, batch(deep, 0, take, Some(TOP))), 1);
        }

        let room = |asked, had| Some(back(QuantityBound::Room, asked, had));
        let least = |asked, had| vec![back(QuantityBound::Minimum, asked, had)];
        let there = both.standing;
        let twice = |one: i64| one.multiplied(2);
        let judged = there.judge_put(twice(1 << 62), Some(1 << 62), Some(1 << 61));
        assert_eq!(judged, room(TOP, TOP));
        assert_eq!(there.judge_put(TOP.reckoned(), None, Some(1)), None);
        // What the put adds is more than the room as well.
        let near = standing(deep, TOP - 5, &[]);
        let judged = near.judge_put(twice(1 << 62), Some(1 << 62), Some(1 << 61));
        assert_eq!(judged, room(TOP, 5));
        let full = standing(deep, TOP, &[]);
        assert_eq!(
            full.judge_take(twice(1 << 62), None, Some(1 << 62)),
            least(TOP, TOP)
        );
        assert_eq!(full.judge_take(TOP.reckoned(), None, Some(1)), []);

        let lake = standing(limits(0.0, None), LARGEST, &[]);
        let much = 1e300.multiplied(1_000_000_000);
        let told = lake.judge_take(much, None, Some(1e300));
        assert_eq!(told, [back(QuantityBound::Minimum, LARGEST, LARGEST)]);
        assert_eq!(lake.judge_take(LARGEST, None, Some(1e300)), []);
        let empty = standing(limits(0.0, None), 0.0, &[]);
        let told = Some(back(QuantityBound::Room, LARGEST, LARGEST));
        for (take, one) in [(None, 1e300), (Some(1e9), 1e300)] {
            assert_eq!(empty.judge_put(much, take, Some(one)), told);
        }
        assert_eq!(empty.judge_put(LARGEST, None, Some(1e300)), None);
    }

    /// The net is refused for the take alone; what it is compared with here is
    /// what it comes to, and not the end of the range.
    #[test]
    fn a_take_past_the_range_leaves_too_little_where_all_of_the_range_is_there() {
        let sea = limits(-LARGEST, Some(LARGEST));
        let too_little = |take| leaves_too_little(&sea, Some(take), Some(1.0), None);
        let much = 1e300.multiplied(1_000_000_000);
        assert_eq!(too_little(much), Some(LeavesTooLittle::ForTheRead));
        assert_eq!(too_little(LARGEST), None);
        let till = limits(i64::MIN, Some(i64::MAX));
        let too_little = |take| leaves_too_little(&till, Some(take), Some(1), None);
        assert_eq!(too_little(1_i128 << 63), Some(LeavesTooLittle::ForTheRead));
        assert_eq!(too_little((1_i128 << 63) - 2), None);
        let survey = leaves_too_little(&till, Some(1_i128 << 64), None, Some(i64::MIN + 1));
        assert_eq!(survey, Some(LeavesTooLittle::ForTheSurvey(i64::MIN)));
    }

    /// A full place given back what is taken. The answer always fits.
    #[test]
    fn a_full_place_is_given_back_what_every_time_takes() {
        let vat = batch(limits(0.0, Some(2.1)), 2.1, Some(0.1), Some(0.1));
        assert!((1..=21).all(|times| vat.fits(times)) && !vat.fits(22));
        let most_of: Vec<_> = (1..=5).map(|limit| up_to(limit, vat)).collect();
        assert_eq!(most_of, [1, 2, 3, 4, 5]);
        assert_eq!(most(vat), 21, "all that is there");
        let of =
            |beside: AnyBatchAmounts| most_times(&[f64::batch(vat), beside], i64::MAX as u64, 1);
        let syrup = batch(limits(0.0, None), 0.7, Some(0.1), None);
        assert_eq!(of(f64::batch(syrup)), 7);
        let labels = batch(limits(0, None), 16, Some(1), None);
        assert_eq!(of(i64::batch(labels)), 16);
    }

    /// Two steps of an `f64` are left, and each time adds less than one. The
    /// answer always fits, and the least of the batch is tried where halving
    /// finds less.
    #[test]
    fn rounding_may_make_one_number_of_times_miss_and_a_larger_one_fit() {
        let there = limits(0.0, Some(0.900_000_000_000_000_2));
        let vat = batch(there, 0.9, Some(0.1), Some(0.100_000_000_000_000_06));
        let fits: Vec<_> = (4..=8).map(|times| vat.fits(times)).collect();
        assert_eq!(fits, [true, false, true, false, false]);
        assert!((1..4).all(|times| vat.fits(times)));
        let most_of: Vec<_> = (4..=8).map(|limit| up_to(limit, vat)).collect();
        assert_eq!(most_of, [4, 4, 4, 6, 6], "always halved the same way");
        let labels = i64::batch(batch(limits(0, None), 6, Some(1), None));
        let of = |least| most_times(&[labels, f64::batch(vat)], 6, least);
        assert_eq!(
            (of(1), of(6)),
            (4, 6),
            "6 would fit, and halving passes it by"
        );
        assert_eq!(of(5), 4, "5 times do not fit");
        let syrup = batch(limits(0.0, None), 0.301, Some(0.1), None);
        assert_eq!(most_times(&[f64::batch(vat), f64::batch(syrup)], 9, 1), 3);
    }

    /// Past 2^53 the division is some steps out, and those are not gone through
    /// one by one.
    #[test]
    fn it_takes_few_reckonings_whatever_the_number() {
        let takes = |number, take| batch(limits(0.0, None), number, Some(take), None);
        let puts = |room, put| batch(limits(0.0, Some(room)), 0.0, None, Some(put));
        let low = limits(-8_081_679_119_907_268.0, None);
        let surveyed = BatchAmountsAt {
            at_least: Some(-3_409_721_626_161_520.5),
            ..batch(low, 0.0, Some(0.000_776_196_898_258_947_8), None)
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
            (f64::batch(puts(7e16, 0.3)), 24),
            (f64::batch(puts(7e16, 0.7)), 24),
            (f64::batch(puts(9e16, 0.3)), 24),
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
            let fits = there.judge_take(2, Some(5), None).is_empty()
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

    const ABSOLUTE: &str = "absolute_tolerance";
    const RELATIVE: &str = "relative_tolerance";

    /// A number as the file writes it.
    trait Written: Quantity {
        const WORD: &'static str;

        fn read(value: Value) -> Self;
        fn written(self) -> Value;
        fn total_written(total: Self::Reckoned) -> Value;
        /// What a program could give for a number of this kind, `None` where
        /// the type admits no such value.
        fn offered(form: &str, value: Value) -> Option<Self>;
        /// `limits` with the tolerance `name` declared as `value`, `None` where
        /// the type admits none.
        fn tolerant(
            limits: QuantityLimits<Self>,
            name: &str,
            value: Value,
        ) -> Option<QuantityLimits<Self>>;
        /// `made` with the tolerance `name` stated as `value`, `None` where only a
        /// level in reals has such a step.
        fn stating(
            made: LevelBuilder<Self>,
            name: &str,
            value: Value,
        ) -> Option<LevelBuilder<Self>>;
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
        fn tolerant(
            _: QuantityLimits<Self>,
            _: &str,
            value: Value,
        ) -> Option<QuantityLimits<Self>> {
            assert!(value.is_i64() || f64::read(value).is_finite());
            None
        }

        fn stating(_: LevelBuilder<Self>, _: &str, _: Value) -> Option<LevelBuilder<Self>> {
            None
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
            name: &str,
            value: Value,
        ) -> Option<QuantityLimits<Self>> {
            match name {
                ABSOLUTE => limits.declare_absolute_tolerance(f64::read(value)),
                _ => limits.declare_relative_tolerance(f64::read(value)),
            }
            Some(limits)
        }

        fn stating(
            made: LevelBuilder<Self>,
            name: &str,
            value: Value,
        ) -> Option<LevelBuilder<Self>> {
            Some(match name {
                ABSOLUTE => made.absolute_tolerance(f64::read(value)),
                _ => made.relative_tolerance(f64::read(value)),
            })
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
        /// no such declaration.
        fn declared<Q: Written>(&mut self) -> Option<QuantityLimits<Q>> {
            let limits = QuantityLimits::declared(self.number("minimum"), self.some("capacity"));
            self.with_tolerances(limits)
        }

        /// `limits` with the two tolerances, each `null` or left out where a
        /// place declares none.
        fn with_tolerances<Q: Written>(
            &mut self,
            limits: QuantityLimits<Q>,
        ) -> Option<QuantityLimits<Q>> {
            let given = [ABSOLUTE, RELATIVE]
                .into_iter()
                .filter_map(|name| Some((name, self.0.remove(name)?)));
            let given: Vec<_> = given.filter(|(_, value)| !value.is_null()).collect();
            let mut given = given.into_iter();
            given.try_fold(limits, |limits, (name, value)| {
                Q::tolerant(limits, name, value)
            })
        }

        fn limits<Q: Written>(&mut self) -> QuantityLimits<Q> {
            let declared = self.declared::<Q>().expect("limits of its type");
            declared.settled().expect("limits a place may have")
        }

        /// The limits of a place known by its tolerances alone.
        fn of_tolerances<Q: Written>(&mut self) -> QuantityLimits<Q> {
            let limits = self.with_tolerances(QuantityLimits::declared(Q::ZERO, None));
            let limits = limits.expect("tolerances of its type");
            limits.settled().expect("tolerances a place may have")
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
            any: false,
        };
        fields.end();
        hold
    }

    fn some_written<Q: Written>(number: Option<Q>) -> Value {
        number.map_or(Value::Null, Q::written)
    }

    /// A reason as the file writes it.
    fn reason<Q: Written>((name, code): (&str, &str), asked: Q, had: Q) -> Value {
        let mut told = json!({"asked": asked.written(), "had": had.written()});
        told[name] = json!(code);
        told
    }

    fn held_back<Q: Written>(reasons: impl IntoIterator<Item = QuantityHeldBack<Q>>) -> Value {
        let told = reasons.into_iter().map(|held| {
            let by = match held.by {
                QuantityBound::Minimum => "minimum",
                QuantityBound::OwnRead => "own_read",
                QuantityBound::Read => "read",
                QuantityBound::Room => "room",
                QuantityBound::Present => "present",
                QuantityBound::AtLeast => "at_least",
                QuantityBound::Inhibitor => "inhibitor",
            };
            reason(("by", by), held.asked, held.had)
        });
        told.collect()
    }

    fn write<Q: Written>(outcome: Result<Q, Vec<QuantityRefusal<Q>>>) -> Value {
        let (number, refused) = match outcome {
            Ok(number) => (Some(number), Vec::new()),
            Err(refused) => (None, refused),
        };
        let told = refused.into_iter().map(|refusal| {
            let code = match refusal.reason {
                QuantityRefusalReason::WithinTolerance => "within_tolerance",
                QuantityRefusalReason::PlaceFull => "place_full",
                QuantityRefusalReason::BelowMinimum => "below_minimum",
                QuantityRefusalReason::AmountBeingRead => "amount_being_read",
            };
            reason(("reason", code), refusal.asked, refusal.had)
        });
        json!({"number": some_written(number), "refused": told.collect::<Value>()})
    }

    fn level<Q: Written>(level: Level<Q>) -> Value {
        json!({
            "amount": level.amount.written(),
            "out": level.out.written(),
            "coming": level.coming.written(),
            "minimum": level.minimum.written(),
            "capacity": some_written(level.capacity),
            "available": level.available.written(),
            "room": some_written(level.room),
            "reading": some_written(level.reading),
            ABSOLUTE: some_written(level.absolute_tolerance),
            RELATIVE: some_written(level.relative_tolerance),
        })
    }

    /// A level made by hand of the `figures` stated and no others: the level,
    /// or every reason it is refused for, in words. `None` where one of them does
    /// not compile: a tolerance in whole numbers
    /// (`tests/ui/fail_tolerance_on_a_level_in_whole_numbers.rs`).
    fn by_hand<Q: Written>(figures: Value) -> Option<Value> {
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
                ABSOLUTE | RELATIVE => Q::stating(made, &figure, value)?,
                _ => panic!("no figure of a level: {figure}"),
            };
        }
        Some(match made.build() {
            Ok(made) => json!({"level": level(made), "refused": []}),
            Err(refused) => {
                let words = refused.reasons.iter().map(ToString::to_string);
                json!({"level": null, "refused": words.collect::<Vec<_>>()})
            }
        })
    }

    /// An amount a firing moves, of a place of either kind.
    fn moved(value: Value) -> AmountMoved {
        let mut fields = Fields::of(value);
        let kind = fields.take("kind");
        let read = match kind.as_str().expect("a kind") {
            i64::WORD => AmountMoved::Whole(fields.of_tolerances(), fields.number("amount")),
            f64::WORD => AmountMoved::Real(fields.of_tolerances(), fields.number("amount")),
            other => panic!("no kind of number: {other}"),
        };
        fields.end();
        read
    }

    /// The answer to `question`, whose inputs are taken from `case`; `None`
    /// where what it asks does not compile.
    fn answer<Q: Written>(question: &str, case: &mut Fields) -> Option<Value> {
        Some(match question {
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
            "level_by_hand" => by_hand::<Q>(case.take("figures"))?,
            "take" => {
                let standing = case.place::<Q>().standing();
                held_back(standing.judge_take(
                    case.number::<Q>("asked").reckoned(),
                    case.some("own_read"),
                    None,
                ))
            }
            "put" => {
                let standing = case.place::<Q>().standing();
                // A fixed take and one that is named are judged alike.
                let (fixed, named) = (case.some("own_take"), case.some("named_take"));
                held_back(standing.judge_put(
                    case.number::<Q>("asked").reckoned(),
                    fixed.or(named),
                    None,
                ))
            }
            "read" => {
                let standing = case.place::<Q>().standing();
                held_back(standing.judge_read(case.number("asked")))
            }
            "survey" => {
                let standing = case.place::<Q>().standing();
                let (take, read) = (case.some("take"), case.some("read"));
                json!({
                    "hands": standing.surveyed(take, read).written(),
                    "held_back": held_back(standing.judge_survey(case.some("at_least"), take, read)),
                })
            }
            "inhibitor" => {
                let standing = case.place::<Q>().standing();
                held_back(standing.judge_inhibitor(case.number("asked")))
            }
            "as_much_as_fits" => {
                let places = case.list("places", |place| {
                    let mut at = Fields::of(place);
                    let read = NamedAmountAt::<Q> {
                        standing: at.place().standing(),
                        takes: at.flag("takes"),
                        puts: at.flag("puts"),
                        fixed_take: at.0.remove("fixed_take").map(Q::read),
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
                write(outcome)
            }
            "compare" => {
                let limits = case.of_tolerances::<Q>();
                let [first, second] = ["first", "second"].map(|name| case.number::<Q>(name));
                let (first, second) = (first.reckoned(), second.reckoned());
                // However many the comparison uses, their largest counts.
                let used = case.list("numbers", |number| Q::read(number).reckoned());
                let used = [used.into_iter().map(size).reduce(larger).expect("a number")];
                let [no_more, more] = [(first, second), (second, first)]
                    .map(|(first, second)| limits.no_more(first, second, used, None));
                json!({
                    "allowed": Q::within(limits.allowed(used)).written(),
                    "no_more": no_more,
                    "less": limits.less(first, second, used, None),
                    "same": no_more && more,
                })
            }
            "arc_limits" => {
                let limits = case.of_tolerances::<Q>();
                let (asked, least) = (case.number("asked"), case.number("at_least"));
                let passed = passed_limit(&limits, asked, least, case.some("at_most"));
                json!(passed.map(|passed| if passed.least { "at_least" } else { "at_most" }))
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
                let limits = case.of_tolerances::<Q>();
                let refused = fixed_amount_contradiction("Syrup", &limits, case.number("asked"));
                json!(refused.is_none())
            }
            "moves_nothing" => json!(moves_nothing(case.list("amounts", moved))),
            _ => panic!("no question of the arithmetic: {question}"),
        })
    }

    #[test]
    fn every_case_of_the_python_library_is_answered_alike_to_the_bit() {
        let file: Value =
            serde_json::from_str(include_str!("../tests/quantity_vectors.json")).unwrap();
        let mut file = Fields::of(file);
        assert!(file.take("seed").is_u64());
        let mut replayed = BTreeMap::<(String, String), usize>::new();
        let mut unlike = Vec::new();
        let mut does_not_compile = 0;
        for (at, case) in file.list("cases", |case| case).into_iter().enumerate() {
            let as_written = case.to_string();
            let mut case = Fields::of(case);
            // Only the cases worked by hand have a name.
            case.0.remove("name");
            let expected = case.take("answer");
            let question = case.take("question");
            let question = question.as_str().expect("a question");
            let kind = case.take("kind");
            let answered = match kind.as_str().expect("a kind") {
                i64::WORD => answer::<i64>(question, &mut case),
                f64::WORD => answer::<f64>(question, &mut case),
                other => panic!("no kind of number: {other}"),
            };
            case.end();
            let kind = kind.as_str().unwrap_or_default().to_owned();
            *replayed.entry((question.to_owned(), kind)).or_default() += 1;
            let Some(answered) = answered else {
                // What the type refuses here the Python library refuses in words.
                let refused = expected["refused"].as_array();
                assert!(refused.is_some_and(|refused| !refused.is_empty()));
                does_not_compile += 1;
                continue;
            };
            if answered != expected {
                unlike.push(format!("case {at}: {as_written}\n  answered {answered}"));
            }
        }
        file.end();
        assert!(unlike.is_empty(), "{}", unlike.join("\n"));

        // How many of each question, whole and real, the file is known to hold.
        let expected = [
            ("add", 7, 93),
            ("arc_limits", 3, 14),
            ("as_much_as_fits", 8, 51),
            ("compare", 3, 36),
            ("declaration", 8, 48),
            ("fail", 7, 21),
            ("fixed_amount", 1, 15),
            ("hold", 7, 14),
            ("inhibitor", 9, 52),
            ("land", 7, 141),
            ("level", 20, 59),
            ("level_by_hand", 56, 62),
            ("moves_nothing", 3, 18),
            ("number", 7, 11),
            ("put", 9, 107),
            ("read", 7, 46),
            ("remove", 10, 96),
            ("save", 7, 25),
            ("set", 9, 75),
            ("survey", 10, 48),
            ("take", 12, 65),
            ("text", 1, 18),
            ("times", 21, 85),
            ("total", 7, 14),
        ];
        let expected = expected.into_iter().flat_map(|(question, whole, real)| {
            [(i64::WORD, whole), (f64::WORD, real)]
                .map(|(kind, count)| ((question.to_owned(), kind.to_owned()), count))
        });
        assert_eq!(replayed, expected.collect());
        assert_eq!(replayed.values().sum::<usize>(), 1453);
        assert_eq!(does_not_compile, 1);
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
        /// Numbers to a million either way: small ones, and for a real tenths,
        /// where rounding shows most, beside any.
        fn near() -> BoxedStrategy<Self>;
        /// Numbers over the whole range, its ends among them.
        fn wide() -> BoxedStrategy<Self>;
        /// Its size, the end of the range where that would pass it.
        fn size(self) -> Self;
        /// `quarters` quarters of it.
        fn part(self, quarters: u8) -> Self;
        /// The next whole number up, or for a real one more than it by more than
        /// any comparison with numbers no larger than `largest` allows.
        fn clearly_more(self, largest: Self) -> Self;
        /// Whether `landed` is `limit`, or for a real no more than one
        /// rounding step at the largest of `figures` away.
        fn is_at(landed: Self, limit: Self, figures: [Self; 3]) -> bool;

        /// Amounts, 0 or more, to a million.
        fn amount() -> BoxedStrategy<Self> {
            Self::near().prop_map(Self::size).boxed()
        }
    }

    impl Drawn for i64 {
        fn near() -> BoxedStrategy<Self> {
            prop_oneof![-30_i64..=30, -1_000_000_i64..=1_000_000].boxed()
        }

        fn wide() -> BoxedStrategy<Self> {
            prop_oneof![any::<i64>(), Just(i64::MIN), Just(i64::MAX), Self::near()].boxed()
        }

        fn size(self) -> Self {
            self.saturating_abs()
        }

        fn clearly_more(self, _: Self) -> Self {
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

        fn clearly_more(self, largest: Self) -> Self {
            (self + 4e-9 * self.abs().max(largest.abs())).next_up()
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
                // Too narrow for the tolerances of a real place, it has no capacity.
                let limits = QuantityLimits::declared(minimum, bounded.then_some(capacity));
                let open = QuantityLimits::declared(minimum, None);
                let limits = limits.settled().or(open.settled());
                (limits.unwrap(), number)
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
                prop_assert_eq!(
                    standing.judge_take(available.reckoned(), None, None),
                    vec![]
                );
                let more = available.clearly_more(larger(number.size(), limits.minimum.size()));
                prop_assert_eq!(standing.judge_take(more.reckoned(), None, None).len(), 1);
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
                prop_assert_eq!(standing.judge_put(room.reckoned(), None, None), None);
                let more = room.clearly_more(larger(number.size(), capacity.size()));
                prop_assert!(standing.judge_put(more.reckoned(), None, None).is_some());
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
                        fixed_take: None,
                    });
                let fits = as_much_as_fits(&places, Q::ZERO, most).unwrap().unwrap();
                let judged = |amount: Q| {
                    let amount = amount.reckoned();
                    source.judge_take(amount, None, None).is_empty()
                        && target.judge_put(amount, None, None).is_none()
                };
                prop_assert!(judged(fits));
                let bound = smaller(source.available(), target.room());
                let bound = most.map_or(bound, |most| smaller(bound, most));
                if too_small(source.number, -bound.reckoned())
                    || too_small(target.number, bound.reckoned())
                {
                    prop_assert_eq!(fits, Q::ZERO);
                    return Ok(());
                }
                let figures = [source, target].map(|at| {
                    let numbers = [at.amount, at.out, at.coming, or_zero(at.limits.capacity)];
                    let numbers = largest(numbers);
                    larger(Q::within(numbers), at.limits.minimum.size())
                });
                let more = fits.clearly_more(larger(figures[0], figures[1]));
                prop_assert!(most == Some(fits) || !judged(more));
                prop_assert!(most.is_none_or(|most| fits <= most));
                prop_assert_eq!(
                    as_much_as_fits(&places, more, None).unwrap().is_some(),
                    judged(more)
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
                            let fits = take.is_none_or(|take| {
                                standing.judge_take(take.reckoned(), read, None).is_empty()
                            }) && put.is_none_or(|put| {
                                left.judge_put(put.reckoned(), None, None).is_none()
                            }) && read
                                .is_none_or(|read| standing.judge_read(read).is_none());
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
                                let ends = [Some(limits.minimum), limits.capacity];
                                prop_assert!(after == value || ends.contains(&Some(after)));
                                number = after;
                                kept = exact(after);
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

    // ----- the difference allowed -----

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

    /// One step of an `f64` as large as `real`.
    fn a_step(real: f64) -> f64 {
        real.abs().next_up() - real.abs()
    }

    /// Limits with both tolerances, where a place may have them.
    fn tolerant(
        minimum: f64,
        capacity: Option<f64>,
        [absolute, relative]: [f64; 2],
    ) -> Result<QuantityLimits<f64>, QuantityContradiction<f64>> {
        let mut declared = QuantityLimits::declared(minimum, capacity);
        declared.declare_absolute_tolerance(absolute);
        declared.declare_relative_tolerance(relative);
        declared.settled()
    }

    /// Of tolerances about the largest the limits allow, and numbers about half
    /// way between them.
    #[test]
    fn no_number_is_the_same_amount_as_both_limits() {
        let real = || prop_oneof![f64::near(), f64::wide()];
        let height = prop_oneof![f64::near(), f64::wide(), Just(5e-324), Just(1e-323)];
        let relative = prop::sample::select(vec![1e-9, 1e-6, 0.1, 0.4]);
        let near = (0.0..1.1, -4_i32..=2, -4_i32..=4);
        let drawn = (real(), height.prop_map(f64::abs), relative, near);
        hold(drawn, |(minimum, height, relative, (part, more, aside))| {
            let capacity = (minimum + height).min(f64::MAX);
            let apart = capacity - minimum;
            let share = relative * minimum.abs().max(capacity.abs());
            let absolute = stepped((apart / 2.0 - share).clamp(0.0, 1e308) * part, more);
            let absolute = absolute.max(0.0);
            let Ok(limits) = tolerant(minimum, Some(capacity), [absolute, relative]) else {
                let too_much = 2.0 * (absolute + share) >= apart;
                prop_assert!(too_much && apart > 0.0, "{minimum} {capacity} {absolute}");
                return Ok(());
            };
            prop_assert!(apart == 0.0 || absolute + share < apart / 2.0);
            let middle = stepped(minimum / 2.0 + capacity / 2.0, aside);
            let same = [minimum, capacity].map(|limit| {
                let allowed = limits.allowed([middle, limit]);
                (middle - limit).abs() <= allowed
            });
            prop_assert!(apart == 0.0 || same != [true, true]);
            Ok(())
        });
    }

    /// A real place of an odd size, the number it keeps and what other firings
    /// hold there.
    #[derive(Debug, Clone)]
    struct Tank {
        limits: QuantityLimits<f64>,
        number: f64,
        held: Vec<QuantityHold<f64>>,
    }

    impl Tank {
        fn standing(&self) -> QuantityStanding<f64> {
            QuantityStanding::new(self.limits, self.number, &self.held)
        }

        fn capacity(&self) -> f64 {
            self.limits.capacity.expect("one")
        }

        fn absolute(&self) -> f64 {
            self.limits.absolute_tolerance().expect("one")
        }

        /// The largest of its numbers and of those `asked`.
        fn largest(&self, asked: &[f64]) -> f64 {
            let own = [self.number, self.limits.minimum, self.capacity()];
            let coming = self.held.iter().map(|hold| hold.coming);
            let all = own.into_iter().chain(coming).chain(asked.iter().copied());
            all.map(f64::abs).fold(0.0, f64::max)
        }

        /// The most that any comparison there, of the amounts `asked`, allows,
        /// and more than every rounding of one act.
        fn allowed(&self, asked: &[f64]) -> (f64, f64) {
            let largest = self.largest(asked);
            let relative = self.limits.relative_tolerance().expect("one");
            (self.absolute() + relative * largest, 16.0 * a_step(largest))
        }

        /// The number once a firing that takes `take` and puts `put` has landed,
        /// `None` where it does not fit.
        fn moved(&self, take: Option<f64>, put: Option<f64>) -> Option<f64> {
            let there = self.standing();
            let takes = take.is_none_or(|take| there.judge_take(take, None, None).is_empty());
            let puts = put.is_none_or(|put| there.judge_put(put, take, None).is_none());
            let hold = QuantityHold::of_firing(take, put, None);
            (takes && puts).then(|| self.limits.landed(self.number, &hold, put))
        }
    }

    /// A place from a millionth of a millionth to a million million, full, at
    /// its minimum or between them, with nothing held there, room kept, or an
    /// amount being read.
    fn tank() -> impl Strategy<Value = Tank> {
        let least = prop::sample::select(vec![0.0, 0.0, 0.5, 0.99, -1.0]);
        let part = || prop_oneof![Just(0.0), Just(1.0), 0.0..=1.0];
        let tolerances = (
            prop::sample::select(vec![0.0, 0.0, 1e-6, 0.01, 0.25]),
            prop::sample::select(vec![1e-9, 1e-9, 1e-6]),
        );
        let held = (0_u8..4, 0.0..=1.0);
        (-12.0..12.0, least, part(), tolerances, held).prop_map(
            |(power, least, part, (absolute, relative), (holds, some))| {
                let capacity = 10_f64.powf(power);
                let minimum = least * capacity;
                let span = capacity - minimum;
                let number = (minimum + part * span).min(capacity);
                let number = if part == 1.0 { capacity } else { number };
                let limits = tolerant(minimum, Some(capacity), [absolute * span, relative]);
                let held = match holds {
                    0 => Some((Some(some * (capacity - number)), None)),
                    1 => Some((None, Some(f64::max(some * number, 0.0)))),
                    _ => None,
                };
                let held = held.map(|(put, read)| QuantityHold::of_firing(None, put, read));
                Tank {
                    limits: limits.expect("limits a place may have"),
                    number,
                    held: held.into_iter().collect(),
                }
            },
        )
    }

    /// How an amount is sized at a [`Tank`]: a part of the place, or of the
    /// difference allowed, or of one step of an `f64` there.
    #[derive(Debug, Clone, Copy)]
    enum Size {
        Place(f64),
        Allowed(f64),
        Step(f64),
    }

    fn size_of_an_amount() -> impl Strategy<Value = Size> {
        let about = vec![0.5, 0.999, 1.0, 1.000_000_04, 1.000_000_1, 1.001, 1.5, 2.0];
        prop_oneof![
            (-13.0..0.0).prop_map(|power| Size::Place(10_f64.powf(power))),
            prop::sample::select(vec![0.1, 0.25, 1.0 / 3.0, 0.5]).prop_map(Size::Place),
            prop::sample::select(about).prop_map(Size::Allowed),
            prop::sample::select(vec![0.25, 0.5, 0.75, 1.0, 3.0]).prop_map(Size::Step),
        ]
    }

    impl Size {
        fn at(self, tank: &Tank) -> f64 {
            match self {
                Size::Place(part) => part * tank.largest(&[]),
                Size::Allowed(part) => part * tank.allowed(&[]).0,
                Size::Step(part) => part * a_step(tank.largest(&[])),
            }
        }

        /// The same, above the absolute tolerance.
        fn that_moves(self, tank: &Tank) -> f64 {
            let (amount, least) = (self.at(tank), tank.absolute());
            if amount > least {
                amount
            } else {
                (least + amount).next_up()
            }
        }
    }

    /// By a firing and from outside alike, until it no longer fits.
    #[test]
    fn an_amount_moved_one_way_moves_the_number_each_time_and_no_more_goes_than_there_was() {
        let drawn = (tank(), size_of_an_amount(), any::<bool>());
        hold(drawn, |(mut tank, size, adds)| {
            let (amount, limits) = (size.that_moves(&tank), tank.limits);
            let there = tank.standing();
            let bound = if adds {
                there.room()
            } else {
                there.available()
            };
            for done in 1..=12 {
                let (write, number) = if adds {
                    let write = limits.added(tank.number, &tank.held, amount);
                    (write, tank.moved(None, Some(amount)))
                } else {
                    let write = limits.removed(tank.number, &tank.held, amount);
                    (write, tank.moved(Some(amount), None))
                };
                prop_assert_eq!(write.ok(), number);
                let Some(number) = number else { break };
                let change = number - tank.number;
                let change = if adds { change } else { -change };
                let (allowed, step) = tank.allowed(&[amount]);
                prop_assert!((change - amount).abs() <= allowed + step);
                prop_assert!(change > 0.0, "the number stands still");
                prop_assert!(number >= limits.minimum && number <= tank.capacity());
                let done = f64::from(done);
                prop_assert!(done * amount <= bound + allowed + done * step);
                tank.number = number;
            }
            Ok(())
        });
    }

    /// And by nothing where the two are equal. However often it fires, the
    /// number is moved onto the limit it nears once, and that is all.
    #[test]
    fn what_a_firing_takes_and_puts_back_changes_the_number_by_the_difference() {
        let apart = (
            size_of_an_amount(),
            prop::sample::select(vec![-1.0, 0.0, 1.0, 1.0]),
        );
        hold(
            (tank(), size_of_an_amount(), apart),
            |(mut tank, size, (apart, sign))| {
                let (take, first) = (size.that_moves(&tank), tank.number);
                let put = (take + sign * apart.at(&tank)).max(take / 2.0);
                for done in 1..=12 {
                    let Some(number) = tank.moved(Some(take), Some(put)) else {
                        break;
                    };
                    prop_assert!(number >= tank.limits.minimum && number <= tank.capacity());
                    let (allowed, step) = tank.allowed(&[take, put]);
                    let strays = number - tank.number - (put - take);
                    prop_assert!(strays.abs() <= allowed + step);
                    let done = f64::from(done);
                    let gone = number - first - done * (put - take);
                    prop_assert!(gone.abs() <= 2.0 * allowed + done * step);
                    prop_assert!(take != put || number == first);
                    tank.number = number;
                }
                Ok(())
            },
        );
    }

    /// The rule of a put beside a take written out, held to every one that a
    /// binding function could give: any that is no more than the room it is told
    /// fits, and one that is more fits by what it adds beyond the take alone. "As
    /// much as fits" is never held back, whatever other firings hold.
    #[test]
    fn a_put_of_the_room_it_is_told_is_never_held_back() {
        let beyond = prop_oneof![
            (0_i32..=2).prop_map(|steps| Size::Step(f64::from(steps))),
            size_of_an_amount(),
        ];
        let others = (0.0..0.5, any::<bool>());
        let part = prop::sample::select(vec![1.0, 1.0, 0.999, 0.5, 0.1]);
        let drawn = (
            tank(),
            size_of_an_amount(),
            others,
            (part, beyond, 0_i32..=12),
        );
        hold(
            drawn,
            |(mut tank, size, (some, takes), (part, beyond, steps))| {
                let take = size.that_moves(&tank);
                let out = f64::max(some * tank.number, 0.0);
                let put = (!takes).then(|| tank.capacity() - tank.number + out);
                tank.held
                    .push(QuantityHold::of_firing(Some(out), put, None));
                let there = tank.standing();
                if !there.judge_take(take, None, None).is_empty() {
                    return Ok(());
                }
                let told = there.as_own_arcs_leave(Some(take), None, None).room();
                prop_assert_eq!(there.judge_put(told * part, Some(take), None), None);
                let more = told + beyond.at(&tank);
                if more > told {
                    let adds = more - take;
                    let number = tank.number;
                    let used = [
                        more,
                        take,
                        there.amount,
                        there.out,
                        there.coming,
                        tank.capacity(),
                    ];
                    let used = used.map(f64::abs).into_iter().fold(0.0, f64::max);
                    let relative = tank.limits.relative_tolerance().expect("one");
                    let allowed = tank.absolute() + relative * used;
                    let close = adds > allowed && adds - there.room() <= allowed;
                    let fits =
                        adds <= 0.0 || number + adds != number && (adds <= there.room() || close);
                    let judged = there.judge_put(more, Some(take), None).is_none();
                    prop_assert_eq!(judged, fits);
                }
                let beside = NamedAmountAt {
                    standing: there,
                    takes: false,
                    puts: true,
                    fixed_take: Some(take),
                };
                let holds = stepped(take, steps);
                let well = QuantityLimits::declared(0.0, None);
                let well = NamedAmountAt {
                    standing: QuantityStanding::new(well, holds, &[]),
                    takes: true,
                    puts: false,
                    fixed_take: None,
                };
                for places in [&[beside][..], &[beside, well][..]] {
                    let much = as_much_as_fits(places, 0.0, None).unwrap().unwrap();
                    prop_assert!(much >= take.min(holds));
                    prop_assert_eq!(there.judge_put(much, Some(take), None), None);
                }
                // Alone, where the others keep all the room, or leave the minimum.
                let filled = NamedAmountAt {
                    fixed_take: None,
                    ..beside
                };
                let kept = QuantityLimits {
                    minimum: tank.capacity() - out,
                    capacity: None,
                    ..tank.limits
                };
                let others = [QuantityHold::of_firing(Some(out), None, None)];
                let drained = NamedAmountAt {
                    standing: QuantityStanding::new(kept, tank.capacity(), &others),
                    ..well
                };
                let fits = |place| as_much_as_fits(&[place], 0.0, None).unwrap().unwrap();
                prop_assert_eq!(there.judge_put(fits(filled), None, None), None);
                let much = fits(drained);
                prop_assert_eq!(drained.standing.judge_take(much, None, None), vec![]);
                Ok(())
            },
        );
    }

    /// And then for that alone; so is a fixed amount of an arc, and a firing of
    /// such an amount moves nothing.
    #[test]
    fn an_amount_is_refused_as_nothing_up_to_the_absolute_tolerance_and_never_above_it() {
        let part = prop::sample::select(vec![0.5, 1.0, 1.0, 1.0, 2.0]);
        hold((tank(), part, -3_i32..=3), |(tank, part, steps)| {
            let (limits, tolerance) = (tank.limits, tank.absolute());
            let amount = stepped(part * tolerance, steps);
            if amount <= 0.0 {
                return Ok(());
            }
            let nothing = amount <= tolerance;
            for (outcome, change) in [
                (limits.added(tank.number, &tank.held, amount), amount),
                (limits.removed(tank.number, &tank.held, amount), -amount),
            ] {
                let refused = outcome.err().unwrap_or_default();
                let told: Vec<_> = refused.iter().map(|refused| refused.reason).collect();
                let alone = told == [QuantityRefusalReason::WithinTolerance];
                let among = told.contains(&QuantityRefusalReason::WithinTolerance);
                let small = tank.number + change == tank.number;
                prop_assert_eq!((alone, among), (nothing || small, nothing || small));
            }
            let refused = fixed_amount_contradiction("Syrup", &limits, amount);
            prop_assert_eq!(refused.is_some(), nothing);
            let moved = [amount, 0.0].map(|amount| AmountMoved::Real(limits, amount));
            prop_assert_eq!(moves_nothing(moved), nothing);
            Ok(())
        });
    }

    /// The most times fits and one more does not; no more goes than there is,
    /// but for the difference allowed, and never a whole time more.
    #[test]
    fn the_times_of_a_batch_are_the_most_that_fit() {
        let drawn = (tank(), size_of_an_amount(), any::<bool>());
        hold(drawn, |(tank, size, takes)| {
            let (one, standing) = (size.that_moves(&tank), tank.standing());
            let place = BatchAmountsAt {
                standing,
                take: takes.then_some(one),
                put: (!takes).then_some(one),
                read: None,
                at_least: None,
            };
            let most = |limit| most_times(&[f64::batch(place)], limit, 1);
            const LIMIT: u64 = 1_000_000_000_000_000;
            let times = most(LIMIT);
            prop_assert!(times == 0 || place.fits(times));
            prop_assert!(times == LIMIT || !place.fits(times + 1));
            prop_assert_eq!(most(times.min(3)), times.min(3));
            let bound = if takes {
                standing.available()
            } else {
                standing.room()
            };
            let whole = times as f64 * one;
            let (allowed, step) = tank.allowed(&[whole]);
            let over = whole - bound;
            prop_assert!(over <= allowed + step && over < one);
            let least = tank.absolute()
                + tank.limits.relative_tolerance().expect("one") * tank.number.abs();
            prop_assert!(
                over <= step || one > least,
                "a small one fits exactly or not at all"
            );
            Ok(())
        });
    }
}
