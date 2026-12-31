//! Arcs: what each input arc declares, what it hands the transition
//! function, and the output arc, a place with its name and what it carries.
//!
//! An input arc declares three things: what it does with tokens (take them,
//! read them, or count them to hold its transition back), how many (a
//! number, the literature's arc weight, or all of them, with how many must
//! be present), and which (any token, or those a [`Filter`] accepts). Five
//! names cover it, each made from its place with `new`, given the rest by
//! chainable methods, and named last with `named`:
//!
//! | arc | does | how many | transition function parameter | needs tokens present |
//! |---|---|---|---|---|
//! | [`TakeArc<T>`] | takes, lent | 1 | [`Lent<T>`](Lent) | one its filter accepts |
//! | [`TakeArc::list_of`] | takes, lent | `n`, 1 or more | `Vec<Lent<T>>`, oldest first | `n` its filter accepts |
//! | [`ResetArc<T>`] | takes, lent | all its filter accepts, or up to its [most](ResetArc::at_most) | `Vec<Lent<T>>`, oldest first | its [least](ResetArc::at_least), 0 unless declared |
//! | [`ReadArc<T>`] | reads, lent where it lies | 1 | `&T` | one its filter accepts |
//! | [`ReadArc::list_of`] | reads, lent where they lie | `n`, 1 or more | `Vec<&T>`, oldest first | `n` its filter accepts |
//! | [`SurveyArc<T>`] | reads, lent where they lie | all its filter accepts | `Vec<&T>`, oldest first | its [least](SurveyArc::at_least), 0 unless declared |
//! | [`InhibitorArc<T>`] | counts | fewer than `n`, 1 unless declared | none | fewer than `n` its filter accepts |
//!
//! ```
//! # use petritype::{Filter, InhibitorArc, Lent, NetBuilder, ReadArc, ResetArc, TakeArc};
//! let mut b = NetBuilder::new();
//! let orders = b.place::<u32>("Orders");
//! let limit = b.place::<u32>("Limit");
//! let notes = b.place::<String>("Notes");
//! let alarms = b.place::<String>("Alarms");
//! let invoices = b.place::<u32>("Invoices");
//! b.transition(
//!     "Invoice",
//!     (
//!         TakeArc::new(orders).list_of(2).named("orders"),
//!         ReadArc::new(limit).named("limit"),
//!         ResetArc::new(notes).at_least(1).named("notes"),
//!     ),
//!     (invoices.named("invoice"),),
//!     |orders: Vec<Lent<u32>>, limit: &u32, notes: Vec<Lent<String>>| {
//!         (orders.iter().map(|n| **n).sum::<u32>().min(*limit) + notes.len() as u32,)
//!     },
//! )
//! .inhibitor(InhibitorArc::new(alarms).named("no_alarm"));
//! ```
//!
//! The name is the arc's own: unique among its transition's inputs, and
//! another output arc may share it. `named` comes last and makes a
//! [`NamedArc`], which is what a tuple of inputs takes; in a struct of
//! inputs that `#[derive(Inputs)]` generated, the field names its arc, and
//! no name is written. Each mistake, an arc without a name in a tuple or a
//! named arc in a struct of inputs, is a compile error. An inhibitor arc
//! hands the transition function nothing, so it is in neither: it is added
//! on the transition with
//! [`TransitionBuilder::inhibitor`](crate::TransitionBuilder::inhibitor),
//! and comes after the function's inputs among the transition's
//! input arcs. An **output arc** is a place with its name,
//! [`PlaceRef::named`], an [`OutputArc`], which carries one new token each
//! firing unless it declares how many and whose; in a struct of outputs its
//! field names it, and a bare place there is an arc that declares nothing.
//! A [`Placement`](crate::Placement) names an output arc by its handle, an
//! [`OutputArcRef`].
//!
//! A reset or a survey arc with a [least](ResetArc::at_least) holds its
//! transition back until its place has that many tokens its filter
//! accepts; with none it takes or reads whatever there is, nothing
//! included, so that a place a transition only needs to empty, or to look
//! at, when something is there costs no second transition guarded on the
//! place being empty ([`ArcKind::requires_presence`]).
//!
//! Input arcs of one transition may share a place, each with tokens of its
//! own: it is enabled only while the place holds enough for every arc. The
//! arcs of a number choose in declaration order, each the oldest tokens no
//! arc before it chose; then a reset arc takes what they leave, and a
//! survey arc reads what is left. An inhibitor arc counts what is there
//! before the firing. Two reset arcs, or two survey arcs, on one place are
//! a [`BuildError::ArcCannotSharePlace`](crate::BuildError::ArcCannotSharePlace).
//!
//! A read arc lends the transition function tokens that stay in their
//! place, from a share its firing holds until it lands: any number of
//! firings may read one token at once, and an arc that takes passes over it
//! meanwhile for the oldest free token. A token is changed by taking it and
//! putting a new one back, or worked on where it stands by passing it on to
//! its own place, where it keeps its id and its position
//! ([`Lent::pass_on`]).
//!
//! One more kind of input is not an arc at all: [`Param<T>`](crate::Param)
//! reads a value off the net rather than out of a place (DESIGN §10). It
//! implements the same [`InputArc`] trait, because that trait is really "one
//! input position of a transition", and it is the only implementor that names
//! no place.

use std::any::TypeId;
use std::fmt;
use std::marker::PhantomData;

use crate::arity::for_each_arity;
use crate::binding_function::BindingBound;
use crate::erased::{ArcAddress, TakenToken};
use crate::erased::{ErasedCursor, ErasedInput, OwnedCursor, OwnedInput};
use crate::filter::{Filter, FilterOverAll};
use crate::ids::{Family, NetId, PlaceId, PlaceRef, Readable, SubnetRef, TransitionId};
use crate::lent::Lent;
use crate::loan::{Loan, ReadLoan};
use crate::place::into_value;
use crate::reach::Reach;
use crate::sealed::{
    ArcSealed, ArcTupleSealed, AsyncArcSealed, AtMostOnAll, CancelsOnTake,
    CountOnInhibitorOrOutput, FilterAllOnAll, ListOfOnTakeOrRead, NameWrittenLast,
    PlaceHandleSealed, ReachOnTake,
};
use crate::wiring::Extract;

/// What an input arc does with the tokens it is given: the `does` of
/// [`ArcKind`].
///
/// With the `serde` feature it is `Serialize` as a snake_case string,
/// `"take"`, `"read"` or `"inhibit"`, the protocol's words for them.
///
/// `#[non_exhaustive]`: an arc may come to do more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum Does {
    /// Takes its tokens out of the place: [`TakeArc`] and [`ResetArc`].
    Take,
    /// Lends its tokens to the transition function where they lie, to look
    /// at: [`ReadArc`] and [`SurveyArc`].
    Read,
    /// Hands the transition function nothing, and enables its transition
    /// only while its place holds fewer than its count of tokens its filter
    /// accepts: [`InhibitorArc`].
    Inhibit,
}

/// How many tokens an input arc takes or reads, and whether it hands them
/// over as a list: the `count` of [`ArcKind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Count {
    /// One token, handed to the transition function as it is: a [`TakeArc`]
    /// or a [`ReadArc`] that declares no [`list_of`](TakeArc::list_of).
    One,
    /// A number of tokens, the literature's arc weight. For a [`TakeArc`]
    /// or a [`ReadArc`], declared with [`TakeArc::list_of`] or
    /// [`ReadArc::list_of`], a 1 included: the transition function is
    /// handed a list. For an [`InhibitorArc`], the number of tokens that
    /// holds its transition back, 1 unless declared with
    /// [`InhibitorArc::count`].
    Number(u32),
    /// Every token the place holds that the arc's filter accepts, of which
    /// at least `at_least` must be there: [`ResetArc`] and [`SurveyArc`].
    All {
        /// How many such tokens must be present: 0 unless declared with
        /// [`ResetArc::at_least`] or [`SurveyArc::at_least`]. A net
        /// parameter's value as it stands, where the arc's least is one
        /// ([`TransitionInfo::at_least`](crate::TransitionInfo::at_least)).
        at_least: u32,
        /// The most of them one firing moves, the rest staying in the place:
        /// `None` unless declared with [`ResetArc::at_most`], and never on a
        /// [`SurveyArc`]. A net parameter's value as it stands, as the
        /// least's.
        at_most: Option<u32>,
    },
}

impl Count {
    /// The arc weight, for what only counts tokens: 1 for
    /// [`One`](Count::One), the number for [`Number`](Count::Number), and
    /// `None` for [`All`](Count::All), which has no fixed number.
    ///
    /// ```
    /// use petritype::Count;
    /// assert_eq!(Count::One.weight(), Some(1));
    /// assert_eq!(Count::Number(1).weight(), Some(1));
    /// assert_eq!(Count::All { at_least: 2, at_most: None }.weight(), None);
    /// ```
    pub fn weight(self) -> Option<u32> {
        match self {
            Count::One => Some(1),
            Count::Number(n) => Some(n),
            Count::All { .. } => None,
        }
    }
}

/// What an input arc declares, with its type, its name, its filter and its
/// reach left out: what it does with tokens, and how many.
///
/// This is the form the net stores and the read API reports
/// ([`TransitionInfo::inputs`](crate::TransitionInfo::inputs)); the typed
/// form is [`TakeArc`] and the other arcs. The filter is beside it, not in
/// it, so that the kind stays `Copy`:
/// [`TransitionInfo::filters`](crate::TransitionInfo::filters) and
/// [`ArcInfo::Input`]'s `filter`.
///
/// | arc | `does` | `count` |
/// |---|---|---|
/// | [`TakeArc`] | [`Take`](Does::Take) | [`One`](Count::One) |
/// | [`TakeArc`] with [`list_of`](TakeArc::list_of) | [`Take`](Does::Take) | [`Number`](Count::Number) |
/// | [`ResetArc`] | [`Take`](Does::Take) | [`All`](Count::All) |
/// | [`ReadArc`] | [`Read`](Does::Read) | [`One`](Count::One) |
/// | [`ReadArc`] with [`list_of`](ReadArc::list_of) | [`Read`](Does::Read) | [`Number`](Count::Number) |
/// | [`SurveyArc`] | [`Read`](Does::Read) | [`All`](Count::All) |
/// | [`InhibitorArc`] | [`Inhibit`](Does::Inhibit) | [`Number`](Count::Number) |
///
/// With the `serde` feature it is `Serialize` (never `Deserialize`) as the
/// fields of a definition's arc, in the protocol's words, for logs and
/// tests: `{"does": "take"}` for an arc of one token, `{"does": "take",
/// "list_of": 2}` for a list of a number, `{"does": "take", "list_of":
/// "all", "at_least": 1}` for every token, with its `"at_most"` where it has
/// one, and `{"does": "inhibit",
/// "count": 1}` for an inhibitor arc.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ArcKind {
    /// What the arc does with its tokens.
    pub does: Does,
    /// How many tokens it takes or reads.
    pub count: Count,
}

#[cfg(feature = "serde")]
impl serde::Serialize for ArcKind {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let number = if self.inhibits() { "count" } else { "list_of" };
        match self.count {
            Count::One => {
                let mut kind = serializer.serialize_struct("ArcKind", 1)?;
                kind.serialize_field("does", &self.does)?;
                kind.end()
            }
            Count::Number(count) => {
                let mut kind = serializer.serialize_struct("ArcKind", 2)?;
                kind.serialize_field("does", &self.does)?;
                kind.serialize_field(number, &count)?;
                kind.end()
            }
            Count::All { at_least, at_most } => {
                let fields = 3 + usize::from(at_most.is_some());
                let mut kind = serializer.serialize_struct("ArcKind", fields)?;
                kind.serialize_field("does", &self.does)?;
                kind.serialize_field(number, "all")?;
                kind.serialize_field("at_least", &at_least)?;
                match at_most {
                    Some(at_most) => kind.serialize_field("at_most", &at_most)?,
                    None => kind.skip_field("at_most")?,
                }
                kind.end()
            }
        }
    }
}

impl ArcKind {
    /// Whether firing through this arc removes tokens from its place: the
    /// take and reset arcs.
    ///
    /// The other arcs leave the marking alone, which is what makes them safe
    /// to point at a configuration place that every transition reads. A
    /// reset arc with no least removes every token there is, which may be
    /// none: it consumes, but a firing is not guaranteed to take anything
    /// through it, which is why the termination checks do not count it
    /// ([`NetBuilder::assert_no_source_transitions`](crate::NetBuilder::assert_no_source_transitions)).
    pub fn consumes(self) -> bool {
        self.does == Does::Take
    }

    /// Whether this arc holds its transition back until its place has
    /// something for it: true for an arc that takes or reads a number of
    /// tokens (tokens its filter accepts, for one with a filter) and for an
    /// arc of every token with a least; false for a reset or a survey arc
    /// with none, which is satisfied by an empty place, and for an
    /// [`InhibitorArc`], which holds its transition back while its place
    /// has too much, never too little.
    ///
    /// [`Net::enabled`](crate::Net::enabled) skips the presence check for
    /// an arc that does not require it; the transition's other arcs and its
    /// guard still apply. A viewer can mark such an arc so that a reader
    /// tells it from one that waits.
    pub fn requires_presence(self) -> bool {
        match (self.does, self.count) {
            (Does::Inhibit, _) => false,
            (_, Count::One | Count::Number(_)) => true,
            (_, Count::All { at_least, .. }) => at_least > 0,
        }
    }

    /// The most tokens one firing moves through an arc of every token that
    /// declares one; `None` for every other arc.
    pub(crate) fn at_most(self) -> Option<u32> {
        self.limits().1
    }

    /// The least and the most of an arc of every token, as they stand; 0 and
    /// none for an arc of a number, which declares no limits.
    pub(crate) fn limits(self) -> (u32, Option<u32>) {
        match self.count {
            Count::All { at_least, at_most } => (at_least, at_most),
            Count::One | Count::Number(_) => (0, None),
        }
    }

    /// Whether this is an [`InhibitorArc`], which hands the transition
    /// function nothing and takes no part in choosing tokens.
    pub(crate) fn inhibits(self) -> bool {
        self.does == Does::Inhibit
    }

    /// Whether every firing through this arc takes at least one token out
    /// of its place: the [consuming](ArcKind::consumes) arcs that
    /// [require presence](ArcKind::requires_presence), a take arc, or a
    /// reset arc with a least.
    ///
    /// What the termination proof counts: the source rule asks every
    /// transition for one such arc, and the acyclicity walk follows only
    /// these into a transition (DESIGN §12).
    pub(crate) fn always_consumes(self) -> bool {
        self.consumes() && self.requires_presence()
    }

    /// Whether this arc gives its transition function one token rather than
    /// a list or nothing, which is what a key can be read from: an arc that
    /// declares no list, whatever it does with its token.
    pub(crate) fn gives_one(self) -> bool {
        self.does != Does::Inhibit && self.count == Count::One
    }

