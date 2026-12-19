//! The third output form: the author names the output arc each token goes
//! along.
//!
//! The positional form matches a tuple's elements to output arcs by order and
//! the routed form matches payloads to them by type. Both decide everything
//! before the net runs, which is what makes them checkable, and what makes
//! them unable to answer "which of these three *same-typed* arcs does *this*
//! value go along?". That question is what a [`Distribution`] answers: a list
//! of typed `(arc, token)` pairs, built while the body runs, from the data the
//! body produced. An arc is named by its handle, an [`OutputArcRef`], taken
//! from the arc as it is declared.
//!
//! ```
//! use petritype::{Distribution, Launch, Lent, NetBuilder, TakeArc};
//!
//! #[derive(Debug, Clone, PartialEq)]
//! struct Ball { color: String }
//!
//! let mut b = NetBuilder::new();
//! let paint = b.place::<String>("Paint");
//! let red = b.place::<Ball>("Red");
//! let blue = b.place::<Ball>("Blue");
//! let other = b.place::<Ball>("Other");
//! b.seed(paint, [String::from("blue")]);
//!
//! let (to_red, to_blue, to_other) = (
//!     red.named("red").at_most(1),
//!     blue.named("blue").at_most(1),
//!     other.named("other").at_most(1),
//! );
//! let arcs = (to_red.arc_ref(), to_blue.arc_ref(), to_other.arc_ref());
//! b.transition(
//!     "Make a Ball",
//!     (TakeArc::new(paint).named("paint"),),
//!     (to_red, to_blue, to_other),
//!     move |color: Lent<String>| {
//!         // A ball is a new token, made from a copy of the paint's colour.
//!         let ball = Ball { color: (*color).clone() };
//!         let arc = match ball.color.as_str() {
//!             "red" => &arcs.0,
//!             "blue" => &arcs.1,
//!             _ => &arcs.2,
//!         };
//!         Distribution::new().along(arc, ball)
//!     },
//! );
//! let mut net = b.build()?;
//!
//! net.fire_with(None, Launch::WAIT)?;
//! assert_eq!(net.count(blue.id()), 1);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # Keeping the domain function out of it
//!
//! The body above knows which arcs exist, which is exactly what DESIGN §4.5
//! says a domain function should not have to know. The
//! [`output_distribution`](OutputDistribution::output_distribution) method
//! splits the two apart: the body computes the value, an *output distribution
//! function* written beside the net decides where it goes, and the pair of
//! them is what the transition is declared with.
//!
//! ```
//! use petritype::{Distribution, Launch, Lent, NetBuilder, OutputDistribution, TakeArc};
//!
//! # #[derive(Debug, Clone, PartialEq)]
//! # struct Ball { color: String }
//! /// The domain function: no handle in sight, and unchanged when the net is
//! /// rewired.
//! fn make_a_ball(color: &str) -> Ball {
//!     Ball { color: color.to_owned() }
//! }
//!
//! # let mut b = NetBuilder::new();
//! # let paint = b.place::<String>("Paint");
//! # let red = b.place::<Ball>("Red");
//! # let blue = b.place::<Ball>("Blue");
//! # let other = b.place::<Ball>("Other");
//! # b.seed(paint, [String::from("red")]);
//! let (to_red, to_blue, to_other) = (
//!     red.named("red").at_most(1),
//!     blue.named("blue").at_most(1),
//!     other.named("other").at_most(1),
//! );
//! let arcs = (to_red.arc_ref(), to_blue.arc_ref(), to_other.arc_ref());
//! b.transition(
//!     "Make a Ball",
//!     (TakeArc::new(paint).named("paint"),),
//!     (to_red, to_blue, to_other),
//!     (|color: Lent<String>| make_a_ball(&color)).output_distribution(move |ball: Ball| {
//!         let arc = match ball.color.as_str() {
//!             "red" => &arcs.0,
//!             "blue" => &arcs.1,
//!             _ => &arcs.2,
//!         };
//!         Distribution::new().along(arc, ball)
//!     }),
//! );
//! # let mut net = b.build()?;
//! # net.fire_with(None, Launch::WAIT)?;
//! # assert_eq!(net.count(red.id()), 1);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # What is checked, and when
//!
//! That a token fits the arc it is sent along is a compile error, because
//! [`along`](Distribution::along) takes an `OutputArcRef<T>` and a `T`. That
//! the arc is one of *this transition's* output arcs cannot be: the pairs are
//! built from data, so nothing static knows which arcs a firing will name. It
//! is checked by the engine, before any token is written, and a token sent
//! along any other arc fails the whole firing with a [`DistributionError`]
//! (DESIGN §4.5). Nor is it known how many tokens a firing sends along each
//! arc: that is checked as the firing lands, against what each output arc
//! declares ([`OutputArc`](crate::OutputArc)), `at_most(1)` above for an arc
//! a ball may or may not go along.
//!
//! The same gap means there is **no build-time reachability check** for this
//! form: a transition may declare an output arc that no `Distribution` ever
//! names, and the net still builds. The routed form's
//! [`UnreachableOutput`](crate::BuildError::UnreachableOutput) has no
//! counterpart here, so a diagram drawn from the declaration may show an arc
//! this transition never uses.

