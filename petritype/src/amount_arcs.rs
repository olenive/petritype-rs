//! The arcs that take a fixed amount from a quantitative place or put one
//! into it: what a transition declares, what the build refuses, how a firing
//! is judged by them, what it holds until it ends, and what a designer's
//! function is handed for one.
//!
//! Such an arc stands beside the typed tuples a transition function is made
//! of: the amount is fixed, so the function neither chooses it nor gives a
//! result along it. A function that wants the number asks for the arc by its
//! name, [`Amount`], as it asks for a [`Param`](crate::Param).
//!
//! Whether a firing's amounts fit depends on no token, so they are judged once
//! for each firing searched for, before anything is asked of a designer's
//! function ([`Amounts::fit`]). From its first moment a firing holds at each
//! place what it takes, which is out, and the room for what it puts beyond
//! that, which is coming ([`QuantityHold`]), under its id, through a
//! reservation, waits between tries and every try, until it lands, when the
//! number changes once, or fails, when the number is as if it had never been.
//! A function is handed numbers, which are copies, so what a firing took is
//! free as soon as it fails, also while its abandoned function runs on.

use std::any::{TypeId, type_name};
use std::borrow::Borrow;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use crate::amount_writes::{most_words, under_way_words};
use crate::arc::{InputArc, InputSpec, NamedArc, Reads, owned_token};
use crate::binding_function::Level;
use crate::erased::ErasedCursor;
use crate::error::NotEnabledReason;
use crate::ids::{FiringId, NetId, PlaceId, QuantityRef, TransitionId};
use crate::net::Net;
use crate::place::{ErasedToken, PlaceSlot};
use crate::quantity::{
    Quantity, QuantityHeldBack, QuantityHold, QuantityStanding, QuantityTotals, declared_amount,
    rounding_words,
};
use crate::quantity_place::{
    AnyAmount, AnyLevel, AnyQuantity, HeldFrom, QuantityKind, QuantityPlace, place_words,
};
use crate::sealed::{ArcSealed, Handed};
use crate::transition::{ArgSource, TransitionBuilder, TransitionSlot};
use crate::wiring::Extract;

// ----- what a designer writes -----------------------------------------------------

/// What a function is handed for an arc that takes an amount from a
/// quantitative place and that it names: a guard, a priority function and the
/// transition function alike.
///
/// `Q` is the type of the place's number, `i64` or `f64`. A guard or a
/// priority function takes it by reference, and a transition function that
/// asks for it with [`Amount`] by value.
///
/// A pump that runs only while its tank keeps half of what it may hold:
///
/// ```
/// use petritype::{AmountArc, Guard, NetBuilder};
///
/// fn half_full(water: &AmountArc<f64>) -> bool {
///     water.level.capacity.is_some_and(|capacity| water.level.amount >= capacity / 2.0)
/// }
///
/// let mut b = NetBuilder::new();
/// let tank = b.quantitative_place::<f64>("Tank");
/// b.capacity(tank, 2.0);
/// b.seed_amount(tank, 1.75);
/// let pump = b
///     .transition("Pump", (), (), || ())
///     .amount_arc(tank.take(0.5).named("water"))
///     .guard(Guard::function("half_full", ("water",), half_full))
///     .inline()
///     .id();
/// let mut net = b.build()?;
/// net.fire(pump)?;
/// assert_eq!(net.level(tank).amount, 1.25);
/// assert!(!net.transition_status(pump).unwrap().enabled, "0.75 would be left");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// One made by hand tests a function without a net:
///
/// ```
/// # use petritype::{AmountArc, Level, LevelRefused};
/// # fn half_full(water: &AmountArc<f64>) -> bool {
/// #     water.level.capacity.is_some_and(|capacity| water.level.amount >= capacity / 2.0)
/// # }
/// let level = Level::of(1.5).capacity(2.0).build()?;
/// assert!(half_full(&AmountArc { arc_amount: 0.5, level }));
/// # Ok::<(), LevelRefused<f64>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AmountArc<Q> {
    /// The arc's own number: what each firing takes.
    pub arc_amount: Q,
    /// The level of its place, as the transition's own arcs there leave it:
    /// what they take is gone from [`amount`](Level::amount) and the room that
    /// held given back, and what they put is counted as
    /// [`coming`](Level::coming). A transition function is handed it as it
    /// stood at its firing's first moment, in every try: the place may have
    /// moved on by the time a long function reads it.
    pub level: Level<Q>,
}

/// Asks, among a transition function's inputs, for an arc of its transition
/// that takes an amount, by the arc's name: the function is handed an
/// [`AmountArc<Q>`].
///
/// Written `Amount::<Q>::named("water")` beside the arcs of tokens and the
/// [parameters](crate::Param). It is no arc: the arc itself is declared with
/// [`TransitionBuilder::amount_arc`], and a function that has no use for its
/// number does not ask.
///
/// ```
/// use petritype::{Amount, AmountArc, NetBuilder};
///
/// let mut b = NetBuilder::new();
/// let vat = b.quantitative_place::<f64>("Vat");
/// b.seed_amount(vat, 1.5);
/// let notes = b.place::<String>("Notes");
/// b.transition(
///     "Pour",
///     (Amount::<f64>::named("syrup"),),
///     (notes.named("note"),),
///     |syrup: AmountArc<f64>| (format!("{} poured, {} left", syrup.arc_amount, syrup.level.amount),),
/// )
/// .amount_arc(vat.take(0.5).named("syrup"));
/// # b.build()?;
/// # Ok::<(), petritype::BuildError>(())
/// ```
///
/// An arc of another name or of the other type of number is refused as the net
/// is built.
pub struct Amount<Q> {
    name: String,
    of: PhantomData<fn() -> Q>,
}

