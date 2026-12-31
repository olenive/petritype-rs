//! The arcs on a quantitative place, which take an amount there, read one,
//! survey what is there, are inhibited by an amount or put one: what a
//! transition declares, what the build refuses, how a firing is judged by
//! them, what it holds until it ends, and what a designer's function is handed
//! for one.
//!
//! Such an arc stands beside the typed tuples a transition function is made
//! of: the amount is fixed, or what is there, so the function neither chooses
//! it nor gives a result along it. A function that wants the number asks for the arc by its
//! name, [`Amount`], as it asks for a [`Param`](crate::Param).
//!
//! Whether a firing's fixed amounts fit depends on no token, so they are judged
//! once for each firing searched for, before anything is asked of a designer's
//! function ([`Moving::fit`]). An arc may name its amount instead, which its
//! transition's binding function gives: what a firing then moves is judged once
//! the function has answered, by each arc's own limits and then by the places',
//! and never adjusted. A read, a survey or an inhibitor that is not
//! met leaves no binding, as a take does that its own transition's read
//! forbids. A take that fits but for what other firings read waits: its
//! transition is enabled with degree 0, waiting for a free token. One its binding
//! function gave does not wait: it is held back.
//!
//! From its first moment a firing holds at each place what it takes, which is
//! out, the room for what it puts beyond that, which is coming, and what it
//! reads ([`QuantityHold`]); a survey and an inhibitor hold nothing. It holds
//! them under its id, through a reservation, waits between tries and every try,
//! until it lands, when the number changes once, or fails, when the number is
//! as if it had never been.
//! A function is handed numbers, which are copies, so what a firing took is
//! free as soon as it fails, also while its abandoned function runs on.

use std::any::{Any, TypeId, type_name};
use std::borrow::Borrow;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use crate::amount_given::{Given, Position};
use crate::amount_writes::{most_words, under_way_words};
use crate::arc::{ArcKind, Count, Does, InputArc, InputSpec, NamedArc, Reads, owned_token};
use crate::arc_limits::Contradiction;
use crate::binding_function::{BindingBound, Level};
use crate::builder::faults::{OfTransition, Part};
use crate::erased::ErasedCursor;
use crate::error::{AmountReadBy, CarrierNames, NotEnabledReason, PathStep};
use crate::guard::AskedInput;
use crate::ids::{Family, FiringId, PlaceId, QuantityRef, TransitionId};
use crate::net::{Net, slot_of};
use crate::param::{ParamSlot, param_slot};
use crate::place::{ErasedToken, PlaceSlot};
use crate::quantity::{
    AmountMoved, AnyBatchAmounts, BatchAmountsAt, ChosenBy, LeavesTooLittle, LimitRead,
    NamedAmountAt, PassedLimit, Quantity, QuantityBound, QuantityHeldBack, QuantityHold,
    QuantityLimits, QuantityStanding, QuantityTotals, as_much_as_fits, beyond, declared_amount,
    declared_inhibitor, declared_least, declared_limits, declared_read, each_time_and_at_the_least,
    larger, leaves_too_little, most_times, moves_nothing, passed_limit, settled_number, too_small,
    too_small_words, waits_for_a_read,
};
use crate::quantity_place::{
    AnyAmount, AnyLevel, AnyQuantity, HeldFrom, QuantityKind, QuantityPlace, place_words,
};
use crate::sealed::{ArcSealed, Gives, Handed};
use crate::transition::{ArgSource, Batch, Flight, TransitionBuilder, TransitionSlot};
use crate::wiring::Extract;

// ----- what a designer writes -----------------------------------------------------

/// What a function is handed for an arc at a quantitative place that it names: a
/// guard, a priority function and the transition function for one that takes,
/// reads or surveys an amount, and a [binding function](crate::BindingFunction)
/// for one that puts an amount too.
///
/// `Q` is the type of the place's number, `i64` or `f64`. A transition function
/// that asks for it with [`Amount`] takes it by value, and any other function by
/// reference.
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
/// let water = AmountArc { arc_amount: Some(0.5), level, at_least: 0.0, at_most: None };
/// assert!(half_full(&water));
/// # Ok::<(), LevelRefused<f64>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AmountArc<Q> {
    /// The arc's own number: what each firing takes, reads or puts, or, of a
    /// survey, what is present once the transition's own take and read there
    /// have gone. `None` for a number that is not settled yet, which a binding
    /// function alone meets: one it gives itself, or one left to the transition
    /// function.
    pub arc_amount: Option<Q>,
    /// The level of its place, as the transition's own arcs there leave it:
    /// what they take is gone from [`amount`](Level::amount) and the room that
    /// held given back, what they put is counted as [`coming`](Level::coming),
    /// and what they read is counted in [`reading`](Level::reading). To a binding
    /// function an amount it gives is no part of this, so
    /// [`available`](Level::available) is the most a take may be and
    /// [`room`](Level::room) the most a put may be. A transition function is
    /// handed it as it stood at its firing's first moment, in every try: the
    /// place may have moved on by the time a long function reads it.
    pub level: Level<Q>,
    /// The least that one firing moves through the arc, a net parameter as it
    /// stands; of a survey the least it hands. 0 where it declares none.
    pub at_least: Q,
    /// The most that one firing moves through the arc, a net parameter as it
    /// stands; `None` where it declares none.
    pub at_most: Option<Q>,
}

/// Asks, among a transition function's inputs, for an arc of its transition
/// that takes, reads or surveys an amount, by the arc's name: the function is handed an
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
///     |syrup: AmountArc<f64>| (format!("{:?} poured, {} left", syrup.arc_amount, syrup.level.amount),),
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

/// Asks, among a transition function's inputs, for an amount that its
/// transition's [binding function](crate::BindingFunction) gives, by the
/// amount's name: the function is handed the number, an `i64` or an `f64`, the
/// same in every try. Hidden: its name is not settled.
///
/// Written `AmountByName::<f64>::named("extent")` beside the arcs of tokens. A
/// function that wants the level of a place, or an arc's limits, asks for an arc
/// that moves the amount, with [`Amount`].
///
/// ```
/// use petritype::{AmountArc, AmountByName, BindingFunction, NetBuilder};
///
/// let mut b = NetBuilder::new();
/// let vat = b.quantitative_place::<f64>("Vat");
/// b.seed_amount(vat, 1.5);
/// let notes = b.place::<String>("Notes");
/// b.transition(
///     "Pour",
///     (AmountByName::<f64>::named("extent"),),
///     (notes.named("note"),),
///     |extent: f64| (format!("{extent} poured"),),
/// )
/// .amount_arc(vat.take_named("extent").named("vat"))
/// .binding_function(BindingFunction::function(
///     "half",
///     ("vat",),
///     ("extent",),
///     |vat: &AmountArc<f64>| Some((vat.level.available / 2.0,)),
/// ));
/// # b.build()?;
/// # Ok::<(), petritype::BuildError>(())
/// ```
///
/// A name that is no amount of the transition, or the other type of number, is
/// refused as the net is built.
#[doc(hidden)]
pub struct AmountByName<Q> {
    name: String,
    of: PhantomData<fn() -> Q>,
}

impl<Q: Quantity> AmountByName<Q> {
    /// Asks for the amount named `name`, a `Q`.
    pub fn named(name: impl Into<String>) -> Self {
        AmountByName {
            name: name.into(),
            of: PhantomData,
        }
    }
}

impl<Q> Clone for AmountByName<Q> {
    fn clone(&self) -> Self {
        AmountByName {
            name: self.name.clone(),
            of: PhantomData,
        }
    }
}

impl<Q> fmt::Debug for AmountByName<Q> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AmountByName<{}>({:?})", type_name::<Q>(), self.name)
    }
}

impl<Q: Quantity> ArcSealed for AmountByName<Q> {
    type Arg<'a> = Q;

    fn extract(inputs: &mut ErasedCursor<'_, '_>) -> Q {
        owned_token::<Q>(inputs.next())
    }

    fn describe(&self, out: &mut Vec<InputSpec>) {
        out.push(InputSpec::AmountByName {
            name: self.name.clone(),
            kind: Q::KIND,
        });
    }
}

impl<Q: Quantity> InputArc for AmountByName<Q> {}

impl<Q: Quantity> crate::sealed::AsyncArcSealed for AmountByName<Q> {
    type Owned = Q;

    fn extract_owned(inputs: &mut crate::erased::OwnedCursor<'_>) -> Q {
        crate::arc::owned_value::<Q>(inputs.take())
    }
}

/// It fills a field of a struct of inputs: `litres: AmountByName::named("extent")`.
impl<Q: Quantity> Reads<Q> for AmountByName<Q> {}

impl<'a, Q: Quantity> Extract<'a, Q> for AmountByName<Q> {
    fn extract(inputs: &mut ErasedCursor<'a, '_>) -> Q {
        <AmountByName<Q> as ArcSealed>::extract(inputs)
    }
}

/// What a firing does with an amount an event tells of it: takes it, reads it
/// and holds it until it ends, or puts it. A survey holds nothing and is not
/// told. Hidden: its name is not settled.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum AmountDoes {
    Take,
    Read,
    Put,
}

/// What an arc on a quantitative place does there: one transition has at most
/// one arc of each there. Hidden: its name is not settled.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AmountArcDoes {
    Take,
    Read,
    Survey,
    Inhibit,
    Put,
}

/// An arc on a quantitative place, before it is named: one of a fixed amount,
/// which [`QuantityRef::take`], [`read`](QuantityRef::read),
/// [`inhibit_from`](QuantityRef::inhibit_from) and [`put`](QuantityRef::put)
/// make, or, once it is named, a survey ([`QuantityRef::survey`]) or one that
/// names its amount ([`QuantityRef::take_named`]). Hidden: its name is not
/// settled.
#[doc(hidden)]
#[must_use = "an arc does nothing until a transition declares it, with `amount_arc`"]
#[derive(Debug, Clone, PartialEq)]
pub struct FixedAmountArc<Q> {
    place: QuantityRef<Q>,
    does: AmountArcDoes,
    /// Its amount, or a survey's least, `None` where that declares none.
    amount: Option<Q>,
    /// The name of its amount and its limits, where a binding function gives
    /// it; `None` of every other arc.
    names: Option<Named<Q>>,
}

/// The name of an amount a binding function gives and the limits one arc
/// declares for it.
#[derive(Debug, Clone, PartialEq)]
struct Named<Q> {
    amount: String,
    at_least: Option<BindingBound<Q>>,
    at_most: Option<BindingBound<Q>>,
}

/// An arc on a quantitative place that names its amount, before it is named
/// itself: what [`QuantityRef::take_named`] and [`QuantityRef::put_named`]
/// make. Hidden: its name is not settled.
#[doc(hidden)]
#[must_use = "an arc does nothing until a transition declares it, with `amount_arc`"]
#[derive(Debug, Clone, PartialEq)]
pub struct NamedAmountArc<Q> {
    place: QuantityRef<Q>,
    does: AmountArcDoes,
    names: Named<Q>,
}

/// An arc that surveys a quantitative place, before it is named: what
/// [`QuantityRef::survey`] makes. Hidden: its name is not settled.
#[doc(hidden)]
#[must_use = "an arc does nothing until a transition declares it, with `amount_arc`"]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AmountSurveyArc<Q> {
    place: QuantityRef<Q>,
    at_least: Option<Q>,
}

impl AmountArcDoes {
    /// Whether an arc that does so is an input arc of its transition.
    pub(crate) fn is_input(self) -> bool {
        self != AmountArcDoes::Put
    }

    /// Whether a function may be handed what it does.
    fn hands(self) -> bool {
        matches!(
            self,
            AmountArcDoes::Take | AmountArcDoes::Read | AmountArcDoes::Survey
        )
    }

    /// `"input"` or `"output"`.
    fn way(self) -> &'static str {
        if self.is_input() { "input" } else { "output" }
    }
}

impl<Q: Quantity> AmountSurveyArc<Q> {
    /// This arc with the least it hands: its transition is enabled only while
    /// it would hand at least that, a number of the place's own type, 0 and
    /// below included.
    pub fn at_least(self, at_least: Q) -> Self {
        AmountSurveyArc {
            at_least: Some(at_least),
            ..self
        }
    }

    /// This arc with its name, for
    /// [`TransitionBuilder::amount_arc`](crate::TransitionBuilder::amount_arc).
    pub fn named(self, name: impl Into<String>) -> NamedArc<FixedAmountArc<Q>> {
        self.place
            .arc(AmountArcDoes::Survey, self.at_least)
            .named(name)
    }
}

impl<Q: Quantity> NamedAmountArc<Q> {
    /// This arc with the least that one firing moves through it, a number of the
    /// place's own type, 0 or more, or a net parameter of that type; 0 unless
    /// declared. Where its binding function gives less nothing can move.
    pub fn at_least(mut self, at_least: impl Into<BindingBound<Q>>) -> Self {
        self.names.at_least = Some(at_least.into());
        self
    }

    /// This arc with the most that one firing moves through it, a number of the
    /// place's own type, above 0, or a net parameter of that type; none unless
    /// declared. Where its binding function gives more its transition is held
    /// back.
    pub fn at_most(mut self, at_most: impl Into<BindingBound<Q>>) -> Self {
        self.names.at_most = Some(at_most.into());
        self
    }

    /// This arc with its own name, for
    /// [`TransitionBuilder::amount_arc`](crate::TransitionBuilder::amount_arc).
    pub fn named(self, name: impl Into<String>) -> NamedArc<FixedAmountArc<Q>> {
        let arc = FixedAmountArc {
            names: Some(self.names),
            ..self.place.arc(self.does, None)
        };
        arc.named(name)
    }
}

impl<Q: Quantity> FixedAmountArc<Q> {
    /// This arc with its name, for
    /// [`TransitionBuilder::amount_arc`](crate::TransitionBuilder::amount_arc).
    pub fn named(self, name: impl Into<String>) -> NamedArc<Self> {
        NamedArc::new(name.into(), self)
    }
}

impl<Q: Quantity> QuantityRef<Q> {
    /// The arc on this place that does as `does`, of `amount`.
    fn arc(self, does: AmountArcDoes, amount: Option<Q>) -> FixedAmountArc<Q> {
        FixedAmountArc {
            place: self,
            does,
            amount,
            names: None,
        }
    }

    /// An arc that takes `amount` from this place in each firing: a number of
    /// the place's own type, above 0, the arc's weight. Named with `named`,
    /// it is declared with [`TransitionBuilder::amount_arc`], where an example
    /// is.
    pub fn take(self, amount: Q) -> FixedAmountArc<Q> {
        self.arc(AmountArcDoes::Take, Some(amount))
    }

    /// An arc that takes from this place, in each firing, the amount named
    /// `amount`, which its transition's
    /// [binding function](crate::BindingFunction) gives before the firing
    /// starts. Arcs of one transition that name one amount move the same. It may
    /// declare the least and the most that one firing moves through it,
    /// `.at_least(0.5).at_most(2.0)`, each a number of the place's own type or a
    /// net parameter of it. Named with `named` last, it is declared with
    /// [`TransitionBuilder::amount_arc`].
    ///
    /// ```
    /// use petritype::{NetBuilder, Parameter};
    ///
    /// let mut b = NetBuilder::new();
    /// let vat = b.quantitative_place::<f64>("Vat");
    /// let arc = vat
    ///     .take_named("extent")
    ///     .at_least(0.5)
    ///     .at_most(Parameter::named("load"))
    ///     .named("vat");
    /// ```
    ///
    /// An amount's name is that of no input arc of its transition and of no
    /// parameter of its net, and not `all`, `any` or `firing`.
    pub fn take_named(self, amount: impl Into<String>) -> NamedAmountArc<Q> {
        self.names(AmountArcDoes::Take, amount.into())
    }

    /// An arc that puts into this place, as each firing lands, the amount named
    /// `amount`, as [`take_named`](QuantityRef::take_named) takes one.
    pub fn put_named(self, amount: impl Into<String>) -> NamedAmountArc<Q> {
        self.names(AmountArcDoes::Put, amount.into())
    }

    fn names(self, does: AmountArcDoes, amount: String) -> NamedAmountArc<Q> {
        NamedAmountArc {
            place: self,
            does,
            names: Named {
                amount,
                at_least: None,
                at_most: None,
            },
        }
    }