    /// Whether this arc takes every token of its place that its filter
    /// accepts: a [`ResetArc`]. Its transition cannot launch while any
    /// token it would take is being read or has a firing in flight inside
    /// it, unless the arc only passes its tokens on, or, unless every token it takes is passed on or it cancels what
    /// is reserved, a firing reserved inside it; while it waits for such a token's nets in flight, a step,
    /// an unnamed fire or a run holds them still: they launch nothing new
    /// until it has had its turn.
    pub(crate) fn takes_every(self) -> bool {
        self.does == Does::Take && matches!(self.count, Count::All { .. })
    }

    /// The arc as an author writes it, for a message: `ResetArc` for a
    /// reset arc.
    pub(crate) fn written(self) -> &'static str {
        match (self.does, self.count) {
            (Does::Take, Count::One | Count::Number(_)) => "TakeArc",
            (Does::Take, Count::All { .. }) => "ResetArc",
            (Does::Read, Count::One | Count::Number(_)) => "ReadArc",
            (Does::Read, Count::All { .. }) => "SurveyArc",
            (Does::Inhibit, _) => "InhibitorArc",
        }
    }
}

/// What one input position of a transition is, as the tuple of inputs
/// describes itself to the builder.
///
/// Two variants because a transition's inputs are two different things:
/// arcs, which read places and are what a diagram draws, and
/// [parameters](crate::Param), which read a value off the net and are not
/// nodes at all. The builder splits them (the arcs become
/// [`TransitionInfo::inputs`](crate::TransitionInfo::inputs), the parameters
/// [`TransitionInfo::params`](crate::TransitionInfo::params)) and keeps the
/// tuple order beside them so that the transition function's arguments can
/// be rebuilt in it.
///
/// [`ArcKind`] deliberately gains no variant for a parameter: a parameter is
/// not a *kind of arc*, and everything that reads arcs (the enabling check,
/// [`Net::arcs`](crate::Net::arcs), the acyclicity and source checks) must
/// go on seeing places only.
///
/// Nameable only inside the crate: it is the argument of a sealed trait's
/// method, like [`ErasedInput`] and the rest of the erased plumbing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputSpec {
    /// An input arc: its name, which place, how it is read, and the net the
    /// handle carried, which the builder checks before recording anything.
    Arc {
        /// The arc's name, unique among its transition's inputs: given by
        /// [`NamedArc`], or by the field of a struct of inputs that wires
        /// the arc.
        name: String,
        /// The place this arc reads.
        place: PlaceId,
        /// What it does with the place's tokens, and how many.
        kind: ArcKind,
        /// The net the place handle belongs to.
        net: NetId,
        /// The arc's filter, if it has one.
        filter: Option<Filter>,
        /// The places of its tokens' nets the arc says its transition
        /// function changes ([`reaching`](TakeArc::reaching)); empty for an
        /// arc that names none.
        reaches: Vec<Reach>,
        /// Whether it cancels the firings reserved in the nets of the tokens
        /// it takes ([`cancels_reserved`](TakeArc::cancels_reserved)).
        cancels_reserved: bool,
        /// For an arc of every token, its least; `None` for every other.
        at_least: Option<BindingBound>,
        /// For an arc of every token that takes, its most, where it declares
        /// one.
        at_most: Option<BindingBound>,
    },
    /// A [`Param<T>`](crate::Param): no place, no net, just the name and
    /// the type of the parameter whose value the transition function is
    /// handed a clone of.
    Param {
        /// The parameter's name.
        name: String,
        /// `TypeId::of::<T>()`, the key the value is stored under.
        type_id: TypeId,
        /// `std::any::type_name::<T>()`, for
        /// [`TransitionInfo::params`](crate::TransitionInfo::params) and for
        /// [`BuildError::MissingParam`](crate::BuildError::MissingParam).
        type_name: &'static str,
    },
    /// An [`Amount<Q>`](crate::Amount): an arc of the transition that
    /// takes, reads or surveys an amount, declared beside the tuple, by its
    /// name.
    Amount {
        /// The arc's name.
        name: String,
        /// The type of its place's number.
        kind: crate::quantity_place::QuantityKind,
    },
    /// An [`AmountByName<Q>`](crate::AmountByName): an amount that the
    /// binding function of the transition gives, by the amount's name.
    AmountByName {
        /// The amount's name.
        name: String,
        /// The type of its number.
        kind: crate::quantity_place::QuantityKind,
    },
    /// [`AskFiring`](crate::AskFiring): the transition function's own
    /// firing, no place and no parameter.
    Firing,
}

/// What one output arc is, as the outputs describe themselves to the
/// builder: the place, the net its handle carried, the arc's name, and what
/// it declares.
///
/// Nameable only inside the crate, as [`InputSpec`] is.
#[derive(Debug, Clone, PartialEq)]
pub struct OutputSpec {
    /// The place written to.
    pub(crate) place: PlaceId,
    /// The net the place handle belongs to.
    pub(crate) net: NetId,
    /// The arc's name, unique among its transition's outputs.
    pub(crate) name: String,
    /// How many tokens it carries and whose, as written: checked and made
    /// an [`OutputCount`] when the net is built.
    pub(crate) declared: Declared,
    /// The limits of an arc into a quantitative place that leaves its amount to
    /// the transition function; `None` for an arc of tokens.
    pub(crate) left: Option<crate::amount_given::LeftToFunction>,
}

/// What an output arc declares, as written, before the net is built
/// checks it against its transition's input arcs. Each method of
/// [`OutputArc`] sets one field, a later call replacing an earlier one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub(crate) struct Declared {
    /// An exact count: [`OutputArc::count`] or [`OutputArc::as_many_as`].
    pub(crate) count: Option<Exact>,
    /// [`OutputArc::at_least`].
    pub(crate) at_least: Option<u32>,
    /// [`OutputArc::at_most`] and its kin.
    pub(crate) at_most: Option<AtMost>,
    /// [`OutputArc::passing_on`].
    pub(crate) passes_on: Option<String>,
}

/// An exact count as written: a number, or as many as an input arc took.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Exact {
    Number(u32),
    AsManyAs(String),
}

/// How many tokens one firing produces along an output arc: what the arc
/// declares, the literature's weight where it is a number, and 1 where it
/// declares nothing.
///
/// [`Display`](fmt::Display) writes it in a drawing's words: `3`,
/// `as many as parcels`, `0..1`, `2..12`, `1..any`,
/// `0..as many as parcels`.
///
/// With the `serde` feature it is `Serialize` (never `Deserialize`) in the
/// words an output arc is declared in: `3`, `{"as_many_as": "parcels"}`,
/// or a range, `{"at_least": 0, "at_most": 12}`, with the most `"any"` or
/// `{"as_many_as": "parcels"}`.
///
/// `#[non_exhaustive]`: an arc may come to declare more.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum OutputCount {
    /// Exactly this many, 1 or more: [`OutputArc::count`], and 1 for an
    /// arc that declares nothing.
    Exactly(u32),
    /// Exactly as many as the input arc of this name took in the same
    /// firing: [`OutputArc::as_many_as`], and an arc that
    /// [passes on](OutputArc::passing_on) and declares nothing else.
    AsManyAs(String),
    /// From a least to a most: [`OutputArc::at_least`] (0 unless declared)
    /// with [`OutputArc::at_most`], [`OutputArc::at_most_any`] or
    /// [`OutputArc::at_most_as_many_as`].
    Range {
        /// The fewest tokens a firing may produce along the arc.
        at_least: u32,
        /// The most.
        at_most: AtMost,
    },
}

/// The most of an [`OutputCount::Range`].
///
/// `#[non_exhaustive]`: a most may come to be declared otherwise.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum AtMost {
    /// A number, 1 or more: [`OutputArc::at_most`], and
    /// [`Reach::at_most`](crate::Reach::at_most) on a reach.
    Number(u32),
    /// Any number: [`OutputArc::at_most_any`].
    Any,
    /// As many as the input arc of this name took in the same firing:
    /// [`OutputArc::at_most_as_many_as`].
    AsManyAs(String),
}

impl OutputCount {
    /// What an arc that declares nothing carries: exactly one token.
    pub const ONE: OutputCount = OutputCount::Exactly(1);

    /// The least and the most tokens this allows along its arc in a firing
    /// in which the input arc it names took `took` tokens, the most `None`
    /// for any number. `took` is read only by a count that names an input
    /// arc, [`AsManyAs`](OutputCount::AsManyAs) or a most of
    /// [`AtMost::AsManyAs`].
    ///
    /// ```
    /// use petritype::{AtMost, OutputCount};
    ///
    /// assert_eq!(OutputCount::ONE.allows(0), (1, Some(1)));
    /// assert_eq!(OutputCount::AsManyAs("parcels".into()).allows(3), (3, Some(3)));
    /// let range = OutputCount::Range { at_least: 0, at_most: AtMost::Any };
    /// assert_eq!(range.allows(3), (0, None));
    /// ```
    pub fn allows(&self, took: u32) -> (u32, Option<u32>) {
        match self {
            OutputCount::Exactly(count) => (*count, Some(*count)),
            OutputCount::AsManyAs(_) => (took, Some(took)),
            OutputCount::Range { at_least, at_most } => (
                *at_least,
                match at_most {
                    AtMost::Number(most) => Some(*most),
                    AtMost::Any => None,
                    AtMost::AsManyAs(_) => Some(took),
                },
            ),
        }
    }

    /// What an arc of this count carries, in words for a message:
    /// `exactly 1 token`, `0 to 1 tokens, passing on what parcels took`.
    pub(crate) fn carries(&self, passes_on: Option<&str>) -> String {
        let tokens = |n: u32| if n == 1 { "token" } else { "tokens" };
        let how_many = match self {
            OutputCount::Exactly(count) => format!("exactly {count} {}", tokens(*count)),
            OutputCount::AsManyAs(arc) => format!("as many tokens as {arc} took"),
            OutputCount::Range { at_least, at_most } => match at_most {
                AtMost::Number(most) => format!("{at_least} to {most} {}", tokens(*most)),
                AtMost::Any if *at_least == 0 => String::from("any number of tokens"),
                AtMost::Any => format!("{at_least} or more tokens"),
                AtMost::AsManyAs(arc) => format!("{at_least} to as many tokens as {arc} took"),
            },
        };
        match passes_on {
            Some(arc) => format!("{how_many}, passing on what {arc} took"),
            None => how_many,
        }
    }

    /// The input arc whose take this count reads, if it names one.
    pub(crate) fn names(&self) -> Option<&str> {
        match self {
            OutputCount::AsManyAs(arc)
            | OutputCount::Range {
                at_most: AtMost::AsManyAs(arc),
                ..
            } => Some(arc),
            _ => None,
        }
    }
}

impl fmt::Display for OutputCount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OutputCount::Exactly(count) => write!(f, "{count}"),
            OutputCount::AsManyAs(arc) => write!(f, "as many as {arc}"),
            OutputCount::Range { at_least, at_most } => match at_most {
                AtMost::Number(most) => write!(f, "{at_least}..{most}"),
                AtMost::Any => write!(f, "{at_least}..any"),
                AtMost::AsManyAs(arc) => write!(f, "{at_least}..as many as {arc}"),
            },
        }
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for OutputCount {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match self {
            OutputCount::Exactly(count) => serializer.serialize_u32(*count),
            OutputCount::AsManyAs(arc) => {
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry("as_many_as", arc)?;
                map.end()
            }
            OutputCount::Range { at_least, at_most } => {
                let mut map = serializer.serialize_map(Some(2))?;
                map.serialize_entry("at_least", at_least)?;
                map.serialize_entry("at_most", at_most)?;
                map.end()
            }
        }
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for AtMost {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        match self {
            AtMost::Number(most) => serializer.serialize_u32(*most),
            AtMost::Any => serializer.serialize_str("any"),
            AtMost::AsManyAs(arc) => {
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry("as_many_as", arc)?;
                map.end()
            }
        }
    }
}

/// Whether an output arc's count is the one it has when it declares
/// nothing, which its serialized form leaves out.
#[cfg(feature = "serde")]
fn is_one(count: &OutputCount) -> bool {
    *count == OutputCount::ONE
}

/// One arc of the net, as a diagram draws it.
///
/// This is what [`Net::arcs`](crate::Net::arcs) reports: the same wiring
/// [`Net::transitions`](crate::Net::transitions) carries per transition, but
/// one arc at a time, which is the form a layout, a DOT file or a set of
/// view entities is built from. An arc is known by its transition, its
/// direction and its name.
///
/// The two directions are two variants rather than a `from`/`to` pair
/// because they carry different things: an input arc carries the
/// [kind](ArcKind) saying *how* the transition reads the place, and an
/// output arc how many tokens it carries and whose. A transition function
/// gives its result per output arc, by that name; a tuple's positions and a
/// wiring struct's fields are the arcs in the order they are listed.
///
/// With the `serde` feature it is `Serialize` (never `Deserialize`) in the
/// core's id form, for logs and tests, tagged by direction under `"arc"`,
/// with the kind's fields beside the others:
/// `{"arc":"input","name":"order","place":0,"transition":1,"does":"take"}`
/// for an arc of one token, `..,"does":"take","list_of":2}` for one that
/// declares a list, and `{"arc":"output","name":"invoice","transition":1,"place":2}`;
/// an arc with a filter carries it, `{"arc":"input",..,"filter":
/// {"function":"equal","key":"class","value":"Bird"}}`, and no other arc
/// has the field; an output arc carries its `count` where it is not 1 and
/// `passes_on` where it passes on. Shapes keyed by name, for a wire
/// protocol, live outside this crate.
///
/// Not `Copy`: an arc carries its name, and an input arc may carry a
/// [`Filter`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(tag = "arc", rename_all = "snake_case"))]
#[non_exhaustive]
pub enum ArcInfo {
    /// place → transition, with how the transition reads it.
    Input {
        /// The arc's name, unique among its transition's inputs.
        name: String,
        /// The place read.
        place: PlaceId,
        /// The transition reading it.
        transition: TransitionId,
        /// What the arc does with the place's tokens, and how many; only
        /// the [consuming](ArcKind::consumes) arcs move tokens.
        #[cfg_attr(feature = "serde", serde(flatten))]
        kind: ArcKind,
        /// The arc's filter, as declared (a parameter it names unread);
        /// `None` for an arc without one.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
        filter: Option<Filter>,
        /// The places of its tokens' nets that the arc says its transition
        /// function changes, each with what the function puts there, as
        /// declared with [`reaching`](TakeArc::reaching); empty for an arc
        /// that names none, and with `serde` then not written. A drawing
        /// writes them on the arc, and the function changes a net it is
        /// handed at these places alone.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
        reaches: Vec<Reach>,
        /// Whether, as its firing lands, it cancels every firing reserved in
        /// the nets of the tokens it took, at any depth, as declared with
        /// [`cancels_reserved`](TakeArc::cancels_reserved); with `serde`
        /// written only when true. A drawing writes it on the arc.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "std::ops::Not::not"))]
        cancels_reserved: bool,
    },
    /// transition → place.
    Output {
        /// The arc's name, unique among its transition's outputs: what the
        /// transition function gives its result for.
        name: String,
        /// The transition writing.
        transition: TransitionId,
        /// The place written to.
        place: PlaceId,
        /// How many tokens one firing produces along it:
        /// [`OutputCount::ONE`] for an arc that declares nothing, and with
        /// `serde` then not written.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "is_one"))]
        count: OutputCount,
        /// The input arc whose tokens it passes on, as declared with
        /// [`passing_on`](OutputArc::passing_on): every token along it is
        /// one that arc took, and a token is passed on along no arc that
        /// does not declare it. `None` for an arc of new tokens, and with
        /// `serde` then not written.
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
        passes_on: Option<String>,
    },
}