impl<Q: Quantity> Amount<Q> {
    /// Asks for the arc named `name`, at a place that holds a `Q`.
    pub fn named(name: impl Into<String>) -> Self {
        Amount {
            name: name.into(),
            of: PhantomData,
        }
    }
}

impl<Q> Clone for Amount<Q> {
    fn clone(&self) -> Self {
        Amount {
            name: self.name.clone(),
            of: PhantomData,
        }
    }
}

impl<Q> fmt::Debug for Amount<Q> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Amount<{}>({:?})", type_name::<Q>(), self.name)
    }
}

/// Handed over as one owned value, as a parameter's clone is.
impl<Q: Quantity> ArcSealed for Amount<Q> {
    type Arg<'a> = AmountArc<Q>;

    fn extract(inputs: &mut ErasedCursor<'_, '_>) -> AmountArc<Q> {
        owned_token::<AmountArc<Q>>(inputs.next())
    }

    fn describe(&self, out: &mut Vec<InputSpec>) {
        out.push(InputSpec::Amount {
            name: self.name.clone(),
            kind: Q::KIND,
        });
    }
}

impl<Q: Quantity> InputArc for Amount<Q> {}

impl<Q: Quantity> crate::sealed::AsyncArcSealed for Amount<Q> {
    type Owned = AmountArc<Q>;

    fn extract_owned(inputs: &mut crate::erased::OwnedCursor<'_>) -> AmountArc<Q> {
        crate::arc::owned_value::<AmountArc<Q>>(inputs.take())
    }
}

/// It fills a field of a struct of inputs: `syrup: Amount::named("syrup")`.
impl<Q: Quantity> Reads<AmountArc<Q>> for Amount<Q> {}

impl<'a, Q: Quantity> Extract<'a, AmountArc<Q>> for Amount<Q> {
    fn extract(inputs: &mut ErasedCursor<'a, '_>) -> AmountArc<Q> {
        <Amount<Q> as ArcSealed>::extract(inputs)
    }
}

/// Whether an arc takes an amount or puts one. Hidden: its name is not
/// settled.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum AmountDoes {
    Take,
    Put,
}

/// An arc that takes a fixed amount from a quantitative place or puts one into
/// it, before it is named: what [`QuantityRef::take`] and
/// [`QuantityRef::put`] make. Hidden: its name is not settled.
#[doc(hidden)]
#[must_use = "an arc does nothing until a transition declares it, with `amount_arc`"]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FixedAmountArc<Q> {
    place: QuantityRef<Q>,
    does: AmountDoes,
    amount: Q,
}

impl<Q: Quantity> FixedAmountArc<Q> {
    /// This arc with its name, for
    /// [`TransitionBuilder::amount_arc`](crate::TransitionBuilder::amount_arc).
    pub fn named(self, name: impl Into<String>) -> NamedArc<Self> {
        NamedArc::new(name.into(), self)
    }
}

impl<Q: Quantity> QuantityRef<Q> {
    /// An arc that takes `amount` from this place in each firing: a number of
    /// the place's own type, above 0, the arc's weight. Named with `named`,
    /// it is declared with [`TransitionBuilder::amount_arc`], where an example
    /// is.
    pub fn take(self, amount: Q) -> FixedAmountArc<Q> {
        FixedAmountArc {
            place: self,
            does: AmountDoes::Take,
            amount,
        }
    }

    /// An arc that puts `amount` into this place as each firing lands: a
    /// number of the place's own type, above 0, the arc's weight. Named with
    /// `named`, it is declared with [`TransitionBuilder::amount_arc`], where
    /// an example is.
    pub fn put(self, amount: Q) -> FixedAmountArc<Q> {
        FixedAmountArc {
            place: self,
            does: AmountDoes::Put,
            amount,
        }
    }
}

impl TransitionBuilder<'_> {
    /// Gives the transition an arc that takes a fixed amount from a
    /// quantitative place, or puts one into it.
    ///
    /// ```
    /// use petritype::NetBuilder;
    ///
    /// let mut b = NetBuilder::new();
    /// let vat = b.quantitative_place::<f64>("Vat");
    /// b.seed_amount(vat, 1.25);
    /// let tank = b.quantitative_place::<f64>("Tank");
    /// b.capacity(tank, 2.0);
    /// let pour = b
    ///     .transition("Pour", (), (), || ())
    ///     .amount_arc(vat.take(0.5).named("syrup"))
    ///     .amount_arc(tank.put(1.0).named("mix"))
    ///     .inline()
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// net.fire(pour)?;
    /// assert_eq!((net.level(vat).amount, net.level(tank).amount), (0.75, 1.0));
    /// net.fire(pour)?;
    /// assert!(net.fire(pour).is_err(), "0.25 is left in the vat, and the tank is full");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// The transition is enabled only while its amounts fit: it takes no more
    /// than is [available](Level::available), and puts no more than the
    /// [room](Level::room), what it takes there itself gone first. What a
    /// firing takes is out from its first moment, and room is kept for what
    /// it puts, until it ends; a failure gives both back. The transition
    /// function is handed the amount where it asks for it ([`Amount`]), and a
    /// guard or a priority function that names the arc an [`AmountArc`]. No
    /// result goes along such an arc.
    ///
    /// # Errors
    ///
    /// [`build`](crate::NetBuilder::build) refuses an amount that is not
    /// finite or not above 0, that is no more than its place's
    /// [tolerance](crate::NetBuilder::tolerance) or more than its capacity
    /// less its minimum, and a second arc of the transition that takes from,
    /// or puts into, the same place, telling every reason of the net at once.
    ///
    /// # Panics
    ///
    /// If the arc's place came from another net, as for every arc.
    pub fn amount_arc<Q: Quantity>(&mut self, arc: NamedArc<FixedAmountArc<Q>>) -> &mut Self {
        let FixedAmountArc {
            place,
            does,
            amount,
        } = *arc.arc();
        let declared = DeclaredAmount {
            name: arc.name().to_owned(),
            place: place.id(),
            does,
            amount: amount.any(),
        };
        self.builder.record_amount(self.id(), place.net(), declared);
        self
    }
}

