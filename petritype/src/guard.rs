//! Guards: a condition on the tokens one firing would take, across its
//! arcs (the literature's guard of a coloured Petri net).
//!
//! A guard names the input arcs of its transition and the parameters of the
//! net it asks for, some or all, and is handed only those, by reference;
//! never the net. It is made only through [`Guard`]:
//!
//! | made by | says |
//! |---|---|
//! | [`Guard::function`] | a designer's function, by its name, says yes |
//! | [`Guard::same_key`] | two arcs' tokens have one value for a key of each |
//! | [`Guard::all_of`] | every one of several guards says yes |
//!
//! What a designer's guard is handed for each name is fixed by what the
//! name is, and checked when the net is built
//! ([`BuildError::GuardRefused`](crate::BuildError::GuardRefused)):
//!
//! | the name is | the transition function is handed | the guard is handed |
//! |---|---|---|
//! | a [`TakeArc`](crate::TakeArc) or [`ReadArc`](crate::ReadArc) | `Lent<T>`, `&T` | `&T` |
//! | a [`TakeArc::list_of`](crate::TakeArc::list_of), [`ReadArc::list_of`](crate::ReadArc::list_of), a list of 1 included, [`ResetArc`](crate::ResetArc) or [`SurveyArc`](crate::SurveyArc) | `Vec<Lent<T>>` or `Vec<&T>` | `&[&T]`, oldest first |
//! | a parameter of the net, [`NetBuilder::param`](crate::NetBuilder::param) | `T`, if it takes [`Param<T>`](crate::Param) | `&T` |
//!
//! An arc inside a wiring of `#[derive(Inputs)]` is named by its field, as
//! the transition function names it. The number of names and the function's
//! arity agree when the program compiles.
//!
//! A guard gives the same answer for the same inputs: it reads no clock and
//! nothing outside what it is handed, which is stated rather than enforced.
//! How often it is asked is not promised. Until copying is settled, it is
//! handed the tokens themselves.
//!
//! ```
//! use petritype::{Guard, Launch, Lent, NetBuilder, ReadArc, TakeArc};
//!
//! #[derive(Debug, Clone)]
//! struct Parcel { weight: f64 }
//! #[derive(Debug, Clone)]
//! struct Van { room: f64 }
//!
//! let mut b = NetBuilder::new();
//! let dock = b.place::<Parcel>("Dock");
//! let vans = b.place::<Van>("Vans");
//! let loaded = b.place::<Parcel>("Loaded");
//! b.param("margin", 1.0_f64);
//! b.seed(dock, [Parcel { weight: 9.5 }, Parcel { weight: 4.0 }]);
//! b.seed(vans, [Van { room: 6.0 }]);
//! b.transition(
//!     "Load",
//!     (TakeArc::new(dock).named("parcel"), ReadArc::new(vans).named("van")),
//!     (loaded.named("loaded").passing_on("parcel"),),
//!     |parcel: Lent<Parcel>, _van: &Van| (parcel.pass_on(),),
//! )
//! .guard(Guard::function(
//!     "fits",
//!     ("parcel", "van", "margin"),
//!     |parcel: &Parcel, van: &Van, margin: &f64| parcel.weight + margin <= van.room,
//! ));
//! let mut net = b.build()?;
//!
//! net.fire_with(None, Launch::WAIT)?;
//! let (token, _) = net.tokens(loaded.id()).next().unwrap();
//! assert_eq!(net.token::<Parcel>(loaded.id(), token).unwrap().weight, 4.0, "the heavy one waits");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use std::any::TypeId;
use std::fmt;
use std::sync::Arc;

use crate::arity::for_each_arity;
use crate::builder::faults::OfArcs;
use crate::error::{FunctionRefusal, GuardRefusal};
use crate::filter::FunctionId;
use crate::keys::KeyKind;
use crate::net::arc_meta;
use crate::param::{ParamSlot, param_slot};
use crate::place::PlaceSlot;
use crate::sealed::{ErasedGuard, ErasedGuardFn, GuardArg, GuardFnSealed, GuardInput, Handed};
use crate::search::Pin;
use crate::transition::TransitionSlot;

