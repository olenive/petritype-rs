//! The quantitative place itself: what a place that holds one number in
//! place of tokens declares and keeps, and how its level is read. The
//! arithmetic is in [`quantity`](crate::quantity).

use std::any::TypeId;
use std::borrow::Borrow;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::{OnceLock, PoisonError, RwLock, RwLockReadGuard};

use crate::amount_writes::AmountAct;
use crate::binding_function::Level;
use crate::error::{BuildError, NetError};
use crate::ids::{NetId, PlaceId, QuantityRef, Takes, foreign_place};
use crate::net::{Net, slot_of};
use crate::place::{PlaceMeta, PlaceSlot};
use crate::quantity::{
    Quantity, QuantityContradiction, QuantityHold, QuantityLimits, QuantityRefusal, QuantitySealed,
    QuantityStanding, QuantityTotals,
};

/// Which type of number a quantitative place holds. With serde it is `"whole"`
/// or `"real"`. Hidden: its name is not settled.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "lowercase"))]
pub enum QuantityKind {
    /// `i64`.
    Whole,
    /// `f64`.
    Real,
}

impl QuantityKind {
    /// The type name such a place reports, a stand-in in the style of
    /// `"<subnet>"`: it holds no tokens, so it has no token type to name.
    pub(crate) fn type_name(self) -> &'static str {
        match self {
            QuantityKind::Whole => "<whole>",
            QuantityKind::Real => "<real>",
        }
    }

    /// The type of its numbers: `i64`, or `f64`.
    pub(crate) fn number_type(self) -> &'static str {
        match self {
            QuantityKind::Whole => "i64",
            QuantityKind::Real => "f64",
        }
    }

    /// The kind in a sentence: a `whole` number, or a `real` one.
    pub(crate) fn word(self) -> &'static str {
        match self {
            QuantityKind::Whole => "whole",
            QuantityKind::Real => "real",
        }
    }
}

impl AnyAmount {
    /// The smaller of two amounts of one type.
    pub(crate) fn smaller(self, other: AnyAmount) -> AnyAmount {
        let less = match (self, other) {
            (AnyAmount::Whole(one), AnyAmount::Whole(other)) => other < one,
            (AnyAmount::Real(one), AnyAmount::Real(other)) => other < one,
            _ => false,
        };
        if less { other } else { self }
    }

    /// This as a place keeps what an arc moves, or why no arc moves so much, in
    /// words: it is finite, and 0 or more.
    pub(crate) fn moved(self) -> Result<AnyAmount, &'static str> {
        fn of<Q: Quantity>(amount: Q) -> Result<AnyAmount, &'static str> {
            let amount = amount.settled().ok_or("a real number is finite")?;
            if amount < Q::ZERO {
                return Err("an arc moves 0 or more");
            }
            Ok(amount.any())
        }
        match self {
            AnyAmount::Whole(amount) => of(amount),
            AnyAmount::Real(amount) => of(amount),
        }
    }
}

/// The type id of a quantitative place: a type no value outside this crate
/// can have, so that no token type is found to be its own.
#[derive(Debug)]
struct QuantityMarker;

/// Whose firing holds something at a place: one of the net the place is in,
/// or, at a port, one of the net around. Ordered as their holds are added
/// up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum HeldFrom {
    /// The net the place is in.
    ItsNet,
    /// The net around, at a port.
    TheNetAround,
}

/// What a quantitative place declares and keeps.
#[derive(Debug)]
pub struct QuantityPlace<Q: QuantitySealed> {
    /// Its minimum, its capacity and its tolerances, as they are declared
    /// until the net is built, which refuses those that contradict
    /// themselves.
    limits: QuantityLimits<Q>,
    /// Its number: landed work, which writes leave. What firings took stays
    /// in it until they land.
    number: Q,
    /// What firings hold here, behind a lock: at a port, a firing of the net around
    /// begins and ends to read an amount while another reads the whole subnet, and so
    /// while nothing else of the subnet may change.
    held: RwLock<Holds<Q>>,
}

/// What the firings at a quantitative place hold.
#[derive(Debug, Clone)]
struct Holds<Q: QuantitySealed> {
    /// What each firing reserved, in flight or between tries holds here, by
    /// whose firing it is and then its id: the order they are added up in.
    /// In memory only.
    each: BTreeMap<(HeldFrom, u64), QuantityHold<Q>>,
    /// What they come to, worked out when first asked for and kept until one
    /// of them goes or changes: a place with many firings under way adds them
    /// up once for each that ends, and not at each question.
    totals: OnceLock<QuantityTotals<Q>>,
}

impl<Q: Quantity> Holds<Q> {
    /// What they come to.
    fn totals(&self) -> &QuantityTotals<Q> {
        self.totals
            .get_or_init(|| QuantityTotals::of(self.each.values()))
    }
}

impl<Q: Quantity> Clone for QuantityPlace<Q> {
    fn clone(&self) -> Self {
        QuantityPlace {
            limits: self.limits,
            number: self.number,
            held: RwLock::new(self.held().clone()),
        }
    }
}

/// A quantitative place of either kind, as its net keeps it.
#[derive(Debug, Clone)]
pub enum AnyQuantity {
    Whole(QuantityPlace<i64>),
    Real(QuantityPlace<f64>),
}

