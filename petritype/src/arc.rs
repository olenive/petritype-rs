//! Arcs: what each input arc declares, what it hands the body, and the
//! output arc, a place with its name.
//!
//! An input arc declares three things: what it does with tokens (take them,
//! read them, or count them to hold its transition back), how many (a
//! number, the literature's arc weight, or all of them, with how many must
//! be present), and which (any token, or those a [`Filter`] accepts). Five
//! names cover it, each made from its place with `new`, given the rest by
//! chainable methods, and named last with `named`:
//!
//! | arc | does | how many | body parameter | needs tokens present |
//! |---|---|---|---|---|
//! | [`TakeArc<T>`] | takes, lent | 1 | [`Lent<T>`](Lent) | one its filter accepts |
//! | [`TakeArc::count`] | takes, lent | `n` above 1 | `Vec<Lent<T>>`, oldest first | `n` its filter accepts |
//! | [`ResetArc<T>`] | takes, lent | all its filter accepts | `Vec<Lent<T>>`, oldest first | its [least](ResetArc::at_least), 0 unless declared |
//! | [`ReadArc<T>`] | reads, lent where it lies | 1 | `&T` | one its filter accepts |
//! | [`ReadArc::count`] | reads, lent where they lie | `n` above 1 | `Vec<&T>`, oldest first | `n` its filter accepts |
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
//!         TakeArc::new(orders).count(2).named("orders"),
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
//! hands the body nothing, so it is in neither: it is added on the
//! transition with
//! [`TransitionBuilder::inhibitor`](crate::TransitionBuilder::inhibitor),
//! and comes after the body's inputs among the transition's input arcs. An
//! **output arc** is a place with its name, [`PlaceRef::named`], an
//! [`OutputArc`], and a bare place in a struct of outputs, which its field
//! names.
//!
//! A reset or a survey arc with a [least](ResetArc::at_least) holds its
//! transition back until its place has that many tokens its filter
//! accepts; with none it takes or reads whatever there is, nothing
//! included, so that a place a transition only needs to empty, or to look
//! at, when something is there costs no second transition guarded on the
//! place being empty ([`ArcKind::requires_presence`]).
//!
//! A transition may take from one place through two or more take arcs,
//! each with tokens of its own (since 0.4.0): it is enabled only while the
//! place holds enough for every arc, and the arcs choose in declaration
//! order, each the oldest tokens no arc before it chose. An inhibitor arc
//! may share a place with any other arc of its transition, since it takes
//! nothing. Every other arc beside another arc on its place is a
//! [`BuildError::ArcCannotSharePlace`](crate::BuildError::ArcCannotSharePlace).
//!
//! A read arc lends the body tokens that stay in their place, from a share
//! its firing holds until it lands: any number of
//! firings may read one token at once, and an arc that takes passes over it
//! meanwhile for the oldest free token. A token is
//! changed by taking it and putting a new one back, or worked on where it
//! stands by passing it on to its own place, where it keeps its id and its
//! position ([`Lent::pass_on`]).
//!
//! One more kind of input is not an arc at all: [`Param<T>`](crate::Param)
//! reads a value off the net rather than out of a place (DESIGN §10). It
//! implements the same [`InputArc`] trait, because that trait is really "one
//! input position of a transition", and it is the only implementor that names
//! no place.

use std::any::TypeId;
use std::fmt;

use crate::arity::for_each_arity;
use crate::erased::TakenToken;
use crate::erased::{ErasedCursor, ErasedInput};
use crate::filter::{Filter, FilterOverAll};
use crate::ids::{NetId, PlaceId, PlaceRef, TransitionId};
use crate::lent::Lent;
use crate::place::into_value;
use crate::sealed::{
    ArcSealed, ArcTupleSealed, CountOnTakeOrRead, FilterAllOnAll, NameWrittenLast, ReachOnTake,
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
    /// Lends its tokens to the body where they lie, to look at:
    /// [`ReadArc`] and [`SurveyArc`].
    Read,
    /// Hands the body nothing, and enables its transition only while its
    /// place holds fewer than its count of tokens its filter accepts:
    /// [`InhibitorArc`].
    Inhibit,
}