/// A transition's guard: given with
/// [`TransitionBuilder::guard`](crate::TransitionBuilder::guard). See the
/// [module](crate::guard) for what a designer's guard is handed.
#[derive(Clone)]
pub struct Guard {
    info: GuardInfo,
}

impl Guard {
    /// A designer's guard: `f`, named `name`, handed what `asks` names, in
    /// that order, by reference, and answering yes or no.
    ///
    /// `asks` is a tuple of names, each an input arc of the transition the
    /// guard is given to or a parameter of the net, `("parcel", "van",
    /// "margin")`, and `("season",)` for one; `f` takes one argument per
    /// name, in the same order. What each argument's type must be is said
    /// in the [module](crate::guard) and checked when the net is built.
    ///
    /// The name is what the wire and a drawing show of it, and one name
    /// stands for one function in a net, guards and filters together
    /// ([`BuildError::DuplicateFunctionName`](crate::BuildError::DuplicateFunctionName)).
    /// A panic in it goes on to the caller of whatever asked it.
    /// Changing a token through interior mutability here, a lock or an atomic
    /// reached through `&T`, is bad practice and at the designer's own risk:
    /// nothing undoes it.
    pub fn function<Names, Args, F>(name: impl Into<String>, asks: Names, f: F) -> Guard
    where
        F: GuardFn<Names, Args> + 'static,
    {
        let ErasedGuard { asks, handed, call } = GuardFnSealed::erase(f, asks);
        Guard::of(GuardInfo::Function(GuardFunction {
            name: name.into(),
            asks,
            handed,
            function: TypeId::of::<F>(),
            captures_nothing: size_of::<F>() == 0,
            call,
        }))
    }

    /// `same_key`: the token of the input arc named `first.0` and the token
    /// of the input arc named `second.0` have one value for the keys
    /// `first.1` and `second.1` their places declare.
    ///
    /// The engine pairs through the key index: of the two arcs, the one
    /// declared later is looked up by the value of the earlier one's token.
    /// Both arcs hand the transition function one token; on a transition
    /// that [fires in batches](crate::TransitionBuilder::batch), each time
    /// pairs one token, so an arc that takes and declares `list_of(1)`
    /// pairs with another such arc, or with a read arc of one token, which
    /// declares no list. Each is the only arc of the transition on its
    /// place; an arc is paired on or paired from, never both. A key with a
    /// fraction is refused, and so are two keys of different kinds; a token
    /// that lacks its key pairs with nothing, not even with another that
    /// lacks one. See
    /// [`BuildError::GuardRefused`](crate::BuildError::GuardRefused).
    pub fn same_key<A, B, C, D>(first: (A, B), second: (C, D)) -> Guard
    where
        A: Into<String>,
        B: Into<String>,
        C: Into<String>,
        D: Into<String>,
    {
        Guard::of(GuardInfo::SameKey {
            arcs: [
                ArcKey {
                    arc: first.0.into(),
                    key: first.1.into(),
                },
                ArcKey {
                    arc: second.0.into(),
                    key: second.1.into(),
                },
            ],
        })
    }

    /// `all_of`: every one of `guards` says yes. Refused with none. A
    /// `same_key` inside it still pairs through the key index, and a
    /// designer's guard beside it is asked only of the pairs it gives.
    pub fn all_of(guards: impl IntoIterator<Item = Guard>) -> Guard {
        Guard::of(GuardInfo::AllOf {
            guards: guards.into_iter().map(|guard| guard.info).collect(),
        })
    }

    /// What this guard is, as the read API, the wire and a drawing see it.
    pub fn info(&self) -> &GuardInfo {
        &self.info
    }