/// An amount at a quantitative place whose kind is not known as the program
/// is compiled: in an event, in a refusal and in an erased
/// [`Command`](crate::Command). With serde it is the number itself. Hidden:
/// its name is not settled.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(untagged))]
pub enum AnyAmount {
    Whole(i64),
    Real(f64),
}

/// A number as JSON spells it: one with a fraction, an exponent or more digits
/// than 64 bits hold is a real one, and any other a whole one.
/// [`AnyAmount::spelt_for`] makes it one of its place's kind.
#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for AnyAmount {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Number;

        impl serde::de::Visitor<'_> for Number {
            type Value = AnyAmount;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a number")
            }

            fn visit_i64<E>(self, whole: i64) -> Result<AnyAmount, E> {
                Ok(AnyAmount::Whole(whole))
            }

            fn visit_u64<E>(self, whole: u64) -> Result<AnyAmount, E> {
                Ok(i64::try_from(whole).map_or(AnyAmount::Real(whole as f64), AnyAmount::Whole))
            }

            fn visit_f64<E>(self, real: f64) -> Result<AnyAmount, E> {
                Ok(AnyAmount::Real(real))
            }
        }

        deserializer.deserialize_any(Number)
    }
}

/// Every reason no quantitative place of `kind` declares this `minimum`,
/// `capacity`, `absolute` and `relative` tolerance, in words and in the order a
/// net tells them: each a number of that kind, `None` where it is not declared,
/// or `Err` where it is no such number, by which no other is judged. Hidden: for
/// the runner's reader, which judges a place as the builder does.
#[doc(hidden)]
pub fn limits_contradictions(
    kind: QuantityKind,
    (minimum, capacity): (GivenLimit, GivenLimit),
    (absolute, relative): (GivenLimit, GivenLimit),
) -> Vec<String> {
    let limits_read = minimum.is_ok() && capacity.is_ok();
    let all_read = limits_read && absolute.is_ok() && relative.is_ok();
    fn told<Q: Quantity>(
        limits: QuantityLimits<Q>,
        limits_read: bool,
        all_read: bool,
    ) -> Vec<String> {
        let found = limits.of_the_limits().into_iter();
        found
            .filter(|found| match found {
                QuantityContradiction::MinimumAboveCapacity { .. } => limits_read,
                QuantityContradiction::TolerancesTooLarge { .. } => all_read,
                _ => true,
            })
            .map(|found| found.to_string())
            .collect()
    }
    let whole = |amount| match amount {
        Ok(Some(AnyAmount::Whole(whole))) => Some(whole),
        _ => None,
    };
    let real = |amount| match amount {
        Ok(Some(AnyAmount::Real(real))) => Some(real),
        _ => None,
    };
    match kind {
        QuantityKind::Whole => {
            let limits =
                QuantityLimits::declared(whole(minimum).unwrap_or_default(), whole(capacity));
            let mut found = told(limits, limits_read, all_read);
            let tolerances = [
                (absolute, "an absolute tolerance"),
                (relative, "a relative tolerance"),
            ];
            for (_, called) in (tolerances.iter()).filter(|(given, _)| matches!(given, Ok(Some(_))))
            {
                found.push(format!(
                    "{called} is declared, and whole numbers are compared exactly: only a real \
                     place may declare one"
                ));
            }
            found
        }
        QuantityKind::Real => {
            let mut limits =
                QuantityLimits::declared(real(minimum).unwrap_or_default(), real(capacity));
            if let Some(tolerance) = real(absolute) {
                limits.declare_absolute_tolerance(tolerance);
            }
            if let Some(tolerance) = real(relative) {
                limits.declare_relative_tolerance(tolerance);
            }
            told(limits, limits_read, all_read)
        }
    }
}

/// A limit or a tolerance as [`limits_contradictions`] is given it. Hidden.
#[doc(hidden)]
pub type GivenLimit = Result<Option<AnyAmount>, NotRead>;

/// That what is given for a number of a place is no number of its kind. Hidden.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NotRead;

/// What is given for a number of a quantitative place by a sender that does
/// not know the type of its number.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Given {
    /// A whole number of any size, `i64` or not.
    Whole(i128),
    /// One that JSON spells with no fraction and no exponent. JSON has one
    /// kind of number, so for a real one it is the `f64` nearest to it
    /// (PROTOCOL.md §2).
    #[cfg(feature = "serde")]
    Spelt(i128),
    Real(f64),
    /// No number at all: what it is, in words.
    #[cfg(feature = "serde")]
    NoNumber(&'static str),
}

impl From<AnyAmount> for Given {
    fn from(amount: AnyAmount) -> Given {
        match amount {
            AnyAmount::Whole(whole) => Given::Whole(whole.into()),
            AnyAmount::Real(real) => Given::Real(real),
        }
    }
}

/// A number with a fraction or an exponent is a real one, and any other a
/// whole one, as it is written, which serves for a real too.
#[cfg(feature = "serde")]
impl From<&serde_json::Value> for Given {
    fn from(value: &serde_json::Value) -> Given {
        use serde_json::Value;
        match value {
            Value::Null => Given::NoNumber("null"),
            Value::Bool(_) => Given::NoNumber("a boolean"),
            Value::String(_) => Given::NoNumber("a string"),
            Value::Array(_) => Given::NoNumber("an array"),
            Value::Object(_) => Given::NoNumber("an object"),
            Value::Number(number) => {
                let whole = number.as_i64().map(i128::from);
                match whole.or_else(|| number.as_u64().map(i128::from)) {
                    Some(whole) => Given::Spelt(whole),
                    None => Given::Real(number.as_f64().unwrap_or(f64::INFINITY)),
                }
            }
        }
    }
}

