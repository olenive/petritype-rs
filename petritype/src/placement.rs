//! The placement function: a designer's function, composed after a
//! transition function, that says what goes along which output arc of the
//! transition, and in what order.
//!
//! Results by position, by name or by type decide everything before the net
//! runs, which is what makes them checkable, and what makes them unable to
//! answer "which of these three *same-typed* arcs does *this* value go
//! along?", or "in what order do the tokens of two arcs into one place
//! arrive?". A placement function answers both. It is handed what the
//! transition function returned and nothing else, and answers a
//! [`Placement`]: an ordered list of typed `(arc, token)` pairs, built from
//! that value. An arc is named by its handle, an [`OutputArcRef`], taken
//! from the arc as it is declared.
//!
//! The transition function stays a domain function, with no arc in sight,
//! and the placement function is written beside the net, under a name that
//! the wire and a drawing show:
//!
//! ```
//! use petritype::{Launch, Lent, NetBuilder, Placement, PlacementFunction, TakeArc};
//!
//! #[derive(Debug, Clone, PartialEq)]
//! struct Ball { color: String }
//!
//! /// The domain function: no handle in sight, and unchanged when the net
//! /// is rewired.
//! fn make_a_ball(color: &str) -> Ball {
//!     Ball { color: color.to_owned() }
//! }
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
//!     (|color: Lent<String>| make_a_ball(&color)).placement_function(
//!         "by_colour",
//!         move |ball: Ball| {
//!             let arc = match ball.color.as_str() {
//!                 "red" => &arcs.0,
//!                 "blue" => &arcs.1,
//!                 _ => &arcs.2,
//!             };
//!             Placement::new().along(arc, ball)
//!         },
//!     ),
//! );
//! let mut net = b.build()?;
//!
//! net.fire_with(None, Launch::WAIT)?;
//! assert_eq!(net.count(blue.id()), 1);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! A transition function never answers a `Placement` itself: only a
//! placement function does. A transition function that returns one does not
//! compile, and one that returns one to its placement function is refused
//! when the net is built
//! ([`BuildError::TransitionFunctionGivesPlacement`](crate::BuildError::TransitionFunctionGivesPlacement)).
//!
//! # What is checked, and when
//!
//! That a token fits the arc it is sent along is a compile error, because
//! [`along`](Placement::along) takes an `OutputArcRef<T>` and a `T`. That
//! the arc is one of *this transition's* output arcs cannot be: the pairs are
//! built from data, so nothing static knows which arcs a firing will name. It
//! is checked by the engine as the firing lands, before any token is
//! written, and a token sent along any other arc fails the whole firing with
//! a [`PlacementError`]. Nor is it known how many tokens a firing sends
//! along each arc: that is checked as the firing lands, against what each
//! output arc declares ([`OutputArc`](crate::OutputArc)), `at_most(1)` above
//! for an arc a ball may or may not go along.
//!
//! The same gap means there is **no build-time reachability check** for a
//! placement: a transition may declare an output arc that no `Placement`
//! ever names, and the net still builds. The routed form's
//! [`UnreachableOutput`](crate::BuildError::UnreachableOutput) has no
//! counterpart here, so a diagram drawn from the declaration may show an arc
//! this transition never uses.

use std::any::TypeId;
use std::fmt;

use crate::arc::OutputArcRef;
use crate::erased::{ArcAddress, ErasedOutput, OutputTarget, Produced};
use crate::error::{ResultRefusal, beside};
use crate::ids::{NetId, PlaceId, TransitionId};
use crate::lent::Out;

/// What a [placement function](PlacementFunction) answers: an ordered list
/// of output arcs, each named by its handle, and tokens.
///
/// Each pair records the arc its handle names and the token with its type
/// erased; the typed handle in [`along`](Placement::along) is what makes the
/// token fit the arc's place, so the erasure loses nothing that was
/// checkable.
///
/// Anything a `Vec` of pairs allows is allowed, within what each output arc
/// declares: two tokens along an arc that declares two, no tokens at all
/// along arcs that may carry none, the same arc named twice, several arcs
/// into places of the same type, or into one place. The tokens land in the
/// order of the list, so two arcs into one place may be interleaved; a token
/// passed back to the place it was taken from keeps its old position.
///
/// ```
/// # use petritype::{NetBuilder, Placement};
/// # let mut b = NetBuilder::new();
/// # let red = b.place::<u32>("Red");
/// # let blue = b.place::<u32>("Blue");
/// let (red, blue) = (red.named("red").arc_ref(), blue.named("blue").arc_ref());
/// // Chained, by value, when the pairs are known one by one ...
/// let one = Placement::new().along(&red, 1).along(&blue, 2);
/// assert_eq!(one.len(), 2);
///
/// // ... or pushed, in place, when a loop decides how many there are.
/// let mut many = Placement::new();
/// for n in 0..3 {
///     many.push(if n % 2 == 0 { &red } else { &blue }, n);
/// }
/// assert_eq!(many.len(), 3);
///
/// // Producing nothing is an ordinary outcome, not a failure.
/// assert!(Placement::new().is_empty());
/// ```
pub struct Placement {
    /// One entry per token, in the order added, which is the order they
    /// land in. The arc's [`NetId`] travels with it because a handle from
    /// another net must be caught rather than misread as an arc of this one.
    pairs: Vec<(ArcAddress, ErasedOutput)>,
}