    /// An arc that reads `amount` at this place, a number of the place's own
    /// type, above 0: a **read arc**. Its transition is enabled only while at
    /// least that much is present, whatever the minimum, and each firing holds
    /// it from its first moment until it ends: no take, a firing's or one from
    /// outside, leaves less. Reads are shared: of several the largest is held,
    /// not the sum. A take and a read of one transition add up.
    ///
    /// ```
    /// use petritype::NetBuilder;
    ///
    /// let mut b = NetBuilder::new();
    /// let vat = b.quantitative_place::<i64>("Vat");
    /// b.seed_amount(vat, 6);
    /// let look = b
    ///     .transition("Look", (), (), || ())
    ///     .amount_arc(vat.read(5).named("gauge"))
    ///     .waits_for_launch()
    ///     .id();
    /// let pour = b
    ///     .transition("Pour", (), (), || ())
    ///     .amount_arc(vat.take(3).named("syrup"))
    ///     .inline()
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// let reading = net.fire(look)?.expect("it is reserved");
    /// assert_eq!((net.level(vat).amount, net.level(vat).available), (6, 1));
    /// let status = net.transition_status(pour).unwrap();
    /// assert!(status.enabled && status.enabling_degree == 0, "it waits for the read to end");
    /// net.cancel(reading.id())?;
    /// net.fire(pour)?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn read(self, amount: Q) -> FixedAmountArc<Q> {
        self.arc(AmountArcDoes::Read, Some(amount))
    }

    /// An arc that hands what is present at its firing's first moment, once
    /// that firing's own take and read there have gone: a **survey arc**. It
    /// holds nothing, and refuses no write. With `at_least` its transition is
    /// enabled only while it would hand that much; with none it never holds
    /// its transition back, a number below 0 included.
    ///
    /// ```
    /// use petritype::{Amount, AmountArc, NetBuilder};
    ///
    /// let mut b = NetBuilder::new();
    /// let vat = b.quantitative_place::<i64>("Vat");
    /// b.seed_amount(vat, 10);
    /// let notes = b.place::<i64>("Notes");
    /// let taste = b
    ///     .transition(
    ///         "Taste",
    ///         (Amount::<i64>::named("rest"),),
    ///         (notes.named("note"),),
    ///         |rest: AmountArc<i64>| (rest.arc_amount.unwrap_or_default(),),
    ///     )
    ///     .amount_arc(vat.take(2).named("syrup"))
    ///     .amount_arc(vat.survey().at_least(1).named("rest"))
    ///     .inline()
    ///     .id();
    /// let mut net = b.build()?;
    /// net.fire(taste)?;
    /// let (note, _) = net.tokens(notes.id()).next().expect("a note");
    /// assert_eq!(net.token(notes.id(), note), Some(&8_i64));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn survey(self) -> AmountSurveyArc<Q> {
        AmountSurveyArc {
            place: self,
            at_least: None,
        }
    }

    /// An arc that enables its transition only while less than `amount` is
    /// present, a number of the place's own type, above 0: an **inhibitor
    /// arc**. What is out is not counted; what is read, or would be taken by
    /// its own firing, is. It holds nothing and hands nothing.
    ///
    /// ```
    /// use petritype::NetBuilder;
    ///
    /// let mut b = NetBuilder::new();
    /// let vat = b.quantitative_place::<f64>("Vat");
    /// let fill = b
    ///     .transition("Fill", (), (), || ())
    ///     .amount_arc(vat.inhibit_from(1.5).named("full"))
    ///     .amount_arc(vat.put(1.0).named("syrup"))
    ///     .inline()
    ///     .id();
    /// let mut net = b.build()?;
    /// net.fire(fill)?;
    /// net.fire(fill)?;
    /// assert!(net.fire(fill).is_err(), "2.0 is present");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn inhibit_from(self, amount: Q) -> FixedAmountArc<Q> {
        self.arc(AmountArcDoes::Inhibit, Some(amount))
    }

    /// An arc that puts `amount` into this place as each firing lands: a
    /// number of the place's own type, above 0, the arc's weight. Named with
    /// `named`, it is declared with [`TransitionBuilder::amount_arc`], where
    /// an example is.
    pub fn put(self, amount: Q) -> FixedAmountArc<Q> {
        self.arc(AmountArcDoes::Put, Some(amount))
    }
}

impl<F> TransitionBuilder<'_, F> {
    /// Gives the transition an arc on a quantitative place, made by the
    /// place's handle: one that [takes](QuantityRef::take) a fixed amount,
    /// [reads](QuantityRef::read) one, [surveys](QuantityRef::survey) what is
    /// there, is [inhibited](QuantityRef::inhibit_from) by an amount or
    /// [puts](QuantityRef::put) one, or one whose amount its binding function
    /// gives ([`take_named`](QuantityRef::take_named),
    /// [`put_named`](QuantityRef::put_named)).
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
    /// than is [available](Level::available), and what it puts, less what it
    /// takes there itself, is no more than the [room](Level::room). What a
    /// firing takes is out from its first moment, and room is kept for what
    /// it puts, until it ends; a failure gives both back. The transition
    /// function is handed the amount where it asks for it ([`Amount`]), and a
    /// guard or a priority function that names the arc an [`AmountArc`]. No
    /// result goes along such an arc: one whose amount the function gives stands
    /// among the transition's outputs ([`QuantityRef::put_by_function`]).
    ///
    /// # Errors
    ///
    /// [`build`](crate::NetBuilder::build) refuses an amount that is not
    /// finite or not above 0, that is no more than its place's
    /// [absolute tolerance](crate::NetBuilder::absolute_tolerance), and, taken or
    /// put, more than its capacity less its minimum; a read, or a survey's least,
    /// above the capacity; a second arc of the transition of the same kind at the
    /// same place; and arcs that take, read and survey more there in all than the
    /// capacity, telling every reason of the net at once. Of an amount that is
    /// named it refuses one that no binding function gives, one at places of two
    /// types, one named as an input arc of the transition or a parameter of the net
    /// is, and limits no firing could meet; and so is a parameter refused, when it
    /// is set, that would leave no such limits.
    ///
    /// # Panics
    ///
    /// If the arc's place came from another net, as for every arc.
    pub fn amount_arc<Q: Quantity>(&mut self, arc: NamedArc<FixedAmountArc<Q>>) -> &mut Self {
        let FixedAmountArc {
            place,
            does,
            amount,
            names,
        } = arc.arc().clone();
        let chosen = names.map(|names| {
            Box::new(ChosenAmount {
                named: Some(names.amount),
                at_least: names.at_least.map(|least| least.map(Q::any)),
                at_most: names.at_most.map(|most| most.map(Q::any)),
                rechecks: false,
                stand: (Q::ZERO.any(), None),
            })
        });
        let declared = DeclaredAmount {
            name: arc.name().to_owned(),
            place: place.id(),
            does,
            amount: amount.map(Q::any),
            chosen,
        };
        self.builder.record_amount(self.id(), place.net(), declared);
        self
    }
}

/// An arc of a net on a quantitative place, from [`Net::amount_arcs`]. Hidden: for the drawings, until
/// [`Net::arcs`](crate::Net::arcs) tells these too.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq)]
pub struct AmountArcInfo {
    pub name: String,
    pub transition: TransitionId,
    pub place: PlaceId,
    pub does: AmountArcDoes,
    /// Its fixed amount; of a survey its least, `None` where that declares
    /// none; `None` of an arc whose amount is chosen at each firing.
    pub amount: Option<AnyAmount>,
    /// The name of the amount, of an arc whose amount a binding function gives.
    pub named: Option<String>,
    /// The least of an arc whose amount is chosen at each firing, 0 where it
    /// declares none; `None` of every other arc.
    pub at_least: Option<BindingBound<AnyAmount>>,
    /// Whether it declares that least.
    pub declares_a_least: bool,
    /// The most of such an arc, `None` for any or none.
    pub at_most: Option<BindingBound<AnyAmount>>,
    /// Whether its limits are checked again as a firing lands.
    pub recheck_limits_when_landing: bool,
}

/// An amount a firing moves along one arc, or reads and holds until it ends,
/// as an event tells it. With serde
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
    /// Whether the firing takes it, reads it or puts it.
    pub does: AmountDoes,
    /// How much. Of an arc that leaves its amount to the transition function it
    /// is the most, for which room is kept, until `Landed` tells what the
    /// function gave; where the most is any the arc is told as it lands alone.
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
    pub(crate) does: AmountArcDoes,
    /// Its fixed amount; of a survey its least, `None` where that declares
    /// none; `None` of an arc whose amount is chosen at each firing.
    pub(crate) amount: Option<AnyAmount>,
    /// The limits of an arc whose amount is chosen at each firing; `None` for
    /// every other arc.
    pub(crate) chosen: Option<Box<ChosenAmount>>,
}

impl DeclaredAmount {
    /// The name of its amount, where its transition's binding function gives it.
    pub(crate) fn amount_name(&self) -> Option<&str> {
        self.chosen.as_ref()?.named.as_deref()
    }

    /// Whether an arc that takes always takes some: a fixed amount, or a named one
    /// with a least above 0 as it stands.
    pub(crate) fn always_takes(&self) -> bool {
        let least = self.chosen.as_ref().map(|chosen| chosen.stand.0);
        least.is_none_or(|least| match least {
            AnyAmount::Whole(least) => least > 0,
            AnyAmount::Real(least) => least > 0.0,
        })
    }

    /// Whether it leaves its amount to the transition function.
    fn is_left(&self) -> bool {
        (self.chosen.as_ref()).is_some_and(|chosen| chosen.named.is_none())
    }
}

/// The limits an arc declares whose amount is chosen at each firing.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ChosenAmount {
    /// The name of the amount, which the transition's binding function gives;
    /// `None` of one left to the transition function.
    pub(crate) named: Option<String>,
    /// The least as declared, `None` for 0.
    pub(crate) at_least: Option<AmountLimit>,
    /// The most as declared, `None` for any.
    pub(crate) at_most: Option<AmountLimit>,
    /// Whether what the transition function gives is within them as the firing
    /// lands too.
    pub(crate) rechecks: bool,
    /// The two as they stand, a net parameter read, as the place keeps them:
    /// set as the net is built, and again as such a parameter changes.
    pub(crate) stand: (AnyAmount, Option<AnyAmount>),
}

/// The least and the most of an arc whose amount is chosen at each firing.
pub(crate) type Limits = (AnyAmount, Option<AnyAmount>);

/// A limit of an arc of an amount: a number of its place's type, or the net
/// parameter of this name.
pub(crate) type AmountLimit = BindingBound<AnyAmount>;

impl ChosenAmount {
    /// The names of the parameters the limits read, the least's first.
    pub(crate) fn parameters(&self) -> impl Iterator<Item = &str> {
        let limits = [&self.at_least, &self.at_most];
        limits
            .into_iter()
            .flatten()
            .filter_map(BindingBound::parameter)
    }

    /// The least and the most for a drawing: a number as it stands, and a
    /// parameter by its name.
    fn shown(&self) -> (AmountLimit, Option<AmountLimit>) {
        let shown = |limit: Option<&AmountLimit>, stands| match limit {
            Some(named @ BindingBound::Parameter(_)) => named.clone(),
            _ => BindingBound::Number(stands),
        };
        let (least, most) = self.stand;
        (
            shown(self.at_least.as_ref(), least),
            most.map(|most| shown(self.at_most.as_ref(), most)),
        )
    }
}

/// What a transition does at quantitative places.
#[derive(Debug, Clone, Default)]
pub(crate) struct Amounts {
    /// Its arcs there, in the order declared.
    pub(crate) arcs: Vec<DeclaredAmount>,
    /// What each position among its transition's outputs as written is, an arc
    /// of tokens or one that leaves its amount to the function: empty where all
    /// are of tokens, and a position is then the arc's index among those.
    pub(crate) positions: Vec<Position>,
    /// The amounts its arcs name, which its binding function gives, in the order
    /// their arcs are declared, input arcs first. Empty until the net is built.
    pub(crate) named: Vec<NamedAmount>,
    /// The places they name, each with what a firing does there: those of the
    /// arcs that take in their order, then of those that put, and then the
    /// others. Empty until the net is built.
    at: Moves,
}

/// What one firing of a transition does at each quantitative place its arcs
/// name, one entry for each place: as the arcs declare it, or as it stood at
/// one firing's first moment, which that firing keeps until it ends. Shared, so
/// that a firing keeps it for the price of a count.
#[derive(Debug, Clone, Default)]
pub(crate) struct Moves(Arc<[AnyAmountAt]>);

/// The arcs of a transition on quantitative places with what one firing does
/// there.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Moving<'a> {
    arcs: &'a [DeclaredAmount],
    /// [`Amounts::named`].
    named: &'a [NamedAmount],
    at: &'a [AnyAmountAt],
}

/// An amount that arcs of a transition name, which its binding function gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NamedAmount {
    pub(crate) name: String,
    /// The arcs that move it, by their index in [`Amounts::arcs`], input arcs
    /// first, each in the order declared.
    pub(crate) arcs: Vec<usize>,
}

impl NamedAmount {
    /// The last arc that moves it.
    fn last(&self) -> Part {
        Part::Amount(self.arcs[self.arcs.len() - 1])
    }
}

/// What the arcs of one transition do at one place.
#[derive(Debug, Clone, Copy)]
struct AmountAt<Q> {
    place: PlaceId,
    /// What each firing takes there, and its arc's index in
    /// [`Amounts::arcs`].
    take: Option<(Q, usize)>,
    /// What each firing reads there, and its arc.
    read: Option<(Q, usize)>,
    /// The least its survey hands there, `None` where that declares none.
    at_least: Option<Q>,
    /// The amount its inhibitor arc there enables it below.
    inhibitor: Option<Q>,
    /// What each firing puts there, and its arc: the most, where that leaves
    /// its amount to the transition function, and `None` where the most is any,
    /// for which no room is kept.
    put: Option<(Q, usize)>,
    /// The arc that leaves its amount to the transition function, with its limits.
    left: Option<Left<Q>>,
    /// The amount its arc that takes there names, by its index in
    /// [`Amounts::named`], and that arc: `take` has the number once the binding
    /// function has given it.
    named_take: Option<(usize, usize)>,
    /// The same of the arc that puts there.
    named_put: Option<(usize, usize)>,
    /// What one time takes there, where a batch firing of several times does
    /// what is here: `take` and `put` are then those of every time.
    one_take: Option<Q>,
    /// What one time then puts there.
    one_put: Option<Q>,
    /// What each firing holds there until it ends; `None` where it only
    /// surveys the place or is inhibited by it.
    hold: Option<QuantityHold<Q>>,
}

/// An arc that leaves its amount to the transition function, by its index in
/// [`Amounts::arcs`], with its limits: as they stood at a firing's first moment,
/// where a firing keeps them.
#[derive(Debug, Clone, Copy)]
struct Left<Q> {
    arc: usize,
    limits: LeftLimits<Q>,
}

/// The least and the most of such an arc, the most `None` for any.
#[derive(Debug, Clone, Copy, PartialEq)]
struct LeftLimits<Q> {
    least: Q,
    most: Option<Q>,
}

impl<Q: Quantity> LeftLimits<Q> {
    /// `0.0..2.0`, as the arc is drawn.
    fn text(&self) -> String {
        let most = self.most.map_or_else(|| "any".to_owned(), Q::text);
        format!("{}..{most}", self.least.text())
    }
}

impl<Q: Quantity> PassedLimit<Q> {
    /// `above the at_most 2.0`, as a message tells the limit passed.
    fn words(&self) -> String {
        let limit = if self.least {
            "below the at_least"
        } else {
            "above the at_most"
        };
        format!("{limit} {}", self.limit.text())
    }

    /// What to declare for such an amount to be put.
    fn advice(&self) -> &'static str {
        if self.least {
            "to let it put less, declare a lower at_least on the arc, 0 for nothing"
        } else {
            "to let it put more, declare a higher at_most on the arc"
        }
    }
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

/// Compared for the check of what a net keeps: what two firings take, read and
/// put.
impl PartialEq for Moves {
    fn eq(&self, other: &Moves) -> bool {
        let figures = |at: &AnyAmountAt| {
            let moves = [AmountArcDoes::Take, AmountArcDoes::Read, AmountArcDoes::Put];
            moves.map(|does| of_its_type!(at, at => at.moved(does)))
        };
        let of = |moves: &Moves| moves.0.iter().map(figures).collect::<Vec<_>>();
        of(self) == of(other)
    }
}

/// What the firings an enabling degree counted already hold at the places of
/// their transition's amounts, beside what firings under way hold there: one
/// for each entry of [`Amounts::at`], none until one is counted.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct CountedAmounts(Vec<AnyTotals>);

/// What a designer's function is handed for an arc of an amount, or for the name
/// of an amount a binding function gave, whichever its type.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum AnyAmountArc {
    Whole(AmountArc<i64>),
    Real(AmountArc<f64>),
    Given(AnyAmount),
}

/// How many figures tell one [`AnyAmountArc`] from another.
pub(crate) const FIGURES: usize = 21;

impl AnyAmountArc {
    /// As a guard's or a priority function's input.
    pub(crate) fn as_any(&self) -> &dyn std::any::Any {
        match self {
            AnyAmountArc::Whole(arc) => arc,
            AnyAmountArc::Real(arc) => arc,
            AnyAmountArc::Given(AnyAmount::Whole(amount)) => amount,
            AnyAmountArc::Given(AnyAmount::Real(amount)) => amount,
        }
    }

    /// As one argument of a transition function, a copy of its own.
    pub(crate) fn token(self) -> ErasedToken {
        match self {
            AnyAmountArc::Whole(arc) => Arc::new(arc),
            AnyAmountArc::Real(arc) => Arc::new(arc),
            AnyAmountArc::Given(AnyAmount::Whole(amount)) => Arc::new(amount),
            AnyAmountArc::Given(AnyAmount::Real(amount)) => Arc::new(amount),
        }
    }