/// Takes a number of tokens from a place, oldest first; the transition
/// function parameter is `T`. An **arc**, in the literature's word.
///
/// Made from its place with [`new`](TakeArc::new) and named last with
/// [`named`](TakeArc::named); [`filter`](TakeArc::filter) has it
/// take the oldest token a [`Filter`] accepts, wherever it stands, and
/// leave every other token where it is, with its id;
/// [`reaching`](TakeArc::reaching) names the ports of its tokens' nets its
/// transition function writes.
///
/// ```
/// # use petritype::{Lent, NetBuilder, TakeArc};
/// # let mut b = NetBuilder::new();
/// let inbox = b.place::<u32>("Inbox");
/// let out = b.place::<u32>("Out");
/// b.transition("Double", (TakeArc::new(inbox).named("n"),), (out.named("doubled"),), |n: Lent<u32>| (*n * 2,));
/// ```
///
/// Two take arcs on one place take two tokens, the first arc declared the
/// oldest and the second the one after it, and their transition is enabled
/// only while the place holds two. With filters, each takes
/// the first token its filter accepts that no arc declared before it took:
/// a ballroom gives a couple through two of them, and the transition waits
/// while the ballroom holds no lady or no gentleman. The choice is greedy:
/// an arc never gives its token up for a later arc, so a filter that
/// accepts what a later filter needs goes after it. Taking every token at
/// once is what [`ResetArc`] is for.
///
/// ```
/// # use petritype::{Filter, Launch, Lent, NetBuilder, TakeArc};
/// let mut b = NetBuilder::new();
/// let ballroom = b.place::<(String, String)>("Ballroom");
/// let floor = b.place::<((String, String), (String, String))>("Floor");
/// b.key(ballroom, "role", |(_, role): &(String, String)| role.clone());
/// b.seed(ballroom, [("Ada".into(), "lady".into()), ("Cleo".into(), "lady".into())]);
/// b.port(ballroom);
/// let dance = b
///     .transition(
///         "Dance",
///         (
///             TakeArc::new(ballroom).filter(Filter::equal("role", "lady")).named("lady"),
///             TakeArc::new(ballroom).filter(Filter::equal("role", "gentleman")).named("gentleman"),
///         ),
///         (floor.named("couple"),),
///         // A couple is a new token, built from copies of the two dancers.
///         |lady: Lent<(String, String)>, gentleman: Lent<(String, String)>| {
///             (((*lady).clone(), (*gentleman).clone()),)
///         },
///     )
///     .id();
/// let mut net = b.build()?;
///
/// assert!(!net.transition_status(dance).unwrap().enabled, "two ladies, no gentleman");
/// net.put(ballroom, ("Ben".into(), "gentleman".into()));
/// assert_eq!(net.fire_with(None, Launch::WAIT)?.map(|f| f.transition()), Some(dance));
/// assert_eq!(net.count(ballroom.id()), 1, "Cleo waits");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// An arc with a filter is enabled only while the place holds a token the
/// filter accepts; a standard filter names [keys](crate::NetBuilder::key)
/// the place declares, as the build checks
/// ([`BuildError::FilterRefused`](crate::BuildError::FilterRefused)), and
/// reads a net parameter it names each time the enabling check runs. To
/// choose by another input of the same firing, "the unit this order
/// names", the transition's guard pairs the two,
/// [`Guard::same_key`](crate::Guard::same_key).
///
/// The transition function is lent the token ([`Lent`]), which the engine
/// keeps: if the firing fails, the token is back where it was in its place,
/// with its id.
pub struct TakeArc<T> {
    place: PlaceRef<T>,
    filter: Option<Filter>,
    reaches: Vec<Reach>,
    cancels_reserved: bool,
}

/// Takes every token of a place, oldest first, or every token its
/// [`filter`](ResetArc::filter) accepts; the transition function parameter
/// is `Vec<Lent<T>>`. A **reset arc**, in the literature's word.
///
/// With no least it takes whatever the place holds, nothing included, and
/// never holds its transition back ([`ArcKind::requires_presence`] is
/// false): "clear whatever arrived since the last tick". With
/// [`at_least(n)`](ResetArc::at_least) its transition is enabled only while
/// the place holds `n` tokens it would take, so what it takes is "everything
/// that has arrived by now", never fewer than `n`. With a filter it takes the
/// tokens the filter accepts and leaves every other where it is, with its
/// id, and its least counts the tokens it would take.
///
/// With [`at_most(n)`](ResetArc::at_most) it takes no more than `n`, the
/// oldest, and leaves the rest in the place. It is then no reset arc in the
/// literature's sense, which takes everything, and a message calls it an
/// input arc.
///
/// A place's limits bound it: it takes only the tokens that may leave,
/// those above the place's [minimum](crate::NetBuilder::minimum), and no
/// more than an output arc that takes its number from it has room for in a
/// place with a [capacity](crate::NetBuilder::capacity), the oldest first,
/// so that it fills such a place rather than jam. A firing held to fewer
/// than its filter accepts and its most allows says so
/// ([`LeftBehind`](crate::LeftBehind)), and
/// its least counts what it may take. On a place with a minimum it no
/// longer empties its place, as the literature's reset arc does.
///
/// Firing takes the tokens as a take arc does, and lends them to the
/// transition function: the firing's [`Launched`](crate::Event::Launched)
/// names each of them, which may be none from this place, and a firing that
/// fails has them back where they were, with their ids. With no least it
/// does not count as consuming for
/// [`assert_no_source_transitions`](crate::NetBuilder::assert_no_source_transitions)
/// or [`assert_acyclic`](crate::NetBuilder::assert_acyclic): a transition
/// whose only input is such an arc fires for ever on an empty place.
///
/// A traffic light's `Go` takes every car waiting in one firing, and reads
/// the light. Since the reset arc would let it fire on an empty queue,
/// taking nothing, at every green, a least of one asks for someone
/// waiting, and the light's filter for green
/// (`examples/traffic_light/net.rs` says the same with a guard):
///
/// ```
/// # use petritype::{Filter, Launch, Lent, NetBuilder, ReadArc, ResetArc};
/// #[derive(Debug, Clone, Copy, PartialEq)]
/// enum Colour { Red, Green, Amber }
///
/// let mut b = NetBuilder::new();
/// // The light is one place, and its token is the colour.
/// let light = b.place::<Colour>("Light");
/// let waiting = b.place::<String>("Waiting");
/// let passed = b.place::<String>("Passed");
/// b.seed(light, [Colour::Green]);
/// b.port(waiting);
/// let green = Filter::function("green", |colour: &Colour| *colour == Colour::Green);
/// let go = b
///     .transition(
///         "Go",
///         (
///             ResetArc::new(waiting).at_least(1).named("cars"),
///             ReadArc::new(light).filter(green).named("light"),
///         ),
///         (passed.named("passed").passing_on("cars"),),
///         |cars: Vec<Lent<String>>, _green: &Colour| (cars.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
///     )
///     .id();
/// let mut net = b.build()?;
///
/// assert!(net.enabled().is_empty(), "green, but nobody waiting");
///
/// net.extend(waiting, ["Car 1".to_owned(), "Car 2".to_owned()]);
/// assert_eq!(net.fire_with(None, Launch::WAIT)?.map(|f| f.transition()), Some(go));
/// assert_eq!(net.count(waiting.id()), 0, "everyone waiting went, in one firing");
/// assert_eq!(net.count(passed.id()), 2);
/// assert_eq!(net.count(light.id()), 1, "the light read, not taken");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct ResetArc<T> {
    place: PlaceRef<T>,
    filter: Option<Filter>,
    at_least: BindingBound,
    at_most: Option<BindingBound>,
    reaches: Vec<Reach>,
    cancels_reserved: bool,
}

/// Lends the transition function a number of tokens of a place to look at,
/// where they lie; the function's parameter is `&T`. A **read
/// arc**.
///
/// Nothing moves, nothing is copied, and no event is emitted for the token,
/// which keeps its id and its place; the firing's `consumed` does not name
/// it. The transition is [enabled](crate::Net::enabled) only while the
/// place holds a token, one its [`filter`](ReadArc::filter) accepts if it
/// has one. No `Clone` is asked of `T`, so a read arc works on a place
/// declared with [`place_no_clone`](crate::NetBuilder::place_no_clone) and
/// on a place of net-carrying tokens
/// ([`place_nested`](crate::NetBuilder::place_nested)). The firing holds a
/// share of the token until it lands, and the transition function is lent
/// it from there, so the function runs off the net like any
/// other. The token is *being read* meanwhile: it stays in its place, other
/// firings may read it too, and nothing changes it, takes it or runs the
/// nets it carries until every reader has landed. An arc that takes passes
/// over it for the oldest free token, and a transition that fits only
/// tokens being read is enabled and cannot launch until one is free.
///
/// ```
/// # use petritype::{Launch, Lent, NetBuilder, ReadArc, TakeArc};
/// let mut b = NetBuilder::new();
/// let limit = b.place::<u32>("Limit");
/// let inbox = b.place::<u32>("Inbox");
/// let ok = b.place::<u32>("Ok");
/// b.seed(limit, [10]);
/// b.seed(inbox, [3, 30]);
/// b.transition(
///     "Check",
///     (TakeArc::new(inbox).named("n"), ReadArc::new(limit).named("limit")),
///     (ok.named("ok").passing_on("n").at_least(0),),
///     |n: Lent<u32>, limit: &u32| (if *n <= *limit { Some(n.pass_on()) } else { None },),
/// );
/// let mut net = b.build()?;
/// let (front, _) = net.tokens(limit.id()).next().unwrap();
/// net.fire_with(None, Launch::WAIT)?;
/// net.fire_with(None, Launch::WAIT)?;
/// assert_eq!(net.count(ok.id()), 1, "3, not 30");
/// assert_eq!(net.tokens(limit.id()).next().unwrap().0, front, "the limit stays, same id");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// A [`Guard::same_key`](crate::Guard::same_key) may pair it with another
/// input of the same firing, on either side.
///
/// # A whole subnet
///
/// Made from a subnet place's handle ([`SubnetRef`](crate::SubnetRef)), it reads the
/// subnet itself, as one at a place of nets reads a token that is a net: the function's
/// parameter is `&Net`, and its filter may ask for the keys `quiescent` and
/// `completed`. That is always one net, so such an arc declares no
/// [`list_of`](ReadArc::list_of).
///
/// Its firing holds the subnet, from its reservation or its launch until it ends: only
/// the firing itself changes the subnet then, or a net inside it. The transition waits
/// while a firing is in flight in the subnet, at any depth, and while another firing
/// that takes from a port of it or puts into one is under way; such a firing waits for
/// each that reads the subnet.
///
/// ```
/// use petritype::{Filter, Launch, Lent, Net, NetBuilder, ReadArc, TakeArc};
///
/// let mut b = NetBuilder::new();
/// let hatch = b.place::<String>("Hatch");
/// let crates = b.place::<String>("Crates");
/// b.port(hatch);
/// b.seed(hatch, ["tea".to_owned()]);
/// b.transition(
///     "Stow",
///     (TakeArc::new(hatch).named("crate"),),
///     (crates.named("crates").passing_on("crate"),),
///     |one: Lent<String>| (one.pass_on(),),
/// );
/// let hold = b.build()?;
///
/// let mut b = NetBuilder::new();
/// let hold = b.subnet_place("Hold", hold);
/// let orders = b.place::<String>("Orders");
/// let logbook = b.place::<usize>("Logbook");
/// b.seed(orders, ["north".to_owned()]);
/// b.transition(
///     "Sail",
///     (
///         ReadArc::new(hold).filter(Filter::equal("quiescent", true)).named("hold"),
///         TakeArc::new(orders).named("order"),
///     ),
///     (logbook.named("crates"),),
///     move |hold: &Net, _: Lent<String>| (hold.count(crates.id()),),
/// );
/// let mut harbour = b.build()?;
/// harbour.fire_with(None, Launch::WAIT)?; // stows the tea first
/// harbour.fire_with(None, Launch::WAIT)?;
/// let (written, _) = harbour.tokens(logbook.id()).next().expect("it has sailed");
/// assert_eq!(harbour.token::<usize>(logbook.id(), written), Some(&1));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct ReadArc<T, P = PlaceRef<T>> {
    place: P,
    filter: Option<Filter>,
    reads: PhantomData<fn() -> T>,
}

/// Lends the transition function every token of a place to look at, oldest
/// first, zero or more, or every token its [`filter`](SurveyArc::filter)
/// accepts; the function's parameter is `Vec<&T>`, possibly empty.
/// A **survey arc**.
///
/// With no least the arc is satisfied by an empty place
/// ([`ArcKind::requires_presence`] is false); with
/// [`at_least(n)`](SurveyArc::at_least) its transition is enabled only
/// while the place holds `n` tokens it would lend. Nothing moves and no
/// event is emitted for the tokens. No
/// `Clone` is asked of `T`. Like a read arc it holds a share of each token
/// it lends until its firing lands, and those tokens alone: tokens that
/// arrive later are free, a token another firing reads is lent too, and a
/// token a firing took is not in its list. It is a pure data dependency, for a
/// place the transition only needs to look at when something is there:
/// "apply whatever promotions are running" to an order, where none running
/// is a perfectly good answer.
///
/// ```
/// # use petritype::{Launch, Lent, NetBuilder, SurveyArc, TakeArc};
/// let mut b = NetBuilder::new();
/// let orders = b.place::<String>("Orders");
/// let promotions = b.place::<String>("Promotions");
/// let priced = b.place::<String>("Priced");
/// let discounts = b.place::<String>("Discounts Applied");
/// b.port(orders);
/// b.port(promotions);
/// b.transition(
///     "Price Order",
///     (TakeArc::new(orders).named("order"), SurveyArc::new(promotions).named("running")),
///     (priced.named("priced").passing_on("order"), discounts.named("applied").at_most_any()),
///     |order: Lent<String>, running: Vec<&String>| {
///         let applied: Vec<String> = running.iter().map(|p| format!("{p} on {order}")).collect();
///         (order.pass_on(), applied)
///     },
/// );
/// let mut net = b.build()?;
///
/// net.put(orders, "Order 1".to_owned());
/// net.fire_with(None, Launch::WAIT)?;
/// assert_eq!(net.count(priced.id()), 1, "fires with no promotion running");
/// assert_eq!(net.count(discounts.id()), 0);
///
/// net.put(promotions, "10% off".to_owned());
/// net.put(orders, "Order 2".to_owned());
/// net.fire_with(None, Launch::WAIT)?;
/// assert_eq!(net.count(discounts.id()), 1);
/// assert_eq!(net.count(promotions.id()), 1, "the promotion is still running");
/// assert!(net.enabled().is_empty(), "no order, whatever the promotions");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct SurveyArc<T> {
    place: PlaceRef<T>,
    filter: Option<Filter>,
    at_least: u32,
}