impl Placement {
    /// An empty placement: the starting point of every chain, and a
    /// perfectly good answer on its own for a firing that produces nothing.
    ///
    /// The one constructor: pairs are added with
    /// [`along`](Placement::along) or [`push`](Placement::push), and there
    /// is no second spelling for the same thing.
    pub fn new() -> Self {
        Placement { pairs: Vec::new() }
    }

    /// Adds one token for one output arc, after those already added, and
    /// hands the placement back, so that pairs chain:
    /// `Placement::new().along(&red, ball).along(&count, 1)`. The token is a
    /// new one, or one the transition function was lent and passes on,
    /// `.along(&red, ball.pass_on())`, along an arc that declares
    /// [`passing_on`](crate::OutputArc::passing_on): anything that makes an
    /// [`Out<T>`].
    ///
    /// The handle carries the arc's token type, so a token of the wrong type
    /// does not compile. What the handle cannot carry is whether the arc is
    /// one of the output arcs of the transition being declared (see
    /// [`PlacementError`]).
    pub fn along<T: Send + Sync + 'static>(
        mut self,
        arc: &OutputArcRef<T>,
        token: impl Into<Out<T>>,
    ) -> Self {
        self.push(arc, token);
        self
    }

    /// [`along`](Placement::along) for a caller that is not chaining: a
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

    /// How many tokens this placement will produce. Not how many arcs it
    /// names: two tokens along one arc count as two.
    pub fn len(&self) -> usize {
        self.pairs.len()
    }

    /// Whether this placement produces no tokens at all.
    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }

    /// The pairs as the engine lands them, each token addressed to the arc
    /// its handle named, in the order of the list. Which arcs these are is
    /// decided by the data, so nothing is resolved before the firing lands.
    pub(crate) fn into_produced(self) -> Produced {
        self.pairs
            .into_iter()
            .map(|(arc, token)| (OutputTarget::Arc(arc), token))
            .collect()
    }
}

impl Default for Placement {
    fn default() -> Self {
        Placement::new()
    }
}

impl fmt::Debug for Placement {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The tokens are erased, so there is nothing to print of them; what a
        // reader can use is how many there are and the arcs they go along.
        f.debug_struct("Placement")
            .field("pairs", &self.pairs.len())
            .field("arcs", &Addressed(&self.pairs))
            .finish()
    }
}

/// The arcs of a placement's pairs, each by its name and place, printed as
/// a list.
struct Addressed<'a>(&'a [(ArcAddress, ErasedOutput)]);

impl fmt::Debug for Addressed<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.0.iter().map(|(arc, _)| (&*arc.name, arc.place)))
            .finish()
    }
}

/// Composes a placement function after a transition function, so that it
/// stays a plain domain function.
///
/// Implemented for every type, without bounds: what may be a transition
/// function and what may be a placement function is decided by
/// [`NetBuilder::transition`](crate::NetBuilder::transition), where the
/// arcs and the output arcs are known, and saying it twice would only move
/// the error message further from the mistake.
///
/// It wraps the transition function, before `transition()` ever sees it,
/// because what it returns is what the placement function is handed: an
/// option on the transition, `b.transition(..).placement_function(..)`,
/// would come too late, its return type erased by then.
///
/// ```
/// # use petritype::{Lent, NetBuilder, Placement, PlacementFunction, TakeArc};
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
///     (|n: Lent<u32>| double(*n)).placement_function("by_size", move |n: u32| {
///         Placement::new().along(if n < 10 { &to_small } else { &to_large }, n)
///     }),
/// );
/// ```
pub trait PlacementFunction: Sized {
    /// Runs `f`, named `name`, on whatever this transition function
    /// returns, and lands the [`Placement`] it answers as the transition's
    /// outputs.
    ///
    /// `f` sees the transition function's result and nothing else (not the
    /// inputs, not the net), and it runs with the transition function,
    /// wherever that runs, while the firing is in flight: its time counts
    /// under the real-time limit, and its panic fails the firing, of kind
    /// [`PlacementFunction`](crate::FailureKind::PlacementFunction). It
    /// answers a `Placement` and nothing else.
    ///
    /// A transition function that returns `Result<R, E>` is composed too:
    /// `f` takes the `R`, and an `Err` fails the firing without calling `f`
    /// at all.
    ///
    /// The name is what the wire and a drawing show of it, and one name
    /// stands for one function in a net, guards and filters included
    /// ([`BuildError::DuplicateFunctionName`](crate::BuildError::DuplicateFunctionName)).
    fn placement_function<G>(
        self,
        name: impl Into<String>,
        f: G,
    ) -> WithPlacementFunction<Self, G> {
        WithPlacementFunction {
            function: self,
            name: name.into(),
            place: f,
        }
    }
}

