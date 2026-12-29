//! An output arc into a quantitative place that leaves its amount to the
//! transition function: what a designer writes, how the function's result
//! carries the amount, and how it is judged as the firing lands.
//!
//! Such an arc stands among the outputs of its transition, a position of the
//! tuple or a field of the struct, since the function gives a value along it:
//! a number of the place's own type, which the compiler checks. It is never
//! given by its type, as a token of a [routed](crate::RoutedOutput) result is.
//!
//! The most it declares counts as the arc's put from the firing's first moment
//! until it lands: room is kept for it, none where it is any. A limit may be a
//! net parameter, read as it stands at that moment: one set meanwhile applies
//! from the next firing. As the firing lands, before any of its tokens is judged,
//! each amount given is compared with its arc's limits, in the order the arcs are
//! declared, and one at fault fails the firing, whatever tries remain
//! ([`FailureKind::Unplaced`]). An arc may require its limits to be checked again
//! as the firing lands: the amount is then within both.
//!
//! [`FailureKind::Unplaced`]: crate::FailureKind::Unplaced

use std::any::{TypeId, type_name};
use std::fmt;
use std::marker::PhantomData;

use crate::amount_arcs::{AmountArcDoes, AmountLimit, ChosenAmount, DeclaredAmount, Moves};
use crate::arc::{NamedArc, OutputArcRef, OutputSpec};
use crate::binding_function::BindingBound;
use crate::erased::{ErasedOutput, OutputTarget, Produced};
use crate::error::{ALSO, ResultRefusal, beside};
use crate::ids::{Family, FiringId, PlaceId, PlaceRef, QuantityRef, TransitionId};
use crate::lent::Out;
use crate::net::Net;
use crate::quantity::Quantity;
use crate::quantity_place::AnyAmount;
use crate::sealed::{AcceptsSealed, OutputPosition};
use crate::transition::TransitionSlot;
use crate::transition_fn::{Accepts, IntoTokens, Shape};

// ----- what a designer writes -----------------------------------------------------

/// An output arc into a quantitative place that leaves its amount to the
/// transition function, which [`QuantityRef::put_by_function`] makes. `M` tells
/// whether it has declared its most, without which it is no output arc.
/// Hidden: its name is not settled.
#[doc(hidden)]
#[must_use = "an arc does nothing until it stands among a transition's outputs"]
#[derive(Debug, Clone, PartialEq)]
pub struct PutByFunctionArc<Q, M = MostDeclared> {
    place: QuantityRef<Q>,
    at_least: Option<BindingBound<Q>>,
    /// `None` for any.
    at_most: Option<BindingBound<Q>>,
    rechecks: bool,
    most: PhantomData<fn() -> M>,
}

/// Of a [`PutByFunctionArc`]: it has declared its most. Hidden: its name is not
/// settled.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MostDeclared {}

/// Of a [`PutByFunctionArc`]: it has yet to declare its most. Hidden: its name
/// is not settled.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MostToDeclare {}

/// The amount a transition function gives along an arc that leaves it to the
/// function, on its way to the landing. Nobody outside the crate makes one: a
/// function gives the number itself, or an `Option` of it. Hidden: its name is
/// not settled.
#[doc(hidden)]
#[derive(Debug, Clone, Copy)]
pub struct GivenAmount<Q>(Q);