/// How many tokens an input arc takes or reads: the `count` of
/// [`ArcKind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Count {
    /// A number of tokens, the literature's arc weight: [`TakeArc`] and
    /// [`ReadArc`], 1 unless declared with [`TakeArc::count`] or
    /// [`ReadArc::count`]. For an [`InhibitorArc`], the number of tokens
    /// that holds its transition back, 1 unless declared with
    /// [`InhibitorArc::count`].
    Number(u32),
    /// Every token the place holds that the arc's filter accepts, of which
    /// at least `at_least` must be there: [`ResetArc`] and [`SurveyArc`].
    All {
        /// How many such tokens must be present: 0 unless declared with
        /// [`ResetArc::at_least`] or [`SurveyArc::at_least`].
        at_least: u32,
    },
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
/// | [`TakeArc`], and with [`count`](TakeArc::count) | [`Take`](Does::Take) | [`Number`](Count::Number) |
/// | [`ResetArc`] | [`Take`](Does::Take) | [`All`](Count::All) |
/// | [`ReadArc`], and with [`count`](ReadArc::count) | [`Read`](Does::Read) | [`Number`](Count::Number) |
/// | [`SurveyArc`] | [`Read`](Does::Read) | [`All`](Count::All) |
/// | [`InhibitorArc`] | [`Inhibit`](Does::Inhibit) | [`Number`](Count::Number) |
///
/// With the `serde` feature it is `Serialize` (never `Deserialize`) as the
/// fields of a definition's arc, for logs and tests: `{"does": "take",
/// "count": 1}`, or for every token `{"does": "take", "count": "all",
/// "at_least": 1}`, and for an inhibitor arc `{"does": "inhibit", "count":
/// 1}`.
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
        match self.count {
            Count::Number(count) => {
                let mut kind = serializer.serialize_struct("ArcKind", 2)?;
                kind.serialize_field("does", &self.does)?;
                kind.serialize_field("count", &count)?;
                kind.end()
            }
            Count::All { at_least } => {
                let mut kind = serializer.serialize_struct("ArcKind", 3)?;
                kind.serialize_field("does", &self.does)?;
                kind.serialize_field("count", "all")?;
                kind.serialize_field("at_least", &at_least)?;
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
            (_, Count::Number(_)) => true,
            (_, Count::All { at_least }) => at_least > 0,
        }
    }

    /// Whether this is an [`InhibitorArc`], which hands the body nothing
    /// and takes no part in choosing tokens.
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

    /// Whether this arc takes a number of tokens of its own, which is what
    /// lets it read a place that another input arc of its transition reads:
    /// a [`TakeArc`], with a [count](TakeArc::count) or not (since 0.4.0,
    /// DESIGN §4.4).
    pub(crate) fn takes_a_number(self) -> bool {
        self.does == Does::Take && matches!(self.count, Count::Number(_))
    }

    /// Whether this arc gives its body one token rather than a list or
    /// nothing, which is what a key can be read from: an arc of one token,
    /// whatever it does with it.
    pub(crate) fn gives_one(self) -> bool {
        self.does != Does::Inhibit && self.count == Count::Number(1)
    }

    /// Whether this arc takes every token of its place that its filter
    /// accepts: a [`ResetArc`]. Its transition cannot launch while any
    /// token it would take is being read or has a firing in flight inside
    /// it; while it waits for such a token's nets, a step, an unnamed fire
    /// or a run holds them still: they launch nothing new until it has had
    /// its turn.
    pub(crate) fn takes_every(self) -> bool {
        self.does == Does::Take && matches!(self.count, Count::All { .. })
    }

    /// The arc as an author writes it, for a message: `ResetArc` for a
    /// reset arc.
    pub(crate) fn written(self) -> &'static str {
        match (self.does, self.count) {
            (Does::Take, Count::Number(_)) => "TakeArc",
            (Does::Take, Count::All { .. }) => "ResetArc",
            (Does::Read, Count::Number(_)) => "ReadArc",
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
/// tuple order beside them so that the body's arguments can be rebuilt in it.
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
        /// The ports of its tokens' nets the arc says its body reaches
        /// ([`reaching`](TakeArc::reaching)); empty for an arc that names
        /// none.
        reaches: Vec<String>,
        /// Whether its count was declared, by [`TakeArc::count`] or
        /// [`ReadArc::count`]: what tells a count of 1, refused at build,
        /// from the arc without one.
        weighted: bool,
    },
    /// A [`Param<T>`](crate::Param): no place, no net, just the name and
    /// the type of the parameter whose value the body is handed a clone of.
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
    /// [`AskFiring`](crate::AskFiring): the body's own firing, no place
    /// and no parameter.
    Firing,
}

/// What one output arc is, as the outputs describe themselves to the
/// builder: the place, the net its handle carried, and the arc's name.
///
/// Nameable only inside the crate, as [`InputSpec`] is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputSpec {
    /// The place written to.
    pub(crate) place: PlaceId,
    /// The net the place handle belongs to.
    pub(crate) net: NetId,
    /// The arc's name, unique among its transition's outputs.
    pub(crate) name: String,
}