impl<F> PlacementFunction for F {}

/// A transition function with a [placement function](PlacementFunction)
/// composed after it: what
/// [`placement_function`](PlacementFunction::placement_function) returns,
/// and itself a transition function.
///
/// The pair is a transition function of the same arity as the one inside it
/// (the wrapper changes only what becomes of the *return* value), so
/// [`NetBuilder::transition`](crate::NetBuilder::transition) takes it
/// wherever it takes a closure. The [`TransitionFn`](crate::TransitionFn)
/// impls live beside the plain ones, so that one arity macro writes both.
pub struct WithPlacementFunction<F, G> {
    /// The domain function, called with one argument per input arc.
    pub(crate) function: F,
    /// The placement function's name, as the wire and a drawing show it.
    pub(crate) name: String,
    /// The placement function, called with what `function` returned.
    pub(crate) place: G,
}

impl<F, G: 'static> WithPlacementFunction<F, G> {
    /// The placement function's name, and its type, which tells two
    /// functions of one name apart when the net is built.
    pub(crate) fn named(&self) -> (String, TypeId) {
        (self.name.clone(), TypeId::of::<G>())
    }
}

impl<F, G> fmt::Debug for WithPlacementFunction<F, G> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Two closures: nothing to print of them but the name.
        f.debug_struct("WithPlacementFunction")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

/// A [`Placement`] the engine could not apply, which fails the firing that
/// produced it.
///
/// Every variant means the same kind of mistake: a pair whose arc is not one
/// this transition may send a token along. They are found as the firing
/// lands, *before* any of its tokens are written, so a placement with a good
/// pair and a bad one writes neither. Every pair along an arc that is not the
/// transition's is told, in the order of the list, the first leading and the
/// others its `also`, before the first fault of each output arc
/// (`rules/arcs.md` 23). The firing then fails exactly as a transition function
/// returning `Err` does: the tokens it took are back in their places, an
/// [`Event::Failed`](crate::Event::Failed) records them, and the error is
/// the [`source`](std::error::Error::source) of the
/// [`FiringFailed`](crate::FiringFailed) in the firing's
/// [`Outcome`](crate::Outcome).
///
/// None can be a compile error, which is the price of a placement: the
/// pairs are built from data, so which arcs a firing names is not known
/// until it has run.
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
pub enum PlacementError {
    /// A token was sent along an arc into a place of another net: its
    /// handle was taken from an arc declared on a place another builder
    /// handed out, whose [`NetId`] it carries, and this net is no duplicate
    /// of that one.
    ///
    /// This net's place at the same index is a different place entirely, so
    /// it is not named.
    #[error(
        "transition {transition_name:?} ({transition:?}): pair {pair} of its placement names \
         {arc:?} into a place of another net, which is not an output arc of the transition; its \
         output arcs are {}{}",
        listed(.output_arcs), beside(.also)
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
        /// Which of the placement's pairs it was, the first 0.
        pair: usize,
        /// The names of the transition's output arcs, in the order declared.
        output_arcs: Vec<String>,
        /// Why the result is refused besides: see
        /// [`OutputRefused::also`](crate::OutputRefused::also).
        also: Vec<ResultRefusal>,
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
        "transition {transition_name:?} ({transition:?}): pair {pair} of its placement names \
         {arc:?} into place {name:?} ({place:?}), which is not an output arc of the transition; \
         its output arcs are {}{}",
        listed(.output_arcs), beside(.also)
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
        /// Which of the placement's pairs it was, the first 0.
        pair: usize,
        /// The names of the transition's output arcs, in the order declared,
        /// those on quantitative places after the others.
        output_arcs: Vec<String>,
        /// Why the result is refused besides: see
        /// [`OutputRefused::also`](crate::OutputRefused::also).
        also: Vec<ResultRefusal>,
    },
    /// A token of the wrong type was sent along one of the transition's own
    /// output arcs.
    ///
    /// [`Placement::along`] takes an `OutputArcRef<T>` and a `T`, and a
    /// handle of this net names an arc into a place of its type, so this is
    /// unreachable through the typed API; the check is the engine's defence,
    /// cheap beside the others.
    #[error(
        "transition {transition_name:?} ({transition:?}) placed a token along output arc \
         {arc:?} into place {name:?} ({place:?}), which holds {expected}{}",
        beside(.also)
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
        /// Why the result is refused besides: see
        /// [`OutputRefused::also`](crate::OutputRefused::also).
        also: Vec<ResultRefusal>,
    },
}