use std::fmt;

use crate::arc::OutputArcRef;
use crate::body::{IntoOutcome, OutputPlaces, marker};
use crate::erased::{
    ArcAddress, ErasedOutcome, ErasedOutput, OutputTarget, RouteTable, RoutingProblem,
};
use crate::ids::{NetId, PlaceId, TransitionId};
use crate::lent::Out;
use crate::sealed::OutcomeSealed;

/// Tokens sent along output arcs named by their handles: the output form for
/// decisions that only the data can make.
///
/// Built pair by pair and returned from a body or from an
/// [output distribution function](OutputDistribution). Each pair records the
/// arc its handle names and the token with its type erased; the typed handle
/// in [`along`](Distribution::along) is what makes the token fit the arc's
/// place, so the erasure loses nothing that was checkable.
///
/// Anything a `Vec` of pairs allows is allowed, within what each output arc
/// declares: two tokens along an arc that declares two, no tokens at all
/// along arcs that may carry none, the same arc named twice, several arcs
/// into places of the same type, or into one place. Tokens land arc by arc,
/// in the order the output arcs are declared, each arc's in the order they
/// were added.
///
/// ```
/// # use petritype::{Distribution, NetBuilder};
/// # let mut b = NetBuilder::new();
/// # let red = b.place::<u32>("Red");
/// # let blue = b.place::<u32>("Blue");
/// let (red, blue) = (red.named("red").arc_ref(), blue.named("blue").arc_ref());
/// // Chained, by value, when the pairs are known one by one ...
/// let one = Distribution::new().along(&red, 1).along(&blue, 2);
/// assert_eq!(one.len(), 2);
///
/// // ... or pushed, in place, when a loop decides how many there are.
/// let mut many = Distribution::new();
/// for n in 0..3 {
///     many.push(if n % 2 == 0 { &red } else { &blue }, n);
/// }
/// assert_eq!(many.len(), 3);
///
/// // Producing nothing is an ordinary outcome, not a failure.
/// assert!(Distribution::new().is_empty());
/// ```
pub struct Distribution {
    /// One entry per token, in the order added, which is their order within
    /// each arc as they land. The arc's [`NetId`] travels with it because a
    /// handle from another net must be caught rather than misread as an arc
    /// of this one.
    pairs: Vec<(ArcAddress, ErasedOutput)>,
}

impl Distribution {
    /// An empty distribution: the starting point of every chain, and a
    /// perfectly good answer on its own for a firing that produces nothing.
    ///
    /// The one constructor: pairs are added with
    /// [`along`](Distribution::along) or [`push`](Distribution::push), and
    /// there is no second spelling for the same thing.
    pub fn new() -> Self {
        Distribution { pairs: Vec::new() }
    }