    /// The guard as the net keeps it.
    pub(crate) fn into_info(self) -> GuardInfo {
        self.info
    }

    fn of(info: GuardInfo) -> Guard {
        Guard { info }
    }
}

impl fmt::Debug for Guard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.info, f)
    }
}

/// A guard as a transition keeps it and a reader sees it:
/// [`TransitionInfo::guard`](crate::TransitionInfo::guard).
///
/// With the `serde` feature it is `Serialize` in the protocol's shape:
/// `{"function": "same_key", "arcs": [{"arc": "parcel", "key": "zone"},
/// {"arc": "van", "key": "zone"}]}`, `{"function": "all_of", "guards":
/// [..]}`, and a designer's by its name alone, `{"function": "fits"}`.
///
/// `#[non_exhaustive]`: match with a `_` arm.
#[derive(Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GuardInfo {
    /// [`Guard::same_key`]: two arcs, each with a key of its place.
    SameKey {
        /// The two arcs and their keys, as written.
        arcs: [ArcKey; 2],
    },
    /// [`Guard::all_of`]: every one of these guards.
    AllOf {
        /// The guards, in the order written.
        guards: Vec<GuardInfo>,
    },
    /// [`Guard::function`]: a designer's function.
    Function(GuardFunction),
}

/// An input arc named with a key of its place: one side of a
/// [`same_key`](Guard::same_key).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ArcKey {
    /// The input arc's name.
    pub arc: String,
    /// The key its place declares.
    pub key: String,
}

/// A designer's guard: its name, what it asks for and the function. Made
/// by [`Guard::function`].
///
/// Two are equal when they have the same name: the name is what the
/// definition and the wire carry, and a net holds one function under a
/// name.
#[derive(Clone)]
pub struct GuardFunction {
    name: String,
    /// The names it asks for, in the order of the function's arguments.
    asks: Vec<String>,
    /// What each argument of the function is, beside
    /// [`asks`](GuardFunction::asks): what the build checks the input of
    /// that name against.
    handed: Vec<Handed>,
    /// The type of the function itself: what tells two functions under one
    /// name apart, which a build refuses.
    function: TypeId,
    /// Whether the function captures nothing, so that its type alone says
    /// which function it is.
    captures_nothing: bool,
    call: Arc<ErasedGuardFn>,
}

impl GuardFunction {
    /// Its name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The input arcs and parameters it asks for, by name, in the order of
    /// the function's arguments.
    pub fn asks(&self) -> &[String] {
        &self.asks
    }

    /// Which function it is.
    pub(crate) fn id(&self) -> FunctionId {
        FunctionId::of(self.function, self.captures_nothing, &self.call)
    }

    /// Asks it of these inputs, one per name it asks for, in that order.
    pub(crate) fn passes(&self, inputs: &[GuardInput<'_>]) -> bool {
        (self.call)(inputs)
    }
}

impl PartialEq for GuardFunction {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Eq for GuardFunction {}

impl std::hash::Hash for GuardFunction {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.name.hash(state);
    }
}

impl fmt::Debug for GuardFunction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GuardFunction")
            .field("name", &self.name)
            .field("asks", &self.asks)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for GuardInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GuardInfo::SameKey { arcs } => f.debug_tuple("same_key").field(arcs).finish(),
            GuardInfo::AllOf { guards } => f.debug_tuple("all_of").field(guards).finish(),
            GuardInfo::Function(function) => fmt::Debug::fmt(function, f),
        }
    }
}

impl GuardInfo {
    /// The function's name: `"same_key"`, `"all_of"`, or the designer's own.
    pub fn name(&self) -> &str {
        match self {
            GuardInfo::SameKey { .. } => "same_key",
            GuardInfo::AllOf { .. } => "all_of",
            GuardInfo::Function(function) => function.name(),
        }
    }