    /// Every figure of it, by which a question asked with it is known: its
    /// type, and then each figure, a `None` told apart from every number.
    pub(crate) fn figures(&self) -> [u64; FIGURES] {
        fn listed<Q: Copy>(
            arc: &AmountArc<Q>,
            kind: u64,
            bits: impl Fn(Q) -> u64,
        ) -> [u64; FIGURES] {
            let Level {
                amount,
                out,
                coming,
                minimum,
                capacity,
                available,
                room,
                reading,
                absolute_tolerance,
                relative_tolerance,
            } = arc.level;
            let there = |figure: Option<Q>| [figure.map_or(0, &bits), u64::from(figure.is_some())];
            let [capacity, has_capacity] = there(capacity);
            let [room, has_room] = there(room);
            let [reading, has_reading] = there(reading);
            let [absolute, has_absolute] = there(absolute_tolerance);
            let [relative, has_relative] = there(relative_tolerance);
            let [own, has_own] = there(arc.arc_amount);
            let [most, has_most] = there(arc.at_most);
            [
                kind,
                own,
                has_own,
                bits(arc.at_least),
                most,
                has_most,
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
                absolute,
                has_absolute,
                relative,
                has_relative,
            ]
        }
        match self {
            AnyAmountArc::Whole(arc) => listed(arc, 0, i64::cast_unsigned),
            AnyAmountArc::Real(arc) => listed(arc, 1, f64::to_bits),
            AnyAmountArc::Given(amount) => {
                let mut figures = [0; FIGURES];
                (figures[0], figures[1]) = match amount {
                    AnyAmount::Whole(amount) => (2, amount.cast_unsigned()),
                    AnyAmount::Real(amount) => (3, amount.to_bits()),
                };
                figures
            }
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

/// Which of an arc's `limits` the `amount` passes that its binding function gave
/// at the place at `place`, compared as an amount left to the transition function
/// is ([`passed_limit`]).
fn passed_by_given(
    places: &[PlaceSlot],
    place: PlaceId,
    amount: AnyAmount,
    limits: Limits,
) -> Option<AnyAmount> {
    fn of<Q: Quantity>(
        at: &QuantityLimits<Q>,
        amount: AnyAmount,
        (least, most): Limits,
    ) -> Option<AnyAmount> {
        let (amount, least) = (Q::of_any(amount)?, Q::of_any(least)?);
        let passed = passed_limit(at, amount, least, most.and_then(Q::of_any))?;
        Some(passed.limit.any())
    }
    match quantity_at(places, place).expect(HOLDS_A_NUMBER) {
        AnyQuantity::Whole(at) => of(at.limits(), amount, limits),
        AnyQuantity::Real(at) => of(at.limits(), amount, limits),
    }
}

/// What the place at `place` in `places` keeps, a port's as its subnet keeps it;
/// `None` for a place of tokens.
fn quantity_at(places: &[impl Borrow<PlaceSlot>], place: PlaceId) -> Option<&AnyQuantity> {
    slot_of(places, place)?.quantity.as_deref()
}

/// [`quantity_at`], for a change.
fn quantity_mut(places: &mut [PlaceSlot], place: PlaceId) -> &mut AnyQuantity {
    let slot = match places[place.0 as usize].meta.window {
        None => &mut places[place.0 as usize],
        Some(window) => {
            let subnet = places[window.subnet.0 as usize].subnet_net_mut();
            let subnet = subnet.expect("a window's subnet place holds its subnet, which no firing reads whole as another lands there");
            &mut subnet.places[window.port.0 as usize]
        }
    };
    slot.quantity.as_deref_mut().expect(HOLDS_A_NUMBER)
}

/// Whose a firing of the net the places are in is among those that hold
/// something at `place`: of the net around, where that is a port of a subnet.
fn held_from(places: &[impl Borrow<PlaceSlot>], place: PlaceId) -> HeldFrom {
    match places[place.0 as usize].borrow().meta.window {
        None => HeldFrom::ItsNet,
        Some(_) => HeldFrom::TheNetAround,
    }
}

/// The place at `place` in `places`, one of `Q`.
fn kept<Q: Quantity>(places: &[impl Borrow<PlaceSlot>], place: PlaceId) -> &QuantityPlace<Q> {
    quantity_at(places, place)
        .and_then(Q::of)
        .expect(HOLDS_A_NUMBER)
}

/// Why the place of an arc of an amount holds a number of its type.
const HOLDS_A_NUMBER: &str =
    "the handle an arc is made from names a quantitative place of its own type";

/// Why an arc whose given amount is judged has its limits beside its place.
const LEFT_TO_THE_FUNCTION: &str = "the arc leaves its amount to the transition function";

// ----- judging a firing -----------------------------------------------------------

/// Whether a firing's amounts fit their places.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AmountsFit {
    Fit,
    /// A read, a survey or an inhibitor is not met, or a take is one its own
    /// transition's read forbids and the minimum does not: there is no
    /// binding, whatever the limits.
    NotMet,
    /// A take or a put does not fit.
    Short,
}

/// Why an amount does not fit, before it is put in words.
enum Short<Q: Quantity> {
    /// The take of the arc at this index, for all of these reasons, where this
    /// stands; and what its transition reads there, by which arc.
    Take(
        usize,
        Vec<QuantityHeldBack<Q>>,
        QuantityStanding<Q>,
        Option<(Q, usize)>,
    ),
    /// The put of the arc at this index, where this stands before any arc of
    /// the firing, and what that takes there itself, if it does.
    Put(usize, QuantityHeldBack<Q>, QuantityStanding<Q>, Option<Q>),
}

impl<Q: AmountSealed> AmountAt<Q> {
    /// This as a batch firing of `times` times moves it: what is taken and what
    /// is put multiplied once, and what is read as it is. That is within the
    /// range: a net whose least would pass it is refused as it is built, and any
    /// other `times` is one that fitted.
    fn of_times(mut self, times: u64) -> Self {
        let whole = |arc: Option<(Q, usize)>| {
            arc.map(|(amount, arc)| (Q::within(amount.multiplied(times)), arc))
        };
        let one = |arc: Option<(Q, usize)>| arc.map(|(amount, _)| amount);
        (self.one_take, self.one_put) = (one(self.take), one(self.put));
        (self.take, self.put) = (whole(self.take), whole(self.put));
        self.settle(&[]);
        self
    }

    /// What one time of a batch firing does here, beside the firings `ahead`,
    /// for the most times to be worked out from; `None` where an inhibitor arc is
    /// not met. With `waits` what other firings read holds nothing back.
    fn of_a_batch(
        &self,
        places: &[PlaceSlot],
        ahead: Option<&AnyTotals>,
        waits: bool,
    ) -> Option<AnyBatchAmounts> {
        let mut standing = self.standing(places, ahead);
        let inhibitor = self.inhibitor;
        if inhibitor.is_some_and(|amount| standing.judge_inhibitor(amount).is_some()) {
            return None;
        }
        if waits {
            standing.reading = None;
        }
        let (take, read) = self.own();
        Some(Q::batch(BatchAmountsAt {
            standing,
            take,
            put: self.put.map(|(put, _)| put),
            read,
            at_least: self.at_least,
        }))
    }

    /// Takes, for each amount its arcs name, what the binding function `gave`.
    fn settle(&mut self, gave: &[AnyAmount]) {
        let given = |named: Option<(usize, usize)>| {
            named.and_then(|(named, arc)| Some((Q::of_any(gave[named])?, arc)))
        };
        self.take = self.take.or(given(self.named_take));
        self.put = self.put.or(given(self.named_put));
        let amount = |arc: Option<(Q, usize)>| arc.map(|(amount, _)| amount);
        let hold = QuantityHold::of_firing(amount(self.take), amount(self.put), amount(self.read));
        self.hold = self.hold.map(|_| hold);
    }

    /// What stands at the place, `ahead` what the firings hold where a count
    /// adds to them.
    fn standing(&self, places: &[PlaceSlot], ahead: Option<&AnyTotals>) -> QuantityStanding<Q> {
        let place = kept::<Q>(places, self.place);
        match ahead {
            None => place.standing(),
            Some(totals) if self.comes_before(places) => {
                let totals = place.with_the_net_around(Q::totals_of(totals));
                place.standing_with(&totals)
            }
            Some(totals) => place.standing_with(Q::totals_of(totals)),
        }
    }

    /// Whether one more firing comes before others that hold something there: it
    /// is of the place's own net, a port, and firings of the net around hold
    /// something. A count then adds up those of the own net, and
    /// [`standing`](Self::standing) the others after them.
    fn comes_before(&self, places: &[PlaceSlot]) -> bool {
        held_from(places, self.place) == HeldFrom::ItsNet
            && kept::<Q>(places, self.place).is_held_from_around()
    }

    /// What each firing moves or reads there along the arc that does as `does`,
    /// `None` for no such arc and for a most of any.
    fn moved(&self, does: AmountArcDoes) -> Option<AnyAmount> {
        let arc = match does {
            AmountArcDoes::Take => self.take,
            AmountArcDoes::Read => self.read,
            AmountArcDoes::Put => self.put,
            AmountArcDoes::Survey | AmountArcDoes::Inhibit => None,
        };
        arc.map(|(amount, _)| amount.any())
    }

    /// What the arcs take and what they read there.
    fn own(&self) -> (Option<Q>, Option<Q>) {
        let amount = |arc: Option<(Q, usize)>| arc.map(|(amount, _)| amount);
        (amount(self.take), amount(self.read))
    }

    /// Whether the read, the survey and the inhibitor are met by what stands
    /// there before the firing.
    fn met(&self, standing: &QuantityStanding<Q>) -> bool {
        let (take, read) = self.own();
        let read_met = || read.is_none_or(|read| standing.judge_read(read).is_none());
        let survey_met = || {
            let short = standing.judge_survey(self.at_least, take, read);
            short.is_none()
        };
        let enables = |amount| standing.judge_inhibitor(amount).is_none();
        read_met() && survey_met() && self.inhibitor.is_none_or(enables)
    }

    /// Every reason the take does not fit, none where it does; with `waits`,
    /// a fixed one that fits but for what other firings read does. One its binding
    /// function gave waits for nothing.
    fn take_reasons(
        &self,
        standing: &QuantityStanding<Q>,
        waits: bool,
    ) -> Vec<QuantityHeldBack<Q>> {
        let (Some(take), read) = self.own() else {
            return Vec::new();
        };
        let mut reasons = standing.judge_take(take.reckoned(), read, self.one_take);
        if waits && self.named_take.is_none() && waits_for_a_read(&reasons) {
            reasons.clear();
        }
        reasons
    }

    /// Why the take does not fit, where it does not, but for one that waits.
    fn take_short(&self, places: &[PlaceSlot]) -> Option<Short<Q>> {
        let standing = self.standing(places, None);
        let reasons = self.take_reasons(&standing, true);
        let (_, arc) = self.take?;
        (!reasons.is_empty()).then_some(Short::Take(arc, reasons, standing, self.read))
    }

    /// Whether the arcs are met there and what they move fits, beside the
    /// firings `ahead`; `waits` as for
    /// [`take_reasons`](Self::take_reasons).
    fn fits(&self, places: &[PlaceSlot], ahead: Option<&AnyTotals>, waits: bool) -> AmountsFit {
        let standing = self.standing(places, ahead);
        if !self.met(&standing) {
            return AmountsFit::NotMet;
        }
        match self.take_reasons(&standing, waits).first() {
            Some(first) if first.by == QuantityBound::OwnRead => AmountsFit::NotMet,
            Some(_) => AmountsFit::Short,
            None if self.put_short(places, ahead).is_some() => AmountsFit::Short,
            None => AmountsFit::Fit,
        }
    }

    /// Why the put, less what its firing takes there itself, does not fit,
    /// where it does not.
    fn put_short(&self, places: &[PlaceSlot], ahead: Option<&AnyTotals>) -> Option<Short<Q>> {
        let (put, arc) = self.put?;
        let (take, _) = self.own();
        if self.named_take.is_some() && take.is_none() {
            return None; // judged less the take, once that is given
        }
        let standing = self.standing(places, ahead);
        let one_time = self.one_put.map(|put| beyond(put, self.one_take));
        let held_back = standing.judge_put(put.reckoned(), take, one_time)?;
        Some(Short::Put(arc, held_back, standing, take))
    }

    /// The totals with one more firing of the transition, after all of them of
    /// its net.
    fn count(&self, places: &[PlaceSlot], ahead: Option<&AnyTotals>) -> AnyTotals {
        let own;
        let totals = match ahead {
            None if self.comes_before(places) => {
                own = kept::<Q>(places, self.place).totals_of_its_net();
                &own
            }
            None => {
                own = kept::<Q>(places, self.place).totals();
                &own
            }
            Some(totals) => Q::totals_of(totals),
        };
        Q::totals(match &self.hold {
            Some(hold) => totals.and_one_more(hold),
            None => *totals,
        })
    }

    /// What a function is handed for `arc`, of this place: with what is settled
    /// of what the transition's arcs do here counted.
    fn handed(
        &self,
        arc: &DeclaredAmount,
        places: &[PlaceSlot],
        ahead: Option<&AnyTotals>,
    ) -> AnyAmountArc {
        let (take, read) = self.own();
        let put = self.put.map(|(put, _)| put);
        let standing = self.standing(places, ahead);
        let arc_amount = match arc.does {
            AmountArcDoes::Take => take,
            AmountArcDoes::Read => read,
            AmountArcDoes::Survey => Some(standing.surveyed(take, read)),
            AmountArcDoes::Put => put.filter(|_| !arc.is_left()),
            AmountArcDoes::Inhibit => None,
        };
        let limits = arc.chosen.as_ref().map(|chosen| chosen.stand);
        let (at_least, at_most) = limits.map_or((self.at_least, None), |(least, most)| {
            (Q::of_any(least), most.and_then(Q::of_any))
        });
        let surveys = arc.does == AmountArcDoes::Survey || limits.is_some();
        Q::handed(AmountArc {
            arc_amount,
            level: standing.as_own_arcs_leave(take, put, read).level(),
            at_least: at_least.filter(|_| surveys).unwrap_or(Q::ZERO),
            at_most,
        })
    }

    /// The take that waits for what other firings read there, where it does.
    fn being_read(&self, places: &[PlaceSlot]) -> Option<AmountHeld> {
        let standing = self.standing(places, None);
        let reasons = self.take_reasons(&standing, false);
        let (_, arc) = self.take?;
        let [reason] = &reasons[..] else {
            return None;
        };
        (reason.by == QuantityBound::Read).then(|| {
            let reading = standing.reading.expect("a reason of what is read");
            AmountHeld {
                place: self.place,
                arc,
                asked: reason.asked.any(),
                present: Q::within(standing.amount).any(),
                reading: reading.any(),
                may: may_be_taken_words(reason.asked, reason.had),
            }
        })
    }

    /// Whether the take waits for what the firings that `counts` read there,
    /// were they the only ones that read.
    fn waits_for_reads_of(&self, places: &[PlaceSlot], counts: CountsAt<'_>) -> bool {
        let mut standing = self.standing(places, None);
        standing.reading = kept::<Q>(places, self.place).most_read(|by| counts(self.place, by));
        self.named_take.is_none() && waits_for_a_read(&self.take_reasons(&standing, false))
    }

    /// [`Moving::given`], at this place.
    fn given(
        &self,
        places: &[PlaceSlot],
        chosen: &ChosenAmount,
        gave: Option<AnyAmount>,
        by: FiringId,
    ) -> Result<AnyAmount, String> {
        let limits = kept::<Q>(places, self.place).limits();
        let began = self.left.expect(LEFT_TO_THE_FUNCTION).limits;
        let (least, most) = chosen.stand;
        let now = LeftLimits {
            least: Q::of_any(least).expect(HOLDS_A_NUMBER),
            most: most.and_then(Q::of_any),
        };
        let gives = gave.map_or_else(|| "nothing".to_owned(), |gave| gave.to_string());
        let gives = format!("this firing gave {gives} along it");
        let refused = |why: String| {
            if now == began {
                format!(
                    "declares {} for each firing, and {gives}: {why}",
                    began.text()
                )
            } else {
                format!(
                    "declared {} as this firing began, and {gives}: {why}",
                    began.text()
                )
            }
        };
        let gave = gave.and_then(Q::of_any).unwrap_or(Q::ZERO);
        let amount =
            settled_number(gave, "the amount").map_err(|unfit| refused(unfit.to_string()))?;
        if amount < Q::ZERO {
            return Err(refused("an arc puts 0 or more".to_owned()));
        }
        let passed = |by: LeftLimits<Q>| passed_limit(limits, amount, by.least, by.most);
        let rechecks = chosen.rechecks && now != began;
        let (first, later) = (passed(began), rechecks.then(|| passed(now)).flatten());
        let (declared, stand) = (began.text(), now.text());
        match (first, later) {
            (None, None) => {}
            (Some(first), _) if now == began => return Err(refused(first.advice().to_owned())),
            (Some(first), _) if !rechecks => {
                return Err(format!(
                    "declared {declared} as this firing began, and {gives}, {}: a limit set \
                     meanwhile applies from the next firing, which may put {stand}",
                    first.words()
                ));
            }
            (first, later) => {
                let told = match (first, later) {
                    (Some(first), Some(later)) if first == later => first.words(),
                    _ => {
                        let first = first.map(|first| format!("{} it began with", first.words()));
                        let later = later.map(|later| format!("{} set meanwhile", later.words()));
                        let told: Vec<String> = first.into_iter().chain(later).collect();
                        told.join(" and ")
                    }
                };
                return Err(format!(
                    "declared {declared} as this firing began and declares {stand} as it lands, \
                     and {gives}, {told}: with recheck_limits_when_landing an amount is within both"
                ));
            }
        }
        match self.past_the_room(places, (amount, began.most), by) {
            Some(why) => Err(refused(why)),
            None => Ok(amount.any()),
        }
    }

    /// Why `amount`, which the firing `by` puts along an arc whose `most` is any,
    /// and so with no room kept for it, does not fit, in words; `None` where it
    /// does, or where room was kept.
    fn past_the_room(
        &self,
        places: &[PlaceSlot],
        (amount, most): (Q, Option<Q>),
        by: FiringId,
    ) -> Option<String> {
        let place = kept::<Q>(places, self.place);
        // What the firing took there is taken off the put, asked only where it matters.
        if most.is_some() || amount <= place.standing().room() {
            return None;
        }
        let by = (held_from(places, self.place), by.get());
        let (standing, took) = place.as_it_lands(by);
        let held_back = standing.judge_given_put(amount, Some(took))?;
        let (most, ends) = most_words(*place.limits());
        let beside = if took == Q::ZERO {
            String::new()
        } else {
            format!(" beyond the {} the firing took there", took.text())
        };
        Some(format!(
            "place {:?} {most}{ends} and has room for {}{beside}",
            places[self.place.0 as usize].meta.name,
            held_back.had.text()
        ))
    }

    fn place_mut<'p>(&self, places: &'p mut [PlaceSlot]) -> &'p mut QuantityPlace<Q> {
        self.of_its_type_mut(quantity_mut(places, self.place))
    }