/// Enables its transition only while its place holds fewer than its
/// [count](InhibitorArc::count) of tokens its
/// [filter](InhibitorArc::filter) accepts: 1 unless declared, so by default
/// only while the place holds none. An **inhibitor arc**.
///
/// It hands the transition function nothing, holds nothing and takes
/// nothing, so it is no parameter of the function and no input
/// of a tuple or a wiring: it is added on the transition with
/// [`TransitionBuilder::inhibitor`](crate::TransitionBuilder::inhibitor),
/// named last like every arc, and stands after the function's
/// inputs among the transition's input arcs. It counts every token in its
/// place, a token another arc of the same firing is about to take included,
/// as the marking stands before the firing; a token a firing in flight took
/// is out of its place and is not counted.
///
/// Since it takes nothing, it may share its place with any other arc of
/// its transition: "take a routine order while no urgent order waits".
///
/// ```
/// # use petritype::{Filter, InhibitorArc, Lent, NetBuilder, TakeArc};
/// let mut b = NetBuilder::new();
/// let orders = b.place::<(u32, bool)>("Orders");
/// let done = b.place::<u32>("Done");
/// b.key(orders, "urgent", |(_, urgent): &(u32, bool)| *urgent);
/// b.port(orders);
/// let routine = b
///     .transition(
///         "Routine",
///         (TakeArc::new(orders).filter(Filter::equal("urgent", false)).named("order"),),
///         (done.named("done"),),
///         |order: Lent<(u32, bool)>| (order.0,),
///     )
///     .inhibitor(
///         InhibitorArc::new(orders)
///             .filter(Filter::equal("urgent", true))
///             .named("no_urgent"),
///     )
///     .id();
/// let mut net = b.build()?;
///
/// net.put(orders, (1, false));
/// net.put(orders, (2, true));
/// assert!(!net.transition_status(routine).unwrap().enabled, "an urgent order waits");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// Its filter is asked of its own place, with fixed values and the net's
/// parameters: an inhibitor arc counts before any token is chosen, and no
/// guard pairs it. It has no least and no reach.
pub struct InhibitorArc<T> {
    place: PlaceRef<T>,
    filter: Option<Filter>,
    count: u32,
}

/// A take or a read arc that declares a list, made by
/// [`TakeArc::list_of`] (the transition function parameter is
/// `Vec<Lent<T>>`) or [`ReadArc::list_of`] (`Vec<&T>`): the arc is given
/// that many tokens, the literature's arc weight, the oldest its filter
/// accepts, oldest first, and its transition is enabled only while that
/// many are there.
///
/// The number is a value, so it may come from data. A list of 1 is handed
/// as a list, to the transition function and to a guard, a priority or a
/// selector that asks for the arc, and is told from the arc that declares
/// none in its net's topology ([`Count::Number`] against [`Count::One`]),
/// on the wire and in a drawing; in everything that only counts tokens it
/// is that arc. 0 is refused when the net is built
/// ([`BuildError::InvalidCount`](crate::BuildError::InvalidCount)). Two
/// take arcs on one place, with a list or not, each take the oldest tokens
/// no arc declared before them chose. A read arc with a list holds its
/// tokens as a read arc holds its one.
///
/// ```
/// # use petritype::{Launch, Lent, NetBuilder, TakeArc};
/// let mut b = NetBuilder::new();
/// let radicals = b.place::<u32>("Radicals");
/// let molecules = b.place::<u32>("Molecules");
/// b.seed(radicals, [1, 2, 3]);
/// let bond = b
///     .transition(
///         "Bond",
///         (TakeArc::new(radicals).list_of(2).named("pair"),),
///         (molecules.named("molecule"),),
///         |pair: Vec<Lent<u32>>| (*pair[0] * 10 + *pair[1],),
///     )
///     .id();
/// let mut net = b.build()?;
/// assert_eq!(net.fire_with(None, Launch::WAIT)?.map(|f| f.transition()), Some(bond));
/// assert!(!net.transition_status(bond).unwrap().enabled, "one radical left");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct ListOf<A> {
    arc: A,
    count: u32,
}

/// An input arc with its name: what [`named`](TakeArc::named) makes of an
/// arc, last in its chain, and what a transition's tuple of inputs takes.
///
/// A tuple of inputs takes only named arcs, and a struct of inputs that
/// `#[derive(Inputs)]` generated takes only arcs without a name, which its
/// fields name: both are checked when the program compiles.
///
/// ```
/// # use petritype::{NetBuilder, TakeArc};
/// # let mut b = NetBuilder::new();
/// let orders = b.place::<u32>("Orders");
/// let order = TakeArc::new(orders).named("order");
/// assert_eq!(order.name(), "order");
/// ```
pub struct NamedArc<A> {
    name: String,
    arc: A,
}

/// The arc's other methods, each refused when the program compiles: the
/// name is written last (`NameWrittenLast` has no implementor). Here so
/// that the refusal says so, where a missing method would be read as
/// another trait's.
#[doc(hidden)]
impl<A> NamedArc<A> {
    pub fn filter_all<N, F>(self, _name: N, _choose: F) -> Self
    where
        Self: NameWrittenLast,
    {
        self
    }

    pub fn filter<F>(self, _filter: F) -> Self
    where
        Self: NameWrittenLast,
    {
        self
    }

    pub fn at_least<L>(self, _at_least: L) -> Self
    where
        Self: NameWrittenLast,
    {
        self
    }

    pub fn at_most<L>(self, _at_most: L) -> Self
    where
        Self: NameWrittenLast,
    {
        self
    }

    pub fn count(self, _count: u32) -> Self
    where
        Self: NameWrittenLast,
    {
        self
    }

    pub fn list_of(self, _count: u32) -> Self
    where
        Self: NameWrittenLast,
    {
        self
    }

    pub fn reaching<P>(self, _ports: P) -> Self
    where
        Self: NameWrittenLast,
    {
        self
    }
}

impl<A> NamedArc<A> {
    /// `arc` named `name`.
    pub(crate) fn new(name: String, arc: A) -> NamedArc<A> {
        NamedArc { name, arc }
    }

    /// The arc's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The arc, without its name.
    pub fn arc(&self) -> &A {
        &self.arc
    }
}

/// `named`, one inherent method per arc, the last of its chain: a
/// [`NamedArc`] has no other method, so a name is always written at the
/// end, `TakeArc::new(orders).filter(f).named("order")`.
macro_rules! named {
    ($($name:ident<$first:ident $(, $rest:ident)?>),*) => {$(
        impl<$first $(, $rest)?> $name<$first $(, $rest)?> {
            /// This arc with its name, unique among its transition's
            /// inputs, for a tuple of inputs; in a struct of inputs the
            /// field names the arc, and no name is written. Last in the
            /// chain: the arc's other methods come before it.
            pub fn named(self, name: impl Into<String>) -> NamedArc<Self> {
                NamedArc {
                    name: name.into(),
                    arc: self,
                }
            }
        }
    )*};
}

named!(
    TakeArc<T>,
    ResetArc<T>,
    ReadArc<T, P>,
    SurveyArc<T>,
    InhibitorArc<T>,
    ListOf<A>
);

/// An output arc: a place with its name, [`PlaceRef::named`], and how many
/// tokens one firing produces along it.
///
/// A transition's outputs are a tuple of these, in the order of the elements
/// the transition function returns: `(invoices.named("invoice"),)`. The
/// name is unique among the transition's outputs.
///
/// An arc that declares nothing carries exactly one token each firing. It
/// declares otherwise, after its name, with one of:
///
/// | declared | tokens each firing |
/// |---|---|
/// | nothing | exactly 1 |
/// | [`count(3)`](OutputArc::count) | exactly 3, the literature's weight |
/// | [`as_many_as("parcels")`](OutputArc::as_many_as) | exactly as many as the input arc `parcels` took |
/// | [`at_least(0).at_most(12)`](OutputArc::at_most) | from 0 to 12, the least 0 unless declared |
/// | [`at_most_any()`](OutputArc::at_most_any) | any number |
/// | [`at_most_as_many_as("parcels")`](OutputArc::at_most_as_many_as) | at most as many as `parcels` took |
///
/// and [`passing_on("parcels")`](OutputArc::passing_on) for an arc whose
/// tokens are the ones the input arc `parcels` took, passed on: with
/// nothing else declared it carries all of them, with a least alone up to
/// all of them. A token is passed on only along an arc that declares it.
///
/// ```
/// # use petritype::{Lent, NetBuilder, PassOn, ResetArc, TakeArc};
/// let mut b = NetBuilder::new();
/// let parcels = b.place::<u32>("Parcels");
/// let heavy = b.place::<u32>("Heavy");
/// let labels = b.place::<String>("Labels");
/// b.transition(
///     "Sort",
///     (ResetArc::new(parcels).named("parcels"),),
///     (
///         heavy.named("heavy").passing_on("parcels").at_least(0),
///         labels.named("labels").as_many_as("parcels"),
///     ),
///     |parcels: Vec<Lent<u32>>| {
///         let labels: Vec<String> = parcels.iter().map(|p| format!("{} kg", **p)).collect();
///         let heavy: Vec<PassOn<u32>> =
///             parcels.into_iter().filter(|p| **p > 10).map(Lent::pass_on).collect();
///         (heavy, labels)
///     },
/// );
/// # b.build()?;
/// # Ok::<(), petritype::BuildError>(())
/// ```
///
/// What an arc declares is checked when the net is built, against its
/// transition's input arcs and, where the transition function's type tells,
/// against what it returns for it; and again as each
/// firing lands, which fails with a [`OutputRefused`](crate::OutputRefused)
/// if its result does not keep to it.
///
/// In a struct of outputs that `#[derive(Outputs)]` generated, a field
/// names its arc, so the arc is written without one:
/// `OutputArc::new(heavy).passing_on("parcels")` ([`OutputArc::new`]), or
/// the bare place for an arc that declares nothing.
pub struct OutputArc<T, Name = String> {
    name: Name,
    place: PlaceRef<T>,
    declared: Declared,
}

impl<T> PlaceRef<T> {
    /// This place as an output arc with this name, for a transition's
    /// outputs: `(invoices.named("invoice"),)`.
    pub fn named(self, name: impl Into<String>) -> OutputArc<T> {
        OutputArc {
            name: name.into(),
            place: self,
            declared: Declared::default(),
        }
    }
}

impl<T> OutputArc<T, ()> {
    /// An output arc on `place` without a name, for a field of a struct of
    /// outputs that `#[derive(Outputs)]` generated, which names it:
    /// `OutputArc::new(heavy).passing_on("parcels")`. In a tuple of outputs
    /// an arc is named with [`PlaceRef::named`].
    pub fn new(place: PlaceRef<T>) -> Self {
        OutputArc {
            name: (),
            place,
            declared: Declared::default(),
        }
    }
}

impl<T> OutputArc<T> {
    /// The arc's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// A handle to this arc, for a [`Placement`](crate::Placement) to put
    /// tokens along: taken before the arc is handed to its transition, and
    /// moved into the placement function that uses it.
    ///
    /// ```
    /// # use petritype::{Lent, NetBuilder, Placement, PlacementFunction, TakeArc};
    /// # let mut b = NetBuilder::new();
    /// # let inbox = b.place::<u32>("Inbox");
    /// # let small = b.place::<u32>("Small");
    /// # let large = b.place::<u32>("Large");
    /// let small = small.named("small").at_most(1);
    /// let large = large.named("large").at_most(1);
    /// let (to_small, to_large) = (small.arc_ref(), large.arc_ref());
    /// b.transition(
    ///     "Sort",
    ///     (TakeArc::new(inbox).named("inbox"),),
    ///     (small, large),
    ///     (|n: Lent<u32>| *n).placement_function("by_size", move |n: u32| {
    ///         let arc = if n < 10 { &to_small } else { &to_large };
    ///         Placement::new().along(arc, n)
    ///     }),
    /// );
    /// ```
    pub fn arc_ref(&self) -> OutputArcRef<T> {
        OutputArcRef::new(self.place, self.name.as_str())
    }

    /// The spec the builder records for this arc.
    pub(crate) fn spec(&self) -> OutputSpec {
        OutputSpec {
            place: self.place.id(),
            net: self.place.net(),
            name: self.name.clone(),
            declared: self.declared.clone(),
            left: None,
        }
    }
}

impl<T, Name> OutputArc<T, Name> {
    /// The place it writes to.
    pub fn place(&self) -> PlaceRef<T> {
        self.place
    }

    /// The spec of this arc under the name `name`, for a field of a struct
    /// of outputs.
    pub(crate) fn spec_named(&self, name: String) -> OutputSpec {
        OutputSpec {
            place: self.place.id(),
            net: self.place.net(),
            name,
            declared: self.declared.clone(),
            left: None,
        }
    }

    /// Exactly `count` tokens each firing, 1 or more: the literature's
    /// weight. Without a least or a most.
    pub fn count(mut self, count: u32) -> Self {
        self.declared.count = Some(Exact::Number(count));
        self
    }

    /// Exactly as many tokens each firing as the input arc named `arc`, of
    /// the same transition, took: one that takes, a
    /// [`TakeArc`] or a [`ResetArc`]. Without a least or a most.
    pub fn as_many_as(mut self, arc: impl Into<String>) -> Self {
        self.declared.count = Some(Exact::AsManyAs(arc.into()));
        self
    }

    /// At least `least` tokens each firing, with a most: 0 unless declared.
    /// An arc that does not pass on declares a most beside it; on an arc
    /// that [passes on](OutputArc::passing_on) the most is as many as its
    /// input arc took, unless declared.
    pub fn at_least(mut self, least: u32) -> Self {
        self.declared.at_least = Some(least);
        self
    }

    /// At most `most` tokens each firing, 1 or more.
    pub fn at_most(mut self, most: u32) -> Self {
        self.declared.at_most = Some(AtMost::Number(most));
        self
    }

    /// Any number of tokens each firing, from the least.
    pub fn at_most_any(mut self) -> Self {
        self.declared.at_most = Some(AtMost::Any);
        self
    }

    /// At most as many tokens each firing as the input arc named `arc`, of
    /// the same transition, took: one that takes.
    pub fn at_most_as_many_as(mut self, arc: impl Into<String>) -> Self {
        self.declared.at_most = Some(AtMost::AsManyAs(arc.into()));
        self
    }

    /// Its tokens are those the input arc named `arc`, of the same
    /// transition, took, passed on with [`Lent::pass_on`]: one that takes.
    /// With nothing else declared it carries every token that arc took; a
    /// least alone makes the most that many, and a count or a most may be
    /// declared as on any arc, though as many as names only `arc`. A token
    /// is passed on along no other arc, and a new token, one
    /// [carried on](Lent::carry_on) included, goes along an arc that does
    /// not pass on.
    pub fn passing_on(mut self, arc: impl Into<String>) -> Self {
        self.declared.passes_on = Some(arc.into());
        self
    }
}