    /// Calls `f` with this guard and each one `all_of` joins, depth first.
    pub(crate) fn visit<'g>(&'g self, f: &mut impl FnMut(&'g GuardInfo)) {
        f(self);
        if let GuardInfo::AllOf { guards } = self {
            for guard in guards {
                guard.visit(f);
            }
        }
    }

    /// Every designer's guard in this one, as its name, its function's
    /// type and what it asks for: two under one name that differ in either
    /// are two functions.
    pub(crate) fn designers(&self) -> Vec<(&str, (TypeId, &[String]))> {
        let mut found = Vec::new();
        self.visit(&mut |guard| {
            if let GuardInfo::Function(function) = guard {
                found.push((function.name(), (function.function, function.asks())));
            }
        });
        found
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for GuardInfo {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("function", self.name())?;
        match self {
            GuardInfo::SameKey { arcs } => map.serialize_entry("arcs", arcs)?,
            GuardInfo::AllOf { guards } => map.serialize_entry("guards", guards)?,
            GuardInfo::Function(_) => {}
        }
        map.end()
    }
}

// ----- what a build checks -----------------------------------------------------

/// A designer's guard of a transition with each name it asks for found
/// when the net was built: what the search asks.
#[derive(Clone, Debug)]
pub(crate) struct Asked {
    /// The guard.
    pub(crate) function: GuardFunction,
    /// What each name it asks for is, in the order of its names.
    pub(crate) inputs: Vec<AskedInput>,
}

impl Asked {
    /// The input arcs it names, by index, in the order of its names.
    pub(crate) fn arcs(&self) -> impl Iterator<Item = usize> + '_ {
        self.inputs.iter().filter_map(|input| match input {
            AskedInput::Arc(arc) => Some(*arc),
            AskedInput::Amount(_) | AskedInput::Given(_) | AskedInput::Param(_) => None,
        })
    }

    /// The arcs of an amount it names, by index, in the order of its names.
    pub(crate) fn amounts(&self) -> impl Iterator<Item = usize> + '_ {
        self.inputs.iter().filter_map(|input| match input {
            AskedInput::Amount(arc) => Some(*arc),
            AskedInput::Arc(_) | AskedInput::Given(_) | AskedInput::Param(_) => None,
        })
    }
}

/// One name a designer's guard asks for, found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AskedInput {
    /// An input arc, by its index among the transition's input arcs.
    Arc(usize),
    /// An input arc that takes, reads or surveys an amount, by its index among
    /// the transition's arcs of amounts
    /// ([`Amounts::asked`](crate::amount_arcs::Amounts::asked)).
    Amount(usize),
    /// An amount the transition's binding function gave, by its index among those
    /// its arcs name: handed as the number.
    Given(usize),
    /// A parameter of the net, by its name.
    Param(String),
}

/// What a transition's guard is, checked against its arcs and the net's
/// parameters: the `same_key`s the search pairs by and the designer's
/// guards it asks, each in the order written. Empty for a transition with
/// no guard.
#[derive(Debug, Default)]
pub(crate) struct Checked {
    pub(crate) pins: Vec<Pin>,
    pub(crate) asked: Vec<Asked>,
}