impl AnyAmount {
    /// What is `given` for `what`, as a number of `kind`, or why it is none.
    #[cfg(feature = "serde")]
    pub(crate) fn of_kind(kind: QuantityKind, given: Given, what: &str) -> Result<Self, String> {
        match kind {
            QuantityKind::Whole => i64::serve(given, what).map(AnyAmount::Whole),
            QuantityKind::Real => f64::serve(given, what).map(AnyAmount::Real),
        }
    }

    /// This, read from JSON for `what`, as a number of `kind`, a whole number
    /// serving for the real nearest to it, or why it is none. Hidden: for the
    /// runner's reader.
    #[cfg(feature = "serde")]
    #[doc(hidden)]
    pub fn spelt_for(self, kind: QuantityKind, what: &str) -> Result<Self, String> {
        let spelt = match self {
            AnyAmount::Whole(whole) => Given::Spelt(whole.into()),
            AnyAmount::Real(real) => Given::Real(real),
        };
        AnyAmount::of_kind(kind, spelt, what)
    }

    /// The number as JSON, `None` for a real that is not finite, which JSON
    /// has no number for.
    #[cfg(feature = "serde")]
    pub(crate) fn json(self) -> Option<serde_json::Number> {
        match self {
            AnyAmount::Whole(whole) => Some(whole.into()),
            AnyAmount::Real(real) => serde_json::Number::from_f64(real),
        }
    }
}

impl fmt::Display for AnyAmount {
    /// A whole number's digits, and a real as Python's `repr` writes it.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&match self {
            AnyAmount::Whole(whole) => whole.text(),
            AnyAmount::Real(real) => real.text(),
        })
    }
}

/// The level of a quantitative place whose kind is not known as the program
/// is compiled: in an event, and for the drawings. With serde it is the level
/// itself. Hidden: its name is not settled.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(untagged))]
pub enum AnyLevel {
    Whole(Level<i64>),
    Real(Level<f64>),
}

/// Why a firing under way has a hold where it moves an amount.
const ITS_OWN_HOLD: &str = "a firing that moves an amount holds it until it ends";

impl<Q: Quantity> QuantityPlace<Q> {
    /// A place that holds 0, with a minimum of 0 and no capacity.
    fn new() -> Self {
        QuantityPlace {
            limits: QuantityLimits::declared(Q::ZERO, None),
            number: Q::ZERO,
            held: RwLock::new(Holds {
                each: BTreeMap::new(),
                totals: OnceLock::new(),
            }),
        }
    }

    /// What firings hold here, to read.
    fn held(&self) -> RwLockReadGuard<'_, Holds<Q>> {
        self.held.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Everything that contradicts itself in what the place declares, none
    /// for one that may be built, whose numbers are then as a place keeps
    /// them.
    fn settle(&mut self) -> Vec<QuantityContradiction<Q>> {
        let found = self.limits.contradictions(self.number);
        if found.is_empty() {
            let settled = self.limits.settled();
            let number = settled.and_then(|limits| Ok((limits, limits.initial(self.number)?)));
            (self.limits, self.number) = number.expect("nothing contradicts itself");
        }
        found
    }

    /// What each firing holds here, in the order they are added up in.
    #[cfg(test)]
    pub(crate) fn holds(&self) -> Vec<QuantityHold<Q>> {
        self.held().each.values().copied().collect()
    }

    /// What those holds come to.
    pub(crate) fn totals(&self) -> QuantityTotals<Q> {
        *self.held().totals()
    }

    /// From now on the firing `by` holds `hold` here. What the holds come to
    /// stands where it is the last of them, as a new firing of the place's own
    /// net is.
    pub(crate) fn hold(&self, by: (HeldFrom, u64), hold: QuantityHold<Q>) {
        let mut held = self.held.write().unwrap_or_else(PoisonError::into_inner);
        let last = held
            .each
            .last_key_value()
            .is_none_or(|(last, _)| by > *last);
        held.totals = if last {
            OnceLock::from(held.totals().and_one_more(&hold))
        } else {
            OnceLock::new()
        };
        held.each.insert(by, hold);
    }

    /// The firing `by` ended, and holds nothing here any more, both in one
    /// change: it `landed`, giving the put along its arc if it has one, or it
    /// failed. Gives the number the place has to [keep](Self::keep) then, `None`
    /// where it stays as it is, as for a firing that only read.
    #[must_use]
    pub(crate) fn let_go(&self, by: (HeldFrom, u64), landed: Option<Option<Q>>) -> Option<Q> {
        let mut held = self.held.write().unwrap_or_else(PoisonError::into_inner);
        let hold = held.each.remove(&by).expect(ITS_OWN_HOLD);
        held.totals = OnceLock::new();
        let number = match landed {
            Some(put) => self.limits.landed(self.number, &hold, put),
            None => self.limits.failed(self.number, &hold),
        };
        (number != self.number).then_some(number)
    }

    /// What stands here, what firings hold added up in their order.
    pub(crate) fn standing(&self) -> QuantityStanding<Q> {
        self.standing_with(self.held().totals())
    }