impl OutputSpec {
    /// The spec of an output arc on this place, named `name`.
    pub(crate) fn new<T>(place: PlaceRef<T>, name: String) -> OutputSpec {
        OutputSpec {
            place: place.id(),
            net: place.net(),
            name,
        }
    }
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
/// output arc its name and its ends alone. A body gives its result per
/// output arc, by that name; a tuple's positions and a wiring struct's
/// fields are the arcs in the order they are listed.
///
/// With the `serde` feature it is `Serialize` (never `Deserialize`) in the
/// core's id form, for logs and tests, tagged by direction under `"arc"`,
/// with the kind's fields beside the others:
/// `{"arc":"input","name":"order","place":0,"transition":1,"does":"take","count":1}`
/// and `{"arc":"output","name":"invoice","transition":1,"place":2}`;
/// an arc with a filter carries it, `{"arc":"input",..,"filter":
/// {"function":"equal","key":"class","value":"Bird"}}`, and no other arc
/// has the field. Shapes keyed by name, for a wire protocol, live outside
/// this crate.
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
        /// The ports of its tokens' nets that the arc says its body
        /// reaches, as declared with [`reaching`](TakeArc::reaching) (since
        /// 2026-11-23); empty for an arc that names none, and with `serde`
        /// then not written. A drawing writes them on the arc, and the body
        /// writes an encapsulated net it is handed at these ports alone (since
        /// 2026-11-28).
        #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
        reaches: Vec<String>,
    },
    /// transition → place.
    Output {
        /// The arc's name, unique among its transition's outputs: what the
        /// body gives its result for.
        name: String,
        /// The transition writing.
        transition: TransitionId,
        /// The place written to.
        place: PlaceId,
    },
}

/// Takes a number of tokens from a place, oldest first; the body parameter
/// is `T`. An **arc**, in the literature's word.
///
/// Made from its place with [`new`](TakeArc::new) and named last with
/// [`named`](TakeArc::named); [`filter`](TakeArc::filter) has it
/// take the oldest token a [`Filter`] accepts, wherever it stands, and
/// leave every other token where it is, with its id;
/// [`reaching`](TakeArc::reaching) names the ports of its tokens' nets its
/// body writes.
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
/// only while the place holds two (since 0.4.0). With filters, each takes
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
/// assert!(!net.is_enabled(dance), "two ladies, no gentleman");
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
/// The body is lent the token ([`Lent`]), which the engine keeps: if the
/// firing fails, the token is back where it was in its place, with its id.
pub struct TakeArc<T> {
    place: PlaceRef<T>,
    filter: Option<Filter>,
    reaches: Vec<String>,
}

/// Takes every token of a place, oldest first, or every token its
/// [`filter`](ResetArc::filter) accepts; the body parameter is `Vec<T>`. A
/// **reset arc**, in the literature's word.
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
/// Firing takes the tokens as a take arc does, and lends them to the body:
/// the firing's [`Launched`](crate::Event::Launched) names
/// each of them, which may be none from this place, and a firing that fails
/// has them back where they were, with their ids.
/// With no least it does not count as consuming for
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
///         (passed.named("passed"),),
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
    at_least: u32,
    reaches: Vec<String>,
}

/// Lends the body a number of tokens of a place to look at, where they lie;
/// the body parameter is `&T` (since 2026-11-23). A **read arc**.
///
/// Nothing moves, nothing is copied, and no event is emitted for the token,
/// which keeps its id and its place; the firing's `consumed` does not name
/// it. The transition is [enabled](crate::Net::enabled) only while the
/// place holds a token, one its [`filter`](ReadArc::filter) accepts if it
/// has one. No `Clone` is asked of `T`, so a read arc works on a place
/// declared with [`place_no_clone`](crate::NetBuilder::place_no_clone) and
/// on a place of net-carrying tokens
/// ([`place_nested`](crate::NetBuilder::place_nested)). The firing holds a
/// share of the token until it lands, and the body is lent it from there,
/// so the body runs off the net like any other. The token is *being read*
/// meanwhile: it stays in its place, other firings may read it too, and
/// nothing changes it, takes it or runs the nets it carries until every
/// reader has landed. An arc that takes passes over it for the oldest free
/// token, and a transition that fits only tokens being read is enabled and
/// cannot launch until one is free.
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
///     (ok.named("ok"),),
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
pub struct ReadArc<T> {
    place: PlaceRef<T>,
    filter: Option<Filter>,
}

/// Lends the body every token of a place to look at, oldest first, zero or
/// more, or every token its [`filter`](SurveyArc::filter) accepts; the body
/// parameter is `Vec<&T>`, possibly empty. A **survey arc**.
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
///     (priced.named("priced"), discounts.named("applied")),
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
/// It hands the body nothing, holds nothing and takes nothing, so it is no
/// parameter of the body and no input of a tuple or a wiring: it is added
/// on the transition with
/// [`TransitionBuilder::inhibitor`](crate::TransitionBuilder::inhibitor),
/// named last like every arc, and stands after the body's inputs among the
/// transition's input arcs. It counts every token in its place, a token
/// another arc of the same firing is about to take included, as the
/// marking stands before the firing; a token a firing in flight took is
/// out of its place and is not counted.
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
/// assert!(!net.is_enabled(routine), "an urgent order waits");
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