/// The guard of a transition checked against its arcs and the net's
/// parameters.
///
/// # Errors
///
/// Every [`GuardRefusal`], each with the input arcs it is of: an `all_of` with
/// no guards; then each part of the guard in the order written: of a designer's
/// guard, one that asks for nothing, and each name asked for twice or that it
/// cannot be handed ([`find_asked`]); of a `same_key`, for each side an arc that
/// is no input arc, an inhibitor arc, an arc that hands a list, a key not
/// declared or one with a fraction, and for the two one arc on both sides and
/// keys of two kinds; and last each arc paired on and paired from, and each
/// paired on by two arcs, of the pairs that are sound alone.
pub(crate) fn check(
    transition: &TransitionSlot,
    places: &[PlaceSlot],
    params: &[ParamSlot],
) -> Result<Checked, OfArcs<GuardRefusal>> {
    let Some(guard) = &transition.guard else {
        return Ok(Checked::default());
    };
    let mut refused: OfArcs<GuardRefusal> = Vec::new();
    let mut checked = Checked::default();
    let mut parts = Vec::new();
    guard.visit(&mut |guard| parts.push(guard));
    for part in parts {
        match part {
            GuardInfo::Function(function) => match asked(function, transition, places, params) {
                Ok(asked) => checked.asked.push(asked),
                Err(refusals) => refused.extend(refusals),
            },
            GuardInfo::SameKey { arcs } => match pin(arcs, transition, places) {
                Ok(pin) => checked.pins.push(pin),
                Err(refusals) => refused.extend(refusals),
            },
            GuardInfo::AllOf { guards } if guards.is_empty() => {
                refused.push((Vec::new(), GuardRefusal::EmptyAllOf));
            }
            GuardInfo::AllOf { .. } => {}
        }
    }
    let pins = &checked.pins;
    // Each arc looked up by another, once.
    let first_of = |at: usize| pins[..at].iter().all(|pin| pin.arc != pins[at].arc);
    let once = || {
        (0..pins.len())
            .filter(|&at| first_of(at))
            .map(|at| &pins[at])
    };
    let arc_name = |pin: &Pin| transition.input_names[pin.arc].clone();
    for pin in once() {
        if pins.iter().any(|other| other.from == pin.arc) {
            let arc = arc_name(pin);
            refused.push((vec![arc.clone()], GuardRefusal::Chain { arc }));
        }
    }
    for pin in once() {
        let twice = |other: &Pin| other.arc == pin.arc && other.from != pin.from;
        if pins.iter().any(twice) {
            let arc = arc_name(pin);
            refused.push((vec![arc.clone()], GuardRefusal::PairedOnTwice { arc }));
        }
    }
    if refused.is_empty() {
        Ok(checked)
    } else {
        Err(refused)
    }
}

/// A designer's guard with each name it asks for found, and checked
/// against what that input hands a guard.
fn asked(
    function: &GuardFunction,
    transition: &TransitionSlot,
    places: &[PlaceSlot],
    params: &[ParamSlot],
) -> Result<Asked, OfArcs<GuardRefusal>> {
    if function.asks.is_empty() {
        let name = function.name.clone();
        return Err(vec![(Vec::new(), GuardRefusal::HandedNothing { name })]);
    }
    let inputs = find_asked(
        &function.name,
        &function.asks,
        &function.handed,
        Some(transition),
        places,
        params,
    )
    .map_err(|refused| {
        let of_a_guard = |(arcs, refusal)| (arcs, GuardRefusal::from(refusal));
        refused.into_iter().map(of_a_guard).collect::<Vec<_>>()
    })?;
    Ok(Asked {
        function: function.clone(),
        inputs,
    })
}