/// An arc of a net that takes a fixed amount or puts one, from
/// [`Net::amount_arcs`]. Hidden: for the drawings, until
/// [`Net::arcs`](crate::Net::arcs) tells these too.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq)]
pub struct AmountArcInfo {
    pub name: String,
    pub transition: TransitionId,
    pub place: PlaceId,
    pub does: AmountDoes,
    pub amount: AnyAmount,
}

/// An amount a firing moves along one arc, as an event tells it. With serde
/// it is `{"arc": "syrup", "place": 0, "does": "take", "amount": 0.5,
/// "level": {..}}`. Hidden: the form is not agreed.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct FiringAmount {
    /// The arc's name.
    pub arc: String,
    /// The quantitative place.
    pub place: PlaceId,
    /// Whether the firing takes it or puts it.
    pub does: AmountDoes,
    /// How much.
    pub amount: AnyAmount,
    /// The place's level as the event that tells it left it, so that a reader
    /// adds nothing up.
    pub level: AnyLevel,
}

// ----- what a transition keeps ----------------------------------------------------

/// One arc of a transition on a quantitative place, as declared.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DeclaredAmount {
    pub(crate) name: String,
    pub(crate) place: PlaceId,
    pub(crate) does: AmountDoes,
    pub(crate) amount: AnyAmount,
}

/// What a transition moves at quantitative places.
#[derive(Debug, Clone, Default)]
pub(crate) struct Amounts {
    /// Its arcs there, in the order declared.
    pub(crate) arcs: Vec<DeclaredAmount>,
    /// The places they name, each with what a firing moves there: those of
    /// the arcs that take in their order, and then the others. Empty until the
    /// net is built.
    at: Vec<AnyAmountAt>,
}

/// What the arcs of one transition move at one place.
#[derive(Debug, Clone, Copy)]
struct AmountAt<Q> {
    place: PlaceId,
    /// What each firing takes there, and its arc's index in
    /// [`Amounts::arcs`].
    take: Option<(Q, usize)>,
    /// What each firing puts there, and its arc.
    put: Option<(Q, usize)>,
    /// What each firing holds there until it ends.
    hold: QuantityHold<Q>,
}

/// An [`AmountAt`] of either type.
#[derive(Debug, Clone, Copy)]
enum AnyAmountAt {
    Whole(AmountAt<i64>),
    Real(AmountAt<f64>),
}

/// What the firings at a place of either type hold, added up.
#[derive(Debug, Clone, Copy, PartialEq)]
enum AnyTotals {
    Whole(QuantityTotals<i64>),
    Real(QuantityTotals<f64>),
}

/// `$body` with `$at` the [`AmountAt`] that `$any` is, whichever its type.
macro_rules! of_its_type {
    ($any:expr, $at:ident => $body:expr) => {
        match $any {
            AnyAmountAt::Whole($at) => $body,
            AnyAmountAt::Real($at) => $body,
        }
    };
}

/// What the firings an enabling degree counted already hold at the places of
/// their transition's amounts, beside what firings under way hold there: one
/// for each entry of [`Amounts::at`], none until one is counted.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct CountedAmounts(Vec<AnyTotals>);

/// What a designer's function is handed for an arc that takes an amount,
/// whichever its type.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum AnyAmountArc {
    Whole(AmountArc<i64>),
    Real(AmountArc<f64>),
}

impl AnyAmountArc {
    /// As a guard's or a priority function's input.
    pub(crate) fn as_any(&self) -> &dyn std::any::Any {
        match self {
            AnyAmountArc::Whole(arc) => arc,
            AnyAmountArc::Real(arc) => arc,
        }
    }

    /// As one argument of a transition function, a copy of its own.
    pub(crate) fn token(self) -> ErasedToken {
        match self {
            AnyAmountArc::Whole(arc) => Arc::new(arc),
            AnyAmountArc::Real(arc) => Arc::new(arc),
        }
    }

    /// Every figure of it, by which a question asked with it is known: its
    /// type, and then each figure, a `None` told apart from every number.
    pub(crate) fn figures(&self) -> [u64; 15] {
        fn listed<Q: Copy>(arc: &AmountArc<Q>, kind: u64, bits: impl Fn(Q) -> u64) -> [u64; 15] {
            let Level {
                amount,
                out,
                coming,
                minimum,
                capacity,
                available,
                room,
                reading,
                tolerance,
            } = arc.level;
            let there = |figure: Option<Q>| [figure.map_or(0, &bits), u64::from(figure.is_some())];
            let [capacity, has_capacity] = there(capacity);
            let [room, has_room] = there(room);
            let [reading, has_reading] = there(reading);
            let [tolerance, has_tolerance] = there(tolerance);
            [
                kind,
                bits(arc.arc_amount),
                bits(amount),
                bits(out),
                bits(coming),
                bits(minimum),
                bits(available),
                capacity,
                has_capacity,
                room,
                has_room,
                reading,
                has_reading,
                tolerance,
                has_tolerance,
            ]
        }
        match self {
            AnyAmountArc::Whole(arc) => listed(arc, 0, i64::cast_unsigned),
            AnyAmountArc::Real(arc) => listed(arc, 1, f64::to_bits),
        }
    }
}