impl<Q: Quantity> QuantityRef<Q> {
    /// An output arc into this place whose amount the transition function
    /// gives, up to a most the arc declares: a number, `.at_most(2.0)`, or
    /// `.at_most_any()` into a place with no capacity. With `.at_least(0.1)` it
    /// gives no less, 0 unless declared. Each is a number of the place's own
    /// type, or a net parameter of that type,
    /// `.at_most(Parameter::named("load"))`. Named last, `.named("dissolved")`, it stands among the
    /// transition's outputs, and the function gives a number in its position,
    /// or an `Option` of one, where `None` puts nothing. In a struct of outputs
    /// that `#[derive(Outputs)]` generated the field names it.
    ///
    /// A firing goes by both limits as they stand at its first moment, and a
    /// parameter set while it is under way applies from the next firing. Room for
    /// the most is kept from that moment, and what the function does not use is
    /// free as the firing lands. An amount that is not finite, below 0 or outside
    /// the limits fails the firing as it lands, whatever tries remain, and nothing
    /// of it lands.
    ///
    /// ```
    /// use petritype::{Amount, AmountArc, NetBuilder};
    ///
    /// let mut b = NetBuilder::new();
    /// let gas = b.quantitative_place::<f64>("Gas");
    /// b.seed_amount(gas, 5.0);
    /// let water = b.quantitative_place::<f64>("Water");
    /// b.capacity(water, 3.0);
    /// let notes = b.place::<String>("Notes");
    /// let dissolve = b
    ///     .transition(
    ///         "Dissolve",
    ///         (Amount::<f64>::named("gas"),),
    ///         (
    ///             water.put_by_function().at_most(2.0).named("dissolved"),
    ///             notes.named("note"),
    ///         ),
    ///         |gas: AmountArc<f64>| (gas.arc_amount.map(|gas| gas / 2.0), "half of it".to_owned()),
    ///     )
    ///     .amount_arc(gas.take(1.0).named("gas"))
    ///     .waits_for_launch()
    ///     .inline()
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// net.fire(dissolve)?;
    /// assert_eq!(net.level(water).coming, 2.0, "room for the most is kept");
    /// net.launch(dissolve, petritype::control::Value::None)?;
    /// assert_eq!((net.level(water).amount, net.level(water).coming), (0.5, 0.0));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`build`](crate::NetBuilder::build) refuses a limit that is not finite,
    /// a least below 0 or above the most, a parameter the net lacks or that is of
    /// another type, a most that is not above 0, that is
    /// no more than the place's
    /// [absolute tolerance](crate::NetBuilder::absolute_tolerance) or
    /// more than its capacity less its minimum, any into a place with a
    /// capacity, and a [placement function](crate::PlacementFunction) on the
    /// transition, which answers tokens alone. A parameter set so that it would
    /// cause this is refused, and keeps its value.
    pub fn put_by_function(self) -> PutByFunctionArc<Q, MostToDeclare> {
        PutByFunctionArc {
            place: self,
            at_least: None,
            at_most: None,
            rechecks: false,
            most: PhantomData,
        }
    }
}

impl<Q: Quantity, M> PutByFunctionArc<Q, M> {
    /// This arc with the least the function gives along it, a number of the
    /// place's own type, 0 or more, or a net parameter of that type; 0 unless
    /// declared.
    pub fn at_least(self, at_least: impl Into<BindingBound<Q>>) -> Self {
        PutByFunctionArc {
            at_least: Some(at_least.into()),
            ..self
        }
    }

    /// This arc with its limits checked again as a firing lands, for which one of
    /// them is a net parameter: what the function gives is then within those the
    /// firing began with and within those as it lands, or the firing fails. Without
    /// it a parameter set while a firing is under way applies from the next firing.
    ///
    /// ```
    /// use petritype::control::Value;
    /// use petritype::{NetBuilder, Parameter};
    ///
    /// let mut b = NetBuilder::new();
    /// let water = b.quantitative_place::<f64>("Water");
    /// b.param("load", 2.0);
    /// let arc = water
    ///     .put_by_function()
    ///     .at_most(Parameter::named("load"))
    ///     .recheck_limits_when_landing();
    /// let dissolve = b
    ///     .transition("Dissolve", (), (arc.named("dissolved"),), || (1.5,))
    ///     .waits_for_launch()
    ///     .inline()
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// net.fire(dissolve)?;
    /// net.set_param("load", 1.0)?;
    /// let firing = net.launch(dissolve, Value::None)?;
    /// assert!(!firing.outcome().expect("it ended").landed());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`build`](crate::NetBuilder::build) refuses it where neither limit is a net
    /// parameter.
    ///
    /// Hidden: its name is not settled.
    #[doc(hidden)]
    pub fn recheck_limits_when_landing(self) -> Self {
        PutByFunctionArc {
            rechecks: true,
            ..self
        }
    }