/// What a designer's function that asks for its inputs by name names, each
/// found and checked against what it hands a function: an input arc of
/// `transition`, where the function belongs to one, or a parameter of the
/// net. A guard's, a priority's and a selector's, which has no transition.
///
/// # Errors
///
/// Each [`FunctionRefusal`], with the arc it is of: a name asked for twice,
/// once for each such name; then for each name, one that is no input arc and no
/// parameter, an inhibitor arc, or a type that is not what the input hands.
pub(crate) fn find_asked(
    function: &str,
    asks: &[String],
    handed: &[Handed],
    transition: Option<&TransitionSlot>,
    places: &[PlaceSlot],
    params: &[ParamSlot],
) -> Result<Vec<AskedInput>, OfArcs<FunctionRefusal>> {
    let named = || function.to_owned();
    let mut refused: OfArcs<FunctionRefusal> = Vec::new();
    let before = |at: usize| asks[..at].iter().filter(|name| **name == asks[at]).count();
    for at in (0..asks.len()).filter(|&at| before(at) == 1) {
        let (function, name) = (named(), asks[at].clone());
        refused.push((Vec::new(), FunctionRefusal::AskedTwice { function, name }));
    }
    let amounts = transition.and_then(|transition| transition.amounts.as_deref());
    let mut inputs = Vec::with_capacity(asks.len());
    let one = |name: &String, wants: &Handed| {
        let arc = transition.and_then(|transition| {
            let at = transition.input_names.iter().position(|arc| arc == name)?;
            Some((at, transition.inputs[at]))
        });
        let (input, hands) = if let Some((arc, (place, kind))) = arc {
            if kind.inhibits() {
                return Err(FunctionRefusal::AsksForInhibitor {
                    function: named(),
                    arc: name.clone(),
                });
            }
            let meta = arc_meta(places, place);
            let hands = Handed {
                list: !kind.gives_one(),
                type_id: meta.type_id,
                type_name: meta.type_name,
            };
            (AskedInput::Arc(arc), hands)
        } else if amounts.is_some_and(|amounts| amounts.inhibits(name)) {
            return Err(FunctionRefusal::AsksForInhibitor {
                function: named(),
                arc: name.clone(),
            });
        } else if let Some((index, hands)) = amounts.and_then(|amounts| amounts.asked(name)) {
            (AskedInput::Amount(index), hands)
        } else if let Some((named, hands)) = amounts.and_then(|all| all.asked_as_given(name)) {
            (AskedInput::Given(named), hands)
        } else if let Some(param) = param_slot(params, name) {
            let hands = Handed {
                list: false,
                type_id: param.type_id,
                type_name: param.type_name,
            };
            (AskedInput::Param(name.clone()), hands)
        } else if transition.is_some() {
            return Err(FunctionRefusal::NoSuchInput {
                function: named(),
                name: name.clone(),
            });
        } else {
            return Err(FunctionRefusal::NoSuchParameter {
                function: named(),
                name: name.clone(),
            });
        };
        if hands.list != wants.list || hands.type_id != wants.type_id {
            return Err(FunctionRefusal::TypeMismatch {
                function: named(),
                input: name.clone(),
                hands: hands.written(),
                asked: wants.written(),
            });
        }
        Ok(input)
    };
    for (at, (name, wants)) in asks.iter().zip(handed).enumerate() {
        match one(name, wants) {
            Ok(input) => inputs.push(input),
            Err(refusal) if before(at) == 0 => refused.push((vec![name.clone()], refusal)),
            Err(_) => {}
        }
    }
    if refused.is_empty() {
        Ok(inputs)
    } else {
        Err(refused)
    }
}