/// The half of [`Quantity`] that tells the types of this file apart.
trait AmountSealed: Quantity {
    fn at(at: AmountAt<Self>) -> AnyAmountAt;
    fn totals(totals: QuantityTotals<Self>) -> AnyTotals;
    /// The totals of this type that `any` is.
    fn totals_of(any: &AnyTotals) -> &QuantityTotals<Self>;
    fn handed(arc: AmountArc<Self>) -> AnyAmountArc;
}

macro_rules! told_apart {
    ($number:ty, $own:ident) => {
        impl AmountSealed for $number {
            fn at(at: AmountAt<Self>) -> AnyAmountAt {
                AnyAmountAt::$own(at)
            }

            fn totals(totals: QuantityTotals<Self>) -> AnyTotals {
                AnyTotals::$own(totals)
            }

            fn totals_of(any: &AnyTotals) -> &QuantityTotals<Self> {
                match any {
                    AnyTotals::$own(totals) => totals,
                    _ => unreachable!("a place has one type"),
                }
            }

            fn handed(arc: AmountArc<Self>) -> AnyAmountArc {
                AnyAmountArc::$own(arc)
            }
        }
    };
}
told_apart!(i64, Whole);
told_apart!(f64, Real);

/// The place at `place` in `places`, one of `Q` and of this net's own.
fn kept<Q: Quantity>(places: &[impl Borrow<PlaceSlot>], place: PlaceId) -> &QuantityPlace<Q> {
    places[place.0 as usize]
        .borrow()
        .quantity
        .as_deref()
        .and_then(Q::of)
        .expect(HOLDS_A_NUMBER)
}

/// Why the place of an arc that moves an amount holds a number of its type.
const HOLDS_A_NUMBER: &str =
    "the handle an arc is made from names a quantitative place of its own type";

// ----- judging a firing -----------------------------------------------------------

/// Why an amount does not fit, before it is put in words.
enum Short<Q: Quantity> {
    /// The take of the arc at this index, where this stands.
    Take(usize, QuantityHeldBack<Q>, QuantityStanding<Q>),
    /// The put of the arc at this index, where this stands once the firing's
    /// own take there, if it has one, has gone.
    Put(usize, QuantityHeldBack<Q>, QuantityStanding<Q>, Option<Q>),
}

impl<Q: AmountSealed> AmountAt<Q> {
    /// What stands at the place, `ahead` what the firings hold where a count
    /// adds to them.
    fn standing(&self, places: &[PlaceSlot], ahead: Option<&AnyTotals>) -> QuantityStanding<Q> {
        let place = kept::<Q>(places, self.place);
        match ahead {
            None => place.standing(),
            Some(totals) => place.standing_with(Q::totals_of(totals)),
        }
    }

    /// Why the take does not fit, where it does not.
    fn take_short(&self, places: &[PlaceSlot], ahead: Option<&AnyTotals>) -> Option<Short<Q>> {
        let (take, arc) = self.take?;
        let standing = self.standing(places, ahead);
        let held_back = standing.judge_take(take, None).into_iter().next()?;
        Some(Short::Take(arc, held_back, standing))
    }

    /// Why the put does not fit, where it does not: judged by what its
    /// firing's own take there leaves.
    fn put_short(&self, places: &[PlaceSlot], ahead: Option<&AnyTotals>) -> Option<Short<Q>> {
        let (put, arc) = self.put?;
        let take = self.take.map(|(take, _)| take);
        let mut standing = self.standing(places, ahead);
        if take.is_some() {
            standing = standing.as_own_arcs_leave(take, None, None);
        }
        let held_back = standing.judge_put(put, None)?;
        Some(Short::Put(arc, held_back, standing, take))
    }

    /// The totals with one more firing of the transition, after all of them.
    fn count(&self, places: &[PlaceSlot], ahead: Option<&AnyTotals>) -> AnyTotals {
        let totals = match ahead {
            None => kept::<Q>(places, self.place).totals(),
            Some(totals) => Q::totals_of(totals),
        };
        Q::totals(totals.and_one_more(&self.hold))
    }

    fn handed(&self, places: &[PlaceSlot], ahead: Option<&AnyTotals>) -> AnyAmountArc {
        let (take, _) = self.take.expect("a function names an arc that takes");
        let put = self.put.map(|(put, _)| put);
        Q::handed(AmountArc {
            arc_amount: take,
            level: self
                .standing(places, ahead)
                .as_own_arcs_leave(Some(take), put, None)
                .level(),
        })
    }

    fn place_mut<'p>(&self, places: &'p mut [PlaceSlot]) -> &'p mut QuantityPlace<Q> {
        let quantity = places[self.place.0 as usize].quantity.as_deref_mut();
        self.of_its_type(quantity.expect(HOLDS_A_NUMBER))
    }

    /// `place`, this place's, as one of `Q`.
    fn of_its_type<'p>(&self, place: &'p mut AnyQuantity) -> &'p mut QuantityPlace<Q> {
        Q::of_mut(place).expect(HOLDS_A_NUMBER)
    }

    /// The firing `by` ended at `place`, this place.
    fn let_go(&self, place: &mut QuantityPlace<Q>, by: FiringId, landed: bool) {
        let put = landed.then(|| self.put.map(|(put, _)| put));
        place.let_go((HeldFrom::ItsNet, by.get()), put);
    }
}