    /// This arc with the most the function gives along it, a number of the
    /// place's own type, above 0, for which each firing keeps room, or a net
    /// parameter of that type.
    pub fn at_most(self, at_most: impl Into<BindingBound<Q>>) -> PutByFunctionArc<Q> {
        self.with_most(Some(at_most.into()))
    }

    /// This arc with any amount for its most, into a place with no capacity:
    /// no room is kept.
    pub fn at_most_any(self) -> PutByFunctionArc<Q> {
        self.with_most(None)
    }

    fn with_most(self, at_most: Option<BindingBound<Q>>) -> PutByFunctionArc<Q> {
        PutByFunctionArc {
            place: self.place,
            at_least: self.at_least,
            at_most,
            rechecks: self.rechecks,
            most: PhantomData,
        }
    }
}

impl<Q: Quantity> PutByFunctionArc<Q> {
    /// This arc with its name, for a tuple of outputs.
    pub fn named(self, name: impl Into<String>) -> NamedArc<Self> {
        NamedArc::new(name.into(), self)
    }

    fn spec_named(&self, name: String) -> OutputSpec {
        OutputSpec {
            place: self.place.id(),
            net: self.place.net(),
            name,
            declared: Default::default(),
            left: Some(LeftToFunction {
                zero: Q::ZERO.any(),
                at_least: self.at_least.clone().map(|least| least.map(Q::any)),
                at_most: self.at_most.clone().map(|most| most.map(Q::any)),
                rechecks: self.rechecks,
            }),
        }
    }
}

/// The limits of an arc that leaves its amount to the transition function, as
/// written.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LeftToFunction {
    /// 0 of the place's type.
    pub(crate) zero: AnyAmount,
    /// `None` for 0.
    pub(crate) at_least: Option<AmountLimit>,
    /// `None` for any.
    pub(crate) at_most: Option<AmountLimit>,
    /// Whether they are checked again as a firing lands.
    pub(crate) rechecks: bool,
}

/// It stands in a tuple of outputs beside those of tokens.
impl<Q: Quantity> OutputPosition for NamedArc<PutByFunctionArc<Q>> {
    type Token = GivenAmount<Q>;

    fn spec(&self) -> OutputSpec {
        self.arc().spec_named(self.name().to_owned())
    }
}

macro_rules! given {
    ($($number:ty),*) => {$(
        /// The number itself goes along an arc that leaves its amount to the
        /// transition function.
        impl IntoTokens<GivenAmount<$number>> for $number {
            const SHAPE: Shape = Shape::UNTOLD;

            fn for_each_token(self, push: &mut dyn FnMut(Out<GivenAmount<$number>>)) {
                push(Out::New(GivenAmount(self)));
            }
        }

        /// `None` puts nothing.
        impl IntoTokens<GivenAmount<$number>> for Option<$number> {
            const SHAPE: Shape = Shape::UNTOLD;

            fn for_each_token(self, push: &mut dyn FnMut(Out<GivenAmount<$number>>)) {
                if let Some(amount) = self {
                    push(Out::New(GivenAmount(amount)));
                }
            }
        }
    )*};
}
given!(i64, f64);

/// It takes a field of a struct of outputs, which names it.
impl<Q: Quantity, V: IntoTokens<GivenAmount<Q>>> AcceptsSealed<V> for PutByFunctionArc<Q> {
    type Token = GivenAmount<Q>;

    fn spec(&self, name: String) -> OutputSpec {
        self.spec_named(name)
    }

    fn arc_ref(&self, name: &str) -> OutputArcRef<GivenAmount<Q>> {
        OutputArcRef::new(
            PlaceRef::new(Family(self.place.net()), self.place.id()),
            name,
        )
    }

    fn token_type() -> (TypeId, &'static str) {
        (
            TypeId::of::<GivenAmount<Q>>(),
            type_name::<GivenAmount<Q>>(),
        )
    }