/// One `same_key`, its arcs found by name and checked: its later arc
/// looked up by its earlier arc's value; or each reason they cannot be paired
/// ([`check`]).
fn pin(
    [first, second]: &[ArcKey; 2],
    transition: &TransitionSlot,
    places: &[PlaceSlot],
) -> Result<Pin, OfArcs<GuardRefusal>> {
    let found = [first, second].map(|side| {
        let mut names = transition.input_names.iter();
        names.position(|name| *name == side.arc)
    });
    let missing: OfArcs<GuardRefusal> = [first, second]
        .into_iter()
        .zip(found)
        .filter(|(_, found)| found.is_none())
        .map(|(side, _)| {
            let arc = side.arc.clone();
            (Vec::new(), GuardRefusal::NoSuchArc { arc })
        })
        .collect();
    if found[0].is_some() && found[0] == found[1] {
        let arc = first.arc.clone();
        return Err(vec![(
            vec![arc.clone()],
            GuardRefusal::SameArcTwice { arc },
        )]);
    }
    let kind_of = |side: &ArcKey, arc: usize| {
        let (place, kind) = transition.inputs[arc];
        let arc_name = || side.arc.clone();
        let meta = arc_meta(places, place);
        if kind.inhibits() {
            return Err(GuardRefusal::Inhibitor { arc: arc_name() });
        }
        // A batch transition pairs one token a time: an arc that takes a
        // list of 1, or a read arc of one token, which reads once and
        // declares no list.
        if transition.batch.is_some() {
            if !kind.gives_one() && kind.count != crate::arc::Count::Number(1) {
                return Err(GuardRefusal::NotOneTokenATime { arc: arc_name() });
            }
            if !kind.consumes() && !kind.gives_one() {
                return Err(GuardRefusal::ReadArcOfAList { arc: arc_name() });
            }
        } else if !kind.gives_one() {
            return Err(GuardRefusal::NotOneToken { arc: arc_name() });
        }
        if meta.net_key(&side.key).is_some() {
            return Err(GuardRefusal::KeyOfFiltersAlone {
                place: meta.name.clone(),
                key: side.key.clone(),
            });
        }
        let Some(info) = meta.keys.as_ref().and_then(|keys| keys.info(&side.key)) else {
            return Err(GuardRefusal::KeyNotDeclared {
                arc: arc_name(),
                place: meta.name.clone(),
                key: side.key.clone(),
            });
        };
        if info.kind == KeyKind::Float {
            return Err(GuardRefusal::EqualityOnFraction {
                place: meta.name.clone(),
                key: side.key.clone(),
            });
        }
        Ok(info.kind)
    };
    let mut refused = missing;
    let mut kinds = Vec::with_capacity(2);
    for (side, arc) in [first, second].into_iter().zip(found) {
        let Some(arc) = arc else {
            continue;
        };
        match kind_of(side, arc) {
            Ok(kind) => kinds.push(kind),
            Err(refusal) => refused.push((vec![side.arc.clone()], refusal)),
        }
    }
    let ([Some(one), Some(other)], [one_kind, other_kind]) = (found, &kinds[..]) else {
        return Err(refused);
    };
    let both = || vec![first.arc.clone(), second.arc.clone()];
    // Of a batch transition, one of the two takes a list of 1.
    if transition.batch.is_some()
        && [one, other]
            .iter()
            .all(|&arc| transition.inputs[arc].1.gives_one())
    {
        let refusal = GuardRefusal::NoListOfOne {
            first: first.arc.clone(),
            second: second.arc.clone(),
        };
        refused.push((both(), refusal));
    }
    if one_kind != other_kind {
        let refusal = GuardRefusal::KindsDiffer {
            first: first.key.clone(),
            first_kind: *one_kind,
            second: second.key.clone(),
            second_kind: *other_kind,
        };
        refused.push((both(), refusal));
    }
    if !refused.is_empty() {
        return Err(refused);
    }
    // The arc declared later is looked up by the earlier one's value.
    let (earlier, later) = if one < other {
        (first, second)
    } else {
        (second, first)
    };
    Ok(Pin {
        arc: one.max(other),
        key: later.key.clone(),
        from: one.min(other),
        from_key: earlier.key.clone(),
    })
}

impl Handed {
    /// As a guard's argument is written: `&T` or `&[&T]`.
    fn written(&self) -> String {
        if self.list {
            format!("&[&{}]", self.type_name)
        } else {
            format!("&{}", self.type_name)
        }
    }
}

// ----- the function's type ----------------------------------------------------

/// A function that can be a designer's guard asking for the names `Names`:
/// `Fn` of one argument per name, each `&T` or `&[&T]` (see the
/// [module](crate::guard)), returning `bool`. `Args` is the tuple of its
/// argument types, inferred and never written.
///
/// Implemented for every such `Fn` of arity 0 to 16 that is `Send + Sync +
/// 'static`, with a tuple of as many names, each `Into<String>`; sealed.
#[diagnostic::on_unimplemented(
    message = "this guard does not take one argument for each name it asks for",
    label = "a guard of the names `{Names}`",
    note = "a guard names what it asks for and takes one argument per name, in the same order: \
            `Guard::function(\"fits\", (\"parcel\", \"van\"), |parcel: &Parcel, van: &Van| ..)`, \
            and `(\"season\",)` for one name",
    note = "a guard must be `Fn` and `Send + Sync + 'static`, its arguments annotated, and \
            return `bool`"
)]
pub trait GuardFn<Names, Args>: GuardFnSealed<Names, Args> {}