    /// What stands here where what firings hold comes to `totals`.
    pub(crate) fn standing_with(&self, totals: &QuantityTotals<Q>) -> QuantityStanding<Q> {
        QuantityStanding::of_totals(self.limits, self.number, totals)
    }

    /// What stands here without the firing `by`, and what that took, 0 for what
    /// it took before a set, which is no longer in the number: what its put is
    /// judged by as it lands, where it kept no room for it. What every other
    /// firing holds counts, added up in their order.
    pub(crate) fn as_it_lands(&self, by: (HeldFrom, u64)) -> (QuantityStanding<Q>, Q) {
        let held = self.held();
        let own = held.each.get(&by).expect(ITS_OWN_HOLD);
        let others = held.each.iter().filter(|(other, _)| **other != by);
        let totals = QuantityTotals::of(others.map(|(_, hold)| hold));
        let took = if own.before_set { Q::ZERO } else { own.take };
        (self.standing_with(&totals), took)
    }

    /// Whether a firing of the net around holds something here, a port.
    pub(crate) fn is_held_from_around(&self) -> bool {
        let held = self.held();
        let last = held.each.last_key_value();
        last.is_some_and(|((from, _), _)| *from == HeldFrom::TheNetAround)
    }

    /// What the firings of the place's own net hold here comes to: one more of
    /// that net comes before those of the net around.
    pub(crate) fn totals_of_its_net(&self) -> QuantityTotals<Q> {
        let own = ..(HeldFrom::TheNetAround, 0);
        QuantityTotals::of(self.held().each.range(own).map(|(_, hold)| hold))
    }

    /// `totals`, of firings of the place's own net, with what those of the net
    /// around hold here, which come after them.
    pub(crate) fn with_the_net_around(&self, totals: &QuantityTotals<Q>) -> QuantityTotals<Q> {
        let held = self.held();
        let around = held.each.range((HeldFrom::TheNetAround, 0)..);
        around.fold(*totals, |totals, (_, hold)| totals.and_one_more(hold))
    }

    /// The firing whose hold reads the most here, the first of several in the
    /// order of the holds: whose it is, and its id in its own net.
    fn reads_most(&self) -> Option<(HeldFrom, u64)> {
        let held = self.held();
        let reads = held
            .each
            .iter()
            .filter_map(|(by, hold)| Some((by, hold.read?)));
        let most = reads.reduce(|most, next| if next.1 > most.1 { next } else { most });
        most.map(|(by, _)| *by)
    }

    /// The most that a firing which `counts` reads here.
    pub(crate) fn most_read(&self, counts: impl Fn((HeldFrom, u64)) -> bool) -> Option<Q> {
        let held = self.held();
        let holds = held.each.iter().filter(|(by, _)| counts(**by));
        let reads = holds.filter_map(|(_, hold)| hold.read);
        reads.reduce(|most, next| if next > most { next } else { most })
    }

    /// The number the place keeps, what firings took still in it.
    pub(crate) fn number(&self) -> Q {
        self.number
    }

    pub(crate) fn limits(&self) -> &QuantityLimits<Q> {
        &self.limits
    }

    /// The number the place keeps once `act` writes `amount`, one that
    /// [`written_amount`](crate::quantity::written_amount) or
    /// [`settled_number`](crate::quantity::settled_number) lets through, or
    /// why it is refused.
    pub(crate) fn after(&self, act: AmountAct, amount: Q) -> Result<Q, Vec<QuantityRefusal<Q>>> {
        let (limits, number, held) = (&self.limits, self.number, self.held());
        let holds = held.each.values();
        match act {
            AmountAct::Add => limits.added(number, holds, amount),
            AmountAct::Remove => limits.removed(number, holds, amount),
            AmountAct::Set => limits.set_to(number, holds, amount),
        }
    }

    /// The number a save writes: the number with what firings took before a
    /// set back in it, as if none had been made.
    #[cfg(feature = "serde")]
    fn saved(&self) -> Q {
        self.limits.saved(self.number, self.held().each.values())
    }

    /// Why no load may give the place `number`: it is over the capacity,
    /// compared exactly as an initial number is. It may be below the
    /// minimum. The marking is replaced whole, so nothing counts beside it.
    #[cfg(feature = "serde")]
    fn over_capacity(&self, place: PlaceId, name: &str, number: Q) -> Option<NetError> {
        let capacity = self.limits.capacity.filter(|capacity| number > *capacity)?;
        Some(NetError::AmountPastCapacity {
            place,
            name: name.into(),
            capacity: capacity.any(),
            held: Q::ZERO.any(),
            present: self.level().amount.any(),
            adding: number.any(),
            why: format!(
                "has a capacity of {}, and {} is above it",
                capacity.text(),
                number.text()
            )
            .into(),
            also: Box::default(),
        })
    }

    /// Keeps `number` from now on. Where that `sets` what is present, what
    /// firings had taken stays out beside it. A landing keeps its number so
    /// too, setting nothing.
    pub(crate) fn keep(&mut self, number: Q, sets: bool) {
        if sets {
            let held = self.held.get_mut().unwrap_or_else(PoisonError::into_inner);
            for hold in held.each.values_mut() {
                *hold = hold.as_a_set_leaves();
            }
            held.totals = OnceLock::new();
        }
        self.number = number;
    }

    pub(crate) fn level(&self) -> Level<Q> {
        self.standing().level()
    }
}