    /// `place`, this place's, as one of `Q`.
    fn of_its_type<'p>(&self, place: &'p AnyQuantity) -> &'p QuantityPlace<Q> {
        Q::of(place).expect(HOLDS_A_NUMBER)
    }

    /// [`of_its_type`](Self::of_its_type), for a change.
    fn of_its_type_mut<'p>(&self, place: &'p mut AnyQuantity) -> &'p mut QuantityPlace<Q> {
        Q::of_mut(place).expect(HOLDS_A_NUMBER)
    }

    /// The firing `by` ended at `place`, this place: it `landed`, putting what
    /// its function gave where its arc leaves that to it, or it failed. Gives the
    /// number the place has to keep then, where that is another.
    fn let_go(
        &self,
        place: &QuantityPlace<Q>,
        by: (HeldFrom, u64),
        landed: Option<&Given>,
    ) -> Option<Q> {
        let put = landed.map(|given| match self.left {
            None => self.put.map(|(put, _)| put),
            Some(left) => given.along(left.arc).and_then(Q::of_any),
        });
        place.let_go(by, put)
    }
}

/// A take that waits for what other firings read at its place
/// ([`Amounts::being_read`]).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AmountHeld {
    pub(crate) place: PlaceId,
    /// Its arc, by its index in [`Amounts::arcs`].
    arc: usize,
    /// How much it takes.
    pub(crate) asked: AnyAmount,
    pub(crate) present: AnyAmount,
    /// The most that is being read.
    pub(crate) reading: AnyAmount,
    /// `so 1 may be taken and not the 3`.
    may: String,
}

impl AmountHeld {
    /// What follows the place in the words that `transition` waits for it, by
    /// whether the firing that reads it is `between_tries`.
    pub(crate) fn words(&self, transition: &TransitionSlot, between_tries: bool) -> String {
        let amounts = transition.amounts.iter().flat_map(|amounts| &amounts.arcs);
        let arc = amounts.map(|arc| &arc.name).nth(self.arc);
        let arc = arc.expect("it is an arc of that transition");
        let (_, until) = crate::error::reads_until(between_tries);
        let ended = if between_tries { "ended" } else { "landed" };
        format!(
            " holds, {until}, {} of input arc {arc:?}. Fire it again once that firing has {ended}",
            self.may
        )
    }
}

/// Which of the firings that hold something at a quantitative place count.
type CountsAt<'a> = &'a dyn Fn(PlaceId, (HeldFrom, u64)) -> bool;

/// How the words end that say `asked` may not be taken, and `had` may, before
/// the arc that asks.
fn may_be_taken_words<Q: Quantity>(asked: Q, had: Q) -> String {
    format!(
        "so {} may be taken and not the {}",
        had.text(),
        asked.text()
    )
}

impl<Q: Quantity> Short<Q> {
    /// As a status and a refusal to fire tell it: ``place "Vat" keeps 1.0 and
    /// holds 1.5, so 0.5 may be taken and not the 0.75 of input arc "syrup"``,
    /// say, a take with every further reason beside it.
    fn reason(&self, amounts: Moving<'_>, places: &[PlaceSlot]) -> NotEnabledReason {
        let told = |at: usize| {
            let DeclaredAmount { name, place, .. } = &amounts.arcs[at];
            let of_place = places[place.0 as usize].meta.name.clone();
            (name.clone(), *place, of_place)
        };
        match self {
            Short::Take(at, reasons, standing, own_read) => {
                let present = Q::within(standing.amount).text();
                let mut told = reasons.iter().map(|held_back| {
                    let (arc, place, name) = told(*at);
                    let may = may_be_taken_words(held_back.asked, held_back.had);
                    let may = format!("{may} of input arc {arc:?}");
                    let (asked, had) = (held_back.asked.any(), held_back.had.any());
                    match held_back.by {
                        QuantityBound::OwnRead => {
                            let (read, by) = own_read.expect("a reason of its own read");
                            let why = format!(
                                "input arc {:?} of the same transition reads {} of the {present} \
                                 that place {name:?} holds, {may}",
                                amounts.arcs[by].name,
                                read.text()
                            );
                            let why = why.into();
                            NotEnabledReason::AmountOwnRead {
                                arc,
                                place,
                                name,
                                asked,
                                had,
                                why,
                            }
                        }
                        QuantityBound::Read => {
                            let reading = standing.reading.expect("a reason of what is read");
                            let why = format!(
                                "firings read {} of the {present} that place {name:?} holds, {may}",
                                reading.text()
                            );
                            let why = why.into();
                            NotEnabledReason::AmountRead {
                                arc,
                                place,
                                name,
                                asked,
                                had,
                                why,
                            }
                        }
                        _ => {
                            let minimum = standing.limits.minimum.text();
                            let small = -held_back.asked.reckoned();
                            let why = if too_small(standing.number, small) {
                                let amount = held_back.asked.text();
                                let amount = format!("the {amount} of input arc {arc:?}");
                                too_small_words(&amount, held_back.had, &format!("place {name:?}"))
                            } else {
                                format!("place {name:?} keeps {minimum} and holds {present}, {may}")
                            };
                            let why = why.into();
                            NotEnabledReason::AmountKeepsMinimum {
                                arc,
                                place,
                                name,
                                asked,
                                had,
                                why,
                                also: Box::default(),
                            }
                        }
                    }
                });
                let mut first = told.next().expect("a take that is short has a reason");
                if let NotEnabledReason::AmountKeepsMinimum { also, .. } = &mut first {
                    also.extend(told);
                }
                first
            }
            Short::Put(at, held_back, standing, taken) => {
                let (arc, place, name) = told(*at);
                let present = Q::within(standing.amount).text();
                let (most, ends) = most_words(standing.limits);
                let asked = held_back.asked.text();
                let beyond = match taken {
                    None => format!("{asked} of output arc {arc:?}"),
                    Some(taken) => format!(
                        "{asked} that output arc {arc:?} puts beyond the {} the firing takes there",
                        taken.text()
                    ),
                };
                let why = if too_small(standing.number, held_back.asked.reckoned()) {
                    let of_place = format!("place {name:?}");
                    too_small_words(&format!("the {beyond}"), held_back.had, &of_place)
                } else {
                    format!(
                        "place {name:?} {most}{ends} and holds {present}{}, so it has room for {} \
                         and not for the {beyond}",
                        under_way_words(standing),
                        held_back.had.text()
                    )
                };
                NotEnabledReason::NoRoomForAmount {
                    arc,
                    place,
                    name,
                    asked: held_back.asked.any(),
                    had: held_back.had.any(),
                    why: why.into(),
                }
            }
        }
    }
}

impl Amounts {
    /// Those of a transition with these arcs, declared among its outputs, where
    /// each position is as `positions` has it.
    pub(crate) fn of(arcs: Vec<DeclaredAmount>, positions: Vec<Position>) -> Self {
        Amounts {
            arcs,
            positions,
            named: Vec::new(),
            at: Moves::default(),
        }
    }

    /// The arcs with what each declares.
    pub(crate) fn as_declared(&self) -> Moving<'_> {
        self.of_a_firing(&self.at)
    }

    /// The arcs with what one firing does, `moves`.
    pub(crate) fn of_a_firing<'a>(&'a self, moves: &'a Moves) -> Moving<'a> {
        Moving {
            arcs: &self.arcs,
            named: &self.named,
            at: &moves.0,
        }
    }

    /// What a firing does whose binding function `gave` this for each amount the
    /// arcs name, in their order.
    pub(crate) fn given_by_function(&self, gave: &[AnyAmount]) -> Moves {
        let mut at = self.at.0.to_vec();
        for at in &mut at {
            of_its_type!(at, at => at.settle(gave));
        }
        Moves(at.into())
    }

    /// Whether an amount the binding function `gave` is below the least of an arc
    /// that moves it, so that nothing can move.
    pub(crate) fn below_a_least(&self, places: &[PlaceSlot], gave: &[AnyAmount]) -> bool {
        let mut arcs = self.arcs_given(gave);
        arcs.any(|(arc, amount)| {
            let chosen = arc.chosen.as_ref();
            let limits = chosen.map(|chosen| (chosen.stand.0, None));
            let passed = |limits| passed_by_given(places, arc.place, amount, limits);
            limits.and_then(passed).is_some()
        })
    }

    /// What the standard binding function "as much as fits" gives for the one
    /// amount the arcs name, beside the firings `counted`: the largest that fits
    /// at every arc that names it, up to the smallest of their mosts, or `None`,
    /// that nothing can move, where that is below the largest of their leasts
    /// ([`as_much_as_fits`]). Where no limit is looked at, that least: it gives
    /// what fits, so only its least can fail to.
    pub(crate) fn as_much_as_fits(
        &self,
        places: &[PlaceSlot],
        counted: &CountedAmounts,
        limits: bool,
    ) -> Option<AnyAmount> {
        fn of<Q: AmountSealed>(
            amounts: &Amounts,
            at: impl Iterator<Item = (AmountAt<Q>, QuantityStanding<Q>)>,
            limits: bool,
        ) -> Option<AnyAmount> {
            let chosen = amounts.named[0].arcs.iter();
            let stands = chosen.filter_map(|&arc| Some(amounts.arcs[arc].chosen.as_ref()?.stand));
            let leasts = stands.filter_map(|(least, _)| Q::of_any(least));
            let least = leasts.reduce(larger).unwrap_or(Q::ZERO);
            if !limits {
                return Some(least.any());
            }
            let most = amounts.smallest_most(0).and_then(Q::of_any);
            let named: Vec<NamedAmountAt<Q>> = at
                .filter(|(at, _)| at.named_take.or(at.named_put).is_some())
                .map(|(at, standing)| {
                    let (take, read) = at.own();
                    let put = at.put.map(|(put, _)| put);
                    NamedAmountAt {
                        standing: standing.as_own_arcs_leave(None, put, read),
                        takes: at.named_take.is_some(),
                        puts: at.named_put.is_some(),
                        fixed_take: take,
                    }
                })
                .collect();
            let fits = as_much_as_fits(&named, least, most);
            let fits = fits.expect("the build checked that something bounds the amount");
            fits.map(Q::any)
        }
        let at = || self.at.0.iter().enumerate();
        // One amount is of one kind, and a place of the other kind has none of it.
        match self.kind_at(self.named[0].arcs[0]) {
            QuantityKind::Whole => {
                let of_it = at().filter_map(|(index, at)| match at {
                    AnyAmountAt::Whole(at) => {
                        Some((*at, at.standing(places, counted.0.get(index))))
                    }
                    AnyAmountAt::Real(_) => None,
                });
                of(self, of_it, limits)
            }
            QuantityKind::Real => {
                let of_it = at().filter_map(|(index, at)| match at {
                    AnyAmountAt::Real(at) => Some((*at, at.standing(places, counted.0.get(index)))),
                    AnyAmountAt::Whole(_) => None,
                });
                of(self, of_it, limits)
            }
        }
    }

    /// The smallest most of the arcs that move the amount at `named`, `None` where
    /// none declares one.
    pub(crate) fn smallest_most(&self, named: usize) -> Option<AnyAmount> {
        let arcs = self.named[named].arcs.iter();
        let mosts = arcs.filter_map(|&arc| self.arcs[arc].chosen.as_ref()?.stand.1);
        mosts.reduce(AnyAmount::smaller)
    }

    /// Each arc that names an amount, with what the binding function `gave` for
    /// it: the amounts in their order, and the arcs of each in theirs.
    fn arcs_given(&self, gave: &[AnyAmount]) -> impl Iterator<Item = (&DeclaredAmount, AnyAmount)> {
        let named = self.named.iter().zip(gave.iter().copied());
        named.flat_map(move |(named, amount)| {
            named.arcs.iter().map(move |&arc| (&self.arcs[arc], amount))
        })
    }

    /// Whether what a guard is handed for `asked` depends on an amount the
    /// binding function gives: such an amount, or an arc on a place where one is
    /// moved.
    pub(crate) fn is_given_late(&self, asked: &AskedInput) -> bool {
        match asked {
            AskedInput::Given(_) => true,
            AskedInput::Amount(arc) => {
                let at = &self.at.0[self.as_declared().index_at(*arc)];
                of_its_type!(at, at => at.named_take.or(at.named_put).is_some())
            }
            AskedInput::Arc(_) | AskedInput::Param(_) => false,
        }
    }

    /// Whether an arc leaves its amount to the transition function.
    pub(crate) fn leaves_any(&self) -> bool {
        self.arcs.iter().any(DeclaredAmount::is_left)
    }

    /// What a firing keeps that begins now.
    pub(crate) fn moves(&self) -> &Moves {
        &self.at
    }

    /// Each place it has an arc on.
    pub(crate) fn places(&self) -> impl Iterator<Item = PlaceId> + '_ {
        self.at.0.iter().map(|at| of_its_type!(at, at => at.place))
    }

    // ----- what a function is handed ------------------------------------------

    /// The index, for [`handed`](Self::handed), of the arc named `name`, one
    /// that takes, reads or surveys, with what it hands a function; `None` for
    /// no such arc.
    pub(crate) fn asked(&self, name: &str) -> Option<(usize, Handed)> {
        let hands = |arc: &DeclaredAmount| arc.name == name && arc.does.hands();
        let arc = self.arcs.iter().position(hands)?;
        Some((arc, self.handed_for(arc)))
    }

    /// The index of the arc named `name` that a binding function is handed, with
    /// what that is: as [`asked`](Self::asked) has it, or an output arc, where no
    /// input arc has the name.
    pub(crate) fn asked_by_binding(&self, name: &str) -> Option<(usize, Handed)> {
        self.asked(name).or_else(|| {
            let puts = |arc: &DeclaredAmount| arc.name == name && !arc.does.is_input();
            let arc = self.arcs.iter().position(puts)?;
            Some((arc, self.handed_for(arc)))
        })
    }

    /// The index of the amount named `name`, which a binding function gives, with
    /// what a guard or a priority function is handed for it: the number.
    pub(crate) fn asked_as_given(&self, name: &str) -> Option<(usize, Handed)> {
        let named = self.named.iter().position(|named| named.name == name)?;
        let (type_id, type_name) = match self.kind_at(self.named[named].arcs[0]) {
            QuantityKind::Whole => (TypeId::of::<i64>(), "i64"),
            QuantityKind::Real => (TypeId::of::<f64>(), "f64"),
        };
        let handed = Handed {
            list: false,
            type_id,
            type_name,
        };
        Some((named, handed))
    }

    /// The type of number at the place of the arc at `arc`.
    fn kind_at(&self, arc: usize) -> QuantityKind {
        match self.at.0[self.as_declared().index_at(arc)] {
            AnyAmountAt::Whole(_) => QuantityKind::Whole,
            AnyAmountAt::Real(_) => QuantityKind::Real,
        }
    }

    /// What a function is handed for the arc at `arc`.
    fn handed_for(&self, arc: usize) -> Handed {
        let (type_id, type_name) = match self.kind_at(arc) {
            QuantityKind::Whole => handed_type::<i64>(),
            QuantityKind::Real => handed_type::<f64>(),
        };
        Handed {
            list: false,
            type_id,
            type_name,
        }
    }

    /// Whether the arc at `arc` is a survey arc.
    pub(crate) fn surveys(&self, arc: usize) -> bool {
        self.arcs[arc].does == AmountArcDoes::Survey
    }

    /// Whether the arc named `name` is an inhibitor arc, which hands nothing.
    pub(crate) fn inhibits(&self, name: &str) -> bool {
        let inhibitor = |arc: &DeclaredAmount| arc.does == AmountArcDoes::Inhibit;
        self.arcs
            .iter()
            .any(|arc| arc.name == name && inhibitor(arc))
    }

    /// What the input arc named `name` is, as an arc of tokens that does the
    /// same would be: of one token where it moves or reads an amount, of all
    /// where it surveys. `None` for no such arc.
    pub(crate) fn kind_of(&self, name: &str) -> Option<ArcKind> {
        let input = |arc: &&DeclaredAmount| arc.name == name && arc.does.is_input();
        let (does, count) = match self.arcs.iter().find(input)?.does {
            AmountArcDoes::Take => (Does::Take, Count::One),
            AmountArcDoes::Read => (Does::Read, Count::One),
            AmountArcDoes::Survey => (
                Does::Read,
                Count::All {
                    at_least: 0,
                    at_most: None,
                },
            ),
            AmountArcDoes::Inhibit => (Does::Inhibit, Count::One),
            AmountArcDoes::Put => return None,
        };
        Some(ArcKind { does, count })
    }
}