    /// Adds one token for one output arc and hands the distribution back, so
    /// that pairs chain: `Distribution::new().along(&red, ball).along(&count,
    /// 1)`. The token is a new one, or one the body was lent and passes on,
    /// `.along(&red, ball.pass_on())`, along an arc that declares
    /// [`passing_on`](crate::OutputArc::passing_on): anything that makes an
    /// [`Out<T>`].
    ///
    /// The handle carries the arc's token type, so a token of the wrong type
    /// does not compile. What the handle cannot carry is whether the arc is
    /// one of the output arcs of the transition being declared (see
    /// [`DistributionError`]).
    pub fn along<T: Send + Sync + 'static>(
        mut self,
        arc: &OutputArcRef<T>,
        token: impl Into<Out<T>>,
    ) -> Self {
        self.push(arc, token);
        self
    }

    /// [`along`](Distribution::along) for a caller that is not chaining: a
    /// loop, a branch that adds a pair sometimes, or a fan-out whose width is
    /// known only at run time.
    pub fn push<T: Send + Sync + 'static>(
        &mut self,
        arc: &OutputArcRef<T>,
        token: impl Into<Out<T>>,
    ) {
        self.pairs
            .push((arc.address().clone(), ErasedOutput::from(token.into())));
    }

    /// How many tokens this distribution will produce. Not how many arcs it
    /// names: two tokens along one arc count as two.
    pub fn len(&self) -> usize {
        self.pairs.len()
    }

    /// Whether this distribution produces no tokens at all.
    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }
}

impl Default for Distribution {
    fn default() -> Self {
        Distribution::new()
    }
}

impl fmt::Debug for Distribution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The tokens are erased, so there is nothing to print of them; what a
        // reader can use is how many there are and the arcs they go along.
        f.debug_struct("Distribution")
            .field("pairs", &self.pairs.len())
            .field("arcs", &Addressed(&self.pairs))
            .finish()
    }
}

/// The arcs of a distribution's pairs, each by its name and place, printed
/// as a list.
struct Addressed<'a>(&'a [(ArcAddress, ErasedOutput)]);

impl fmt::Debug for Addressed<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.0.iter().map(|(arc, _)| (&*arc.name, arc.place)))
            .finish()
    }
}

/// A `Distribution` is an outcome in its own right, under its own marker, so
/// that it never competes with the positional impl (tuples only) or the routed
/// one (never a tuple, and `Distribution` is not
/// [`RoutedOutput`](crate::RoutedOutput)).
impl<Outputs: OutputPlaces> OutcomeSealed<Outputs, marker::Distributed> for Distribution {
    /// Nothing to resolve, and nothing that *could* be resolved: which arcs
    /// a firing names is decided by the data, so the table stays empty and
    /// the check happens when the firing lands instead.
    fn routing() -> Result<RouteTable, RoutingProblem> {
        Ok(RouteTable::empty())
    }

    /// Nothing told: a firing names its arcs from data.
    fn shapes() -> Vec<crate::body::Shape> {
        Vec::new()
    }

    fn into_outcome(self, _routes: &RouteTable) -> ErasedOutcome {
        ErasedOutcome::Ok(
            self.pairs
                .into_iter()
                .map(|(arc, token)| (OutputTarget::Arc(arc), token))
                .collect(),
        )
    }
}

impl<Outputs: OutputPlaces> IntoOutcome<Outputs, marker::Distributed> for Distribution {}

/// Composes an output distribution function after a body, so that the body
/// stays a plain domain function.
///
/// Implemented for every type, without bounds: what may be a body and what may
/// be a distribution function is decided by
/// [`NetBuilder::transition`](crate::NetBuilder::transition), where the arcs
/// and the output arcs are known, and saying it twice would only move the
/// error message further from the mistake.
///
/// It wraps the body, before `transition()` ever sees it, because *`f`'s*
/// return type is what decides the output form. An option on the
/// transition, `b.transition(..).output_distribution(f)`, would come too
/// late: by then the body's return type has been erased.
///
/// ```
/// # use petritype::{Distribution, Lent, NetBuilder, OutputDistribution, TakeArc};
/// # let mut b = NetBuilder::new();
/// # let inbox = b.place::<u32>("Inbox");
/// # let small = b.place::<u32>("Small");
/// # let large = b.place::<u32>("Large");
/// fn double(n: u32) -> u32 {
///     n * 2
/// }
///
/// let (small, large) = (small.named("small").at_most(1), large.named("large").at_most(1));
/// let (to_small, to_large) = (small.arc_ref(), large.arc_ref());
/// b.transition(
///     "Double",
///     (TakeArc::new(inbox).named("inbox"),),
///     (small, large),
///     (|n: Lent<u32>| double(*n)).output_distribution(move |n: u32| {
///         Distribution::new().along(if n < 10 { &to_small } else { &to_large }, n)
///     }),
/// );
/// ```
pub trait OutputDistribution: Sized {
    /// Runs `f` on whatever this body returns, and makes *`f`'s* return value
    /// the transition's outputs.
    ///
    /// `f` sees the body's result and nothing else (not the inputs, not the
    /// net), and it runs with the body, wherever the body runs, while the
    /// firing is in flight. It may return any output form: a
    /// [`Distribution`], a positional tuple, or a value
    /// [routed](crate::RoutedOutput) by its type.
    ///
    /// A body that returns `Result<R, E>` is composed too: `f` takes the `R`,
    /// and an `Err` short-circuits to a failed firing without calling `f` at
    /// all.
    fn output_distribution<G>(self, f: G) -> WithOutputDistribution<Self, G> {
        WithOutputDistribution {
            body: self,
            distribute: f,
        }
    }
}