impl AnyQuantity {
    /// Whether what stands here meets a completion criterion of these limits
    /// ([`QuantityStanding::meets`]). A firing that may put any amount leaves no
    /// `at_most` met.
    pub(crate) fn meets(&self, at_least: Option<AnyAmount>, at_most: Option<AnyAmount>) -> bool {
        fn meets<Q: Quantity>(
            place: &QuantityPlace<Q>,
            at_least: Option<AnyAmount>,
            at_most: Option<AnyAmount>,
        ) -> bool {
            let any = at_most.is_some() && place.held().each.values().any(|hold| hold.any);
            let [at_least, at_most] = [at_least, at_most].map(|limit| limit.and_then(Q::of_any));
            !any && place.standing().meets(at_least, at_most)
        }
        match self {
            AnyQuantity::Whole(place) => meets(place, at_least, at_most),
            AnyQuantity::Real(place) => meets(place, at_least, at_most),
        }
    }

    pub(crate) fn new<Q: Quantity>() -> AnyQuantity {
        Q::kept(QuantityPlace::new())
    }

    pub(crate) fn level(&self) -> AnyLevel {
        match self {
            AnyQuantity::Whole(place) => AnyLevel::Whole(place.level()),
            AnyQuantity::Real(place) => AnyLevel::Real(place.level()),
        }
    }

    /// [`QuantityPlace::reads_most`].
    pub(crate) fn reads_most(&self) -> Option<(HeldFrom, u64)> {
        match self {
            AnyQuantity::Whole(place) => place.reads_most(),
            AnyQuantity::Real(place) => place.reads_most(),
        }
    }

    /// What is present, and the level.
    pub(crate) fn present(&self) -> (AnyAmount, AnyLevel) {
        let level = self.level();
        let present = match level {
            AnyLevel::Whole(level) => AnyAmount::Whole(level.amount),
            AnyLevel::Real(level) => AnyAmount::Real(level.amount),
        };
        (present, level)
    }

    /// The place as a copy of its net has it, its limits as they stand and
    /// nothing held; its number is loaded.
    #[cfg(feature = "serde")]
    pub(crate) fn of_a_copy(&self) -> AnyQuantity {
        fn of<Q: Quantity>(place: &QuantityPlace<Q>) -> QuantityPlace<Q> {
            QuantityPlace {
                limits: place.limits,
                ..QuantityPlace::new()
            }
        }
        match self {
            AnyQuantity::Whole(place) => AnyQuantity::Whole(of(place)),
            AnyQuantity::Real(place) => AnyQuantity::Real(of(place)),
        }
    }

    /// [`QuantityPlace::saved`].
    #[cfg(feature = "serde")]
    pub(crate) fn saved(&self) -> AnyAmount {
        match self {
            AnyQuantity::Whole(place) => place.saved().any(),
            AnyQuantity::Real(place) => place.saved().any(),
        }
    }

    /// What a marking gives the place, `given` for the number of `name`, as
    /// the number it would keep, or why it is none.
    #[cfg(feature = "serde")]
    pub(crate) fn read(&self, name: &str, given: &serde_json::Value) -> Result<AnyAmount, String> {
        let kind = match self {
            AnyQuantity::Whole(_) => QuantityKind::Whole,
            AnyQuantity::Real(_) => QuantityKind::Real,
        };
        AnyAmount::of_kind(kind, given.into(), &format!("the number of {name:?}"))
    }

    /// [`QuantityPlace::over_capacity`], of a number [read](Self::read) for
    /// this place.
    #[cfg(feature = "serde")]
    pub(crate) fn refuses(
        &self,
        place: PlaceId,
        name: &str,
        number: AnyAmount,
    ) -> Option<NetError> {
        match (self, number) {
            (AnyQuantity::Whole(kept), AnyAmount::Whole(number)) => {
                kept.over_capacity(place, name, number)
            }
            (AnyQuantity::Real(kept), AnyAmount::Real(number)) => {
                kept.over_capacity(place, name, number)
            }
            _ => unreachable!("read for this place"),
        }
    }

    /// Keeps `number`, [read](Self::read) for this place, as it is given,
    /// minus zero as zero, whatever limit it is close to.
    #[cfg(feature = "serde")]
    pub(crate) fn load(&mut self, number: AnyAmount) {
        fn keep<Q: Quantity>(place: &mut QuantityPlace<Q>, number: Q) {
            place.keep(number.settled().expect("a finite number"), false);
        }
        match (self, number) {
            (AnyQuantity::Whole(place), AnyAmount::Whole(number)) => keep(place, number),
            (AnyQuantity::Real(place), AnyAmount::Real(number)) => keep(place, number),
            _ => unreachable!("read for this place"),
        }
    }

    /// What the place's declaration contradicts itself in, each in words
    /// ([`QuantityPlace::settle`]).
    fn settle(&mut self) -> Vec<String> {
        fn words<Q: Quantity>(found: Vec<QuantityContradiction<Q>>) -> Vec<String> {
            found.iter().map(ToString::to_string).collect()
        }
        match self {
            AnyQuantity::Whole(place) => words(place.settle()),
            AnyQuantity::Real(place) => words(place.settle()),
        }
    }
}

/// A number a place's limits are declared in: a `u32` at a place of tokens,
/// and the place's own type at a quantitative one.
pub trait LimitNumber {
    /// This number, its type set aside.
    fn limit(self) -> Limit;
}