/// A handle to an output arc, for a [`Placement`](crate::Placement) to put
/// tokens along: [`OutputArc::arc_ref`] for an arc of a tuple of
/// outputs, and for a field of a struct of outputs that `#[derive(Outputs)]`
/// generated, which names its arc, the method of that struct named for the
/// field with `_arc_ref` after it, `arcs.heavy_arc_ref()`.
///
/// It names its arc by the arc's name and place, and carries the place's
/// token type, so that a token of another type does not compile. As a firing
/// lands, the arc is found among its transition's output arcs; a handle that
/// names none of them, or a place of another net that this one is no
/// duplicate of, fails the firing with a
/// [`PlacementError`](crate::PlacementError).
///
/// A placement function is called for every firing, so a handle is used by
/// reference:
/// each token sent along it shares the handle's name and copies no string.
/// Cloning a handle is as cheap, for one wanted in two transition
/// functions.
pub struct OutputArcRef<T> {
    arc: ArcAddress,
    /// As in [`PlaceRef`]: never `PhantomData<T>`, so that the handle is
    /// `Send`, `Sync` and `Clone` whatever its token is.
    marker: PhantomData<fn() -> T>,
}

impl<T> OutputArcRef<T> {
    /// The handle of the arc named `name` into `place`.
    pub(crate) fn new(place: PlaceRef<T>, name: &str) -> Self {
        OutputArcRef {
            arc: ArcAddress {
                name: name.into(),
                place: place.id(),
                net: place.net(),
            },
            marker: PhantomData,
        }
    }

    /// The arc's name.
    pub fn name(&self) -> &str {
        &self.arc.name
    }

    /// The place it writes to.
    pub fn place(&self) -> PlaceRef<T> {
        PlaceRef::new(Family(self.arc.net), self.arc.place)
    }

    /// The arc, as a token sent along it is addressed.
    pub(crate) fn address(&self) -> &ArcAddress {
        &self.arc
    }
}

impl<T> Clone for OutputArcRef<T> {
    fn clone(&self) -> Self {
        OutputArcRef {
            arc: self.arc.clone(),
            marker: PhantomData,
        }
    }
}

impl<T> fmt::Debug for OutputArcRef<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("OutputArcRef")
            .field(&self.arc.name)
            .field(&self.arc.place)
            .field(&self.arc.net)
            .field(&std::any::type_name::<T>())
            .finish()
    }
}

/// Two handles are one handle where they name one arc: the same name into
/// the same place of the same net.
impl<T> PartialEq for OutputArcRef<T> {
    fn eq(&self, other: &Self) -> bool {
        self.arc == other.arc
    }
}

impl<T> Eq for OutputArcRef<T> {}

impl<T> std::hash::Hash for OutputArcRef<T> {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.arc.hash(state);
    }
}

impl<T> TakeArc<T> {
    /// An arc that takes one token from `place`, the oldest; name it with
    /// [`named`](TakeArc::named), last, unless a wiring's field names it.
    pub fn new(place: PlaceRef<T>) -> Self {
        TakeArc {
            place,
            filter: None,
            reaches: Vec::new(),
            cancels_reserved: false,
        }
    }

    /// Takes the oldest token `filter` accepts, wherever it stands. A
    /// second call replaces the first.
    pub fn filter(mut self, filter: Filter) -> Self {
        self.filter = Some(filter);
        self
    }

    /// Takes `count` tokens, the oldest its filter accepts, and hands them
    /// to the transition function as `Vec<Lent<T>>`, oldest first: the arc
    /// weight. The transition is enabled only while that many are there. A
    /// list of 1 takes as the arc without one, and hands its token in a
    /// list; 0 is refused when the net is built
    /// ([`BuildError::InvalidCount`](crate::BuildError::InvalidCount)). See
    /// [`ListOf`].
    pub fn list_of(self, count: u32) -> ListOf<Self> {
        ListOf { arc: self, count }
    }
}

impl<T> ResetArc<T> {
    /// A reset arc that takes every token of `place`, nothing included.
    pub fn new(place: PlaceRef<T>) -> Self {
        ResetArc {
            place,
            filter: None,
            at_least: BindingBound::Number(0),
            at_most: None,
            reaches: Vec::new(),
            cancels_reserved: false,
        }
    }

    /// Takes every token `filter` accepts, and leaves every other where
    /// it is. A second call replaces the first, a
    /// [`filter_all`](ResetArc::filter_all) included.
    pub fn filter(mut self, filter: Filter) -> Self {
        self.filter = Some(filter);
        self
    }

    /// Takes the tokens `choose` returns: a filter over all the tokens,
    /// named `name`, handed every token of the place free to the arc,
    /// oldest first, which returns the ones to use. The arc's
    /// [least](ResetArc::at_least) counts what it returns, and the
    /// transition function is handed them oldest first, whatever order they
    /// were returned in. Every other token stays where it is. A second call
    /// replaces the first, a [`filter`](ResetArc::filter) included.
    ///
    /// Only an arc whose count is all has one, so it is written on a
    /// [`ResetArc`] or a [`SurveyArc`] and on no other arc. It returns
    /// references it was handed, so it cannot make up a token; one it was
    /// not handed, or one returned twice, is an error of the filter, a
    /// panic that goes on to the caller as a guard's does. The arc waits
    /// while any token of its place is busy, since the filter cannot be
    /// asked about a token it is not handed.
    ///
    /// ```
    /// use petritype::{Launch, Lent, NetBuilder, ResetArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let parcels = b.place::<u32>("Parcels");
    /// let crane = b.place::<u32>("Crane");
    /// b.seed(parcels, [12, 30, 7, 25]);
    /// b.transition(
    ///     "Lift",
    ///     (ResetArc::new(parcels)
    ///         .at_least(1)
    ///         .filter_all("two_heaviest", |weights: &[&u32]| {
    ///             let mut heaviest = weights.to_vec();
    ///             heaviest.sort_by(|a, b| b.cmp(a));
    ///             heaviest.truncate(2);
    ///             heaviest
    ///         })
    ///         .named("parcels"),),
    ///     (crane.named("lifted").passing_on("parcels"),),
    ///     |parcels: Vec<Lent<u32>>| (parcels.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),),
    /// );
    /// let mut net = b.build()?;
    /// net.fire_with(None, Launch::WAIT)?;
    /// let lifted: Vec<u32> = net.tokens(crane.id()).map(|(_, v)| *v.downcast_ref::<u32>().unwrap()).collect();
    /// assert_eq!(lifted, [30, 25], "handed oldest first");
    /// assert_eq!(net.count(parcels.id()), 2);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn filter_all<F>(mut self, name: impl Into<String>, choose: F) -> Self
    where
        T: 'static,
        F: for<'a> Fn(&[&'a T]) -> Vec<&'a T> + Send + Sync + 'static,
    {
        self.filter = Some(Filter::OverAll(FilterOverAll::new(name, choose)));
        self
    }

    /// The least one firing moves through the arc: holds the transition back
    /// until at least `at_least` tokens may be taken; 0 unless declared. A
    /// whole number or a net parameter, `Parameter::named("few")`, a `u32`
    /// read as it stands. A second call replaces the first.
    pub fn at_least(mut self, at_least: impl Into<BindingBound>) -> Self {
        self.at_least = at_least.into();
        self
    }

    /// The most one firing moves through the arc, 1 or more: the oldest its
    /// filter accepts, unless its transition's
    /// [binding function](crate::binding_function) chooses them, and what is
    /// beyond it stays in the place. No most unless declared. A whole number
    /// or a net parameter, as [`at_least`](ResetArc::at_least) is, and no
    /// less than it: a net that declares otherwise is refused as it is built,
    /// and so is a value of a parameter that would make it so
    /// ([`Net::set_param`](crate::Net::set_param)). A second call replaces the
    /// first.
    ///
    /// ```
    /// use petritype::{Launch, Lent, NetBuilder, Parameter, ResetArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let shelf = b.place::<u32>("Shelf");
    /// b.seed(shelf, 1..=8);
    /// b.param("load", 5_u32);
    /// b.transition(
    ///     "Load",
    ///     (ResetArc::new(shelf).at_most(Parameter::named("load")).named("cases"),),
    ///     (),
    ///     |_: Vec<Lent<u32>>| (),
    /// );
    /// let mut net = b.build()?;
    /// net.fire_with(None, Launch::WAIT)?;
    /// assert_eq!(net.count(shelf.id()), 3, "the five oldest went");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn at_most(mut self, at_most: impl Into<BindingBound>) -> Self {
        self.at_most = Some(at_most.into());
        self
    }
}

impl<P: Readable> ReadArc<P::Read, P> {
    /// A read arc that lends the oldest token of `place` or, where that is a subnet
    /// place, the whole subnet.
    pub fn new(place: P) -> Self {
        ReadArc {
            place,
            filter: None,
            reads: PhantomData,
        }
    }
}

impl<T, P> ReadArc<T, P> {
    /// Lends the oldest token `filter` accepts, or the subnet once `filter` accepts it.
    /// A second call replaces the first.
    pub fn filter(mut self, filter: Filter) -> Self {
        self.filter = Some(filter);
        self
    }
}

#[doc(hidden)]
impl<T> ReadArc<T, SubnetRef> {
    pub fn list_of(self, _count: u32) -> Self
    where
        Self: ListOfOnTakeOrRead,
    {
        self
    }
}

impl<T> ReadArc<T> {
    /// Lends `count` tokens, the oldest its filter accepts, to the
    /// transition function as `Vec<&T>`, oldest first: the arc weight. The
    /// transition is enabled only while that many are there. A list of 1
    /// reads as the arc without one, and hands its token in a list; 0 is
    /// refused when the net is built
    /// ([`BuildError::InvalidCount`](crate::BuildError::InvalidCount)). See
    /// [`ListOf`].
    pub fn list_of(self, count: u32) -> ListOf<Self> {
        ListOf { arc: self, count }
    }
}

impl<T> SurveyArc<T> {
    /// A survey arc that lends every token of `place`.
    pub fn new(place: PlaceRef<T>) -> Self {
        SurveyArc {
            place,
            filter: None,
            at_least: 0,
        }
    }

    /// Lends every token `filter` accepts, and no other. A second call
    /// replaces the first, a [`filter_all`](SurveyArc::filter_all)
    /// included.
    pub fn filter(mut self, filter: Filter) -> Self {
        self.filter = Some(filter);
        self
    }

    /// Lends the tokens `choose` returns: a filter over all the tokens,
    /// named `name`, as [`ResetArc::filter_all`] has one, handed every
    /// token of the place, oldest first, which returns the ones to use; the
    /// transition function is handed them oldest first. A second call
    /// replaces the first, a [`filter`](SurveyArc::filter) included.
    pub fn filter_all<F>(mut self, name: impl Into<String>, choose: F) -> Self
    where
        T: 'static,
        F: for<'a> Fn(&[&'a T]) -> Vec<&'a T> + Send + Sync + 'static,
    {
        self.filter = Some(Filter::OverAll(FilterOverAll::new(name, choose)));
        self
    }

    /// Holds the transition back until the place holds at least `at_least`
    /// tokens the arc would lend; 0 unless declared. A second call replaces
    /// the first.
    pub fn at_least(mut self, at_least: u32) -> Self {
        self.at_least = at_least;
        self
    }
}

impl<T> InhibitorArc<T> {
    /// An inhibitor arc on `place` that enables its transition only while
    /// the place holds no token; add it with
    /// [`TransitionBuilder::inhibitor`](crate::TransitionBuilder::inhibitor),
    /// named last.
    pub fn new(place: PlaceRef<T>) -> Self {
        InhibitorArc {
            place,
            filter: None,
            count: 1,
        }
    }

    /// Counts only the tokens `filter` accepts; the filter may not compare
    /// with another input's token. A second call replaces the first.
    pub fn filter(mut self, filter: Filter) -> Self {
        self.filter = Some(filter);
        self
    }

    /// Enables the transition only while the place holds fewer than
    /// `count` tokens the arc counts; 1 unless declared. A count of 0,
    /// which nothing is fewer than, is refused when the net is built
    /// ([`BuildError::InvalidCount`](crate::BuildError::InvalidCount)). A
    /// second call replaces the first.
    pub fn count(mut self, count: u32) -> Self {
        self.count = count;
        self
    }

    /// What the arc declares, as the builder records it, with no name yet.
    pub(crate) fn spec(&self) -> InputSpec {
        let kind = ArcKind {
            does: Does::Inhibit,
            count: Count::Number(self.count),
        };
        spec(self.place, kind, &self.filter, (&[], false))
    }
}

/// The chainable methods of an arc that declares a list, the arc's own:
/// the order they are written in is free, as for the arc itself.
macro_rules! list_of {
    ($($name:ident),*) => {$(
        impl<T> ListOf<$name<T>> {
            /// The arc's [`filter`]($name::filter): its tokens are the
            /// oldest the filter accepts. A second call replaces the first.
            pub fn filter(self, filter: Filter) -> Self {
                ListOf {
                    arc: self.arc.filter(filter),
                    count: self.count,
                }
            }

            /// The number of tokens again: a second call replaces the
            /// first.
            pub fn list_of(self, count: u32) -> Self {
                ListOf { count, ..self }
            }
        }
    )*};
}

list_of!(TakeArc, ReadArc);

impl<T> ListOf<TakeArc<T>> {
    /// The arc's [`reaching`](TakeArc::reaching): the places of its
    /// tokens' nets the transition function changes. A second call replaces
    /// the first.
    pub fn reaching<R: Into<Reach>>(self, places: impl IntoIterator<Item = R>) -> Self {
        ListOf {
            arc: self.arc.reaching(places),
            count: self.count,
        }
    }
}

/// `list_of` on the arcs that take or read all, each refused when the
/// program compiles (`ListOfOnTakeOrRead` has no implementor). Here so that
/// the refusal says so, where a missing method would say nothing.
macro_rules! no_list_of {
    ($($name:ident<$t:ident>),*) => {$(
        #[doc(hidden)]
        impl<$t> $name<$t> {
            pub fn list_of(self, _count: u32) -> Self
            where
                Self: ListOfOnTakeOrRead,
            {
                self
            }
        }
    )*};
}

no_list_of!(ResetArc<T>, SurveyArc<T>);

/// `at_most` on the arcs that do not take all, each refused when the program
/// compiles (`AtMostOnAll` has no implementor). Here so that the refusal says
/// which arc has one, where a missing method would say nothing.
macro_rules! no_at_most {
    ($($name:ident<$t:ident>),*) => {$(
        #[doc(hidden)]
        impl<$t> $name<$t> {
            pub fn at_most<L>(self, _at_most: L) -> Self
            where
                Self: AtMostOnAll,
            {
                self
            }
        }
    )*};
}

no_at_most!(
    TakeArc<T>,
    ReadArc<T>,
    SurveyArc<T>,
    InhibitorArc<T>,
    ListOf<A>
);

