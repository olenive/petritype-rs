//! The quantitative place itself: what a place that holds one number in
//! place of tokens declares and keeps, how its level is read, and what
//! refuses it for now. The arithmetic is in [`quantity`](crate::quantity).

use std::any::TypeId;
use std::borrow::Borrow;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::OnceLock;

use crate::amount_writes::AmountAct;
use crate::binding_function::Level;
use crate::error::{BuildError, NetError};
use crate::ids::{NetId, PlaceId, QuantityRef, foreign_place};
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
#[derive(Debug, Clone)]
pub struct QuantityPlace<Q: QuantitySealed> {
    /// Its minimum, its capacity and its tolerance, as they are declared
    /// until the net is built, which refuses those that contradict
    /// themselves.
    limits: QuantityLimits<Q>,
    /// Its number: landed work, which writes leave. What firings took stays
    /// in it until they land.
    number: Q,
    /// What each firing reserved, in flight or between tries holds here, by
    /// whose firing it is and then its id: the order they are added up in.
    /// In memory only.
    holds: BTreeMap<(HeldFrom, u64), QuantityHold<Q>>,
    /// What they come to, worked out when first asked for and kept until one
    /// of them goes or changes: a place with many firings under way adds them
    /// up once for each that ends, and not at each question.
    totals: OnceLock<QuantityTotals<Q>>,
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

/// Why no quantitative place of `kind` declares this `minimum`, `capacity` and
/// `tolerance`, the first reason in words, or `None`: each a number of that
/// kind. Hidden: for the runner's reader, which judges a place as the builder
/// does.
#[doc(hidden)]
pub fn limits_contradiction(
    kind: QuantityKind,
    (minimum, capacity, tolerance): (Option<AnyAmount>, Option<AnyAmount>, Option<AnyAmount>),
) -> Option<String> {
    // With no initial number to judge: its capacity is within its limits.
    fn first<Q: Quantity>(limits: QuantityLimits<Q>, within: Q) -> Option<String> {
        let found = limits.contradictions(within);
        found.first().map(ToString::to_string)
    }
    let whole = |amount| match amount {
        Some(AnyAmount::Whole(whole)) => Some(whole),
        _ => None,
    };
    let real = |amount| match amount {
        Some(AnyAmount::Real(real)) => Some(real),
        _ => None,
    };
    match kind {
        QuantityKind::Whole if tolerance.is_some() => Some(
            "a tolerance is declared, and whole numbers are compared exactly: only a real place \
             may declare one"
                .to_owned(),
        ),
        QuantityKind::Whole => {
            let (minimum, capacity) = (whole(minimum).unwrap_or_default(), whole(capacity));
            let limits = QuantityLimits::declared(minimum, capacity);
            first(limits, capacity.unwrap_or_default())
        }
        QuantityKind::Real => {
            let (minimum, capacity) = (real(minimum).unwrap_or_default(), real(capacity));
            let mut limits = QuantityLimits::declared(minimum, capacity);
            if let Some(tolerance) = real(tolerance) {
                limits.declare_tolerance(tolerance);
            }
            first(limits, capacity.unwrap_or_default())
        }
    }
}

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
            holds: BTreeMap::new(),
            totals: OnceLock::new(),
        }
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

    /// What each firing holds here, in the order they are added up in: what a
    /// write is judged with, and a level and a save are worked out from.
    pub(crate) fn holds(&self) -> impl Iterator<Item = &QuantityHold<Q>> + Clone {
        self.holds.values()
    }

    /// What those holds come to.
    pub(crate) fn totals(&self) -> &QuantityTotals<Q> {
        self.totals
            .get_or_init(|| QuantityTotals::of(self.holds.values()))
    }

    /// From now on the firing `by` holds `hold` here. What the holds come to
    /// stands where it is the last of them, as a new firing of the place's own
    /// net is.
    pub(crate) fn hold(&mut self, by: (HeldFrom, u64), hold: QuantityHold<Q>) {
        let last = self
            .holds
            .last_key_value()
            .is_none_or(|(last, _)| by > *last);
        self.totals = if last {
            OnceLock::from(self.totals().and_one_more(&hold))
        } else {
            OnceLock::new()
        };
        self.holds.insert(by, hold);
    }

    /// The firing `by` ended, and holds nothing here any more, both in one
    /// change: it `landed`, giving the put along its arc if it has one, or it
    /// failed.
    pub(crate) fn let_go(&mut self, by: (HeldFrom, u64), landed: Option<Option<Q>>) {
        let hold = self.holds.remove(&by).expect(ITS_OWN_HOLD);
        self.totals = OnceLock::new();
        let number = match landed {
            Some(put) => self.limits.landed(self.number, &hold, put),
            None => self.limits.failed(self.number, &hold),
        };
        self.keep(number, false);
    }

    /// What stands here, what firings hold added up in their order.
    pub(crate) fn standing(&self) -> QuantityStanding<Q> {
        self.standing_with(self.totals())
    }

    /// What stands here where what firings hold comes to `totals`.
    pub(crate) fn standing_with(&self, totals: &QuantityTotals<Q>) -> QuantityStanding<Q> {
        QuantityStanding::of_totals(self.limits, self.number, totals)
    }

    /// The most the firing `by`, which kept no room here, may put as it lands:
    /// what it took goes as it does, but for what it took before a set, and
    /// what every other firing holds counts, added up in their order.
    pub(crate) fn room_as_it_lands(&self, by: (HeldFrom, u64)) -> Q {
        let own = self.holds.get(&by).expect(ITS_OWN_HOLD);
        let others = self.holds.iter().filter(|(other, _)| **other != by);
        let totals = QuantityTotals::of(others.map(|(_, hold)| hold));
        let number = if own.before_set {
            self.number
        } else {
            Q::within(Q::step(self.number.reckoned() - own.take.reckoned()))
        };
        QuantityStanding::of_totals(self.limits, number, &totals).room()
    }

    /// Whether a firing of the net around holds something here, a port.
    pub(crate) fn is_held_from_around(&self) -> bool {
        let last = self.holds.last_key_value();
        last.is_some_and(|((from, _), _)| *from == HeldFrom::TheNetAround)
    }

    /// What the firings of the place's own net hold here comes to: one more of
    /// that net comes before those of the net around.
    pub(crate) fn totals_of_its_net(&self) -> QuantityTotals<Q> {
        let own = ..(HeldFrom::TheNetAround, 0);
        QuantityTotals::of(self.holds.range(own).map(|(_, hold)| hold))
    }

    /// `totals`, of firings of the place's own net, with what those of the net
    /// around hold here, which come after them.
    pub(crate) fn with_the_net_around(&self, totals: &QuantityTotals<Q>) -> QuantityTotals<Q> {
        let around = self.holds.range((HeldFrom::TheNetAround, 0)..);
        around.fold(*totals, |totals, (_, hold)| totals.and_one_more(hold))
    }

    /// The firing whose hold reads the most here, the first of several in the
    /// order of the holds: whose it is, and its id in its own net.
    fn reads_most(&self) -> Option<(HeldFrom, u64)> {
        let reads = self
            .holds
            .iter()
            .filter_map(|(by, hold)| Some((by, hold.read?)));
        let most = reads.reduce(|most, next| if next.1 > most.1 { next } else { most });
        most.map(|(by, _)| *by)
    }

    pub(crate) fn limits(&self) -> &QuantityLimits<Q> {
        &self.limits
    }

    /// The number the place keeps once `act` writes `amount`, one that
    /// [`written_amount`](crate::quantity::written_amount) or
    /// [`settled_number`](crate::quantity::settled_number) lets through, or
    /// why it is refused.
    pub(crate) fn after(&self, act: AmountAct, amount: Q) -> Result<Q, Vec<QuantityRefusal<Q>>> {
        let (limits, number) = (&self.limits, self.number);
        match act {
            AmountAct::Add => limits.added(number, self.holds(), amount),
            AmountAct::Remove => limits.removed(number, self.holds(), amount),
            AmountAct::Set => limits.set_to(number, self.holds(), amount),
        }
    }

    /// The number a save writes: the number with what firings took before a
    /// set back in it, as if none had been made.
    #[cfg(feature = "serde")]
    fn saved(&self) -> Q {
        self.limits.saved(self.number, self.holds())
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
            rounding: false,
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
            for hold in self.holds.values_mut() {
                *hold = hold.as_a_set_leaves();
            }
            self.totals = OnceLock::new();
        }
        self.number = number;
    }

    pub(crate) fn level(&self) -> Level<Q> {
        self.standing().level()
    }
}