/// A [`LimitNumber`], its type set aside.
#[derive(Debug, Clone, Copy)]
pub enum Limit {
    Tokens(u32),
    Whole(i64),
    Real(f64),
}

impl LimitNumber for u32 {
    fn limit(self) -> Limit {
        Limit::Tokens(self)
    }
}

impl LimitNumber for i64 {
    fn limit(self) -> Limit {
        Limit::Whole(self)
    }
}

impl LimitNumber for f64 {
    fn limit(self) -> Limit {
        Limit::Real(self)
    }
}

/// Declares `capacity` as the capacity of the place in `slot`.
pub(crate) fn declare_capacity(slot: &mut PlaceSlot, capacity: impl LimitNumber) {
    match capacity.limit() {
        Limit::Tokens(capacity) => slot.meta.capacity = Some(capacity),
        Limit::Whole(capacity) => quantity_in(slot).limits.declare_capacity(capacity),
        Limit::Real(capacity) => quantity_in(slot).limits.declare_capacity(capacity),
    }
}

/// Declares `minimum` as the minimum of the place in `slot`.
pub(crate) fn declare_minimum(slot: &mut PlaceSlot, minimum: impl LimitNumber) {
    match minimum.limit() {
        Limit::Tokens(minimum) => slot.meta.minimum = minimum,
        Limit::Whole(minimum) => quantity_in(slot).limits.declare_minimum(minimum),
        Limit::Real(minimum) => quantity_in(slot).limits.declare_minimum(minimum),
    }
}

/// Declares `tolerance` as the absolute tolerance of the real place in `slot`.
pub(crate) fn declare_absolute_tolerance(slot: &mut PlaceSlot, tolerance: f64) {
    let place = quantity_in(slot);
    place.limits.declare_absolute_tolerance(tolerance);
}

/// Declares `tolerance` as the relative tolerance of the real place in `slot`.
pub(crate) fn declare_relative_tolerance(slot: &mut PlaceSlot, tolerance: f64) {
    let place = quantity_in(slot);
    place.limits.declare_relative_tolerance(tolerance);
}

/// The place in `slot`, one of `Q`, of which a [`QuantityRef<Q>`] was given
/// out.
pub(crate) fn quantity_in<Q: Quantity>(slot: &mut PlaceSlot) -> &mut QuantityPlace<Q> {
    slot.quantity
        .as_deref_mut()
        .and_then(Q::of_mut)
        .expect("a handle names a place of its own kind")
}

/// Declares `number` as the initial number of the place in `slot`.
pub(crate) fn seed<Q: Quantity>(slot: &mut PlaceSlot, number: Q) {
    quantity_in::<Q>(slot).number = number;
}

/// An empty quantitative place of `Q`, named `name`.
pub(crate) fn slot_for<Q: Quantity>(name: String) -> PlaceSlot {
    let mut meta = PlaceMeta::new(name, Q::KIND.type_name(), TypeId::of::<QuantityMarker>());
    meta.quantity = Some(Q::KIND);
    let mut slot = PlaceSlot::new(meta, None);
    slot.quantity = Some(Box::new(AnyQuantity::new::<Q>()));
    slot
}

/// Each of `places` whose declaration contradicts itself, by its index, telling
/// every reason, its name's among them.
pub(crate) fn settle_all(places: &mut [PlaceSlot]) -> Vec<(usize, BuildError)> {
    let mut refused = Vec::new();
    for (index, slot) in places.iter_mut().enumerate() {
        let Some(quantity) = slot.quantity.as_deref_mut() else {
            continue;
        };
        let mut reasons = quantity.settle();
        if slot.meta.name.is_empty() {
            reasons.push(
                "it is named by the empty string; a name holds at least one character".to_owned(),
            );
        }
        if !reasons.is_empty() {
            let refusal = BuildError::QuantitativePlaceRefused {
                place: slot.meta.name.clone(),
                reasons,
                also: Box::default(),
            };
            refused.push((index, refusal));
        }
    }
    refused
}

/// Takes away what the quantitative place in `slot` declares of its limits and its
/// tolerances, which are refused, so that nothing else is judged by them.
pub(crate) fn without_limits(slot: &mut PlaceSlot) {
    slot.quantity = slot.meta.quantity.map(|kind| {
        Box::new(match kind {
            QuantityKind::Whole => AnyQuantity::new::<i64>(),
            QuantityKind::Real => AnyQuantity::new::<f64>(),
        })
    });
}

/// The place at `place` in words, `place "Till"` or `port "Keg" of subnet
/// place "Cellar"`.
pub(crate) fn place_words(places: &[PlaceSlot], place: PlaceId) -> String {
    let meta = &places[place.0 as usize].meta;
    match meta.window {
        None => format!("place {:?}", meta.name),
        Some(window) => format!(
            "port {:?} of subnet place {:?}",
            meta.name, places[window.subnet.0 as usize].meta.name
        ),
    }
}

