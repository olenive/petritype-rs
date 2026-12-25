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
//! `tests/quantity_vectors.json`, written by the Python library, holds
//! questions with its answers, and the tests below replay every one.

// Judging, landings and writes are not called yet: the piece that calls the
// last of them removes this one attribute.
#![cfg_attr(
    not(test),
    expect(dead_code, reason = "no arc on a quantitative place is built yet")
)]

use std::fmt;
use std::ops::{Add, Sub};

use crate::binding_function::Level;
use crate::quantity_place::{AnyQuantity, LimitNumber, QuantityKind, QuantityPlace};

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

    /// This number in writing: a whole number's digits, and a real as
    /// Python's `repr` writes it, the fewest digits that read back as the
    /// same `f64`.
    fn text(self) -> String;

    /// `place`, its type set aside, as a net keeps it.
    fn kept(place: QuantityPlace<Self>) -> AnyQuantity;

    /// The place of this type that `any` is, `None` for one of the other.
    fn of(any: &AnyQuantity) -> Option<&QuantityPlace<Self>>;

    /// [`of`](Self::of), to change it.
    fn of_mut(any: &mut AnyQuantity) -> Option<&mut QuantityPlace<Self>>;
}

/// The three functions of [`QuantitySealed`] that tell the types apart.
macro_rules! told_apart {
    ($own:ident, $other:ident) => {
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

    fn text(self) -> String {
        self.to_string()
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

    told_apart!(Real, Whole);
}

/// A real as Python's `repr` writes it ([`QuantitySealed::text`]). Hidden:
/// for the drawings.
#[doc(hidden)]
pub fn text_of_a_real(real: f64) -> String {
    real.text()
}

/// `whole` as a real, for which a whole number serves where an `f64` holds
/// it exactly; `None` where none does.
pub(crate) fn real_from_whole(whole: i64) -> Option<f64> {
    let real = whole as f64;
    // Compared as `i128`: 2^63, the nearest to `i64::MAX`, is past an `i64`.
    (real as i128 == i128::from(whole)).then_some(real)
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

// ----- a place's declaration ------------------------------------------------------

/// What bounds the number of a quantitative place, as the place declares it:
/// its minimum, which may be below 0, and its capacity, `None` where it
/// declares none. The minimum is no more than the capacity, which may then
/// be 0 or below. The numbers declared are compared with each other exactly.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct QuantityLimits<Q> {
    minimum: Q,
    capacity: Option<Q>,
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
    fn top(&self) -> Q {
        self.capacity.unwrap_or(Q::HIGHEST)
    }

    /// `number`, a sum that ends at the place's number, within the place's
    /// limits: what rounding alone would carry past a limit is at the limit.
    /// It is lifted to the minimum only where an amount was `taken_from` the
    /// place, since a place may stand below its minimum.
    fn at_rest(&self, number: Q::Reckoned, taken_from: bool) -> Q {
        let capped = smaller(Q::within(number), self.top());
        if taken_from {
            larger(capped, self.minimum)
        } else {
            capped
        }
    }

    /// The number once the firing of `hold` lands and gives `put` there:
    /// less its take and then plus the put. What it took before a set is no
    /// longer in the number, so it only adds its put.
    pub(crate) fn landed(&self, number: Q, hold: &QuantityHold<Q>, put: Option<Q>) -> Q {
        let take = if hold.before_set { Q::ZERO } else { hold.take };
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
        let taken = holds
            .into_iter()
            .filter(|hold| hold.before_set)
            .map(|hold| hold.take);
        self.at_rest(number.reckoned() + total(taken), false)
    }

    /// The number after `amount` is added from outside: `PlaceFull` where it
    /// is more than the room.
    pub(crate) fn added<'a>(
        &self,
        number: Q,
        holds: impl IntoIterator<Item = &'a QuantityHold<Q>> + Clone,
        amount: Q,
    ) -> Result<Q, Vec<QuantityRefusal<Q>>>
    where
        Q: 'a,
    {
        let had = QuantityStanding::new(*self, number, holds).room();
        if amount > had {
            return Err(vec![QuantityRefusal {
                reason: QuantityRefusalReason::PlaceFull,
                asked: amount,
                had,
            }]);
        }
        Ok(self.at_rest(number.reckoned() + amount.reckoned(), false))
    }

    /// The number after `amount` is removed from outside: `BelowMinimum`
    /// where it is more than what is present above the minimum, and
    /// `AmountBeingRead` where it is more than what is present above the
    /// most that is being read.
    pub(crate) fn removed<'a>(
        &self,
        number: Q,
        holds: impl IntoIterator<Item = &'a QuantityHold<Q>> + Clone,
        amount: Q,
    ) -> Result<Q, Vec<QuantityRefusal<Q>>>
    where
        Q: 'a,
    {
        let standing = QuantityStanding::new(*self, number, holds);
        let refused: Vec<_> = [
            (QuantityRefusalReason::BelowMinimum, Some(self.minimum)),
            (QuantityRefusalReason::AmountBeingRead, standing.reading),
        ]
        .into_iter()
        .filter_map(|(reason, floor)| {
            let had = standing.above(floor?);
            (amount > had).then_some(QuantityRefusal {
                reason,
                asked: amount,
                had,
            })
        })
        .collect();
        if !refused.is_empty() {
            return Err(refused);
        }
        Ok(self.at_rest(number.reckoned() - amount.reckoned(), true))
    }

    /// The number after what is present is set to `value` from outside, what
    /// firings had taken staying out beside it
    /// ([`QuantityHold::as_a_set_leaves`]). `PlaceFull` where `value`, plus
    /// what is out, plus what is coming, added in that order, passes the
    /// capacity: that sum was asked. `BelowMinimum` where `value` is less
    /// than is present and less than the minimum. `AmountBeingRead` while
    /// any firing reads the place.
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
        if in_all > self.top().reckoned() {
            refused.push(QuantityRefusal {
                reason: QuantityRefusalReason::PlaceFull,
                asked: Q::within(in_all),
                had: self.top(),
            });
        }
        if value.reckoned() < standing.amount && value < self.minimum {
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
            Ok(value)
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
}

/// Judges an amount against what stands at its place. Every amount is judged
/// against every limit and never adjusted, and is compared with the figure
/// handed, so an answer of exactly that figure fits. Each function answers
/// why the amount does not fit, nothing where it fits.
impl<Q: Quantity> QuantityStanding<Q> {
    /// Judges a take of `asked`, fixed or named, by what stands before any
    /// arc of its own firing, which reads `own_read` there. It fits where it
    /// is no more than what is available, that read counted. Where it does
    /// not, each of the minimum, its own read and the others' reads that it
    /// would break is told, in that order, with what is present above that
    /// one: the smallest of them is what is available.
    pub(crate) fn judge_take(&self, asked: Q, own_read: Option<Q>) -> Vec<QuantityHeldBack<Q>> {
        [
            (QuantityBound::Minimum, Some(self.limits.minimum)),
            (QuantityBound::OwnRead, own_read),
            (QuantityBound::Read, self.reading),
        ]
        .into_iter()
        .filter_map(|(by, floor)| {
            let had = self.above(floor?);
            (asked > had).then_some(QuantityHeldBack { by, asked, had })
        })
        .collect()
    }

    /// Judges a put of `asked`, fixed, named or the most left to the
    /// transition function, by what stands once its firing's own fixed take
    /// there has left and before the put itself is counted
    /// ([`as_own_arcs_leave`](Self::as_own_arcs_leave) with the take alone).
    /// It fits where, less `named_take`, a named take of the firing there,
    /// it is no more than the room.
    pub(crate) fn judge_put(&self, asked: Q, named_take: Option<Q>) -> Option<QuantityHeldBack<Q>> {
        let asked = Q::within(asked.reckoned() - or_zero(named_take));
        let had = self.room();
        (asked > had).then_some(QuantityHeldBack {
            by: QuantityBound::Room,
            asked,
            had,
        })
    }

    /// Judges a read of `asked`: it fits where it is no more than what is
    /// present, whatever the minimum. What its firing takes there as well is
    /// judged with it by [`judge_take`](Self::judge_take).
    pub(crate) fn judge_read(&self, asked: Q) -> Option<QuantityHeldBack<Q>> {
        let had = Q::within(self.amount);
        (asked > had).then_some(QuantityHeldBack {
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
    /// none never holds its transition back, a number below 0 included.
    pub(crate) fn judge_survey(
        &self,
        at_least: Option<Q>,
        take: Option<Q>,
        read: Option<Q>,
    ) -> Option<QuantityHeldBack<Q>> {
        let asked = at_least?;
        let had = self.surveyed(take, read);
        (asked > had).then_some(QuantityHeldBack {
            by: QuantityBound::AtLeast,
            asked,
            had,
        })
    }

    /// Judges an inhibitor arc by what stands before the firing: it enables
    /// only while less than `asked` is present. What is out is not counted;
    /// what is read or would be taken is.
    pub(crate) fn judge_inhibitor(&self, asked: Q) -> Option<QuantityHeldBack<Q>> {
        let had = Q::within(self.amount);
        (had >= asked).then_some(QuantityHeldBack {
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
/// can move, where that is below its `least`. A fixed put beside a named
/// take may still not fit, and is judged as every amount is.
pub(crate) fn as_much_as_fits<Q: Quantity>(
    places: &[NamedAmountAt<Q>],
    least: Q,
    most: Option<Q>,
) -> Result<Option<Q>, QuantityContradiction<Q>> {
    check_as_much_as_fits(places, least, most)?;
    let bounds = most
        .into_iter()
        .chain(places.iter().filter_map(NamedAmountAt::bound));
    Ok(bounds.reduce(smaller).filter(|&fits| fits >= least))
}

// ----- writes from outside --------------------------------------------------------

/// Why a write from outside is refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuantityRefusalReason {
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
        assert_eq!(there.contradiction(), None);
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
        QuantityHeldBack { by, asked, had }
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
            Some(back(QuantityBound::Room, 0.200_000_000_000_000_04, 0.2))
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
            .map(|(reason, asked, had)| QuantityRefusal { reason, asked, had })
            .to_vec())
    }

    use QuantityRefusalReason::{AmountBeingRead, BelowMinimum, PlaceFull};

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
            refused([(PlaceFull, 0.600_000_000_000_000_1, 0.6)])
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
/// and its text. What a case holds and this reader does not expect fails.
#[cfg(all(test, feature = "serde"))]
mod vectors {
    use std::collections::BTreeMap;

    use serde_json::{Map, Value, json};

    use super::*;

    /// A number as the file writes it.
    trait Written: Quantity {
        const WORD: &'static str;

        fn read(value: Value) -> Self;
        fn written(self) -> Value;
        fn total_written(total: Self::Reckoned) -> Value;
        /// What a program could give for a number of this kind, `None` where
        /// the type admits no such value.
        fn offered(form: &str, value: Value) -> Option<Self>;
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

        fn limits<Q: Written>(&mut self) -> QuantityLimits<Q> {
            QuantityLimits::declared(self.number("minimum"), self.some("capacity"))
                .settled()
                .expect("limits a place may have")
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

    fn held_back<Q: Written>(reasons: impl IntoIterator<Item = QuantityHeldBack<Q>>) -> Value {
        let told = reasons
            .into_iter()
            .map(|QuantityHeldBack { by, asked, had }| {
                let by = match by {
                    QuantityBound::Minimum => "minimum",
                    QuantityBound::OwnRead => "own_read",
                    QuantityBound::Read => "read",
                    QuantityBound::Room => "room",
                    QuantityBound::Present => "present",
                    QuantityBound::AtLeast => "at_least",
                    QuantityBound::Inhibitor => "inhibitor",
                };
                json!({"by": by, "asked": asked.written(), "had": had.written()})
            });
        told.collect()
    }

    fn write<Q: Written>(outcome: Result<Q, Vec<QuantityRefusal<Q>>>) -> Value {
        let (number, refused) = match outcome {
            Ok(number) => (Some(number), Vec::new()),
            Err(refused) => (None, refused),
        };
        let told = refused.into_iter().map(|refusal| {
            let QuantityRefusal { reason, asked, had } = refusal;
            let reason = match reason {
                QuantityRefusalReason::PlaceFull => "place_full",
                QuantityRefusalReason::BelowMinimum => "below_minimum",
                QuantityRefusalReason::AmountBeingRead => "amount_being_read",
            };
            json!({"reason": reason, "asked": asked.written(), "had": had.written()})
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
        })
    }

    /// The answer to `question`, whose inputs are taken from `case`.
    fn answer<Q: Written>(question: &str, case: &mut Fields) -> Value {
        match question {
            "number" => {
                let mut offered = Fields::of(case.take("offered")).0.into_iter();
                let (form, value) = offered.next().expect("something offered");
                assert!(offered.next().is_none(), "more than one offered");
                some_written(Q::offered(&form, value).and_then(Q::settled))
            }
            "declaration" => {
                let amount = case.number("amount");
                let limits =
                    QuantityLimits::<Q>::declared(case.number("minimum"), case.some("capacity"));
                json!(limits.contradictions(amount).is_empty())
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
            "take" => {
                let standing = case.place::<Q>().standing();
                held_back(standing.judge_take(case.number("asked"), case.some("own_read")))
            }
            "put" => {
                let standing = case.place::<Q>().standing();
                let left = standing.as_own_arcs_leave(case.some("own_take"), None, None);
                held_back(left.judge_put(case.number("asked"), case.some("named_take")))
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
                write(match question {
                    "add" => limits.added(*number, holds, asked),
                    "remove" => limits.removed(*number, holds, asked),
                    _ => limits.set_to(*number, holds, asked),
                })
            }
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
            ("add", 7, 15),
            ("as_much_as_fits", 7, 16),
            ("declaration", 5, 1),
            ("fail", 7, 15),
            ("hold", 7, 14),
            ("inhibitor", 9, 15),
            ("land", 7, 22),
            ("level", 18, 38),
            ("number", 7, 11),
            ("put", 8, 18),
            ("read", 7, 14),
            ("remove", 9, 15),
            ("save", 7, 15),
            ("set", 9, 20),
            ("survey", 10, 14),
            ("take", 12, 14),
            ("text", 1, 14),
            ("total", 7, 14),
        ];
        let expected = expected.into_iter().flat_map(|(question, whole, real)| {
            [(i64::WORD, whole), (f64::WORD, real)]
                .map(|(kind, count)| ((question.to_owned(), kind.to_owned()), count))
        });
        assert_eq!(replayed, expected.collect());
        assert_eq!(replayed.values().sum::<usize>(), 429);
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
                                prop_assert_eq!(left.level().contradiction(), None);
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
                    prop_assert_eq!(level.contradiction(), None);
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
}