impl<F> OutputDistribution for F {}

/// A body with an [output distribution function](OutputDistribution) composed
/// after it: what
/// [`output_distribution`](OutputDistribution::output_distribution) returns,
/// and itself a transition body.
///
/// The pair is a body of the same arity as the one inside it (the wrapper
/// changes only what the *return* value means), so
/// [`NetBuilder::transition`](crate::NetBuilder::transition) takes it wherever
/// it takes a closure. The [`TransitionBody`](crate::TransitionBody) impls
/// live beside the plain ones, so that one arity macro writes both.
pub struct WithOutputDistribution<F, G> {
    /// The domain function, called with one argument per input arc.
    pub(crate) body: F,
    /// The author's router, called with what `body` returned.
    pub(crate) distribute: G,
}

impl<F, G> fmt::Debug for WithOutputDistribution<F, G> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Two closures: nothing to print but the shape.
        f.debug_struct("WithOutputDistribution")
            .finish_non_exhaustive()
    }
}

/// A [`Distribution`] the engine could not apply, which fails the firing that
/// produced it.
///
/// Every variant means the same kind of mistake: a pair whose arc is not one
/// this transition may send a token along. They are found while the firing's
/// targets are resolved, *before* any of its tokens are written, so a
/// distribution with a good pair and a bad one writes neither. The firing
/// then fails exactly as a body returning `Err` does: the tokens it took are
/// back in their places, an [`Event::Failed`](crate::Event::Failed) records
/// them, and the error is the [`source`](std::error::Error::source) of the
/// [`FiringFailed`](crate::FiringFailed) in the firing's
/// [`Outcome`](crate::Outcome).
///
/// None can be a compile error, which is the price of this form: the pairs
/// are built from data, so which arcs a firing names is not known until it
/// has run.
///
/// # Names and ids
///
/// An error escapes the scope the net lives in: a `?` in `main` prints the
/// message and exits the process, and by then an id alone is useless to the
/// person reading the log. These messages are read by humans far more often
/// than they are matched on by programs. Ids are the programs' side, and
/// [`Event`](crate::Event)s already serve it while the net is alive. So each
/// variant carries a name beside each id of this net: the names go in the
/// `Display` message, and the ids stay as the fields a program matches on.
///
/// `Clone`, `PartialEq` and `Eq`, as [`BuildError`](crate::BuildError) is.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DistributionError {
    /// A token was sent along an arc into a place of another net: its
    /// handle was taken from an arc declared on a place another builder
    /// handed out, whose [`NetId`] it carries.
    ///
    /// This net's place at the same index is a different place entirely, so
    /// it is not named.
    #[error(
        "transition {transition_name:?} ({transition:?}) distributed a token along arc {arc:?} \
         into a place of another net"
    )]
    ForeignArc {
        /// The transition whose firing it was.
        transition: TransitionId,
        /// The transition's name, for the message; the id is the field to
        /// match on.
        transition_name: String,
        /// The arc's name.
        arc: String,
        /// The net whose place the arc goes into.
        from: NetId,
    },
    /// A token was sent along an arc that is not one of the transition's
    /// output arcs: no output arc of it has that name and goes into that
    /// place. The handle was taken from an arc of another transition, or
    /// from one declared on no transition.
    ///
    /// Add the arc to the transition's outputs, or send the token along an
    /// arc the declaration already has. The outputs are what a diagram
    /// draws, so a firing is not allowed to write outside them.
    #[error(
        "transition {transition_name:?} ({transition:?}) distributed a token along arc {arc:?} \
         into place {name:?} ({place:?}), which is not one of its output arcs"
    )]
    NotAnOutputArc {
        /// The transition whose firing it was.
        transition: TransitionId,
        /// The transition's name, for the message; the id is the field to
        /// match on.
        transition_name: String,
        /// The arc's name.
        arc: String,
        /// The place the arc goes into.
        place: PlaceId,
        /// The place's name, for the message; the id is the field to match
        /// on.
        name: String,
    },
    /// A token of the wrong type was sent along one of the transition's own
    /// output arcs.
    ///
    /// [`Distribution::along`] takes an `OutputArcRef<T>` and a `T`, and a
    /// handle of this net names an arc into a place of its type, so this is
    /// unreachable through the typed API; the check is the engine's defence,
    /// cheap beside the others.
    #[error(
        "transition {transition_name:?} ({transition:?}) distributed a token along output arc \
         {arc:?} into place {name:?} ({place:?}), which holds {expected}"
    )]
    WrongType {
        /// The transition whose firing it was.
        transition: TransitionId,
        /// The transition's name, for the message; the id is the field to
        /// match on.
        transition_name: String,
        /// The arc's name.
        arc: String,
        /// The place the arc goes into.
        place: PlaceId,
        /// The place's name, for the message; the id is the field to match
        /// on.
        name: String,
        /// The type that place holds.
        expected: &'static str,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::OutputArc;
    use crate::ids::PlaceRef;

    /// The arc named `name` into place `index` of net 0.
    fn arc<T>(index: u32, name: &str) -> OutputArcRef<T> {
        PlaceRef::new(NetId(0), PlaceId(index))
            .named(name)
            .arc_ref()
    }

    /// The pairs of a distribution, as the engine reads them.
    fn targets(distribution: Distribution) -> Vec<OutputTarget> {
        let outcome = OutcomeSealed::<(OutputArc<u32>,), marker::Distributed>::into_outcome(
            distribution,
            &RouteTable::empty(),
        );
        match outcome {
            ErasedOutcome::Ok(tokens) => tokens.into_iter().map(|(target, _)| target).collect(),
            ErasedOutcome::Err(error) => panic!("a distribution is never a failure: {error}"),
        }
    }

    /// The target a token sent along `arc` is addressed to.
    fn along<T>(arc: &OutputArcRef<T>) -> OutputTarget {
        OutputTarget::Arc(arc.address().clone())
    }

    #[test]
    fn pairs_keep_the_order_they_were_added_in() {
        let first = arc::<u32>(0, "first");
        let second = arc::<u32>(1, "second");
        // Two arcs into one place are two arcs.
        let beside = arc::<u32>(1, "beside");
        let distribution = Distribution::new()
            .along(&second, 1)
            .along(&first, 2)
            .along(&beside, 3)
            .along(&second, 4);
        assert_eq!(distribution.len(), 4);
        assert_eq!(
            targets(distribution),
            [
                along(&second),
                along(&first),
                along(&beside),
                along(&second)
            ]
        );
        assert_ne!(along(&second), along(&beside));
    }

    #[test]
    fn an_empty_distribution_produces_nothing() {
        assert!(Distribution::new().is_empty());
        assert!(targets(Distribution::default()).is_empty());
    }

    #[test]
    fn push_and_along_add_the_same_pair() {
        let target = arc::<String>(4, "target");
        let mut pushed = Distribution::new();
        pushed.push(&target, String::from("x"));
        assert_eq!(
            targets(pushed),
            targets(Distribution::new().along(&target, String::from("x")))
        );
    }

    #[test]
    fn a_handle_carries_the_net_it_came_from() {
        let mine = PlaceRef::<u32>::new(NetId(1), PlaceId(0))
            .named("out")
            .arc_ref();
        let theirs = PlaceRef::<u32>::new(NetId(2), PlaceId(0))
            .named("out")
            .arc_ref();
        assert_ne!(
            targets(Distribution::new().along(&mine, 1)),
            targets(Distribution::new().along(&theirs, 1)),
            "the stamp is what tells two nets' arcs of one name into place #0 apart"
        );
    }

    #[test]
    fn the_debug_shows_how_many_pairs_and_the_arcs() {
        let red = arc::<u32>(2, "red");
        let blue = arc::<u32>(5, "blue");
        let printed = format!("{:?}", Distribution::new().along(&red, 1).along(&blue, 2));
        assert_eq!(
            printed,
            "Distribution { pairs: 2, arcs: [(\"red\", PlaceId(2)), (\"blue\", PlaceId(5))] }"
        );
    }
}