impl Net {
    /// The level of a quantitative place of this net: what is present, what
    /// firings took and the room they reserved, those of both nets at a
    /// port, what is being read, and its limits. It is read from outside, so
    /// no transition's own arcs are counted, as they are in the level a
    /// binding function is handed.
    ///
    /// A place in a net inside this one is read there: by
    /// [`subnet`](Net::subnet), or [`nested`](Net::nested) for a net a token
    /// carries.
    ///
    /// ```
    /// use petritype::NetBuilder;
    ///
    /// let mut b = NetBuilder::new();
    /// let water = b.quantitative_place::<f64>("Water");
    /// b.seed_amount(water, 1.5);
    /// b.capacity(water, 2.0);
    /// b.port(water);
    /// let tank = b.build()?;
    /// assert_eq!((tank.level(water).amount, tank.level(water).room), (1.5, Some(0.5)));
    ///
    /// let mut b = NetBuilder::new();
    /// let place = b.subnet_place("Tank", tank);
    /// let net = b.build()?;
    /// let inside = net.subnet(place.id()).expect("a subnet place");
    /// assert_eq!(inside.level(water).amount, 1.5);
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    ///
    /// # Panics
    ///
    /// If `place` does not belong to this net, with a message naming both
    /// nets.
    pub fn level<Q: Quantity>(&self, place: QuantityRef<Q>) -> Level<Q> {
        level_in(&self.places, (self.id, &self.takes), place)
    }

    /// The level of the place with this id, a port's its subnet's, where it
    /// is a quantitative one. Hidden: for the drawings, which know a place by
    /// its id alone.
    #[doc(hidden)]
    pub fn any_level(&self, place: PlaceId) -> Option<AnyLevel> {
        any_level_in(&self.places, place)
    }

    /// Refuses `act`, on tokens at `place`, where that is a quantitative
    /// place: [`NetError::QuantitativePlace`], told alone.
    pub(crate) fn check_holds_tokens(
        &self,
        place: PlaceId,
        act: &'static str,
    ) -> Result<(), NetError> {
        check_holds_tokens(&self.places, place, act)
    }

    /// Which kind of number the place at `place` holds, or the refusal of
    /// `act`, on its number, where it holds none.
    pub(crate) fn check_quantitative(
        &self,
        place: PlaceId,
        act: &'static str,
    ) -> Result<QuantityKind, NetError> {
        let slot = self.places.get(place.0 as usize);
        let meta = &slot.ok_or(NetError::NoSuchPlace { place })?.meta;
        meta.quantity.ok_or_else(|| NetError::NotQuantitative {
            place,
            name: meta.name.clone(),
            subnet: meta.window.map(|window| self.place_name(window.subnet)),
            holds_a_subnet: meta.subnet,
            act,
        })
    }
}

/// [`Net::level`] of `place`, over the places of the net `net` alone, which `takes`
/// the handles of its family.
pub(crate) fn level_in<Q: Quantity>(
    places: &[impl Borrow<PlaceSlot>],
    (net, takes): (NetId, &Takes),
    place: QuantityRef<Q>,
) -> Level<Q> {
    assert!(
        takes.has(place.net()),
        "{}",
        foreign_place("level", place.id(), place.net(), net)
    );
    slot_of(places, place.id())
        .and_then(|slot| Q::of(slot.quantity.as_deref()?))
        .expect("a handle names a place of its own kind")
        .level()
}

/// [`Net::any_level`], over places alone.
pub(crate) fn any_level_in(places: &[impl Borrow<PlaceSlot>], place: PlaceId) -> Option<AnyLevel> {
    let slot = slot_of(places, place)?;
    slot.quantity.as_deref().map(AnyQuantity::level)
}