impl<T: 'static> GuardArg for &T {
    type Of<'v> = &'v T;
    type Gathered<'a> = &'a T;

    fn handed() -> Handed {
        Handed {
            list: false,
            type_id: TypeId::of::<T>(),
            type_name: std::any::type_name::<T>(),
        }
    }

    fn gather<'a>(input: &GuardInput<'a>) -> &'a T {
        match input {
            GuardInput::One(value) => value
                .downcast_ref::<T>()
                .expect("the build checked the input's type"),
            GuardInput::Many(_) => unreachable!("the build checked the input hands one value"),
        }
    }

    fn view<'v>(gathered: &'v &T) -> &'v T {
        gathered
    }
}

impl<T: 'static> GuardArg for &[&T] {
    type Of<'v> = &'v [&'v T];
    type Gathered<'a> = Vec<&'a T>;

    fn handed() -> Handed {
        Handed {
            list: true,
            type_id: TypeId::of::<T>(),
            type_name: std::any::type_name::<T>(),
        }
    }

    fn gather<'a>(input: &GuardInput<'a>) -> Vec<&'a T> {
        match input {
            GuardInput::Many(values) => values
                .iter()
                .map(|value| {
                    value
                        .downcast_ref::<T>()
                        .expect("the build checked the input's type")
                })
                .collect(),
            GuardInput::One(_) => unreachable!("the build checked the input hands a list"),
        }
    }

    fn view<'v>(gathered: &'v Vec<&T>) -> &'v [&'v T] {
        gathered
    }
}

// Each argument's type is read off the function twice: as written, `Fn(A0,
// ..)`, which is how it is inferred from an annotated closure, and for every
// lifetime of what it is handed, `for<'v> Fn(A0::Of<'v>, ..)`, which is how
// it is called.
macro_rules! impl_guard {
    ($(($t:ident, $r:ident, $i:tt)),*) => {
        impl<F, $($t, $r,)*> GuardFnSealed<($($r,)*), ($($t,)*)> for F
        where
            $($t: GuardArg, $r: Into<String>,)*
            F: Fn($($t),*) -> bool
                + for<'v> Fn($(<$t as GuardArg>::Of<'v>),*) -> bool
                + Send
                + Sync
                + 'static,
        {
            #[allow(
                non_snake_case,
                unused_variables,
                clippy::unused_unit,
                clippy::too_many_arguments
            )]
            fn erase(self, names: ($($r,)*)) -> ErasedGuard {
                // The one call of the function, through its second form.
                fn call<$($t,)*>(f: &impl Fn($($t),*) -> bool, $($t: $t),*) -> bool {
                    f($($t),*)
                }
                ErasedGuard {
                    asks: vec![$(names.$i.into()),*],
                    handed: vec![$(<$t as GuardArg>::handed()),*],
                    call: Arc::new(move |inputs: &[GuardInput<'_>]| {
                        let gathered = ($(<$t as GuardArg>::gather(&inputs[$i]),)*);
                        call(&self, $(<$t as GuardArg>::view(&gathered.$i)),*)
                    }),
                }
            }
        }

        impl<F, $($t, $r,)*> GuardFn<($($r,)*), ($($t,)*)> for F
        where
            $($t: GuardArg, $r: Into<String>,)*
            F: Fn($($t),*) -> bool
                + for<'v> Fn($(<$t as GuardArg>::Of<'v>),*) -> bool
                + Send
                + Sync
                + 'static,
        {
        }
    };
}

for_each_arity!(impl_guard);