impl<Q: Quantity> Short<Q> {
    fn is_a_take(&self) -> bool {
        matches!(self, Short::Take(..))
    }

    /// As a status and a refusal to fire tell it: ``place "Vat" keeps 1.0 and
    /// holds 1.5, so 0.5 may be taken and not the 0.75 of input arc "syrup"``,
    /// say.
    fn reason(&self, amounts: &Amounts, places: &[PlaceSlot]) -> NotEnabledReason {
        let (Short::Take(arc, held_back, standing) | Short::Put(arc, held_back, standing, _)) =
            self;
        let DeclaredAmount {
            name: arc, place, ..
        } = &amounts.arcs[*arc];
        let (asked, had) = (held_back.asked.text(), held_back.had.text());
        let present = Q::within(standing.amount).text();
        let mut why = match self {
            Short::Take(..) => format!(
                "keeps {} and holds {present}, so {had} may be taken and not the {asked} of input \
                 arc {arc:?}",
                standing.limits.minimum.text()
            ),
            Short::Put(.., taken) => {
                let (most, ends) = most_words(standing.limits);
                let own = taken.map_or_else(String::new, |taken| {
                    format!(" once the firing has taken {}", taken.text())
                });
                format!(
                    "{most}{ends} and holds {present}{own}{}, so it has room for {had} and not \
                     for the {asked} of output arc {arc:?}",
                    under_way_words(standing)
                )
            }
        };
        if held_back.rounding {
            why.push_str(". ");
            why.push_str(&rounding_words(held_back.asked, held_back.had));
        }
        let (arc, place) = (arc.clone(), *place);
        let name = places[place.0 as usize].meta.name.clone();
        let (asked, had) = (held_back.asked.any(), held_back.had.any());
        let (rounding, why) = (held_back.rounding, why.into());
        if self.is_a_take() {
            NotEnabledReason::AmountKeepsMinimum {
                arc,
                place,
                name,
                asked,
                had,
                rounding,
                why,
            }
        } else {
            NotEnabledReason::NoRoomForAmount {
                arc,
                place,
                name,
                asked,
                had,
                rounding,
                why,
            }
        }
    }
}

impl Amounts {
    /// Whether a firing's amounts fit their places, beside those `counted`.
    pub(crate) fn fit(&self, places: &[PlaceSlot], counted: &CountedAmounts) -> bool {
        self.at.iter().enumerate().all(|(index, at)| {
            let ahead = counted.0.get(index);
            of_its_type!(at, at => at.take_short(places, ahead).is_none()
                && at.put_short(places, ahead).is_none())
        })
    }

    /// The first reason a firing's amounts do not fit, `None` where they do: a
    /// take and then a put, each in the order declared.
    pub(crate) fn held_back(&self, places: &[PlaceSlot]) -> Option<NotEnabledReason> {
        let takes = self.at.iter().find_map(
            |at| of_its_type!(at, at => Some(at.take_short(places, None)?.reason(self, places))),
        );
        // The places are in the order of the takes, and a put is told in its own.
        let puts = || {
            let arcs = self.arcs.iter().enumerate();
            arcs.filter(|(_, arc)| arc.does == AmountDoes::Put)
                .find_map(|(arc, _)| {
                    self.at.iter().find_map(|at| {
                        of_its_type!(at, at => at
                            .put
                            .filter(|&(_, put)| put == arc)
                            .and_then(|_| at.put_short(places, None))
                            .map(|short| short.reason(self, places)))
                    })
                })
        };
        takes.or_else(puts)
    }

    /// Counts one more firing of the transition among those `counted`: what it
    /// holds at each place, after every firing there.
    pub(crate) fn count(&self, places: &[PlaceSlot], counted: &mut CountedAmounts) {
        counted.0 = self
            .at
            .iter()
            .enumerate()
            .map(|(index, at)| of_its_type!(at, at => at.count(places, counted.0.get(index))))
            .collect();
    }

    /// The name of each of its arcs.
    pub(crate) fn names(&self) -> impl Iterator<Item = &String> {
        self.arcs.iter().map(|arc| &arc.name)
    }