/// A batch firing.
impl Amounts {
    /// What a batch firing of `times` times does: each take and each put
    /// multiplied once. A read, a survey and an inhibitor arc act once.
    pub(crate) fn of_times(&self, times: u64) -> Moves {
        if times == 1 {
            return self.at.clone();
        }
        let whole = |at: &AnyAmountAt| match at {
            AnyAmountAt::Whole(at) => AnyAmountAt::Whole(at.of_times(times)),
            AnyAmountAt::Real(at) => AnyAmountAt::Real(at.of_times(times)),
        };
        Moves(self.at.0.iter().map(whole).collect())
    }

    /// The most times, up to `limit`, that a batch firing fits its quantitative
    /// places beside the firings `counted` ([`most_times`]); 0 where not even
    /// `least` times do, or where an inhibitor arc is not met. With `waits` what
    /// other firings read holds nothing back.
    pub(crate) fn most_times(
        &self,
        places: &[PlaceSlot],
        counted: &CountedAmounts,
        waits: bool,
        (limit, least): (u64, u64),
    ) -> u64 {
        let of = |(index, at): (usize, &AnyAmountAt)| of_its_type!(at, at => at.of_a_batch(places, counted.0.get(index), waits));
        let there: Option<Vec<AnyBatchAmounts>> = self.at.0.iter().enumerate().map(of).collect();
        let times = there.map_or(0, |there| most_times(&there, limit, least));
        if times < least { 0 } else { times }
    }

    /// Whether an arc of a real place takes from it and another puts into it,
    /// where rounding may let more times of a batch firing fit and fewer not.
    pub(crate) fn rounds(&self) -> bool {
        let rounds = |at: &AnyAmountAt| match at {
            AnyAmountAt::Real(at) => at.take.is_some() && at.put.is_some(),
            AnyAmountAt::Whole(_) => false,
        };
        self.at.0.iter().any(rounds)
    }

    /// What holds a batch firing of the least of `batch` back, told with the
    /// amounts of that firing, or `None` where it fits, or where one of more times
    /// does. What other firings read holds nothing back.
    pub(crate) fn batch_held_back(
        &self,
        places: &[PlaceSlot],
        batch: Batch,
    ) -> Option<NotEnabledReason> {
        let least = self.of_times(batch.at_least);
        let short = self.of_a_firing(&least).held_back(places)?;
        let bounds = (batch.most(), batch.at_least);
        let more = self.most_times(places, &CountedAmounts::default(), true, bounds);
        (more == 0).then_some(short)
    }

    /// Whether what a batch firing of the least of `batch` reads, surveys and is
    /// inhibited by is met, whatever it takes and puts: where it is not there is
    /// no binding, whatever the limits.
    pub(crate) fn least_is_met(&self, places: &[PlaceSlot], batch: Batch) -> bool {
        let least = self.of_times(batch.at_least);
        let counted = CountedAmounts::default();
        self.of_a_firing(&least).fit(places, &counted, true) != AmountsFit::NotMet
    }
}