/// A take or a read arc with a weight above 1, made by [`TakeArc::count`]
/// (the body parameter is `Vec<T>`) or [`ReadArc::count`] (`Vec<&T>`): the
/// arc is given that many tokens, the oldest its filter accepts, oldest
/// first, and its transition is enabled only while that many are there.
///
/// The number is a value, so it may come from data; 0 and 1 are refused
/// when the net is built, 1 since one token needs no count
/// ([`BuildError::InvalidCount`](crate::BuildError::InvalidCount)). Two
/// take arcs on one place, weighted or not, each take the oldest tokens no
/// arc declared before them chose. A weighted read holds its tokens as a
/// read arc holds its one.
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
///         (TakeArc::new(radicals).count(2).named("pair"),),
///         (molecules.named("molecule"),),
///         |pair: Vec<Lent<u32>>| (*pair[0] * 10 + *pair[1],),
///     )
///     .id();
/// let mut net = b.build()?;
/// assert_eq!(net.fire_with(None, Launch::WAIT)?.map(|f| f.transition()), Some(bond));
/// assert!(!net.is_enabled(bond), "one radical left");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct Weighted<A> {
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

    pub fn at_least(self, _at_least: u32) -> Self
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

    pub fn reaching<P>(self, _ports: P) -> Self
    where
        Self: NameWrittenLast,
    {
        self
    }
}