    /// Each place it moves an amount at.
    pub(crate) fn places(&self) -> impl Iterator<Item = PlaceId> + '_ {
        self.at.iter().map(|at| of_its_type!(at, at => at.place))
    }

    // ----- what a function is handed ------------------------------------------

    /// The index, for [`handed`](Self::handed), of the arc named `name`, one
    /// that takes, with what it hands a function; `None` for no such arc.
    pub(crate) fn asked(&self, name: &str) -> Option<(usize, Handed)> {
        let arc = self
            .arcs
            .iter()
            .position(|arc| arc.name == name && arc.does == AmountDoes::Take)?;
        let of_the_arc =
            |at: &AnyAmountAt| of_its_type!(at, at => at.take.is_some_and(|(_, take)| take == arc));
        let index = self.at.iter().position(of_the_arc)?;
        let (type_id, type_name) = match self.at[index] {
            AnyAmountAt::Whole(_) => handed_type::<i64>(),
            AnyAmountAt::Real(_) => handed_type::<f64>(),
        };
        let handed = Handed {
            list: false,
            type_id,
            type_name,
        };
        Some((index, handed))
    }

    /// What a function is handed for the arc [`asked`](Self::asked) found at
    /// `index`: its amount, with the level of its place as the transition's
    /// own arcs there leave it.
    pub(crate) fn handed(
        &self,
        places: &[PlaceSlot],
        index: usize,
        counted: &CountedAmounts,
    ) -> AnyAmountArc {
        of_its_type!(&self.at[index], at => at.handed(places, counted.0.get(index)))
    }

    // ----- what a firing holds ------------------------------------------------

    /// The firing `by` of the net the places are in takes its amounts and
    /// keeps room for what it puts, from now on.
    pub(crate) fn hold(&self, places: &mut [PlaceSlot], by: FiringId) {
        for at in &self.at {
            of_its_type!(at, at => at.place_mut(places).hold((HeldFrom::ItsNet, by.get()), at.hold));
        }
    }

    /// The firing `by` ended: each place's number changes once where it
    /// `landed`, less what it took and then plus what it puts, and is as it
    /// was where it failed, but for what it took before a set, which comes
    /// back.
    pub(crate) fn let_go(&self, places: &mut [PlaceSlot], by: FiringId, landed: bool) {
        for at in &self.at {
            of_its_type!(at, at => at.let_go(at.place_mut(places), by, landed));
        }
    }

    /// What an event tells of the firing `by`, as it would once the firing had
    /// failed, changing nothing: `ended` is what each place stands at once the
    /// firings told so before it are gone, and gains this one.
    pub(crate) fn told_as_failed(
        &self,
        places: &[PlaceSlot],
        by: FiringId,
        ended: &mut Vec<(PlaceId, AnyQuantity)>,
    ) -> Vec<FiringAmount> {
        for place in self.places() {
            if !ended.iter().any(|(at, _)| *at == place) {
                let quantity = places[place.0 as usize].quantity.as_deref();
                ended.push((place, quantity.expect(HOLDS_A_NUMBER).clone()));
            }
        }
        for at in &self.at {
            of_its_type!(at, at => {
                let (_, place) = ended
                    .iter_mut()
                    .find(|(place, _)| *place == at.place)
                    .expect("each place was put there above");
                at.let_go(at.of_its_type(place), by, false);
            });
        }
        self.told(|place| {
            let kept = ended.iter().find(|(at, _)| *at == place);
            kept.map(|(_, quantity)| quantity.level())
        })
    }

    /// What a firing moves, for an event: what it takes and then what it puts,
    /// each as declared, with the level `level` says its place has.
    fn told(&self, level: impl Fn(PlaceId) -> Option<AnyLevel>) -> Vec<FiringAmount> {
        let level = &level;
        let of = |does| {
            self.arcs
                .iter()
                .filter(move |arc| arc.does == does)
                .map(move |arc| FiringAmount {
                    arc: arc.name.clone(),
                    place: arc.place,
                    does,
                    amount: arc.amount,
                    level: level(arc.place).expect(HOLDS_A_NUMBER),
                })
        };
        of(AmountDoes::Take).chain(of(AmountDoes::Put)).collect()
    }
}

/// The type of what a function is handed for an arc on a place of `Q`.
fn handed_type<Q: Quantity>() -> (TypeId, &'static str) {
    (
        TypeId::of::<AmountArc<Q>>(),
        match Q::KIND {
            QuantityKind::Whole => "AmountArc<i64>",
            QuantityKind::Real => "AmountArc<f64>",
        },
    )
}

impl Net {
    /// Every arc that takes a fixed amount or puts one, transition by
    /// transition, each one's in the order declared. Hidden: see
    /// [`AmountArcInfo`].
    #[doc(hidden)]
    pub fn amount_arcs(&self) -> impl Iterator<Item = AmountArcInfo> + '_ {
        amount_arcs_of(self.id, &self.transitions)
    }

    /// The firing `by` of `transition` holds what its amounts take and the room
    /// they need, from now on.
    pub(crate) fn hold_amounts(&mut self, transition: TransitionId, by: FiringId) {
        self.with_amounts(transition, |amounts, places| amounts.hold(places, by));
    }

    /// The firing `by` of `transition` `landed`, or failed, and holds no amount
    /// any more.
    pub(crate) fn let_go_amounts(&mut self, transition: TransitionId, by: FiringId, landed: bool) {
        self.with_amounts(transition, |amounts, places| {
            amounts.let_go(places, by, landed);
        });
    }

    /// `change`, made to the places of `transition`'s amounts, and the answers
    /// it reaches marked. Nothing for a transition that moves none.
    fn with_amounts(
        &mut self,
        transition: TransitionId,
        change: impl FnOnce(&Amounts, &mut [PlaceSlot]),
    ) {
        let slot = &self.transitions[transition.0 as usize];
        let Some(amounts) = slot.amounts.as_deref() else {
            return;
        };
        change(amounts, &mut self.places);
        let touched: Vec<PlaceId> = amounts.places().collect();
        for place in touched {
            self.touch(place);
        }
    }

    /// What a firing of `transition` moves, for an event, with the levels of
    /// now: empty where nothing observes the net.
    pub(crate) fn amounts_told(&self, transition: TransitionId) -> Vec<FiringAmount> {
        match self.transitions[transition.0 as usize].amounts.as_deref() {
            Some(amounts) if self.observed() => amounts.told(|place| self.any_level(place)),
            _ => Vec::new(),
        }
    }
}

/// [`Net::amount_arcs`], over the transitions of the net `net` alone.
pub(crate) fn amount_arcs_of(
    net: NetId,
    transitions: &[TransitionSlot],
) -> impl Iterator<Item = AmountArcInfo> + '_ {
    transitions
        .iter()
        .enumerate()
        .flat_map(move |(index, slot)| {
            let arcs = slot.amounts.iter().flat_map(|amounts| &amounts.arcs);
            arcs.map(move |arc| AmountArcInfo {
                name: arc.name.clone(),
                transition: TransitionId::of(net, index),
                place: arc.place,
                does: arc.does,
                amount: arc.amount,
            })
        })
}