    fn shape() -> Shape {
        V::SHAPE
    }

    fn push(value: V, index: usize, out: &mut Produced) {
        value.for_each_token(&mut |amount| {
            out.push((OutputTarget::Index(index), ErasedOutput::from(amount)));
        });
    }
}

#[diagnostic::do_not_recommend]
impl<Q: Quantity, V: IntoTokens<GivenAmount<Q>>> Accepts<V> for PutByFunctionArc<Q> {}

// ----- a firing's result ----------------------------------------------------------

/// What a position among a transition's outputs is: an output arc of tokens,
/// by its index among those, or one that leaves its amount to the function, by
/// its index among the transition's arcs of amounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Position {
    Tokens(usize),
    Amount(usize),
}

/// What a firing's transition function gave along the arcs that left their
/// amounts to it, as the places keep them: each with its arc's index among the
/// transition's arcs of amounts. Empty for every other firing.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Given(Vec<(usize, AnyAmount)>);

impl Given {
    /// What was given along the arc at `arc`, `None` where it left nothing to
    /// the function.
    pub(crate) fn along(&self, arc: usize) -> Option<AnyAmount> {
        let mut given = self.0.iter();
        given.find_map(|&(at, amount)| (at == arc).then_some(amount))
    }
}

/// A firing's result with an amount its output arc does not allow: not finite,
/// below 0, outside the arc's least and most, or, where the most is any, more
/// than the place has room for. Every such arc is told. The firing fails with
/// this as its [`FiringFailed::error`](crate::FiringFailed::error), as
/// [`FailureKind::Unplaced`](crate::FailureKind::Unplaced), before any of its
/// outputs land. Hidden: its name is not settled.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct AmountsRefused {
    /// The transition whose firing it was.
    pub transition: TransitionId,
    /// Its name, for the message.
    pub name: String,
    /// Each arc at fault, in the order declared; one alone where the result is
    /// refused for a token besides.
    pub faults: Vec<AmountFault>,
    /// Why the result is refused besides: see
    /// [`OutputRefused::also`](crate::OutputRefused::also).
    pub also: Vec<ResultRefusal>,
}

/// Its numbers are equal as they are told, so each is equal to itself.
impl Eq for AmountsRefused {}

/// One arc of an [`AmountsRefused`]. Hidden, as that is.
#[doc(hidden)]
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct AmountFault {
    /// The output arc's name.
    pub arc: String,
    /// The quantitative place, and its name for the message.
    pub place: PlaceId,
    pub place_name: String,
    /// The least and the most of the arc as its firing began, the most `None` for
    /// any.
    pub at_least: AnyAmount,
    pub at_most: Option<AnyAmount>,
    /// What the function gave, `None` for nothing.
    pub gave: Option<AnyAmount>,
    /// Why that is not put there, in words that follow the arc's name and its
    /// place's.
    pub why: String,
}

/// Two of the same words are equal, a number given that is not finite included.
impl PartialEq for AmountFault {
    fn eq(&self, other: &Self) -> bool {
        self.place == other.place && self.to_string() == other.to_string()
    }
}

impl Eq for AmountFault {}

impl fmt::Display for AmountFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let AmountFault {
            arc,
            place_name,
            why,
            ..
        } = self;
        write!(f, "output arc {arc:?} to place {place_name:?} {why}")
    }
}

impl fmt::Display for AmountsRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "transition {:?}: ", self.name)?;
        for (at, fault) in self.faults.iter().enumerate() {
            write!(f, "{}{fault}", if at == 0 { "" } else { ALSO })?;
        }
        f.write_str(&beside(&self.also))
    }
}

impl std::error::Error for AmountsRefused {}