/// `count` on the arcs that take or read, each refused when the program
/// compiles (`CountOnInhibitorOrOutput` has no implementor). Here so that
/// the refusal points at `list_of`, where a missing method would be read as
/// an iterator's.
macro_rules! no_count {
    ($($name:ident<$t:ident>),*) => {$(
        #[doc(hidden)]
        impl<$t> $name<$t> {
            pub fn count(self, _count: u32) -> Self
            where
                Self: CountOnInhibitorOrOutput,
            {
                self
            }
        }
    )*};
}

no_count!(TakeArc<T>, ReadArc<T>, ResetArc<T>, SurveyArc<T>, ListOf<A>);

/// `filter_all` on the arcs whose count is not all, each refused when the
/// program compiles (`FilterAllOnAll` has no implementor). Here so that the
/// refusal says which arcs have one, where a missing method would point at
/// `filter`.
macro_rules! no_filter_all {
    ($($name:ident<$t:ident>),*) => {$(
        #[doc(hidden)]
        impl<$t> $name<$t> {
            pub fn filter_all<N, F>(self, _name: N, _choose: F) -> Self
            where
                Self: FilterAllOnAll,
            {
                self
            }
        }
    )*};
}

no_filter_all!(TakeArc<T>, ReadArc<T>, InhibitorArc<T>, ListOf<A>);

/// `reaching`, one inherent method per arc that takes, so that it reads as
/// part of the arc it names:
/// `TakeArc::new(fields).reaching(["Orders In"]).named("field")`.
macro_rules! reaching {
    ($($name:ident),*) => {$(
        impl<T> $name<T> {
            /// Names the places of its tokens' nets the transition function
            /// changes, for an arc on a place whose tokens carry nets
            /// ([`place_nested`](crate::NetBuilder::place_nested)), where
            /// its function goes inside them: a name, or a [`Reach`] that
            /// says what the function puts and removes there. Only an arc
            /// that takes has a reach: a function that reads a token only
            /// reads its net.
            ///
            /// The entries are carried on [`ArcInfo::Input`], on the wire as
            /// `reaches`, and a drawing shows them as arrows to and from
            /// cells of the place the arc takes from. A function is held to
            /// them: it puts, removes or moves a token only at a place the
            /// arc names, in an exposed net or at a port of an encapsulated
            /// one
            /// ([`EncapsulatedRefusal::Undeclared`](crate::EncapsulatedRefusal::Undeclared)),
            /// and puts and removes there what the entry allows
            /// ([`NetError::BeyondReach`](crate::NetError::BeyondReach),
            /// [`NetError::RemovalBeyondReach`](crate::NetError::RemovalBeyondReach)).
            /// Naming a place the function never changes, or one the net
            /// lacks, is no error, and a place that is no port stays
            /// encapsulated whatever the arc names. They name places of the
            /// nets the arc hands over, never of a net inside one
            /// ([`EncapsulatedRefusal::Deeper`](crate::EncapsulatedRefusal::Deeper)).
            /// An arc on a place that holds no nets may not name any
            /// ([`BuildError::ReachIntoNoNets`](crate::BuildError::ReachIntoNoNets)),
            /// and an entry is checked as an output arc's declaration is
            /// ([`BuildError::InvalidReach`](crate::BuildError::InvalidReach)).
            /// A token is taken only if each net it carries has room for
            /// each entry's most less the least it removes at a place with
            /// a [capacity](crate::NetBuilder::capacity), and holds the
            /// least each entry removes. A second call replaces the first.
            pub fn reaching<R: Into<Reach>>(
                mut self,
                places: impl IntoIterator<Item = R>,
            ) -> Self {
                self.reaches = places.into_iter().map(Into::into).collect();
                self
            }
        }
    )*};
}

reaching!(TakeArc, ResetArc);

/// `reaching` on the arcs that do not take, each refused when the program
/// compiles (`ReachOnTake` has no implementor). Here so that the refusal
/// says why, where a missing method would say nothing.
macro_rules! no_reaching {
    ($($name:ident<$t:ident>),*) => {$(
        #[doc(hidden)]
        impl<$t> $name<$t> {
            pub fn reaching<P>(self, _ports: P) -> Self
            where
                Self: ReachOnTake,
            {
                self
            }
        }
    )*};
}

no_reaching!(ReadArc<T>, SurveyArc<T>, InhibitorArc<T>);

/// `cancels_reserved`, one inherent method per arc that takes, so that it
/// reads as part of the arc it declares:
/// `TakeArc::new(ships).cancels_reserved().named("ship")`.
macro_rules! cancels_reserved {
    ($($name:ident),*) => {$(
        impl<T> $name<T> {
            /// Declares that the arc cancels what is reserved in the nets
            /// of the tokens it takes, for an arc on a place whose tokens
            /// carry nets ([`place_nested`](crate::NetBuilder::place_nested)).
            /// It is not held back by a firing reserved inside a token it
            /// would take, at any depth; a firing in flight there still
            /// makes the token in use. As its firing lands, once every check
            /// has passed and before anything lands, every firing reserved
            /// in the nets of every token it took, at any depth, is
            /// cancelled, whether the token is consumed or passed on; each
            /// ends as [`Net::cancel`](crate::Net::cancel) ends one, told
            /// before the firing's [`Landed`](crate::Event::Landed). A firing
            /// that fails cancels nothing. An arc on a place that holds no
            /// nets may not declare it
            /// ([`BuildError::CancelsReservedInNoNets`](crate::BuildError::CancelsReservedInNoNets)).
            /// Carried on [`ArcInfo::Input`], on the wire as
            /// `cancels_reserved`, and a drawing writes it on the arc.
            pub fn cancels_reserved(mut self) -> Self {
                self.cancels_reserved = true;
                self
            }
        }
    )*};
}

cancels_reserved!(TakeArc, ResetArc);

impl<T> ListOf<TakeArc<T>> {
    /// The arc's [`cancels_reserved`](TakeArc::cancels_reserved).
    pub fn cancels_reserved(self) -> Self {
        ListOf {
            arc: self.arc.cancels_reserved(),
            count: self.count,
        }
    }
}

/// `cancels_reserved` on the arcs that do not take, each refused when the
/// program compiles (`CancelsOnTake` has no implementor). Here so that the
/// refusal says why, where a missing method would say nothing.
macro_rules! no_cancels_reserved {
    ($($name:ty),*) => {$(
        #[doc(hidden)]
        impl<T> $name {
            pub fn cancels_reserved(self) -> Self
            where
                Self: CancelsOnTake,
            {
                self
            }
        }
    )*};
}

no_cancels_reserved!(
    ReadArc<T>,
    SurveyArc<T>,
    InhibitorArc<T>,
    ListOf<ReadArc<T>>
);

#[doc(hidden)]
impl<T> ListOf<ReadArc<T>> {
    pub fn reaching<P>(self, _ports: P) -> Self
    where
        Self: ReachOnTake,
    {
        self
    }
}

/// One input position of a transition.
///
/// The name says "arc" because that is what an input almost always is: one
/// of the arcs in this module, reading one place. The other implementor is
/// [`Param<T>`](crate::Param), which reads a value off the net instead,
/// with no place and no node in the diagram, and is here because the tuple
/// of inputs is also the list of the transition function's parameters, and
/// a parameter occupies one of those positions like anything else.
///
/// Sealed: a [named](NamedArc) arc and [`Param<T>`](crate::Param) are the
/// only implementors in this crate, and the bound exists so that a
/// transition's inputs are checked at compile time: an arc in a tuple is
/// named, and an arc without its name is not an input. What each one hands
/// the transition function is the table at the top of this module, plus `T`
/// for a `Param<T>`. The one implementor outside it is the wiring that
/// `#[derive(Inputs)]` generates, a struct of inputs that wires several
/// arcs in one position and hands the transition function the struct it was
/// derived from; the derive reaches the engine half through a hidden
/// module, which is the seal's one opening. The engine half (how an input
/// describes itself to the builder and how its argument is taken out) is
/// `ArcSealed`, so that this trait carries nothing a place arc and a
/// parameter cannot both answer.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not an input arc",
    label = "not an input arc",
    note = "an input in a tuple is an arc with its name, the last of its chain: \
            `TakeArc::new(p).named(\"order\")`, and so for `ResetArc`, `ReadArc` and \
            `SurveyArc`; `Param::<T>::named(..)` and `AskFiring` are the inputs that read no \
            place",
    note = "a struct of such inputs, bound to a transition function's struct by field name, is the \
            `...Arcs` struct that `#[derive(Inputs)]` generates for it"
)]
pub trait InputArc: ArcSealed {}

/// An input that can fill a field of type `V` in a struct of inputs: the
/// bound on every field of the wiring `#[derive(Inputs)]` generates.
///
/// A transition function may take its inputs as one struct with a field per
/// input, bound to the net **by name**: the struct names no place and no
/// kind of arc, so that one library function serves nets that read its
/// inputs in different ways, and each net wires every field to any input
/// whose argument is that field's type. This trait is "whose argument is
/// that field's type", one impl per arc, as in the table at the top of this
/// module:
///
/// | input | reads |
/// |---|---|
/// | [`TakeArc<T>`] | [`Lent<'a, T>`](Lent), for any `'a` |
/// | [`ResetArc<T>`], [`TakeArc::list_of`] | `Vec<Lent<'a, T>>`, for any `'a` |
/// | [`Param<T>`](crate::Param) | `T` |
/// | [`ReadArc<T>`] | `&'a T`, for any `'a`: `&'a Net` for a whole subnet |
/// | [`SurveyArc<T>`], [`ReadArc::list_of`] | `Vec<&'a T>`, for any `'a` |
///
/// An [`InhibitorArc`] reads nothing and fills no field: it is added on
/// the transition, beside the wiring.
///
/// A field of type `Lent<'a, T>` holds a loan of a token taken for one
/// call, and a field of type `&'a T` or `Vec<&'a T>` borrows the tokens a
/// read arc lends, which stay in their place; the struct then has the
/// lifetime `'a`, and the transition function takes it as `Inputs<'_>`.
///
/// In a wiring the field names its arc, so an arc there has no name of its
/// own: `TakeArc::new(orders)`, never `.named(..)`. Only an arc without a
/// name reads a field, so a named one is refused when the program
/// compiles.
///
/// ```
/// use petritype::{Inputs, Launch, Lent, NetBuilder, Param, SurveyArc, TakeArc};
///
/// // The library side: no place and no arc in sight.
/// #[derive(Inputs)]
/// struct Pricing<'a> {
///     order: Lent<'a, u32>,
///     promos: Vec<&'a u32>,
///     rate: u32,
/// }
///
/// fn price(p: Pricing<'_>) -> (u32,) {
///     (*p.order * p.rate - p.promos.iter().copied().sum::<u32>(),)
/// }
///
/// // The net side: each field wired to an input that reads its type.
/// let mut b = NetBuilder::new();
/// let orders = b.place::<u32>("Orders");
/// let promos = b.place::<u32>("Promos");
/// let priced = b.place::<u32>("Priced");
/// b.param("rate", 3_u32);
/// b.seed(orders, [10]);
/// b.seed(promos, [1, 2]);
/// b.transition(
///     "Price",
///     (PricingArcs {
///         order: TakeArc::new(orders),
///         promos: SurveyArc::new(promos),
///         rate: Param::named("rate"),
///     },),
///     (priced.named("priced"),),
///     price,
/// );
/// let mut net = b.build()?;
/// net.fire_with(None, Launch::WAIT)?;
/// let (token, _) = net.tokens(priced.id()).next().unwrap();
/// assert_eq!(net.token::<u32>(priced.id(), token), Some(&27));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot fill a field of type `{V}`",
    label = "this input does not read `{V}`",
    note = "each input reads one shape: `Lent<T>` from `TakeArc`; `Vec<Lent<T>>` from `ResetArc` \
            or `TakeArc::list_of`; `T` from `Param::<T>::named(..)`; `&T` from `ReadArc`; \
            `Vec<&T>` from `SurveyArc` or `ReadArc::list_of`; `FiringInfo` from `AskFiring`; an \
            `InhibitorArc` reads nothing and is added on the transition",
    note = "in a wiring the field names its arc, so the arc has no name of its own: \
            `TakeArc::new(p)`, without `.named(..)`"
)]
pub trait Reads<V>: ArcSealed {}

/// The token a take arc took, lent from its firing, leaving
/// [`ErasedInput::Extracted`] behind.
///
/// The panics cannot happen: the engine builds the variant from the arc's
/// own kind, and the token's type was fixed by the `PlaceRef<T>` inside the
/// arc. (The runtime type check in
/// [`NetError::TypeMismatch`](crate::NetError::TypeMismatch) is for the
/// erased outside-the-net route, not for this one.)
pub(crate) fn taken_token<'a, T: Send + Sync + 'static>(
    input: &mut ErasedInput<'a>,
) -> Lent<'a, T> {
    match std::mem::replace(input, ErasedInput::Extracted) {
        ErasedInput::Taken(taken) => lend_taken(taken),
        other => panic!("expected one taken token for this arc, got {other:?}"),
    }
}

/// Every token a [`ResetArc`] or a take arc with a [list](ListOf) took,
/// oldest first, lent from their firing, leaving [`ErasedInput::Extracted`]
/// behind. The panic cannot happen, as in [`taken_token`].
pub(crate) fn taken_tokens<'a, T: Send + Sync + 'static>(
    input: &mut ErasedInput<'a>,
) -> Vec<Lent<'a, T>> {
    match std::mem::replace(input, ErasedInput::Extracted) {
        ErasedInput::TakenMany(taken) => taken.into_iter().map(lend_taken).collect(),
        other => panic!("expected every taken token for this arc, got {other:?}"),
    }
}

/// One taken token as its loan: a share of a token its place keeps too.
fn lend_taken<T: Send + Sync + 'static>(taken: TakenToken<'_>) -> Lent<'_, T> {
    let value = (**taken.value)
        .downcast_ref::<T>()
        .expect("an input arc's token has the type of its place");
    Lent::new(value, taken.ticket, taken.carried)
}

/// The value a parameter's input cloned, leaving [`ErasedInput::Extracted`]
/// behind. The panics cannot happen, as in [`taken_token`].
pub(crate) fn owned_token<T: Send + Sync + 'static>(input: &mut ErasedInput<'_>) -> T {
    match std::mem::replace(input, ErasedInput::Extracted) {
        ErasedInput::Token(token) => into_value::<T>(token),
        other => panic!("expected the parameter's value, got {other:?}"),
    }
}