// ----- what a net may declare -----------------------------------------------------

/// Finds the place of each arc of `transitions` that moves an amount, and
/// settles its number as the place keeps it; or tells why the arcs on
/// quantitative places are refused, every reason, in words, transition by
/// transition, each one's arcs in the order declared and then its arcs
/// together.
pub(crate) fn settle_all(
    transitions: &mut [TransitionSlot],
    places: &[PlaceSlot],
) -> Result<(), Vec<String>> {
    let mut found = Vec::new();
    for slot in transitions {
        found.extend(settle(slot, places));
    }
    if found.is_empty() { Ok(()) } else { Err(found) }
}

/// [`settle_all`] of one transition: its reasons, none for one that may be
/// built.
fn settle(slot: &mut TransitionSlot, places: &[PlaceSlot]) -> Vec<String> {
    let mut amounts = slot.amounts.take();
    let mut found = Vec::new();
    let said = |way: &str, arc: &str, place: PlaceId| {
        let on = place_words(places, place);
        format!("{way} arc {arc:?} of transition {:?} on {on}", slot.name)
    };
    // An arc of tokens there: the typed API cannot make one, so this is the
    // check behind it.
    let of_tokens = |way: &'static str, arcs: Vec<(&PlaceId, &String)>| -> Vec<String> {
        arcs.into_iter()
            .filter(|(place, _)| places[place.0 as usize].meta.quantity.is_some())
            .map(|(&place, arc)| {
                format!(
                    "{}: it declares no amount, and the place holds a number and no tokens: \
                     declare one, with take or put on the place's handle",
                    said(way, arc, place)
                )
            })
            .collect()
    };
    let inputs = slot.inputs.iter().map(|(place, _)| place);
    found.extend(of_tokens("input", inputs.zip(&slot.input_names).collect()));
    let ways = [
        (AmountDoes::Take, "input", "take from"),
        (AmountDoes::Put, "output", "put into"),
    ];
    for (does, way, _) in ways {
        if does == AmountDoes::Put {
            let outputs = slot.outputs.iter().zip(&slot.output_names);
            found.extend(of_tokens("output", outputs.collect()));
        }
        let arcs = amounts.iter_mut().flat_map(|amounts| &mut amounts.arcs);
        for arc in arcs.filter(|arc| arc.does == does) {
            let told = |reason| format!("{}: {reason}", said(way, &arc.name, arc.place));
            let quantity = places[arc.place.0 as usize].quantity.as_deref();
            let name = &places[arc.place.0 as usize].meta.name;
            let settled = match (quantity, arc.amount) {
                (Some(AnyQuantity::Whole(place)), AnyAmount::Whole(amount)) => {
                    declared_amount(name, place.limits(), amount, does == AmountDoes::Put)
                        .map(AnyAmount::Whole)
                }
                (Some(AnyQuantity::Real(place)), AnyAmount::Real(amount)) => {
                    declared_amount(name, place.limits(), amount, does == AmountDoes::Put)
                        .map(AnyAmount::Real)
                }
                _ => unreachable!("a handle names a place of its own type"),
            };
            match settled {
                Ok(amount) => arc.amount = amount,
                Err(reason) => found.push(told(reason)),
            }
            if does == AmountDoes::Take {
                found.extend(refused_askers(slot, &arc.name).into_iter().map(told));
            }
        }
    }
    let arcs = amounts.as_ref().map_or(&[][..], |amounts| &amounts.arcs);
    found.extend(refused_arguments(slot, arcs, places, &said));
    for (does, _, words) in ways {
        found.extend(refused_twice(slot, arcs, places, does, words));
    }
    found.extend(refused_names(slot, arcs, places));
    if slot.batch.is_some() && !arcs.is_empty() {
        let named: Vec<String> = ways
            .iter()
            .flat_map(|&(does, way, _)| {
                arcs.iter()
                    .filter(move |arc| arc.does == does)
                    .map(move |arc| format!("{way} arc {:?}", arc.name))
            })
            .collect();
        found.push(format!(
            "transition {:?} fires in batches, but {} {} an amount; an amount on a batch \
             transition is not built yet",
            slot.name,
            named.join(", "),
            if named.len() == 1 { "moves" } else { "move" }
        ));
    }
    if found.is_empty()
        && let Some(amounts) = &mut amounts
    {
        amounts.at = places_of(&amounts.arcs);
    }
    slot.amounts = amounts;
    found
}

/// Why the guard and the binding function of `slot` cannot ask as they do for
/// its arc named `arc`, which takes an amount.
fn refused_askers(slot: &TransitionSlot, arc: &str) -> Vec<String> {
    let mut found = Vec::new();
    if let Some(guard) = &slot.guard {
        guard.visit(&mut |part| {
            let crate::guard::GuardInfo::SameKey { arcs } = part else {
                return;
            };
            found.extend(arcs.iter().filter(|side| side.arc == arc).map(|side| {
                format!(
                    "the guard of its transition pairs it by key {:?}, and an amount has no key",
                    side.key
                )
            }));
        });
    }
    if let Some(binding) = &slot.binding_function
        && binding.names(arc)
    {
        found.push(format!(
            "the binding function {:?} of its transition asks for it, and an amount handed to a \
             binding function is not built yet",
            binding.name()
        ));
    }
    found
}