/// The names of the output arcs a transition has, or `none`.
fn listed(names: &[String]) -> String {
    if names.is_empty() {
        return String::from("none");
    }
    let names: Vec<String> = names.iter().map(|name| format!("{name:?}")).collect();
    names.join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ids::{Family, PlaceRef};

    /// The arc named `name` into place `index` of net 0.
    fn arc<T>(index: u32, name: &str) -> OutputArcRef<T> {
        PlaceRef::new(Family(NetId(0)), PlaceId(index))
            .named(name)
            .arc_ref()
    }

    /// The targets of a placement's pairs, as the engine reads them.
    fn targets(placement: Placement) -> Vec<OutputTarget> {
        placement
            .into_produced()
            .into_iter()
            .map(|(target, _)| target)
            .collect()
    }

    /// The target a token sent along `arc` is addressed to.
    fn along<T>(arc: &OutputArcRef<T>) -> OutputTarget {
        OutputTarget::Arc(arc.address().clone())
    }

    /// The type of `value`, as the build compares two functions of one name.
    fn type_of<T: 'static>(_: &T) -> TypeId {
        TypeId::of::<T>()
    }

    #[test]
    fn pairs_keep_the_order_they_were_added_in() {
        let first = arc::<u32>(0, "first");
        let second = arc::<u32>(1, "second");
        // Two arcs into one place are two arcs.
        let beside = arc::<u32>(1, "beside");
        let placement = Placement::new()
            .along(&second, 1)
            .along(&first, 2)
            .along(&beside, 3)
            .along(&second, 4);
        assert_eq!(placement.len(), 4);
        assert_eq!(
            targets(placement),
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
    fn an_empty_placement_produces_nothing() {
        assert!(Placement::new().is_empty());
        assert!(targets(Placement::default()).is_empty());
    }

    #[test]
    fn push_and_along_add_the_same_pair() {
        let target = arc::<String>(4, "target");
        let mut pushed = Placement::new();
        pushed.push(&target, String::from("x"));
        assert_eq!(
            targets(pushed),
            targets(Placement::new().along(&target, String::from("x")))
        );
    }

    #[test]
    fn a_handle_carries_the_net_it_came_from() {
        let mine = PlaceRef::<u32>::new(Family(NetId(1)), PlaceId(0))
            .named("out")
            .arc_ref();
        let theirs = PlaceRef::<u32>::new(Family(NetId(2)), PlaceId(0))
            .named("out")
            .arc_ref();
        assert_ne!(
            targets(Placement::new().along(&mine, 1)),
            targets(Placement::new().along(&theirs, 1)),
            "the stamp is what tells two nets' arcs of one name into place #0 apart"
        );
    }

    #[test]
    fn the_debug_shows_how_many_pairs_and_the_arcs() {
        let red = arc::<u32>(2, "red");
        let blue = arc::<u32>(5, "blue");
        let printed = format!("{:?}", Placement::new().along(&red, 1).along(&blue, 2));
        assert_eq!(
            printed,
            "Placement { pairs: 2, arcs: [(\"red\", PlaceId(2)), (\"blue\", PlaceId(5))] }"
        );
    }

    #[test]
    fn a_placement_function_keeps_its_name_and_its_type() {
        let route = |n: u32| Placement::new().along(&arc::<u32>(0, "out"), n);
        let route_type = type_of(&route);
        let wrapped = (|| 1_u32).placement_function("route", route);
        assert_eq!(wrapped.named(), (String::from("route"), route_type));
        assert_eq!(
            format!("{wrapped:?}"),
            "WithPlacementFunction { name: \"route\", .. }"
        );
    }
}