impl Moving<'_> {
    /// Whether a firing takes an amount or puts one, so that one more of them
    /// finds less there.
    pub(crate) fn move_any(&self) -> bool {
        let moves =
            |at: &AnyAmountAt| of_its_type!(at, at => at.take.is_some() || at.put.is_some());
        self.at.iter().any(moves)
    }

    /// The first arc that moves more than its most of an amount the binding
    /// function gave: of the first such amount, in the order their arcs are
    /// declared. With the amount and the most. No change of a place would let it
    /// go.
    fn above_a_most(
        &self,
        places: &[PlaceSlot],
    ) -> Option<(&DeclaredAmount, AnyAmount, AnyAmount)> {
        let mut arcs = self.named.iter().flat_map(|named| &named.arcs);
        arcs.find_map(|&at| {
            let arc = &self.arcs[at];
            let (_, most) = arc.chosen.as_ref()?.stand;
            let place = &self.at[self.index_at(at)];
            let amount = of_its_type!(place, at => at.moved(arc.does))?;
            // The least is judged before, and is told as nothing to move.
            let limits = (amount, Some(most?));
            let most = passed_by_given(places, arc.place, amount, limits)?;
            Some((arc, amount, most))
        })
    }

    /// The amount at `named` among those the arcs name, as the binding function
    /// gave it.
    pub(crate) fn given_as(&self, named: usize) -> AnyAmount {
        let arc = self.named[named].arcs[0];
        let at = &self.at[self.index_at(arc)];
        let amount = of_its_type!(at, at => at.moved(self.arcs[arc].does));
        amount.expect("a function asks for it once it is given")
    }

    /// Whether what a guard that asks for `asked` is handed of amounts fits,
    /// beside the firings `counted`: each arc it names, and each arc that moves an
    /// amount it names.
    pub(crate) fn fit_a_guard(
        &self,
        places: &[PlaceSlot],
        asked: &[AskedInput],
        counted: &CountedAmounts,
    ) -> bool {
        let above = self.above_a_most(places).map(|(arc, ..)| arc.place);
        let fits =
            |arc: usize| above != Some(self.arcs[arc].place) && self.fits_at(places, arc, counted);
        asked.iter().all(|asked| match asked {
            AskedInput::Amount(arc) => fits(*arc),
            AskedInput::Given(named) => self.named[*named].arcs.iter().all(|&arc| fits(arc)),
            AskedInput::Arc(_) | AskedInput::Param(_) => true,
        })
    }

    /// Whether each amount a firing takes or puts is nothing at its place, or
    /// too small to change the number there. A batch transition is asked with what
    /// one time moves.
    pub(crate) fn moves_nothing(&self, places: &[PlaceSlot]) -> bool {
        /// What is taken and what is put there, but for what is too small.
        fn moved<Q: AmountSealed>(
            at: &AmountAt<Q>,
            places: &[PlaceSlot],
        ) -> (QuantityLimits<Q>, [Option<Q>; 2]) {
            let place = kept::<Q>(places, at.place);
            let moves = |arc: Option<(Q, usize)>, change: fn(Q::Reckoned) -> Q::Reckoned| {
                let (amount, _) = arc?;
                let changes = !too_small(place.number(), change(amount.reckoned()));
                changes.then_some(amount)
            };
            let taken = moves(at.take, |amount| -amount);
            (*place.limits(), [taken, moves(at.put, |amount| amount)])
        }
        let of = |at: &AnyAmountAt| match at {
            AnyAmountAt::Whole(at) => {
                let (limits, moves) = moved(at, places);
                moves.map(|amount| Some(AmountMoved::Whole(limits, amount?)))
            }
            AnyAmountAt::Real(at) => {
                let (limits, moves) = moved(at, places);
                moves.map(|amount| Some(AmountMoved::Real(limits, amount?)))
            }
        };
        moves_nothing(self.at.iter().flat_map(of).flatten())
    }

    /// The amount the function of the firing `by` `gave` along the arc at
    /// `arc`, which leaves it to the function, as the place keeps it, `None`
    /// for nothing given; or why it is not put there, in words that follow the
    /// arc's name. It is judged by the limits this firing began with, and, where
    /// `chosen`, the arc's own, are checked again as it lands, by those as they
    /// stand too.
    pub(crate) fn given(
        &self,
        places: &[PlaceSlot],
        arc: usize,
        chosen: &ChosenAmount,
        gave: Option<AnyAmount>,
        by: FiringId,
    ) -> Result<AnyAmount, String> {
        of_its_type!(&self.at[self.index_at(arc)], at => at.given(places, chosen, gave, by))
    }

    /// The least and the most, as this firing began, of the arc at `arc`, which
    /// leaves its amount to the function.
    pub(crate) fn began_with(&self, arc: usize) -> Limits {
        fn of<Q: Quantity>(at: &AmountAt<Q>) -> Limits {
            let LeftLimits { least, most } = at.left.expect(LEFT_TO_THE_FUNCTION).limits;
            (least.any(), most.map(Q::any))
        }
        of_its_type!(&self.at[self.index_at(arc)], at => of(at))
    }

    /// Whether a firing's amounts fit their places, beside those `counted`;
    /// with `waits`, a take that fits but for what other firings read does.
    pub(crate) fn fit(
        &self,
        places: &[PlaceSlot],
        counted: &CountedAmounts,
        waits: bool,
    ) -> AmountsFit {
        if self.above_a_most(places).is_some() {
            return AmountsFit::Short;
        }
        let mut found = AmountsFit::Fit;
        for (index, at) in self.at.iter().enumerate() {
            match of_its_type!(at, at => at.fits(places, counted.0.get(index), waits)) {
                AmountsFit::Fit => {}
                AmountsFit::Short => found = AmountsFit::Short,
                AmountsFit::NotMet => return AmountsFit::NotMet,
            }
        }
        found
    }

    /// Whether what the transition does at the place of its arc at `arc` fits,
    /// what other firings read left out.
    pub(crate) fn fits_at(
        &self,
        places: &[PlaceSlot],
        arc: usize,
        counted: &CountedAmounts,
    ) -> bool {
        let index = self.index_at(arc);
        let ahead = counted.0.get(index);
        of_its_type!(&self.at[index], at => at.fits(places, ahead, true)) == AmountsFit::Fit
    }

    /// The first take, in the order declared, that fits but for what other
    /// firings read at its place.
    pub(crate) fn being_read(&self, places: &[PlaceSlot]) -> Option<AmountHeld> {
        self.at
            .iter()
            .find_map(|at| of_its_type!(at, at => at.being_read(places)))
    }

    /// Whether a take waits for what the firings that `counts` read at its
    /// place, were they the only ones that read.
    pub(crate) fn waits_for_reads_of(&self, places: &[PlaceSlot], counts: CountsAt<'_>) -> bool {
        let mut at = self.at.iter();
        at.any(|at| of_its_type!(at, at => at.waits_for_reads_of(places, counts)))
    }

    /// The index in `at` of the place of the arc at `arc`.
    fn index_at(&self, arc: usize) -> usize {
        let place = self.arcs[arc].place;
        let on_it = |at: &AnyAmountAt| of_its_type!(at, at => at.place) == place;
        let index = self.at.iter().position(on_it);
        index.expect("the place of each arc is listed")
    }

    /// The first reason a firing's amounts do not fit, `None` where they do or
    /// a take waits: one above an arc's most, then a take and then a put, each in
    /// the order declared.
    pub(crate) fn held_back(&self, places: &[PlaceSlot]) -> Option<NotEnabledReason> {
        if let Some((arc, asked, had)) = self.above_a_most(places) {
            let (does, verb) = match arc.does {
                AmountArcDoes::Put => ("puts", "put"),
                _ => ("takes", "take"),
            };
            let why = format!(
                "{} {does} at most {had}: the firing would {verb} {asked}",
                way_words(arc)
            );
            return Some(NotEnabledReason::AmountAtMost {
                arc: arc.name.clone(),
                place: arc.place,
                name: places[arc.place.0 as usize].meta.name.clone(),
                asked,
                had,
                why: why.into(),
            });
        }
        let takes = self.at.iter().find_map(
            |at| of_its_type!(at, at => Some(at.take_short(places)?.reason(*self, places))),
        );
        // The places are in the order of the takes, and a put is told in its own.
        let puts = || {
            let arcs = self.arcs.iter().enumerate();
            arcs.filter(|(_, arc)| arc.does == AmountArcDoes::Put)
                .find_map(|(arc, _)| {
                    self.at.iter().find_map(|at| {
                        of_its_type!(at, at => at
                            .put
                            .filter(|&(_, put)| put == arc)
                            .and_then(|_| at.put_short(places, None))
                            .map(|short| short.reason(*self, places)))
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

    /// Each place where a firing holds something until it ends.
    fn held_places(&self) -> impl Iterator<Item = PlaceId> + '_ {
        let held = |at: &AnyAmountAt| of_its_type!(at, at => at.hold.is_some().then_some(at.place));
        self.at.iter().filter_map(held)
    }

    /// What a function is handed for the arc [`asked`](Self::asked) found at
    /// `arc`: what it takes, reads or surveys, with the level of its place as
    /// the transition's own arcs there leave it.
    pub(crate) fn handed(
        &self,
        places: &[PlaceSlot],
        arc: usize,
        counted: &CountedAmounts,
    ) -> AnyAmountArc {
        let (index, declared) = (self.index_at(arc), &self.arcs[arc]);
        of_its_type!(&self.at[index], at => at.handed(declared, places, counted.0.get(index)))
    }

    // ----- what a firing holds ------------------------------------------------

    /// The firing `by` of the net the places are in takes its amounts, keeps
    /// room for what it puts and holds what it reads, from now on.
    pub(crate) fn hold(&self, places: &[PlaceSlot], by: FiringId) {
        for at in self.at {
            of_its_type!(at, at => if let Some(hold) = at.hold {
                let by = (held_from(places, at.place), by.get());
                let place = at.of_its_type(quantity_at(places, at.place).expect(HOLDS_A_NUMBER));
                let left = at.left.is_some_and(|left| left.limits.most.is_none());
                let any = left && place.limits().capacity.is_none();
                place.hold(by, QuantityHold { any, ..hold });
            });
        }
    }

    /// The firing `by` ended: each place's number changes once where it
    /// `landed`, its function having given this, less what it took and then plus what it puts, and is as it
    /// was where it failed, but for what it took before a set, which comes
    /// back.
    pub(crate) fn let_go(&self, places: &mut [PlaceSlot], by: FiringId, landed: Option<&Given>) {
        for at in self.at {
            of_its_type!(at, at => if at.hold.is_some() {
                let by = (held_from(places, at.place), by.get());
                if let Some(number) = at.let_go(kept(places, at.place), by, landed) {
                    at.place_mut(places).keep(number, false);
                }
            });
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
        for place in self.held_places() {
            if !ended.iter().any(|(at, _)| *at == place) {
                let quantity = quantity_at(places, place);
                ended.push((place, quantity.expect(HOLDS_A_NUMBER).clone()));
            }
        }
        for at in self.at {
            of_its_type!(at, at => if at.hold.is_some() {
                let (_, place) = ended
                    .iter_mut()
                    .find(|(place, _)| *place == at.place)
                    .expect("each place was put there above");
                let by = (held_from(places, at.place), by.get());
                if let Some(number) = at.let_go(at.of_its_type(place), by, None) {
                    at.of_its_type_mut(place).keep(number, false);
                }
            });
        }
        self.told(None, |place| {
            let kept = ended.iter().find(|(at, _)| *at == place);
            kept.map(|(_, quantity)| quantity.level())
        })
    }

    /// What a firing moves and reads, for an event: what it takes, then what it
    /// reads and then what it puts, each as declared, with the level `level`
    /// says its place has. A survey holds nothing and is not told. Of an amount
    /// left to the transition function the most is told, for which room is
    /// kept, and nothing where that is any, until the firing has `landed`:
    /// then what the function gave.
    fn told(
        &self,
        landed: Option<&Given>,
        level: impl Fn(PlaceId) -> Option<AnyLevel>,
    ) -> Vec<FiringAmount> {
        let level = &level;
        let of = |arcs, does| {
            let of_it = move |(_, arc): &(usize, &DeclaredAmount)| arc.does == arcs;
            self.arcs
                .iter()
                .enumerate()
                .filter(of_it)
                .filter_map(move |(at, arc)| {
                    let moved = || {
                        let at = &self.at[self.index_at(at)];
                        of_its_type!(at, at => at.moved(arcs))
                    };
                    let amount = landed.and_then(|given| given.along(at)).or_else(moved);
                    Some(FiringAmount {
                        arc: arc.name.clone(),
                        place: arc.place,
                        does,
                        amount: amount?,
                        level: level(arc.place).expect(HOLDS_A_NUMBER),
                    })
                })
        };
        of(AmountArcDoes::Take, AmountDoes::Take)
            .chain(of(AmountArcDoes::Read, AmountDoes::Read))
            .chain(of(AmountArcDoes::Put, AmountDoes::Put))
            .collect()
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

/// The firing that reads the most at a place, the lowest id of several.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReadsMost {
    pub(crate) firing: FiringId,
    /// Its transition, with its name; `None` where the net lists no such
    /// firing any more.
    pub(crate) transition: Option<(TransitionId, String)>,
    pub(crate) cancel_asked: bool,
    pub(crate) between_tries: bool,
    /// The way down to its net from the one asked, empty for its own.
    pub(crate) path: Vec<PathStep>,
    /// The way's place and net by name.
    names: Option<Box<CarrierNames>>,
}

impl ReadsMost {
    /// This as a refusal tells it, with the transition that `waits` for it.
    pub(crate) fn for_a_refusal(self, waits: Option<(TransitionId, Box<str>)>) -> AmountReadBy {
        AmountReadBy {
            reader: self.transition.map(|(id, name)| (id, name.into())),
            firing: Some(self.firing),
            transition: waits,
            path: self.path,
            names: self.names,
        }
    }
}

/// The first words of a transition that waits for a read to end, up to where the
/// net of the firing that reads is said; [`reads_words`] follow.
pub(crate) fn waiting_words(transition: &str, reader: Option<(FiringId, &str)>) -> String {
    let who = match reader {
        Some((firing, name)) => crate::error::firing_of(firing, name),
        None => "a firing of a net around this one".to_owned(),
    };
    format!("transition {transition:?} waits for a read to end: {who}")
}

/// What a firing reads, up to the place's name, by whether it is
/// `between_tries`. `way` says that the way to its net was said before.
pub(crate) fn reads_words(
    reading: AnyAmount,
    present: AnyAmount,
    (between_tries, way): (bool, bool),
) -> String {
    let stage = match crate::error::reads_until(between_tries) {
        // The way to its net ends in a clause of its own.
        ("", _) if way => ",",
        (stage, _) => stage,
    };
    format!("{stage} reads {reading} of the {present} that ")
}

impl Net {
    /// The firing that reads the most at `place`, a quantitative place of this
    /// net or a port of one of its subnets, where one of the subnet's own comes
    /// before one of this net's that reads as much. Looked for among all under way
    /// there, only as a refusal or a [`Waiting`](crate::Waiting) names it. `None`
    /// for a firing of the net around this one, which no net sees.
    pub(crate) fn reads_most(&self, place: PlaceId) -> Option<ReadsMost> {
        let (from, firing) = quantity_at(&self.places, place)?.reads_most()?;
        let firing = FiringId::new(firing);
        let (net, path) = self.net_holding_at(place, from)?;
        let mut slots = net.transitions.iter().enumerate();
        let found = slots.find_map(|(index, slot)| Some((index, slot, slot.flight(firing)?)));
        Some(ReadsMost {
            firing,
            transition: found.map(|(index, slot, _)| {
                let transition = TransitionId::of(net.family(), index);
                (transition, slot.name.clone())
            }),
            cancel_asked: found.is_some_and(|(.., flight)| flight.cancel_asked()),
            between_tries: found.is_some_and(|(.., flight)| flight.is_between_tries()),
            names: self.way_names(&path),
            path,
        })
    }

    /// The net of a firing that holds something at `place` for `from`, and the
    /// way to it. `None` for one of the net around this one, which no net sees.
    fn net_holding_at(&self, place: PlaceId, from: HeldFrom) -> Option<(&Net, Vec<PathStep>)> {
        let window = self.places[place.0 as usize].meta.window;
        match (from, window) {
            (HeldFrom::ItsNet, None) | (HeldFrom::TheNetAround, Some(_)) => {
                Some((self, Vec::new()))
            }
            (HeldFrom::ItsNet, Some(window)) => {
                let step = PathStep::Subnet {
                    place: window.subnet,
                };
                Some((self.subnet(window.subnet)?, vec![step]))
            }
            (HeldFrom::TheNetAround, None) => None,
        }
    }

    /// The firing that holds something at `place` for `from`, by its id in its
    /// own net, where [`net_holding_at`](Self::net_holding_at) finds that.
    pub(crate) fn flight_holding_at(
        &self,
        place: PlaceId,
        (from, firing): (HeldFrom, u64),
    ) -> Option<&Flight> {
        let (net, _) = self.net_holding_at(place, from)?;
        let mut slots = net.transitions.iter();
        slots.find_map(|slot| slot.flight(FiringId::new(firing)))
    }

    /// Every arc on a quantitative place, transition by transition, each one's in the order declared. Hidden: see
    /// [`AmountArcInfo`].
    #[doc(hidden)]
    pub fn amount_arcs(&self) -> impl Iterator<Item = AmountArcInfo> + '_ {
        amount_arcs_of(self.family(), &self.transitions)
    }

    /// The firing `by` of `transition` holds what its amounts take, the room
    /// they need and what it reads, from now on.
    /// Gives what it moves, which it keeps until it ends: `given`, where its
    /// binding function gave an amount.
    pub(crate) fn hold_amounts(
        &mut self,
        transition: TransitionId,
        by: FiringId,
        given: Option<Moves>,
    ) -> Option<Moves> {
        let slot = &self.transitions[transition.0 as usize];
        let amounts = slot.amounts.as_deref()?;
        let moves = given.unwrap_or_else(|| amounts.moves().clone());
        self.with_amounts(transition, Some(&moves), |amounts, places| {
            amounts.hold(places, by);
        });
        Some(moves)
    }

    /// The firing `by` of `transition` `landed`, its function having given this
    /// along the arcs that left their amounts to it, or failed, and holds no
    /// amount any more. `moves` is what it kept since its first moment.
    pub(crate) fn let_go_amounts(
        &mut self,
        transition: TransitionId,
        (by, moves): (FiringId, Option<&Moves>),
        landed: Option<&Given>,
    ) {
        self.with_amounts(transition, moves, |amounts, places| {
            amounts.let_go(places, by, landed);
        });
    }

    /// `change`, made to the places where a firing of `transition` that does as
    /// `moves` has it holds an amount, and the answers it reaches marked. Nothing
    /// where it holds none.
    fn with_amounts(
        &mut self,
        transition: TransitionId,
        moves: Option<&Moves>,
        change: impl FnOnce(Moving<'_>, &mut [PlaceSlot]),
    ) {
        let slot = &self.transitions[transition.0 as usize];
        let (Some(amounts), Some(moves)) = (slot.amounts.as_deref(), moves) else {
            return;
        };
        let amounts = amounts.of_a_firing(moves);
        change(amounts, &mut self.places);
        let touched: Vec<PlaceId> = amounts.held_places().collect();
        for place in touched {
            self.touch(place);
        }
    }

    /// What the firing `by` of `transition`, reserved, in flight or between tries,
    /// moves and reads at quantitative places, as its first event told it, but for the
    /// levels, which are those of now: empty for one that moves and reads none.
    /// Hidden: for the runner, until the lists of firings under way tell it.
    ///
    /// # Panics
    ///
    /// If `transition` does not belong to this net.
    #[doc(hidden)]
    pub fn amounts_under_way(&self, transition: TransitionId, by: FiringId) -> Vec<FiringAmount> {
        let slot = &self.transitions[transition.0 as usize];
        let Some(amounts) = slot.amounts.as_deref() else {
            return Vec::new();
        };
        let moves = slot.flight(by).and_then(|flight| flight.moves.as_ref());
        moves.map_or_else(Vec::new, |moves| {
            let amounts = amounts.of_a_firing(moves);
            amounts.told(None, |place| self.any_level(place))
        })
    }

    /// What a firing of `transition` that does as `moves` has it moves, for an
    /// event, with the levels of now: empty where nothing observes the net.
    /// `landed` is what the function of one that landed gave, and `None` of any
    /// other.
    pub(crate) fn amounts_told(
        &self,
        transition: TransitionId,
        moves: Option<&Moves>,
        landed: Option<&Given>,
    ) -> Vec<FiringAmount> {
        let slot = &self.transitions[transition.0 as usize];
        match (slot.amounts.as_deref(), moves) {
            (Some(amounts), Some(moves)) if self.observed() => {
                let amounts = amounts.of_a_firing(moves);
                amounts.told(landed, |place| self.any_level(place))
            }
            _ => Vec::new(),
        }
    }
}

/// [`Net::amount_arcs`], over the `transitions` of a net of `family` alone.
pub(crate) fn amount_arcs_of(
    family: Family,
    transitions: &[TransitionSlot],
) -> impl Iterator<Item = AmountArcInfo> + '_ {
    transitions
        .iter()
        .enumerate()
        .flat_map(move |(index, slot)| {
            let arcs = slot.amounts.iter().flat_map(|amounts| &amounts.arcs);
            arcs.map(move |arc| {
                let limits = arc.chosen.as_ref().map(|chosen| chosen.shown());
                let (at_least, at_most) = limits.unzip();
                AmountArcInfo {
                    name: arc.name.clone(),
                    transition: TransitionId::of(family, index),
                    place: arc.place,
                    does: arc.does,
                    amount: arc.amount,
                    named: arc.amount_name().map(str::to_owned),
                    declares_a_least: (arc.chosen.as_ref())
                        .is_some_and(|chosen| chosen.at_least.is_some()),
                    at_least,
                    at_most: at_most.flatten(),
                    recheck_limits_when_landing: (arc.chosen.as_ref())
                        .is_some_and(|chosen| chosen.rechecks),
                }
            })
        })
}

// ----- what a net may declare -----------------------------------------------------

/// Why an arc of a transition is refused, in words, with what it is of: the
/// arc, the later of several.
pub(crate) type Refused = (Part, String);

/// Finds the place of each arc of `slot` on a quantitative place, and
/// settles its number as the place keeps it; or tells why the arcs on
/// quantitative places are refused, every reason, in words, those of each arc
/// in the order declared, inputs first, and then those of its arcs together:
/// none for a transition that may be built. The limits of an arc that reads one from
/// a parameter named among `unkept`, whose value is refused, are not told of.
pub(crate) fn settle(
    slot: &mut TransitionSlot,
    places: &[PlaceSlot],
    (params, unkept): (&[ParamSlot], &[String]),
) -> Vec<Refused> {
    let mut amounts = slot.amounts.take();
    let mut found = Vec::new();
    let said = |way: &str, arc: &str, place: PlaceId| {
        let on = place_words(places, place);
        format!("{way} arc {arc:?} of transition {:?} on {on}", slot.name)
    };
    // An arc of tokens there: the typed API cannot make one, so this is the
    // check behind it.
    let of_tokens = |way: &'static str, arcs: Vec<(&PlaceId, &String)>| -> Vec<Refused> {
        arcs.into_iter()
            .enumerate()
            .filter(|(_, (place, _))| places[place.0 as usize].meta.quantity.is_some())
            .map(|(at, (&place, arc))| {
                let of = match way {
                    "input" => Part::Input(at),
                    _ => Part::Output(at),
                };
                let why = format!(
                    "{}: it declares no amount, and the place holds a number and no tokens: \
                     declare one, with {} on the place's handle",
                    said(way, arc, place),
                    if way == "input" {
                        "take, read, survey or inhibit_from"
                    } else {
                        "put"
                    }
                );
                (of, why)
            })
            .collect()
    };
    if slot.function.is_none() {
        found.extend(refused_with_no_function(slot, amounts.as_deref(), &said));
    }
    let inputs = slot.inputs.iter().map(|(place, _)| place);
    found.extend(of_tokens("input", inputs.zip(&slot.input_names).collect()));
    let inputs = amounts.iter().flat_map(|amounts| &amounts.arcs);
    let inputs = inputs.filter(|arc| arc.does.is_input());
    let inputs: Vec<DeclaredAmount> = inputs.cloned().collect();
    let stands = |name: &str| crate::arc_limits::as_it_stands(params, name);
    let mut named = amounts_named(amounts.as_deref().map_or(&[], |amounts| &amounts.arcs));
    if let Some(amounts) = &mut amounts {
        amounts.named.clone_from(&named);
    }
    // The places where an arc may not stand, where its arcs are not judged
    // together.
    let mut unsound: Vec<PlaceId> = Vec::new();
    for way in ["input", "output"] {
        if way == "output" {
            let outputs = slot.outputs.iter().zip(&slot.output_names);
            found.extend(of_tokens(way, outputs.collect()));
        }
        let arcs = amounts.iter_mut().flat_map(|amounts| &mut amounts.arcs);
        for (at, arc) in (arcs.enumerate()).filter(|(_, arc)| arc.does.way() == way) {
            let kind = places[arc.place.0 as usize].meta.quantity;
            let kind = kind.expect(HOLDS_A_NUMBER);
            let refused = settled(arc, places, slot.batch, stands);
            let told = |reason| {
                let why = format!("{}: {reason}", said(way, &arc.name, arc.place));
                (Part::Amount(at), why)
            };
            let refused = match refused {
                Ok(()) => {
                    let left = arc.is_left();
                    let refused = left.then(|| crate::amount_given::refused_result(slot));
                    refused.flatten().into_iter().collect()
                }
                Err(mut reasons) => {
                    let mut read = arc.chosen.iter().flat_map(|chosen| chosen.parameters());
                    if read.any(|name| unkept.iter().any(|refused| refused == name)) {
                        reasons.clear();
                    }
                    unsound.push(arc.place);
                    // Its amount is judged by the limits of no other arc.
                    named.retain(|named| !named.arcs.contains(&at));
                    reasons
                }
            };
            found.extend(refused.into_iter().map(told));
            found.extend(
                refused_askers(slot, (arc, kind), &inputs, params)
                    .into_iter()
                    .map(told),
            );
        }
    }
    let arcs = amounts.as_ref().map_or(&[][..], |amounts| &amounts.arcs);
    if slot.batch.is_some() {
        found.extend(refused_on_a_batch(slot, arcs));
        named.clear(); // no function gives them
    }
    found.extend(refused_arguments(slot, arcs, places, &said));
    found.extend(refused_at_one_place(slot, arcs, places, &unsound));
    let all_named = match &amounts {
        // No function gives an amount to a batch firing.
        Some(amounts) if slot.batch.is_none() => &amounts.named[..],
        _ => &[],
    };
    found.extend(refused_amounts(slot, (arcs, all_named), params));
    for named in &named {
        let gift = refused_gift(slot, named, arcs, places);
        found.extend(gift.map(|why| (named.last(), why)));
        let stand = |arc: &DeclaredAmount| Some(arc.chosen.as_ref()?.stand);
        let shared = refused_together(slot, named, arcs, stand);
        found.extend(shared.map(|broken| (broken.of, broken.why)));
    }
    found.extend(refused_names(slot, arcs, places));
    // Where one is refused too, since the checks of the functions that ask for
    // them come after.
    if let Some(amounts) = &mut amounts {
        amounts.at = Moves(places_of(&amounts.arcs, &amounts.named, places).into());
    }
    slot.amounts = amounts;
    found
}

/// Why the batch transition `slot`, whose arcs on quantitative places are
/// `arcs`, may not name their amounts, or name one of them in its guard. Its
/// binding function, where it has one, is refused with its batch. A standard guard
/// that pairs such an arc by its key is refused as the arc is settled, since an
/// amount has no key.
fn refused_on_a_batch(slot: &TransitionSlot, arcs: &[DeclaredAmount]) -> Vec<Refused> {
    let fires = format!("transition {:?} fires in batches, and", slot.name);
    let mut found = Vec::new();
    let naming = (0..arcs.len()).filter(|&at| arcs[at].amount_name().is_some());
    let (inputs, outputs): (Vec<_>, Vec<_>) = naming.partition(|&at| arcs[at].does.is_input());
    let naming = [inputs, outputs].concat();
    let named: Vec<String> = naming.iter().map(|&at| way_words(&arcs[at])).collect();
    if let Some(&last) = naming.last() {
        let why = format!(
            "{fires} {} {} amount: a batch firing moves what each arc declares, multiplied by its \
             times, and no binding function gives it an amount. Declare a number, take(n) or \
             put(n)",
            named.join(" and "),
            if named.len() == 1 {
                "names its"
            } else {
                "name their"
            }
        );
        found.push((Part::Amount(last), why));
    }
    let Some(guard) = &slot.guard else {
        return found;
    };
    let mut asked = Vec::new();
    guard.visit(&mut |part| {
        let crate::guard::GuardInfo::Function(function) = part else {
            return;
        };
        let of_an_amount = |name: &String| {
            let mut arcs = arcs.iter();
            arcs.position(|arc| arc.name == *name && arc.does.is_input())
        };
        asked.extend(function.asks().iter().find_map(|name| {
            let at = of_an_amount(name)?;
            Some((function.name(), name, at))
        }));
    });
    found.extend(asked.into_iter().map(|(guard, arc, at)| {
        let why = format!(
            "{fires} its guard {guard:?} names input arc {arc:?}, of an amount: a guard is asked \
             of each time of a batch firing on its own, and what it would be handed of an amount \
             there is not settled. Declare at_least on an arc that surveys the place, or a minimum \
             on the place"
        );
        (Part::Amount(at), why)
    }));
    found
}

/// Whether an arc of `slot` takes an amount.
pub(crate) fn takes_an_amount(slot: &TransitionSlot) -> bool {
    let mut arcs = slot.amounts.iter().flat_map(|amounts| &amounts.arcs);
    arcs.any(|arc| arc.does == AmountArcDoes::Take)
}

/// Why `slot`, which has no transition function, needs one: it moves no
/// amount, or an arc of it declares a reach. The rest of what goes with a
/// function does not compile on such a transition.
fn refused_with_no_function(
    slot: &TransitionSlot,
    amounts: Option<&Amounts>,
    said: &impl Fn(&str, &str, PlaceId) -> String,
) -> Vec<Refused> {
    let moves = |arc: &DeclaredAmount| matches!(arc.does, AmountArcDoes::Take | AmountArcDoes::Put);
    let moves_none = !amounts.is_some_and(|amounts| amounts.arcs.iter().any(moves));
    let moves_none = moves_none.then(|| {
        let why = format!(
            "transition {:?} has no transition function, and none of its arcs takes or puts an \
             amount: only one that moves an amount may have none",
            slot.name
        );
        (Part::Setting(OfTransition::Function), why)
    });
    let arcs = slot.inputs.iter().zip(&slot.input_names);
    let reaches = arcs
        .zip(slot.reaches.iter())
        .enumerate()
        .filter(|(_, (_, reaches))| !reaches.is_empty())
        .map(|(at, (((place, _), arc), _))| {
            let why = format!(
                "{} declares a reach, and the transition has no transition function to change a \
                 net it takes",
                said("input", arc, *place)
            );
            (Part::Input(at), why)
        });
    moves_none.into_iter().chain(reaches).collect()
}

/// Settles the numbers of `arc` as its place keeps them, each limit that is a
/// net parameter as `value` gives it, or tells every reason it may not declare
/// them, in words. What a batch transition takes and puts is judged at its
/// least: `batch`.
fn settled<'v>(
    arc: &mut DeclaredAmount,
    places: &[PlaceSlot],
    batch: Option<Batch>,
    value: impl Fn(&str) -> Option<(&'v dyn Any, &'static str)> + Copy,
) -> Result<(), Vec<String>> {
    fn of<Q: Quantity>(
        does: AmountArcDoes,
        (place, limits): (&str, &QuantityLimits<Q>),
        amount: Q,
        least: u64,
    ) -> Result<AnyAmount, Vec<String>> {
        let settled = match does {
            AmountArcDoes::Take => declared_amount(place, limits, amount, false, least),
            AmountArcDoes::Put => declared_amount(place, limits, amount, true, least),
            AmountArcDoes::Read => declared_read(place, limits, amount),
            AmountArcDoes::Inhibit => declared_inhibitor(place, limits, amount),
            AmountArcDoes::Survey => declared_least(limits, amount),
        };
        settled.map(Q::any).map_err(|reason| vec![reason])
    }
    if let Some(name) = arc.amount_name().filter(|name| names_none(name)) {
        return Err(vec![format!(
            "the amount is {name:?}, which names none: declare a number, or a name, such as \
             \"extent\", which a binding function gives"
        )]);
    }
    let slot = &places[arc.place.0 as usize];
    if let Some(chosen) = arc.chosen.as_ref().filter(|_| batch.is_some())
        && chosen.named.is_none()
    {
        let example = match slot.meta.quantity.expect(HOLDS_A_NUMBER) {
            QuantityKind::Whole => "2",
            QuantityKind::Real => "2.0",
        };
        let why = format!(
            "it leaves its amount to the transition function, and a batch transition moves fixed \
             amounts, each multiplied by its times: declare a number, put({example})"
        );
        return Err([why]
            .into_iter()
            .chain(refused_to_recheck(chosen))
            .collect());
    }
    if let Some(chosen) = &mut arc.chosen {
        let rechecks_none = refused_to_recheck(chosen);
        let stand = limits_as_they_stand(chosen, (arc.does, arc.place), places, value);
        return match (stand, rechecks_none) {
            (Ok(stand), None) => {
                chosen.stand = stand;
                Ok(())
            }
            (stand, why) => {
                let limits = stand.err().unwrap_or_default().into_iter();
                Err(limits.chain(why).collect())
            }
        };
    }
    let least = batch.map_or(1, |batch| batch.at_least);
    let name = &slot.meta.name;
    arc.amount = match (quantity_at(places, arc.place), arc.amount) {
        (Some(AnyQuantity::Whole(place)), Some(AnyAmount::Whole(amount))) => {
            Some(of(arc.does, (name, place.limits()), amount, least)?)
        }
        (Some(AnyQuantity::Real(place)), Some(AnyAmount::Real(amount))) => {
            Some(of(arc.does, (name, place.limits()), amount, least)?)
        }
        (Some(_), None) => None,
        _ => unreachable!("a handle names a place of its own type"),
    };
    Ok(())
}

/// Why `chosen`, which has its limits checked again as a firing lands, may not:
/// neither of them can change while one is under way.
fn refused_to_recheck(chosen: &ChosenAmount) -> Option<String> {
    let none = chosen.rechecks && chosen.parameters().next().is_none();
    none.then(|| {
        "it declares recheck_limits_when_landing, and neither of its limits is a net parameter, so \
         none can change while a firing is under way: read one from a net parameter, \
         .at_most(Parameter::named(\"load\")), or leave the option out"
            .to_owned()
    })
}

/// The names of the parameters the limits of the arcs of `slot` on
/// quantitative places read.
pub(crate) fn limit_parameters(slot: &TransitionSlot) -> impl Iterator<Item = &str> {
    let arcs = slot.amounts.iter().flat_map(|amounts| &amounts.arcs);
    arcs.filter_map(|arc| arc.chosen.as_deref())
        .flat_map(ChosenAmount::parameters)
}

/// Why the arcs of `slot` on quantitative places could have no such limits as
/// they declare with the parameters' values as `value` gives them, each with
/// the name of its type: as the net is refused where it is built so.
pub(crate) fn limits_broken<'v>(
    slot: &TransitionSlot,
    places: &[PlaceSlot],
    value: impl Fn(&str) -> Option<(&'v dyn Any, &'static str)> + Copy,
) -> Vec<Contradiction> {
    let mut found = Vec::new();
    let Some(amounts) = slot.amounts.as_deref() else {
        return found;
    };
    let (inputs, outputs): (Vec<_>, Vec<_>) =
        (0..amounts.arcs.len()).partition(|&at| amounts.arcs[at].does.is_input());
    for at in inputs.into_iter().chain(outputs) {
        let arc = &amounts.arcs[at];
        let chosen = arc.chosen.as_deref();
        let Some(chosen) = chosen.filter(|chosen| chosen.parameters().next().is_some()) else {
            continue;
        };
        let Err(reasons) = limits_as_they_stand(chosen, (arc.does, arc.place), places, value)
        else {
            continue;
        };
        let said = arc_words(slot, arc, places);
        found.extend(reasons.into_iter().map(|reason| Contradiction {
            of: Part::Amount(at),
            limits_of: vec![Part::Amount(at)],
            parameters: chosen.parameters().map(str::to_owned).collect(),
            why: format!("{said}: {reason}"),
        }));
    }
    // None of an arc told of above, whose amount is judged by the limits of no
    // other arc.
    let stand = |arc: &DeclaredAmount| {
        let chosen = arc.chosen.as_deref()?;
        limits_as_they_stand(chosen, (arc.does, arc.place), places, value).ok()
    };
    let together = |named| refused_together(slot, named, &amounts.arcs, stand);
    found.extend(amounts.named.iter().filter_map(together));
    found
}

/// The amounts that `arcs` name, each with those that move it.
fn amounts_named(arcs: &[DeclaredAmount]) -> Vec<NamedAmount> {
    let mut found: Vec<NamedAmount> = Vec::new();
    for input in [true, false] {
        for (at, arc) in arcs.iter().enumerate() {
            let names = |name: &&str| arc.does.is_input() == input && !names_none(name);
            let Some(name) = arc.amount_name().filter(names) else {
                continue;
            };
            match found.iter_mut().find(|named| named.name == name) {
                Some(named) => named.arcs.push(at),
                None => found.push(NamedAmount {
                    name: name.to_owned(),
                    arcs: vec![at],
                }),
            }
        }
    }
    found
}

/// Whether `name` is no name of an amount: a word for how much an arc moves, or
/// nothing.
fn names_none(name: &str) -> bool {
    matches!(name, "" | "all" | "any")
}

/// The argument by which the Python library's transition functions ask for
/// their firing, a name no amount has in either library.
const FIRING: &str = "firing";

/// `input arc "vat"`, as a message names an arc of a transition named already.
fn way_words(arc: &DeclaredAmount) -> String {
    format!("{} arc {:?}", arc.does.way(), arc.name)
}

/// Why each of the amounts `named` that the arcs of `slot` name may not be named
/// so, or is given by no binding function: its name is that of another argument
/// a function may be handed, or the transition has no binding function that gives
/// it.
fn refused_amounts(
    slot: &TransitionSlot,
    (arcs, named): (&[DeclaredAmount], &[NamedAmount]),
    params: &[ParamSlot],
) -> Vec<Refused> {
    let mut found = Vec::new();
    for named_amount in named {
        let NamedAmount { name, arcs: movers } = named_amount;
        let of = named_amount.last();
        let of_tokens = slot.input_names.iter().position(|input| input == name);
        let of_amounts = (arcs.iter()).position(|arc| arc.does.is_input() && arc.name == *name);
        // An input arc of an amount may be declared after the last that moves it.
        let last = movers[movers.len() - 1];
        let of_input = match of_amounts {
            Some(arc) if of_tokens.is_none() && arcs[last].does.is_input() && arc > last => {
                Part::Amount(arc)
            }
            _ => of,
        };
        let taken = [
            of_tokens
                .or(of_amounts)
                .map(|_| (of_input, format!("its input arc {name:?}"))),
            param_slot(params, name).map(|_| (of, format!("the net parameter {name:?}"))),
            (name == FIRING).then(|| {
                let by = "the argument by which a transition function asks for its firing";
                (of, by.to_owned())
            }),
        ];
        found.extend(taken.into_iter().flatten().map(|(of, by)| {
            let why = format!(
                "transition {:?} names an amount {name:?} as {by} is named: a function is handed \
                 one argument by that name. Name one of them otherwise",
                slot.name
            );
            (of, why)
        }));
        let movers: Vec<String> = movers.iter().map(|&arc| way_words(&arcs[arc])).collect();
        let said = format!(
            "transition {:?} names the amount {name:?}, along {}",
            slot.name,
            movers.join(" and ")
        );
        let Some(binding) = slot.binding_function.as_deref() else {
            let why = format!(
                "{said}, and has no binding function to give it: declare one, \
                 BindingFunction::function(name, asks, gives, f), whose answer gives it by name"
            );
            found.push((of, why));
            continue;
        };
        // "As much as fits" gives one amount.
        if let Some(fits) = binding.fits()
            && fits != name
            && named.iter().any(|named| named.name == fits)
        {
            let function = binding.own_name();
            let why = format!(
                "{said}, and its binding function {function:?} gives the amount {fits:?} alone"
            );
            found.push((of, why));
            continue;
        }
        let gives_none = if binding.is_standard() {
            (binding.fits() != Some(name)).then_some("it decides arcs that take all tokens")
        } else {
            binding.gives_for(name).is_none().then_some(
                "it answers each amount its transition's arcs name, an `i64` or an `f64`, named \
                 among what it gives",
            )
        };
        found.extend(gives_none.map(|why| {
            let function = binding.own_name();
            let why = format!(
                "{said}, and its binding function {function:?} gives no such amount: {why}"
            );
            (of, why)
        }));
    }
    found
}

/// Why the arcs that move `named`, each of which may stand alone, may not all
/// name it, or why what the binding function of `slot` answers for it is no
/// number of their places.
fn refused_gift(
    slot: &TransitionSlot,
    named: &NamedAmount,
    arcs: &[DeclaredAmount],
    places: &[PlaceSlot],
) -> Option<String> {
    let kind = |arc: &DeclaredAmount| places[arc.place.0 as usize].meta.quantity;
    let said = |arc: &DeclaredAmount| {
        let word = kind(arc).map_or("", QuantityKind::word);
        format!("{}, at a place of {word} numbers", way_words(arc))
    };
    let name = &named.name;
    let mut movers = named.arcs.iter().map(|&arc| &arcs[arc]);
    let first = movers.next()?;
    let before = format!(
        "transition {:?} moves the amount {name:?} along {}",
        slot.name,
        said(first)
    );
    if let Some(other) = movers.find(|&other| kind(other) != kind(first)) {
        return Some(format!(
            "{before}, and {}: one amount is of one kind",
            said(other)
        ));
    }
    let binding = slot.binding_function.as_deref()?;
    if binding.fits() == Some(name) {
        let bounds = |arc: &&DeclaredAmount| {
            let chosen = arc.chosen.as_ref();
            arc.does.is_input()
                || chosen.is_some_and(|chosen| chosen.at_most.is_some())
                || has_a_capacity(places, arc.place)
        };
        let mut movers = named.arcs.iter().map(|&arc| &arcs[arc]);
        return (!movers.any(|arc| bounds(&arc))).then(|| {
            format!(
                "the binding function {:?} of transition {:?} gives the amount {name:?}, and \
                 nothing bounds it, so there is no largest that fits: no arc that moves it takes \
                 it, declares an at_most, or puts it into a place with a capacity",
                binding.own_name(),
                slot.name
            )
        });
    }
    let answers = match binding.gives_for(name)? {
        Gives::Amount(answers) if Some(answers) == kind(first) => return None,
        Gives::Amount(answers) => format!("an `{}`", answers.number_type()),
        Gives::Tokens(_) => "tokens".to_owned(),
    };
    Some(format!(
        "{before}, and its binding function {:?} answers {answers} for it: answer an `{}`",
        binding.own_name(),
        kind(first)?.number_type()
    ))
}

/// Whether the quantitative place at `place` declares a capacity.
fn has_a_capacity(places: &[PlaceSlot], place: PlaceId) -> bool {
    match quantity_at(places, place) {
        Some(AnyQuantity::Whole(at)) => at.limits().capacity.is_some(),
        Some(AnyQuantity::Real(at)) => at.limits().capacity.is_some(),
        None => false,
    }
}

/// Why no amount is within the limits of all the arcs that move `named`, each of
/// which it may be within alone: the largest least is above the smallest most.
/// With the parameters those two limits read. `stand` gives the limits of each
/// arc.
fn refused_together(
    slot: &TransitionSlot,
    named: &NamedAmount,
    arcs: &[DeclaredAmount],
    stand: impl Fn(&DeclaredAmount) -> Option<Limits>,
) -> Option<Contradiction> {
    fn of<Q: Quantity>(limits: &[Limits]) -> Option<(usize, usize, String, String)> {
        let least = |arc: &(usize, &Limits)| Q::of_any(arc.1.0);
        let most = |arc: &(usize, &Limits)| Q::of_any(arc.1.1?);
        // The first of several as large, or as small.
        let (mut lowest, mut highest) = (None, None);
        for arc in limits.iter().enumerate() {
            let (low, high) = (least(&arc)?, most(&arc));
            if lowest.is_none_or(|(_, least)| low > least) {
                lowest = Some((arc.0, low));
            }
            if let Some(high) = high
                && highest.is_none_or(|(_, most)| high < most)
            {
                highest = Some((arc.0, high));
            }
        }
        let ((lowest, least), (highest, most)) = (lowest?, highest?);
        (least > most).then(|| (lowest, highest, least.text(), most.text()))
    }
    let movers: Vec<&DeclaredAmount> = named.arcs.iter().map(|&arc| &arcs[arc]).collect();
    let limits: Vec<Limits> = movers.iter().map(|arc| stand(arc)).collect::<Option<_>>()?;
    let (lowest, highest, least, most) = match limits.first()?.0 {
        AnyAmount::Whole(_) => of::<i64>(&limits),
        AnyAmount::Real(_) => of::<f64>(&limits),
    }?;
    let limits_of = [lowest, highest]
        .map(|at| Part::Amount(named.arcs[at]))
        .to_vec();
    let (lowest, highest) = (movers[lowest], movers[highest]);
    let read = [lowest, highest]
        .into_iter()
        .filter_map(|arc| arc.chosen.as_deref());
    Some(Contradiction {
        of: named.last(),
        limits_of,
        parameters: read
            .flat_map(ChosenAmount::parameters)
            .map(str::to_owned)
            .collect(),
        why: format!(
            "transition {:?} moves the amount {:?} along {}, with an at_least of {least}, and {}, \
             with an at_most of {most}, so nothing could ever move",
            slot.name,
            named.name,
            way_words(lowest),
            way_words(highest)
        ),
    })
}

/// Reads again the limits of the arcs of `slot` on quantitative places that
/// are a net parameter, which hold such a one ([`limits_broken`]): what a
/// firing does there from now on. One under way keeps what it has.
pub(crate) fn settle_limits(slot: &mut TransitionSlot, places: &[PlaceSlot], params: &[ParamSlot]) {
    if limit_parameters(slot).next().is_none() {
        return;
    }
    let value = |name: &str| crate::arc_limits::as_it_stands(params, name);
    let Some(amounts) = slot.amounts.as_deref_mut() else {
        return;
    };
    for arc in &mut amounts.arcs {
        if let Some(chosen) = arc.chosen.as_deref_mut()
            && let Ok(stand) = limits_as_they_stand(chosen, (arc.does, arc.place), places, value)
        {
            chosen.stand = stand;
        }
    }
    amounts.at = Moves(places_of(&amounts.arcs, &amounts.named, places).into());
}

/// `arc` of `slot` as a refusal names it.
fn arc_words(slot: &TransitionSlot, arc: &DeclaredAmount, places: &[PlaceSlot]) -> String {
    format!(
        "{} arc {:?} of transition {:?} on {}",
        arc.does.way(),
        arc.name,
        slot.name,
        place_words(places, arc.place)
    )
}

/// The least and the most that `chosen` declares for an arc on the place at
/// `place`, as that place keeps them, a net parameter as `value` gives it, with
/// the name of its type; or every reason there are none such, in words.
fn limits_as_they_stand<'v>(
    chosen: &ChosenAmount,
    (does, place): (AmountArcDoes, PlaceId),
    places: &[PlaceSlot],
    value: impl Fn(&str) -> Option<(&'v dyn Any, &'static str)> + Copy,
) -> Result<(AnyAmount, Option<AnyAmount>), Vec<String>> {
    fn of<'v, Q: Quantity>(
        chosen: &ChosenAmount,
        does: AmountArcDoes,
        (place, limits): (&str, &QuantityLimits<Q>),
        value: impl Fn(&str) -> Option<(&'v dyn Any, &'static str)>,
    ) -> Result<(AnyAmount, Option<AnyAmount>), Vec<String>> {
        let read = |limit: &Option<AmountLimit>| -> Result<Option<Q>, String> {
            let name = match limit {
                None => return Ok(None),
                Some(BindingBound::Number(number)) => return Ok(Q::of_any(*number)),
                Some(BindingBound::Parameter(name)) => name,
            };
            let Some((value, held)) = value(name) else {
                return Ok(None); // told alone, above
            };
            let number = value.downcast_ref::<Q>().copied();
            number.map(Some).ok_or_else(|| {
                format!(
                    "from parameter {name:?} is of type `{held}`, and the place holds a {} \
                     number: a limit there is an `{}`",
                    Q::KIND.word(),
                    type_name::<Q>()
                )
            })
        };
        let declared = [("at_least", &chosen.at_least), ("at_most", &chosen.at_most)];
        let lacking = |(which, limit): &(&str, &Option<AmountLimit>)| {
            let name = limit.as_ref()?.parameter()?;
            value(name).is_none().then(|| {
                format!(
                    "the {which} is read from parameter {name:?}, which is no parameter of the net"
                )
            })
        };
        let lacking: Vec<String> = declared.iter().filter_map(lacking).collect();
        if !lacking.is_empty() {
            return Err(lacking);
        }
        let limits_read = declared.map(|(which, limit)| LimitRead {
            from: limit.as_ref().and_then(BindingBound::parameter),
            number: read(limit).map_err(|why| format!("the {which} {why}")),
        });
        let by = match (&chosen.named, does) {
            (None, _) => ChosenBy::TransitionFunction,
            (Some(_), AmountArcDoes::Take) => ChosenBy::NamedTake,
            (Some(_), _) => ChosenBy::NamedPut,
        };
        let (least, most) = declared_limits(place, limits, by, limits_read)?;
        Ok((least.any(), most.map(Q::any)))
    }
    let slot = &places[place.0 as usize];
    let name = &slot.meta.name;
    match quantity_at(places, place).expect(HOLDS_A_NUMBER) {
        AnyQuantity::Whole(place) => of(chosen, does, (name, place.limits()), value),
        AnyQuantity::Real(place) => of(chosen, does, (name, place.limits()), value),
    }
}