/// Why the transition function of `slot` cannot be handed what it asks for
/// with [`Amount`]: no arc of that name takes an amount, or its place holds the
/// other type of number.
fn refused_arguments(
    slot: &TransitionSlot,
    arcs: &[DeclaredAmount],
    places: &[PlaceSlot],
    said: &impl Fn(&str, &str, PlaceId) -> String,
) -> Vec<String> {
    let number = |kind| match kind {
        QuantityKind::Whole => "i64",
        QuantityKind::Real => "f64",
    };
    let refused = |source: &ArgSource| {
        let ArgSource::Amount { name, kind } = source else {
            return None;
        };
        let taking = arcs
            .iter()
            .find(|arc| arc.name == *name && arc.does == AmountDoes::Take);
        let Some(arc) = taking else {
            return Some(format!(
                "the transition function of transition {:?} asks for the amount of input arc \
                 {name:?}, and no arc of that name takes an amount",
                slot.name
            ));
        };
        let holds = places[arc.place.0 as usize].meta.quantity?;
        (holds != *kind).then(|| {
            format!(
                "{}: the transition function asks for it as Amount::<{}>, and the place holds a \
                 {} number: ask with Amount::<{}>",
                said("input", name, arc.place),
                number(*kind),
                holds.word(),
                number(holds)
            )
        })
    };
    slot.args.iter().filter_map(refused).collect()
}

/// Why `slot` may not have several of `arcs` that do the same at one place.
fn refused_twice(
    slot: &TransitionSlot,
    arcs: &[DeclaredAmount],
    places: &[PlaceSlot],
    does: AmountDoes,
    words: &str,
) -> Vec<String> {
    let mut at: Vec<(PlaceId, Vec<String>)> = Vec::new();
    for arc in arcs.iter().filter(|arc| arc.does == does) {
        let name = format!("{:?}", arc.name);
        match at.iter_mut().find(|(place, _)| *place == arc.place) {
            Some((_, names)) => names.push(name),
            None => at.push((arc.place, vec![name])),
        }
    }
    at.retain(|(_, names)| names.len() > 1);
    at.iter()
        .map(|(place, names)| {
            format!(
                "transition {:?} has {} arcs that {words} {}, {}: one transition has one such arc \
                 there, of the whole amount",
                slot.name,
                names.len(),
                place_words(places, *place),
                names.join(", ")
            )
        })
        .collect()
}

/// Why an input arc and an output arc of `slot` may not have one name: either
/// moves an amount, and they stand on two places.
fn refused_names(
    slot: &TransitionSlot,
    arcs: &[DeclaredAmount],
    places: &[PlaceSlot],
) -> Vec<String> {
    let of = |does| {
        arcs.iter()
            .filter(move |arc| arc.does == does)
            .map(|arc| (&arc.name, arc.place, true))
    };
    let inputs = slot.input_names.iter().zip(&slot.inputs);
    let inputs = inputs.map(|(name, (place, _))| (name, *place, false));
    let outputs = slot.output_names.iter().zip(&slot.outputs);
    let outputs = outputs.map(|(name, place)| (name, *place, false));
    let outputs: Vec<_> = outputs.chain(of(AmountDoes::Put)).collect();
    inputs
        .chain(of(AmountDoes::Take))
        .filter_map(|(name, taken, moves)| {
            let &(_, put, puts) = outputs.iter().find(|(other, ..)| *other == name)?;
            (put != taken && (moves || puts)).then(|| {
                format!(
                    "transition {:?} names {name:?} an input arc on {} and an output arc on {}: \
                     where an arc moves an amount, two arcs of one name share their place",
                    slot.name,
                    place_words(places, taken),
                    place_words(places, put)
                )
            })
        })
        .collect()
}

/// The places of `arcs`, each with what a firing moves there: those of the
/// arcs that take, then the others.
fn places_of(arcs: &[DeclaredAmount]) -> Vec<AnyAmountAt> {
    fn at<Q: AmountSealed>(
        place: PlaceId,
        take: Option<(Q, usize)>,
        put: Option<(Q, usize)>,
    ) -> AnyAmountAt {
        let amount = |moved: Option<(Q, usize)>| moved.map(|(amount, _)| amount);
        Q::at(AmountAt {
            place,
            take,
            put,
            hold: QuantityHold::of_firing(amount(take), amount(put), None),
        })
    }
    let of = |does| arcs.iter().filter(move |arc| arc.does == does);
    let mut places: Vec<PlaceId> = Vec::new();
    for arc in of(AmountDoes::Take).chain(of(AmountDoes::Put)) {
        if !places.contains(&arc.place) {
            places.push(arc.place);
        }
    }
    let moved = |place, does| {
        let arc = arcs
            .iter()
            .position(|arc| arc.place == place && arc.does == does)?;
        Some((arcs[arc].amount, arc))
    };
    places
        .into_iter()
        .map(|place| {
            let (take, put) = (
                moved(place, AmountDoes::Take),
                moved(place, AmountDoes::Put),
            );
            let whole = |moved: Option<(AnyAmount, usize)>| match moved? {
                (AnyAmount::Whole(amount), arc) => Some((amount, arc)),
                (AnyAmount::Real(_), _) => None,
            };
            let real = |moved: Option<(AnyAmount, usize)>| match moved? {
                (AnyAmount::Real(amount), arc) => Some((amount, arc)),
                (AnyAmount::Whole(_), _) => None,
            };
            match take.or(put) {
                Some((AnyAmount::Whole(_), _)) => at(place, whole(take), whole(put)),
                _ => at(place, real(take), real(put)),
            }
        })
        .collect()
}