impl AnyQuantity {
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

/// Declares `tolerance` as the tolerance of the real place in `slot`.
pub(crate) fn declare_tolerance(slot: &mut PlaceSlot, tolerance: f64) {
    quantity_in(slot).limits.declare_tolerance(tolerance);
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

/// The first of `places` whose declaration contradicts itself, telling every
/// reason, its name's among them.
pub(crate) fn settle_all(places: &mut [PlaceSlot]) -> Result<(), BuildError> {
    for slot in places {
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
            return Err(BuildError::QuantitativePlaceRefused {
                place: slot.meta.name.clone(),
                reasons,
            });
        }
    }
    Ok(())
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
        level_in(&self.places, self.id, place)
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

    /// Refuses `act` on this net as a whole where it or a subnet has a
    /// quantitative place, for which it is not built yet, and `why`.
    fn check_built_for_quantities(
        &self,
        act: &'static str,
        why: &'static str,
    ) -> Result<(), NetError> {
        let mut places = Vec::new();
        self.quantities_within("", &mut places);
        if places.is_empty() {
            Ok(())
        } else {
            Err(NetError::NotBuiltForQuantities { act, why, places })
        }
    }

    /// Each quantitative place of this net and of its subnets, at any depth,
    /// in words: `"Keg"`, or `"Keg" of subnet place "Cellar"`. `way` is that
    /// of this net's own. A window keeps no number, and is not told.
    fn quantities_within(&self, way: &str, found: &mut Vec<String>) {
        for slot in &self.places {
            let name = &slot.meta.name;
            if slot.quantity.is_some() {
                found.push(format!("{name:?}{way}"));
            } else if let Some(subnet) = &slot.subnet {
                let way = format!(" of subnet place {name:?}{way}");
                subnet.net.quantities_within(&way, found);
            }
        }
    }

    /// Refuses this net where it, or a net inside it at any depth, is one the
    /// protocol does not carry yet. Hidden: for the runner.
    #[doc(hidden)]
    pub fn check_sent_over_the_wire(&self) -> Result<(), NetError> {
        self.check_built_for_quantities("sending over the wire", "whose number would be left out")?;
        let mut found = Ok(());
        self.each_net_within(&mut |_, inner| {
            if found.is_ok() {
                found = inner.check_sent_over_the_wire();
            }
        });
        found
    }
}

/// [`Net::level`] of `place`, over the places of the net `net` alone.
pub(crate) fn level_in<Q: Quantity>(
    places: &[impl Borrow<PlaceSlot>],
    net: NetId,
    place: QuantityRef<Q>,
) -> Level<Q> {
    assert!(
        place.net() == net,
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

        let subnet = net.places[place.id().0 as usize].subnet.as_deref_mut();
        let inside = &mut subnet.expect("a subnet place").net;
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

    /// What firings hold is added up once for each that goes or changes, and
    /// is always what adding all of them afresh gives, to the bit.
    #[test]
    fn what_firings_hold_is_added_up_once_for_each_change() {
        let mut place = QuantityPlace::<f64>::new();
        place.number = 1.0;
        let kept_as_afresh = |place: &QuantityPlace<f64>| {
            assert_eq!(*place.totals(), QuantityTotals::of(place.holds()));
            assert!(place.totals.get().is_some());
        };
        let own = |firing| (HeldFrom::ItsNet, firing);
        for (firing, amount) in [(1, 0.1), (2, 0.2), (3, 0.3), (5, 0.1)] {
            place.hold(own(firing), take(amount));
            assert!(
                place.totals.get().is_some(),
                "one that comes last is added to what was kept"
            );
            kept_as_afresh(&place);
        }
        place.hold(own(4), take(0.7));
        assert!(place.totals.get().is_none(), "one that comes between");
        kept_as_afresh(&place);
        place.let_go(own(1), Some(None));
        assert!(place.totals.get().is_none(), "never taken from");
        kept_as_afresh(&place);
        assert_eq!(place.number, 0.9);
        place.keep(0.5, true);
        assert!(place.totals.get().is_none(), "a set changes each");
        kept_as_afresh(&place);
        assert_eq!(place.level().amount, 0.5);
        place.let_go(own(2), None);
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
            assert!(place.totals.get().is_some(), "added to what was kept");
            assert_eq!(*place.totals(), QuantityTotals::of(place.holds()));
            assert_eq!(place.level().reading, Some(reading));
            assert_eq!(place.reads_most(), Some(own(most)));
        }
        for (firing, reading, most) in [
            (2, Some(0.3), Some(4)),
            (4, Some(0.1), Some(1)),
            (1, Some(0.1), Some(3)),
            (3, None, None),
        ] {
            place.let_go(own(firing), Some(None));
            assert_eq!(place.level().reading, reading);
            assert_eq!(place.reads_most(), most.map(own));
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
        assert_eq!(quantity_in::<i64>(slot).holds().count(), 0);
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