/// The token a read arc lends, as `&T`. The `expect`s cannot fire, as in
/// [`taken_token`].
pub(crate) fn lent_token<'a, T: 'static>(input: &mut ErasedInput<'a>) -> &'a T {
    match std::mem::replace(input, ErasedInput::Extracted) {
        ErasedInput::Lent(token) => (**token)
            .downcast_ref::<T>()
            .expect("an input arc's token has the type of its place"),
        other => panic!("expected a lent token for this arc, got {other:?}"),
    }
}

/// Every token a [`SurveyArc`] or a read arc with a [list](ListOf) lends,
/// oldest first, as `&T`s. The `expect`s cannot fire, as in
/// [`taken_token`].
pub(crate) fn lent_tokens<'a, T: 'static>(input: &mut ErasedInput<'a>) -> Vec<&'a T> {
    let tokens = match std::mem::replace(input, ErasedInput::Extracted) {
        ErasedInput::LentMany(tokens) => tokens,
        other => panic!("expected every token lent for this arc, got {other:?}"),
    };
    tokens
        .into_iter()
        .map(|token| {
            (**token)
                .downcast_ref::<T>()
                .expect("an input arc's token has the type of its place")
        })
        .collect()
}

/// The number of a limit in the kind of an arc of every token, `none` where
/// it is a net parameter, read once the net has them all.
fn as_declared<N>(limit: &BindingBound, number: impl Fn(u32) -> N, none: N) -> N {
    match limit {
        BindingBound::Number(limit) => number(*limit),
        BindingBound::Parameter(_) => none,
    }
}

/// The spec of an arc, written once: its place and net, its kind, a clone
/// of its filter and of its reach, and no name yet, which
/// [`NamedArc`] or the field of a wiring gives it.
fn spec(
    place: impl PlaceHandleSealed,
    kind: ArcKind,
    filter: &Option<Filter>,
    (reaches, cancels_reserved): (&[Reach], bool),
) -> InputSpec {
    let (place, net) = place.handle();
    InputSpec::Arc {
        name: String::new(),
        place,
        kind,
        net,
        filter: filter.clone(),
        reaches: reaches.to_vec(),
        cancels_reserved,
        at_least: match kind.count {
            Count::All { at_least, .. } => Some(BindingBound::Number(at_least)),
            Count::One | Count::Number(_) => None,
        },
        at_most: None,
    }
}

impl<T: Send + Sync + 'static> ArcSealed for TakeArc<T> {
    type Arg<'a> = Lent<'a, T>;

    fn extract<'a>(inputs: &mut ErasedCursor<'a, '_>) -> Lent<'a, T> {
        taken_token::<T>(inputs.next())
    }

    fn describe(&self, out: &mut Vec<InputSpec>) {
        let kind = ArcKind {
            does: Does::Take,
            count: Count::One,
        };
        out.push(spec(
            self.place,
            kind,
            &self.filter,
            (&self.reaches, self.cancels_reserved),
        ));
    }
}

impl<T: Send + Sync + 'static> ArcSealed for ResetArc<T> {
    type Arg<'a> = Vec<Lent<'a, T>>;

    fn extract<'a>(inputs: &mut ErasedCursor<'a, '_>) -> Vec<Lent<'a, T>> {
        taken_tokens::<T>(inputs.next())
    }

    fn describe(&self, out: &mut Vec<InputSpec>) {
        let kind = ArcKind {
            does: Does::Take,
            count: Count::All {
                at_least: as_declared(&self.at_least, |least| least, 0),
                at_most: (self.at_most.as_ref()).and_then(|most| as_declared(most, Some, None)),
            },
        };
        let mut described = spec(
            self.place,
            kind,
            &self.filter,
            (&self.reaches, self.cancels_reserved),
        );
        if let InputSpec::Arc {
            at_least, at_most, ..
        } = &mut described
        {
            *at_least = Some(self.at_least.clone());
            at_most.clone_from(&self.at_most);
        }
        out.push(described);
    }
}

/// Lends the token from the firing's share, while it stays in its place: no
/// `Clone` bound, and the transition function cannot change the token.
impl<T: Send + Sync + 'static, P: Readable<Read = T>> ArcSealed for ReadArc<T, P> {
    type Arg<'a> = &'a T;

    fn extract<'a>(inputs: &mut ErasedCursor<'a, '_>) -> &'a T {
        lent_token::<T>(inputs.next())
    }

    fn describe(&self, out: &mut Vec<InputSpec>) {
        let kind = ArcKind {
            does: Does::Read,
            count: Count::One,
        };
        out.push(spec(self.place, kind, &self.filter, (&[], false)));
    }
}

impl<T: Send + Sync + 'static> ArcSealed for SurveyArc<T> {
    type Arg<'a> = Vec<&'a T>;

    fn extract<'a>(inputs: &mut ErasedCursor<'a, '_>) -> Vec<&'a T> {
        lent_tokens::<T>(inputs.next())
    }

    fn describe(&self, out: &mut Vec<InputSpec>) {
        let kind = ArcKind {
            does: Does::Read,
            count: Count::All {
                at_least: self.at_least,
                at_most: None,
            },
        };
        out.push(spec(self.place, kind, &self.filter, (&[], false)));
    }
}

/// Describes an arc that declares a list as its arc, with its number.
fn describe_list<A: ArcSealed>(arc: &A, count: u32, out: &mut Vec<InputSpec>) {
    let from = out.len();
    arc.describe(out);
    for spec in &mut out[from..] {
        if let InputSpec::Arc { kind, .. } = spec {
            kind.count = Count::Number(count);
        }
    }
}

/// Takes its tokens as a take arc takes its one, and hands them over as a
/// list, oldest first.
impl<T: Send + Sync + 'static> ArcSealed for ListOf<TakeArc<T>> {
    type Arg<'a> = Vec<Lent<'a, T>>;

    fn extract<'a>(inputs: &mut ErasedCursor<'a, '_>) -> Vec<Lent<'a, T>> {
        taken_tokens::<T>(inputs.next())
    }

    fn describe(&self, out: &mut Vec<InputSpec>) {
        describe_list(&self.arc, self.count, out);
    }
}

/// Lends its tokens as a survey arc lends its, oldest first.
impl<T: Send + Sync + 'static> ArcSealed for ListOf<ReadArc<T>> {
    type Arg<'a> = Vec<&'a T>;

    fn extract<'a>(inputs: &mut ErasedCursor<'a, '_>) -> Vec<&'a T> {
        lent_tokens::<T>(inputs.next())
    }

    fn describe(&self, out: &mut Vec<InputSpec>) {
        describe_list(&self.arc, self.count, out);
    }
}

/// Reads as its arc does, and describes itself as its arc with its name.
impl<A: ArcSealed> ArcSealed for NamedArc<A> {
    type Arg<'a> = A::Arg<'a>;

    fn extract<'a>(inputs: &mut ErasedCursor<'a, '_>) -> A::Arg<'a> {
        A::extract(inputs)
    }

    fn describe(&self, out: &mut Vec<InputSpec>) {
        let from = out.len();
        self.arc.describe(out);
        for spec in &mut out[from..] {
            if let InputSpec::Arc { name, .. } = spec {
                name.clone_from(&self.name);
            }
        }
    }
}

/// Only an arc with its name is an input of a tuple: a [`NamedArc`] is
/// made by the arcs' `named`, so `A` is always an arc.
impl<A: ArcSealed> InputArc for NamedArc<A> {}

// What each arc hands an async function, owned: a `Loan` for a token
// taken, a `ReadLoan` for one read, and a list of either where the arc
// hands a function on a thread a list. The panics cannot happen, as in
// `taken_token`: the engine builds the variant from the arc's own kind.

/// The token a take arc took, as an owned loan.
fn loaned<T>(input: OwnedInput) -> Loan<T> {
    match input {
        OwnedInput::Taken(taken) => Loan::new(taken.value, taken.ticket, taken.loaned),
        other => panic!("expected one taken token for this arc, got {other:?}"),
    }
}

/// Every token a reset arc or a take of a list took, oldest first, as owned
/// loans.
fn loaned_all<T>(input: OwnedInput) -> Vec<Loan<T>> {
    match input {
        OwnedInput::TakenMany(taken) => taken
            .into_iter()
            .map(|taken| Loan::new(taken.value, taken.ticket, taken.loaned))
            .collect(),
        other => panic!("expected every taken token for this arc, got {other:?}"),
    }
}

/// The token a read arc reads, as an owned loan.
fn read_loaned<T>(input: OwnedInput) -> ReadLoan<T> {
    match input {
        OwnedInput::Lent(token) => ReadLoan::new(token.value, token.loaned),
        other => panic!("expected a lent token for this arc, got {other:?}"),
    }
}

/// Every token a survey arc or a read of a list reads, oldest first, as
/// owned loans.
fn read_loaned_all<T>(input: OwnedInput) -> Vec<ReadLoan<T>> {
    match input {
        OwnedInput::LentMany(tokens) => tokens
            .into_iter()
            .map(|token| ReadLoan::new(token.value, token.loaned))
            .collect(),
        other => panic!("expected every token lent for this arc, got {other:?}"),
    }
}

/// The value a parameter's input cloned, or the function's firing, owned.
pub(crate) fn owned_value<T: Send + Sync + 'static>(input: OwnedInput) -> T {
    match input {
        OwnedInput::Token(token) => into_value::<T>(token),
        other => panic!("expected an owned value, got {other:?}"),
    }
}

impl<T: Send + Sync + 'static> AsyncArcSealed for TakeArc<T> {
    type Owned = Loan<T>;

    fn extract_owned(inputs: &mut OwnedCursor<'_>) -> Loan<T> {
        loaned(inputs.take())
    }
}

impl<T: Send + Sync + 'static> AsyncArcSealed for ResetArc<T> {
    type Owned = Vec<Loan<T>>;

    fn extract_owned(inputs: &mut OwnedCursor<'_>) -> Vec<Loan<T>> {
        loaned_all(inputs.take())
    }
}

impl<T: Send + Sync + 'static, P: Readable<Read = T>> AsyncArcSealed for ReadArc<T, P> {
    type Owned = ReadLoan<T>;

    fn extract_owned(inputs: &mut OwnedCursor<'_>) -> ReadLoan<T> {
        read_loaned(inputs.take())
    }
}

impl<T: Send + Sync + 'static> AsyncArcSealed for SurveyArc<T> {
    type Owned = Vec<ReadLoan<T>>;

    fn extract_owned(inputs: &mut OwnedCursor<'_>) -> Vec<ReadLoan<T>> {
        read_loaned_all(inputs.take())
    }
}

impl<T: Send + Sync + 'static> AsyncArcSealed for ListOf<TakeArc<T>> {
    type Owned = Vec<Loan<T>>;

    fn extract_owned(inputs: &mut OwnedCursor<'_>) -> Vec<Loan<T>> {
        loaned_all(inputs.take())
    }
}

impl<T: Send + Sync + 'static> AsyncArcSealed for ListOf<ReadArc<T>> {
    type Owned = Vec<ReadLoan<T>>;

    fn extract_owned(inputs: &mut OwnedCursor<'_>) -> Vec<ReadLoan<T>> {
        read_loaned_all(inputs.take())
    }
}

impl<A: AsyncArcSealed> AsyncArcSealed for NamedArc<A> {
    type Owned = A::Owned;

    fn extract_owned(inputs: &mut OwnedCursor<'_>) -> A::Owned {
        A::extract_owned(inputs)
    }
}

// What each arc reads, for a field of a struct of inputs: the public
// `Reads` and its engine half `Extract`, one pair per arc, with the bounds
// of the arc's `ArcSealed` impl. Written out rather than generated, so
// that a wrong arc's error shows the impl it was measured against.

/// Whatever the lifetime: the field's is the struct's, and the engine
/// fills the struct at the cursor's.
impl<T: Send + Sync + 'static> Reads<Lent<'_, T>> for TakeArc<T> {}

impl<'a, T: Send + Sync + 'static> Extract<'a, Lent<'a, T>> for TakeArc<T> {
    fn extract(inputs: &mut ErasedCursor<'a, '_>) -> Lent<'a, T> {
        <Self as ArcSealed>::extract(inputs)
    }
}

/// Whatever the lifetime, as for a take arc.
impl<T: Send + Sync + 'static> Reads<Vec<Lent<'_, T>>> for ResetArc<T> {}

impl<'a, T: Send + Sync + 'static> Extract<'a, Vec<Lent<'a, T>>> for ResetArc<T> {
    fn extract(inputs: &mut ErasedCursor<'a, '_>) -> Vec<Lent<'a, T>> {
        <Self as ArcSealed>::extract(inputs)
    }
}

/// Whatever the lifetime: the field's is the struct's, and the engine
/// fills the struct at the cursor's.
impl<T: Send + Sync + 'static, P: Readable<Read = T>> Reads<&T> for ReadArc<T, P> {}

impl<'a, T: Send + Sync + 'static, P: Readable<Read = T>> Extract<'a, &'a T> for ReadArc<T, P> {
    fn extract(inputs: &mut ErasedCursor<'a, '_>) -> &'a T {
        <Self as ArcSealed>::extract(inputs)
    }
}

/// Whatever the lifetime, as for a read arc.
impl<T: Send + Sync + 'static> Reads<Vec<&T>> for SurveyArc<T> {}

impl<'a, T: Send + Sync + 'static> Extract<'a, Vec<&'a T>> for SurveyArc<T> {
    fn extract(inputs: &mut ErasedCursor<'a, '_>) -> Vec<&'a T> {
        <Self as ArcSealed>::extract(inputs)
    }
}

/// Whatever the lifetime, as for a take arc.
impl<T: Send + Sync + 'static> Reads<Vec<Lent<'_, T>>> for ListOf<TakeArc<T>> {}

impl<'a, T: Send + Sync + 'static> Extract<'a, Vec<Lent<'a, T>>> for ListOf<TakeArc<T>> {
    fn extract(inputs: &mut ErasedCursor<'a, '_>) -> Vec<Lent<'a, T>> {
        <Self as ArcSealed>::extract(inputs)
    }
}

/// Whatever the lifetime, as for a read arc.
impl<T: Send + Sync + 'static> Reads<Vec<&T>> for ListOf<ReadArc<T>> {}

impl<'a, T: Send + Sync + 'static> Extract<'a, Vec<&'a T>> for ListOf<ReadArc<T>> {
    fn extract(inputs: &mut ErasedCursor<'a, '_>) -> Vec<&'a T> {
        <Self as ArcSealed>::extract(inputs)
    }
}

/// A tuple of input arcs, `()` to sixteen of them.
///
/// This is the type of the `inputs` argument of
/// [`NetBuilder::transition`](crate::NetBuilder::transition). A single arc
/// still goes in a tuple, as in `(TakeArc::new(inbox).named("n"),)`, because the
/// tuple is what carries the arity, and a [`Param<T>`](crate::Param) may
/// stand anywhere in it: the tuple is the transition function's parameter
/// list, in order. So may a struct of arcs that `#[derive(Inputs)]`
/// generated, which is one position however many arcs it wires.
///
/// A lone struct of arcs goes in a tuple too, `(PricingArcs { .. },)`,
/// like a lone arc. Accepting either alone would take a blanket impl for
/// any [`InputArc`] beside the tuples', and with two impls in reach of
/// every input tuple the compiler stops saying which input is wrong: a
/// place handle in the tuple would be reported as "not a tuple", and a
/// transition function that returns the wrong number of outputs as a
/// mismatch of its parameters.
#[diagnostic::on_unimplemented(
    message = "a transition's inputs must be a tuple of input arcs",
    label = "not a tuple of input arcs",
    note = "write `(TakeArc::new(p).named(\"order\"), ReadArc::new(q).named(\"limit\"))`, or \
            `()` for a transition with no inputs; a single input needs the trailing comma: \
            `(TakeArc::new(p).named(\"order\"),)`",
    note = "a struct of arcs that `#[derive(Inputs)]` generated is one input like any other, \
            so it goes in the tuple too: `(PricingArcs {{ .. }},)`"
)]
pub trait InputArcs: ArcTupleSealed {}