impl Net {
    /// `produced`, the result of the firing `by` of `transition`, parted: the
    /// tokens, addressed by the index of their arc among those of tokens, and
    /// the amounts given along the arcs that left theirs to the function, each
    /// judged in the order declared by the limits the firing began with; and every
    /// such arc at fault, by its position among the transition's outputs. `moves` is
    /// what the firing has done since its first moment.
    pub(crate) fn part_given(
        &self,
        transition: TransitionId,
        by: FiringId,
        produced: Produced,
        moves: Option<&Moves>,
    ) -> (Produced, Given, Vec<(usize, AmountFault)>) {
        let slot = &self.transitions[transition.0 as usize];
        let amounts = slot.amounts.as_deref();
        let Some(amounts) = amounts.filter(|amounts| !amounts.positions.is_empty()) else {
            return (produced, Given::default(), Vec::new());
        };
        let mut tokens = Vec::with_capacity(produced.len());
        let mut gave: Vec<(usize, AnyAmount)> = Vec::new();
        for (target, output) in produced {
            match target {
                OutputTarget::Index(at) => match amounts.positions[at] {
                    Position::Tokens(at) => tokens.push((OutputTarget::Index(at), output)),
                    Position::Amount(arc) => gave.push((arc, amount_of(&output))),
                },
                OutputTarget::Arc(_) => tokens.push((target, output)),
            }
        }
        let kept = amounts.of_a_firing(moves.unwrap_or(amounts.moves()));
        let (mut given, mut faults) = (Vec::new(), Vec::new());
        for (arc, declared) in amounts.arcs.iter().enumerate() {
            let left = declared.chosen.as_ref();
            let Some(chosen) = left.filter(|chosen| chosen.named.is_none()) else {
                continue;
            };
            let (at_least, at_most) = kept.began_with(arc);
            let gave = gave.iter().find(|(at, _)| *at == arc);
            let gave = gave.map(|&(_, amount)| amount);
            match kept.given(&self.places, arc, chosen, gave, by) {
                Ok(amount) => given.push((arc, amount)),
                Err(why) => {
                    let mut positions = amounts.positions.iter();
                    let at = positions.position(|each| *each == Position::Amount(arc));
                    let fault = AmountFault {
                        arc: declared.name.clone(),
                        place: declared.place,
                        place_name: self.place_name(declared.place),
                        at_least,
                        at_most,
                        gave,
                        why,
                    };
                    faults.push((at.expect("an output arc given has a position"), fault));
                }
            }
        }
        (tokens, Given(given), faults)
    }
}

/// The number `output` carries, one a function gave along an arc that left its
/// amount to it.
fn amount_of(output: &ErasedOutput) -> AnyAmount {
    fn read<Q: Quantity>(token: &crate::place::ErasedToken) -> Option<AnyAmount> {
        let given = token.downcast_ref::<GivenAmount<Q>>();
        given.map(|GivenAmount(amount)| amount.any())
    }
    match output {
        ErasedOutput::New(token) => read::<i64>(token)
            .or_else(|| read::<f64>(token))
            .expect("the compiler checked that a number goes along the arc"),
        ErasedOutput::PassedOn(..) => {
            unreachable!("no token is an amount, so none is passed on along the arc")
        }
    }
}

// ----- the declaration ------------------------------------------------------------

/// The arc of `spec`, one of a transition's outputs that leaves its amount to
/// the function, as the transition keeps it.
pub(crate) fn declared(name: String, place: PlaceId, left: LeftToFunction) -> DeclaredAmount {
    DeclaredAmount {
        name,
        place,
        does: AmountArcDoes::Put,
        amount: None,
        chosen: Some(Box::new(ChosenAmount {
            named: None,
            at_least: left.at_least,
            at_most: left.at_most,
            rechecks: left.rechecks,
            stand: (left.zero, None),
        })),
    }
}

/// Why the transition function of `slot` cannot give the amount of an arc that
/// leaves it to that function: its placement function answers tokens alone.
pub(crate) fn refused_result(slot: &TransitionSlot) -> Option<String> {
    let (placement, _) = slot.placement_function.as_ref()?;
    Some(format!(
        "its transition has the placement function {placement:?}, which answers tokens and no \
         amount: declare a number, or no placement function"
    ))
}