/// [`Net::check_holds_tokens`], over places alone.
pub(crate) fn check_holds_tokens(
    places: &[impl Borrow<PlaceSlot>],
    place: PlaceId,
    act: &'static str,
) -> Result<(), NetError> {
    let at = |place: PlaceId| places.get(place.0 as usize).map(|slot| &slot.borrow().meta);
    match at(place) {
        Some(meta) if meta.quantity.is_some() => Err(NetError::QuantitativePlace {
            place,
            name: meta.name.clone(),
            subnet: meta
                .window
                .and_then(|window| at(window.subnet))
                .map(|subnet| subnet.name.clone()),
            act,
        }),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NetBuilder;

    fn take(amount: f64) -> QuantityHold<f64> {
        QuantityHold::of_firing(Some(amount), None, None)
    }

    /// What the firings of both nets hold is counted, those of the port's
    /// own net first and each net's by their ids, whichever net asks.
    #[test]
    fn a_port_has_one_level_whichever_net_asks() {
        let mut b = NetBuilder::new();
        let keg = b.quantitative_place("Keg");
        b.seed_amount(keg, 1.5);
        b.port(keg);
        let cellar = b.build().expect("a cellar");
        let mut b = NetBuilder::new();
        let place = b.subnet_place("Cellar", cellar);
        let mut net = b.build().expect("a tavern");

        let subnet = net.places[place.id().0 as usize].subnet_net_mut();
        let inside = subnet.expect("a subnet place");
        let kept = quantity_in::<f64>(&mut inside.places[keg.id().0 as usize]);
        for (from, firing, amount) in [
            (HeldFrom::TheNetAround, 1, 0.1),
            (HeldFrom::ItsNet, 7, 0.2),
            (HeldFrom::ItsNet, 2, 0.3),
        ] {
            kept.hold((from, firing), take(amount));
        }

        let level = net.subnet(place.id()).expect("the cellar").level(keg);
        let port = PlaceId(place.id().0 + 1);
        assert_eq!(net.any_level(port), Some(AnyLevel::Real(level)));
        assert_eq!(level.out, 0.3 + 0.2 + 0.1);
        assert_ne!(level.out, 0.1 + 0.2 + 0.3, "another order, another number");
        assert_eq!(level.amount, 1.5 - 0.6);
    }

    fn end(place: &mut QuantityPlace<f64>, by: (HeldFrom, u64), landed: Option<Option<f64>>) {
        if let Some(number) = place.let_go(by, landed) {
            place.keep(number, false);
        }
    }

    /// What firings hold is added up once for each that goes or changes, and
    /// is always what adding all of them afresh gives, to the bit.
    #[test]
    fn what_firings_hold_is_added_up_once_for_each_change() {
        let mut place = QuantityPlace::<f64>::new();
        place.number = 1.0;
        let kept_as_afresh = |place: &QuantityPlace<f64>| {
            assert_eq!(place.totals(), QuantityTotals::of(&place.holds()));
            assert!(place.held().totals.get().is_some());
        };
        let own = |firing| (HeldFrom::ItsNet, firing);
        for (firing, amount) in [(1, 0.1), (2, 0.2), (3, 0.3), (5, 0.1)] {
            place.hold(own(firing), take(amount));
            assert!(
                place.held().totals.get().is_some(),
                "one that comes last is added to what was kept"
            );
            kept_as_afresh(&place);
        }
        place.hold(own(4), take(0.7));
        assert!(
            place.held().totals.get().is_none(),
            "one that comes between"
        );
        kept_as_afresh(&place);
        end(&mut place, own(1), Some(None));
        assert!(place.held().totals.get().is_none(), "never taken from");
        kept_as_afresh(&place);
        assert_eq!(place.number, 0.9);
        place.keep(0.5, true);
        assert!(place.held().totals.get().is_none(), "a set changes each");
        kept_as_afresh(&place);
        assert_eq!(place.level().amount, 0.5);
        end(&mut place, own(2), None);
        kept_as_afresh(&place);
        assert_eq!(place.number, 0.7, "what it took before the set comes back");
    }

    /// Reads are counted with the rest: the largest is one figure of what is
    /// kept, and the firing that reads the most is the first of the largest.
    #[test]
    fn what_firings_read_is_worked_out_once_for_each_change() {
        let mut place = QuantityPlace::<f64>::new();
        place.number = 9.0;
        let own = |firing| (HeldFrom::ItsNet, firing);
        let read = |amount| QuantityHold::of_firing(None, None, Some(amount));
        assert_eq!(place.reads_most(), None);
        for (firing, hold, reading, most) in [
            (1, read(0.1), 0.1, 1),
            (2, read(0.3), 0.3, 2),
            (3, read(0.1), 0.3, 2),
            (4, read(0.3), 0.3, 2),
            (5, take(1.0), 0.3, 2),
        ] {
            place.hold(own(firing), hold);
            assert!(
                place.held().totals.get().is_some(),
                "added to what was kept"
            );
            assert_eq!(place.totals(), QuantityTotals::of(&place.holds()));
            assert_eq!(place.level().reading, Some(reading));
            assert_eq!(place.reads_most(), Some(own(most)));
            assert_eq!(place.most_read(|_| true), Some(reading));
            assert_eq!(place.most_read(|by| by == own(1)), Some(0.1));
        }
        for (firing, reading, most) in [
            (2, Some(0.3), Some(4)),
            (4, Some(0.1), Some(1)),
            (1, Some(0.1), Some(3)),
            (3, None, None),
        ] {
            end(&mut place, own(firing), Some(None));
            assert_eq!(place.level().reading, reading);
            assert_eq!(place.reads_most(), most.map(own));
            assert_eq!(place.most_read(|_| true), reading);
            assert_eq!(place.number, 9.0, "a read that lands moves nothing");
        }
    }

    #[test]
    fn a_firing_that_only_surveys_or_is_inhibited_holds_nothing() {
        let mut b = NetBuilder::new();
        let vat = b.quantitative_place::<i64>("Vat");
        let look = b
            .transition("Look", (), (), || ())
            .amount_arc(vat.survey().named("rest"))
            .amount_arc(vat.inhibit_from(1).named("full"))
            .waits_for_launch()
            .id();
        let mut net = b.build().expect("a net");
        net.fire(look).expect("0 is less than 1");
        let slot = &mut net.places[vat.id().0 as usize];
        assert_eq!(quantity_in::<i64>(slot).holds().len(), 0);
    }

    #[test]
    fn a_figure_that_is_no_number_is_compared_with_no_other() {
        let said = |minimum, capacity, number| -> Vec<String> {
            let limits = QuantityLimits::declared(minimum, Some(capacity));
            let found = limits.contradictions(number);
            found.iter().map(ToString::to_string).collect()
        };
        let finite = "a real number is finite";
        assert_eq!(said(5.0, 3.0, 2.0).len(), 1);
        assert_eq!(
            said(5.0, f64::NAN, 9.0),
            [format!("the capacity is nan: {finite}")]
        );
        assert_eq!(
            said(5.0, f64::NEG_INFINITY, 9.0),
            [format!("the capacity is -inf: {finite}")]
        );
        assert_eq!(
            said(f64::NAN, 3.0, 9.0),
            [
                format!("the minimum is nan: {finite}"),
                "the initial number 9.0 is above the capacity 3.0".to_owned()
            ]
        );
    }
}