/// The tuple is read by reference: each arc's name, filter and reach are
/// cloned into its spec. Each position appends as many specs as it wires
/// arcs, so the list is flat whatever the positions are.
macro_rules! impl_arcs {
    ($(($t:ident, $r:ident, $i:tt)),*) => {
        impl<$($t: InputArc,)*> ArcTupleSealed for ($($t,)*) {
            #[allow(unused_variables, non_snake_case)]
            fn describe(&self, out: &mut Vec<InputSpec>) {
                let ($($t,)*) = self;
                $(ArcSealed::describe($t, out);)*
            }
        }

        impl<$($t: InputArc,)*> InputArcs for ($($t,)*) {}
    };
}

for_each_arity!(impl_arcs);

// The hand-written `Clone`s and `Debug`s keep the `T: Clone` and
// `T: Debug` bounds off the arcs, as on [`PlaceRef`] itself.

impl<T> Clone for TakeArc<T> {
    fn clone(&self) -> Self {
        TakeArc {
            place: self.place,
            filter: self.filter.clone(),
            reaches: self.reaches.clone(),
            cancels_reserved: self.cancels_reserved,
        }
    }
}

impl<T> fmt::Debug for TakeArc<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TakeArc")
            .field("place", &self.place)
            .field("filter", &self.filter)
            .field("reaches", &self.reaches)
            .field("cancels_reserved", &self.cancels_reserved)
            .finish()
    }
}

impl<T> Clone for ResetArc<T> {
    fn clone(&self) -> Self {
        ResetArc {
            place: self.place,
            filter: self.filter.clone(),
            at_least: self.at_least.clone(),
            at_most: self.at_most.clone(),
            reaches: self.reaches.clone(),
            cancels_reserved: self.cancels_reserved,
        }
    }
}

impl<T> fmt::Debug for ResetArc<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResetArc")
            .field("place", &self.place)
            .field("filter", &self.filter)
            .field("at_least", &self.at_least)
            .field("at_most", &self.at_most)
            .field("reaches", &self.reaches)
            .field("cancels_reserved", &self.cancels_reserved)
            .finish()
    }
}

impl<T, P: Copy> Clone for ReadArc<T, P> {
    fn clone(&self) -> Self {
        ReadArc {
            place: self.place,
            filter: self.filter.clone(),
            reads: PhantomData,
        }
    }
}

impl<T, P: fmt::Debug> fmt::Debug for ReadArc<T, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReadArc")
            .field("place", &self.place)
            .field("filter", &self.filter)
            .finish()
    }
}

impl<T> Clone for SurveyArc<T> {
    fn clone(&self) -> Self {
        SurveyArc {
            place: self.place,
            filter: self.filter.clone(),
            at_least: self.at_least,
        }
    }
}

impl<T> fmt::Debug for SurveyArc<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SurveyArc")
            .field("place", &self.place)
            .field("filter", &self.filter)
            .field("at_least", &self.at_least)
            .finish()
    }
}

impl<T> Clone for InhibitorArc<T> {
    fn clone(&self) -> Self {
        InhibitorArc {
            place: self.place,
            filter: self.filter.clone(),
            count: self.count,
        }
    }
}

impl<T> fmt::Debug for InhibitorArc<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InhibitorArc")
            .field("place", &self.place)
            .field("filter", &self.filter)
            .field("count", &self.count)
            .finish()
    }
}

impl<A: Clone> Clone for ListOf<A> {
    fn clone(&self) -> Self {
        ListOf {
            arc: self.arc.clone(),
            count: self.count,
        }
    }
}

impl<A: fmt::Debug> fmt::Debug for ListOf<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ListOf")
            .field("arc", &self.arc)
            .field("count", &self.count)
            .finish()
    }
}

impl<A: Clone> Clone for NamedArc<A> {
    fn clone(&self) -> Self {
        NamedArc {
            name: self.name.clone(),
            arc: self.arc.clone(),
        }
    }
}

impl<A: fmt::Debug> fmt::Debug for NamedArc<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NamedArc")
            .field("name", &self.name)
            .field("arc", &self.arc)
            .finish()
    }
}

impl<T, Name: Clone> Clone for OutputArc<T, Name> {
    fn clone(&self) -> Self {
        OutputArc {
            name: self.name.clone(),
            place: self.place,
            declared: self.declared.clone(),
        }
    }
}

impl<T, Name: fmt::Debug> fmt::Debug for OutputArc<T, Name> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OutputArc")
            .field("name", &self.name)
            .field("place", &self.place)
            .field("declared", &self.declared)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{Family, NetId};
    use std::rc::Rc;

    #[test]
    fn arcs_do_not_depend_on_t() {
        fn assert_arc<H: Clone + Send + Sync + fmt::Debug>() {}

        // `Rc<u32>` is neither `Send` nor `Sync`, and an arc of it is
        // both.
        assert_arc::<TakeArc<Rc<u32>>>();
        assert_arc::<ResetArc<Rc<u32>>>();
        assert_arc::<ReadArc<Rc<u32>>>();
        assert_arc::<SurveyArc<Rc<u32>>>();
        assert_arc::<OutputArc<Rc<u32>>>();
        assert_arc::<OutputArc<Rc<u32>, ()>>();
        assert_arc::<OutputArcRef<Rc<u32>>>();
    }

    /// A handle names its arc by name and place, with its net, and two
    /// handles of one arc are equal however each was taken.
    #[test]
    fn an_output_arc_s_handle_names_it_by_name_and_place() {
        let red = PlaceRef::<u32>::new(Family(NetId(4)), PlaceId(2));
        let blue = PlaceRef::<u32>::new(Family(NetId(4)), PlaceId(3));
        let arc = red.named("red").at_most(1);
        let handle = arc.arc_ref();
        assert_eq!(handle.name(), "red");
        assert_eq!(handle.place(), red);
        assert_eq!(
            handle,
            arc.clone().count(2).arc_ref(),
            "what it declares is no part of it"
        );
        assert_eq!(handle.clone(), handle);
        assert_ne!(handle, red.named("crimson").arc_ref());
        assert_ne!(handle, blue.named("red").arc_ref());
        let elsewhere = PlaceRef::<u32>::new(Family(NetId(5)), PlaceId(2));
        assert_ne!(handle, elsewhere.named("red").arc_ref());
        assert_eq!(
            format!("{handle:?}"),
            "OutputArcRef(\"red\", PlaceId(2), NetId(4), \"u32\")"
        );
    }

    /// Every kind an arc can declare in this version, in the order of the
    /// table on [`ArcKind`].
    const ALL: [ArcKind; 12] = [
        ArcKind {
            does: Does::Take,
            count: Count::One,
        },
        ArcKind {
            does: Does::Take,
            count: Count::Number(1),
        },
        ArcKind {
            does: Does::Take,
            count: Count::All {
                at_least: 1,
                at_most: None,
            },
        },
        ArcKind {
            does: Does::Take,
            count: Count::All {
                at_least: 0,
                at_most: None,
            },
        },
        ArcKind {
            does: Does::Read,
            count: Count::One,
        },
        ArcKind {
            does: Does::Read,
            count: Count::Number(1),
        },
        ArcKind {
            does: Does::Read,
            count: Count::All {
                at_least: 0,
                at_most: None,
            },
        },
        ArcKind {
            does: Does::Read,
            count: Count::All {
                at_least: 1,
                at_most: None,
            },
        },
        ArcKind {
            does: Does::Take,
            count: Count::Number(3),
        },
        ArcKind {
            does: Does::Read,
            count: Count::Number(2),
        },
        ArcKind {
            does: Does::Inhibit,
            count: Count::Number(1),
        },
        ArcKind {
            does: Does::Inhibit,
            count: Count::Number(2),
        },
    ];

    /// The written forms of the kinds a predicate holds for, in [`ALL`]'s
    /// order, with a least, a list and an inhibitor arc's count above 1
    /// shown.
    fn kinds(predicate: fn(ArcKind) -> bool) -> Vec<String> {
        ALL.into_iter()
            .filter(|&kind| predicate(kind))
            .map(|kind| match kind.count {
                Count::All { at_least, .. } => format!("{} {at_least}", kind.written()),
                Count::One => kind.written().to_owned(),
                Count::Number(1) if kind.inhibits() => kind.written().to_owned(),
                Count::Number(count) if kind.inhibits() => {
                    format!("{} count {count}", kind.written())
                }
                Count::Number(count) => format!("{} list_of {count}", kind.written()),
            })
            .collect()
    }

    #[test]
    fn only_the_taking_arcs_consume() {
        assert_eq!(
            kinds(ArcKind::consumes),
            [
                "TakeArc",
                "TakeArc list_of 1",
                "ResetArc 1",
                "ResetArc 0",
                "TakeArc list_of 3"
            ]
        );
        assert_eq!(
            kinds(ArcKind::always_consumes),
            [
                "TakeArc",
                "TakeArc list_of 1",
                "ResetArc 1",
                "TakeArc list_of 3"
            ]
        );
        assert_eq!(kinds(ArcKind::takes_every), ["ResetArc 1", "ResetArc 0"]);
        assert_eq!(
            kinds(ArcKind::inhibits),
            ["InhibitorArc", "InhibitorArc count 2"]
        );
    }

    /// An arc that declares a list hands one, a list of 1 included: only
    /// the arcs that declare none give one token.
    #[test]
    fn the_read_arcs_lend() {
        assert_eq!(
            kinds(|kind| kind.does == Does::Read),
            [
                "ReadArc",
                "ReadArc list_of 1",
                "SurveyArc 0",
                "SurveyArc 1",
                "ReadArc list_of 2"
            ]
        );
        assert_eq!(kinds(ArcKind::gives_one), ["TakeArc", "ReadArc"]);
    }

    /// An arc of every token with no least accepts an empty place, and a
    /// least holds its transition back: the presence rule follows the
    /// count, whatever the arc does with its tokens. An inhibitor arc never
    /// needs a token.
    #[test]
    fn an_arc_of_every_token_with_no_least_alone_accepts_an_empty_place() {
        assert_eq!(
            kinds(|kind| !kind.requires_presence()),
            [
                "ResetArc 0",
                "SurveyArc 0",
                "InhibitorArc",
                "InhibitorArc count 2"
            ]
        );
    }

    #[test]
    fn a_tuple_of_arcs_describes_itself_in_order_with_names() {
        let net = NetId(3);
        let a = PlaceRef::<u32>::new(Family(net), PlaceId(0));
        let b = PlaceRef::<String>::new(Family(net), PlaceId(1));
        let mut out = Vec::new();
        ArcTupleSealed::describe(
            &(
                TakeArc::new(a).named("n"),
                ReadArc::new(b).named("s"),
                ReadArc::new(a).named("r"),
                ResetArc::new(a).at_least(1).reaching(["Port"]).named("all"),
                SurveyArc::new(b).named("every"),
                TakeArc::new(a).list_of(1).named("one"),
                ReadArc::new(b).list_of(1).named("glance"),
                TakeArc::new(a).list_of(2).reaching(["Port"]).named("pair"),
            ),
            &mut out,
        );
        let arc = |name: &str, place, does, count, reaches: &[&str]| InputSpec::Arc {
            name: name.to_owned(),
            place: PlaceId(place),
            kind: ArcKind { does, count },
            net,
            filter: None,
            reaches: reaches.iter().map(|&port| Reach::from(port)).collect(),
            cancels_reserved: false,
            at_least: match count {
                Count::All { at_least, .. } => Some(BindingBound::Number(at_least)),
                _ => None,
            },
            at_most: None,
        };
        assert_eq!(
            out,
            [
                arc("n", 0, Does::Take, Count::One, &[]),
                arc("s", 1, Does::Read, Count::One, &[]),
                arc("r", 0, Does::Read, Count::One, &[]),
                arc(
                    "all",
                    0,
                    Does::Take,
                    Count::All {
                        at_least: 1,
                        at_most: None
                    },
                    &["Port"]
                ),
                arc(
                    "every",
                    1,
                    Does::Read,
                    Count::All {
                        at_least: 0,
                        at_most: None
                    },
                    &[]
                ),
                arc("one", 0, Does::Take, Count::Number(1), &[]),
                arc("glance", 1, Does::Read, Count::Number(1), &[]),
                arc("pair", 0, Does::Take, Count::Number(2), &["Port"]),
            ]
        );
    }

    /// An arc with a filter describes itself with it, cloned out of the
    /// tuple, which stays usable.
    #[test]
    fn an_arc_describes_itself_with_its_filter() {
        let net = NetId(5);
        let a = PlaceRef::<u32>::new(Family(net), PlaceId(0));
        let b = PlaceRef::<u32>::new(Family(net), PlaceId(1));
        let birds = Filter::equal("class", "Bird");
        let any = Filter::present("class");
        let inputs = (
            TakeArc::new(a).filter(birds.clone()).named("bird"),
            ReadArc::new(b).filter(any.clone()).named("any"),
        );
        let mut out = Vec::new();
        ArcTupleSealed::describe(&inputs, &mut out);
        assert_eq!(
            out,
            [
                InputSpec::Arc {
                    name: "bird".to_owned(),
                    place: PlaceId(0),
                    kind: ArcKind {
                        does: Does::Take,
                        count: Count::One
                    },
                    net,
                    filter: Some(birds),
                    reaches: Vec::new(),
                    cancels_reserved: false,
                    at_least: None,
                    at_most: None,
                },
                InputSpec::Arc {
                    name: "any".to_owned(),
                    place: PlaceId(1),
                    kind: ArcKind {
                        does: Does::Read,
                        count: Count::One
                    },
                    net,
                    filter: Some(any),
                    reaches: Vec::new(),
                    cancels_reserved: false,
                    at_least: None,
                    at_most: None,
                },
            ]
        );
        assert_eq!(inputs.0.arc.place, a, "the tuple is only read");
    }

    /// A tuple may mix the two kinds of input, and it describes them in the
    /// order they were written, which is the order the transition
    /// function's parameters are in.
    #[test]
    fn a_tuple_may_mix_arcs_and_parameters() {
        #[derive(Clone)]
        struct Config;

        let net = NetId(4);
        let a = PlaceRef::<u32>::new(Family(net), PlaceId(0));
        let mut out = Vec::new();
        ArcTupleSealed::describe(
            &(
                crate::Param::<Config>::named("config"),
                TakeArc::new(a).named("n"),
            ),
            &mut out,
        );
        assert!(matches!(out[0], InputSpec::Param { .. }));
        assert!(matches!(
            &out[1],
            InputSpec::Arc {
                kind: ArcKind {
                    does: Does::Take,
                    ..
                },
                name,
                ..
            } if name == "n"
        ));
    }
}