impl<A> NamedArc<A> {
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
    ($($name:ident<$t:ident>),*) => {$(
        impl<$t> $name<$t> {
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
    ReadArc<T>,
    SurveyArc<T>,
    InhibitorArc<T>,
    Weighted<A>
);

/// A place with its name: an output arc, [`PlaceRef::named`].
///
/// A transition's outputs are a tuple of these, in the order of the elements
/// the body returns: `(invoices.named("invoice"),)`. The name is unique
/// among the transition's outputs.
pub struct OutputArc<T> {
    name: String,
    place: PlaceRef<T>,
}

impl<T> PlaceRef<T> {
    /// This place as an output arc with this name, for a transition's
    /// outputs: `(invoices.named("invoice"),)`.
    pub fn named(self, name: impl Into<String>) -> OutputArc<T> {
        OutputArc {
            name: name.into(),
            place: self,
        }
    }
}

impl<T> OutputArc<T> {
    /// The arc's name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The place it writes to.
    pub fn place(&self) -> PlaceRef<T> {
        self.place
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
        }
    }

    /// Takes the oldest token `filter` accepts, wherever it stands. A
    /// second call replaces the first.
    pub fn filter(mut self, filter: Filter) -> Self {
        self.filter = Some(filter);
        self
    }

    /// Takes `count` tokens, the oldest its filter accepts, and hands them
    /// to the body as `Vec<T>`, oldest first: the arc weight. The
    /// transition is enabled only while that many are there. A count of 0
    /// or 1 is refused when the net is built
    /// ([`BuildError::InvalidCount`](crate::BuildError::InvalidCount)):
    /// one token needs no count. See [`Weighted`].
    pub fn count(self, count: u32) -> Weighted<Self> {
        Weighted { arc: self, count }
    }
}

impl<T> ResetArc<T> {
    /// A reset arc that takes every token of `place`, nothing included.
    pub fn new(place: PlaceRef<T>) -> Self {
        ResetArc {
            place,
            filter: None,
            at_least: 0,
            reaches: Vec::new(),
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
    /// [least](ResetArc::at_least) counts what it returns, and the body is
    /// handed them oldest first, whatever order they were returned in.
    /// Every other token stays where it is. A second call replaces the
    /// first, a [`filter`](ResetArc::filter) included.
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
    ///     (crane.named("lifted"),),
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

    /// Holds the transition back until the place holds at least `at_least`
    /// tokens the arc would take; 0 unless declared. A second call replaces
    /// the first.
    pub fn at_least(mut self, at_least: u32) -> Self {
        self.at_least = at_least;
        self
    }
}

impl<T> ReadArc<T> {
    /// A read arc that lends the oldest token of `place`.
    pub fn new(place: PlaceRef<T>) -> Self {
        ReadArc {
            place,
            filter: None,
        }
    }

    /// Lends the oldest token `filter` accepts. A second call replaces the
    /// first.
    pub fn filter(mut self, filter: Filter) -> Self {
        self.filter = Some(filter);
        self
    }

    /// Lends `count` tokens, the oldest its filter accepts, to the body as
    /// `Vec<&T>`, oldest first: the arc weight. The transition is enabled
    /// only while that many are there. A count of 0 or 1 is refused when
    /// the net is built
    /// ([`BuildError::InvalidCount`](crate::BuildError::InvalidCount)):
    /// one token needs no count. See [`Weighted`].
    pub fn count(self, count: u32) -> Weighted<Self> {
        Weighted { arc: self, count }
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
    /// body is handed them oldest first. A second call replaces the first,
    /// a [`filter`](SurveyArc::filter) included.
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
        spec(self.place, kind, &self.filter, &[])
    }
}

/// The chainable methods of a weighted arc, the arc's own: the order they
/// are written in is free, as for the arc itself.
macro_rules! weighted {
    ($($name:ident),*) => {$(
        impl<T> Weighted<$name<T>> {
            /// The arc's [`filter`]($name::filter): its tokens are the
            /// oldest the filter accepts. A second call replaces the first.
            pub fn filter(self, filter: Filter) -> Self {
                Weighted {
                    arc: self.arc.filter(filter),
                    count: self.count,
                }
            }

            /// The arc weight again: a second call replaces the first.
            pub fn count(self, count: u32) -> Self {
                Weighted { count, ..self }
            }
        }
    )*};
}

weighted!(TakeArc, ReadArc);

impl<T> Weighted<TakeArc<T>> {
    /// The arc's [`reaching`](TakeArc::reaching): the ports of its tokens'
    /// nets the body reaches. A second call replaces the first.
    pub fn reaching<S: Into<String>>(self, ports: impl IntoIterator<Item = S>) -> Self {
        Weighted {
            arc: self.arc.reaching(ports),
            count: self.count,
        }
    }
}

/// `count` on the arcs that have none, each refused when the program
/// compiles (`CountOnTakeOrRead` has no implementor). Here so that the
/// refusal says so, where a missing method would be read as an iterator's.
macro_rules! no_count {
    ($($name:ident<$t:ident>),*) => {$(
        #[doc(hidden)]
        impl<$t> $name<$t> {
            pub fn count(self, _count: u32) -> Self
            where
                Self: CountOnTakeOrRead,
            {
                self
            }
        }
    )*};
}

no_count!(ResetArc<T>, SurveyArc<T>);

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

no_filter_all!(TakeArc<T>, ReadArc<T>, InhibitorArc<T>, Weighted<A>);

/// `reaching`, one inherent method per arc that takes, so that it reads as
/// part of the arc it names:
/// `TakeArc::new(fields).reaching(["Orders In"]).named("field")`.
macro_rules! reaching {
    ($($name:ident),*) => {$(
        impl<T> $name<T> {
            /// Names the ports of its tokens' nets the body reaches (since
            /// 2026-11-23), for an arc on a place whose tokens carry nets
            /// ([`place_nested`](crate::NetBuilder::place_nested)), where
            /// its body goes inside them. Only an arc that takes has a
            /// reach: a body that reads a token only reads its net.
            ///
            /// The names are carried on [`ArcInfo::Input`] and on the wire
            /// as `reaches`, and a drawing writes them on the arc. The arc
            /// takes exactly as it would without them. Since
            /// 2026-11-28 a body is held to them: it writes an encapsulated
            /// net the arc hands it only at the ports the arc names, and an
            /// arc that names none lets it write no port
            /// ([`EncapsulatedRefusal::Undeclared`](crate::EncapsulatedRefusal::Undeclared));
            /// a net declared exposed takes its writes anywhere. The names
            /// are an upper bound: naming a port the body never writes, or
            /// one the net lacks, is no error, and a place that is no port
            /// stays encapsulated whatever the arc names. They name ports of
            /// the nets the arc hands over, never of a net inside one
            /// ([`EncapsulatedRefusal::Deeper`](crate::EncapsulatedRefusal::Deeper)).
            /// An arc on a place that holds no nets may not name any
            /// ([`BuildError::ReachIntoNoNets`](crate::BuildError::ReachIntoNoNets)).
            /// A second call replaces the first.
            pub fn reaching<S: Into<String>>(
                mut self,
                ports: impl IntoIterator<Item = S>,
            ) -> Self {
                self.reaches = ports.into_iter().map(Into::into).collect();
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

#[doc(hidden)]
impl<T> Weighted<ReadArc<T>> {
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
/// of inputs is also the list of the body's parameters, and a parameter
/// occupies one of those positions like anything else.
///
/// Sealed: a [named](NamedArc) arc and [`Param<T>`](crate::Param) are the
/// only implementors in this crate, and the bound exists so that a
/// transition's inputs are checked at compile time: an arc in a tuple is
/// named, and an arc without its name is not an input. What each one hands the body is the
/// table at the top of this module, plus `T` for a `Param<T>`. The one
/// implementor outside it is the wiring that `#[derive(Inputs)]` generates,
/// a struct of inputs that wires several arcs in one position and hands
/// the body the struct it was derived from; the derive reaches the engine
/// half through a hidden module, which is the seal's one opening. The
/// engine half (how an input describes itself to the builder and how its
/// argument is taken out) is `ArcSealed`, so that this trait carries
/// nothing a place arc and a parameter cannot both answer.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not an input arc",
    label = "not an input arc",
    note = "an input in a tuple is an arc with its name, the last of its chain: \
            `TakeArc::new(p).named(\"order\")`, and so for `ResetArc`, `ReadArc` and \
            `SurveyArc`; `Param::<T>::named(..)` and `AskFiring` are the inputs that read no \
            place",
    note = "a struct of such inputs, bound to a body's struct by field name, is the \
            `...Arcs` struct that `#[derive(Inputs)]` generates for it"
)]
pub trait InputArc: ArcSealed {}

/// An input that can fill a field of type `V` in a struct of inputs: the
/// bound on every field of the wiring `#[derive(Inputs)]` generates.
///
/// A body may take its inputs as one struct with a field per input, bound
/// to the net **by name**: the struct names no place and no kind of arc,
/// so that one library function serves nets that read its inputs in
/// different ways, and each net wires every field to any input whose
/// argument is that field's type. This trait is "whose argument is that
/// field's type", one impl per arc, as in the table at the top of this
/// module:
///
/// | input | reads |
/// |---|---|
/// | [`TakeArc<T>`] | [`Lent<'a, T>`](Lent), for any `'a` |
/// | [`ResetArc<T>`], [`TakeArc::count`] | `Vec<Lent<'a, T>>`, for any `'a` |
/// | [`Param<T>`](crate::Param) | `T` |
/// | [`ReadArc<T>`] | `&'a T`, for any `'a` |
/// | [`SurveyArc<T>`], [`ReadArc::count`] | `Vec<&'a T>`, for any `'a` |
///
/// An [`InhibitorArc`] reads nothing and fills no field: it is added on
/// the transition, beside the wiring.
///
/// A field of type `Lent<'a, T>` holds a loan of a token taken for one
/// call, and a field of type `&'a T` or `Vec<&'a T>` borrows the tokens a
/// read arc lends, which stay in their place; the struct then has the
/// lifetime `'a`, and the body takes it as `Inputs<'_>`.
///
/// In a wiring the field names its arc, so an arc there has no name of its
/// own: `TakeArc::new(orders)`, never `.named(..)`. Only an arc without a
/// name reads a field, so a named one is refused when the program
/// compiles.
///
/// ```
/// use petritype::{Inputs, Launch, Lent, NetBuilder, Param, SurveyArc, TakeArc};
///
/// #[derive(Debug, Clone)]
/// struct Rate(u32);
///
/// // The library side: no place and no arc in sight.
/// #[derive(Inputs)]
/// struct Pricing<'a> {
///     order: Lent<'a, u32>,
///     promos: Vec<&'a u32>,
///     rate: Rate,
/// }
///
/// fn price(p: Pricing<'_>) -> (u32,) {
///     (*p.order * p.rate.0 - p.promos.iter().copied().sum::<u32>(),)
/// }
///
/// // The net side: each field wired to an input that reads its type.
/// let mut b = NetBuilder::new();
/// let orders = b.place::<u32>("Orders");
/// let promos = b.place::<u32>("Promos");
/// let priced = b.place::<u32>("Priced");
/// b.param("rate", Rate(3));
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
            or `TakeArc::count`; `T` from `Param::<T>::named(..)`; `&T` from `ReadArc`; `Vec<&T>` \
            from `SurveyArc` or `ReadArc::count`; `FiringInfo` from `AskFiring`; an `InhibitorArc` \
            reads nothing and is added on the transition",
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

/// Every token a [`ResetArc`] or a weighted take took, oldest first, lent
/// from their firing, leaving [`ErasedInput::Extracted`] behind. The panics
/// cannot happen, as in [`taken_token`].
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

/// Every token a [`SurveyArc`] lends, oldest first, as `&T`s. The
/// `expect`s cannot fire, as in [`taken_token`].
pub(crate) fn lent_tokens<'a, T: 'static>(input: &mut ErasedInput<'a>) -> Vec<&'a T> {
    match std::mem::replace(input, ErasedInput::Extracted) {
        ErasedInput::LentMany(tokens) => tokens
            .into_iter()
            .map(|token| {
                (**token)
                    .downcast_ref::<T>()
                    .expect("an input arc's token has the type of its place")
            })
            .collect(),
        other => panic!("expected every token lent for this arc, got {other:?}"),
    }
}

/// The spec of an arc, written once: its place and net, its kind, a clone
/// of its filter and of its reach, and no name yet, which
/// [`NamedArc`] or the field of a wiring gives it.
fn spec<T>(
    place: PlaceRef<T>,
    kind: ArcKind,
    filter: &Option<Filter>,
    reaches: &[String],
) -> InputSpec {
    InputSpec::Arc {
        name: String::new(),
        place: place.id(),
        kind,
        net: place.net(),
        filter: filter.clone(),
        reaches: reaches.to_vec(),
        weighted: false,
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
            count: Count::Number(1),
        };
        out.push(spec(self.place, kind, &self.filter, &self.reaches));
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
                at_least: self.at_least,
            },
        };
        out.push(spec(self.place, kind, &self.filter, &self.reaches));
    }
}

/// Lends the token from the firing's share, while it stays in its place: no
/// `Clone` bound, and the body cannot change the token.
impl<T: Send + Sync + 'static> ArcSealed for ReadArc<T> {
    type Arg<'a> = &'a T;

    fn extract<'a>(inputs: &mut ErasedCursor<'a, '_>) -> &'a T {
        lent_token::<T>(inputs.next())
    }

    fn describe(&self, out: &mut Vec<InputSpec>) {
        let kind = ArcKind {
            does: Does::Read,
            count: Count::Number(1),
        };
        out.push(spec(self.place, kind, &self.filter, &[]));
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
            },
        };
        out.push(spec(self.place, kind, &self.filter, &[]));
    }
}

/// Describes a weighted arc as its arc, with its count.
fn describe_weighted<A: ArcSealed>(arc: &A, count: u32, out: &mut Vec<InputSpec>) {
    let from = out.len();
    arc.describe(out);
    for spec in &mut out[from..] {
        if let InputSpec::Arc { kind, weighted, .. } = spec {
            kind.count = Count::Number(count);
            *weighted = true;
        }
    }
}

/// Takes its tokens as a take arc takes its one, and hands them over as a
/// list, oldest first.
impl<T: Send + Sync + 'static> ArcSealed for Weighted<TakeArc<T>> {
    type Arg<'a> = Vec<Lent<'a, T>>;

    fn extract<'a>(inputs: &mut ErasedCursor<'a, '_>) -> Vec<Lent<'a, T>> {
        taken_tokens::<T>(inputs.next())
    }

    fn describe(&self, out: &mut Vec<InputSpec>) {
        describe_weighted(&self.arc, self.count, out);
    }
}

/// Lends its tokens as a survey arc lends its, oldest first.
impl<T: Send + Sync + 'static> ArcSealed for Weighted<ReadArc<T>> {
    type Arg<'a> = Vec<&'a T>;

    fn extract<'a>(inputs: &mut ErasedCursor<'a, '_>) -> Vec<&'a T> {
        lent_tokens::<T>(inputs.next())
    }

    fn describe(&self, out: &mut Vec<InputSpec>) {
        describe_weighted(&self.arc, self.count, out);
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
impl<T: Send + Sync + 'static> Reads<&T> for ReadArc<T> {}

impl<'a, T: Send + Sync + 'static> Extract<'a, &'a T> for ReadArc<T> {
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
impl<T: Send + Sync + 'static> Reads<Vec<Lent<'_, T>>> for Weighted<TakeArc<T>> {}

impl<'a, T: Send + Sync + 'static> Extract<'a, Vec<Lent<'a, T>>> for Weighted<TakeArc<T>> {
    fn extract(inputs: &mut ErasedCursor<'a, '_>) -> Vec<Lent<'a, T>> {
        <Self as ArcSealed>::extract(inputs)
    }
}

/// Whatever the lifetime, as for a read arc.
impl<T: Send + Sync + 'static> Reads<Vec<&T>> for Weighted<ReadArc<T>> {}

impl<'a, T: Send + Sync + 'static> Extract<'a, Vec<&'a T>> for Weighted<ReadArc<T>> {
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
/// stand anywhere in it: the tuple is the body's parameter list, in order.
/// So may a struct of arcs that `#[derive(Inputs)]` generated, which is one
/// position however many arcs it wires.
///
/// A lone struct of arcs goes in a tuple too, `(PricingArcs { .. },)`,
/// like a lone arc. Accepting either alone would take a blanket impl for
/// any [`InputArc`] beside the tuples', and with two impls in reach of
/// every input tuple the compiler stops saying which input is wrong: a
/// place handle in the tuple would be reported as "not a tuple", and a
/// body that returns the wrong number of outputs as a mismatch of its
/// parameters.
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
        }
    }
}

impl<T> fmt::Debug for TakeArc<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TakeArc")
            .field("place", &self.place)
            .field("filter", &self.filter)
            .field("reaches", &self.reaches)
            .finish()
    }
}