/// Why the guard and the binding function of `slot` cannot ask as they do for
/// its arc `declared`, at a place of `kind`; `inputs` are its arcs on
/// quantitative places. A binding function that asks for an inhibitor arc is
/// refused as at a place of tokens. An output arc is asked for by the binding
/// function alone, and not where an input arc has its name: that one is told.
fn refused_askers(
    slot: &TransitionSlot,
    (declared, kind): (&DeclaredAmount, QuantityKind),
    inputs: &[DeclaredAmount],
    params: &[ParamSlot],
) -> Vec<String> {
    let arc = &declared.name;
    let is_input = declared.does.is_input();
    let mut found = Vec::new();
    if is_input {
        if let Some(guard) = &slot.guard {
            guard.visit(&mut |part| {
                let crate::guard::GuardInfo::SameKey { arcs } = part else {
                    return;
                };
                found.extend(arcs.iter().filter(|side| side.arc == *arc).map(|side| {
                    format!(
                        "the guard of its transition pairs it by key {:?}, and an amount has no key",
                        side.key
                    )
                }));
            });
        }
    } else if slot.input_names.contains(arc) || inputs.iter().any(|input| input.name == *arc) {
        return found;
    }
    let Some(binding) = &slot.binding_function else {
        return found;
    };
    let named = binding.own_name();
    if binding.is_standard() {
        // It decides arcs that take, so any other it names is no such arc.
        if declared.does == AmountArcDoes::Take && binding.names(arc) {
            found.push(format!(
                "the binding function {named:?} of its transition names it, and decides arcs that \
                 take all tokens, or an amount by the amount's own name"
            ));
        }
        return found;
    }
    let Some(asked) = binding
        .asks_as(arc)
        .filter(|_| declared.does.hands() || !is_input)
    else {
        return found;
    };
    let asks = format!("the binding function {named:?} of its transition asks for");
    if !is_input && param_slot(params, arc).is_some() {
        found.push(format!(
            "{asks} {arc:?}, which names a parameter of the net too, so it could be handed either: \
             name the arc or the parameter otherwise"
        ));
    }
    let (type_id, right) = match kind {
        QuantityKind::Whole => handed_type::<i64>(),
        QuantityKind::Real => handed_type::<f64>(),
    };
    if asked.candidates {
        found.push(format!(
            "{asks} it as Candidates, and an amount has no tokens to choose among: take it as \
             `&{right}`"
        ));
    } else if asked.handed.list || asked.handed.type_id != type_id {
        // The library's own types as a program writes them.
        let of_the_library = ["petritype::binding_function::", "petritype::amount_arcs::"];
        let written = crate::binding_function::written(asked);
        let written = of_the_library.map(|path| written.replace(path, ""));
        let written = written.into_iter().min_by_key(String::len);
        found.push(format!(
            "{asks} it as `{}`, and the place holds a {} number: take it as `&{right}`",
            written.unwrap_or_default(),
            kind.word()
        ));
    }
    let takes = |input: &&DeclaredAmount| {
        input.does == AmountArcDoes::Take && input.place == declared.place
    };
    if declared.does == AmountArcDoes::Survey
        && let Some(taking) = inputs.iter().find(takes)
        && let Some(amount) = taking.amount_name()
    {
        found.push(format!(
            "{asks} it, a survey arc, where input arc {:?} takes the amount {amount:?}: the survey \
             hands what the firing's take leaves, and so what the function's own answer leaves, \
             which it cannot be handed before it answers",
            taking.name
        ));
    }
    found
}

/// Why the transition function of `slot` cannot be handed what it asks for:
/// with [`Amount`], no arc of that name hands an amount, or its place holds the
/// other type of number; with [`AmountByName`], no arc names such an amount, or
/// its places hold the other type of number.
fn refused_arguments(
    slot: &TransitionSlot,
    arcs: &[DeclaredAmount],
    places: &[PlaceSlot],
    said: &impl Fn(&str, &str, PlaceId) -> String,
) -> Vec<Refused> {
    let refused = |source: &ArgSource| {
        let (name, kind) = match source {
            ArgSource::Amount { name, kind } => (name, kind),
            ArgSource::AmountByName { name, kind } => {
                return refused_name(slot, arcs, places, (name, *kind));
            }
            _ => return None,
        };
        let mut named = (arcs.iter().enumerate()).filter(|(_, arc)| arc.name == *name);
        let Some((at, arc)) = named.clone().find(|(_, arc)| arc.does.hands()) else {
            let inhibits = named.find(|(_, arc)| arc.does == AmountArcDoes::Inhibit);
            let (of, why) = match inhibits {
                Some((at, _)) => (Part::Amount(at), "an inhibitor arc, which hands nothing"),
                None => (
                    Part::Setting(OfTransition::Function),
                    "and no arc of that name takes, reads or surveys an amount",
                ),
            };
            let why = format!(
                "the transition function of transition {:?} asks for the amount of input arc \
                 {name:?}, {why}",
                slot.name
            );
            return Some((of, why));
        };
        let holds = places[arc.place.0 as usize].meta.quantity?;
        (holds != *kind).then(|| {
            let why = format!(
                "{}: the transition function asks for it as Amount::<{}>, and the place holds a \
                 {} number: ask with Amount::<{}>",
                said("input", name, arc.place),
                kind.number_type(),
                holds.word(),
                holds.number_type()
            );
            (Part::Amount(at), why)
        })
    };
    slot.args.iter().filter_map(refused).collect()
}

/// Why the transition function of `slot` cannot be handed the amount named `name`
/// as a number of the type `kind`. One whose arcs move it between places of both
/// types is refused for that.
fn refused_name(
    slot: &TransitionSlot,
    arcs: &[DeclaredAmount],
    places: &[PlaceSlot],
    (name, kind): (&str, QuantityKind),
) -> Option<Refused> {
    let movers = arcs.iter().enumerate();
    let movers: Vec<_> = (movers.filter(|(_, arc)| arc.amount_name() == Some(name))).collect();
    let Some(&(last, _)) = movers.last() else {
        let why = format!(
            "the transition function of transition {:?} asks for the amount {name:?} by its name, \
             and no arc of the transition names an amount so",
            slot.name
        );
        return Some((Part::Setting(OfTransition::Function), why));
    };
    let holds = |arc: &DeclaredAmount| places[arc.place.0 as usize].meta.quantity;
    let other = holds(movers[0].1).filter(|other| *other != kind)?;
    if movers.iter().any(|(_, arc)| holds(arc) != Some(other)) {
        return None;
    }
    let movers: Vec<String> = movers.iter().map(|(_, arc)| way_words(arc)).collect();
    let why = format!(
        "transition {:?} names the amount {name:?}, along {}: the transition function asks for it \
         as AmountByName::<{}>, and it is a {} number: ask with AmountByName::<{}>",
        slot.name,
        movers.join(" and "),
        kind.number_type(),
        other.word(),
        other.number_type()
    );
    Some((Part::Amount(last), why))
}

/// Why `slot` may not have its `arcs` at one place together, place by place in
/// the order they are first named, inputs first: several of one kind; or, but
/// for a place among the `unsound` ones, more than the place can hold in what
/// they take, read and survey.
fn refused_at_one_place(
    slot: &TransitionSlot,
    arcs: &[DeclaredAmount],
    places: &[PlaceSlot],
    unsound: &[PlaceId],
) -> Vec<Refused> {
    let arcs = arcs.iter().enumerate();
    let (inputs, outputs): (Vec<_>, Vec<_>) = arcs.partition(|(_, arc)| arc.does.is_input());
    let in_order: Vec<(usize, &DeclaredAmount)> = inputs.into_iter().chain(outputs).collect();
    let mut found = Vec::new();
    for place in first_of_each(in_order.iter().map(|(_, arc)| arc.place)) {
        let here = || in_order.iter().filter(move |(_, arc)| arc.place == place);
        let on = place_words(places, place);
        let mut sound = !unsound.contains(&place);
        for does in first_of_each(here().map(|(_, arc)| arc.does)) {
            let alike = || here().filter(|(_, arc)| arc.does == does);
            let named: Vec<String> = alike().map(|(_, arc)| format!("{:?}", arc.name)).collect();
            let last = alike().next_back().filter(|_| named.len() > 1);
            let Some(&(last, _)) = last else {
                continue;
            };
            sound = false;
            let (words, of) = match does {
                AmountArcDoes::Take => ("take from", ", of the whole amount"),
                AmountArcDoes::Put => ("put into", ", of the whole amount"),
                AmountArcDoes::Read => ("read a number at", ", of the largest amount"),
                AmountArcDoes::Survey => ("survey", ""),
                AmountArcDoes::Inhibit => ("are inhibited by", ", of the smallest amount"),
            };
            let why = format!(
                "transition {:?} has {} arcs that {words} {on}, {}: one transition has one such \
                 arc there{of}",
                slot.name,
                named.len(),
                named.join(", ")
            );
            found.push((Part::Amount(last), why));
        }
        if sound {
            let of_kind = |does| {
                let mut arcs = here().map(|&(_, arc)| arc);
                arcs.find(|arc| arc.does == does)
            };
            let [taking, reading, surveying] = [
                AmountArcDoes::Take,
                AmountArcDoes::Read,
                AmountArcDoes::Survey,
            ]
            .map(of_kind);
            let said = (
                &*slot.name,
                &*on,
                slot.batch.map_or(1, |batch| batch.at_least),
            );
            let refused = match quantity_at(places, place) {
                Some(AnyQuantity::Whole(at)) => too_much(said, at, [taking, reading, surveying]),
                Some(AnyQuantity::Real(at)) => too_much(said, at, [taking, reading, surveying]),
                None => None,
            };
            let last = here().rfind(|(_, arc)| arc.does.hands());
            found.extend(
                refused
                    .zip(last)
                    .map(|(why, &(at, _))| (Part::Amount(at), why)),
            );
        }
    }
    found
}

/// Why the arcs of the transition named `transition` that take, read and survey
/// `at`, `on` in words, one of each or none, may not stand there together. A
/// batch transition is judged at the least of its times, `least`, for which its
/// take, no more than its place's range, may stand there alone.
fn too_much<Q: Quantity>(
    (transition, on, least): (&str, &str, u64),
    at: &QuantityPlace<Q>,
    arcs: [Option<&DeclaredAmount>; 3],
) -> Option<String> {
    let number = |arc: Option<&DeclaredAmount>| Q::of_any(arc?.amount?);
    let [take, read, at_least] = arcs.map(number);
    let text = |number: Option<Q>| number.map_or_else(String::new, Q::text);
    let [taking, reading, surveying] = arcs.map(|arc| arc.map_or("", |arc| &arc.name));
    let capacity = at.limits().top().text();
    let whole = take.map(|take| Q::within(take.multiplied(least)));
    let (each, of_the_least) = match take {
        Some(take) if least > 1 => (
            format!("{},", each_time_and_at_the_least(take, &text(whole), least)),
            format!(" at its least of {least} times"),
        ),
        _ => (text(take), String::new()),
    };
    Some(
        match leaves_too_little(at.limits(), whole.map(Q::reckoned), read, at_least)? {
            LeavesTooLittle::ForTheRead => format!(
                "transition {transition:?} takes {each} and reads {} at {on}, along arcs {taking:?} and \
             {reading:?}, more than the capacity {capacity} in all: no firing could do both",
                text(read)
            ),
            LeavesTooLittle::ForTheSurvey(left) => format!(
                "transition {transition:?} surveys at least {} at {on}, along arc {surveying:?}, where \
             its other arcs there leave no more than {} of the capacity {capacity}{of_the_least}: no firing \
             could do both",
                text(at_least),
                left.text()
            ),
        },
    )
}

/// Each of `all` once, in the order they first come.
fn first_of_each<T: PartialEq>(all: impl Iterator<Item = T>) -> Vec<T> {
    let mut found = Vec::new();
    for each in all {
        if !found.contains(&each) {
            found.push(each);
        }
    }
    found
}

/// Why an input arc and an output arc of `slot` may not have one name: either
/// moves an amount, and they stand on two places.
fn refused_names(
    slot: &TransitionSlot,
    arcs: &[DeclaredAmount],
    places: &[PlaceSlot],
) -> Vec<Refused> {
    let of = |input| {
        (arcs.iter().enumerate())
            .filter(move |(_, arc)| arc.does.is_input() == input)
            .map(|(at, arc)| (&arc.name, arc.place, Part::Amount(at)))
    };
    let inputs = slot.input_names.iter().zip(&slot.inputs).enumerate();
    let inputs = inputs.map(|(at, (name, (place, _)))| (name, *place, Part::Input(at)));
    let outputs = slot.output_names.iter().zip(&slot.outputs).enumerate();
    let outputs = outputs.map(|(at, (name, place))| (name, *place, Part::Output(at)));
    let outputs: Vec<_> = outputs.chain(of(false)).collect();
    inputs
        .chain(of(true))
        .filter_map(|(name, taken, input)| {
            let &(_, put, output) = outputs.iter().find(|(other, ..)| *other == name)?;
            let moves = |arc| matches!(arc, Part::Amount(_));
            (put != taken && (moves(input) || moves(output))).then(|| {
                let why = format!(
                    "transition {:?} names {name:?} an input arc on {} and an output arc on {}: \
                     where an arc moves an amount, two arcs of one name share their place",
                    slot.name,
                    place_words(places, taken),
                    place_words(places, put)
                );
                (output, why)
            })
        })
        .collect()
}

/// The places of `arcs`, which name the amounts `named`, each with what a firing does there: those of the arcs
/// that take, then of those that put, then the others.
fn places_of(
    arcs: &[DeclaredAmount],
    named: &[NamedAmount],
    places: &[PlaceSlot],
) -> Vec<AnyAmountAt> {
    fn at<Q: AmountSealed>(
        place: PlaceId,
        arcs: &[DeclaredAmount],
        named: &[NamedAmount],
    ) -> AnyAmountAt {
        let of = |does| {
            let on_it = |arc: &DeclaredAmount| arc.place == place && arc.does == does;
            let arc = arcs.iter().position(on_it)?;
            // Of an amount left to the transition function, the most it may be.
            let left = arcs[arc].is_left();
            let most = || arcs[arc].chosen.as_ref().filter(|_| left)?.stand.1;
            Some((Q::of_any(arcs[arc].amount.or_else(most)?)?, arc))
        };
        let amount = |arc: Option<(Q, usize)>| arc.map(|(amount, _)| amount);
        let (take, read, put) = (
            of(AmountArcDoes::Take),
            of(AmountArcDoes::Read),
            of(AmountArcDoes::Put),
        );
        let left = arcs
            .iter()
            .position(|arc| arc.place == place && arc.is_left());
        let left = left.and_then(|arc| {
            let (least, most) = arcs[arc].chosen.as_ref()?.stand;
            let least = Q::of_any(least)?;
            let most = most.and_then(Q::of_any);
            let limits = LeftLimits { least, most };
            Some(Left { arc, limits })
        });
        let names = |does| {
            let on_it = |arc: &DeclaredAmount| arc.place == place && arc.does == does;
            let arc = arcs.iter().position(on_it)?;
            let name = arcs[arc].amount_name()?;
            let named = named.iter().position(|named| named.name == name)?;
            Some((named, arc))
        };
        let (named_take, named_put) = (names(AmountArcDoes::Take), names(AmountArcDoes::Put));
        let holds = take.or(read).or(put).is_some() || left.is_some();
        let holds = holds || named_take.or(named_put).is_some();
        Q::at(AmountAt {
            place,
            take,
            read,
            at_least: amount(of(AmountArcDoes::Survey)),
            inhibitor: amount(of(AmountArcDoes::Inhibit)),
            put,
            left,
            named_take,
            named_put,
            one_take: None,
            one_put: None,
            hold: holds.then(|| QuantityHold::of_firing(amount(take), amount(put), amount(read))),
        })
    }
    let of = |does| arcs.iter().filter(move |arc| arc.does == does);
    let in_order = of(AmountArcDoes::Take).chain(of(AmountArcDoes::Put));
    let in_order = in_order.chain(arcs).map(|arc| arc.place);
    first_of_each(in_order)
        .into_iter()
        .filter_map(|place| {
            Some(match places[place.0 as usize].meta.quantity? {
                QuantityKind::Whole => at::<i64>(place, arcs, named),
                QuantityKind::Real => at::<f64>(place, arcs, named),
            })
        })
        .collect()
}