impl<T> Clone for ResetArc<T> {
    fn clone(&self) -> Self {
        ResetArc {
            place: self.place,
            filter: self.filter.clone(),
            at_least: self.at_least,
            reaches: self.reaches.clone(),
        }
    }
}

impl<T> fmt::Debug for ResetArc<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResetArc")
            .field("place", &self.place)
            .field("filter", &self.filter)
            .field("at_least", &self.at_least)
            .field("reaches", &self.reaches)
            .finish()
    }
}

impl<T> Clone for ReadArc<T> {
    fn clone(&self) -> Self {
        ReadArc {
            place: self.place,
            filter: self.filter.clone(),
        }
    }
}

impl<T> fmt::Debug for ReadArc<T> {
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

impl<A: Clone> Clone for Weighted<A> {
    fn clone(&self) -> Self {
        Weighted {
            arc: self.arc.clone(),
            count: self.count,
        }
    }
}

impl<A: fmt::Debug> fmt::Debug for Weighted<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Weighted")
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

impl<T> Clone for OutputArc<T> {
    fn clone(&self) -> Self {
        OutputArc {
            name: self.name.clone(),
            place: self.place,
        }
    }
}

impl<T> fmt::Debug for OutputArc<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OutputArc")
            .field("name", &self.name)
            .field("place", &self.place)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::NetId;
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
    }

    /// Every kind an arc can declare in this version, in the order of the
    /// table on [`ArcKind`].
    const ALL: [ArcKind; 10] = [
        ArcKind {
            does: Does::Take,
            count: Count::Number(1),
        },
        ArcKind {
            does: Does::Take,
            count: Count::All { at_least: 1 },
        },
        ArcKind {
            does: Does::Take,
            count: Count::All { at_least: 0 },
        },
        ArcKind {
            does: Does::Read,
            count: Count::Number(1),
        },
        ArcKind {
            does: Does::Read,
            count: Count::All { at_least: 0 },
        },
        ArcKind {
            does: Does::Read,
            count: Count::All { at_least: 1 },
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
    /// order, with a least and a count above 1 shown.
    fn kinds(predicate: fn(ArcKind) -> bool) -> Vec<String> {
        ALL.into_iter()
            .filter(|&kind| predicate(kind))
            .map(|kind| match kind.count {
                Count::All { at_least } => format!("{} {at_least}", kind.written()),
                Count::Number(1) => kind.written().to_owned(),
                Count::Number(count) => format!("{} count {count}", kind.written()),
            })
            .collect()
    }

    #[test]
    fn only_the_taking_arcs_consume() {
        assert_eq!(
            kinds(ArcKind::consumes),
            ["TakeArc", "ResetArc 1", "ResetArc 0", "TakeArc count 3"]
        );
        assert_eq!(
            kinds(ArcKind::always_consumes),
            ["TakeArc", "ResetArc 1", "TakeArc count 3"]
        );
        assert_eq!(kinds(ArcKind::takes_every), ["ResetArc 1", "ResetArc 0"]);
        assert_eq!(
            kinds(ArcKind::takes_a_number),
            ["TakeArc", "TakeArc count 3"]
        );
        assert_eq!(
            kinds(ArcKind::inhibits),
            ["InhibitorArc", "InhibitorArc count 2"]
        );
    }

    #[test]
    fn the_read_arcs_lend() {
        assert_eq!(
            kinds(|kind| kind.does == Does::Read),
            ["ReadArc", "SurveyArc 0", "SurveyArc 1", "ReadArc count 2"]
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
        let a = PlaceRef::<u32>::new(net, PlaceId(0));
        let b = PlaceRef::<String>::new(net, PlaceId(1));
        let mut out = Vec::new();
        ArcTupleSealed::describe(
            &(
                TakeArc::new(a).named("n"),
                ReadArc::new(b).named("s"),
                ReadArc::new(a).named("r"),
                ResetArc::new(a).at_least(1).reaching(["Port"]).named("all"),
                SurveyArc::new(b).named("every"),
            ),
            &mut out,
        );
        let arc = |name: &str, place, does, count, reaches: &[&str]| InputSpec::Arc {
            name: name.to_owned(),
            place: PlaceId(place),
            kind: ArcKind { does, count },
            net,
            filter: None,
            reaches: reaches.iter().map(|&port| port.to_owned()).collect(),
            weighted: false,
        };
        assert_eq!(
            out,
            [
                arc("n", 0, Does::Take, Count::Number(1), &[]),
                arc("s", 1, Does::Read, Count::Number(1), &[]),
                arc("r", 0, Does::Read, Count::Number(1), &[]),
                arc("all", 0, Does::Take, Count::All { at_least: 1 }, &["Port"]),
                arc("every", 1, Does::Read, Count::All { at_least: 0 }, &[]),
            ]
        );
    }

    /// An arc with a filter describes itself with it, cloned out of the
    /// tuple, which stays usable.
    #[test]
    fn an_arc_describes_itself_with_its_filter() {
        let net = NetId(5);
        let a = PlaceRef::<u32>::new(net, PlaceId(0));
        let b = PlaceRef::<u32>::new(net, PlaceId(1));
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
                        count: Count::Number(1)
                    },
                    net,
                    filter: Some(birds),
                    reaches: Vec::new(),
                    weighted: false,
                },
                InputSpec::Arc {
                    name: "any".to_owned(),
                    place: PlaceId(1),
                    kind: ArcKind {
                        does: Does::Read,
                        count: Count::Number(1)
                    },
                    net,
                    filter: Some(any),
                    reaches: Vec::new(),
                    weighted: false,
                },
            ]
        );
        assert_eq!(inputs.0.arc.place, a, "the tuple is only read");
    }

    /// A tuple may mix the two kinds of input, and it describes them in the
    /// order they were written, which is the order the body's parameters
    /// are in.
    #[test]
    fn a_tuple_may_mix_arcs_and_parameters() {
        #[derive(Clone)]
        struct Config;

        let net = NetId(4);
        let a = PlaceRef::<u32>::new(net, PlaceId(0));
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
