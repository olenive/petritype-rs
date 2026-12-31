//! Error types. All are `#[non_exhaustive]`: match with a `_` arm.

use std::any::Any;

use std::fmt::{self, Write as _};

use crate::encapsulated::{PUT, REMOVE};
use crate::firing::Completed;
use crate::ids::{FiringId, NetId, PlaceId, TokenId, TransitionId};
use crate::keys::{KeyKind, KeyValue};
use crate::quantity::{Quantity, QuantityContradiction};
use crate::quantity_place::AnyAmount;
use crate::transition::UnderWay;

/// A net that cannot be built, returned by
/// [`NetBuilder::build`](crate::NetBuilder::build).
///
/// Build errors are wiring mistakes that the type system cannot catch. They
/// are found once, before the net runs.
///
/// # The faults of a net
///
/// A net is refused with every fault it has at once
/// (`rules/nets-and-tokens.md` 2). The error is of the kind of the first, and
/// its field `also` holds the others, each an error of its own whose own
/// `also` is empty. They come in the order declared: the net's own settings, its
/// parameters first; its places; its transitions, each with its settings,
/// then its input arcs and then its output arcs; and a cycle. A fault of two
/// parts is told at the later, and one that follows from a fault told is left
/// out. [`build`](crate::NetBuilder::build) gives the order in full.
///
/// The message says each after its own words, `...; also, <fault>; also,
/// <fault>`; of more than three tokens that one place refuses for one reason it
/// says the first three and how many more there are.
///
/// ```
/// use petritype::{BuildError, NetBuilder};
///
/// let mut b = NetBuilder::new();
/// let shelf = b.place::<u32>("Shelf");
/// b.capacity(shelf, 0);
/// b.transition("Stock", (), (), || ()).tries(0);
///
/// let refused = b.build().unwrap_err();
/// let BuildError::InvalidPlaceLimit { also, .. } = refused else { panic!("no capacity is 0") };
/// assert!(matches!(also[..], [BuildError::InvalidTries { tries: 0, .. }]));
/// ```
///
/// `Clone`, `PartialEq` and `Eq`, so a test compares one with
/// `assert_eq!` and a caller keeps a copy of one it reports.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum BuildError {
    /// Two places were given the same name. Names identify places to a reader
    /// and to [`Net::place_named`](crate::Net::place_named), so they must be
    /// unique.
    #[error("duplicate place name: {name:?}{}", told_also(self))]
    DuplicatePlaceName {
        /// The name used more than once.
        name: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// Two transitions were given the same name, which
    /// [`Net::transition_named`](crate::Net::transition_named) and every
    /// diagram would then be unable to tell apart.
    #[error("duplicate transition name: {name:?}{}", told_also(self))]
    DuplicateTransitionName {
        /// The name used more than once.
        name: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// One transition reads one place through two reset arcs, or through
    /// two survey arcs.
    ///
    /// Input arcs of one transition may share a place, each with tokens of its own:
    /// the arcs of a number choose first, then a [`ResetArc`](crate::ResetArc)
    /// takes what they leave, and then a [`SurveyArc`](crate::SurveyArc) reads what
    /// is left. Two arcs of all of one kind would split the tokens both accept by
    /// the order they are declared in. Two reset arcs its [binding
    /// function](crate::binding_function) decides may share a place: they are
    /// handed the same candidates, and its answer gives each token to one of them.
    #[error(
        "transition {transition:?} reads place {place:?} through two {}s; a transition has at \
         most one ResetArc and one SurveyArc on a place{}",
        .kind.written(),
        told_also(self)
    )]
    ArcCannotSharePlace {
        /// The transition whose arcs they are.
        transition: String,
        /// The place read through both.
        place: String,
        /// The kind of the two arcs.
        kind: crate::arc::ArcKind,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// Two arcs of all of one transition that its [binding
    /// function](crate::binding_function), if it has one, leaves to the default
    /// have their numbers followed by output arcs into one place with a capacity,
    /// passing their tokens on or carrying as many new ones: how the default would
    /// share that room between them is not settled (`rules/places.md` 11). A
    /// binding function that decides one of them or both settles it, a standard one
    /// included:
    /// [`BindingFunction::declaration_order`](crate::BindingFunction::declaration_order),
    /// [`even_shares`](crate::BindingFunction::even_shares) or
    /// [`as_much_as_fits`](crate::BindingFunction::as_much_as_fits). One arc of all
    /// followed by several output arcs into one place is not refused. Of several
    /// such arcs the first two are named.
    #[error(
        "{}{}",
        room_shared_words(
            .transition,
            (.arcs, *.capped),
            .place,
            *.capacity,
            .binding_function.as_deref()
        ),
        told_also(self)
    )]
    ArcsOfAllShareRoom {
        /// The transition.
        transition: String,
        /// The two arcs of all, in declaration order.
        arcs: Vec<String>,
        /// Which of them declare an [`at_most`](crate::ResetArc::at_most).
        capped: [bool; 2],
        /// The place with a capacity whose room they share.
        place: String,
        /// Its capacity.
        capacity: u32,
        /// The name of the transition's binding function, `None` where it
        /// has none.
        binding_function: Option<String>,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// Two output arcs of one transition go into one place and carry the
    /// same thing: both new tokens, or both the tokens one input arc took.
    ///
    /// Output arcs of one transition may share a place where each carries something
    /// else: at most one of new tokens, and at most one [passing
    /// on](crate::OutputArc::passing_on) each input arc. One arc carries as many
    /// tokens as it declares: a [count](crate::OutputArc::count), or a range from a
    /// [least](crate::OutputArc::at_least) to a [most](crate::OutputArc::at_most).
    /// One for each output arc that repeats one declared before it.
    #[error(
        "{}{}",
        duplicate_output_words(.transition, .place, .arcs, .passes_on.as_deref()),
        told_also(self)
    )]
    DuplicateOutputPlace {
        /// The transition whose output arcs they are.
        transition: String,
        /// The place both go into.
        place: String,
        /// The two arcs, by name, the first declared first.
        arcs: [String; 2],
        /// The input arc whose tokens both pass on; `None` where both carry
        /// new tokens.
        passes_on: Option<Box<str>>,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// An output arc declares how many tokens it carries in a way no firing can
    /// keep to: a [count](crate::OutputArc::count) or a
    /// [most](crate::OutputArc::at_most) of 0, an exact count beside a least or a
    /// most, a least above its most, a least with no most on an arc that does not
    /// [pass on](crate::OutputArc::passing_on), on an arc that passes on, a count,
    /// a least or a most above what the arc it passes on takes, where that arc
    /// takes a number, or as many as another input arc took, a count or a least
    /// above the most of the arc of every token it follows or passes on; or, on an
    /// arc into a place with a [capacity](crate::NetBuilder::capacity), where each
    /// firing reserves room for its most, no most at all, or an exact count or a
    /// most above the capacity: a number, as many as an input arc that takes a
    /// number above it, or as many as a [reset arc](crate::ResetArc) whose least is
    /// above it, or, with the other output arcs of its transition into that place,
    /// mosts above the capacity together, so that its transition could never be
    /// enabled. Of arcs refused together the first declared is named; `why` says
    /// what it declares and why it is refused.
    #[error(
        "output arc {arc:?} of transition {transition:?} {why}{}",
        told_also(self)
    )]
    InvalidOutputCount {
        /// The transition whose arc it is.
        transition: String,
        /// The output arc's name.
        arc: String,
        /// What it declares and why it is refused, in words.
        why: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// An output arc takes its number from, or passes on the tokens of, an
    /// input arc that is not one of its transition's input arcs that take:
    /// a name no input arc has, or a read, a survey or an inhibitor arc,
    /// which takes no token.
    #[error(
        "output arc {arc:?} of transition {transition:?} names {named:?}, {why}{}",
        told_also(self)
    )]
    OutputNamesNoTakingArc {
        /// The transition whose arc it is.
        transition: String,
        /// The output arc's name.
        arc: String,
        /// The input arc it names.
        named: String,
        /// Why that arc cannot be named, in words.
        why: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// The transition function's type for an output arc gives tokens the
    /// arc does not declare: one token (`T`, [`PassOn<T>`](crate::PassOn),
    /// [`CarryOn<T>`](crate::CarryOn) or [`Out<T>`](crate::Out)) where the
    /// arc is not exactly one, none or one (an `Option`) where it is not 0
    /// to 1, any number (a `Vec`) where it declares nothing, new tokens
    /// (`T` or `CarryOn<T>`) where it [passes
    /// on](crate::OutputArc::passing_on), or tokens passed on (`PassOn<T>`)
    /// where it does not. Checked where the type tells: a tuple's element
    /// or a field of a struct of outputs, not a value routed by type or a
    /// [`Placement`](crate::Placement), which the landing checks.
    #[error(
        "output arc {arc:?} of transition {transition:?} {why}{}",
        told_also(self)
    )]
    OutputDoesNotFit {
        /// The transition whose arc it is.
        transition: String,
        /// The output arc's name.
        arc: String,
        /// What it carries, what the type gives, and how to make them
        /// fit, in words.
        why: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// What a [quantitative place](crate::NetBuilder::quantitative_place) declares
    /// contradicts itself. One for each such place, with every reason: of its
    /// minimum, its capacity, its tolerances, its initial number and its name, in
    /// that order.
    #[error("quantitative place {place:?}: {}{}", reasons.join(ALSO), told_also(self))]
    QuantitativePlaceRefused {
        /// The place.
        place: String,
        /// Each reason, in words.
        reasons: Vec<String>,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// Arcs on quantitative places declare what no firing could keep to
    /// ([`TransitionBuilder::amount_arc`](crate::TransitionBuilder::amount_arc)): a
    /// reason of one arc, or of several together, and each that follows it in the
    /// order of the net's faults. Hidden: its name is not settled.
    #[doc(hidden)]
    #[error("{}{}", reasons.join(ALSO), told_also(self))]
    AmountArcsRefused {
        /// Each reason, in words.
        reasons: Vec<String>,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// Arcs of every token declare limits no firing could keep to
    /// ([`ResetArc::at_least`](crate::ResetArc::at_least),
    /// [`ResetArc::at_most`](crate::ResetArc::at_most)): a most of 0, a least above
    /// a most, a parameter that is none of the net's or holds no such number, or
    /// one that holds a most below what an output arc or a reach that follows the
    /// arc asks for. A reason of one arc, and each that follows it in the order of
    /// the net's faults. Hidden: its name is not settled.
    #[doc(hidden)]
    #[error("{}{}", reasons.join(ALSO), told_also(self))]
    ArcLimitsRefused {
        /// Each reason, in words.
        reasons: Vec<String>,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A place declares a limit no net can keep to: a
    /// [capacity](crate::NetBuilder::capacity) of 0, a
    /// [minimum](crate::NetBuilder::minimum) above its capacity, or either on a
    /// subnet place, which holds its one net for good. `why` says what it declares.
    #[error("place {place:?} {why}{}", told_also(self))]
    InvalidPlaceLimit {
        /// The place.
        place: String,
        /// What it declares and why it is refused, in words.
        why: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A place is [seeded](crate::NetBuilder::seed) with more tokens than
    /// its [capacity](crate::NetBuilder::capacity). A place may start
    /// below its minimum.
    #[error(
        "place {place:?} starts with {tokens} tokens, more than its capacity of {capacity}{}",
        told_also(self)
    )]
    InitialMarkingOverCapacity {
        /// The place.
        place: String,
        /// Its capacity.
        capacity: u32,
        /// How many tokens it was seeded with.
        tokens: usize,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A transition whose function [routes](crate::RoutedOutput)
    /// its outputs by type may emit a payload of a type none of its output
    /// places holds.
    ///
    /// Either an output arc is missing from the declaration, or the
    /// function returns a payload the net has nowhere to put. A positional
    /// function, where the position rather than the type picks the arc, has
    /// no such question to answer.
    #[error(
        "transition {transition:?} routes {type_name} to no output place{}",
        told_also(self)
    )]
    UnroutableOutput {
        /// The transition whose function it is.
        transition: String,
        /// The payload type with nowhere to go.
        type_name: &'static str,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A payload type of a routed transition function fits more than one of
    /// its transition's output arcs: their places hold that type, so the
    /// type no longer picks one arc.
    ///
    /// Routing by type is only unambiguous while each type fits one arc.
    /// Return a tuple or a struct of [`Outputs`](crate::Outputs) instead,
    /// where position or name picks the arc, or, for arcs into two places,
    /// give one of the places a newtype of its own so that the types differ
    /// again.
    #[error(
        "transition {transition:?} routes type {type_name} to more than one of its output arcs, \
         {}; a result given by type goes along exactly one{}",
        names_and(.arcs),
        told_also(self)
    )]
    AmbiguousOutput {
        /// The transition whose output arcs they are.
        transition: String,
        /// The payload type with more than one destination.
        type_name: &'static str,
        /// The output arcs the type fits, by name, in declaration order.
        arcs: Vec<String>,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A transition declares an output arc that no payload type of its
    /// routed transition function can reach.
    ///
    /// The declaration is what a diagram draws, so an arc no token can
    /// travel is a lie about the net. Drop the output arc, or return a
    /// value that can reach it.
    #[error(
        "transition {transition:?} can route nothing along its output arc {arc:?} into place \
         {place:?}{}",
        told_also(self)
    )]
    UnreachableOutput {
        /// The transition whose output arc it is.
        transition: String,
        /// The output arc nothing can reach, by name.
        arc: String,
        /// The arc's place.
        place: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A transition function returns a [`Placement`](crate::Placement), on
    /// its own or in a `Result`, beside a [placement
    /// function](crate::PlacementFunction) that is handed it.
    ///
    /// Only a placement function gives a placement; without one, a
    /// transition function that returns a `Placement` does not compile.
    /// Have the transition function return what its placement function
    /// needs, and the placement function answer the `Placement`.
    #[error(
        "the transition function of transition {transition:?} returns a Placement, which only \
         a placement function gives: have the transition function return what its placement \
         function needs, and the placement function answer the Placement{}",
        told_also(self)
    )]
    TransitionFunctionGivesPlacement {
        /// The transition whose function it is.
        transition: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// An arc names ports it reaches
    /// ([`reaching`](crate::TakeArc::reaching)) on a place whose tokens
    /// carry no nets, so there is nothing for it to
    /// reach. Declare the place with
    /// [`place_nested`](crate::NetBuilder::place_nested), or drop the
    /// names.
    #[error(
        "transition {transition:?} names ports it reaches through place {place:?}, whose \
         tokens carry no nets{}",
        told_also(self)
    )]
    ReachIntoNoNets {
        /// The transition whose arc it is.
        transition: String,
        /// The place it reads.
        place: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// An arc that does not take names ports it
    /// [reaches](crate::TakeArc::reaching): only a transition function that
    /// took a token writes into the net it carries, and one that reads it
    /// only reads the net. The typed API refuses this when it compiles,
    /// since only [`TakeArc`](crate::TakeArc) and
    /// [`ResetArc`](crate::ResetArc) have `reaching`; this is the check
    /// behind that. Take the token with the reach, and pass it on to its
    /// place to leave it where it stands.
    #[error(
        "transition {transition:?} names ports that its arc {arc:?} on place {place:?} \
         reaches, and only an arc that takes reaches into a token's net{}",
        told_also(self)
    )]
    ReachOnArcThatDoesNotTake {
        /// The transition whose arc it is.
        transition: String,
        /// The arc's name.
        arc: String,
        /// The place it reads.
        place: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// An arc declares that it
    /// [cancels what is reserved](crate::TakeArc::cancels_reserved) on a
    /// place whose tokens carry no nets, so there is nothing for it to
    /// cancel. Declare the place with
    /// [`place_nested`](crate::NetBuilder::place_nested), or leave the
    /// declaration out.
    #[error(
        "the input arc {arc:?} from {place:?} to transition {transition:?} declares \
         cancels_reserved, but its place holds no nets: it cancels the firings reserved in the \
         nets a nested place's tokens carry. Leave the declaration out, or take from a nested \
         place{}",
        told_also(self)
    )]
    CancelsReservedInNoNets {
        /// The transition whose arc it is.
        transition: String,
        /// The arc's name.
        arc: String,
        /// The place it takes from.
        place: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// An arc that does not take declares that it
    /// [cancels what is reserved](crate::TakeArc::cancels_reserved). The
    /// typed API refuses this when it compiles, since only
    /// [`TakeArc`](crate::TakeArc) and [`ResetArc`](crate::ResetArc) have
    /// `cancels_reserved`; this is the check behind that.
    #[error(
        "the input arc {arc:?} from {place:?} to transition {transition:?} does not take and \
         declares cancels_reserved: only an arc that takes consumes the tokens it is handed, so \
         only it cancels the firings reserved in the nets they carry. Take the token, or leave \
         the declaration out{}",
        told_also(self)
    )]
    CancelsReservedOnArcThatDoesNotTake {
        /// The transition whose arc it is.
        transition: String,
        /// The arc's name.
        arc: String,
        /// The place it reads.
        place: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// An arc names a port it reaches by the empty string, which no place
    /// is called.
    #[error(
        "transition {transition:?} names a port it reaches through place {place:?} by \
             the empty string{}",
        told_also(self)
    )]
    EmptyReachName {
        /// The transition whose arc it is.
        transition: String,
        /// The place it reads.
        place: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// An entry of an input arc's [reach](crate::TakeArc::reaching) that declares
    /// what no firing can keep to, as an output arc's declaration would be refused
    /// ([`InvalidOutputCount`](BuildError::InvalidOutputCount),
    /// [`OutputNamesNoTakingArc`](BuildError::OutputNamesNoTakingArc)), a least
    /// alone being allowed and a most of 0 refused for every entry, an entry where
    /// the transition function puts nothing stating a removal alone; whose removal
    /// is an exact number with a least or a most, of 0, with a most of 0, or with a
    /// least above its most; or whose number follows an input arc, or that passes
    /// on, where its own arc takes other than exactly one token; or that names a
    /// place the reach names already. `why` says what it declares and why it is
    /// refused.
    #[error(
        "arc {arc:?} of transition {transition:?} reaches {place:?} and {why}{}",
        told_also(self)
    )]
    InvalidReach {
        /// The transition whose arc it is.
        transition: String,
        /// The input arc's name.
        arc: String,
        /// The place the entry names, in the nets the arc's tokens carry.
        place: String,
        /// What it declares and why it is refused, in words.
        why: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A token of the initial marking carries a net with a
    /// [capacity](crate::NetBuilder::capacity) at a place that an arc taking
    /// from the token's place reaches with no most:
    /// [`NetError::ReachWithoutMost`], refused when the net is built. The
    /// tokens a subnet brings to its ports are of the initial marking, and
    /// are asked of the arcs of both nets that take from the port.
    #[error(
        "place {place:?} starts with a token whose net has a capacity of {capacity} at \
         {reached:?}, and {}{}",
        reach_without_most(.transition, .arc, .reached),
        told_also(self)
    )]
    ReachWithoutMost {
        /// The place the token starts in.
        place: String,
        /// The transition whose arc reaches into the token's net.
        transition: String,
        /// The input arc's name.
        arc: String,
        /// The place it reaches, in the token's net.
        reached: String,
        /// That place's capacity.
        capacity: u32,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A token of the initial marking carries a net with a quantitative place
    /// that an arc taking from the token's place reaches:
    /// [`NetError::ReachesAnAmount`], refused when the net is built. Hidden: its
    /// name is not settled.
    #[doc(hidden)]
    #[error(
        "{}{}",
        reaches_an_amount_words(.place, .net, .transition, .arc, .reached),
        told_also(self)
    )]
    ReachesAnAmount {
        /// The place the token starts in.
        place: Box<str>,
        /// The net it carries, by the template that built it or its id, boxed as
        /// that name is, to keep the error small.
        net: Box<str>,
        /// The transition whose arc reaches into the token's net.
        transition: String,
        /// The input arc's name.
        arc: String,
        /// The quantitative place it reaches, in the token's net.
        reached: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A token of the initial marking whose
    /// [`Nested::nets`](crate::Nested::nets) gives one name to two nets:
    /// [`NetError::NetsShareName`], refused when the net is built.
    #[error("{}{}", nets_share_name_words(.place, .name), told_also(self))]
    NetsShareName {
        /// The place the token starts in.
        place: String,
        /// The name two of its nets share.
        name: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A name was given as the empty string, which no name may be: a name has at
    /// least one character, any character, a space included. Told where it is
    /// given, of a place, a subnet place, a key, a transition, an arc, a designer's
    /// function, a group, a control, a parameter or a template registered for the
    /// net's tokens. A port's name is its subnet's place's, already refused there.
    ///
    /// Two names keep `""`, each with a meaning: the name
    /// [`Nested::nets`](crate::Nested::nets) gives a bare [`Net`](crate::Net)
    /// carried as a token, which is its own unnamed inner net, and a
    /// reach's port names, which [`EmptyReachName`](BuildError::EmptyReachName)
    /// refuses.
    #[error(
        "{what} is named by the empty string: a name has at least one character{}",
        told_also(self)
    )]
    EmptyName {
        /// What was named.
        what: Named,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// Two input arcs of one transition have one name, or two output arcs. An arc
    /// is known by its transition, its direction and its name, so a name is unique
    /// among a transition's inputs and among its outputs; an input and an output
    /// may share one. One for each name given twice.
    #[error(
        "transition {transition:?} has two {direction} arcs named {name:?}{}",
        told_also(self)
    )]
    DuplicateArcName {
        /// The transition whose arcs they are.
        transition: String,
        /// `"input"` or `"output"`.
        direction: &'static str,
        /// The name used more than once.
        name: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// An input arc declares a weight it cannot have: 0, on a take or a read arc
    /// ([`TakeArc::list_of`](crate::TakeArc::list_of),
    /// [`ReadArc::list_of`](crate::ReadArc::list_of)) or as the count of an
    /// [`InhibitorArc`](crate::InhibitorArc), which no place could ever hold fewer
    /// tokens than; or one its place never holds, so that its transition could
    /// never be enabled: on a read arc, more than its place's
    /// [capacity](crate::NetBuilder::capacity), and on a take arc, more than the
    /// capacity less the place's [minimum](crate::NetBuilder::minimum), alone or
    /// with the take arcs before it on that place, which no firing could take.
    /// [`InvalidAtLeast`](BuildError::InvalidAtLeast) is its like.
    #[error(
        "arc {arc:?} of transition {transition:?} has a weight of {count}: {why}{}",
        told_also(self)
    )]
    InvalidCount {
        /// The transition whose arc it is.
        transition: String,
        /// The arc's name.
        arc: String,
        /// The weight declared: a take or a read arc's `list_of`, 1 for one
        /// that declares none, or an inhibitor arc's count.
        count: u32,
        /// Why it is refused, in words: "a take or a read arc's list_of is 1
        /// or more".
        why: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// An arc of every token declares a least
    /// ([`ResetArc::at_least`](crate::ResetArc::at_least),
    /// [`SurveyArc::at_least`](crate::SurveyArc::at_least)) its place never holds,
    /// so that its transition could never be enabled: more than the place's
    /// [capacity](crate::NetBuilder::capacity), and on a reset arc, which leaves
    /// the place's [minimum](crate::NetBuilder::minimum), more than the capacity
    /// less the minimum. [`InvalidCount`](BuildError::InvalidCount) is its like.
    #[error(
        "arc {arc:?} of transition {transition:?} has a least of {at_least}: {why}{}",
        told_also(self)
    )]
    InvalidAtLeast {
        /// The transition whose arc it is.
        transition: String,
        /// The arc's name.
        arc: String,
        /// The least declared.
        at_least: u32,
        /// Why it is refused, in words.
        why: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A real-time limit that is no limit: zero, which no firing could
    /// keep to, or a duration the clock cannot count to from now, which
    /// would never end a firing
    /// ([`TransitionBuilder::real_time_limit`](crate::TransitionBuilder::real_time_limit),
    /// [`NetBuilder::real_time_limit`](crate::NetBuilder::real_time_limit)).
    /// Its words say why: `transition "Work" has a real-time limit of 0ns:
    /// a limit is more than zero and finite, so that every firing ends in a
    /// known time`.
    #[error(
        "{} has a real-time limit of {limit:?}: a limit is more than zero and finite, so that \
         every firing ends in a known time{}",
        limit_of(.transition),
        told_also(self)
    )]
    InvalidRealTimeLimit {
        /// The transition whose own limit it is, or `None` for the net's
        /// default.
        transition: Option<String>,
        /// The limit given.
        limit: std::time::Duration,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A number of tries that is no number of tries: 0, with which no
    /// firing's function would ever start
    /// ([`TransitionBuilder::tries`](crate::TransitionBuilder::tries),
    /// [`NetBuilder::tries`](crate::NetBuilder::tries)).
    #[error(
        "{} has {tries} tries: a firing has 1 try or more{}",
        limit_of(.transition),
        told_also(self)
    )]
    InvalidTries {
        /// The transition whose own tries they are, or `None` for the
        /// net's.
        transition: Option<String>,
        /// The tries given.
        tries: u32,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A wait between tries where no firing tries again: on a transition
    /// of 1 try, or on a net none of whose transitions has more
    /// ([`TransitionBuilder::wait_between_tries`](crate::TransitionBuilder::wait_between_tries),
    /// [`NetBuilder::wait_between_tries`](crate::NetBuilder::wait_between_tries)).
    #[error(
        "{} declares a wait between tries, and {} more than 1 try{}",
        limit_of(.transition),
        if .transition.is_some() { "has no" } else { "no transition of the net has" },
        told_also(self)
    )]
    WaitWithoutTries {
        /// The transition that declares it, or `None` for the net.
        transition: Option<String>,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A wait between tries that cannot be one: an argument it cannot have,
    /// a parameter the net lacks or has at another type, a designer's
    /// function handed no number of the try or asking for what the net's
    /// parameters cannot hand it.
    #[error(
        "the wait between tries of {} is refused: {refusal}{}",
        limit_of(.transition),
        told_also(self)
    )]
    WaitRefused {
        /// The transition whose own wait it is, or `None` for the net's.
        transition: Option<String>,
        /// Why.
        refusal: Box<crate::timing::TimingRefusal>,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A transition that reads external state and asks to be asked again
    /// after an interval of zero, or one the clock cannot count to
    /// ([`ExternalState::recheck_every`](crate::ExternalState::recheck_every)).
    #[error(
        "transition {transition:?} asks to be rechecked every {interval:?}: an interval is more \
         than zero, and finite{}",
        told_also(self)
    )]
    InvalidRecheckInterval {
        /// The transition.
        transition: String,
        /// The interval given.
        interval: std::time::Duration,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A clock whose rate is not a finite number 0 or more, or the real
    /// clock given a rate, which only a simulated clock has
    /// ([`Clock::rate`](crate::Clock::rate)).
    #[error(
        "the net's clock is given a rate it cannot run at: a simulated clock's rate is a finite \
         number, 0 or more, and the real clock has none{}",
        told_also(self)
    )]
    InvalidClockRate {
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A simulated clock to start before 1970-01-01T00:00:00Z, or after
    /// 9999-12-31T23:59:59.999Z, which no instant on the wire can name
    /// ([`Clock::simulated`](crate::Clock::simulated)).
    #[error(
        "the net's simulated clock starts at {}: a clock {}{}",
        crate::clock::written(*.start),
        kept_instants(*.start),
        told_also(self)
    )]
    InvalidClockStart {
        /// The start given.
        start: crate::SystemTime,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// An auto-concurrency of 0, which would never let the transition fire
    /// ([`TransitionBuilder::auto_concurrency`](crate::TransitionBuilder::auto_concurrency)).
    #[error(
        "transition {transition:?} has an auto-concurrency of 0: at least one firing must be \
         allowed in flight{}",
        told_also(self)
    )]
    InvalidAutoConcurrency {
        /// The transition.
        transition: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A [batch firing](crate::TransitionBuilder::batch) whose bounds no firing can
    /// keep to: a least or a most of 0 or above 2^63 - 1, or a least above the
    /// most.
    #[error("{}{}", batch_bounds_words(.transition, *.at_least, *.at_most), told_also(self))]
    InvalidBatch {
        /// The transition.
        transition: String,
        /// The least declared, 1 where none was.
        at_least: u64,
        /// The most declared, `None` for any.
        at_most: Option<u64>,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A transition that [fires in batches](crate::TransitionBuilder::batch)
    /// declares what a batch firing cannot do: an arc that takes all, a
    /// [reach](crate::TakeArc::reaching), an arc that takes one token and declares
    /// no list, or no arc that takes a number at all.
    #[error(
        "transition {transition:?} fires in batches, and {why}{}",
        told_also(self)
    )]
    BatchRefused {
        /// The transition.
        transition: String,
        /// The input arc refused; `None` where it has no arc that takes a
        /// number.
        arc: Option<String>,
        /// Why, in words.
        why: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A transition whose function is async
    /// ([`NetBuilder::transition_async`](crate::NetBuilder::transition_async))
    /// declares what such a function cannot be: inline, a `per_thread` other than
    /// 1, an arc that reaches into the nets of the tokens it takes or cancels
    /// what is reserved there, or a read arc on a whole subnet that the transition
    /// changes at its ports.
    #[error("transition {transition:?} is async, and {why}{}", told_also(self))]
    AsyncRefused {
        /// The transition.
        transition: String,
        /// The input arc refused, by its name; `None` where no arc is.
        arc: Option<String>,
        /// Why, in words.
        why: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A `per_thread` of 0, which would give one transition function more than
    /// every thread a run has
    /// ([`TransitionBuilder::per_thread`](crate::TransitionBuilder::per_thread)).
    #[error(
        "transition {transition:?} has a per_thread of 0: it is how many calls of its transition \
         function count as one thread against the thread limit, at least 1{}",
        told_also(self)
    )]
    InvalidPerThread {
        /// The transition.
        transition: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A `per_thread` other than 1 on an inline transition: an inline transition
    /// function runs on the thread that runs its firing and counts for none of a
    /// run's threads
    /// ([`TransitionBuilder::per_thread`](crate::TransitionBuilder::per_thread),
    /// [`TransitionBuilder::inline`](crate::TransitionBuilder::inline)).
    #[error(
        "transition {transition:?} is inline and declares {per_thread} per thread: an inline \
         transition function counts for none of a run's threads; leave per_thread at 1{}",
        told_also(self)
    )]
    PerThreadInline {
        /// The transition.
        transition: String,
        /// The `per_thread` it declared.
        per_thread: u32,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A declared priority that is not a finite number, `NaN` or an infinity
    /// ([`Priority::number`](crate::priority::Priority::number)).
    #[error(
        "transition {transition:?} has a priority that is not a finite number: a priority is a \
         finite number, or a function that answers one{}",
        told_also(self)
    )]
    InvalidPriority {
        /// The transition.
        transition: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A transition's priority function asks what cannot be asked of its arcs and
    /// the net's parameters: see [`FunctionRefusal`], which says what.
    #[error(
        "the priority of transition {transition:?}: {refusal}{}",
        told_also(self)
    )]
    PriorityRefused {
        /// The transition.
        transition: String,
        /// What is refused, boxed to keep every `Result` with a
        /// `BuildError` small.
        refusal: Box<FunctionRefusal>,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// The net's selector asks for what the net's parameters cannot hand
    /// it: see [`FunctionRefusal`], which says what.
    #[error("the selector: {refusal}{}", told_also(self))]
    SelectorRefused {
        /// What is refused, boxed to keep every `Result` with a
        /// `BuildError` small.
        refusal: Box<FunctionRefusal>,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A transition's [timing](crate::timing) has an argument it cannot have, reads
    /// a parameter the net lacks or has at another type, or is a designer's
    /// function that asks for what the net's parameters cannot hand it: see
    /// [`TimingRefusal`](crate::TimingRefusal), which says what.
    #[error(
        "the timing of transition {transition:?}: {refusal}{}",
        told_also(self)
    )]
    TimingRefused {
        /// The transition.
        transition: String,
        /// What is refused, boxed to keep every `Result` with a
        /// `BuildError` small.
        refusal: Box<crate::timing::TimingRefusal>,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A transition's [net-time
    /// deadline](crate::TransitionBuilder::net_time_deadline) is refused as a
    /// [timing](BuildError::TimingRefused) is.
    #[error(
        "the net_time_deadline of transition {transition:?}: {refusal}{}",
        told_also(self)
    )]
    DeadlineRefused {
        /// The transition.
        transition: String,
        /// What is refused, boxed to keep every `Result` with a
        /// `BuildError` small.
        refusal: Box<crate::timing::TimingRefusal>,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// An input arc's filter asks what cannot be asked of its place: see
    /// [`FilterRefusal`], which says what.
    #[error(
        "arc {arc:?} of transition {transition:?}: {refusal}{}",
        told_also(self)
    )]
    FilterRefused {
        /// The transition whose arc it is.
        transition: String,
        /// The arc's name.
        arc: String,
        /// What is refused, boxed to keep every `Result` with a
        /// `BuildError` small.
        refusal: Box<FilterRefusal>,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A completion criterion that could not be judged, or that nothing meets: see
    /// [`CriterionRefusal`], which says why.
    #[error(
        "completion criterion on {}{refusal}{}",
        crate::completion::on_place(place, subnet.as_deref()),
        told_also(self)
    )]
    CompletionCriterionRefused {
        /// The place it names, for a port the port's name.
        place: String,
        /// For a port, its subnet place.
        subnet: Option<String>,
        /// What is refused, boxed to keep every `Result` with a
        /// `BuildError` small.
        refusal: Box<CriterionRefusal>,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A transition's guard asks what cannot be asked of its arcs: see
    /// [`GuardRefusal`], which says what.
    #[error("the guard of transition {transition:?}: {refusal}{}", told_also(self))]
    GuardRefused {
        /// The transition.
        transition: String,
        /// What is refused, boxed to keep every `Result` with a
        /// `BuildError` small.
        refusal: Box<GuardRefusal>,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A transition's [binding function](crate::binding_function) cannot be asked
    /// as it asks of the transition's arcs and the net's parameters, or is declared
    /// where none may be: see [`BindingFunctionRefusal`], which says what. One on a
    /// transition that fires in batches is refused with its batch.
    #[error("{}{}", .refusal.sentence(Some(.transition)), told_also(self))]
    BindingFunctionRefused {
        /// The transition.
        transition: String,
        /// What is refused, boxed to keep every `Result` with a
        /// `BuildError` small.
        refusal: Box<BindingFunctionRefusal>,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A token [seeded](crate::NetBuilder::seed) in a place has a key its
    /// place refuses: a number with a fraction that is not finite, or a
    /// key function that panics. See [`KeyRefused`].
    #[error("{}{}", followed(self, key_refused_sentence(.place, .key, &None, .why)), told_also(self))]
    SeedKeyRefused {
        /// The place.
        place: String,
        /// The key.
        key: String,
        /// Why the place refuses it.
        why: KeyFault,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A net given to a place, as a [subnet](crate::NetBuilder::subnet_place)
    /// or carried by a [seed](crate::NetBuilder::seed), has a firing
    /// reserved or in flight, in it or in a net inside it. A net comes under
    /// the clock of the net it enters, and the instants of such a firing
    /// are of the clock it went by, so it is refused, as
    /// [`Net::set_clock`](crate::Net::set_clock) is
    /// ([`NetError::InFlight`]).
    #[error("{}{}", own_words(&build_in_flight_pieces(self)), told_also(self))]
    InFlight {
        /// The place.
        place: String,
        /// The first transition with a firing in flight or reserved, in the
        /// net given or the net inside it that `path` names.
        transition: TransitionId,
        /// Its name, for the message.
        name: String,
        /// The first of its firings that is as `reserved` and
        /// `between_tries` say, as [`NetError::InFlight`]'s.
        firing: FiringId,
        /// The way down to the transition from the net given, as
        /// [`NetError::InFlight`]'s `path`.
        path: Vec<PathStep>,
        /// Whether none of its firings is in flight, as
        /// [`NetError::InFlight`]'s.
        reserved: bool,
        /// Whether each of them is between tries, as
        /// [`NetError::InFlight`]'s.
        between_tries: bool,
        /// The way's places and nets by name, as [`NetError::InFlight`]'s.
        names: Option<Box<CarrierNames>>,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A control no widget can show. Never returned by
    /// [`build`](crate::NetBuilder::build), since a
    /// [`Control`](crate::control::Control) is checked as it is made: it is
    /// here so that a function that builds a net, and returns a
    /// `BuildError`, can make its controls with `?`.
    #[error(transparent)]
    Control(#[from] ControlError),
    /// A place that holds no nets was said to hold autonomous or driven ones
    /// ([`autonomous`](crate::NetBuilder::autonomous)).
    ///
    /// Nor may a port of a subnet place
    /// ([`port_of`](crate::NetBuilder::port_of)) be: the nets its tokens carry
    /// have their turns in the subnet, whose definition says it of the port.
    /// Declare the place with [`place_nested`](crate::NetBuilder::place_nested),
    /// say it of a [`subnet_place`](crate::NetBuilder::subnet_place), or
    /// leave it out.
    #[error(
        "place {place:?} holds no nets, so it cannot say whether they are autonomous; autonomous applies to a place declared with place_nested or subnet_place{}",
        told_also(self)
    )]
    NotNested {
        /// The place that was named.
        place: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A place declares two keys of one name with
    /// [`key`](crate::NetBuilder::key).
    ///
    /// A token has one value per key, and a filter asks for a key by name, so two
    /// keys of one name would make a filter ambiguous. Rename one, or drop it. The
    /// first key of that name is the one kept until then.
    #[error(
        "place {place:?} declares the key {name:?} more than once{}",
        told_also(self)
    )]
    DuplicateKeyName {
        /// The place the keys were declared on.
        place: String,
        /// The name given more than once.
        name: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A place that holds nets declares, with
    /// [`key`](crate::NetBuilder::key), a key named `quiescent` or `completed`: the
    /// library gives each token of such a place keys of those names, which say whether
    /// the nets it carries are [quiescent](crate::Net::is_quiescent_deep) and
    /// [completed](crate::Net::completed). A
    /// place that holds no nets may declare one.
    #[error(
        "place {place:?} declares a key {name:?}, a name that the library keeps at a place that \
         holds nets; give the key another name{}",
        told_also(self)
    )]
    ReservedKeyName {
        /// The place the key was declared on.
        place: String,
        /// The key's name.
        name: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A transition asks for a parameter by a name
    /// ([`Param::<T>::named`](crate::Param::named)) that the net was not
    /// given with [`NetBuilder::param`](crate::NetBuilder::param).
    ///
    /// A parameter is not a place: there is no empty state for one to be in,
    /// and a transition function is handed a clone of the value whenever it
    /// fires. So the value has to exist before the net does, and a net that
    /// cannot supply one is refused rather than left to fail at its first
    /// firing. The reverse, a parameter no transition asks for, is fine: it
    /// is a value the net carries, for a guard, a filter or a reader.
    #[error(
        "transition {transition:?} asks for a parameter named {name:?}, which the net does not have{}",
        told_also(self)
    )]
    MissingParam {
        /// The transition that asked for it.
        transition: String,
        /// The name it asked for.
        name: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A transition asks for a parameter by a name the net has, at another type
    /// than the parameter's.
    #[error(
        "transition {transition:?} asks for parameter {name:?} as {asked}, but it is of type \
         {has}{}",
        told_also(self)
    )]
    ParamTypeMismatch {
        /// The transition that asked for it.
        transition: String,
        /// The parameter.
        name: String,
        /// The type asked for, `std::any::type_name::<T>()`.
        asked: &'static str,
        /// The parameter's own type.
        has: &'static str,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// The value a parameter was given is none a save keeps: it cannot be
    /// written as JSON, or does not read back as itself. A parameter is data
    /// ([`param`](crate::NetBuilder::param)). A value set later is refused so
    /// by [`NetError::ParamNotSerializable`]. Nothing here tells the value.
    #[cfg(feature = "serde")]
    #[error("{}{}", param_not_kept_words(.name, .why), told_also(self))]
    ParamNotSerializable {
        /// The net being built, by its id's `Debug` form.
        net: String,
        /// The parameter.
        name: String,
        /// Why, in words.
        why: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// Two parameters were given one name, with
    /// [`param`](crate::NetBuilder::param).
    ///
    /// The name is how a transition, a filter and a command pick a
    /// parameter out, as a place's name is how they pick a place.
    #[error("duplicate parameter name: {name:?}{}", told_also(self))]
    DuplicateParamName {
        /// The name used more than once.
        name: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// Two different designer's functions are given one name in one net,
    /// which is all the wire and a drawing show of either: among its filters,
    /// guards, priorities, selector, timings, deadlines, waits between
    /// tries, placement functions and binding functions, one name stands for
    /// one function. One `Filter` used on several arcs is one function, and
    /// so are two calls of [`Filter::function`](crate::Filter::function)
    /// with one closure expression, or one function by name, what they
    /// capture aside. One function given as functions of two kinds is two, a
    /// filter of one token and one over all included, and so are two guards
    /// of one function that ask for different names.
    #[error("{}{}", one_name_words(.name, .given, .first, .why), told_also(self))]
    DuplicateFunctionName {
        /// The name given to more than one function.
        name: String,
        /// Where the function refused is given.
        given: Box<FunctionUse>,
        /// Where the function that has the name already is given.
        first: Box<FunctionUse>,
        /// Why the two are two functions, in words that follow `but`: `is
        /// another function`; or, of one function given twice, that it is
        /// given as functions of two kinds, which are handed other things,
        /// or asks for or gives other names.
        why: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A designer's function takes the name of a standard function (`equal`
    /// and the other comparisons, `one_of`, `all_of`, `absent`, `present`,
    /// `same_key`), a designer's timing, deadline or wait between tries
    /// that of a standard timing (`after`, `every`, `daily_at`, `doubling`),
    /// or a designer's binding function that of a standard binding function
    /// (`as_much_as_fits`, `declaration_order`, `even_shares`), which a
    /// reader would take for that function.
    #[error(
        "a designer's function is named {name:?}, as a standard function is{}",
        told_also(self)
    )]
    StandardFunctionName {
        /// The name.
        name: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// An input arc is named as one of the net's parameters is: an
    /// input's name and a parameter's are both names a
    /// transition's definition lists its inputs by, as Python's transition
    /// function arguments are. Rename the arc or the parameter.
    #[error(
        "transition {transition:?} has an input arc named {name:?}, as a parameter of the net is{}",
        told_also(self)
    )]
    InputNamedAsParam {
        /// The transition whose arc it is.
        transition: String,
        /// The name the arc and the parameter share.
        name: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A transition consumes nothing, in a net built with
    /// [`assert_no_source_transitions`](crate::NetBuilder::assert_no_source_transitions).
    ///
    /// Such a *source* transition takes no token out of any place when it
    /// fires, so having fired changes nothing about whether it can fire
    /// again, and the net never comes to rest. Non-consuming arcs do not count,
    /// since the read and survey arcs leave their places as
    /// they found them, and a [`Param<T>`](crate::Param) is not a place at all; nor
    /// does a [`ResetArc`](crate::ResetArc) with no least, which takes
    /// every token there is, possibly none, and so does not hold the
    /// transition back on an empty place. Give it a
    /// [`TakeArc`](crate::TakeArc), or a reset arc
    /// [`at_least(1)`](crate::ResetArc::at_least), or drop the assertion:
    /// generators and transitions fed from outside the net are deliberate
    /// sources, and are bounded while the net runs instead.
    #[error(
        "transition {transition:?} consumes nothing, so it could fire forever{}",
        told_also(self)
    )]
    SourceTransition {
        /// The transition.
        transition: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// The net's token flow has a cycle, in a net built with
    /// [`assert_acyclic`](crate::NetBuilder::assert_acyclic).
    ///
    /// Tokens can go round it for ever, so the net has no finish line the
    /// marking is working towards. Break the loop, or drop the assertion: a
    /// net that legitimately runs for ever is bounded while it runs instead.
    #[error("the net's token flow has a cycle: {}{}", path.join(" -> "), told_also(self))]
    Cycle {
        /// The nodes of the cycle by name, from the node the walk closed on
        /// round to itself: the first and the last name are the same one,
        /// and places and transitions alternate in between, but where the
        /// cycle goes through a subnet place from one of its ports to
        /// another: the two ports are named by their subnet place and their
        /// own names, `S/In` and `S/Out`, with `(inside subnet place "S")`
        /// between them.
        path: Vec<String>,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// Two controls were given the same name, which
    /// [`Net::press`](crate::Net::press) would then be unable to tell
    /// apart.
    #[error("duplicate control name: {name:?}{}", told_also(self))]
    DuplicateControlName {
        /// The name used more than once.
        name: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A [launch control](crate::control::Control::launch) whose node is
    /// not a transition of the net that
    /// [waits for its launch](crate::TransitionBuilder::waits_for_launch):
    /// its press could never launch anything.
    #[error(
        "control {control:?} launches {transition}, which is not a transition that waits for its launch{}",
        told_also(self)
    )]
    LaunchControlNode {
        /// The control.
        control: String,
        /// Its transition, by name, or by id for one the net does not have.
        transition: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A [cancel control](crate::control::Control::cancel) whose node is
    /// not a transition of the net that
    /// [waits for its launch](crate::TransitionBuilder::waits_for_launch):
    /// its press could never cancel anything.
    #[error(
        "control {control:?} cancels {transition}, which is not a transition that waits for its launch{}",
        told_also(self)
    )]
    CancelControlNode {
        /// The control.
        control: String,
        /// Its transition, by name, or by id for one the net does not have.
        transition: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// Two [groups](crate::NetBuilder::group) were given the same name. A
    /// group is known to a reader, and to
    /// [`PlaceInfo::group`](crate::PlaceInfo::group), by its name alone, so
    /// names are unique among a net's groups.
    #[error("duplicate group name: {name:?}{}", told_also(self))]
    DuplicateGroupName {
        /// The name used more than once.
        name: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A place was put in a second group with
    /// [`in_group`](crate::NetBuilder::in_group). A node is in one group or in
    /// none, so that a drawing has one frame to draw it in.
    #[error(
        "place {place:?} is put in group {second:?}, but it is in group {first:?} already{}",
        told_also(self)
    )]
    PlaceInTwoGroups {
        /// The place.
        place: String,
        /// The group it was put in first, which it stays in until then.
        first: String,
        /// The group it was put in after that.
        second: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A transition was put in a second group with
    /// [`TransitionBuilder::group`](crate::TransitionBuilder::group), as
    /// [`PlaceInTwoGroups`](BuildError::PlaceInTwoGroups) for a place.
    #[error(
        "transition {transition:?} is put in group {second:?}, but it is in group {first:?} \
         already{}",
        told_also(self)
    )]
    TransitionInTwoGroups {
        /// The transition.
        transition: String,
        /// The group it was put in first, which it stays in until then.
        first: String,
        /// The group it was put in after that.
        second: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A port of one of the net's subnet places, the handle
    /// [`port_of`](crate::NetBuilder::port_of) gave out, was put in a group
    /// with [`in_group`](crate::NetBuilder::in_group). A port is drawn in
    /// its subnet place's box and goes where the box goes: put the subnet
    /// place in the group instead. Inside the subnet, the port is an
    /// ordinary place of the subnet's, and may be in one of its groups.
    #[error(
        "place {place:?} is a port of subnet place {subnet:?}, so it cannot be put in group \
         {group:?}: it is drawn in its subnet place's box{}",
        told_also(self)
    )]
    PortInGroup {
        /// The port.
        place: String,
        /// The subnet place it belongs to.
        subnet: String,
        /// The group it was put in.
        group: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// [`port_of`](crate::NetBuilder::port_of) named a port the subnet does not
    /// have: no place of that name, or one its definition did not mark with
    /// [`port`](crate::NetBuilder::port). Only ports can be reached from outside.
    #[error("subnet place {subnet:?} has no port {port:?}{}", told_also(self))]
    NoSuchPort {
        /// The subnet place asked.
        subnet: String,
        /// The port name that matched no port.
        port: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// [`port_of`](crate::NetBuilder::port_of) asked for a port as one type
    /// and the port holds another. The handle's type is what the outer
    /// net's arcs are checked against, so it has to be the port's.
    #[error(
        "port {port:?} of subnet place {subnet:?} holds {expected}, not {found}{}",
        told_also(self)
    )]
    PortTypeMismatch {
        /// The subnet place asked.
        subnet: String,
        /// The port.
        port: String,
        /// The type the port holds.
        expected: &'static str,
        /// The type it was asked for as.
        found: &'static str,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// [`port`](crate::NetBuilder::port) was given a port of one of this
    /// net's own subnet places. A port is a place of the net that marks it,
    /// an ordinary place or one whose tokens carry nets, so that no arc
    /// crosses two borders: a net around this one reaches a subnet's port
    /// through a port of this net and a transition of this net between the
    /// two.
    #[error(
        "place {place:?} is a port of subnet place {subnet:?}, so it cannot be a port here{}",
        told_also(self)
    )]
    PortIsSubnetPlace {
        /// The port that was marked.
        place: String,
        /// The subnet place it belongs to.
        subnet: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A port of one of the net's subnet places, the handle
    /// [`port_of`](crate::NetBuilder::port_of) gave out, was given an option that
    /// says what the place is: a [`key`](crate::NetBuilder::key), a
    /// [`style`](crate::NetBuilder::style) or
    /// [`styled`](crate::NetBuilder::styled), a
    /// [`place_style`](crate::NetBuilder::place_style), or `serializable` (with the
    /// `serde` feature). What a port is, beyond its tokens, is said by its subnet's
    /// definition, where the port is an ordinary place: give it the option there.
    #[error(
        "place {place:?} is a port of subnet place {subnet:?}, so `{method}` is not called on it \
         here: what a port is, beyond its tokens, is declared in its subnet's definition{}",
        told_also(self)
    )]
    PortOption {
        /// The method called: `"key"`, `"style"`, `"styled"`,
        /// `"place_style"` or `"serializable"`.
        method: &'static str,
        /// The port.
        place: String,
        /// The subnet place it belongs to.
        subnet: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
    /// A transition has an arc on a subnet place, which holds no tokens of
    /// its own: an arc reaches it through one of its ports, and only a read arc can
    /// name the whole subnet. The typed API already refuses this when it compiles,
    /// since a [`SubnetRef`](crate::SubnetRef) is no
    /// [`PlaceRef`](crate::PlaceRef); this is the check behind that.
    #[error(
        "transition {transition:?} has an arc on subnet place {place:?}, which holds no tokens of \
         its own; an arc reaches it through one of its ports, `port_of({place:?}, port)`, and only \
         a read arc can name the whole subnet{}",
        told_also(self)
    )]
    ArcOnSubnetPlace {
        /// The transition whose arc it is.
        transition: String,
        /// The subnet place.
        place: String,
        /// The other faults of the net, in the order declared: see
        /// [the faults of a net](BuildError#the-faults-of-a-net).
        also: Box<Vec<BuildError>>,
    },
}

/// What a [`BuildError::EmptyName`] says was named by the empty string.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Named {
    /// A place, by [`place`](crate::NetBuilder::place),
    /// [`place_no_clone`](crate::NetBuilder::place_no_clone) or
    /// [`place_nested`](crate::NetBuilder::place_nested).
    Place,
    /// A [subnet place](crate::NetBuilder::subnet_place).
    SubnetPlace,
    /// A key that a place [declares](crate::NetBuilder::key).
    Key {
        /// The place, by its name.
        place: String,
    },
    /// A transition.
    Transition,
    /// An arc of a transition, input or output.
    Arc {
        /// The transition, by its name.
        transition: String,
    },
    /// A designer's filter or guard of a transition:
    /// the wire and a drawing know one by its name alone.
    Function {
        /// The transition, by its name.
        transition: String,
    },
    /// A designer's filter of a completion criterion.
    CriterionFunction {
        /// What the criterion is on, in words: its place, or a port of a subnet place.
        on: String,
    },
    /// A transition's placement function
    /// ([`PlacementFunction::placement_function`](crate::PlacementFunction::placement_function)).
    PlacementOf {
        /// The transition, by its name.
        transition: String,
    },
    /// A transition's binding function
    /// ([`BindingFunction::function`](crate::BindingFunction::function)).
    BindingFunctionOf {
        /// The transition, by its name.
        transition: String,
    },
    /// A transition's priority function
    /// ([`Priority::function`](crate::Priority::function)). Not `Priority`,
    /// nor `Timing` and `Selector` below: a variant of a type's name makes the
    /// compiler spell out `petritype::Priority` in its messages.
    PriorityOf {
        /// The transition, by its name.
        transition: String,
    },
    /// A transition's timing function
    /// ([`Timing::function`](crate::timing::Timing::function)).
    TimingOf {
        /// The transition, by its name.
        transition: String,
    },
    /// A transition's net-time deadline function
    /// ([`TransitionBuilder::net_time_deadline`](crate::TransitionBuilder::net_time_deadline)).
    DeadlineOf {
        /// The transition, by its name.
        transition: String,
    },
    /// A transition's wait between tries, a designer's
    /// ([`Timing::wait_function`](crate::timing::Timing::wait_function)).
    WaitOf {
        /// The transition, by its name.
        transition: String,
    },
    /// The net's wait between tries, a designer's
    /// ([`NetBuilder::wait_between_tries`](crate::NetBuilder::wait_between_tries)).
    NetWait,
    /// The net's [selector](crate::NetBuilder::selector).
    NetSelector,
    /// A [group](crate::NetBuilder::group).
    Group,
    /// A [control](crate::NetBuilder::control).
    Control,
    /// A parameter, given with [`param`](crate::NetBuilder::param). Not
    /// `Param`: a variant of that name makes the compiler spell out
    /// `petritype::Param<T>` in its messages.
    Parameter {
        /// The parameter's type, `std::any::type_name::<T>()`.
        type_name: &'static str,
    },
    /// A template, registered for the net's tokens with
    /// `NetBuilder::template` or `NetBuilder::templates`, or built with
    /// `Templates::build` (with the `serde` feature).
    Template,
}

impl std::fmt::Display for Named {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Named::Place => f.write_str("a place"),
            Named::SubnetPlace => f.write_str("a subnet place"),
            Named::Key { place } => write!(f, "a key of place {place:?}"),
            Named::Transition => f.write_str("a transition"),
            Named::Arc { transition } => write!(f, "an arc of transition {transition:?}"),
            Named::CriterionFunction { on } => {
                write!(
                    f,
                    "a designer's function of the completion criterion on {on}"
                )
            }
            Named::Function { transition } => {
                write!(f, "a filter or guard of transition {transition:?}")
            }
            Named::PlacementOf { transition } => {
                write!(f, "the placement function of transition {transition:?}")
            }
            Named::BindingFunctionOf { transition } => {
                write!(f, "the binding function of transition {transition:?}")
            }
            Named::PriorityOf { transition } => {
                write!(f, "the priority function of transition {transition:?}")
            }
            Named::TimingOf { transition } => {
                write!(f, "the timing function of transition {transition:?}")
            }
            Named::DeadlineOf { transition } => {
                write!(
                    f,
                    "the net-time deadline function of transition {transition:?}"
                )
            }
            Named::WaitOf { transition } => {
                write!(f, "the wait between tries of transition {transition:?}")
            }
            Named::NetWait => f.write_str("the net's wait between tries"),
            Named::NetSelector => f.write_str("the net's selector"),
            Named::Group => f.write_str("a group"),
            Named::Control => f.write_str("a control"),
            Named::Parameter { type_name } => write!(f, "a parameter of type {type_name}"),
            Named::Template => f.write_str("a template"),
        }
    }
}

/// Where a net is given a designer's function, by which
/// [`BuildError::DuplicateFunctionName`] names two under one name. Its
/// `Display` says it as a message does, `the guard of transition "Ship"`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum FunctionUse {
    /// A filter an input arc has, alone or within an
    /// [`all_of`](crate::Filter::all_of).
    FilterOf {
        /// The transition, by its name.
        transition: String,
        /// The input arc, by its name.
        arc: String,
    },
    /// The filter of a completion criterion, or one within it.
    FilterOfCriterion {
        /// The place the criterion names, for a port the port's name.
        place: String,
        /// For a port, its subnet place.
        subnet: Option<String>,
    },
    /// A transition's guard, or one within its
    /// [`all_of`](crate::Guard::all_of).
    GuardOf {
        /// The transition, by its name.
        transition: String,
    },
    /// A transition's priority.
    PriorityOf {
        /// The transition, by its name.
        transition: String,
    },
    /// The net's [selector](crate::NetBuilder::selector).
    NetSelector,
    /// A transition's [timing](crate::timing).
    TimingOf {
        /// The transition, by its name.
        transition: String,
    },
    /// A transition's
    /// [net-time deadline](crate::TransitionBuilder::net_time_deadline).
    DeadlineOf {
        /// The transition, by its name.
        transition: String,
    },
    /// A transition's
    /// [wait between tries](crate::TransitionBuilder::wait_between_tries).
    WaitOf {
        /// The transition, by its name.
        transition: String,
    },
    /// The net's [wait between tries](crate::NetBuilder::wait_between_tries).
    NetWait,
    /// A transition's placement function.
    PlacementOf {
        /// The transition, by its name.
        transition: String,
    },
    /// A transition's [binding function](crate::binding_function).
    BindingFunctionOf {
        /// The transition, by its name.
        transition: String,
    },
}

impl FunctionUse {
    /// The kind of function it is given as, in a message: one function
    /// given as functions of two kinds is two functions. A net-time deadline
    /// and a wait between tries are timings.
    pub(crate) fn kind(&self) -> &'static str {
        match self {
            FunctionUse::FilterOf { .. } | FunctionUse::FilterOfCriterion { .. } => "filter",
            FunctionUse::GuardOf { .. } => "guard",
            FunctionUse::PriorityOf { .. } => "priority",
            FunctionUse::NetSelector => "selector",
            FunctionUse::TimingOf { .. }
            | FunctionUse::DeadlineOf { .. }
            | FunctionUse::WaitOf { .. }
            | FunctionUse::NetWait => "timing",
            FunctionUse::PlacementOf { .. } => "placement function",
            FunctionUse::BindingFunctionOf { .. } => "binding function",
        }
    }
}

impl std::fmt::Display for FunctionUse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (what, transition) = match self {
            FunctionUse::FilterOf {
                transition, arc, ..
            } => {
                return write!(f, "input arc {arc:?} of transition {transition:?}");
            }
            FunctionUse::FilterOfCriterion { place, subnet } => {
                let on = crate::completion::on_place(place, subnet.as_deref());
                return write!(f, "the completion criterion on {on}");
            }
            FunctionUse::NetSelector => return f.write_str("the net's selector"),
            FunctionUse::NetWait => return f.write_str("the net's wait between tries"),
            FunctionUse::GuardOf { transition } => ("guard", transition),
            FunctionUse::PriorityOf { transition } => ("priority", transition),
            FunctionUse::TimingOf { transition } => ("timing", transition),
            FunctionUse::DeadlineOf { transition } => ("net-time deadline", transition),
            FunctionUse::WaitOf { transition } => ("wait between tries", transition),
            FunctionUse::PlacementOf { transition } => ("placement function", transition),
            FunctionUse::BindingFunctionOf { transition } => ("binding function", transition),
        };
        write!(f, "the {what} of transition {transition:?}")
    }
}

/// The words of a [`BuildError::DuplicateFunctionName`].
fn one_name_words(name: &str, given: &FunctionUse, first: &FunctionUse, why: &str) -> String {
    let named = match given {
        FunctionUse::FilterOf { .. } | FunctionUse::FilterOfCriterion { .. } => {
            "has a filter named"
        }
        _ => "is named",
    };
    format!(
        "{given} {named} {name:?}, as a function of {first} is, but {why}; a name names one \
         function in a net, among its filters, guards, priorities, selector, timings, deadlines, \
         waits between tries, placement functions and binding functions: name the two apart"
    )
}

/// What a transition's guard cannot ask of its arcs, refused when the net is
/// built ([`BuildError::GuardRefused`]): an `all_of` with nothing in it, a
/// [designer's guard](crate::Guard::function) that asks for what the
/// transition and the net cannot hand it, or a
/// [`same_key`](crate::Guard::same_key) that cannot pair through the key
/// index.
///
/// `#[non_exhaustive]`: match with a `_` arm.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum GuardRefusal {
    /// `all_of` with no guards.
    #[error("all_of has no guards")]
    EmptyAllOf,
    /// A designer's guard that names nothing: handed nothing, it would
    /// give one answer always.
    #[error(
        "guard {name:?} asks for nothing, so it gives one answer always; it names the input \
         arcs and parameters it asks for"
    )]
    HandedNothing {
        /// The guard's name.
        name: String,
    },
    /// A designer's guard that names one input twice.
    #[error("guard {guard:?} asks for {name:?} twice")]
    AskedTwice {
        /// The guard's name.
        guard: String,
        /// The name it asks for twice.
        name: String,
    },
    /// A designer's guard that names neither an input arc of its
    /// transition nor a parameter of the net.
    #[error(
        "guard {guard:?} asks for {name:?}, which is neither an input arc of the transition nor \
         a parameter of the net"
    )]
    NoSuchInput {
        /// The guard's name.
        guard: String,
        /// The name it asks for.
        name: String,
    },
    /// A designer's guard that names an inhibitor arc, which hands nothing.
    #[error("guard {guard:?} asks for inhibitor arc {arc:?}, which hands nothing")]
    AsksForInhibitor {
        /// The guard's name.
        guard: String,
        /// The inhibitor arc.
        arc: String,
    },
    /// A designer's guard whose argument for an input is not what that
    /// input hands a guard: `&T` for an arc of one token or a parameter,
    /// `&[&T]` for an arc of a count or of all, `T` the type of its tokens
    /// or of the parameter.
    #[error(
        "guard {guard:?} asks for {input:?} as `{asked}`, but {input:?} hands a guard `{hands}`"
    )]
    TypeMismatch {
        /// The guard's name.
        guard: String,
        /// The input, by the name the guard asks for it by.
        input: String,
        /// What the input hands a guard, `&T` or `&[&T]`.
        hands: String,
        /// What the guard's function takes, `&T` or `&[&T]`.
        asked: String,
    },
    /// `same_key` names an arc the transition has no input arc of that
    /// name for, or one of its parameters.
    #[error("same_key names {arc:?}, which is no input arc of the transition")]
    NoSuchArc {
        /// The name.
        arc: String,
    },
    /// `same_key` names one arc on both sides.
    #[error("same_key pairs arc {arc:?} with itself")]
    SameArcTwice {
        /// The arc.
        arc: String,
    },
    /// `same_key` names an inhibitor arc, which hands nothing to pair.
    #[error("same_key names inhibitor arc {arc:?}, which hands no token")]
    Inhibitor {
        /// The arc.
        arc: String,
    },
    /// `same_key` names an arc that hands a list rather than one token: an
    /// arc that takes or reads all, or one that declares
    /// [`list_of`](crate::TakeArc::list_of), a 1 included.
    #[error(
        "same_key names arc {arc:?}, which hands a list rather than one token: same_key pairs \
         a take or a read arc that declares no list_of, so leave list_of out, a 1 included"
    )]
    NotOneToken {
        /// The arc.
        arc: String,
    },
    /// On a transition that [fires in batches](crate::TransitionBuilder::batch),
    /// `same_key` names an arc that hands more than one token a time: an
    /// arc that takes or reads all, or one that declares a list of more
    /// than 1.
    #[error(
        "same_key names arc {arc:?}, which hands more than one token a time: on a transition \
         that fires in batches, same_key pairs an arc that takes and declares list_of(1) with \
         another such arc, or with a read arc of one token, which declares no list"
    )]
    NotOneTokenATime {
        /// The arc.
        arc: String,
    },
    /// On a transition that [fires in batches](crate::TransitionBuilder::batch),
    /// `same_key` names a read arc that declares a list, `list_of(1)`
    /// included: the read arc it pairs reads one token and declares none.
    #[error(
        "same_key names read arc {arc:?}, which declares a list: on a transition that fires in \
         batches, same_key pairs an arc that takes and declares list_of(1) with another such \
         arc, or with a read arc of one token, which declares no list"
    )]
    ReadArcOfAList {
        /// The arc.
        arc: String,
    },
    /// On a transition that [fires in batches](crate::TransitionBuilder::batch),
    /// `same_key` pairs two arcs neither of which takes a list of 1: two
    /// read arcs of one token.
    #[error(
        "same_key pairs arcs {first:?} and {second:?}, neither of which takes a list of 1: on a \
         transition that fires in batches, same_key pairs an arc that takes and declares \
         list_of(1) with another such arc, or with a read arc of one token, which declares no \
         list"
    )]
    NoListOfOne {
        /// The first arc named.
        first: String,
        /// The second.
        second: String,
    },
    /// An arc paired on through one `same_key` and paired from through
    /// another: the later arc of one pair and the earlier of another.
    #[error("same_key pairs arc {arc:?} on another arc, and another arc on it")]
    Chain {
        /// The arc.
        arc: String,
    },
    /// An arc paired on by two other arcs: each arc is looked up by the
    /// value of one earlier arc at most, though by several of its keys.
    #[error("arc {arc:?} is paired on by two arcs; it is looked up by one at most")]
    PairedOnTwice {
        /// The arc.
        arc: String,
    },
    /// `same_key` names a key its arc's place does not declare.
    #[error("place {place:?} of arc {arc:?} declares no key {key:?}")]
    KeyNotDeclared {
        /// The arc.
        arc: String,
        /// Its place.
        place: String,
        /// The key.
        key: String,
    },
    /// `same_key` names the key `quiescent` or `completed` of a place that holds nets,
    /// which changes with no token changed: only the filter of an arc and a query
    /// read it.
    #[error(
        "guard \"same_key\" pairs by key {key:?} of place {place:?}, which only the filter of an \
         arc or a query reads"
    )]
    KeyOfFiltersAlone {
        /// The place.
        place: String,
        /// The key.
        key: String,
    },
    /// `same_key` on a key that is a number with a fraction, which is
    /// compared by order only.
    #[error("same_key compares key {key:?} of place {place:?} for equality, but it has a fraction")]
    EqualityOnFraction {
        /// The place.
        place: String,
        /// The key.
        key: String,
    },
    /// `same_key` on two keys of different kinds, which are never equal.
    #[error("same_key compares key {first:?}, {first_kind}, with key {second:?}, {second_kind}")]
    KindsDiffer {
        /// The first key, as written.
        first: String,
        /// Its kind.
        first_kind: KeyKind,
        /// The second key.
        second: String,
        /// Its kind.
        second_kind: KeyKind,
    },
}

/// What [`LevelBuilder::build`](crate::LevelBuilder::build) answers for
/// figures that contradict each other, which no place's level has: every
/// reason, in the order `build` tells them. A level the engine hands a
/// function is never refused so.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LevelRefused<Q = i64> {
    /// Each reason, one at least.
    pub reasons: Vec<LevelRefusal<Q>>,
}

impl<Q: Quantity> fmt::Display for LevelRefused<Q> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (at, reason) in self.reasons.iter().enumerate() {
            if at > 0 {
                f.write_str(ALSO)?;
            }
            write!(f, "{reason}")?;
        }
        Ok(())
    }
}

impl<Q: Quantity> std::error::Error for LevelRefused<Q> {}

/// One reason a level made by hand is refused for ([`LevelRefused`]).
///
/// `#[non_exhaustive]`: match with a `_` arm.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LevelRefusal<Q = i64> {
    /// A figure is an infinity or not a number.
    NotFinite {
        /// Which, by its field's name.
        figure: &'static str,
        /// What it was given.
        value: Q,
    },
    /// A figure is below 0, and is not what is present, the minimum or the
    /// capacity.
    BelowZero {
        /// Which, by its field's name.
        figure: &'static str,
        /// What it was given.
        value: Q,
    },
    /// The capacity is below the minimum, which no place declares.
    InvalidCapacity {
        /// The capacity given.
        capacity: Q,
        /// The minimum given.
        minimum: Q,
    },
    /// What is present is more than the capacity.
    PresentOverCapacity {
        /// What is present.
        amount: Q,
        /// The capacity.
        capacity: Q,
    },
    /// What is present and out is more than the capacity, in whole numbers.
    OverCapacity {
        /// What is present.
        amount: Q,
        /// What is out.
        out: Q,
        /// The capacity.
        capacity: Q,
    },
    /// Room is coming to a place without a capacity, where none is
    /// reserved.
    ComingWithoutCapacity {
        /// What was given as coming.
        coming: Q,
    },
    /// The relative tolerance is less than 1e-9, the least that a place may
    /// declare.
    RelativeToleranceTooSmall {
        /// The relative tolerance given.
        relative_tolerance: Q,
        /// The least.
        least: Q,
    },
    /// The relative tolerance is no share: it is 1 or more.
    RelativeToleranceNoShare {
        /// The relative tolerance given.
        relative_tolerance: Q,
    },
    /// What the two tolerances allow at the capacity and the minimum is not
    /// less than half of the one less the other, so that one number could be
    /// the same amount as both.
    TolerancesTooLarge {
        /// The absolute tolerance given.
        absolute_tolerance: Q,
        /// The relative tolerance given.
        relative_tolerance: Q,
        /// The difference they allow there.
        allowed: Q,
        /// The capacity.
        capacity: Q,
        /// The minimum.
        minimum: Q,
    },
    /// What is available is not what is present above the larger of the
    /// minimum and what is being read.
    AvailableDiffers {
        /// What was given as available.
        available: Q,
        /// What is present.
        amount: Q,
        /// The minimum.
        minimum: Q,
        /// What is being read, `None` for nothing.
        reading: Option<Q>,
        /// What these leave available.
        expected: Q,
    },
    /// The room is not the capacity less what is present, out and coming,
    /// nor 0 where those are more: any number without a capacity, among them.
    RoomDiffers {
        /// The room stated: `Some`, one left out being worked out.
        room: Option<Q>,
        /// The room the other figures leave.
        expected: Option<Q>,
    },
}

impl<Q: Quantity> fmt::Display for LevelRefusal<Q> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            LevelRefusal::NotFinite { figure, value } => write!(
                f,
                "a level says that {}",
                QuantityContradiction::NotFinite {
                    what: figure_words(figure),
                    value
                }
            ),
            LevelRefusal::BelowZero { figure, value } => write!(
                f,
                "a level says that {} is {}: only what is present, the minimum and the capacity \
                 may be below 0",
                figure_words(figure),
                value.text()
            ),
            LevelRefusal::InvalidCapacity { capacity, minimum } => write!(
                f,
                "a level of capacity {} and minimum {}: no minimum is above the capacity",
                capacity.text(),
                minimum.text()
            ),
            LevelRefusal::PresentOverCapacity { amount, capacity } => write!(
                f,
                "a level of {} present is over its capacity of {}",
                amount.text(),
                capacity.text()
            ),
            LevelRefusal::OverCapacity {
                amount,
                out,
                capacity,
            } => write!(
                f,
                "a level of {} present and {} out is over its capacity of {}: a place holds both \
                 within it",
                amount.text(),
                out.text(),
                capacity.text()
            ),
            LevelRefusal::ComingWithoutCapacity { coming } => write!(
                f,
                "a level without a capacity has {} coming: room is reserved under a capacity alone",
                coming.text()
            ),
            LevelRefusal::RelativeToleranceTooSmall {
                relative_tolerance: relative,
                least,
            } => write!(
                f,
                "a level says that {}",
                QuantityContradiction::RelativeToleranceTooSmall { relative, least }
            ),
            LevelRefusal::RelativeToleranceNoShare {
                relative_tolerance: relative,
            } => write!(
                f,
                "a level says that {}",
                QuantityContradiction::RelativeToleranceNoShare { relative }
            ),
            LevelRefusal::TolerancesTooLarge {
                absolute_tolerance: absolute,
                relative_tolerance: relative,
                allowed,
                capacity,
                minimum,
            } => write!(
                f,
                "a level says that {}",
                QuantityContradiction::TolerancesTooLarge {
                    absolute,
                    relative,
                    allowed,
                    capacity,
                    minimum
                }
            ),
            LevelRefusal::AvailableDiffers {
                available,
                amount,
                minimum,
                reading,
                expected,
            } => {
                let (amount, minimum) = (amount.text(), minimum.text());
                let (has, floor) = match reading {
                    None => (format!("{amount} present and minimum {minimum}"), "minimum"),
                    Some(read) => (
                        format!(
                            "{amount} present, minimum {minimum} and {} being read",
                            read.text()
                        ),
                        "minimum and what is being read",
                    ),
                };
                write!(
                    f,
                    "a level of {has} has {} available, what is present above its {floor}, not {}",
                    expected.text(),
                    available.text()
                )
            }
            LevelRefusal::RoomDiffers {
                room: Some(room),
                expected: None,
            } => write!(
                f,
                "a level without a capacity has a room of {}: room is under a capacity alone",
                room.text()
            ),
            LevelRefusal::RoomDiffers { room, expected } => {
                let said = |room: Option<Q>| room.map_or_else(|| "none".to_owned(), Q::text);
                write!(
                    f,
                    "a level has a room of {}, its capacity less what is present, out and coming, \
                     not {}",
                    said(expected),
                    said(room)
                )
            }
        }
    }
}

impl<Q: Quantity> std::error::Error for LevelRefusal<Q> {}

impl<Q: Quantity> LevelRefusal<Q> {
    /// A level's refusal for `found`, a contradiction of its tolerances that no
    /// figure is refused for itself; `None` for any other.
    pub(crate) fn of_a_tolerance(found: QuantityContradiction<Q>) -> Option<Self> {
        match found {
            QuantityContradiction::RelativeToleranceTooSmall { relative, least } => {
                Some(LevelRefusal::RelativeToleranceTooSmall {
                    relative_tolerance: relative,
                    least,
                })
            }
            QuantityContradiction::RelativeToleranceNoShare { relative } => {
                Some(LevelRefusal::RelativeToleranceNoShare {
                    relative_tolerance: relative,
                })
            }
            QuantityContradiction::TolerancesTooLarge {
                absolute,
                relative,
                allowed,
                capacity,
                minimum,
            } => Some(LevelRefusal::TolerancesTooLarge {
                absolute_tolerance: absolute,
                relative_tolerance: relative,
                allowed,
                capacity,
                minimum,
            }),
            _ => None,
        }
    }
}

/// What a message calls the figure of a level whose field is `figure`.
fn figure_words(figure: &str) -> &'static str {
    match figure {
        "amount" => "what is present",
        "out" => "what is out",
        "coming" => "what is coming",
        "minimum" => "the minimum",
        "capacity" => "the capacity",
        "available" => "what is available",
        "room" => "the room",
        "absolute_tolerance" => "the absolute tolerance",
        "relative_tolerance" => "the relative tolerance",
        _ => "what is being read",
    }
}

/// What a transition's [binding function](crate::binding_function) is
/// refused for when the net is built
/// ([`BuildError::BindingFunctionRefused`]), each in the order the build
/// checks it: one on a transition that fires in batches; one that asks for
/// nothing; a name asked for twice; then, for each name it asks for in
/// order, one that is no arc of its transition and no parameter of the
/// net, one that names two things it could be handed, an inhibitor arc,
/// candidates asked of what is no input arc that takes, an arc of all
/// asked for other than as candidates, an arc of all it decides that has a
/// filter over all or whose number a reach entry follows, a survey it reads
/// beside an arc of all or an arc it decides on its place, and a type that
/// is not what the name hands it; then an arc it decides that a `same_key`
/// pairs; and last, what it gives: a name given twice, one that is no arc
/// it decides, tokens of another type than the arc's, and an arc it decides
/// that it does not give. A standard one is refused for an arc it names
/// twice, a name that is no input arc of its transition or one that does
/// not take all, no arc of all to decide, and an arc it decides with a
/// filter over all or whose number a reach entry follows.
///
/// Its `Display` names the function; the [`BuildError`] names its
/// transition too.
///
/// `#[non_exhaustive]`: match with a `_` arm.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum BindingFunctionRefusal {
    /// It is declared on a transition that fires in batches
    /// ([`TransitionBuilder::batch`](crate::TransitionBuilder::batch)),
    /// whose arcs take a number of tokens each time and none all.
    OnBatch {
        /// The function's name.
        function: String,
    },
    /// It asks for nothing: handed nothing, it would give one answer
    /// always.
    HandedNothing {
        /// The function's name.
        function: String,
    },
    /// It asks for one name twice.
    AskedTwice {
        /// The function's name.
        function: String,
        /// The name it asks for twice.
        name: String,
    },
    /// It asks for a name that is no arc of its transition and no
    /// parameter of the net.
    NoSuchInput {
        /// The function's name.
        function: String,
        /// The name it asks for.
        name: String,
    },
    /// It asks for a name that is both an input arc and an output arc into
    /// another place, so it could be handed either.
    InputAndOutput {
        /// The function's name.
        function: String,
        /// The name both arcs have.
        name: String,
        /// The input arc's place.
        from: String,
        /// The output arc's place.
        into: String,
    },
    /// It asks for a name that is both an output arc and a parameter of
    /// the net, so it could be handed either.
    OutputAndParameter {
        /// The function's name.
        function: String,
        /// The name the arc and the parameter have.
        name: String,
        /// The output arc's place.
        into: String,
    },
    /// It asks for an inhibitor arc, which hands nothing.
    AsksForInhibitor {
        /// The function's name.
        function: String,
        /// The inhibitor arc.
        arc: String,
        /// Whether it asks for the arc as candidates.
        as_candidates: bool,
    },
    /// It asks for the candidates of a read arc or a survey arc, whose
    /// tokens the engine picks or the firing's takes leave: it decides
    /// only arcs that take.
    CandidatesOfRead {
        /// The function's name.
        function: String,
        /// The arc.
        arc: String,
        /// Whether the arc is a survey arc, which reads all.
        survey: bool,
    },
    /// It asks for the candidates of an output arc, which hands the level
    /// of its place.
    CandidatesOfOutput {
        /// The function's name.
        function: String,
        /// The output arc.
        arc: String,
        /// Its place.
        into: String,
    },
    /// It asks for the candidates of a parameter of the net.
    CandidatesOfParameter {
        /// The function's name.
        function: String,
        /// The parameter.
        name: String,
    },
    /// It asks for an input arc that takes all other than as candidates:
    /// it decides each arc of all it names, since what the arc would take
    /// otherwise depends on its own answer.
    AllNotAsCandidates {
        /// The function's name.
        function: String,
        /// The arc.
        arc: String,
    },
    /// An arc it decides has a filter over all, which would choose its
    /// tokens too.
    FilterOverAll {
        /// The function's name.
        function: String,
        /// The arc.
        arc: String,
        /// The filter over all's name.
        filter: String,
    },
    /// It decides an arc of all whose number an entry of another arc's
    /// reach follows: it is handed no level in a carried net.
    FollowedByReach {
        /// The function's name.
        function: String,
        /// The arc it decides.
        arc: String,
        /// The carried net's place the reach entry names.
        reach: String,
        /// The input arc whose reach it is.
        reaching: String,
    },
    /// It asks for a survey arc on a place where an arc of all of its
    /// transition, or an arc it decides, takes: the survey reads what the
    /// firing's takes leave, which depends on its own answer.
    SurveyBesideTake {
        /// The function's name.
        function: String,
        /// The survey arc.
        arc: String,
        /// Its place.
        place: String,
        /// The first arc declared that takes there.
        takes: String,
        /// Whether that arc takes a number whose tokens the function
        /// picks, rather than all.
        picks: bool,
    },
    /// It decides an input arc that a `same_key` of the guard pairs: the
    /// engine would look its partner up before the function picks it.
    PairedBySameKey {
        /// The function's name.
        function: String,
        /// The arc it decides.
        arc: String,
        /// The key the `same_key` pairs it by.
        key: String,
        /// The arc the `same_key` pairs it with.
        other: String,
    },
    /// Its argument for a name is not what that name hands it:
    /// `Candidates<'_, T>` for an arc it decides, `&T` or `&[&T]` for an
    /// arc the engine picks, `&Level<i64>` for an output arc, `&T` for a
    /// parameter.
    TypeMismatch {
        /// The function's name.
        function: String,
        /// The name it asks for.
        input: String,
        /// What the name hands it.
        hands: String,
        /// What its argument is.
        asked: String,
    },
    /// It asks for an amount it gives itself.
    AsksForItsAmount {
        /// The function's name.
        function: String,
        /// The amount.
        name: String,
    },
    /// It gives one arc, or one amount, twice.
    GivesTwice {
        /// The function's name.
        function: String,
        /// The name.
        name: String,
    },
    /// It gives a name that is no arc it decides and no amount its
    /// transition's arcs name.
    GivesUndecided {
        /// The function's name.
        function: String,
        /// The name it gives.
        name: String,
        /// The arcs it decides, in the order it asks for them.
        decides: Vec<String>,
        /// The amounts its transition's arcs name, in the order declared, input
        /// arcs first.
        amounts: Vec<String>,
    },
    /// It gives tokens of another type than its arc's candidates.
    GivesTypeMismatch {
        /// The function's name.
        function: String,
        /// The arc.
        arc: String,
        /// What it answers for the arc, `Vec<&U>`.
        gives: String,
        /// The type of the arc's candidates, `T`.
        holds: String,
    },
    /// It decides an arc it does not give.
    NotGiven {
        /// The function's name.
        function: String,
        /// The arc.
        arc: String,
        /// The arcs it decides, in the order it asks for them.
        decides: Vec<String>,
    },
    /// A standard one names one arc twice.
    NamedTwice {
        /// The function's name.
        function: String,
        /// The arc.
        arc: String,
    },
    /// A standard one names what is no input arc of its transition.
    NoSuchArc {
        /// The function's name.
        function: String,
        /// The name.
        name: String,
    },
    /// A standard one names an input arc that does not take all: it decides
    /// only input arcs that take all.
    NotAnArcOfAll {
        /// The function's name.
        function: String,
        /// The arc.
        arc: String,
        /// What the arc is: at a quantitative place, as an arc of tokens
        /// that does the same.
        kind: crate::arc::ArcKind,
    },
    /// A standard one names no arc, so it decides every input arc of its
    /// transition that takes all, and its transition has none.
    NoArcOfAll {
        /// The function's name.
        function: String,
    },
}

impl BindingFunctionRefusal {
    /// The refusal in words, the function named with its transition where
    /// `transition` is given.
    pub(crate) fn sentence(&self, transition: Option<&String>) -> String {
        use BindingFunctionRefusal as R;
        let said = |function: &str| match transition {
            Some(transition) => {
                format!("the binding function {function:?} of transition {transition:?}")
            }
            None => format!("the binding function {function:?}"),
        };
        let listed = |decides: &[String]| {
            if decides.is_empty() {
                String::from("none")
            } else {
                decides
                    .iter()
                    .map(|name| format!("{name:?}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        };
        match self {
            R::OnBatch { function } => {
                let fires = match transition {
                    Some(transition) => format!("transition {transition:?}"),
                    None => String::from("its transition"),
                };
                format!(
                    "{fires} fires in batches and declares the binding function {function:?}; a \
                     batch transition declares none: no arc of it takes all, and a binding \
                     function's choice of tokens is not defined for each time of a batch firing"
                )
            }
            R::HandedNothing { function } => format!(
                "{} asks for nothing, so it gives one answer always; it names the input arcs and \
                 parameters it asks for as its arguments. It names each arc of all it decides, \
                 and what it reads",
                said(function)
            ),
            R::AskedTwice { function, name } => {
                format!("{} asks for {name:?} twice", said(function))
            }
            R::NoSuchInput { function, name } => format!(
                "{} asks for {name:?}, which is neither an arc of the transition nor a parameter \
                 of the net",
                said(function)
            ),
            R::InputAndOutput {
                function,
                name,
                from,
                into,
            } => format!(
                "{} asks for {name:?}, which names both input arc {name:?}, from place {from:?}, \
                 and output arc {name:?}, into place {into:?}, so it could be handed either: name \
                 the two arcs apart",
                said(function)
            ),
            R::OutputAndParameter {
                function,
                name,
                into,
            } => format!(
                "{} asks for {name:?}, which names both output arc {name:?}, into place {into:?}, \
                 and a parameter of the net, so it could be handed either: name the arc or the \
                 parameter otherwise",
                said(function)
            ),
            R::AsksForInhibitor {
                function,
                arc,
                as_candidates,
            } => format!(
                "{} asks for {arc:?}{}, an inhibitor arc, which hands nothing; a binding function \
                 is handed the tokens of the arcs that take or read, the candidates of the arcs \
                 it decides, the levels of the places of the arcs it names and the net's \
                 parameters",
                said(function),
                if *as_candidates { " as Candidates" } else { "" }
            ),
            R::CandidatesOfRead {
                function,
                arc,
                survey,
            } => format!(
                "{} asks for {arc:?} as Candidates, but it is {}: a binding function decides only \
                 arcs that take. Take it as a guard takes the arc",
                said(function),
                if *survey {
                    "a survey arc, which reads what the firing's takes leave"
                } else {
                    "a read arc, which reads the tokens the engine picks"
                }
            ),
            R::CandidatesOfOutput {
                function,
                arc,
                into,
            } => format!(
                "{} asks for {arc:?}, output arc {arc:?} into place {into:?}, as Candidates; an \
                 output arc hands the Level of its place, and only an input arc that takes is \
                 handed candidates",
                said(function)
            ),
            R::CandidatesOfParameter { function, name } => format!(
                "{} asks for {name:?}, a parameter of the net, as Candidates; only an input arc \
                 that takes is handed candidates: take it as &T, the parameter's type",
                said(function)
            ),
            R::AllNotAsCandidates { function, arc } => format!(
                "{} asks for {arc:?}, input arc {arc:?}, which takes all, as other than \
                 Candidates; a binding function decides each arc of all it names, handed its \
                 candidates, since what the arc would take otherwise depends on the function's \
                 own answer: take it as Candidates<'_, T>",
                said(function)
            ),
            R::FilterOverAll {
                function,
                arc,
                filter,
            } => {
                let of = transition
                    .map(|transition| format!(" of transition {transition:?}"))
                    .unwrap_or_default();
                format!(
                    "input arc {arc:?}{of} has the filter over all {filter:?}, and {} decides it; \
                     only one of them chooses the arc's tokens: give the arc a filter of one \
                     token, or leave the choice to the binding function",
                    said(function)
                )
            }
            R::FollowedByReach {
                function,
                arc,
                reach,
                reaching,
            } => format!(
                "{} decides input arc {arc:?}, whose number the reach of {reach:?} on input arc \
                 {reaching:?} follows; a binding function decides no arc of all whose number a \
                 reach entry follows, since it is handed no level in a carried net",
                said(function)
            ),
            R::SurveyBesideTake {
                function,
                arc,
                place,
                takes,
                picks,
            } => format!(
                "{} asks for {arc:?}, a survey arc on place {place:?}, where input arc {takes:?} \
                 {}: the survey reads what the firing's takes leave, and so what the function's \
                 own answer leaves, which it cannot be handed before it answers",
                said(function),
                if *picks {
                    "takes the tokens it picks"
                } else {
                    "takes all"
                }
            ),
            R::PairedBySameKey {
                function,
                arc,
                key,
                other,
            } => format!(
                "{} decides input arc {arc:?}, which the guard's same_key pairs by its key \
                 {key:?} with input arc {other:?}; an arc whose tokens the binding function picks \
                 is paired by no same_key: pair the tokens in the binding function, or leave the \
                 arc to the engine",
                said(function)
            ),
            R::TypeMismatch {
                function,
                input,
                hands,
                asked,
            } => format!(
                "{} asks for {input:?} as `{asked}`, but {input:?} hands a binding function \
                 `{hands}`",
                said(function)
            ),
            R::AsksForItsAmount { function, name } => format!(
                "{} asks for {name:?}, an amount it gives: it answers it by that name, and is \
                 handed the arcs that move it",
                said(function)
            ),
            R::GivesTwice { function, name } => {
                format!("{} gives {name:?} twice", said(function))
            }
            R::GivesUndecided {
                function,
                name,
                decides,
                amounts,
            } if !amounts.is_empty() => format!(
                "{} gives {name:?}, which is no arc it decides and no amount of its transition; it \
                 gives the tokens of each arc it asks for as Candidates and the amounts its \
                 transition's arcs name, and nothing else. The arcs it decides: {}. The amounts it \
                 gives: {}",
                said(function),
                listed(decides),
                listed(amounts)
            ),
            R::GivesUndecided {
                function,
                name,
                decides,
                ..
            } => format!(
                "{} gives {name:?}, which is no arc it decides; it gives the tokens of each arc it \
                 asks for as Candidates, and of no other. The arcs it decides: {}",
                said(function),
                listed(decides)
            ),
            R::GivesTypeMismatch {
                function,
                arc,
                gives,
                holds,
            } => format!(
                "{} gives {arc:?} as `{gives}`, but the candidates of input arc {arc:?} are \
                 `{holds}`",
                said(function)
            ),
            R::NotGiven {
                function,
                arc,
                decides,
            } => format!(
                "{} gives no tokens for input arc {arc:?}, which it decides; it gives the tokens \
                 of each arc it decides. The arcs it decides: {}",
                said(function),
                listed(decides)
            ),
            R::NamedTwice { function, arc } => format!(
                "{} names the arc {arc:?} twice; it names each arc it decides once",
                said(function)
            ),
            R::NoSuchArc { function, name } => format!(
                "{} names {name:?}, which is no input arc of the transition",
                said(function)
            ),
            R::NotAnArcOfAll {
                function,
                arc,
                kind,
            } => format!(
                "{} names {} {arc:?}, which does not take all; a standard binding function \
                 decides only input arcs that take all",
                said(function),
                arc_words(*kind)
            ),
            R::NoArcOfAll { function } => format!(
                "{} names no arc, so it decides every input arc of the transition that takes \
                 all, and it has none",
                said(function)
            ),
        }
    }
}

/// [`BuildError::ArcsOfAllShareRoom`] in words: where the transition has a
/// binding function, `binding_function` names it.
fn room_shared_words(
    transition: &str,
    (arcs, capped): (&[String], [bool; 2]),
    place: &str,
    capacity: u32,
    binding_function: Option<&str>,
) -> String {
    let (first, second) = match arcs {
        [first, second, ..] => (first.as_str(), second.as_str()),
        _ => ("", ""),
    };
    let settle = match binding_function {
        Some(function) => {
            format!("let its binding function {function:?} decide one of them, or both")
        }
        None => format!(
            "declare a binding function that decides them: \
             BindingFunction::declaration_order(&[]) or BindingFunction::even_shares(&[]), or \
             BindingFunction::as_much_as_fits({first:?}) to decide one and leave the other the \
             rest"
        ),
    };
    let left = if capped == [false; 2] {
        format!("reset arcs {first:?} and {second:?}")
    } else {
        let [one, other] = capped.map(|capped| if capped { "input arc" } else { "reset arc" });
        format!("{one} {first:?} and {other} {second:?}")
    };
    format!(
        "transition {transition:?} leaves {left} to the default, and \
         output arcs into place {place:?}, which has a capacity of {capacity}, follow the numbers \
         of both, so how its room is shared between them is not settled: {settle}"
    )
}

/// An input arc for a message, by the literature's name for what it does:
/// a reset arc takes all, an input arc a number, or all up to a most, since
/// the literature's reset arc takes everything, a survey arc reads all, a read
/// arc a number, and an inhibitor arc counts.
fn arc_words(kind: crate::arc::ArcKind) -> &'static str {
    use crate::arc::{Count, Does};
    match (kind.does, kind.count) {
        (Does::Inhibit, _) => "inhibitor arc",
        (Does::Take, Count::All { at_most: None, .. }) => "reset arc",
        (Does::Take, _) => "input arc",
        (Does::Read, Count::All { .. }) => "survey arc",
        (_, _) => "read arc",
    }
}

impl std::fmt::Display for BindingFunctionRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.sentence(None))
    }
}

impl std::error::Error for BindingFunctionRefusal {}

/// What a designer's priority function or selector asks for that cannot be
/// handed to it: refused when the net is built
/// ([`BuildError::PriorityRefused`], [`BuildError::SelectorRefused`]). A
/// designer's guard is refused the same, as its [`GuardRefusal`].
///
/// `#[non_exhaustive]`: match with a `_` arm.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum FunctionRefusal {
    /// A priority function that names nothing: handed nothing, it would
    /// give one answer always, which is a number.
    #[error(
        "function {function:?} asks for nothing, so it gives one answer always; give a number \
         instead, or name the input arcs and parameters it asks for"
    )]
    HandedNothing {
        /// The function's name.
        function: String,
    },
    /// A function that names one input twice.
    #[error("function {function:?} asks for {name:?} twice")]
    AskedTwice {
        /// The function's name.
        function: String,
        /// The name it asks for twice.
        name: String,
    },
    /// A priority function that names neither an input arc of its
    /// transition nor a parameter of the net.
    #[error(
        "function {function:?} asks for {name:?}, which is neither an input arc of the \
         transition nor a parameter of the net"
    )]
    NoSuchInput {
        /// The function's name.
        function: String,
        /// The name it asks for.
        name: String,
    },
    /// A selector that names what is not a parameter of the net: a selector
    /// is handed no arcs.
    #[error("function {function:?} asks for {name:?}, which is not a parameter of the net")]
    NoSuchParameter {
        /// The function's name.
        function: String,
        /// The name it asks for.
        name: String,
    },
    /// A priority function that names an inhibitor arc, which hands
    /// nothing.
    #[error("function {function:?} asks for inhibitor arc {arc:?}, which hands nothing")]
    AsksForInhibitor {
        /// The function's name.
        function: String,
        /// The inhibitor arc.
        arc: String,
    },
    /// A function whose argument for an input is not what that input hands
    /// it: `&T` for an arc of one token or a parameter, `&[&T]` for an arc
    /// of a count or of all, `T` the type of its tokens or of the
    /// parameter.
    #[error(
        "function {function:?} asks for {input:?} as `{asked}`, but {input:?} hands a function \
         `{hands}`"
    )]
    TypeMismatch {
        /// The function's name.
        function: String,
        /// The input, by the name the function asks for it by.
        input: String,
        /// What the input hands a function, `&T` or `&[&T]`.
        hands: String,
        /// What the function takes, `&T` or `&[&T]`.
        asked: String,
    },
}

impl From<FunctionRefusal> for GuardRefusal {
    fn from(refusal: FunctionRefusal) -> GuardRefusal {
        match refusal {
            FunctionRefusal::HandedNothing { function } => {
                GuardRefusal::HandedNothing { name: function }
            }
            FunctionRefusal::AskedTwice { function, name } => GuardRefusal::AskedTwice {
                guard: function,
                name,
            },
            FunctionRefusal::NoSuchInput { function, name }
            | FunctionRefusal::NoSuchParameter { function, name } => GuardRefusal::NoSuchInput {
                guard: function,
                name,
            },
            FunctionRefusal::AsksForInhibitor { function, arc } => GuardRefusal::AsksForInhibitor {
                guard: function,
                arc,
            },
            FunctionRefusal::TypeMismatch {
                function,
                input,
                hands,
                asked,
            } => GuardRefusal::TypeMismatch {
                guard: function,
                input,
                hands,
                asked,
            },
        }
    }
}

/// What a filter cannot ask of a place's tokens: refused
/// on an arc when the net is built ([`BuildError::FilterRefused`]) and in a
/// query when it is asked ([`NetError::FilterRefused`]), never answered
/// with a quiet no.
///
/// `#[non_exhaustive]`: match with a `_` arm.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum FilterRefusal {
    /// A standard filter names a key its arc's place does not declare. In
    /// a query such a place contributes nothing instead.
    #[error("place {place:?} declares no key {key:?}")]
    KeyNotDeclared {
        /// The place.
        place: String,
        /// The key named.
        key: String,
    },
    /// `equal`, `not_equal` or `one_of` on a key that is
    /// a number with a fraction, which is compared by order only:
    /// equality between fractions gives wrong answers.
    #[error(
        "{function} asks key {key:?} of place {place:?} for equality, but it is a number with a \
         fraction, compared by order only"
    )]
    EqualityOnFraction {
        /// The place whose key it is.
        place: String,
        /// The key.
        key: String,
        /// The filter's function.
        function: String,
    },
    /// An order comparison on a key that is true or false, which has no
    /// order.
    #[error("{function} compares key {key:?} of place {place:?} by order, but it is true or false")]
    OrderOnBoolean {
        /// The place whose key it is.
        place: String,
        /// The key.
        key: String,
        /// The filter's function.
        function: String,
    },
    /// A fixed value of another kind than its key: a whole number may
    /// stand for a number with a fraction, and true and false are never
    /// numbers.
    #[error("key {key:?} of place {place:?} is {kind}, and is compared with {}", value_words(.value))]
    ValueOfAnotherKind {
        /// The place whose key it is.
        place: String,
        /// The key.
        key: String,
        /// The key's kind.
        kind: KeyKind,
        /// The value of another kind.
        value: KeyValue,
    },
    /// A standard filter names a net parameter the net does not have.
    #[error("no parameter named {name:?}")]
    NoSuchParameter {
        /// The name.
        name: String,
    },
    /// A standard filter names a net parameter of a type other than a
    /// [key type](crate::KeyType) (`String` or `&'static str`; `i64`,
    /// `i32`, `i16`, `i8`, `u32`, `u16` or `u8`; `bool`; or `f64`) or an
    /// `Option` of one. Refused alike with or without the `serde` feature;
    /// a parameter of any other type is for a transition function or a
    /// guard to read.
    #[error(
        "parameter {name:?} is of type {type_name}, and a filter compares a key only with a \
         parameter of a key type: String or &'static str; i64, i32, i16, i8, u32, u16 or u8; \
         bool; or f64; or an Option of one of these"
    )]
    ParameterOfAnotherType {
        /// The parameter.
        name: String,
        /// Its type.
        type_name: &'static str,
    },
    /// A standard filter compares a key with a net parameter of another
    /// kind, read off the parameter's type whatever it holds, as a fixed
    /// value of another kind is refused.
    #[error(
        "key {key:?} of place {place:?} is {kind}, and is compared with parameter {parameter:?}, \
         which is {parameter_kind}"
    )]
    ParameterOfAnotherKind {
        /// The place whose key it is.
        place: String,
        /// The key.
        key: String,
        /// The key's kind.
        kind: KeyKind,
        /// The parameter.
        parameter: String,
        /// The parameter's kind, its type's.
        parameter_kind: KeyKind,
    },
    /// A standard filter compares a key with a net parameter that holds
    /// `None`, or would by the set or the load refused, which no key can be
    /// compared with. Hidden: its name is not settled.
    #[doc(hidden)]
    #[error(
        "filter {function:?} compares key {key:?} of place {place:?}, {kind}, with parameter \
         {parameter:?}, which is null"
    )]
    ParameterHoldsNone {
        /// The place whose key it is.
        place: String,
        /// The key.
        key: String,
        /// The key's kind.
        kind: KeyKind,
        /// The filter's function.
        function: String,
        /// The parameter.
        parameter: String,
    },
    /// A standard filter names its key by the empty string, which no key has:
    /// a name has at least one character. Hidden: its name is not settled.
    #[doc(hidden)]
    #[error("the key of filter {function:?} is a name, a string of one character or more")]
    EmptyKey {
        /// The filter's function.
        function: String,
    },
    /// [`nothing_in_flight_inside`](crate::Filter::nothing_in_flight_inside)
    /// on an arc at a place whose tokens carry no nets. Hidden: its name is
    /// not settled.
    #[doc(hidden)]
    #[error(
        "filter \"nothing_in_flight_inside\" asks of the nets a token carries, and {place:?} \
         holds no nets"
    )]
    HoldsNoNets {
        /// The place.
        place: String,
    },
    /// [`nothing_in_flight_inside`](crate::Filter::nothing_in_flight_inside)
    /// in a query, where nothing waits. Hidden: its name is not settled.
    #[doc(hidden)]
    #[error(
        "the filter \"nothing_in_flight_inside\" is for an arc, whose transition waits for work \
         inside a token to end; it has no meaning in a query"
    )]
    NothingInFlightInsideInAQuery,
    /// `one_of` with no values, which would accept nothing.
    #[error("one_of on key {key:?} has no values")]
    EmptyOneOf {
        /// The key.
        key: String,
    },
    /// `all_of` with no filters.
    #[error("all_of has no filters")]
    EmptyAllOf,
    /// A designer's filter, or a filter over all, of another type of token
    /// than its arc's place holds.
    #[error("filter {name:?} is asked of {expected}, and place {place:?} holds {found}")]
    FunctionOfAnotherType {
        /// The filter's name.
        name: String,
        /// The place.
        place: String,
        /// The type the filter is asked of.
        expected: &'static str,
        /// The type the place holds.
        found: &'static str,
    },
    /// A filter over all anywhere but alone on an arc whose count is all:
    /// inside `all_of`, on an arc of a number of tokens, on an inhibitor
    /// arc, or in a query, where it has no meaning.
    #[error(
        "filter {name:?} is over all the tokens, which only an arc whose count is all may carry, \
         alone"
    )]
    OverAllMisplaced {
        /// The filter's name.
        name: String,
    },
}

/// Why a [completion criterion](crate::NetBuilder::completion_criterion) is refused
/// when its net is built ([`BuildError::CompletionCriterionRefused`]).
///
/// A criterion that names no place, a subnet place or a place inside a subnet that is
/// no port, and a filter at a quantitative place, are refused by the types.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum CriterionRefusal {
    /// It declares no limit.
    #[error(" declares neither at_least nor at_most; declare one of them, or both")]
    NoLimit,
    /// A limit of a real place that is an infinity or not a number.
    #[error(": its {limit} is {given}: a real number is finite")]
    NotFinite {
        /// The limit, `at_least` or `at_most`.
        limit: &'static str,
        /// What was given, as text.
        given: String,
    },
    /// Its least is above its most.
    #[error(" has at_least {at_least} above its at_most {at_most}, so no number meets it")]
    LeastAboveMost {
        /// The least.
        at_least: crate::AnyAmount,
        /// The most.
        at_most: crate::AnyAmount,
    },
    /// It has the filter over all of this name, taken from an arc.
    #[error(
        " has the filter over all {name:?}; a criterion counts the tokens its filter accepts one \
         by one. Give it a filter of one token, Filter::function"
    )]
    FilterOverAll {
        /// The filter's name.
        name: String,
    },
    /// It has the filter
    /// [`nothing_in_flight_inside`](crate::Filter::nothing_in_flight_inside), for which
    /// a transition waits.
    #[error(" has the filter \"nothing_in_flight_inside\", which only an arc has")]
    NothingInFlightInside,
    /// Its filter cannot be asked of the place.
    #[error(": {0}")]
    Filter(FilterRefusal),
}

// The amounts of a refusal are finite, and so equal to themselves.
impl Eq for CriterionRefusal {}

/// A [`Control`](crate::control::Control) no widget can show, refused as
/// it is made: a slider whose numbers are not finite, whose `start` is above its
/// `stop` or whose `step` is not above zero; a select with no option; an initial
/// value a press of the kind could not carry; a node given to a control whose
/// action has its own. See [Checked as it is
/// made](crate::control::Control#checked-as-it-is-made).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error("control {control:?}: {reason}")]
pub struct ControlError {
    /// The control's name.
    pub control: String,
    /// What no widget can show.
    pub reason: String,
}

/// A press refused, returned by [`Net::press`](crate::Net::press). Nothing
/// changed.
///
/// A control's [`Command`](crate::Command) is refused as
/// [`Net::apply`](crate::Net::apply) refuses it, with the net's error under
/// the variant of what the command was: [`Fire`](PressError::Fire),
/// [`Launch`](PressError::Launch), [`Cancel`](PressError::Cancel),
/// [`Switch`](PressError::Switch), [`SetParam`](PressError::SetParam), or
/// [`Write`](PressError::Write) for a write of tokens.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum PressError {
    /// The net declares no control by this name.
    #[error("no control named {name:?}")]
    UnknownControl {
        /// The name pressed.
        name: String,
    },
    /// The value cannot be the control's: the wrong type for its kind, an
    /// option a select does not list, or a number outside a slider's
    /// bounds.
    #[error("control {control:?} cannot take that value: {reason}")]
    WrongKind {
        /// The control pressed.
        control: String,
        /// What was wrong with the value.
        reason: String,
    },
    /// The control's function refused, in its own words, or an
    /// [inject control](crate::control::Control::inject) was pressed on a
    /// net its place is not of.
    #[error("{0}")]
    Refused(String),
    /// A [`Command::Fire`](crate::Command::Fire) whose transition could
    /// not launch, refused as a [`fire`](crate::Net::fire) of it is: a
    /// [fire control](crate::control::Control::fire)'s, say.
    #[error(transparent)]
    Fire(NetError),
    /// A [`Command::Launch`](crate::Command::Launch) refused as a
    /// [`launch`](crate::Net::launch) is, the reservation standing: a
    /// [launch control](crate::control::Control::launch)'s, say.
    #[error(transparent)]
    Launch(NetError),
    /// A [`Command::Cancel`](crate::Command::Cancel) refused as a
    /// [`cancel`](crate::Net::cancel) is: a
    /// [cancel control](crate::control::Control::cancel)'s, say.
    #[error(transparent)]
    Cancel(NetError),
    /// A write refused, of tokens ([`Extend`](crate::Command::Extend),
    /// [`SetTokens`](crate::Command::SetTokens),
    /// [`Remove`](crate::Command::Remove) or
    /// [`Replace`](crate::Command::Replace)) or of an amount
    /// ([`AddAmount`](crate::Command::AddAmount),
    /// [`RemoveAmount`](crate::Command::RemoveAmount) or
    /// [`SetAmount`](crate::Command::SetAmount)): a place at its
    /// [capacity](crate::NetBuilder::capacity) refusing an
    /// [inject control](crate::control::Control::inject)'s token, say.
    #[error(transparent)]
    Write(NetError),
    /// A [`SwitchOn`](crate::Command::SwitchOn) or
    /// [`SwitchOff`](crate::Command::SwitchOff) refused: a transition the
    /// net does not have.
    #[error(transparent)]
    Switch(NetError),
    /// A [`Command::SetParam`](crate::Command::SetParam) refused: a name
    /// the net has no parameter by, or a value of another type.
    #[error(transparent)]
    SetParam(NetError),
}

/// Misuse of the net's API at run time.
///
/// These are recoverable in the sense that the net is left untouched: nothing
/// is added, removed or replaced when one of these is returned, with the one
/// exception of [`FiringFailed`](NetError::FiringFailed), where the net is
/// consistent and the firing's inputs are back in their places.
///
/// # Names and ids
///
/// An error escapes the scope the net lives in: a `?` in `main` prints the
/// message and exits the process, and by then an id alone is useless to the
/// person reading the log. These messages are read by humans far more often
/// than they are matched on by programs. Ids are the programs' side, and
/// [`Event`](crate::Event)s already serve it while the net is alive. So a
/// variant about a thing that *exists* carries both its id and its `name`:
/// the name goes in the `Display` message, and the id stays as the field a
/// program matches on. A not-found variant carries the id alone, because
/// there is no name to carry.
///
/// # The reasons of a refused write
///
/// A write from outside a firing, a call of the program's, a
/// [`Command`](crate::Command) or a control's, and one a transition function
/// makes into a net its firing took ([`CarriedNet`](crate::CarriedNet)), is
/// refused with every reason that holds as it is asked
/// (`rules/from-outside.md` 2), so that a program is not run again and
/// again to meet one after another. The error is of the kind of the first,
/// and its field `also` holds the others, each an error of its own whose
/// own `also` is empty. They come in this order, from what never changes to
/// what soon does:
///
/// 1. what does not exist, and a write of a function that may change
///    nothing there, abandoned or into a net inside the one it holds, are
///    told alone;
/// 2. what is given: each token of another type, then each key that cannot
///    be read, then the nets each token carries; or an amount that is no
///    number its place holds, or that the place's absolute tolerance covers, the last
///    told in place of the place's limits and of what is read there;
/// 3. the net's definition: a place that is no port, then each encapsulated
///    net around, the nearest first, or, for a function's write, what its
///    arc's reach does not allow: a place it does not name, or else more
///    than it puts or removes there;
/// 4. the place as it stands: a token it does not hold, or that the
///    function removed already, or else its capacity or its minimum, which
///    for a function's writes is judged as its firing lands; an amount is
///    counted as its place counts it;
/// 5. what a firing holds, each firing a reason of its own: a subnet, a
///    token, then a net a token carries, one that would enter before one
///    that would leave; the amount read at the place, of an amount.
///
/// A load is refused so too, in the order `Net::import_marking` tells.
///
/// The message says each after its own words, `...; also, <reason>; also,
/// <reason>`; of one reason that holds many times it says the first three
/// and how many more there are.
///
/// ```
/// use petritype::{NetBuilder, NetError};
///
/// let mut b = NetBuilder::new();
/// let shelf = b.place::<u32>("Shelf");
/// b.capacity(shelf, 1);
/// let mut net = b.build()?;
///
/// let refused = net.try_extend(shelf, [1, 2]).unwrap_err();
/// let NetError::EncapsulatedNet { also, .. } = refused else { panic!("no port") };
/// assert!(matches!(also[..], [NetError::PlaceFull { adding: 2, .. }]));
/// # Ok::<(), petritype::BuildError>(())
/// ```
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum NetError {
    /// No place with this id exists in this net. Usually a handle from a
    /// different net.
    ///
    /// The id alone: a place that does not exist has no name to report, and
    /// the id is the only thing the caller handed over.
    #[error("no such place: {place:?}")]
    NoSuchPlace {
        /// The offending id.
        place: PlaceId,
    },
    /// No net of the tree of the net asked has this id
    /// ([`Net::net_in_tree_scope`](crate::Net::net_in_tree_scope)): it is a net
    /// of another tree, or one that has left this one with its token.
    ///
    /// The id alone: a net that is not there has no name to report.
    #[error("no such net: neither this net nor a net inside it has the id {net:?}")]
    NoSuchNet {
        /// The id given.
        net: NetId,
    },
    /// No transition with this id exists in this net. Usually an id from a
    /// different net, since ids are never reused within one.
    ///
    /// The id alone: a transition that does not exist has no name to report.
    #[error("no such transition: {transition:?}")]
    UnknownTransition {
        /// The offending id.
        transition: TransitionId,
    },
    /// [`Net::fire`](crate::Net::fire) was told to fire a transition that
    /// cannot fire, and `reason` says why: it is switched
    /// off, its auto-concurrency is reached, it has no binding, an input
    /// place too empty or its guard saying no, or a place's limit holds it
    /// back, a minimum kept or no room.
    /// [`Net::enabled`](crate::Net::enabled) lists the ones that can. A
    /// [`launch`](crate::Net::launch) of a reserved firing whose transition
    /// is switched off is refused so too, the firing named in the reason.
    #[error("transition {name:?} is not enabled: {reason}")]
    NotEnabled {
        /// The transition that was asked to fire.
        transition: TransitionId,
        /// The transition's name, for the message; the id is the field to
        /// match on.
        name: String,
        /// Why, the first that applies: boxed, so that a `NetError` stays
        /// small whatever a reason names.
        reason: Box<NotEnabledReason>,
    },
    /// The place exists but holds no token with this id. The token may have
    /// been consumed, removed, or never have belonged to this place.
    #[error("{}", refusal_words(self))]
    NoSuchToken {
        /// The place that was searched.
        place: PlaceId,
        /// The place's name, for the message; the id is the field to match
        /// on. The place exists (only the token is missing), so there is a
        /// name to give.
        name: String,
        /// The token that was not found.
        token: TokenId,
        /// The other reasons the write is refused for, in their order: see
        /// [the reasons of a refused write](NetError#the-reasons-of-a-refused-write).
        also: Box<Vec<NetError>>,
    },
    /// A transition function removed a token from a net it reaches that it
    /// had removed already in the same firing: what a function writes lands
    /// with its firing, so the token is still there to see, and goes once.
    #[error("{}", refusal_words(self))]
    RemovedAlready {
        /// The place the token is in.
        place: PlaceId,
        /// The place's name, for the message.
        name: String,
        /// The token removed twice.
        token: TokenId,
        /// The other reasons the write is refused for, in their order: see
        /// [the reasons of a refused write](NetError#the-reasons-of-a-refused-write).
        also: Box<Vec<NetError>>,
    },
    /// A value of the wrong type was offered to a place. Only reachable
    /// through a handle from another net or, later, through an erased
    /// command: the typed API makes this a compile error.
    #[error("{}", refusal_words(self))]
    TypeMismatch {
        /// The place that was written to.
        place: PlaceId,
        /// The place's name, for the message; the id is the field to match
        /// on.
        name: String,
        /// The type the place holds.
        expected: &'static str,
        /// The type that was offered.
        found: &'static str,
        /// The other reasons the write is refused for, in their order: see
        /// [the reasons of a refused write](NetError#the-reasons-of-a-refused-write).
        also: Box<Vec<NetError>>,
    },
    /// [`Net::wait`](crate::Net::wait) was given a firing that has not ended
    /// and that no call of the net asked could end: see
    /// [`FiringOutOfReach`].
    #[error(transparent)]
    ForeignFiring(Box<FiringOutOfReach>),
    /// A firing's result handed to its net to land is not the one its
    /// transition has in flight: it has none, or another (matched by id).
    /// Nothing is written.
    ///
    /// The net's own calls land each firing once, so only a landing this
    /// crate's tests make themselves meets this.
    #[error("transition {name:?} ({transition:?}) is not in flight")]
    NotInFlight {
        /// The transition that was not airborne.
        transition: TransitionId,
        /// The transition's name, for the message; the id is the field to
        /// match on.
        name: String,
    },
    /// [`Net::set_param`](crate::Net::set_param), or an erased
    /// [`Command::SetParam`](crate::Command::SetParam), named a parameter
    /// this net does not have.
    ///
    /// Parameters are fixed when the net is built, and nothing adds one
    /// afterwards: usually a name meant for another net, or misspelt.
    #[error("no parameter named {name:?} in this net")]
    NoSuchParam {
        /// The name that matched no parameter.
        name: String,
    },
    /// [`Net::set_param`](crate::Net::set_param), or an erased
    /// [`Command::SetParam`](crate::Command::SetParam), gave a parameter a
    /// value of another type than its own.
    ///
    /// On the erased route the value's type cannot be named: `found` is
    /// `"<erased>"` there, as [`TypeMismatch`](NetError::TypeMismatch)
    /// blames `"<erased>"` for a token that arrived the same way.
    #[error("parameter {name:?} is of type {expected}, and was given a value of type {found}")]
    ParamTypeMismatch {
        /// The parameter.
        name: String,
        /// Its type.
        expected: &'static str,
        /// The type of the value given, or `"<erased>"`.
        found: &'static str,
    },
    /// [`Net::set_param`](crate::Net::set_param), or an erased
    /// [`Command::SetParam`](crate::Command::SetParam), or a load, gave a
    /// parameter a value no save keeps: it cannot be written as JSON, or does
    /// not read back as itself. A parameter is data
    /// ([`NetBuilder::param`](crate::NetBuilder::param)). Neither the message
    /// nor a field tells the value.
    #[cfg(feature = "serde")]
    #[error("{}", refusal_words(self))]
    ParamNotSerializable {
        /// The net, named as
        /// [`EncapsulatedNet::net`](NetError::EncapsulatedNet) is.
        net: String,
        /// The parameter.
        name: String,
        /// Why, in words.
        why: String,
        /// What serde said, where it said anything. Its words may quote the
        /// value where the value was not read back, which `why` then leaves
        /// out.
        #[source]
        source: Option<serde_json::Error>,
        /// The other reasons the write is refused for, in their order: see
        /// [the reasons of a refused write](NetError#the-reasons-of-a-refused-write).
        also: Box<Vec<NetError>>,
    },
    /// [`Net::set_param`](crate::Net::set_param), a
    /// [`Command::SetParam`](crate::Command::SetParam) or a load gave a
    /// parameter a value with which an arc that reads its
    /// [`at_least`](crate::ResetArc::at_least) or
    /// [`at_most`](crate::ResetArc::at_most) from it would have no such limit,
    /// or a least above its most, or `None` where an arc's standard filter
    /// compares a key with it. The parameter keeps its value. Hidden: its
    /// name is not settled.
    #[doc(hidden)]
    #[error("{}", refusal_words(self))]
    ParamBreaksLimits {
        /// The parameter.
        name: String,
        /// The transition whose arc it is.
        transition: TransitionId,
        /// The arc that reads the parameter, by its name: boxed, as `why` is, to
        /// keep the error small.
        arc: Box<str>,
        /// Which of its limits does; `None` where its filter does.
        limit: Option<ArcLimit>,
        /// The arc's least as the value would leave it, 0 where it declares
        /// none; `None` where the value is no such number, and for a filter.
        at_least: Option<crate::AnyAmount>,
        /// Its most, likewise; `None` too where it declares none.
        at_most: Option<crate::AnyAmount>,
        /// Why, in words.
        why: Box<str>,
        /// The other reasons the write is refused for, in their order: see
        /// [the reasons of a refused write](NetError#the-reasons-of-a-refused-write).
        also: Box<Vec<NetError>>,
    },
    /// A value given for a parameter with which the filter of a completion criterion
    /// of the net could not be asked. The parameter keeps its value.
    #[error("{}", refusal_words(self))]
    ParamBreaksCriterion {
        /// The parameter.
        name: String,
        /// The place that the criterion names.
        place: PlaceId,
        /// Why, in words: boxed, to keep the error small.
        why: Box<str>,
        /// The other reasons the write is refused for, in their order: see
        /// [the reasons of a refused write](NetError#the-reasons-of-a-refused-write).
        also: Box<Vec<NetError>>,
    },
    /// [`Net::snapshot`](crate::Net::snapshot) was asked for a net holding a
    /// place declared with
    /// [`place_no_clone`](crate::NetBuilder::place_no_clone).
    ///
    /// A snapshot is a copy of the marking, and such a place recorded no
    /// cloner, so its tokens cannot be copied: a `File` or a socket is a
    /// resource, not a value. Nothing is copied at all: the snapshot is
    /// refused before any place is walked, so a caller never holds half a
    /// state.
    #[error("place {name:?} ({place:?}) cannot clone its tokens")]
    NoClonePlace {
        /// The place whose tokens cannot be copied: the first such place, in
        /// id order.
        place: PlaceId,
        /// The place's name, for the message; the id is the field to match
        /// on. The name is also what a caller has to go and change in the
        /// builder.
        name: String,
    },
    /// An act on tokens at a
    /// [quantitative place](crate::NetBuilder::quantitative_place), which
    /// holds a number and no tokens, by a call that names the place by its id
    /// or by a string. Told alone; the net is unchanged. A typed call cannot
    /// name one, since a [`QuantityRef`](crate::QuantityRef) is no
    /// [`PlaceRef`](crate::PlaceRef).
    #[error("{}", quantitative_place_words(place, name, subnet.as_deref(), act))]
    QuantitativePlace {
        /// The place.
        place: PlaceId,
        /// Its name, for the message; the id is the field to match on.
        name: String,
        /// For a port of a subnet place, that subnet place's name.
        subnet: Option<String>,
        /// What was refused, in the words before the place's name.
        act: &'static str,
    },
    /// An act on the number of a place that has none: an erased
    /// [`Command`](crate::Command) at a place of tokens or at a subnet place.
    /// Told alone; the net is unchanged. Hidden: its name is not settled.
    #[doc(hidden)]
    #[error("{}", not_quantitative_words(place, name, (subnet.as_deref(), *holds_a_subnet), act))]
    NotQuantitative {
        place: PlaceId,
        name: String,
        /// For a port of a subnet place, that subnet place's name.
        subnet: Option<String>,
        /// Whether it is a subnet place, and else a place of tokens.
        holds_a_subnet: bool,
        /// What was refused, in the words before the place's name.
        act: &'static str,
    },
    /// A write of an amount to a
    /// [quantitative place](crate::NetBuilder::quantitative_place) that is
    /// no number the place holds, or, added or removed, none above 0. It is
    /// compared with nothing further. Refused whole; the net is unchanged.
    #[error("{}", refusal_words(self))]
    UnfitAmount {
        /// The place.
        place: PlaceId,
        /// Its name, for the message; the id is the field to match on.
        name: String,
        /// What was given, `None` for what is no number at all.
        amount: Option<AnyAmount>,
        /// Why, in words.
        why: Box<str>,
        /// The other reasons the write is refused for, in their order: see
        /// [the reasons of a refused write](NetError#the-reasons-of-a-refused-write).
        also: Box<Vec<NetError>>,
    },
    /// An amount added to a quantitative place or removed from it that is
    /// nothing there: it is no more than the place's
    /// [absolute tolerance](crate::NetBuilder::absolute_tolerance), or too small
    /// to change the number the place keeps. It is told alone of what the place itself refuses
    /// for, its limits and what is being read there, and with every reason
    /// of another kind, that the place is no port, say. Refused whole; the
    /// net is unchanged.
    #[error("{}", refusal_words(self))]
    WithinTolerance {
        /// The place.
        place: PlaceId,
        /// Its name, for the message; the id is the field to match on.
        name: String,
        /// The amount given.
        amount: AnyAmount,
        /// The place's absolute tolerance, 0 where it declares none.
        absolute_tolerance: AnyAmount,
        /// Why it is nothing there, in words.
        why: Box<str>,
        /// The other reasons the write is refused for, in their order: see
        /// [the reasons of a refused write](NetError#the-reasons-of-a-refused-write).
        also: Box<Vec<NetError>>,
    },
    /// An amount removed from a quantitative place that would leave less
    /// than a firing, reserved, in flight or between tries, reads there, or a
    /// set of its number while any does; or a firing by name of a transition
    /// that is enabled and waits, since its take fits but for what other
    /// firings read there. Refused whole; the net is unchanged.
    #[error("{}", refusal_words(self))]
    AmountBeingRead {
        /// The place.
        place: PlaceId,
        /// Its name, for the message; the id is the field to match on.
        name: String,
        /// The amount removed or taken, or the number set.
        amount: AnyAmount,
        /// What is present.
        present: AnyAmount,
        /// The most that is being read.
        reading: AnyAmount,
        /// The firing that reads the most, and the transition asked to fire,
        /// boxed to keep the error small.
        read_by: Box<AmountReadBy>,
        /// Whether that firing waits between its tries, and so reads it until
        /// it lands, fails for good or is cancelled.
        between_tries: bool,
        /// How the message ends.
        why: Box<str>,
        /// The other reasons a write is refused for, in their order: see
        /// [the reasons of a refused write](NetError#the-reasons-of-a-refused-write).
        /// None for a firing.
        also: Box<Vec<NetError>>,
    },
    /// A write that would take a quantitative place over its
    /// [capacity](crate::NetBuilder::capacity), or past the range of its
    /// type where it declares none, what firings took and the room they
    /// reserved counted: what [`PlaceFull`](NetError::PlaceFull) is at a
    /// place of tokens. Refused whole; the net is unchanged. Hidden: its name
    /// is not settled.
    #[doc(hidden)]
    #[error("{}", refusal_words(self))]
    AmountPastCapacity {
        place: PlaceId,
        name: Box<str>,
        /// Its capacity, or the end of the range where it declares none.
        capacity: AnyAmount,
        /// What counts against it beside what is given: what is present, out
        /// and coming, and for a number set what is out and coming; a sum past
        /// the range as its end.
        held: AnyAmount,
        /// What is present.
        present: AnyAmount,
        /// The amount added, or the number set.
        adding: AnyAmount,
        /// How the message ends, after the place.
        why: Box<str>,
        also: Box<Vec<NetError>>,
    },
    /// A write that would leave less present at a quantitative place than
    /// before and than its [minimum](crate::NetBuilder::minimum): what
    /// [`BelowMinimum`](NetError::BelowMinimum) is at a place of tokens.
    /// Refused whole; the net is unchanged. Hidden: its name is not settled.
    #[doc(hidden)]
    #[error("{}", refusal_words(self))]
    AmountBelowMinimum {
        place: PlaceId,
        name: Box<str>,
        /// Its minimum.
        minimum: AnyAmount,
        /// What is present, before the write.
        present: AnyAmount,
        /// What the write would leave.
        left: AnyAmount,
        /// How the message ends, after the place.
        why: Box<str>,
        also: Box<Vec<NetError>>,
    },
    /// [`Net::set_autonomous`](crate::Net::set_autonomous) or
    /// [`Net::nested_scope`](crate::Net::nested_scope) was given a place that
    /// holds no nets. [`BuildError::NotNested`] is the refusal of
    /// [`NetBuilder::autonomous`](crate::NetBuilder::autonomous).
    #[error("place {name:?} ({place:?}) holds no nets")]
    NotNested {
        /// The place that was named.
        place: PlaceId,
        /// The place's name, for the message; the id is the field to match
        /// on.
        name: String,
    },
    /// [`Net::subnet_scope`](crate::Net::subnet_scope) was given a place
    /// that holds no subnet.
    #[error("place {name:?} ({place:?}) holds no subnet")]
    NotSubnet {
        /// The place that was named.
        place: PlaceId,
        /// The place's name, for the message; the id is the field to match
        /// on.
        name: String,
    },
    /// An [`export_marking`](crate::Net::export_marking), a save or a
    /// [`duplicate`](crate::Net::duplicate) of a net whose subnet place holds a subnet
    /// that cannot be saved, and so a net that cannot be either: the
    /// marking writes each subnet in its saved form, under its place.
    ///
    /// `source` says why, as it would for the subnet saved on its own. Most
    /// often the subnet was built without a template
    /// ([`NoTemplate`](NetError::NoTemplate)): such a subnet runs and is
    /// duplicated, but nothing knows how to build it again from a save. A subnet of the subnet that
    /// cannot be saved is this error again in `source`, so the message
    /// names every level. The reasons `source` tells beside its own are the
    /// subnet's.
    #[cfg(feature = "serde")]
    #[error("{}", refusal_words(self))]
    CannotSaveSubnet {
        /// The subnet place.
        place: PlaceId,
        /// The place's name, for the message; the id is the field to match
        /// on.
        name: String,
        /// Why the subnet has no saved form.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
        /// The other reasons the save is refused for, in their order: see
        /// [`Net::export_marking`](crate::Net::export_marking).
        also: Box<Vec<NetError>>,
    },
    /// A token given as JSON, by a command or a load, did not parse as the
    /// place's type.
    ///
    /// The JSON is well-formed but the wrong shape: `"seven"` for a place of
    /// `u32`. Nothing is applied. Each such token is a reason of its own.
    #[cfg(feature = "serde")]
    #[error("{}", refusal_words(self))]
    InvalidToken {
        /// The place the token was meant for.
        place: PlaceId,
        /// The place's name, for the message; the id is the field to match
        /// on.
        name: String,
        /// The type that place holds, `std::any::type_name::<T>()`.
        expected: &'static str,
        /// What `serde_json` made of it.
        #[source]
        source: serde_json::Error,
        /// The other reasons, in their order: each other token that does not
        /// parse; then, where the command was to be applied
        /// ([`Net::apply_json`](crate::Net::apply_json)), what the net
        /// refuses the rest of it for, or whatever else a load is refused for
        /// ([`Net::import_marking`](crate::Net::import_marking)).
        also: Box<Vec<NetError>>,
    },
    /// A marking's entry for a subnet place does not load into its subnet
    /// ([`Net::import_marking`](crate::Net::import_marking)): one reason of
    /// it, met in that subnet. A refused load tells each reason of a subnet
    /// so, in its order among the others, and a subnet of the subnet by this
    /// error again in `source`, so that the message names every level.
    #[cfg(feature = "serde")]
    #[error("{}", refusal_words(self))]
    CannotLoadSubnet {
        /// The subnet place.
        place: PlaceId,
        /// The place's name, for the message; the id is the field to match
        /// on.
        name: String,
        /// The one reason, a [`CommandError`] of the subnet's own load whose
        /// `also` is empty.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
        /// The other reasons the load is refused for, in their order: see
        /// [`Net::import_marking`](crate::Net::import_marking).
        also: Box<Vec<NetError>>,
    },
    /// A part of a saved form is not of the shape a save writes, or is under
    /// a key that no saved form has
    /// ([`Net::import_marking`](crate::Net::import_marking)). Such a key is
    /// told alone, with the other names that are not there. A token that
    /// does not decode is an [`InvalidToken`](NetError::InvalidToken), and a parameter's
    /// value a [`CommandError::InvalidParam`], within a
    /// [`CommandError::InBuiltWith`] for one the net was built with.
    #[cfg(feature = "serde")]
    #[error("{}", refusal_words(self))]
    MalformedSave {
        /// The part: the place whose entry it is, or else `"template"`,
        /// `"marking"`, `"params"`, `"built_with"`, `"switched_on"`,
        /// `"autonomous"`, `"counts"` or `"highest_firing"`, or the key that no
        /// saved form has; or `"a saved form"`, where the whole is no object.
        what: String,
        /// What it must be, and is not, in words.
        why: String,
        /// The other reasons the load is refused for, in their order: see
        /// [`Net::import_marking`](crate::Net::import_marking).
        also: Box<Vec<NetError>>,
    },
    /// A marking gives tokens to a place this net does not have
    /// ([`Net::import_marking`](crate::Net::import_marking)). Told alone,
    /// with whatever else is not there, one of these for each name. A JSON
    /// command that names no place is a [`CommandError::UnknownPlace`].
    #[cfg(feature = "serde")]
    #[error("{}", refusal_words(self))]
    UnknownPlace {
        /// The name that matched no place.
        name: String,
        /// The other reasons the load is refused for, in their order: see
        /// [`Net::import_marking`](crate::Net::import_marking).
        also: Box<Vec<NetError>>,
    },
    /// A saved form says whether nets are autonomous in a place that holds
    /// none ([`Net::import_marking`](crate::Net::import_marking)): the net has
    /// no such place, or a place of another kind. Told alone, with whatever
    /// else is not there, one of these for each name.
    #[cfg(feature = "serde")]
    #[error("{}", refusal_words(self))]
    HoldsNoNets {
        /// The name it gives.
        name: String,
        /// The other reasons the load is refused for, in their order: see
        /// [`Net::import_marking`](crate::Net::import_marking).
        also: Box<Vec<NetError>>,
    },
    /// A saved form does not give all that one gives: nothing is taken from
    /// the template, which may have changed since the save
    /// ([`Net::import_marking`](crate::Net::import_marking)). Told alone,
    /// with the names that are not there, one of these for each part that
    /// leaves something out.
    #[cfg(feature = "serde")]
    #[error("{}", refusal_words(self))]
    IncompleteSave {
        /// What the `missing` are: `"keys"` of the form, or else, under one
        /// of its keys, the parameters of `"params"` or `"built_with"`, the
        /// transitions of `"switched_on"`, the places that hold nets of
        /// `"autonomous"` or the subnet places of `"marking"`; or `"numbers"`,
        /// the quantitative places whose numbers a marking does not give.
        part: &'static str,
        /// Every name left out, in the order declared; the message says the
        /// first three, and every key.
        missing: Vec<String>,
        /// The other reasons the load is refused for, in their order: see
        /// [`Net::import_marking`](crate::Net::import_marking).
        also: Box<Vec<NetError>>,
    },
    /// A saved form is of a net built with other values of its parameters
    /// than the net it would go into: one its template has just built for it
    /// ([`Templates::restore`](crate::Templates::restore)), one that lives
    /// ([`Net::load_saved`](crate::Net::load_saved)), or a subnet
    /// ([`Net::import_marking`](crate::Net::import_marking)). A form says what
    /// its net was built with in `built_with`, or, where it gives none, in
    /// `params`; to a net that no template built, in `built_with` alone.
    /// Told alone, with the names that are not there.
    #[cfg(feature = "serde")]
    #[error("{}", refusal_words(self))]
    BuiltOtherwise {
        /// The parameters built with another value, in the order declared;
        /// the message says the first three.
        params: Vec<String>,
        /// Whether the form says what its net was built with. One that names
        /// no template and gives no `built_with` does not: its `params`,
        /// which this net was built otherwise than, are only their present
        /// values.
        says_built_with: bool,
        /// The other reasons the load is refused for, in their order: see
        /// [`Net::import_marking`](crate::Net::import_marking).
        also: Box<Vec<NetError>>,
    },
    /// A name or a value that a whole saved form gives of a parameter or a
    /// transition is refused
    /// ([`Net::load_saved`](crate::Net::load_saved)): one reason of the
    /// load, in its order among the others. A subnet's is a
    /// [`CannotLoadSubnet`](NetError::CannotLoadSubnet).
    #[cfg(feature = "serde")]
    #[error("{}", refusal_words(self))]
    CannotLoadPart {
        /// The reason: a [`CommandError::NoSuchParamName`], a
        /// [`CommandError::NoSuchTransitionName`], a
        /// [`CommandError::InvalidParam`] or a
        /// [`CommandError::InBuiltWith`].
        #[source]
        source: Box<CommandError>,
        /// The other reasons the load is refused for, in their order: see
        /// [`Net::import_marking`](crate::Net::import_marking).
        also: Box<Vec<NetError>>,
    },
    /// A saved form names another template than built the net it would go
    /// into, one built by now ([`Net::load_saved`](crate::Net::load_saved)) or
    /// a subnet ([`Net::import_marking`](crate::Net::import_marking)). Told
    /// alone, with the names that are not there.
    #[cfg(feature = "serde")]
    #[error("{}", refusal_words(self))]
    SavedFromAnotherTemplate {
        /// The template the form names.
        saved: String,
        /// The template that built the net.
        built: String,
        /// The other reasons the load is refused for, in their order: see
        /// [`Net::import_marking`](crate::Net::import_marking).
        also: Box<Vec<NetError>>,
    },
    /// A load into a net with a subnet place whose subnet was built without
    /// a template, and so has no saved form
    /// ([`Net::import_marking`](crate::Net::import_marking)); a save of it is
    /// [`CannotSaveSubnet`](NetError::CannotSaveSubnet).
    #[cfg(feature = "serde")]
    #[error("{}", refusal_words(self))]
    SubnetNotSaved {
        /// The subnet place.
        place: PlaceId,
        /// The place's name, for the message; the id is the field to match
        /// on.
        name: String,
        /// The other reasons the load is refused for, in their order: see
        /// [`Net::import_marking`](crate::Net::import_marking).
        also: Box<Vec<NetError>>,
    },
    /// [`Net::export_marking`](crate::Net::export_marking), a save or a
    /// [`duplicate`](crate::Net::duplicate) met a place that was not marked
    /// [`serializable`](crate::NetBuilder::serializable).
    ///
    /// A marking is every place's tokens as JSON, and such a place has no
    /// encoder, so half a marking is all there could be.
    /// [`CommandError::NotSerializable`] is the same refusal on the way in.
    #[cfg(feature = "serde")]
    #[error("{}", refusal_words(self))]
    NotSerializable {
        /// The place with no encoder.
        place: PlaceId,
        /// The place's name, for the message; the id is the field to match
        /// on.
        name: String,
        /// The other reasons the save is refused for, in their order: see
        /// [`Net::export_marking`](crate::Net::export_marking).
        also: Box<Vec<NetError>>,
    },
    /// A token's own `Serialize` refused, on the way to a marking: most
    /// often a token holding a [`Net`](crate::Net) that no template built,
    /// which cannot be saved because it could not be restored. Or its JSON would
    /// not read back as the token, as in an untagged enum with an earlier variant
    /// that takes it.
    #[cfg(feature = "serde")]
    #[error("{}", refusal_words(self))]
    CannotSerialize {
        /// The place holding the token.
        place: PlaceId,
        /// The place's name, for the message.
        name: String,
        /// The token that would not serialise.
        token: TokenId,
        /// What its `Serialize` said.
        #[source]
        source: serde_json::Error,
        /// The other reasons the save is refused for, in their order: see
        /// [`Net::export_marking`](crate::Net::export_marking).
        also: Box<Vec<NetError>>,
    },
    /// A save met a net that no template built in a token or a subnet place:
    /// there is no factory to build it again with. Build the net
    /// through [`Templates::build`](crate::Templates::build) to give it one.
    #[cfg(feature = "serde")]
    #[error("the net was not built from a template, so it cannot be rebuilt")]
    NoTemplate,
    /// A transition has a firing in flight or reserved where none may be. An
    /// import (`Net::import_marking`, with the `serde` feature)
    /// while one of the net's own, or one of any net inside it at any
    /// depth, has: a firing in flight would land into the marking imported,
    /// or into a net it throws away, and a reservation would launch there.
    /// A take, a removal, a replacement
    /// or a set of a place's tokens, by the program or a command, that
    /// would send away a token whose net has one at any depth: a busy
    /// carrier stays where it is, its `path` starting at the token. Land
    /// the firing first, or cancel
    /// it ([`cancel_in_flight`](crate::Net::cancel_in_flight)), which a
    /// reservation needs; a driver never returns with one airborne. The
    /// words say "is in flight" where one of the transition's firings is, "is
    /// between tries" where each is, and "is reserved" otherwise.
    #[error("{}", refusal_words(self))]
    InFlight {
        /// The first transition with a firing in flight or reserved, in
        /// declaration order.
        transition: TransitionId,
        /// Its name, for the message.
        name: String,
        /// The firing, by its id in its net: the one a refused write names,
        /// or, for a new clock and an import, the first of the transition's
        /// by id that is as `reserved` and `between_tries` say.
        firing: FiringId,
        /// Where the transition is, when it is not in the net asked: one
        /// step per level, outer to inner, as [`FiringFailed::path`] names
        /// them. Empty for one of the net's own.
        path: Vec<PathStep>,
        /// Whether it waits for its launch: the firing a refused write
        /// names, or, for a new clock and an import, none of the
        /// transition's firings in flight and one of them reserved.
        reserved: bool,
        /// Whether that firing, or each of the transition's, is between
        /// tries, and `reserved` then false.
        between_tries: bool,
        /// The way's places and nets by name, for the message; `None` for
        /// one of the net's own. A write that would bring the net in names
        /// it even so, with the place it would enter.
        names: Option<Box<CarrierNames>>,
        /// The other reasons the write is refused for, in their order: see
        /// [the reasons of a refused write](NetError#the-reasons-of-a-refused-write).
        also: Box<Vec<NetError>>,
    },
    /// A nested token whose type keeps the default
    /// [`Nested::duplicate`](crate::Nested::duplicate), which refuses: the type has
    /// not said how to copy itself. Implement `duplicate` (the plain fields
    /// cloned, each inner net through [`Net::duplicate`](crate::Net::duplicate)).
    #[cfg(feature = "serde")]
    #[error("{type_name} does not implement Nested::duplicate, so it cannot be copied")]
    NotDuplicable {
        /// The token type, `std::any::type_name::<T>()`.
        type_name: &'static str,
    },
    /// [`Net::snapshot`](crate::Net::snapshot) or
    /// [`Net::duplicate`](crate::Net::duplicate) could not duplicate one token of
    /// a nested place; `source` says why. A snapshot tells the first such token,
    /// in place order and then token order; nothing is returned, as with
    /// [`NoClonePlace`](NetError::NoClonePlace).
    #[cfg(feature = "serde")]
    #[error("{}", refusal_words(self))]
    CannotDuplicate {
        /// The nested place holding the token.
        place: PlaceId,
        /// The place's name, for the message.
        name: String,
        /// The token whose duplicate failed.
        token: TokenId,
        /// Why: [`NotDuplicable`](NetError::NotDuplicable) or whatever else
        /// the token's duplicate returned.
        #[source]
        source: Box<NetError>,
        /// The other reasons a [`Net::duplicate`](crate::Net::duplicate) is
        /// refused for, in their order; none of a snapshot, which stops at
        /// the first.
        also: Box<Vec<NetError>>,
    },
    /// [`Net::duplicate`](crate::Net::duplicate) built a fresh net from the template
    /// and could not make it a copy: the factory failed this time or built it
    /// with other values of its parameters
    /// ([`BuiltOtherwise`](NetError::BuiltOtherwise)), or the
    /// marking it exported did not load back into what the factory built.
    #[cfg(feature = "serde")]
    #[error("the net could not be rebuilt from template {template:?}: {source}")]
    RebuildFailed {
        /// The template the net was built from.
        template: String,
        /// The factory's error, the `BuiltOtherwise`, or the
        /// [`CommandError`] of the import.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// A write from outside a net that the rule of encapsulated nets refuses: see
    /// [`Net::is_encapsulated`](crate::Net::is_encapsulated).
    /// [`why`](EncapsulatedRefusal) says which refusal it was, and the message
    /// says how to put it right.
    ///
    /// Every net is encapsulated unless its definition declares it exposed: from
    /// outside it (a transition function of the net around it, the program
    /// and its drivers, a runner's `inject`), tokens are put, taken,
    /// removed, replaced or set only at its ports, and a net that marks no
    /// port takes none. A function changes, in a net it holds, exposed or
    /// encapsulated, only the places its arc names in its
    /// [`reaching`](crate::TakeArc::reaching), and no place of a net inside
    /// the net it holds ([`Deeper`](EncapsulatedRefusal::Deeper)). An
    /// encapsulated net shields the nets inside it: from outside it,
    /// nothing inside it is written or loaded. The net is unchanged. A
    /// function that meets it fails its firing with it, whether or not the
    /// function passed it on.
    #[error("{}", refusal_words(self))]
    EncapsulatedNet {
        /// The net written to, by the template that built it, or by its id
        /// (`NetId(7)`) when no template did.
        net: String,
        /// The place written to, by its name in that net; `None` for an
        /// import (`Net::import_marking`), which writes every place.
        place: Option<String>,
        /// What the write was: `"put a token into"`, `"add tokens to"`,
        /// `"set the tokens of"`, `"remove a token from"`,
        /// `"replace a token in"` or `"import a marking into"`.
        act: &'static str,
        /// Which refusal it was.
        why: EncapsulatedRefusal,
        /// The other reasons the write is refused for, in their order: see
        /// [the reasons of a refused write](NetError#the-reasons-of-a-refused-write).
        also: Box<Vec<NetError>>,
    },
    /// A write that would take a place over its
    /// [capacity](crate::NetBuilder::capacity), what it holds counted over
    /// every outcome of the firings in flight ([`Net::holding`](crate::Net::holding)):
    /// a put, an extend, a set of its tokens, an import, a control's
    /// inject, or a transition function's write into a net its token
    /// carries. Refused whole; the net is unchanged.
    #[error("{}", refusal_words(self))]
    PlaceFull {
        /// The place.
        place: PlaceId,
        /// Its name, for the message; the id is the field to match on.
        name: String,
        /// Its capacity.
        capacity: u32,
        /// What it holds against it, before the write: the tokens present,
        /// and what firings reserved, in flight or between tries hold there
        /// ([`Holding`](crate::Holding)).
        held: u32,
        /// The tokens present: of `held`, the rest are held by firings
        /// reserved, in flight or between tries.
        present: u32,
        /// How many tokens the write would add, beyond those it takes
        /// away.
        adding: u32,
        /// The other reasons the write is refused for, in their order: see
        /// [the reasons of a refused write](NetError#the-reasons-of-a-refused-write).
        also: Box<Vec<NetError>>,
    },
    /// A [take](crate::Net::take) of more tokens than its place holds.
    /// Refused whole; the net is unchanged.
    #[error("{}", refusal_words(self))]
    TooFewTokens {
        /// The place.
        place: PlaceId,
        /// Its name, for the message; the id is the field to match on.
        name: String,
        /// How many tokens it holds.
        holds: usize,
        /// How many the take asked for.
        count: usize,
        /// The other reasons the write is refused for, in their order: see
        /// [the reasons of a refused write](NetError#the-reasons-of-a-refused-write).
        also: Box<Vec<NetError>>,
    },
    /// A write that would leave fewer tokens present in a place than
    /// before and fewer than its [minimum](crate::NetBuilder::minimum): a
    /// caller's removal, take or set of its tokens, refused whole, the net
    /// unchanged; or the writes of a transition function into a net its
    /// token carries, judged on the whole for each place as the firing
    /// lands ([`landing`](NetError::BelowMinimum::landing)), which fail the
    /// firing as [`FailureKind::Unplaced`](crate::FailureKind::Unplaced),
    /// nothing landed. A marking loaded is restored as saved, below a
    /// minimum or not.
    #[error("{}", refusal_words(self))]
    BelowMinimum {
        /// The place.
        place: PlaceId,
        /// Its name, for the message; the id is the field to match on.
        name: String,
        /// Its minimum.
        minimum: u32,
        /// How many tokens are present, before the write.
        present: u32,
        /// How many the write would leave.
        left: u32,
        /// The net the transition function's writes go into, by the
        /// template that built it or its id, for writes judged as the
        /// firing lands; `None` for a caller's write.
        landing: Option<String>,
        /// The other reasons the write is refused for, in their order: see
        /// [the reasons of a refused write](NetError#the-reasons-of-a-refused-write).
        also: Box<Vec<NetError>>,
    },
    /// A net with a [capacity](crate::NetBuilder::capacity) at a place that
    /// an input arc reaches with no most, which no firing could reserve room
    /// for: a token that carries such a net, arriving in the place the arc
    /// takes from by any path (a put, a command, a load, a firing's output,
    /// a transition function's write), or, should the net have changed
    /// since it arrived, a function's put there. The arcs that take from a
    /// port of a subnet are the subnet's own and those of the net around
    /// that take from it through its window, whichever net the token
    /// arrives by, the subnet's own firing included. Refused whole; the net
    /// is unchanged, and a firing that meets it fails. Declare a most on
    /// the reach ([`Reach::at_most`](crate::Reach::at_most) or as many as
    /// an input arc took).
    #[error("{}", refusal_words(self))]
    ReachWithoutMost {
        /// The place the token arrives in, by its name in the net that
        /// holds it; `None` for a transition function's put.
        arriving: Option<String>,
        /// The transition whose arc reaches into the token's net.
        transition: String,
        /// The input arc's name.
        arc: String,
        /// The place it reaches, in the token's net.
        reached: String,
        /// That place's capacity.
        capacity: u32,
        /// The other reasons the write is refused for, in their order: see
        /// [the reasons of a refused write](NetError#the-reasons-of-a-refused-write).
        also: Box<Vec<NetError>>,
    },
    /// A net with a quantitative place that an input arc reaches, whatever the
    /// entry declares: a token that carries such a net, arriving in the place
    /// the arc takes from by any path, as for
    /// [`ReachWithoutMost`](NetError::ReachWithoutMost). No transition function
    /// changes an amount in a net it takes. Hidden: its name is not settled.
    #[doc(hidden)]
    #[error("{}", refusal_words(self))]
    ReachesAnAmount {
        /// The place the token arrives in, by its name in the net that
        /// holds it.
        arriving: Box<str>,
        /// The net it carries, by the template that built it or its id, boxed as
        /// that name is, to keep the error small.
        net: Box<str>,
        /// The transition whose arc reaches into the token's net.
        transition: String,
        /// The input arc's name.
        arc: String,
        /// The quantitative place it reaches, in the token's net.
        reached: String,
        /// The other reasons the write is refused for, in their order: see
        /// [the reasons of a refused write](NetError#the-reasons-of-a-refused-write).
        also: Box<Vec<NetError>>,
    },
    /// A token whose [`Nested::nets`](crate::Nested::nets) gives one name to
    /// two of its nets, arriving in a place by any path (a put, a command, a
    /// load, a firing's output, a transition function's write, the initial
    /// marking): a token's nets are known by their names, on the wire, in a
    /// path and to [`place_ref`](crate::Net::place_ref)'s lookups, so each
    /// has a name of its own. Asked each time the token enters a place, of
    /// what `nets` says then. Refused whole; the net is unchanged, and a
    /// firing that meets it fails.
    #[error("{}", refusal_words(self))]
    NetsShareName {
        /// The place the token arrives in, by its name in the net that
        /// holds it.
        place: String,
        /// The name two of its nets share.
        name: String,
        /// The other reasons the write is refused for, in their order: see
        /// [the reasons of a refused write](NetError#the-reasons-of-a-refused-write).
        also: Box<Vec<NetError>>,
    },
    /// A transition function's put into a place of a net its token carries
    /// beyond the most its arc's [reach](crate::TakeArc::reaching) declares
    /// there, its earlier puts into that place of that net counted: any put
    /// where the entry states a removal alone, which puts none, `most` 0.
    /// Refused as it is made, and the firing fails.
    #[error("{}", refusal_words(self))]
    BeyondReach {
        /// The net written to, named as
        /// [`EncapsulatedNet::net`](NetError::EncapsulatedNet) is.
        net: String,
        /// The place, by its name in that net.
        place: String,
        /// The transition whose firing it is.
        transition: String,
        /// The input arc that handed the transition function the net.
        arc: String,
        /// The most its reach lets the transition function put there in
        /// this firing.
        most: u32,
        /// How many the transition function had put there before.
        put: u32,
        /// The other reasons the write is refused for, in their order: see
        /// [the reasons of a refused write](NetError#the-reasons-of-a-refused-write).
        also: Box<Vec<NetError>>,
    },
    /// A transition function's removal from a place of a net its token
    /// carries that its arc's [reach](crate::TakeArc::reaching) does not
    /// allow there: at a place whose entry states no removal, `most` 0, or
    /// beyond the most the entry removes, its earlier removals from that
    /// place of that net counted. Refused as it is made, and the firing
    /// fails.
    #[error("{}", refusal_words(self))]
    RemovalBeyondReach {
        /// The net written to, named as
        /// [`EncapsulatedNet::net`](NetError::EncapsulatedNet) is.
        net: String,
        /// The place, by its name in that net.
        place: String,
        /// The transition whose firing it is.
        transition: String,
        /// The input arc that handed the transition function the net.
        arc: String,
        /// The most its reach lets the transition function remove there in
        /// this firing: 0 where the entry states no removal.
        most: u32,
        /// How many the transition function had removed there before.
        removed: u32,
        /// The other reasons the write is refused for, in their order: see
        /// [the reasons of a refused write](NetError#the-reasons-of-a-refused-write).
        also: Box<Vec<NetError>>,
    },
    /// An act that needs a token alone, asked of a token a firing in flight
    /// reads, or that the abandoned function of a firing was handed: removing
    /// or replacing it, setting the tokens of its place, or reaching into the
    /// nets it carries ([`Net::nested_scope`](crate::Net::nested_scope)), by
    /// the program, a command or a transition function writing into a net it
    /// reaches. Any number of firings may read a token, and it stays in its
    /// place, but nothing changes it, takes it away or runs its nets until
    /// every reader has landed and every such function has returned. The net
    /// is unchanged.
    #[error("{}", refusal_words(self))]
    BeingRead {
        /// The place, as the caller named it.
        place: PlaceId,
        /// Its name, for the message, boxed to keep the error small.
        name: Box<str>,
        /// The token being read.
        token: TokenId,
        /// What was asked: `"remove a token from"`, `"replace a token in"`,
        /// `"set the tokens of"` or `"reach into a token of"`.
        act: &'static str,
        /// The transition of the firing that holds the token, the one
        /// launched first where several do
        /// ([`token_held_by`](crate::Net::token_held_by)'s order): one that
        /// reads it, or whose abandoned function or loan keeps it, with its name,
        /// boxed to keep the error small; `None` for a firing of a net
        /// around the one asked, which it cannot name.
        reader: Option<(TransitionId, Box<str>)>,
        /// That firing, in its net; `None` where `reader` is.
        firing: Option<FiringId>,
        /// Why that firing's function was abandoned, where its abandoned
        /// function keeps the token, until it returns: its firing is over, or
        /// is `between_tries` and reads the token too. `None` for a firing that
        /// reads it with no such function.
        abandoned: Option<crate::event::FailureKind>,
        /// Whether a [`Loan`](crate::Loan) that firing's async function was handed
        /// keeps the token, the firing over, until it is dropped
        /// (`rules/in-rust.md` 16); false for a firing that reads it and for an
        /// abandoned function.
        loan: bool,
        /// Whether that firing is between tries, and so holds the token until
        /// it lands, fails for good or is cancelled, also while the function of
        /// its last try, abandoned, has not returned.
        between_tries: bool,
        /// Where that transition is when it is not in the net asked: the
        /// subnet whose port holds the token, as [`FiringFailed::path`]
        /// names it.
        path: Box<[PathStep]>,
        /// The way's places and nets by name, for the message; `None` for
        /// the net asked.
        names: Option<Box<CarrierNames>>,
        /// The other reasons the write is refused for, in their order: see
        /// [the reasons of a refused write](NetError#the-reasons-of-a-refused-write).
        also: Box<Vec<NetError>>,
    },
    /// A transition that is enabled and cannot launch now: every binding it
    /// has takes a token that a firing in flight reads, or that the
    /// function of a firing, abandoned, was handed, or, for a reset
    /// arc, one of the tokens it would take is so held, or, where its
    /// filter is handed the tokens, any token the other arcs leave. A taker
    /// passes over a token being read for the
    /// oldest free token, so it waits only when no free token fits. It
    /// stays [enabled](crate::Net::enabled), and launches once a reader
    /// lands, or the function returns; nothing holds the readers back for
    /// it. The net is untouched.
    #[error("{}", own_words(&tokens_being_read_pieces(self)))]
    TokensBeingRead {
        /// The transition asked to launch or fire.
        transition: TransitionId,
        /// Its name, for the message.
        name: String,
        /// The transition of the firing that holds the token, the one
        /// launched first where several do
        /// ([`token_held_by`](crate::Net::token_held_by)'s order): one that
        /// reads it, or whose abandoned function or loan keeps it, with its name,
        /// boxed to keep the error small, as for
        /// [`BeingRead`](NetError::BeingRead); `None` for a firing of a net
        /// around the one asked, which it cannot name.
        reader: Option<(TransitionId, Box<str>)>,
        /// That firing, in its net; `None` where `reader` is.
        firing: Option<FiringId>,
        /// Why that firing's function was abandoned, where its abandoned
        /// function keeps the token, until it returns: its firing is over, or
        /// is `between_tries` and reads the token too. `None` for a firing that
        /// reads it with no such function.
        abandoned: Option<crate::event::FailureKind>,
        /// Whether a [`Loan`](crate::Loan) that firing's async function was handed
        /// keeps the token, the firing over, until it is dropped
        /// (`rules/in-rust.md` 16); false for a firing that reads it and for an
        /// abandoned function.
        loan: bool,
        /// Whether that firing is between tries, and so holds the token until
        /// it lands, fails for good or is cancelled, also while the function of
        /// its last try, abandoned, has not returned.
        between_tries: bool,
        /// As for [`BeingRead`](NetError::BeingRead).
        path: Vec<PathStep>,
        /// The way's places and nets by name, for the message; `None` for
        /// the net asked.
        names: Option<Box<CarrierNames>>,
        /// Whether the transition would take the token; false for one its
        /// reset arc's filter over all would be handed and not take.
        takes: bool,
    },
    /// A transition that is enabled and cannot launch now because every
    /// binding it has takes or reads a token whose carried net has a firing
    /// in flight, at any depth, whoever launched it, by an arc that does more
    /// than pass its tokens on, or of a transition that waits for its launch
    /// or has more tries than one, or takes, by an arc that
    /// does not pass on every token it takes and does not
    /// [cancel what is reserved](crate::TakeArc::cancels_reserved), one whose
    /// carried net has a firing reserved or between tries, at any depth; or,
    /// for a reset arc, one of the tokens it would take carries such a net,
    /// or, where its filter is handed the tokens, any token the other arcs
    /// leave. Where none of those is in use and it cannot launch all the
    /// same, as where a survey arc's filter over all answers otherwise once a
    /// busy carrier is left out, it names the first token at one of its
    /// places whose nets have such a firing. An arc that only passes its
    /// tokens on, of a transition of one try that does not wait for its
    /// launch, moves such a token with the work inside; every other arc but
    /// an inhibitor arc passes it over until the firing lands; and a firing
    /// reserved or between
    /// tries lands in the tree it was made in, so an arc that would take it
    /// out of the tree passes it over until it lands or is cancelled, or,
    /// between tries, fails for good. It stays
    /// [enabled](crate::Net::enabled). The net is untouched.
    #[error("{}", own_words(&carrier_busy_pieces(self)))]
    CarrierBusy {
        /// The transition asked to launch or fire.
        transition: TransitionId,
        /// Its name, for the message.
        name: String,
        /// The net in which the firing is in flight, reserved or between
        /// tries, a net the token carries or one inside it.
        net: NetId,
        /// The transition whose firing it is, the first in walk order.
        busy: TransitionId,
        /// Its name, for the message.
        busy_name: String,
        /// The way down to that net from the net asked, the token first, as
        /// [`FiringFailed::path`] names it.
        path: Vec<PathStep>,
        /// What the transition would do with the token.
        token_use: TokenUse,
        /// Whether the firing, the first of its transition by id, is
        /// reserved, waiting for its launch. A firing in flight is named
        /// first, and then both flags are false.
        reserved: bool,
        /// Whether it is between tries, and `reserved` then false.
        between_tries: bool,
        /// The place and the nets, by the names the message gives them.
        names: Box<CarrierNames>,
    },
    /// A transition that is enabled and cannot launch now, since it waits for a subnet
    /// that a read arc reads whole: see [`SubnetInUse`](crate::SubnetInUse). It stays
    /// [enabled](crate::Net::enabled). The net is untouched.
    #[error(transparent)]
    SubnetInUse(#[from] Box<crate::SubnetInUse>),
    /// A transition that is enabled and not firable, held back by one of
    /// higher priority. See [`Outranked`].
    #[error(transparent)]
    Outranked(#[from] Outranked),
    /// A named [`fire`](crate::Net::fire) of a [timed](crate::timing)
    /// transition that is enabled and not yet due: see [`NotDue`].
    #[error(transparent)]
    NotDue(#[from] NotDue),
    /// A subnet held still by a firing of the net around it, reserved, in
    /// flight or between tries, with an arc on one of its ports, other than an
    /// inhibitor arc, or that reads the whole subnet
    /// ([`Net::subnet_held_by`](crate::Net::subnet_held_by)): a
    /// [`subnet_scope`](crate::Net::subnet_scope) into it, and a write at one
    /// of its ports through its place, by the program, a command or a
    /// control's press, are refused until that firing ends. Nothing changed.
    #[error("{}", refusal_words(self))]
    SubnetHeld {
        /// The subnet place, by its name.
        place: String,
        /// The transition of the net around whose firing holds it: of several,
        /// that of the first to begin.
        transition: TransitionId,
        /// Its name, for the message.
        name: String,
        /// That firing, by its id in the net around.
        firing: FiringId,
        /// Whether that firing is reserved, waiting for its launch. False,
        /// as `between_tries` is, for one in flight.
        reserved: bool,
        /// Whether it is between tries, and `reserved` then false.
        between_tries: bool,
        /// Whether it reads the whole subnet
        /// ([`ReadArc`](crate::ReadArc#a-whole-subnet)).
        reads: bool,
        /// What keeps the subnet where that firing read it whole and has ended, or is
        /// between tries with the function of its last try still running; `None` for a
        /// firing under way alone.
        kept: Option<crate::KeptBy>,
        /// Whether the message names every firing of `also`, as a refused
        /// scope's does, and not the first three. Hidden: only the message
        /// reads it.
        #[doc(hidden)]
        names_each: bool,
        /// The other reasons a write is refused for, in their order: see
        /// [the reasons of a refused write](NetError#the-reasons-of-a-refused-write).
        /// Of a refused scope, a `SubnetHeld` for each other firing that
        /// holds the subnet, in the order they began.
        also: Box<Vec<NetError>>,
    },
    /// The net is held still, and launches nothing: see
    /// [`NetHeld`]. Nothing changed.
    #[error(transparent)]
    NetHeld(#[from] NetHeld),
    /// A transition firable and able to launch, but for a thread: its
    /// transition function would take its tree past the thread limit it
    /// was launched with. See [`WaitingForThread`]. Nothing changed.
    #[error(transparent)]
    WaitingForThread(#[from] WaitingForThread),
    /// A firing failed: its [`FiringFailed`], which `?` turns into a
    /// `NetError`, from [`Outcome::into_result`](crate::Outcome::into_result)
    /// say. The calls that launch, [`Net::fire`](crate::Net::fire) and
    /// [`Net::step`](crate::Net::step), report a failure in the firing's
    /// [`Outcome`](crate::Outcome).
    #[error(transparent)]
    FiringFailed(#[from] FiringFailed),
    /// The choice of what to fire could not be made: a
    /// priority that is not a finite number, or a selector that declined
    /// or answered with a transition it was not offered. See
    /// [`SelectionFailed`], which says when what the call launched stands;
    /// else nothing changed.
    #[error(transparent)]
    SelectionFailed(#[from] SelectionFailed),
    /// A token was refused for its keys: see [`KeyRefused`]. Boxed, to
    /// keep every `Result` with a `NetError` small.
    #[error("{}", refusal_words(self))]
    KeyRefused {
        /// The key, and why it cannot be read.
        refused: Box<KeyRefused>,
        /// The other reasons the write is refused for, in their order, the
        /// other keys that cannot be read among them, each a reason of its
        /// own: see
        /// [the reasons of a refused write](NetError#the-reasons-of-a-refused-write).
        also: Box<Vec<NetError>>,
    },
    /// A query's filter asks what cannot be asked of a place it covers:
    /// see [`FilterRefusal`], which says what. Nothing
    /// was read. Boxed, to keep every `Result` with a `NetError` small.
    #[error("{0}")]
    FilterRefused(Box<FilterRefusal>),
    /// The net launches nothing while a function the engine abandoned
    /// has not returned: see [`FunctionStillRunning`]. Nothing
    /// changed.
    #[error(transparent)]
    FunctionStillRunning(#[from] FunctionStillRunning),
    /// No thread could be had for the transition function of a transition
    /// that is not inline: see [`ThreadUnavailable`]. Nothing changed.
    #[error(transparent)]
    ThreadUnavailable(#[from] ThreadUnavailable),
    /// A launch of an async function found no spawner, or its spawner
    /// refused the task: see [`NoSpawner`]. Nothing changed.
    #[error(transparent)]
    NoSpawner(#[from] NoSpawner),
    /// A call would have waited for an async function whose executor runs
    /// tasks only on the calling thread, which the wait would block: see
    /// [`WaitWouldBlock`]. The wait changed nothing.
    #[error(transparent)]
    WaitWouldBlock(#[from] WaitWouldBlock),
    /// A write into a net a transition function was lent, by the function
    /// of a firing the engine abandoned: refused, as its result is, before
    /// anything else about the write is looked at. The function runs on,
    /// but nothing it does lands. The message names the write, the
    /// firing and why it was abandoned, as `kind` does: `cannot put a token
    /// into "Bay" of net "Garage" from a transition function: firing 3 of
    /// transition "Park" ran out of time and was abandoned, and a write by
    /// its transition function is refused, since what it writes was to land
    /// with its firing, which will not land`; `... passed its deadline and
    /// was abandoned, ...` or `... was cancelled and abandoned, ...`.
    #[error("{}", worded(&abandoned_pieces(self).expect("a write refused to an abandoned function"), &[Wording::Own(net_name)]))]
    FiringAbandoned {
        /// The abandoned firing.
        firing: FiringId,
        /// Its transition, in the net the firing is of.
        transition: TransitionId,
        /// The transition's name, for the message; the id is the field to
        /// match on. A `Box<str>`, as each name here, so that a
        /// [`NetError`] stays small.
        name: Box<str>,
        /// Why it was abandoned, as
        /// [`Abandoned::kind`](crate::Abandoned::kind) says:
        /// [`TimedOut`](crate::FailureKind::TimedOut) past its real-time
        /// limit, also before a call has noticed,
        /// [`DeadlinePassed`](crate::FailureKind::DeadlinePassed) past its
        /// net-time deadline, also before a call has noticed, and
        /// [`Cancelled`](crate::FailureKind::Cancelled) cancelled.
        kind: crate::event::FailureKind,
        /// What the write was, as
        /// [`EncapsulatedNet::act`](NetError::EncapsulatedNet) says it:
        /// `"put a token into"` or `"remove a token from"`.
        act: &'static str,
        /// The place written to, in the net written to.
        place: PlaceId,
        /// Its name in that net, for the message; its id's `Debug` form,
        /// `PlaceId(2)`, for a place of a net the function was not lent.
        place_name: Box<str>,
        /// The net written to.
        net: NetId,
        /// The net written to, named as
        /// [`EncapsulatedNet::net`](NetError::EncapsulatedNet) is, for the
        /// message: by the template that built it, or by its id (`NetId(7)`).
        net_name: Box<str>,
    },
    /// A [`launch`](crate::Net::launch) named nothing that is reserved:
    /// see [`NotReserved`]. Nothing changed.
    #[error(transparent)]
    NotReserved(#[from] NotReserved),
    /// A [`launch`](crate::Net::launch) was handed a number that is not
    /// finite, which no launch hands a transition function. Nothing
    /// changed.
    #[error("a launch value is a finite number, not {value}")]
    LaunchValueNotFinite {
        /// The number refused.
        value: f64,
    },
    /// A [`launch`](crate::Net::launch) was handed a value for a firing whose
    /// transition has no transition function to hand it to. Nothing changed:
    /// the firing stays reserved. Hidden: its name is not settled.
    #[doc(hidden)]
    #[error(
        "launching {} hands a value, and transition {name:?} has no transition function to hand \
         it to: launch it with no value",
        .firing.map_or_else(|| format!("{name:?}"), |firing| format!("firing {firing}"))
    )]
    LaunchValueForNoFunction {
        transition: TransitionId,
        name: String,
        /// The firing the launch named, `None` where it named the transition.
        firing: Option<FiringId>,
    },
    /// [`advance`](crate::Net::advance) or
    /// [`set_clock_rate`](crate::Net::set_clock_rate) asked of the real
    /// clock, which follows the time of day and is moved by nobody.
    /// Nothing changed.
    #[error(
        "the net's clock is the real clock, which follows the time of day: only a simulated clock is advanced or given a rate"
    )]
    ClockNotSimulated,
    /// The clock asked of a net inside another, in a subnet place or
    /// carried by a token, to be moved or made again: it goes by the clock
    /// of the outermost net, which is moved through that net. So too where it
    /// is asked for, or handed, the horizon for runs of nets inside, which is
    /// the outermost net's
    /// ([`horizon_for_runs_inside`](crate::Net::horizon_for_runs_inside)).
    /// Nothing changed.
    #[error("{}", own_words(&not_outermost_pieces(*.net, .act)))]
    NotOutermost {
        /// The net asked.
        net: NetId,
        /// What was refused, in the words before the net's name.
        act: &'static str,
    },
    /// An [`advance`](crate::Net::advance) of a clock that stands still
    /// while something is due and has not happened, or past the next time
    /// something is due: see [`DueFirst`]. Nothing changed.
    #[error(transparent)]
    DueFirst(#[from] DueFirst),
    /// An [`advance_to`](crate::Net::advance_to) an instant before the
    /// clock's reading: a clock never goes back. Nothing changed.
    #[error("the clock reads {} and never goes back: it cannot advance to {}", crate::clock::written(*.now), crate::clock::written(*.to))]
    BeforeNow {
        /// The instant asked for.
        to: crate::SystemTime,
        /// The clock's reading.
        now: crate::SystemTime,
    },
    /// An [`advance`](crate::Net::advance) to the next time anything is
    /// due, when nothing in the tree is due. Nothing changed.
    #[error(
        "nothing in the net or the nets inside it is due, so the clock has no next time to advance to"
    )]
    NothingDue,
    /// A clock's rate that is not a finite number 0 or more
    /// ([`set_clock_rate`](crate::Net::set_clock_rate)), or the real clock
    /// given a rate ([`set_clock`](crate::Net::set_clock)). Nothing changed.
    #[error(
        "a simulated clock's rate is a finite number, 0 or more, and the real clock has none: not {rate}"
    )]
    InvalidClockRate {
        /// The rate refused.
        rate: f64,
    },
    /// A simulated clock to start before 1970-01-01T00:00:00Z, or after
    /// 9999-12-31T23:59:59.999Z, which no instant on the wire can name
    /// ([`set_clock`](crate::Net::set_clock)). Nothing changed.
    #[error("a simulated clock {}, not {}", kept_instants(*.start), crate::clock::written(*.start))]
    InvalidClockStart {
        /// The start refused.
        start: crate::SystemTime,
    },
    /// An [`advance_to`](crate::Net::advance_to) or
    /// [`advance_by`](crate::Net::advance_by) past
    /// 9999-12-31T23:59:59.999Z, the last instant a clock keeps. Nothing
    /// changed.
    #[error(
        "a simulated clock reads 9999-12-31T23:59:59.999Z at the latest, not {}",
        crate::clock::written(*.to)
    )]
    PastLastInstant {
        /// The instant asked for: 10000-01-01T00:00:00.000Z for an
        /// `advance_by` past every instant there is.
        to: crate::SystemTime,
    },
}

/// [`NetError::NotOutermost`]'s message, `act` asked of the net, named by its
/// id.
pub(crate) fn not_outermost_pieces(net: NetId, act: &str) -> Vec<Piece> {
    vec![
        Piece::text(format!("{act} of ")),
        Piece::Named {
            id: Some(net),
            name: format!("{net:?}"),
            own: format!("the net {net:?}"),
        },
        Piece::text(
            " is refused: the net is inside another and goes by the clock of the outermost net, \
             which is moved through that net",
        ),
    ]
}

/// The pieces of the message of a [`NetError::FiringAbandoned`], the net
/// written to in place 0: the write, the firing, and why the engine
/// abandoned it, as `kind` says. `None` for any other error.
pub(crate) fn abandoned_pieces(error: &NetError) -> Option<Vec<Piece>> {
    use crate::event::FailureKind;
    let NetError::FiringAbandoned {
        firing,
        name,
        kind,
        act,
        place,
        place_name,
        ..
    } = error
    else {
        return None;
    };
    let why = match kind {
        FailureKind::TimedOut => "ran out of time and was abandoned",
        FailureKind::DeadlinePassed => "passed its deadline and was abandoned",
        _ => "was cancelled and abandoned",
    };
    // A place of a net the function was not lent goes by its id, which a
    // reader outside the process is not told.
    let place = if **place_name == *format!("{place:?}") {
        Piece::ids(format!("{place_name:?}"), "a place")
    } else {
        Piece::text(format!("{place_name:?}"))
    };
    Some(vec![
        Piece::text(format!("cannot {act} ")),
        place,
        Piece::text(" of "),
        Piece::Net {
            which: 0,
            again: false,
        },
        Piece::text(format!(
            " from a transition function: {} {why}, and a write by its transition function is \
             refused, since what it writes was to land with its firing, which will not land",
            firing_of(*firing, name)
        )),
    ])
}

/// The bound of the instants a clock keeps that `instant` is past: `starts
/// at 1970-01-01T00:00:00.000Z or later` for one before it, and `reads
/// 9999-12-31T23:59:59.999Z at the latest` for one after.
fn kept_instants(instant: crate::SystemTime) -> &'static str {
    if instant < crate::SystemTime::UNIX_EPOCH {
        "starts at 1970-01-01T00:00:00.000Z or later"
    } else {
        "reads 9999-12-31T23:59:59.999Z at the latest"
    }
}

/// An [`advance`](crate::Net::advance) refused on a clock that stands
/// still (rate 0): something is due and has not happened, or the advance
/// would pass the next time something is due. What is due is a
/// [timed](crate::timing) transition that is enabled, which has happened
/// once it is chosen to fire or stops being enabled, whatever holds it up;
/// or the recheck of a transition that reads external state
/// ([`ExternalState::recheck_every`](crate::ExternalState::recheck_every)),
/// which happens when the transition is asked again: at its net's next
/// choice, or a reading of its net, which asks what reads external state
/// again too; or the
/// [net-time deadline](crate::TransitionBuilder::net_time_deadline) of a
/// firing in flight, which happens once the firing has ended. An advance
/// to that instant exactly is allowed. Named: the net, the transition and
/// the instant; the message says too whether the clock reads that instant
/// already, and names the firing whose deadline it is.
///
/// An advance that would pass several things due is refused for all of them:
/// the earliest leads, and [`also`](DueFirst::also) holds the others. The
/// message says the first three and how many more there are:
///
/// ```
/// use petritype::{Clock, Lent, NetBuilder, NetError, SystemTime, TakeArc, Timing};
/// use std::time::Duration;
///
/// let mut b = NetBuilder::new();
/// b.clock(Clock::simulated(SystemTime::UNIX_EPOCH));
/// for (name, minutes) in [("Bake", 10), ("Cool", 20)] {
///     let tray = b.place::<u32>(format!("{name} tray"));
///     b.seed(tray, [1]);
///     b.transition(name, (TakeArc::new(tray).named("loaf"),), (), |_: Lent<u32>| {})
///         .timing(Timing::after(Duration::from_secs(minutes * 60)));
/// }
/// let mut net = b.build()?;
///
/// let refused = net.advance_by(Duration::from_secs(3_600)).unwrap_err();
/// let NetError::DueFirst(bake) = refused else { panic!("due first") };
/// assert_eq!(bake.due, SystemTime::UNIX_EPOCH + Duration::from_secs(600));
/// assert_eq!(bake.also.len(), 1, "Cool");
/// # Ok::<(), petritype::BuildError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error("{}", own_words(&self.pieces()))]
pub struct DueFirst {
    /// The net the transition is in.
    pub net: NetId,
    /// The transition that is due.
    pub transition: TransitionId,
    /// The instant it is due, on the net's clock.
    pub due: crate::SystemTime,
    /// The other things due that the advance would pass, each with an empty
    /// `also` of its own: by instant, and of one instant in the order
    /// [`advance`](crate::Net::advance) gives. Empty where it would pass one
    /// alone.
    pub also: Box<Vec<DueFirst>>,
    /// The transition's name, for the message.
    pub(crate) name: Box<str>,
    /// The way down to its net from the net asked, for the message.
    pub(crate) path: Vec<PathStep>,
    /// Whether the clock reads `due` already.
    pub(crate) reached: bool,
    /// What is due: a timed transition's firing, a recheck, or a firing's
    /// deadline.
    pub(crate) kind: crate::clock::DueKind,
    /// The way's places and nets by name, for the message.
    pub(crate) names: Option<Box<CarrierNames>>,
}

impl DueFirst {
    /// Each thing due that the refusal tells, the one that leads first.
    fn told(&self) -> impl Iterator<Item = &DueFirst> {
        std::iter::once(self).chain(&*self.also)
    }

    /// The words of a [`DueFirst`], with the others it tells, each net it
    /// names by its id.
    pub(crate) fn pieces(&self) -> Vec<Piece> {
        let told: Vec<&DueFirst> = self.told().collect();
        let kinds = vec![(); told.len()];
        joined(&kinds, |at| (told[at].own_pieces(at > 0), Vec::new())).0
    }

    /// This thing alone, without the others told beside it, in words for a
    /// reader outside the process, as it leads or as it `follows` another.
    ///
    /// Hidden: for the runner crate, which names each one's net itself and
    /// tells them [together](told_together).
    #[doc(hidden)]
    pub fn words_alone(&self, follows: bool) -> String {
        written(&self.own_pieces(follows), &[], true)
    }

    /// The words of this thing alone, as it leads or as it `follows`
    /// another: then without what holds of every one, that the clock stands
    /// still, and without the advice to advance to it, since that would be
    /// refused for the one that leads.
    fn own_pieces(&self, follows: bool) -> Vec<Piece> {
        use crate::clock::DueKind;
        let mut way = way_pieces(&self.path, self.names.as_deref());
        if !self.path.is_empty() {
            way.push(Piece::text(","));
        }
        let kind = self.kind;
        let when = match kind {
            DueKind::Fire => "it happens when its net next chooses",
            DueKind::Recheck => "it happens when its net next chooses or is read",
            DueKind::Deadline(_) => "it ends when its net next lands or fails it",
            DueKind::Try(_) => "it happens when its net next lands and fails firings",
        };
        let tail = match (self.reached, kind) {
            (true, DueKind::Fire) => "the clock's reading, and has not been chosen: that happens \
                                       when its net next chooses, once nothing holds it up"
                .to_owned(),
            (true, DueKind::Recheck) => "the clock's reading, and has not been: that happens when \
                                         its net next chooses or is read"
                .to_owned(),
            (true, DueKind::Deadline(_)) => {
                format!("the clock's reading, and has not ended: {when}")
            }
            (true, DueKind::Try(_)) => format!(
                "the clock's reading, and has not been launched: {when}, once nothing holds it up"
            ),
            (false, _) if follows => format!("before the instant asked: {when}"),
            (false, _) => format!("before the instant asked: advance to that first, and {when}"),
        };
        let mut pieces = Vec::new();
        if !follows {
            pieces.push(Piece::text("the clock stands still, and "));
        }
        pieces.extend(due_what_pieces(&self.name, way, self.due, kind, false));
        pieces.push(Piece::text(format!(", {tail}")));
        pieces
    }
}

/// What is due, and when, in the words of [`Net::waiting`](crate::Net::waiting):
/// of transition `name`, at `due`; `past` where `due` is at or before the
/// clock's reading, what a run given an instant could not bring about,
/// which has been due since then: `has been due to fire since ...`.
pub(crate) fn due_what(
    name: &str,
    due: crate::SystemTime,
    kind: crate::clock::DueKind,
    past: bool,
) -> String {
    own_words(&due_what_pieces(name, Vec::new(), due, kind, past))
}

/// [`due_what`], of a transition of the net called `net`, which no path that
/// is told leads to.
pub(crate) fn due_what_of(
    name: &str,
    net: &str,
    due: crate::SystemTime,
    kind: crate::clock::DueKind,
) -> String {
    let of = vec![Piece::text(format!(" of net {net:?}"))];
    own_words(&due_what_pieces(name, of, due, kind, true))
}

/// What is due, and when, in the words of a [`DueFirst`] and of
/// [`due_what`], `way` saying where it is, or empty.
fn due_what_pieces(
    name: &str,
    way: Vec<Piece>,
    due: crate::SystemTime,
    kind: crate::clock::DueKind,
    past: bool,
) -> Vec<Piece> {
    use crate::clock::DueKind;
    let due = crate::clock::written(due);
    let said = |what: &str| {
        if past {
            format!(" has been {what} since {due}")
        } else {
            format!(" is {what} at {due}")
        }
    };
    let (what, after) = match kind {
        DueKind::Fire => (format!("transition {name:?}"), said("due to fire")),
        DueKind::Recheck => (
            format!("transition {name:?}"),
            said("due to be asked again"),
        ),
        DueKind::Deadline(firing) => (
            firing_of(firing, name),
            format!(
                " {} its net_time_deadline at {due}",
                if past { "reached" } else { "reaches" }
            ),
        ),
        DueKind::Try(firing) => (
            format!("the next try of {}", firing_of(firing, name)),
            said("due"),
        ),
    };
    let mut pieces = vec![Piece::text(what)];
    pieces.extend(way);
    pieces.push(Piece::text(after));
    pieces
}

/// A named [`fire`](crate::Net::fire) of a [timed](crate::timing)
/// transition that is enabled and not yet due: refused after the refusals
/// for an unknown transition and one not enabled, and before the one for
/// one outranked. Named: the net, the transition, the instant it is due,
/// from which it may be fired, and the clock's reading. Nothing changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error(
    "transition {name:?} ({transition:?}) is not due until {}, and the clock reads {}",
    crate::clock::written(*.due),
    crate::clock::written(*.now)
)]
pub struct NotDue {
    /// The net the transition is in.
    pub net: NetId,
    /// The transition.
    pub transition: TransitionId,
    /// The instant it is due, on the net's clock.
    pub due: crate::SystemTime,
    /// The transition's name, for the message.
    pub(crate) name: String,
    /// The clock's reading when it was refused.
    pub now: crate::SystemTime,
}

/// A net refusing to launch while a function the engine abandoned has not
/// returned: `fire`, `step`, a press of a fire control and a run are
/// refused, in the net the program holds and in every net inside it,
/// wherever the function's firing was.
///
/// A transition function on a thread cannot be stopped. One that has not
/// returned when its firing runs out of its
/// [real-time limit](crate::TransitionBuilder::real_time_limit) or its
/// [net-time deadline](crate::TransitionBuilder::net_time_deadline), or is
/// [cancelled](crate::Net::cancel_in_flight), is abandoned: its firing
/// fails, and the function runs on, or, if its thread has not yet called
/// it, never runs, abandoned until its thread lets go of it, which counts
/// as its return. So that runaway functions cannot pile up, and nothing in
/// the net fires beside one still acting outside it, the net waits for it.
/// Reads and saves work, and so does putting a token in.
/// [`Net::abandoned`](crate::Net::abandoned) lists the functions; each logs
/// [`Event::FunctionReturned`](crate::Event::FunctionReturned) as it
/// returns, at the net's next call that launches, lands, waits or cancels.
/// The first one found is named here, with why it was abandoned.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error("{}", own_words(&self.pieces()))]
pub struct FunctionStillRunning {
    /// The firing whose function has not returned.
    pub firing: FiringId,
    /// Its transition, in the net it was in.
    pub transition: TransitionId,
    /// That transition's name, for the message.
    pub name: String,
    /// The way down to the net it was in, from the net asked: empty for
    /// the net's own, and for one [`around`](FunctionStillRunning::around).
    pub path: Vec<PathStep>,
    /// Whether it was outside the net asked and the nets inside it: in a
    /// net around it or beside it in the tree, which a
    /// [scope](crate::Net::nested_scope) that lent it knows, or in a net it
    /// replaced ([`continue_abandoned`](crate::Net::continue_abandoned)).
    pub around: bool,
    /// The way's places and nets by name, for the message; `None` for the
    /// net's own and for one around.
    pub names: Option<Box<CarrierNames>>,
    /// The other functions named beside it, in order: where a run ends for
    /// every function not yet returned whose transition is not
    /// [switched off when its firing fails](crate::TransitionBuilder::switched_off_when_failed).
    /// Empty where one alone is named.
    pub also: Vec<FunctionStillRunning>,
    /// Why its function was abandoned, as
    /// [`Abandoned::kind`](crate::Abandoned::kind) says, for the message.
    pub(crate) kind: crate::event::FailureKind,
}

impl FunctionStillRunning {
    /// The words of a [`FunctionStillRunning`]: the function it names, and
    /// the others beside it, each with why the engine abandoned it, each
    /// net it names by its id.
    pub(crate) fn pieces(&self) -> Vec<Piece> {
        let named = |each: &FunctionStillRunning| {
            let mut pieces = vec![Piece::text(firing_of(each.firing, &each.name))];
            if each.around {
                pieces.push(Piece::text(" (outside this net and the nets inside it)"));
            } else {
                pieces.extend(way_pieces(&each.path, each.names.as_deref()));
            }
            pieces
        };
        let why = |each: &FunctionStillRunning| abandoned_how(each.kind);
        if self.also.is_empty() {
            let mut pieces = vec![Piece::text("the function of ")];
            pieces.extend(named(self));
            pieces.push(Piece::text(format!(
                "{} has not returned, and neither its net, the nets around it nor the nets \
                 inside them launch anything until it returns: it was abandoned when its \
                 firing {}",
                if self.path.is_empty() || self.around {
                    ""
                } else {
                    ","
                },
                why(self)
            )));
            return pieces;
        }
        let mut pieces = vec![Piece::text(
            "these functions have not returned, and neither their nets, the nets around them \
             nor the nets inside them launch anything until they return: ",
        )];
        for (at, each) in std::iter::once(self).chain(&self.also).enumerate() {
            let lead = if at == 0 { "" } else { "; " };
            pieces.push(Piece::text(format!("{lead}the function of ")));
            pieces.extend(named(each));
            pieces.push(Piece::text(format!(
                ", abandoned when its firing {}",
                why(each)
            )));
        }
        pieces
    }
}

/// A transition asked to launch that is enabled and not firable: a
/// transition of higher [priority](crate::priority) in its
/// net is firable or has a firing in flight, and holds it back, in every
/// way of running. Nothing changed, and it may be asked again once that has
/// landed or stopped being firable. Named, as the Python library names it:
/// the first firable transition in declaration order of the highest
/// priority there is, and only where none is firable, the transition of the
/// earliest launched firing in flight at that priority.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub struct Outranked {
    /// The transition asked to launch.
    pub transition: TransitionId,
    /// Its name, for the message.
    pub name: String,
    /// What holds it back, as the transition's status names it
    /// ([`TransitionStatus::outranked_by`](crate::TransitionStatus::outranked_by)):
    /// the transition of higher priority, that priority, the highest there is,
    /// and its firing where it holds it back by one in flight, rather than by
    /// being firable.
    pub outranked_by: crate::Outranker,
    /// The name of that transition, for the message.
    pub by_name: String,
}

/// The priority of what outranks is always a finite number, so equal to itself.
impl Eq for Outranked {}

/// Each transition named by its name, as a runner tells it on the wire.
impl std::fmt::Display for Outranked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (firing, state) = if self.outranked_by.firing.is_some() {
            ("a firing of ", "is in flight")
        } else {
            ("", "is firable")
        };
        write!(
            f,
            "transition {:?} is outranked, since {firing}transition {:?}, of priority {}, {state}; a \
             priority holds the transitions of lower priority in its net back",
            self.name, self.by_name, self.outranked_by.priority
        )
    }
}

/// No thread could be had for the transition function of a transition that
/// is not inline, so it did not launch: for a firing not yet chosen no
/// token was taken, no firing made and no id spent; a firing
/// [reserved](crate::Firing::is_reserved) stays reserved; and one [between
/// tries](crate::Firing::is_between_tries), whose next try is due, stays
/// between tries, its try due still. The message says which. In a browser,
/// which has no threads, only an
/// [inline](crate::TransitionBuilder::inline) transition launches.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error("{}", own_words(&self.pieces()))]
pub struct ThreadUnavailable {
    /// The transition that did not launch.
    pub transition: TransitionId,
    /// Its name, for the message.
    pub name: String,
    /// What the system said.
    pub reason: String,
    /// The way down to its net from the net asked, as
    /// [`FiringFailed::path`] names it; empty for the net's own.
    pub path: Vec<PathStep>,
    /// The way's places and nets by name, for the message; `None` for the
    /// net's own.
    pub names: Option<Box<CarrierNames>>,
    /// The firing it was to launch, for the message, where one had been
    /// chosen: `None` for one not yet chosen.
    pub(crate) stays: Option<Stays>,
}

/// A firing whose launch got no thread, or no executor, as it stays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stays {
    Reserved(FiringId),
    /// Between tries, its next try due.
    BetweenTries(FiringId),
}

impl Stays {
    /// The firing.
    fn firing(self) -> FiringId {
        match self {
            Stays::Reserved(firing) | Stays::BetweenTries(firing) => firing,
        }
    }

    /// `its firing 1 stays reserved`, or `its firing 1 stays between tries,
    /// its next try due`.
    fn words(self) -> String {
        match self {
            Stays::Reserved(firing) => format!("its firing {firing} stays reserved"),
            Stays::BetweenTries(firing) => {
                format!("its firing {firing} stays between tries, its next try due")
            }
        }
    }
}

impl ThreadUnavailable {
    /// The refusal of the launch of a firing chosen before, which stays as
    /// `stays` says.
    pub(crate) fn staying(self, stays: Stays) -> ThreadUnavailable {
        ThreadUnavailable {
            stays: Some(stays),
            ..self
        }
    }

    /// The firing it was to launch, in its net, where one had been chosen:
    /// one reserved or between tries, which stays so. `None` for one not
    /// yet chosen.
    ///
    /// Hidden: for the runner crate, which answers whoever waits for it.
    #[doc(hidden)]
    pub fn firing_kept(&self) -> Option<FiringId> {
        self.stays.map(Stays::firing)
    }

    /// The words of a [`ThreadUnavailable`], the net it names by its id.
    pub(crate) fn pieces(&self) -> Vec<Piece> {
        let so = match self.stays {
            None => "nothing was taken and no firing was recorded".to_owned(),
            Some(stays) => stays.words(),
        };
        launch_refused_pieces(
            &format!("transition {:?}", self.name),
            (&self.path, self.names.as_deref()),
            &format!(
                " did not launch: no thread could be had for its transition function ({}), so \
                 {so}; a transition function runs on a thread of its own unless its transition is \
                 declared inline",
                self.reason
            ),
        )
    }
}

/// `before`, the way down to the net it is in, a comma after a way, and
/// `after`: the words of a refusal of a launch in a net a way names.
fn launch_refused_pieces(
    before: &str,
    (path, names): (&[PathStep], Option<&CarrierNames>),
    after: &str,
) -> Vec<Piece> {
    let mut pieces = vec![Piece::text(before)];
    pieces.extend(way_pieces(path, names));
    if !path.is_empty() {
        pieces.push(Piece::text(","));
    }
    pieces.push(Piece::text(after));
    pieces
}

/// A launch of an async function
/// ([`NetBuilder::transition_async`](crate::NetBuilder::transition_async))
/// that no executor would take, so it did not launch: for a firing not yet
/// chosen no token was taken, no firing made and no id spent; a firing
/// [reserved](crate::Firing::is_reserved), which needs none until its
/// launch, stays reserved; and one [between
/// tries](crate::Firing::is_between_tries), whose next try is due, stays
/// between tries, its try due still. The message says so of the last two.
/// The outermost net of its tree had no [`Spawner`](crate::Spawner)
/// ([`Net::set_spawner`](crate::Net::set_spawner)), or its spawner refused
/// the task.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error("{}", own_words(&self.pieces()))]
pub struct NoSpawner {
    /// The transition that did not launch.
    pub transition: TransitionId,
    /// Its name, for the message.
    pub name: String,
    /// What the spawner said as it refused the task; `None` where the tree
    /// has no spawner.
    pub refused: Option<crate::firing::SpawnRefused>,
    /// The way down to its net from the net asked, as
    /// [`FiringFailed::path`] names it; empty for the net's own.
    pub path: Vec<PathStep>,
    /// The way's places and nets by name, for the message; `None` for the
    /// net's own.
    pub names: Option<Box<CarrierNames>>,
    /// The firing it was to launch, for the message, where one had been
    /// chosen: `None` for one not yet chosen.
    pub(crate) stays: Option<Stays>,
}

impl NoSpawner {
    /// The refusal of the launch of a firing chosen before, which stays as
    /// `stays` says.
    pub(crate) fn staying(self, stays: Stays) -> NoSpawner {
        NoSpawner {
            stays: Some(stays),
            ..self
        }
    }

    /// The firing it was to launch, as
    /// [`ThreadUnavailable::firing_kept`] says.
    ///
    /// Hidden: for the runner crate.
    #[doc(hidden)]
    pub fn firing_kept(&self) -> Option<FiringId> {
        self.stays.map(Stays::firing)
    }

    /// The words of a [`NoSpawner`], the net it names by its id.
    pub(crate) fn pieces(&self) -> Vec<Piece> {
        let so = self
            .stays
            .map_or_else(String::new, |stays| format!(", so {}", stays.words()));
        launch_refused_pieces(
            &format!("transition {:?}", self.name),
            (&self.path, self.names.as_deref()),
            &format!(
                " cannot launch: {}{so}",
                no_spawner_words(self.refused.as_ref())
            ),
        )
    }
}

/// Why an async function's task found no executor, in words.
fn no_spawner_words(refused: Option<&crate::firing::SpawnRefused>) -> String {
    match refused {
        None => "its function is async, and its tree has no spawner to hand its task to: give \
                 the outermost net one with Net::set_spawner"
            .to_owned(),
        Some(refused) => {
            format!("its function is async, and its spawner refused its task: {refused}")
        }
    }
}

/// A call that would have waited for an async function whose executor runs
/// tasks only on the calling thread
/// ([`Spawner::on_calling_thread`](crate::Spawner::on_calling_thread)):
/// nothing would run the function while the call waited, so the wait is
/// refused, and it changed nothing. A [`wait`](crate::Net::wait), a fire, a
/// step or a launch that waits, and a run, for a firing in flight, a try
/// not yet launched, or the return of a function the engine abandoned. A
/// fire, named or the net's choice, and a launch, that would wait for an
/// async function are refused before they launch, in whichever net the turn of
/// an unnamed fire falls to. A step that waits is refused
/// before its first choice where any of its net's firable transitions is
/// async, since which of them it launches is known only as it launches. A
/// run that comes to such a wait leaves what it launched in flight, for
/// [`catch_up`](crate::Net::catch_up) to land once the executor has run
/// it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error("{}", own_words(&self.pieces()))]
pub struct WaitWouldBlock {
    /// The firing the call would have waited for: in flight, between
    /// tries, or abandoned; `None` for one refused before its launch.
    pub firing: Option<FiringId>,
    /// Its transition.
    pub transition: TransitionId,
    /// Its name, for the message.
    pub name: String,
    /// The way down to its net from the net asked, as
    /// [`FiringFailed::path`] names it; empty for the net's own.
    pub path: Vec<PathStep>,
    /// The way's places and nets by name, for the message; `None` for the
    /// net's own.
    pub names: Option<Box<CarrierNames>>,
}

impl WaitWouldBlock {
    /// The words of a [`WaitWouldBlock`], the net it names by its id.
    pub(crate) fn pieces(&self) -> Vec<Piece> {
        let firing = match self.firing {
            Some(firing) => format!("firing {firing}"),
            None => "a firing".to_owned(),
        };
        launch_refused_pieces(
            &format!("a wait for {firing} of transition {:?}", self.name),
            (&self.path, self.names.as_deref()),
            " would block: its function is async, and its executor runs tasks only on the \
             calling thread; land it with catch_up once the executor has run it",
        )
    }
}

/// Which limit of an arc reads a net parameter
/// ([`NetError::ParamBreaksLimits`]), by the name it is declared with. Hidden: its
/// name is not settled.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ArcLimit {
    /// Its `at_least`.
    AtLeast,
    /// Its `at_most`.
    AtMost,
}

/// The word it is declared with, as the protocol writes it: `at_least`.
impl std::fmt::Display for ArcLimit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            ArcLimit::AtLeast => "at_least",
            ArcLimit::AtMost => "at_most",
        })
    }
}

/// Why a transition asked to fire is not enabled: the
/// first of these that applies, in this order. Where a shortage of tokens
/// and a place's limit both hold it back, the shortage is told,
/// [`NoBinding`](NotEnabledReason::NoBinding).
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum NotEnabledReason {
    /// It is switched off ([`Net::switch_off`](crate::Net::switch_off)).
    SwitchedOff {
        /// The reserved firing a [`launch`](crate::Net::launch) named,
        /// which stays reserved; `None` for a fire.
        firing: Option<FiringId>,
    },
    /// Its [auto-concurrency](crate::TransitionBuilder::auto_concurrency)
    /// is reached: this many of its firings are in flight.
    AutoConcurrencyReached {
        /// Its auto-concurrency.
        auto_concurrency: u32,
    },
    /// It has no binding: an input place holds too few tokens, an
    /// inhibitor arc's place too many, or a filter or its guard says no.
    NoBinding,
    /// It has no binding, and an arc of it whose filter accepts only a token
    /// with [nothing in flight inside](crate::Filter::nothing_in_flight_inside)
    /// has accepted none: it waits for the work inside a token to end. Told
    /// after any place's limit. Hidden: its name is not settled.
    #[doc(hidden)]
    WorkInside {
        /// What it waits for.
        work: Box<crate::WorkInside>,
        /// The sentence that says so.
        why: Box<str>,
    },
    /// It has no binding, and the filter of an arc of it refused a token whose
    /// key `quiescent` or `completed` is false because a designer's function failed
    /// in a net the token carries.
    FailureInside {
        /// Why it is not enabled, as it would be told were the key false for
        /// any other cause: [`NoBinding`](NotEnabledReason::NoBinding), or that
        /// it waits for the work inside a token to end.
        reason: Box<NotEnabledReason>,
        /// The failure.
        failure: Box<crate::FailureInside>,
    },
    /// It has no binding, and the filter of an arc of it refused a token that lacks
    /// the key `completed`, since the nets it carries declare no completion criteria.
    NoCompletionCriteria {
        /// Why it is not enabled, as it would be told were the token refused for any
        /// other cause.
        reason: Box<NotEnabledReason>,
        /// The token.
        token: Box<crate::WaitingToken>,
    },
    /// Its [binding function](crate::binding_function) answered more tokens
    /// for an arc than the arc's own
    /// [`at_most`](crate::ResetArc::at_most), which no change of the places
    /// would let go: told before any place's limit. The answer is never cut
    /// ([`cut_to_limits`](crate::BindingFunction::cut_to_limits) cuts one). The
    /// first such arc, in the order declared.
    AtMost {
        /// The input arc.
        arc: String,
        /// Its place.
        place: PlaceId,
        /// The place's name.
        name: String,
        /// The most one firing moves through the arc.
        at_most: u32,
        /// How many the firing would take.
        taking: u32,
    },
    /// A place it takes from keeps its
    /// [minimum](crate::NetBuilder::minimum): what the firing would take
    /// would leave fewer present. The first such place, in arc order.
    KeepsMinimum {
        /// The input arc whose take it holds back: the first of a number
        /// that takes from the place, or an arc of every token held below
        /// its least.
        arc: String,
        /// The place.
        place: PlaceId,
        /// Its name, for the message.
        name: String,
        /// Its minimum.
        minimum: u32,
        /// How many tokens are present there.
        present: u32,
        /// How many the firing would take.
        taking: u32,
    },
    /// A place it produces into has too little room under its
    /// [capacity](crate::NetBuilder::capacity) for the most its arc may
    /// carry ([`Net::holding`](crate::Net::holding)). The first such place,
    /// after every minimum is kept.
    NoRoom {
        /// The output arc into it whose most the room is short of.
        arc: String,
        /// The place.
        place: PlaceId,
        /// Its name, for the message.
        name: String,
        /// The room it has.
        room: u32,
        /// The room the firing needs there.
        needs: u32,
    },
    /// No token an arc that [reaches](crate::TakeArc::reaching) into the
    /// nets its tokens carry would take has, in its net, the room an entry
    /// of the reach needs at a place with a
    /// [capacity](crate::NetBuilder::capacity): the room of the token the
    /// arc would take were no room looked at, after every limit of this
    /// net's own places.
    NoRoomInCarriedNet {
        /// The input arc that would take the token, whose reach needs the
        /// room.
        arc: String,
        /// The place the token is in, of this net.
        from: PlaceId,
        /// Its name, for the message.
        from_name: String,
        /// The token.
        token: TokenId,
        /// The net it carries that has too little room.
        net: NetId,
        /// That net, by the template that built it or its id, for the
        /// message.
        net_name: String,
        /// The place of that net.
        place: PlaceId,
        /// Its name, for the message.
        name: String,
        /// The room it has.
        room: u32,
        /// The room the firing needs there.
        needs: u32,
    },
    /// A quantitative place it takes an amount from has less than that
    /// available above its [minimum](crate::NetBuilder::minimum). Hidden: its
    /// name is not settled.
    #[doc(hidden)]
    AmountKeepsMinimum {
        /// The input arc whose amount does not fit.
        arc: String,
        /// The place.
        place: PlaceId,
        /// Its name, for the message.
        name: String,
        /// The amount the arc takes.
        asked: AnyAmount,
        /// What is present above the minimum; or the number the place keeps,
        /// where the amount, one time's of a batch transition, is too small to
        /// change it.
        had: AnyAmount,
        /// The reason in words.
        why: Box<str>,
        /// Every further reason the same take does not fit, what is being
        /// read there: an [`AmountOwnRead`](NotEnabledReason::AmountOwnRead),
        /// then an [`AmountRead`](NotEnabledReason::AmountRead).
        also: Box<Vec<NotEnabledReason>>,
    },
    /// An amount its binding function gave is above the most of an arc that
    /// moves it. Hidden: its name is not settled.
    #[doc(hidden)]
    AmountAtMost {
        /// The arc, an input arc that takes or an output arc that puts.
        arc: String,
        /// The place.
        place: PlaceId,
        /// Its name, for the message.
        name: String,
        /// The amount given.
        asked: AnyAmount,
        /// The arc's most, as it stands.
        had: AnyAmount,
        /// The reason in words.
        why: Box<str>,
    },
    /// What the transition itself reads at the place forbids its take too:
    /// told beside a minimum alone, in its `also`. Hidden: its name is not
    /// settled.
    #[doc(hidden)]
    AmountOwnRead {
        /// The input arc whose amount does not fit.
        arc: String,
        /// The place.
        place: PlaceId,
        /// Its name, for the message.
        name: String,
        /// The amount the arc takes.
        asked: AnyAmount,
        /// What is present above what the transition reads.
        had: AnyAmount,
        /// The reason in words.
        why: Box<str>,
    },
    /// What other firings read at the place forbids the take: told beside a
    /// minimum, in its `also`, and alone of a take whose amount its binding
    /// function gave, since a fixed one waits. Hidden: its name is not settled.
    #[doc(hidden)]
    AmountRead {
        /// The input arc whose amount does not fit.
        arc: String,
        /// The place.
        place: PlaceId,
        /// Its name, for the message.
        name: String,
        /// The amount the arc takes.
        asked: AnyAmount,
        /// What is present above the most that other firings read.
        had: AnyAmount,
        /// The reason in words.
        why: Box<str>,
    },
    /// A quantitative place it puts an amount into has less room than that
    /// less the firing's own take there. Hidden: its name is not
    /// settled.
    #[doc(hidden)]
    NoRoomForAmount {
        /// The output arc whose amount does not fit.
        arc: String,
        /// The place.
        place: PlaceId,
        /// Its name, for the message.
        name: String,
        /// The amount the arc puts, less what the firing takes there.
        asked: AnyAmount,
        /// The room there before that take; or the number the place keeps,
        /// where what is asked, one time's of a batch transition, is too small
        /// to change it.
        had: AnyAmount,
        /// The reason in words.
        why: Box<str>,
    },
}

/// The figures of a reason are finite, so each is equal to itself.
impl Eq for NotEnabledReason {}

impl std::fmt::Display for NotEnabledReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NotEnabledReason::SwitchedOff { firing: None } => f.write_str("switched off"),
            NotEnabledReason::SwitchedOff {
                firing: Some(firing),
            } => write!(f, "switched off; its firing {firing} stays reserved"),
            NotEnabledReason::AutoConcurrencyReached { auto_concurrency } => {
                write!(f, "its auto-concurrency, {auto_concurrency}, is reached")
            }
            NotEnabledReason::NoBinding => f.write_str("no binding"),
            NotEnabledReason::AtMost {
                arc,
                at_most,
                taking,
                ..
            } => write!(
                f,
                "input arc {arc:?} takes at most {at_most}: the firing would take {taking}"
            ),
            NotEnabledReason::KeepsMinimum {
                name,
                minimum,
                present,
                taking,
                ..
            } => write!(
                f,
                "place {name:?} keeps {minimum}: {present} {} present and the firing would take \
                 {taking}",
                if *present == 1 { "is" } else { "are" }
            ),
            NotEnabledReason::NoRoom {
                name, room, needs, ..
            } => write!(
                f,
                "no room in place {name:?}: it has room for {room} and the firing needs {needs}"
            ),
            NotEnabledReason::NoRoomInCarriedNet {
                from_name,
                token,
                net_name,
                name,
                room,
                needs,
                ..
            } => write!(
                f,
                "no room in place {name:?} of net {net_name:?}, which token {} of place \
                 {from_name:?} carries: it has room for {room} and the firing needs {needs}",
                token.0
            ),
            NotEnabledReason::AmountKeepsMinimum { why, also, .. } => {
                f.write_str(why)?;
                also.iter()
                    .try_for_each(|reason| write!(f, "; also, {reason}"))
            }
            NotEnabledReason::WorkInside { why, .. } => f.write_str(why),
            NotEnabledReason::FailureInside { reason, failure } => {
                write!(f, "{reason}; {failure}")
            }
            NotEnabledReason::NoCompletionCriteria { reason, token } => match token.id {
                Some(id) => write!(
                    f,
                    "{reason}; key \"completed\" of token {id} at {} is absent: its nets declare \
                     no completion criteria",
                    crate::waiting::said_at(&token.name, token.subnet.as_deref()),
                ),
                None => write!(
                    f,
                    "{reason}; key \"completed\" of the subnet of {:?} is absent: it declares no \
                     completion criteria",
                    token.name,
                ),
            },
            NotEnabledReason::NoRoomForAmount { why, .. }
            | NotEnabledReason::AmountAtMost { why, .. }
            | NotEnabledReason::AmountOwnRead { why, .. }
            | NotEnabledReason::AmountRead { why, .. } => f.write_str(why),
        }
    }
}

/// The message of a [`NetError::ReachWithoutMost`]: for a token arriving in
/// `arriving`, or for a transition function's put.
fn reach_without_most_message(
    arriving: Option<&str>,
    transition: &str,
    arc: &str,
    reached: &str,
    capacity: u32,
) -> String {
    match arriving {
        Some(place) => format!(
            "place {place:?} refuses a token whose net has a capacity of {capacity} at \
             {reached:?}, since {}",
            reach_without_most(transition, arc, reached)
        ),
        None => format!(
            "cannot put a token into {reached:?}, which has a capacity of {capacity}, from a \
             transition function: {}",
            reach_without_most(transition, arc, reached)
        ),
    }
}

/// The message of a [`NetError::ReachesAnAmount`] or a
/// [`BuildError::ReachesAnAmount`].
fn reaches_an_amount_words(
    place: &str,
    net: &str,
    transition: &str,
    arc: &str,
    reached: &str,
) -> String {
    format!(
        "a token that carries net {net:?} arriving in place {place:?} is refused: input arc \
         {arc:?} of transition {transition:?} takes from there and reaches place {reached:?} of \
         that net, a quantitative place, and no transition function changes an amount in a net it \
         takes. Leave the place out of the reach, and put what is to change it at another place \
         there, as a token"
    )
}

/// The message of a [`NetError::NetsShareName`] or a
/// [`BuildError::NetsShareName`].
fn nets_share_name_words(place: &str, name: &str) -> String {
    format!(
        "a token for place {place:?} carries two nets named {name:?}: a token's nets are known \
         by their names, so each has one of its own"
    )
}

/// The most a reach lets a transition function put, and what it has put, in
/// a [`NetError::BeyondReach`].
fn beyond_reach_words(most: u32, put: u32) -> String {
    match most {
        0 => String::from(
            "stating only a removal, so the transition function may put none there: \
             state what it puts on the reach",
        ),
        1 => format!(
            "with at most 1 token, and the transition function has put {put} there \
             already"
        ),
        _ => format!(
            "with at most {most} tokens, and the transition function has put {put} \
             there already"
        ),
    }
}

/// The most a reach lets a transition function remove, and what it has
/// removed, in a [`NetError::RemovalBeyondReach`].
fn removal_beyond_reach_words(most: u32, removed: u32) -> String {
    match most {
        0 => String::from(
            "stating no removal, so the transition function may remove none there: \
             state what it removes on the reach, with removes, removes_at_least or removes_at_most",
        ),
        1 => format!(
            "removing at most 1 token, and the transition function has removed \
             {removed} there already"
        ),
        _ => format!(
            "removing at most {most} tokens, and the transition function has removed \
             {removed} there already"
        ),
    }
}

/// Why an arc's reach with no most is refused at a place with a capacity,
/// and what to declare.
fn reach_without_most(transition: &str, arc: &str, reached: &str) -> String {
    format!(
        "arc {arc:?} of transition {transition:?} reaches {reached:?} and declares no most \
         there: declare a most on the reach, a number or as many as an input arc took, so that \
         each firing can reserve room there"
    )
}

/// A net held still, which launches nothing: a firable transition of a net
/// around it waits for a token whose nets have a firing in flight, and a
/// token of its binding, or one a filter over all of its reset arcs would be
/// handed, carries this net or a net around this one, so that what is in
/// flight lands and the token it waits for comes free. The hold is the
/// nets' own, whoever drives them: a [`fire`](crate::Net::fire), a
/// [`step`](crate::Net::step) or a [`launch`](crate::Net::launch) asked of
/// a held net is refused, and so is a run when it starts. The net around
/// works its holds out as an unnamed `fire`, a `step` or a step of a run there
/// makes its first offer, and again after its last launch, and one that fails,
/// as it does so too, leaves the holds of its first offer; a fire by name changes none. A hold lasts until one of those moments
/// finds that transition offered to the selector, no longer firable, or
/// waiting only for firings reserved or between tries: it goes on while the
/// transition waits for a thread, or, on an arc that takes, for one of those
/// tokens that a launched firing reads or an abandoned function keeps.
/// Nothing changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error("{}", own_words(&self.pieces()))]
pub struct NetHeld {
    /// The transition that is firable and waits.
    pub transition: TransitionId,
    /// Its name, for the message.
    pub name: String,
    /// The net it is in, around the net asked.
    pub net: NetId,
    /// The way down from that net to the net it holds, the net asked or a
    /// net around it, as [`FiringFailed::path`] names it.
    pub path: Vec<PathStep>,
    /// The net it is in, by the template that built it or its id, for the
    /// message.
    pub around: String,
}

impl NetHeld {
    /// The words of a [`NetHeld`], the net around by its id.
    pub(crate) fn pieces(&self) -> Vec<Piece> {
        vec![
            Piece::text(format!(
                "the net is held still, since transition {:?} of ",
                self.name
            )),
            Piece::named(Some(self.net), &self.around),
            Piece::text(
                " is firable and waits; it launches nothing until that transition has its turn \
                 in its net, is no longer firable or waits only for firings reserved or between \
                 tries",
            ),
        ]
    }
}

/// A [`launch`](crate::Net::launch) or a [`cancel`](crate::Net::cancel)
/// that named nothing reserved: a transition with no reserved firing, or
/// one that does not
/// [wait for its launch](crate::TransitionBuilder::waits_for_launch), or a
/// firing that is not reserved, launched already, ended or never begun.
/// Nothing changed: the reservations stand as they were.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error("{}", own_words(&not_reserved_pieces(self)))]
pub struct NotReserved {
    /// The net asked.
    pub net: NetId,
    /// The transition named, and its name; `None` where a firing was named.
    pub transition: Option<(TransitionId, String)>,
    /// The firing named; `None` where a transition was named.
    pub firing: Option<FiringId>,
    /// Whether the transition named waits for its launch: false says why
    /// it has nothing reserved.
    pub waits_for_launch: bool,
    /// Whether a cancel asked, not a launch.
    pub cancel: bool,
    /// When the next try of the firing named is due, where it is between
    /// tries ([`TransitionBuilder::tries`](crate::TransitionBuilder::tries)):
    /// it launches then, not on request.
    pub next_try_at: Option<crate::SystemTime>,
    /// The net asked, by the template that built it or its id's `Debug`
    /// form, for a caller that names nets its own way.
    pub(crate) net_name: String,
}

impl NotReserved {
    /// What a launch, or a cancel, acts on, said after what is not
    /// reserved.
    pub fn acts_on(&self) -> &'static str {
        if self.cancel {
            "a cancel cancels a firing that waits for its launch"
        } else {
            "a launch launches a firing that waits for it"
        }
    }
}

/// A wait for a firing that has not ended and that the net asked cannot
/// bring to its end ([`Net::wait`](crate::Net::wait)). It waited for nothing,
/// and both nets are as they were.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error("{}", own_words(&self.pieces()))]
pub struct FiringOutOfReach {
    /// The net asked to wait.
    pub net: NetId,
    /// The firing, by its id in its own net.
    pub firing: FiringId,
    /// Its transition, by its id in its own net.
    pub transition: TransitionId,
    /// The transition's name, for the message.
    pub name: String,
    /// The net the firing is in.
    pub from: NetId,
    /// Why the net asked cannot bring it to its end.
    pub why: OutOfReach,
    /// The net asked, by the template that built it or its id's `Debug`
    /// form, for a caller that names nets its own way.
    pub(crate) net_name: String,
}

/// Why a net cannot bring a firing to its end ([`FiringOutOfReach`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum OutOfReach {
    /// The firing's net is in no place of the tree of the net asked.
    AnotherTree,
    /// The net asked is one a scope lends
    /// ([`Net::nested_scope`](crate::Net::nested_scope),
    /// [`Net::subnet_scope`](crate::Net::subnet_scope)), and the firing's net
    /// is among the nets around it, which the scope holds.
    AroundTheScope,
    /// The firing's net is inside the net asked, on a token that a
    /// [`Loan`](crate::Loan) keeps, which the program has not dropped. Nothing
    /// lands or fails in the net until then.
    KeptByALoan,
}

impl FiringOutOfReach {
    /// The words of a [`FiringOutOfReach`], the net asked by its id.
    pub(crate) fn pieces(&self) -> Vec<Piece> {
        let firing = firing_of(self.firing, &self.name);
        let after = match &self.why {
            OutOfReach::AnotherTree => format!(
                " cannot reach {firing}: its net is in another tree; wait for it on a net of that \
                 tree"
            ),
            OutOfReach::AroundTheScope => format!(
                " cannot reach {firing}: its net is around the net that this scope lends; wait \
                 for it once the scope has ended"
            ),
            OutOfReach::KeptByALoan => format!(
                " cannot end {firing}: a loan that the program has not dropped keeps the token \
                 that carries its net, and nothing lands there until the loan is dropped"
            ),
        };
        vec![
            Piece::text("a wait on "),
            Piece::Named {
                id: Some(self.net),
                name: self.net_name.clone(),
                own: format!("the net {:?}", self.net),
            },
            Piece::text(after),
        ]
    }
}

/// [`NotReserved`]'s message: what is not reserved, and what a launch
/// launches or a cancel cancels, or how a transition that does not wait
/// launches; the net asked by its id.
pub(crate) fn not_reserved_pieces(refused: &NotReserved) -> Vec<Piece> {
    let (net, acts_on) = (refused.net, refused.acts_on());
    let (before, after) = match (&refused.transition, refused.firing) {
        (Some((_, name)), _) if !refused.waits_for_launch => (
            format!("transition {name:?} of "),
            " does not wait for its launch; its firings launch as they are chosen".to_owned(),
        ),
        (Some((_, name)), _) => (
            format!("transition {name:?} of "),
            format!(" has no firing reserved; {acts_on}"),
        ),
        (None, Some(firing)) => match refused.next_try_at {
            Some(at) => (
                format!("firing {firing} of "),
                format!(
                    " is between tries, its next try due at {}; it launches then, not on request",
                    crate::clock::written(at)
                ),
            ),
            None => (
                format!("firing {firing} of "),
                format!(" is not reserved; {acts_on}"),
            ),
        },
        (None, None) => ("nothing is reserved in ".to_owned(), format!("; {acts_on}")),
    };
    vec![
        Piece::text(before),
        Piece::Named {
            id: Some(net),
            name: refused.net_name.clone(),
            own: format!("the net {net:?}"),
        },
        Piece::text(after),
    ]
}

/// A transition firable and able to launch as far as its tokens go, whose
/// transition function would take its tree past the thread limit: every
/// launch is judged against the limit its caller states, the `threads` of
/// [`Launch`](crate::Launch) or of a run's [`Mode`](crate::drivers::Mode),
/// which is then in force in the tree, else the one in force there
/// ([`Net::threads`](crate::Net::threads)), and the calls of transition functions on threads anywhere in the net's
/// tree, the nets around it included, each using `1 / per_thread` of one.
/// Where the system refuses a thread below the limit while such a call is
/// in use, that is the limit reached too, `refused` true, for every launch
/// in the tree ([`Net::thread_refused`](crate::Net::thread_refused)).
/// Nothing changed: it may launch once a call's share is given back
/// anywhere in the tree, which happens only as a net records how a call
/// ended, its firing landed or failed or its try failed, or tells an
/// abandoned function's return.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error(
    "transition {name:?} waits for a thread, since {}; it may launch once a call's share is given \
     back",
    thread_words(*.limit, .in_use, *.refused)
)]
pub struct WaitingForThread {
    /// The transition that waits.
    pub transition: TransitionId,
    /// Its name, for the message.
    pub name: String,
    /// The thread limit the launch was judged against.
    pub limit: std::num::NonZeroUsize,
    /// The threads in use: how many functions are in flight on a thread at
    /// each `per_thread`, in increasing order of it.
    pub in_use: std::collections::BTreeMap<std::num::NonZeroU32, u64>,
    /// Whether the system refused a thread below the limit.
    pub refused: bool,
}

/// The words of a [`WaitingForThread`] after "since": the system's
/// refusal where there is one, the threads in use against the limit, and
/// the functions running on threads that use them.
fn thread_words(
    limit: std::num::NonZeroUsize,
    in_use: &std::collections::BTreeMap<std::num::NonZeroU32, u64>,
    refused: bool,
) -> String {
    let refusal = if refused {
        "the system refused a thread while a transition function in the net's tree runs on one, \
         and "
    } else {
        ""
    };
    let used: Vec<String> = in_use
        .iter()
        .map(|(per_thread, count)| match per_thread.get() {
            1 => format!("{count} on a thread of its own"),
            share => format!("{count} at {share} to a thread"),
        })
        .collect();
    let by = if used.is_empty() {
        String::new()
    } else {
        format!(", by functions running on threads: {}", used.join(", "))
    };
    format!(
        "{refusal}{} of the thread limit of {limit} is in use{by}",
        threads_in_use_said(in_use)
    )
}

/// The threads in use, `Σ n / p` over `in_use`, `n` functions at each
/// `per_thread` `p`: a whole number, `2`, or a fraction in lowest terms,
/// `3/2`. A sum past what 128 bits hold is written share by share,
/// `1 + 2/4`, as exact.
fn threads_in_use_said(in_use: &std::collections::BTreeMap<std::num::NonZeroU32, u64>) -> String {
    fn gcd(mut a: u128, mut b: u128) -> u128 {
        while b != 0 {
            (a, b) = (b, a % b);
        }
        a
    }
    let sum = in_use
        .iter()
        .try_fold((0_u128, 1_u128), |(top, bottom), (per_thread, &count)| {
            let per_thread = u128::from(per_thread.get());
            let top = top
                .checked_mul(per_thread)?
                .checked_add(u128::from(count).checked_mul(bottom)?)?;
            let bottom = bottom.checked_mul(per_thread)?;
            let common = gcd(top, bottom);
            Some((top / common, bottom / common))
        });
    match sum {
        Some((top, 1)) => top.to_string(),
        Some((top, bottom)) => format!("{top}/{bottom}"),
        None => in_use
            .iter()
            .map(|(per_thread, count)| match per_thread.get() {
                1 => count.to_string(),
                share => format!("{count}/{share}"),
            })
            .collect::<Vec<_>>()
            .join(" + "),
    }
}

/// What a limit's words say of a function that failed as it returned late,
/// and of a firing held up past the limit.
const FAILED_LATE: &str = "it failed late";

/// The end of the words of a [`TimedOut`] or a [`DeadlinePassed`], and of
/// those of a cancel that stopped an async function, in the
/// Python library's words where it has them: what became of the firing's
/// transition function; for a firing `between` tries, that no try runs
/// again; and, for one that ended late, whether it failed, `raised`, or
/// gave a result, which is refused.
pub(crate) fn function_after_its_time(
    begun: bool,
    abandoned: bool,
    between: bool,
    stopped: bool,
    raised: bool,
) -> &'static str {
    if abandoned {
        "its function, abandoned, has not returned, and no net launches beside it until it returns"
    } else if between {
        "it was between tries, and its next try never runs"
    } else if stopped {
        "its async function was stopped, and nothing runs on"
    } else if raised {
        FAILED_LATE
    } else if begun {
        "it ended late, and its result is refused"
    } else {
        "its transition function had not begun, and never runs"
    }
}

/// What a firing that ran out of its transition's real-time limit fails
/// with: the [`FiringFailed::error`] of a failure of kind
/// [`FailureKind::TimedOut`](crate::FailureKind::TimedOut). Its words say
/// what became of its transition function, in the Python library's words:
/// `firing 3 of transition "Glaze" ran out of its real_time_limit of 0.05 s:
/// its function, abandoned, has not returned, and no net launches beside it
/// until it returns`, `...: it ended late, and its result is refused`,
/// `...: it failed late` for a function that failed as it returned late, or
/// whose placement function did, or `...: its transition function had not
/// begun, and never runs`; and where another firing held its net as the limit
/// passed, `...; its limit passed 0.05 s after its launch, and it failed
/// late, since firing 1 of transition "Assign" of net "hall" held its net`,
/// or `...: it failed late, since firing 1 ...` for a function that failed.
///
/// Its [`source`](std::error::Error::source) is what the function failed
/// with as it returned late, its own `Err` or panic or its placement
/// function's panic, or a panic of an async function's future as the
/// engine stopped it: also where the firing tells a write refused to the
/// function after the limit, in its place ([`FiringFailed::later`]).
/// `None` for a function that returned well, or has not returned,
/// abandoned. Equal where every field is and their sources say the same.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct TimedOut {
    /// The firing that ran out of time.
    pub firing: FiringId,
    /// Its transition.
    pub transition: TransitionId,
    /// That transition's name, for the message.
    pub name: String,
    /// The limit.
    pub limit: std::time::Duration,
    /// Whether its transition function had begun, as one on a thread has
    /// once its firing launches; false when it had not, and never runs.
    pub begun: bool,
    /// Whether its function had begun and not returned, and the engine
    /// abandoned it ([`Net::abandoned`](crate::Net::abandoned)); false when
    /// it had returned, late, had not begun, or was an async function
    /// stopped.
    pub abandoned: bool,
    /// The firing that held its net with a token as its limit passed, the
    /// last to let go: what the words say.
    pub(crate) held_by: Option<HeldLate>,
    /// Whether it was an async function the engine stopped before it
    /// returned, between the steps of its task, so that nothing runs on:
    /// what the words say.
    pub(crate) stopped: bool,
    /// What its function, or its placement function, failed with as it
    /// returned late, or its async function's future as it was stopped:
    /// its source.
    pub(crate) failure: Option<std::sync::Arc<dyn std::error::Error + Send + Sync>>,
}

/// What a firing that had not landed when its net's clock read its
/// [net-time deadline](crate::TransitionBuilder::net_time_deadline) fails
/// with: the [`FiringFailed::error`] of a failure of kind
/// [`FailureKind::DeadlinePassed`](crate::FailureKind::DeadlinePassed), in
/// the Python library's words: `firing 3 of transition "Glaze" had not
/// landed by its net-time deadline, 2027-01-15T09:05:00.000Z: its function,
/// abandoned, has not returned, and no net launches beside it until it
/// returns`, and as a [`TimedOut`] ends, `...: it ended late, and its result
/// is refused` and so on; for a firing between tries, `...: it was between
/// tries, and its next try never runs`; where another firing held its net
/// as the deadline passed, `...; it failed late, since firing 1 of transition
/// "Look" of net "yard" held its net`; and for one whose deadline the
/// clock read already at its launch, `...: its deadline was its launch, so
/// its transition function never started`. Its
/// [`source`](std::error::Error::source) is a [`TimedOut`]'s.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct DeadlinePassed {
    /// The firing that had not landed by its deadline.
    pub firing: FiringId,
    /// Its transition.
    pub transition: TransitionId,
    /// That transition's name, for the message.
    pub name: String,
    /// The deadline, on the net's clock: the instant the firing tells as
    /// its [`deadline_at`](crate::Firing::deadline_at).
    pub deadline_at: crate::SystemTime,
    /// Whether its transition function had begun, as one on a thread has
    /// once its firing launches; false when it had not, and never runs.
    pub begun: bool,
    /// Whether its function had begun and not returned, and the engine
    /// abandoned it ([`Net::abandoned`](crate::Net::abandoned)); false when
    /// it had returned, late, had not begun, or was an async function
    /// stopped.
    pub abandoned: bool,
    /// Whether it was between tries, its earlier try ended and its next not
    /// launched: what the words say.
    pub(crate) between: bool,
    /// The firing that held its net with a token as its deadline passed, the
    /// last to let go: what the words say.
    pub(crate) held_by: Option<HeldLate>,
    /// Whether the clock read its deadline already at its launch, so that
    /// its transition function never started: what the words say.
    pub(crate) at_launch: bool,
    /// Whether it was an async function the engine stopped before it
    /// returned, between the steps of its task, so that nothing runs on:
    /// what the words say.
    pub(crate) stopped: bool,
    /// What its function, or its placement function, failed with as it
    /// returned late, or its async function's future as it was stopped:
    /// its source.
    pub(crate) failure: Option<std::sync::Arc<dyn std::error::Error + Send + Sync>>,
}

/// The firing that held the net of another as the deadline or the real-time
/// limit of that one passed, or whose abandoned function did, and has let it
/// go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HeldLate {
    /// The firing, and its transition's name, in its net.
    pub(crate) firing: FiringId,
    pub(crate) name: String,
    /// Its net, and what the library's words call it.
    pub(crate) net: NetId,
    pub(crate) net_name: String,
    /// For its abandoned function, why that was abandoned.
    pub(crate) abandoned: Option<crate::event::FailureKind>,
}

impl HeldLate {
    /// Why a firing failed late, in words that follow `after`, which says
    /// what became of its function, and says already that it failed late
    /// where the function failed; `when` says when the limit passed.
    fn late(&self, after: &str, when: &str) -> Vec<Piece> {
        let why = match after == FAILED_LATE {
            true => String::from(", since "),
            false => format!("; {when}{FAILED_LATE}, since "),
        };
        let mut pieces = vec![Piece::text(why)];
        pieces.extend(self.pieces());
        pieces.push(Piece::text(" held its net"));
        pieces
    }

    /// `firing 1 of transition "Look" of net "yard"`, or `the function of
    /// ..., abandoned when its firing ran out of time,`.
    fn pieces(&self) -> Vec<Piece> {
        let firing = firing_of(self.firing, &self.name);
        let (before, after) = match self.abandoned {
            None => (firing, String::new()),
            Some(kind) => (
                format!("the function of {firing}"),
                format!(", abandoned when its firing {},", abandoned_how(kind)),
            ),
        };
        vec![
            Piece::text(format!("{before} of ")),
            Piece::named(Some(self.net), &self.net_name),
            Piece::text(after),
        ]
    }
}

/// Whether two limit errors' sources say the same: what equality of a
/// [`TimedOut`] or a [`DeadlinePassed`] asks of them.
fn same_failure(
    one: Option<&std::sync::Arc<dyn std::error::Error + Send + Sync>>,
    other: Option<&std::sync::Arc<dyn std::error::Error + Send + Sync>>,
) -> bool {
    match (one, other) {
        (None, None) => true,
        (Some(one), Some(other)) => one.to_string() == other.to_string(),
        _ => false,
    }
}

impl TimedOut {
    /// The pieces of its message, which names a net where another firing
    /// held the net of this one.
    pub(crate) fn pieces(&self) -> Vec<Piece> {
        let after = function_after_its_time(
            self.begun,
            self.abandoned,
            false,
            self.stopped,
            self.failure.is_some(),
        );
        let limit = seconds_g(self.limit);
        let mut pieces = vec![Piece::text(format!(
            "{} ran out of its real_time_limit of {limit} s: {after}",
            firing_of(self.firing, &self.name),
        ))];
        if let Some(held) = &self.held_by {
            let when = format!("its limit passed {limit} s after its launch, and ");
            pieces.extend(held.late(after, &when));
        }
        pieces
    }

    /// Whether its message names a net.
    pub(crate) fn names_a_net(&self) -> bool {
        self.held_by.is_some()
    }
}

impl std::fmt::Display for TimedOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&own_words(&self.pieces()))
    }
}

/// The source of a limit error: what its function failed with, itself,
/// for a caller to downcast.
impl std::error::Error for TimedOut {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.failure
            .as_deref()
            .map(|failure| failure as &(dyn std::error::Error + 'static))
    }
}

impl DeadlinePassed {
    /// The pieces of its message, which names a net where another firing
    /// held the net of this one.
    pub(crate) fn pieces(&self) -> Vec<Piece> {
        let after = if self.at_launch {
            "its deadline was its launch, so its transition function never started"
        } else {
            function_after_its_time(
                self.begun,
                self.abandoned,
                self.between,
                self.stopped,
                self.failure.is_some(),
            )
        };
        let mut pieces = vec![Piece::text(format!(
            "{} had not landed by its net-time deadline, {}: {after}",
            firing_of(self.firing, &self.name),
            crate::clock::written(self.deadline_at),
        ))];
        if let Some(held) = &self.held_by {
            pieces.extend(held.late(after, ""));
        }
        pieces
    }

    /// Whether its message names a net.
    pub(crate) fn names_a_net(&self) -> bool {
        self.held_by.is_some()
    }
}

impl std::fmt::Display for DeadlinePassed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&own_words(&self.pieces()))
    }
}

/// As a [`TimedOut`]'s.
impl std::error::Error for DeadlinePassed {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.failure
            .as_deref()
            .map(|failure| failure as &(dyn std::error::Error + 'static))
    }
}

impl PartialEq for TimedOut {
    fn eq(&self, other: &TimedOut) -> bool {
        (self.firing, self.transition, &self.name, self.limit)
            == (other.firing, other.transition, &other.name, other.limit)
            && (self.begun, self.abandoned, self.stopped)
                == (other.begun, other.abandoned, other.stopped)
            && self.held_by == other.held_by
            && same_failure(self.failure.as_ref(), other.failure.as_ref())
    }
}

impl Eq for TimedOut {}

impl PartialEq for DeadlinePassed {
    fn eq(&self, other: &DeadlinePassed) -> bool {
        (self.firing, self.transition, &self.name, self.deadline_at)
            == (
                other.firing,
                other.transition,
                &other.name,
                other.deadline_at,
            )
            && (
                self.begun,
                self.abandoned,
                self.between,
                self.at_launch,
                self.stopped,
            ) == (
                other.begun,
                other.abandoned,
                other.between,
                other.at_launch,
                other.stopped,
            )
            && self.held_by == other.held_by
            && same_failure(self.failure.as_ref(), other.failure.as_ref())
    }
}

impl Eq for DeadlinePassed {}

/// What a firing fails with at its launch when its transition's
/// [net-time deadline](crate::TransitionBuilder::net_time_deadline) fails:
/// its function answered no instant, answered one after
/// 9999-12-31T23:59:59.999Z, the last a clock keeps, or panicked. The
/// firing fails of kind
/// [`FailureKind::NetFunction`](crate::FailureKind::NetFunction), its
/// tokens put back, is not tried again, and its transition function is
/// never called: `the net_time_deadline of firing 3 of transition "Glaze"
/// answered no instant a clock keeps`, or `... panicked: <message>`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error(
    "the net_time_deadline of firing {firing} of transition {name:?} {}",
    match .panic {
        Some(message) => format!("panicked: {message}"),
        None => String::from("answered no instant a clock keeps"),
    }
)]
pub struct DeadlineFailed {
    /// The firing.
    pub firing: FiringId,
    /// Its transition.
    pub transition: TransitionId,
    /// That transition's name, for the message.
    pub name: String,
    /// The message of the function's panic, as a
    /// [`Panicked`] reads it, for one that panicked.
    pub panic: Option<String>,
}

/// The wait between the tries of a firing failed as its last try was found
/// failed, or as a parameter it reads changed: it answered no instant
/// ([`None`](Option::None)), panicked, or answered an instant after the
/// last a clock keeps. Handled as a deadline that fails at a launch is
/// ([`DeadlineFailed`]): the firing fails at once, of kind
/// [`FailureKind::NetFunction`](crate::FailureKind::NetFunction), its
/// tokens put back, and tries no more: `the wait_between_tries of firing 3
/// of transition "Charge" answered no instant a clock keeps`, or `...
/// panicked: <message>`. The try it followed, which no
/// [`TryFailed`](crate::Event::TryFailed) tells, is told after it, as
/// that would have told it ([`FiringFailed::later`]): `...; its try had
/// failed: <the try's failure>`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error(
    "the wait_between_tries of firing {firing} of transition {name:?} {}",
    match .panic {
        Some(message) => format!("panicked: {message}"),
        None => String::from("answered no instant a clock keeps"),
    }
)]
pub struct WaitFailed {
    /// The firing.
    pub firing: FiringId,
    /// Its transition.
    pub transition: TransitionId,
    /// That transition's name, for the message.
    pub name: String,
    /// The message of the function's panic, as a
    /// [`Panicked`] reads it, for one that panicked.
    pub panic: Option<String>,
}

/// `firing <firing> of transition "<name>"`, the name in double quotes as
/// every message writes a name: how every message names a firing of a
/// transition.
pub(crate) fn firing_of(firing: FiringId, name: &str) -> String {
    format!("firing {firing} of transition {name:?}")
}

/// A duration in seconds as Python's `format(seconds, "g")` writes it: six
/// significant digits, trailing zeros dropped, and an exponent below 1e-4
/// or from 1e6.
fn seconds_g(limit: std::time::Duration) -> String {
    let seconds = limit.as_secs_f64();
    if seconds == 0.0 {
        return "0".to_owned();
    }
    let scientific = format!("{seconds:.5e}");
    let (mantissa, exponent) = scientific
        .split_once('e')
        .expect("a number in scientific form has an exponent");
    let exponent: i32 = exponent.parse().expect("an exponent is a number");
    let trim = |text: &str| -> String {
        if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.').to_owned()
        } else {
            text.to_owned()
        }
    };
    if (-4..6).contains(&exponent) {
        let decimals = usize::try_from(5 - exponent).unwrap_or(0);
        trim(&format!("{seconds:.decimals$}"))
    } else {
        let sign = if exponent < 0 { '-' } else { '+' };
        format!("{}e{sign}{:02}", trim(mantissa), exponent.unsigned_abs())
    }
}

impl NetError {
    /// A copy of a refusal a net gives its transition function's write: one
    /// answers the function and one is kept for its firing, which fails with
    /// it, so that a refusal is made once. A `NetError` is not `Clone`, since
    /// some hold an error of another's making; no such refusal does.
    ///
    /// # Panics
    ///
    /// For an error that no write of a transition function is refused with.
    pub(crate) fn copied(&self) -> NetError {
        let copies = |also: &[NetError]| Box::new(also.iter().map(NetError::copied).collect());
        match self {
            NetError::NoSuchPlace { place } => NetError::NoSuchPlace { place: *place },
            NetError::NoSuchToken {
                place,
                name,
                token,
                also,
            } => NetError::NoSuchToken {
                place: *place,
                name: name.clone(),
                token: *token,
                also: copies(also),
            },
            NetError::RemovedAlready {
                place,
                name,
                token,
                also,
            } => NetError::RemovedAlready {
                place: *place,
                name: name.clone(),
                token: *token,
                also: copies(also),
            },
            NetError::InFlight {
                transition,
                name,
                firing,
                path,
                reserved,
                between_tries,
                names,
                also,
            } => NetError::InFlight {
                transition: *transition,
                name: name.clone(),
                firing: *firing,
                path: path.clone(),
                reserved: *reserved,
                between_tries: *between_tries,
                names: names.clone(),
                also: copies(also),
            },
            NetError::EncapsulatedNet {
                net,
                place,
                act,
                why,
                also,
            } => NetError::EncapsulatedNet {
                net: net.clone(),
                place: place.clone(),
                act,
                why: why.clone(),
                also: copies(also),
            },
            NetError::PlaceFull {
                place,
                name,
                capacity,
                held,
                present,
                adding,
                also,
            } => NetError::PlaceFull {
                place: *place,
                name: name.clone(),
                capacity: *capacity,
                held: *held,
                present: *present,
                adding: *adding,
                also: copies(also),
            },
            NetError::ReachWithoutMost {
                arriving,
                transition,
                arc,
                reached,
                capacity,
                also,
            } => NetError::ReachWithoutMost {
                arriving: arriving.clone(),
                transition: transition.clone(),
                arc: arc.clone(),
                reached: reached.clone(),
                capacity: *capacity,
                also: copies(also),
            },
            NetError::ReachesAnAmount {
                arriving,
                net,
                transition,
                arc,
                reached,
                also,
            } => NetError::ReachesAnAmount {
                arriving: arriving.clone(),
                net: net.clone(),
                transition: transition.clone(),
                arc: arc.clone(),
                reached: reached.clone(),
                also: copies(also),
            },
            NetError::NetsShareName { place, name, also } => NetError::NetsShareName {
                place: place.clone(),
                name: name.clone(),
                also: copies(also),
            },
            NetError::BeyondReach {
                net,
                place,
                transition,
                arc,
                most,
                put,
                also,
            } => NetError::BeyondReach {
                net: net.clone(),
                place: place.clone(),
                transition: transition.clone(),
                arc: arc.clone(),
                most: *most,
                put: *put,
                also: copies(also),
            },
            NetError::RemovalBeyondReach {
                net,
                place,
                transition,
                arc,
                most,
                removed,
                also,
            } => NetError::RemovalBeyondReach {
                net: net.clone(),
                place: place.clone(),
                transition: transition.clone(),
                arc: arc.clone(),
                most: *most,
                removed: *removed,
                also: copies(also),
            },
            NetError::BeingRead {
                place,
                name,
                token,
                act,
                reader,
                firing,
                abandoned,
                loan,
                between_tries,
                path,
                names,
                also,
            } => NetError::BeingRead {
                place: *place,
                name: name.clone(),
                token: *token,
                act,
                reader: reader.clone(),
                firing: *firing,
                abandoned: *abandoned,
                loan: *loan,
                between_tries: *between_tries,
                path: path.clone(),
                names: names.clone(),
                also: copies(also),
            },
            NetError::FiringAbandoned {
                firing,
                transition,
                name,
                kind,
                act,
                place,
                place_name,
                net,
                net_name,
            } => NetError::FiringAbandoned {
                firing: *firing,
                transition: *transition,
                name: name.clone(),
                kind: *kind,
                act,
                place: *place,
                place_name: place_name.clone(),
                net: *net,
                net_name: net_name.clone(),
            },
            NetError::KeyRefused { refused, also } => NetError::KeyRefused {
                refused: refused.clone(),
                also: copies(also),
            },
            other => unreachable!("no write of a transition function is refused so: {other}"),
        }
    }

    /// This error's message for a reader outside the process, with the
    /// nets it names written as the caller names them: a runner by the
    /// names on its wire, say, where the message says `NetId(7)` of a net
    /// no template built. Every place and transition it names is named by
    /// its name alone, without the id `Display` writes beside it, a token by
    /// its number, and a place or a transition that does not exist without
    /// its id.
    ///
    /// `net` is for the net a [`EncapsulatedNet`](NetError::EncapsulatedNet)
    /// names first, and the net written to of a
    /// [`BeyondReach`](NetError::BeyondReach),
    /// [`RemovalBeyondReach`](NetError::RemovalBeyondReach) or
    /// [`FiringAbandoned`](NetError::FiringAbandoned); `around` for the
    /// encapsulated net around of
    /// [`EncapsulatedRefusal::Around`], the nearest where a refused write
    /// tells of several. Each is two whole
    /// phrases, how the message first names the net and how it names it
    /// again: `("net \"Cabin\" (nested_id 17)", "net \"Cabin\" (nested_id
    /// 17)")`, or `("a net that is not loaded", "that net")`. `None` keeps
    /// the error's own name for that net, and every other net is named so,
    /// `net "Cabin"` or `net "NetId(7)"`. Every other word is the error's
    /// own, but where it says a firing's failure, which it says as a failed
    /// firing's text does ([`Net::drain_events_naming`](crate::Net::drain_events_naming)).
    ///
    /// ```
    /// use petritype::{EncapsulatedRefusal, NetError};
    ///
    /// let refused = NetError::EncapsulatedNet {
    ///     net: "Cabin".into(),
    ///     place: Some("Galley".into()),
    ///     act: "put a token into",
    ///     why: EncapsulatedRefusal::NotAPort,
    ///     also: Box::default(),
    /// };
    /// let cabin = "net \"Cabin\" (nested_id 17)";
    /// assert_eq!(
    ///     refused.message_naming(Some((cabin, cabin)), None),
    ///     "cannot put a token into \"Galley\" from outside net \"Cabin\" (nested_id 17), which \
    ///      is encapsulated: from outside it, tokens are written only at its ports, and \"Galley\" is \
    ///      not one. Mark the place as a port, start the net with the token in its definition, \
    ///      or declare the net exposed"
    /// );
    /// assert_eq!(refused.message_naming(None, None), refused.to_string());
    /// ```
    pub fn message_naming(
        &self,
        net: Option<(&str, &str)>,
        around: Option<(&str, &str)>,
    ) -> String {
        if let Some((pieces, nets)) = refusal_pieces(self) {
            return refusal_naming(&pieces, nets, net, around);
        }
        match self {
            NetError::FiringAbandoned { net_name: own, .. } => written(
                &abandoned_pieces(self).expect("a write refused to an abandoned function"),
                &[wording(net, own)],
                true,
            ),
            other => crate::said::outside_words(other, &mut |_| None)
                .unwrap_or_else(|| other.to_string()),
        }
    }
}

/// An erased [`Command`](crate::Command) the net would not carry out,
/// returned by [`Net::apply`](crate::Net::apply).
///
/// A rejected command changes nothing and emits nothing, so this error is
/// always a complete report: the net is exactly as it was before the call.
/// Most of it is a [`NetError`]: the erased route is where a wrong
/// type or a stale id can really arrive, since the typed API makes both a
/// compile error or a panic. The rest is the JSON route's own vocabulary,
/// where places and transitions travel by name and tokens as
/// `serde_json::Value`, so there are two more ways to be wrong before the net
/// is ever asked.
///
/// # Names and ids
///
/// An error escapes the scope the net lives in: a `?` in `main` prints the
/// message and exits the process, and by then an id alone is useless to the
/// person reading the log. These messages are read by humans far more often
/// than they are matched on by programs. Ids are the programs' side, and
/// [`Event`](crate::Event)s already serve it while the net is alive. So a
/// variant about a thing that *exists* carries both its id and its `name`:
/// the name goes in the `Display` message, and the id stays as the field a
/// program matches on. A not-found variant carries the id alone, because
/// there is no name to carry.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CommandError {
    /// The net rejected the command: an unknown place, transition or token,
    /// or a token of the wrong type for its place.
    #[error(transparent)]
    Net(#[from] NetError),
    /// A JSON command names a place that was not marked
    /// [`serializable`](crate::NetBuilder::serializable), so the net has no
    /// way to decode its tokens or, for
    /// [`Command::to_json`](crate::Command::to_json), to encode them.
    ///
    /// Serialisation is opt-in per place; mark the place in the builder.
    #[cfg(feature = "serde")]
    #[error("place {name:?} ({place:?}) is not marked serializable")]
    NotSerializable {
        /// The place whose tokens cannot cross a wire.
        place: PlaceId,
        /// The place's name, for the message; the id is the field to match
        /// on.
        name: String,
    },
    /// A JSON command named a place that does not exist.
    ///
    /// The JSON form addresses places by name rather than by
    /// [`PlaceId`], because a name is what an author or a saved file knows
    /// and it survives a change in declaration order.
    ///
    /// The name alone, and no id: the place does not exist, so there is no id
    /// to report, and the name is what the sender said. A load that names one
    /// is refused with [`NetError::UnknownPlace`].
    #[cfg(feature = "serde")]
    #[error("no place named {name:?}")]
    UnknownPlace {
        /// The name that matched no place.
        name: String,
    },
    /// A JSON command named a transition that does not exist.
    ///
    /// The name alone, as for
    /// [`UnknownPlace`](CommandError::UnknownPlace): nothing exists to
    /// have an id.
    #[cfg(feature = "serde")]
    #[error("no transition named {name:?}")]
    NoSuchTransitionName {
        /// The name that matched no transition.
        name: String,
    },
    /// A JSON command named a parameter this net does not have.
    ///
    /// The name alone: a parameter has no id at all, and this one has no
    /// value either.
    #[cfg(feature = "serde")]
    #[error("the net declares no parameter {name:?}")]
    NoSuchParamName {
        /// The name that matched no parameter.
        name: String,
    },
    /// A saved form is refused for a part of its `built_with`,
    /// what it says its net was built with: `source` is what the same part
    /// of its `params` would be refused for. A parameter that `built_with`
    /// leaves out is a [`NetError::IncompleteSave`].
    #[cfg(feature = "serde")]
    #[error("{IN_BUILT_WITH}{source}")]
    InBuiltWith {
        /// The reason: a [`NoSuchParamName`](CommandError::NoSuchParamName),
        /// an [`InvalidParam`](CommandError::InvalidParam) or a
        /// [`NetError::ParamNotSerializable`].
        source: Box<CommandError>,
    },
    /// [`Command::to_json`](crate::Command::to_json) was given a command at
    /// a window, the place a net has for a port of one of its subnet places
    /// ([`port_of`](crate::NetBuilder::port_of)).
    ///
    /// A JSON command names its place by name, and a port is named by its
    /// subnet place and its own name, as [`Net::port_ref`](crate::Net::port_ref)
    /// finds it: the port's name alone would name another place, or none,
    /// when the command is read back. Apply the erased
    /// [`Command`](crate::Command) itself, which carries the window's id.
    #[cfg(feature = "serde")]
    #[error(
        "place {place:?} is port {port:?} of subnet place {subnet:?}, which a JSON command \
         cannot name"
    )]
    PortNotNamed {
        /// The window's id in this net.
        place: PlaceId,
        /// The subnet place the port belongs to.
        subnet: String,
        /// The port's name in its subnet.
        port: String,
    },
    /// [`Command::to_json`](crate::Command::to_json) met a token whose own
    /// `Serialize` refused, or whose JSON would be read back as another token.
    #[cfg(feature = "serde")]
    #[error("place {name:?} ({place:?}): a token cannot be serialised: {source}")]
    CannotEncodeToken {
        /// The place the command is for.
        place: PlaceId,
        /// The place's name, for the message; the id is the field to match
        /// on.
        name: String,
        /// What its `Serialize` said.
        #[source]
        source: serde_json::Error,
    },
    /// [`Command::to_json`](crate::Command::to_json) met a parameter value
    /// whose own `Serialize` refused.
    #[cfg(feature = "serde")]
    #[error("parameter {param:?}: the value cannot be serialised: {source}")]
    CannotEncodeParam {
        /// The parameter's name.
        param: String,
        /// What its `Serialize` said.
        #[source]
        source: serde_json::Error,
    },
    /// The value of a JSON `set_param` did not parse as the parameter's type.
    ///
    /// The parameter twin of [`NetError::InvalidToken`],
    /// and separate from it because a parameter has no place to blame: it is
    /// named on the wire and typed in the net, and neither is a
    /// [`PlaceId`]. Nothing is applied: decoding happens before the net is
    /// touched.
    #[cfg(feature = "serde")]
    #[error("parameter {param:?}: value does not parse as {expected}: {source}")]
    InvalidParam {
        /// The name of the parameter the value arrived for.
        param: String,
        /// The type that parameter holds, `std::any::type_name::<T>()`.
        expected: &'static str,
        /// What `serde_json` made of it.
        #[source]
        source: serde_json::Error,
    },
    /// A JSON `launch` or `cancel` that names both a transition and a
    /// firing, or neither: it names one reservation, by exactly one.
    #[cfg(feature = "serde")]
    #[error("a JSON {command} names a \"transition\" or a \"firing\", exactly one")]
    NotOneReservation {
        /// `"launch"` or `"cancel"`.
        command: &'static str,
    },
}

impl CommandError {
    /// The first of `reasons`, those a load is refused for in their order,
    /// at least one, telling the others.
    #[cfg(feature = "serde")]
    pub(crate) fn first_of_a_load(reasons: Vec<CommandError>) -> CommandError {
        let mut of_the_net = Vec::with_capacity(reasons.len());
        for reason in reasons {
            match reason {
                CommandError::Net(reason) => of_the_net.push(reason),
                // A place that no load could fill, told alone.
                CommandError::NotSerializable { .. } => return reason,
                of_a_part => of_the_net.push(NetError::CannotLoadPart {
                    source: Box::new(of_a_part),
                    also: Box::default(),
                }),
            }
        }
        NetError::first_of(of_the_net)
            .expect_err("a refused load has a reason")
            .into()
    }

    /// What kind of reason this is among those of one load, as
    /// [`NetError::reason_kind`].
    #[cfg(feature = "serde")]
    fn reason_kind(&self) -> ReasonKind {
        match self {
            CommandError::Net(reason) => reason.reason_kind(),
            CommandError::UnknownPlace { .. }
            | CommandError::NoSuchTransitionName { .. }
            | CommandError::NoSuchParamName { .. } => ReasonKind(KindOf::Absent),
            CommandError::InBuiltWith { source } => source.reason_kind(),
            other => ReasonKind(KindOf::Unread(std::mem::discriminant(other))),
        }
    }

    /// This error's message for a reader outside the process: the place it
    /// names first by its name alone, without the id `Display` writes
    /// beside it, and the nets a refusal names as the caller names them,
    /// as [`NetError::message_naming`] does with `net` and `around`. A
    /// cause it quotes keeps its own words, and any other error's message
    /// is its `Display`.
    ///
    /// ```
    /// # #[cfg(feature = "serde")] {
    /// use petritype::{JsonCommand, NetBuilder};
    ///
    /// let mut b = NetBuilder::new();
    /// b.place::<String>("Notes");
    /// b.exposed();
    /// let mut net = b.build().expect("a net");
    ///
    /// let refused = net
    ///     .apply_json(JsonCommand::Extend { place: "Notes".into(), tokens: vec!["x".into()] })
    ///     .unwrap_err();
    /// assert_eq!(refused.to_string(), "place \"Notes\" (PlaceId(0)) is not marked serializable");
    /// assert_eq!(
    ///     refused.message_naming(None, None),
    ///     "place \"Notes\" is not marked serializable"
    /// );
    /// # }
    /// ```
    pub fn message_naming(
        &self,
        net: Option<(&str, &str)>,
        around: Option<(&str, &str)>,
    ) -> String {
        match self {
            CommandError::Net(error) => error.message_naming(net, around),
            #[cfg(feature = "serde")]
            other => other.place_alone(),
        }
    }

    /// The `Display` of an error of the JSON route, the place it names
    /// first by its name alone.
    #[cfg(feature = "serde")]
    fn place_alone(&self) -> String {
        let text = self.to_string();
        if let CommandError::NotSerializable { place, name }
        | CommandError::CannotEncodeToken { place, name, .. } = self
        {
            let named = format!("place {name:?}");
            if let Some(rest) = text.strip_prefix(&format!("{named} ({place:?})")) {
                return named + rest;
            }
        }
        text
    }
}

/// Why a token of a [serializable](crate::NetBuilder::serializable) place
/// has no JSON form now, for [`Net::json`](crate::Net::json) and
/// [`Match::json`](crate::Match::json).
///
/// Its own `Serialize` refused, as a token holding a net that no template
/// built does, or its JSON would be read back as another token: one variant of an
/// untagged enum as an earlier one that takes it, or the text of a `NaN` or an
/// infinity as a text, where a real or a text may stand. The same token is refused by a save
/// ([`NetError::CannotSerialize`]) and by
/// [`Command::to_json`](crate::Command::to_json)
/// ([`CommandError::CannotEncodeToken`]). Its label, its `Debug`, is
/// unaffected.
#[cfg(feature = "serde")]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error("the token has no JSON form: {message}")]
pub struct NoJsonForm {
    /// Why: what its `Serialize` said, or what would read back as another and
    /// where in the token it is.
    pub message: String,
}

/// A [`Templates::build`](crate::Templates::build) that did not produce a
/// net.
#[cfg(feature = "serde")]
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum TemplateError {
    /// No template is registered under this name.
    #[error("no template named {name:?}")]
    NoSuchTemplate {
        /// The name asked for.
        name: String,
    },
    /// [`Templates::build`](crate::Templates::build) was asked for a
    /// template by the empty string: a template's name
    /// is what a saved net names it by, and has at least one character.
    #[error("a template is named by the empty string: a name has at least one character")]
    EmptyName,
    /// The template's factory returned an error.
    #[error("template {name:?} failed to build its net: {source}")]
    Factory {
        /// The template's name.
        name: String,
        /// What the factory returned.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
}

/// A firing whose transition function returned `Err` or panicked, or whose
/// outputs could not land.
///
/// It is the firing's [`Outcome`](crate::Outcome) once it has failed, and
/// by then the net is consistent again: the transition is not in flight,
/// nothing was landed, and every token the firing took is back in its
/// place, where it was among the others, with its id.
/// [`Event::Failed`](crate::Event::Failed) records which tokens those
/// were.
///
/// A panicking transition function arrives here like any other failure,
/// with [`Panicked`] as the [`error`](FiringFailed::error). Downcast it to
/// tell the two apart.
///
/// A firing fails once, with its first failure, which sets its
/// [`kind`](FiringFailed::kind). A write refused to its transition
/// function, which the function did not pass on, fails it whatever came
/// after; what failed after it is kept in [`later`](FiringFailed::later),
/// and the message goes on with it: `... failed: <the refusal>; then its
/// placement function failed: panicked: <message>`. What ends a firing from
/// outside its function, its real-time limit, its deadline or a cancel,
/// comes first of all, and the function's own failure follows it.
///
/// The transition's name travels with its id. A failure is the error most
/// likely to leave the net behind (a `?` in `main` prints it and exits), and
/// by then `TransitionId(2)` says nothing to the person reading the log. The
/// id is still the field to match on; the name is for the message.
///
/// A firing inside an inner net, made by an unnamed
/// [`fire`](crate::Net::fire) or a run, fails the same way and says where
/// in [`path`](FiringFailed::path); its transition and name are the inner
/// net's.
#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
#[error(
    "transition {name:?} ({transition:?}){}{} failed: {}",
    way_words(.path, .names.as_deref()),
    if .path.is_empty() { "" } else { "," },
    failure_text(&**.error, .later.as_deref())
)]
pub struct FiringFailed {
    /// The firing's id in its net.
    pub firing: FiringId,
    /// The transition whose function failed.
    pub transition: TransitionId,
    /// The transition's name, for the message; the id is the field to match
    /// on. A `Box<str>`, so that a [`NetError`] stays small.
    pub name: Box<str>,
    /// How it failed, as its [`Failed`](crate::Event::Failed) says.
    pub kind: crate::event::FailureKind,
    /// What the transition function returned, erased at the arc of the
    /// typed API so that the engine speaks one error type whatever
    /// transition functions return. It is also this error's
    /// [`source`](std::error::Error::source). Shared, so that a failure can
    /// be kept with the [`Firing`](crate::Firing) it ended and handed on as
    /// well.
    #[source]
    pub error: std::sync::Arc<dyn std::error::Error + Send + Sync>,
    /// What failed after [`error`](FiringFailed::error) in the same firing:
    /// what a transition function that went on after a write refused to it
    /// came to, its own failure, its placement function's, or a result that
    /// could not be placed; or, for a firing its real-time limit, its
    /// deadline or a cancel ended, a write refused to its function that it
    /// went on from, else the function's own failure as it returned late or
    /// was stopped. For a firing whose wait between tries failed, the try
    /// that wait followed, of the kind its `TryFailed` would have had; for
    /// one its deadline, a cancel or a copy of a net parameter ended between
    /// tries, the try it last failed, as its `TryFailed` told it. `None`
    /// when nothing did.
    pub later: Option<Box<LaterFailure>>,
    /// Where the transition is, when it is not in the net that was asked:
    /// one [`PathStep`] per level, outer to inner, each naming the net one
    /// level down from the one before it: the inner net of a token
    /// ([`PathStep::Token`], as [`Event::Nested`](crate::Event::Nested)
    /// names it) or the subnet of a subnet place ([`PathStep::Subnet`], as
    /// [`Event::Subnet`](crate::Event::Subnet) does). Empty for a firing of
    /// the net's own.
    ///
    /// Filled in by an unnamed [`fire`](crate::Net::fire) as the failure
    /// comes up through each level, and by a run for a firing it launched
    /// inside, and said in the message by its [`names`](FiringFailed::names):
    /// `in net "Cabin", a net inside net "Bus", which token 5 at place
    /// "Depot" carries`.
    pub path: Vec<PathStep>,
    /// The nested id of the net each step of [`path`](FiringFailed::path)
    /// leads to, in the same order, as
    /// [`Firing::nested_ids`](crate::Firing::nested_ids) gives them,
    /// which stay the same while a token moves. Empty for a firing of the
    /// net's own.
    pub nested_ids: Vec<NetId>,
    /// The way's places and nets by name, for the message, read as the
    /// failure comes up through each level; `None` for a firing of the
    /// net's own.
    pub names: Option<Box<CarrierNames>>,
    /// Whether its transition was switched off for it
    /// ([`switched_off_when_failed`](crate::TransitionBuilder::switched_off_when_failed)):
    /// such a failure ends no run.
    pub switched_off: bool,
}

/// The failure told after the one a firing failed with
/// ([`FiringFailed::later`]): one that followed it in the same firing, or a
/// try of the firing: the try a failing wait between tries followed, or the
/// try it last failed where its deadline, a cancel or a copy of a net
/// parameter ended it between tries. Its message names it by its kind, then
/// says what it would have said alone: `its placement function failed:
/// panicked: <message>`.
#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
#[error("{}: {}", later_words(*.kind), failure_text(&**.error, .later.as_deref()))]
pub struct LaterFailure {
    /// What failed: [`TransitionFunction`](crate::FailureKind::TransitionFunction)
    /// for the transition function, its own `Err` or panic, or its writes
    /// refused; [`PlacementFunction`](crate::FailureKind::PlacementFunction)
    /// for its placement function's panic; and
    /// [`Unplaced`](crate::FailureKind::Unplaced) for a result that could
    /// not be placed. A try is of the kind its
    /// [`TryFailed`](crate::Event::TryFailed) had, or would have had,
    /// [`TimedOut`](crate::FailureKind::TimedOut) among them.
    pub kind: crate::event::FailureKind,
    /// What it would have said alone, as [`FiringFailed::error`].
    pub error: std::sync::Arc<dyn std::error::Error + Send + Sync>,
    /// For a try, what failed after its own first failure in that try, as
    /// its `TryFailed` told it, or would have; `None` otherwise.
    pub later: Option<Box<LaterFailure>>,
    /// For a try and what failed after it there, the nets a refusal it is
    /// names, as the firing's hold recorded them: what a caller that names
    /// nets its own way writes them by, as the try's `TryFailed` was, or
    /// would have been, written.
    pub(crate) nets: Option<crate::encapsulated::RefusedNets>,
    /// Whether it is a try of the firing ([`tried`](LaterFailure::tried)),
    /// which a message joins to what ended the firing with
    /// `; its try had failed: `, where it joins a failure that followed in
    /// the same firing with `; then `.
    pub(crate) tried: bool,
}

impl LaterFailure {
    /// A later failure of `kind`, saying `error`.
    pub(crate) fn of(
        kind: crate::event::FailureKind,
        error: Box<dyn std::error::Error + Send + Sync>,
    ) -> LaterFailure {
        LaterFailure {
            kind,
            error: std::sync::Arc::from(error),
            later: None,
            nets: None,
            tried: false,
        }
    }

    /// A later failure of `kind`, saying `error`, which is kept elsewhere
    /// too.
    pub(crate) fn shared(
        kind: crate::event::FailureKind,
        error: std::sync::Arc<dyn std::error::Error + Send + Sync>,
    ) -> LaterFailure {
        LaterFailure {
            kind,
            error,
            later: None,
            nets: None,
            tried: false,
        }
    }

    /// A try of a firing, told after what then ended the firing: a failing
    /// wait between tries, or a deadline, a cancel or a copy of a net
    /// parameter that ended it between tries. It failed as `kind` with
    /// `error`, which names `nets`, and `later` after it, with `later_nets`.
    pub(crate) fn tried(
        (kind, error, nets): (
            crate::event::FailureKind,
            std::sync::Arc<dyn std::error::Error + Send + Sync>,
            Option<crate::encapsulated::RefusedNets>,
        ),
        later: Option<Box<LaterFailure>>,
        later_nets: Option<crate::encapsulated::RefusedNets>,
    ) -> LaterFailure {
        LaterFailure {
            later: later.map(|mut later| {
                later.nets = later_nets;
                later
            }),
            nets,
            tried: true,
            ..LaterFailure::shared(kind, error)
        }
    }

    /// How its message names it, before what it says.
    pub(crate) fn words(&self) -> &'static str {
        later_words(self.kind)
    }
}

/// How a later failure of `kind` is named in a message.
fn later_words(kind: crate::event::FailureKind) -> &'static str {
    use crate::event::FailureKind;
    match kind {
        FailureKind::TransitionFunction => "its transition function failed",
        FailureKind::PlacementFunction => "its placement function failed",
        FailureKind::Unplaced => "its result could not be placed",
        FailureKind::NetFunction => "a function the net is given failed",
        FailureKind::TokenCopy => "a copy of a token it took failed",
        FailureKind::ParameterCopy => "a copy of a net parameter it reads failed",
        FailureKind::Cancelled => "it was cancelled",
        FailureKind::TimedOut => "it ran out of its real-time limit",
        FailureKind::DeadlinePassed => "it passed its deadline",
    }
}

/// What a firing that failed with `error` says it failed with: the error,
/// and a later failure after it; or a try of the firing, as its `TryFailed`
/// told it, or would have, after a wait between tries that failed, or a
/// deadline, a cancel or a copy of a net parameter that ended the firing
/// between tries ([`LaterFailure::tried`]). Where another goes on after it,
/// the error's text is less one full stop that ends it ([`leading`]).
pub(crate) fn failure_text(
    error: &(dyn std::error::Error + 'static),
    later: Option<&LaterFailure>,
) -> String {
    let Some(later) = later else {
        return error.to_string();
    };
    let first = error.to_string();
    if later.tried {
        format!(
            "{}{TRIED}{}",
            leading(&first),
            failure_text(&*later.error, later.later.as_deref())
        )
    } else {
        format!("{}{THEN}{later}", leading(&first))
    }
}

/// `text` as it leads a joined text: less one full stop that ends it, so
/// that `exposed.` and `; then` never meet.
pub(crate) fn leading(text: &str) -> &str {
    text.strip_suffix('.').unwrap_or(text)
}

/// What joins a firing's failure to a later one in its message.
pub(crate) const THEN: &str = "; then ";

/// What joins what ended a firing to a try of it: a failed wait between
/// tries to the try it followed, and a deadline, a cancel or a copy of a
/// net parameter that ended the firing between tries to the try it last
/// failed.
pub(crate) const TRIED: &str = "; its try had failed: ";

/// A token's key that cannot be read: a key's function
/// ([`NetBuilder::key`](crate::NetBuilder::key)) gave a number with a
/// fraction that is not finite, which no filter could compare, or panicked,
/// so that nobody could read the key (`rules/nets-and-tokens.md` 12).
///
/// As a token would land, [`token`](KeyRefused::token) is `None`, and the
/// place refuses it: the token is not written. A firing that would land it
/// fails, with this as its [`FiringFailed::error`], before any of its
/// outputs land; an inject or a command that carries it is refused with
/// [`NetError::KeyRefused`], one for each key that cannot be read, the net
/// unchanged, and `put`, `extend` and `set_tokens` panic with its message.
///
/// As a net a token resting in its place carries changes, `token` names it:
/// the change stands, and the token rests without keys until a later change
/// gives it lawful ones. One call works a token's keys out once, as it ends,
/// however often it changed its nets, and does all it would have done
/// before it meets this: a program's call panics with it as its payload, as
/// it goes on with the panic of a guard, and the panic hook is told, by the
/// key function's own panic or, for a key that is not finite, in these
/// words; a run ends with
/// [`DriverError::KeyRefused`](crate::drivers::DriverError::KeyRefused).
/// Where the keys of several tokens fail in one call, the first goes on, the
/// others in [`also`](KeyRefused::also); where the call fails of its own, a
/// refusal or a closure's panic, that goes on, and the key's failure is
/// logged.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error("{}", key_refused_words(self))]
pub struct KeyRefused {
    /// The place the token was for, or rests in.
    pub place: PlaceId,
    /// The place's name, for the message; the id is the field to match on.
    pub name: String,
    /// The key.
    pub key: &'static str,
    /// Why the key cannot be read.
    pub why: KeyFault,
    /// The token whose key it is, once it rests in the place; `None` for a
    /// token refused as it would land, which never does.
    pub token: Option<TokenId>,
    /// The way down from the net the call was made on, or the run ran, to
    /// the net the place is in, outer to inner, as
    /// [`FiringFailed::path`] names it; empty for a place of that net. It
    /// leads by where the tokens on it rest as the keys are worked out: a
    /// carrier the call moved is named where it landed.
    pub path: Vec<PathStep>,
    /// The nested id of the net each step of [`path`](KeyRefused::path)
    /// leads to, in the same order: the last is the net the place is in.
    pub nested_ids: Vec<NetId>,
    /// The keys of other tokens that could not be worked out again in the
    /// same call, each its own error: first those a read met during the
    /// call, then in the order the changes reached the tokens, but each
    /// after those of the tokens inside its own.
    pub also: Vec<KeyRefused>,
    /// The net `path` leads down from.
    root: NetId,
}

impl KeyRefused {
    /// A key of a token of `place`, a place of the net `net`, that cannot be
    /// read, for `why`; `token` once it rests there.
    pub(crate) fn new(
        net: NetId,
        place: PlaceId,
        name: String,
        key: &'static str,
        why: KeyFault,
        token: Option<TokenId>,
    ) -> KeyRefused {
        KeyRefused {
            place,
            name,
            key,
            why,
            token,
            path: Vec::new(),
            nested_ids: Vec::new(),
            also: Vec::new(),
            root: net,
        }
    }

    /// The net its way leads down from: where it is told from now.
    pub(crate) fn root(&self) -> NetId {
        self.root
    }

    /// The same error, and each beside it, one level further out: `step`,
    /// which leads to the net its way leads down from, goes in front of
    /// its path, and `from`, the net `step` is taken from, is where it now
    /// leads down from.
    pub(crate) fn one_level_out(mut self, step: PathStep, from: NetId) -> KeyRefused {
        self.path.insert(0, step.clone());
        self.nested_ids.insert(0, self.root);
        self.root = from;
        self.also = std::mem::take(&mut self.also)
            .into_iter()
            .map(|each| each.one_level_out(step.clone(), from))
            .collect();
        self
    }

    /// The same error told down `way`, from the net it starts at to the net
    /// this error leads down from, outermost first.
    pub(crate) fn along(self, way: &[crate::deep::Level], from: NetId) -> KeyRefused {
        let mut refused = self;
        let mut ids: Vec<NetId> = std::iter::once(from)
            .chain(way.iter().map(|level| level.id))
            .collect();
        ids.pop();
        for (level, outer) in way.iter().zip(ids).rev() {
            refused = refused.one_level_out(level.step.clone(), outer);
        }
        refused
    }

    /// Notes `other`, a key of another token that failed in the same call,
    /// beside this one.
    pub(crate) fn beside(&mut self, other: KeyRefused) {
        let others = std::iter::once(KeyRefused {
            also: Vec::new(),
            ..other.clone()
        })
        .chain(other.also);
        self.also.extend(others);
    }
}

/// Why a place refuses a token's key: [`KeyRefused::why`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum KeyFault {
    /// The key function gave a number with a fraction that is not finite:
    /// this one.
    NotFinite(KeyValue),
    /// The key function panicked, with this message.
    Panicked(String),
}

/// A token a firing passed on that it may not pass on: one it did not take,
/// or one it passed on twice; or a token carried on that does not take its
/// nets, or a stand-in net where none belongs. The firing fails with this
/// as its [`FiringFailed::error`], before any of its outputs land, and its
/// tokens are back in their places.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error("{}{}", pass_on_sentence(.name, .transition, .why), beside(.also))]
pub struct PassOnRefused {
    /// The transition whose firing passed the token on.
    pub transition: TransitionId,
    /// Its name, for the message; the id is the field to match on.
    pub name: String,
    /// What was wrong with it.
    pub why: PassOnFault,
    /// Why the result is refused besides: see [`OutputRefused::also`].
    pub also: Vec<ResultRefusal>,
}

/// What was wrong with a token passed on: [`PassOnRefused::why`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PassOnFault {
    /// It was lent to another firing, of this net or another: a transition
    /// function keeps a [`PassOn`](crate::PassOn) or a
    /// [`CarryOn`](crate::CarryOn) past its own firing.
    NotThisFiring,
    /// It was passed on twice in one result, or passed on and moved into a
    /// port.
    Twice,
    /// It was carried on ([`Lent::carry_on`](crate::Lent::carry_on)) in a
    /// new token holding a real net where a stand-in belongs: a token with a
    /// net of its own is a new token, made as any other.
    RealNet,
    /// It was carried on in a new token that lists its nets otherwise than
    /// the token taken, in number or by name, so the nets have nowhere to go.
    NetsDiffer,
    /// A new token, an output or one put into a port, holds a stand-in
    /// ([`Net::stand_in`](crate::Net::stand_in)), which belongs only in a
    /// token a transition function carries on.
    StandIn,
}

/// A firing's result that does not keep to what one of its output arcs
/// declares: another number of tokens along it than the arc allows, a new
/// token along an arc that [passes on](crate::OutputArc::passing_on), or a
/// token passed on along an arc that does not declare it, or that passes
/// on another input arc's tokens. The firing fails with this as its
/// [`FiringFailed::error`], as [`FailureKind::Unplaced`](crate::FailureKind::Unplaced),
/// before any of its outputs land, and its tokens are back in their places.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error("{}{}", output_sentence(.name, .arc, .why), beside(.also))]
pub struct OutputRefused {
    /// The transition whose firing it was.
    pub transition: TransitionId,
    /// Its name, for the message; the id is the field to match on.
    pub name: String,
    /// The output arc's name.
    pub arc: String,
    /// What the result did that the arc does not allow.
    pub why: OutputFault,
    /// Why the result is refused besides (`rules/arcs.md` 23), each an error of its
    /// own whose own `also` is empty. A result is refused with every reason at
    /// once, and its error is of the kind of the first: each name that is no
    /// output arc of the transition, then of each output arc the first, in the
    /// order declared, and then what the transition function did wrongly in the
    /// nets it reached: each token moved there that the firing may not pass on, and
    /// of each place reached the first. The message says each after its own words, `...; also,
    /// <reason>`.
    pub also: Vec<ResultRefusal>,
}

/// A reason a firing's result is refused, told beside another
/// ([`OutputRefused::also`]). Hidden: its name is not settled.
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ResultRefusal {
    /// A token placed along what is no output arc of the transition, or of
    /// another type than the arc's place.
    #[error(transparent)]
    Placement(crate::PlacementError),
    /// What an output arc does not allow.
    #[error(transparent)]
    Output(OutputRefused),
    /// A token passed on that the firing may not pass on.
    #[error(transparent)]
    PassOn(PassOnRefused),
    /// What a reach into a net a token taken carries does not allow.
    #[error(transparent)]
    Reach(ReachRefused),
    /// An amount an output arc that leaves it to the function does not allow.
    #[error(transparent)]
    Amount(crate::AmountsRefused),
}

impl ResultRefusal {
    /// The error that tells `reasons`, those of one result in their order: the
    /// first, with the others beside it; `None` for none.
    pub(crate) fn told(
        reasons: Vec<ResultRefusal>,
    ) -> Option<Box<dyn std::error::Error + Send + Sync>> {
        use crate::PlacementError as P;
        let mut reasons = reasons.into_iter();
        let first = reasons.next()?;
        let others = reasons.collect();
        Some(match first {
            ResultRefusal::Placement(mut refused) => {
                match &mut refused {
                    P::ForeignArc { also, .. }
                    | P::NotAnOutputArc { also, .. }
                    | P::WrongType { also, .. } => *also = others,
                }
                Box::new(refused)
            }
            ResultRefusal::Output(refused) => Box::new(OutputRefused {
                also: others,
                ..refused
            }),
            ResultRefusal::PassOn(refused) => Box::new(PassOnRefused {
                also: others,
                ..refused
            }),
            ResultRefusal::Reach(refused) => Box::new(ReachRefused {
                also: others,
                ..refused
            }),
            ResultRefusal::Amount(refused) => Box::new(crate::AmountsRefused {
                also: others,
                ..refused
            }),
        })
    }
}

/// What a message says of the reasons told beside its own.
pub(crate) fn beside(also: &[ResultRefusal]) -> String {
    let mut text = String::new();
    for reason in also {
        let _ = write!(text, "{ALSO}{reason}");
    }
    text
}

/// What a firing's result did that its output arc does not allow:
/// [`OutputRefused::why`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum OutputFault {
    /// It produced `produced` tokens along the arc, which allows `count`.
    Count {
        /// What the arc declares.
        count: crate::arc::OutputCount,
        /// The input arc whose tokens the arc passes on, if it does.
        passes_on: Option<String>,
        /// How many tokens the input arc the count names took in this
        /// firing, for a count that names one.
        took: Option<u32>,
        /// How many tokens the result had along the arc.
        produced: u32,
        /// For a [batch firing](crate::TransitionBuilder::batch), its
        /// times: the arc's numbers are for one time, and the firing
        /// carries them that many times over. `None` for any other firing,
        /// and for an entry of a reach.
        times: Option<u64>,
    },
    /// A new token, a token [carried on](crate::Lent::carry_on) included,
    /// along an arc that passes on the tokens of the input arc `passes_on`.
    New {
        /// The input arc whose tokens the arc passes on.
        passes_on: String,
    },
    /// A token the input arc `from` took, passed on along an arc that
    /// passes on the tokens of another input arc, `passes_on`.
    FromAnotherArc {
        /// The input arc whose tokens the arc passes on.
        passes_on: String,
        /// The input arc that took the token passed on.
        from: String,
    },
    /// A token the input arc `from` took, passed on along an arc that
    /// declares no passing on.
    Undeclared {
        /// The input arc that took the token passed on.
        from: String,
    },
    /// Of an entry of a reach alone, never of an output arc: the transition
    /// function removed `removed` tokens from the place, fewer than the
    /// entry's least, or other than its exact number.
    Removed {
        /// What the entry states the transition function removes.
        removes: crate::reach::Removal,
        /// How many tokens the transition function removed there.
        removed: u32,
    },
}

/// The sentence of an [`OutputRefused`]: the arc, what it declares, what
/// the firing did, and how to declare it otherwise.
fn output_sentence(transition: &str, arc: &str, why: &OutputFault) -> String {
    let at = format!("output arc {arc:?} of transition {transition:?}");
    match why {
        OutputFault::Count {
            count,
            passes_on,
            took,
            produced,
            times,
        } => {
            let took = match (count.names(), took) {
                (Some(named), Some(took)) => format!(" ({named} took {took} in this firing)"),
                _ => String::new(),
            };
            // A number that follows an arc is the whole firing's already.
            let times = match times.filter(|_| count.names().is_none()) {
                Some(times) => format!(
                    " a time, and a batch firing of {times} {} carries it that many times over",
                    if times == 1 { "time" } else { "times" }
                ),
                None => String::new(),
            };
            format!(
                "{at} carries {}{times}{took}, and the firing produced {produced}: declare the number \
                 it produces on the arc, a count, as_many_as, or a range from at_least to \
                 at_most, at_most_any or at_most_as_many_as",
                count.carries(passes_on.as_deref())
            )
        }
        OutputFault::New { passes_on } => format!(
            "{at} passes on what {passes_on} took, and the firing produced a new token along it: \
             pass on {passes_on}'s tokens with Lent::pass_on, or send a new token, a carried-on \
             one included, along an arc that does not pass on"
        ),
        OutputFault::FromAnotherArc { passes_on, from } => format!(
            "{at} passes on what {passes_on} took, and the firing passed on a token {from} took \
             along it: pass {from}'s tokens on along an arc that declares passing_on({from:?})"
        ),
        OutputFault::Undeclared { from } => format!(
            "{at} declares no passing on, and the firing passed on a token {from} took along it: \
             declare passing_on({from:?}) on the arc, or send a new token"
        ),
        OutputFault::Removed { removes, removed } => format!(
            "{at} removes {}, and the firing removed {removed}",
            removes.words()
        ),
    }
}

/// A firing whose transition function did not put, into a place of a net
/// its token carries, what its arc's [reach](crate::TakeArc::reaching)
/// declares there: fewer tokens than its least, or other than its exact
/// count; a new token into a place whose reach passes on; or a token the
/// firing took into one whose reach does not pass on that token's arc; or
/// did not remove what it states there: fewer than its least, or other than
/// its exact number ([`OutputFault::Removed`]). The firing fails with this
/// as its [`FiringFailed::error`], as
/// [`FailureKind::Unplaced`](crate::FailureKind::Unplaced), before any of
/// its outputs or writes land, and its tokens are back in their places.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error("{}{}", reach_sentence(.name, .arc, .place, .why), beside(.also))]
pub struct ReachRefused {
    /// The transition whose firing it was.
    pub transition: TransitionId,
    /// Its name, for the message; the id is the field to match on.
    pub name: String,
    /// The input arc whose reach it is.
    pub arc: String,
    /// The place of the reach, by its name in the carried net.
    pub place: String,
    /// What the transition function did that the reach does not allow, in
    /// an output arc's terms, `produced` being what the function put there,
    /// or [`OutputFault::Removed`] for what it removed.
    pub why: OutputFault,
    /// Why the result is refused besides: see [`OutputRefused::also`].
    pub also: Vec<ResultRefusal>,
}

/// The message of a [`ReachRefused`].
fn reach_sentence(transition: &str, arc: &str, place: &str, why: &OutputFault) -> String {
    let at = format!("arc {arc:?} of transition {transition:?} reaches {place:?}");
    match why {
        OutputFault::Count {
            count,
            passes_on,
            took,
            produced,
            ..
        } => {
            let took = match (count.names(), took) {
                (Some(named), Some(took)) => format!(" ({named} took {took} in this firing)"),
                _ => String::new(),
            };
            format!(
                "{at} with {}{took}, and the transition function put {produced} there: declare \
                 the number it puts there on the reach, a count, as_many_as, or a range from \
                 at_least to at_most, at_most_any or at_most_as_many_as",
                count.carries(passes_on.as_deref())
            )
        }
        OutputFault::New { passes_on } => format!(
            "{at} passing on what {passes_on} took, and the transition function put a new token \
             there: move {passes_on}'s tokens in with CarriedNet::put_lent, or put new tokens \
             into a place whose reach does not pass on"
        ),
        OutputFault::FromAnotherArc { passes_on, from } => format!(
            "{at} passing on what {passes_on} took, and the transition function moved in a token \
             {from} took: move {from}'s tokens into a place whose reach declares \
             passing_on({from:?})"
        ),
        OutputFault::Undeclared { from } => format!(
            "{at} with no passing on, and the transition function moved in a token {from} took: \
             declare passing_on({from:?}) on the reach, or put a new token"
        ),
        OutputFault::Removed { removes, removed } => format!(
            "{at} removing {}, and the transition function removed {removed} there: remove as \
             many as the reach states, or state the number it removes on the reach, removes, or \
             a range from removes_at_least to removes_at_most or removes_at_most_any",
            removes.words()
        ),
    }
}

/// A choice of the next transition that could not be made: an enabled
/// transition's priority is `NaN`, or a custom selector named a transition it
/// was not offered; [`why`](SelectionFailed::why) says which. The Python library
/// raises `ValueError` in both cases.
///
/// The failed choice fired nothing and changed nothing in the net, the
/// [round robin](crate::TieBreak::RoundRobin)'s cursor included, so
/// a later call asks again. What the call launched or reserved before it
/// stands: a step chooses again after each launch, and a step or a fire asks
/// after its last launch what the net holds still ([`NetHeld`]), where a
/// priority or a timing can fail too. It is returned by
/// [`Net::priority_of`](crate::Net::priority_of), and as
/// [`NetError::SelectionFailed`] by an unnamed [`fire`](crate::Net::fire)
/// and by [`step`](crate::Net::step). A choice made in an inner net by an
/// unnamed `fire` says where in [`path`](SelectionFailed::path), as a
/// [`FiringFailed`] does.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error("{}", selection_message((.why, .panic.as_deref()), .path, .names.as_deref()))]
pub struct SelectionFailed {
    /// Which choice could not be made.
    pub why: SelectionFault,
    /// Where the net that chose is, when it is not the net that was
    /// asked: one [`PathStep`] per level, outer to inner, as
    /// [`FiringFailed::path`] names them. Empty for the net's own choice.
    pub path: Vec<PathStep>,
    /// The net that chose, when it is not the net that was asked: see
    /// [`nested_id`](SelectionFailed::nested_id).
    chose: Option<ChoseIn>,
    /// The way's places and nets by name, for the message; `None` for the
    /// net's own choice.
    pub names: Option<Box<CarrierNames>>,
    /// What the function of a timing that failed panicked with, if it did,
    /// for the message.
    panic: Option<std::sync::Arc<str>>,
}

/// The nested id of the net that chose, kept in eight bytes, as one more
/// than the id, so that the errors that carry a [`SelectionFailed`] stay
/// small.
#[derive(Clone, Copy, PartialEq, Eq)]
struct ChoseIn(std::num::NonZeroU64);

impl ChoseIn {
    /// `id`, kept; `None` for the one id it cannot keep, `u64::MAX`, which
    /// no process mints.
    fn of(id: NetId) -> Option<ChoseIn> {
        id.0.checked_add(1)
            .and_then(std::num::NonZeroU64::new)
            .map(ChoseIn)
    }

    fn id(self) -> NetId {
        NetId(self.0.get() - 1)
    }
}

impl std::fmt::Debug for ChoseIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.id(), f)
    }
}

impl SelectionFailed {
    /// The fault, in the net that was asked.
    pub(crate) fn new(why: SelectionFault) -> SelectionFailed {
        SelectionFailed {
            names: None,
            why,
            path: Vec::new(),
            chose: None,
            panic: None,
        }
    }

    /// [`new`](SelectionFailed::new) for `why`, a timing that failed, its
    /// function having panicked with `panic` where it did.
    pub(crate) fn of_timing(
        why: SelectionFault,
        panic: Option<std::sync::Arc<str>>,
    ) -> SelectionFailed {
        SelectionFailed {
            panic,
            ..SelectionFailed::new(why)
        }
    }

    /// The fault, with what a timing's function panicked with, as
    /// [`selection_pieces`] says them.
    pub(crate) fn fault(&self) -> (&SelectionFault, Option<&str>) {
        (&self.why, self.panic.as_deref())
    }

    /// The nested id of the net that chose, the one
    /// [`path`](SelectionFailed::path) leads to. `None` for the net's own
    /// choice.
    pub fn nested_id(&self) -> Option<NetId> {
        self.chose.map(ChoseIn::id)
    }

    /// This failure's message for a reader outside the process: the net
    /// that chose, when it is not the net that was asked, written as
    /// `net` says in place of its [`path`](SelectionFailed::path)
    /// (`the net with nested_id 7`, say), and each transition by its name
    /// alone. One the net does not have, which a selector answered, is `a
    /// transition this net does not have`: it has no name, and its id is the
    /// program's.
    ///
    /// ```
    /// use petritype::{Lent, Net, NetBuilder, NetError, Priority, TakeArc};
    ///
    /// let mut wheel = NetBuilder::new();
    /// let spokes = wheel.place::<u32>("Spokes");
    /// wheel.seed(spokes, [1]);
    /// wheel
    ///     .transition("Turn", (TakeArc::new(spokes).named("spokes"),), (), |_: Lent<u32>| ())
    ///     .priority(Priority::function("wobble", ("spokes",), |_: &u32| f64::NAN));
    /// let mut b = NetBuilder::new();
    /// let wheels = b.place_nested::<Net>("Wheels");
    /// b.seed(wheels, [wheel.build()?]);
    /// let mut cart = b.build()?;
    ///
    /// let Err(NetError::SelectionFailed(failed)) = cart.fire(None) else {
    ///     panic!("a choice that could not be made");
    /// };
    /// assert_eq!(
    ///     failed.message_naming("the front wheel"),
    ///     "the priority of transition \"Turn\" inside the front wheel is NaN, which ranks \
    ///      neither above nor below any other, so no transition can be chosen by it. A priority \
    ///      is a finite number"
    /// );
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    pub fn message_naming(&self, net: &str) -> String {
        worded(
            &selection_pieces(self.fault(), inside_net(&self.path), false),
            &[Wording::Given(net, net)],
        )
    }
}

/// Which choice a [`SelectionFailed`] could not make.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SelectionFault {
    /// An enabled transition's priority function answered `NaN`, which
    /// ranks neither above nor below any other. Which transitions are
    /// firable needs the priority of every enabled one, so this names the
    /// first, in declaration order.
    NanPriority {
        /// The transition whose priority is `NaN`.
        transition: TransitionId,
        /// Its name, for the message; the id is the field to match on.
        name: String,
    },
    /// An enabled transition's priority function answered an infinity: a
    /// priority is a finite number. Named as
    /// [`NanPriority`](SelectionFault::NanPriority) is.
    InfinitePriority {
        /// The transition whose priority is infinite.
        transition: TransitionId,
        /// Its name, for the message; the id is the field to match on.
        name: String,
    },
    /// An enabled transition's [timing](crate::timing) failed: its
    /// function answered no instant or panicked, or a parameter its
    /// standard timing reads holds a value it cannot use. The message says
    /// what a function that panicked panicked with. Which transitions are
    /// firable needs it, as it needs every priority, so this names the
    /// first, in declaration order.
    TimingFailed {
        /// The transition whose timing failed.
        transition: TransitionId,
        /// Its name, for the message; the id is the field to match on.
        name: String,
    },
    /// The net's [selector](crate::priority::Selector) answered with a
    /// transition that was not among the ones it was offered, the firable
    /// ones that can launch now: one that cannot launch now, or an id this
    /// net does not have.
    NotOffered {
        /// What the selector answered.
        chosen: TransitionId,
        /// Its name, when the net has such a transition.
        name: Option<String>,
        /// What it was offered, in declaration order, each with its name.
        offered: Vec<(TransitionId, String)>,
    },
    /// The net's [selector](crate::priority::Selector) answered `None`:
    /// it answers one of the transitions it is offered.
    Declined {
        /// What it was offered, in declaration order, each with its name.
        offered: Vec<(TransitionId, String)>,
    },
}

/// The message of a [`SelectionFailed`].
fn selection_message(
    why: (&SelectionFault, Option<&str>),
    path: &[PathStep],
    names: Option<&CarrierNames>,
) -> String {
    worded(
        &selection_pieces(
            why,
            vec![Piece::text(
                way_words(path, names) + if path.is_empty() { "" } else { "," },
            )],
            true,
        ),
        &[],
    )
}

/// The pieces of the message of a [`SelectionFailed`], `inside` saying
/// where the net that chose is, and each transition's id beside its name
/// when `ids` is true. `why` is the fault, with what a timing's function
/// panicked with, if it did.
pub(crate) fn selection_pieces(
    (why, panic): (&SelectionFault, Option<&str>),
    inside: Vec<Piece>,
    ids: bool,
) -> Vec<Piece> {
    let named = |name: &str, transition: TransitionId| {
        if ids {
            format!("{name:?} ({transition:?})")
        } else {
            format!("{name:?}")
        }
    };
    let listed = |offered: &[(TransitionId, String)]| {
        offered
            .iter()
            .map(|(transition, name)| named(name, *transition))
            .collect::<Vec<String>>()
            .join(", ")
    };
    let (before, after) = match why {
        SelectionFault::NanPriority { transition, name } => (
            format!("the priority of transition {}", named(name, *transition)),
            " is NaN, which ranks neither above nor below any other, so no transition can be \
             chosen by it. A priority is a finite number"
                .to_owned(),
        ),
        SelectionFault::InfinitePriority { transition, name } => (
            format!("the priority of transition {}", named(name, *transition)),
            " is infinite, so no transition can be chosen by it. A priority is a finite number"
                .to_owned(),
        ),
        SelectionFault::TimingFailed { transition, name } => (
            format!("the timing of transition {}", named(name, *transition)),
            match panic {
                Some(panic) => format!(" panicked: {panic}"),
                None => " failed: it answered no instant it is due, so no transition can be \
                         chosen until it does"
                    .to_owned(),
            },
        ),
        SelectionFault::Declined { offered } => (
            "the selector".to_owned(),
            format!(
                " chose nothing; it was offered the firable transitions [{}], and answers \
                 with one of them",
                listed(offered)
            ),
        ),
        SelectionFault::NotOffered {
            chosen,
            name,
            offered,
        } => {
            let chosen = match name {
                Some(name) => {
                    format!("transition {}", named(name, *chosen))
                }
                None if ids => format!("{chosen:?}, which this net does not have"),
                None => "a transition this net does not have".to_owned(),
            };
            (
                "the selector".to_owned(),
                format!(
                    " chose {chosen}; it was offered the firable transitions [{}], and answers \
                     with one of them",
                    listed(offered)
                ),
            )
        }
    };
    let mut pieces = vec![Piece::Text(before)];
    pieces.extend(inside);
    pieces.push(Piece::Text(after));
    pieces
}

/// The pieces that say a net is inside the net that was stepped, the net
/// in place 0; none for the net's own.
pub(crate) fn inside_net(path: &[PathStep]) -> Vec<Piece> {
    if path.is_empty() {
        return Vec::new();
    }
    vec![
        Piece::text(" inside "),
        Piece::Net {
            which: 0,
            again: false,
        },
    ]
}

/// Why a step fired nothing of what it chose: a firing failed, or the
/// choice of what to fire could not be made. Met inside the deep steps and
/// the drivers; the public calls return a [`NetError`]. A [`FiringFailed`]
/// converts into a `StepError` with `?`, and a `StepError` into a
/// [`NetError`].
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StepError {
    /// A firing the step made failed: its transition function returned
    /// `Err` or panicked, or what it returned could not be landed. See
    /// [`FiringFailed`].
    #[error(transparent)]
    FiringFailed(#[from] FiringFailed),
    /// The step could not choose what to fire, or work out after its last
    /// launch what the net holds still. See [`SelectionFailed`].
    #[error(transparent)]
    SelectionFailed(#[from] SelectionFailed),
    /// The net launches nothing while a function the engine abandoned
    /// has not returned, and the step fired nothing. See
    /// [`FunctionStillRunning`].
    #[error(transparent)]
    FunctionStillRunning(#[from] FunctionStillRunning),
    /// No thread could be had for the transition function the step chose,
    /// and it fired nothing. See [`ThreadUnavailable`].
    #[error(transparent)]
    ThreadUnavailable(#[from] ThreadUnavailable),
    /// No executor would take the task of the async function the step
    /// chose, and it fired nothing. See [`NoSpawner`].
    #[error(transparent)]
    NoSpawner(#[from] NoSpawner),
    /// The step, or the run, came to a wait that would block an async
    /// function's executor. See [`WaitWouldBlock`].
    #[error(transparent)]
    WaitWouldBlock(#[from] WaitWouldBlock),
    /// The net is held still, and the step fired nothing. See
    /// [`NetHeld`].
    #[error(transparent)]
    NetHeld(#[from] NetHeld),
}

impl StepError {
    /// The failed firing, when a firing failed.
    pub fn firing(&self) -> Option<&FiringFailed> {
        match self {
            StepError::FiringFailed(failed) => Some(failed),
            _ => None,
        }
    }

    /// The failed firing, when a firing failed, and the error back
    /// otherwise.
    ///
    /// # Errors
    ///
    /// The `StepError` itself, unchanged, when no firing failed.
    pub fn into_firing(self) -> Result<FiringFailed, StepError> {
        match self {
            StepError::FiringFailed(failed) => Ok(failed),
            other => Err(other),
        }
    }

    /// The selection that could not be made, when that was the trouble.
    pub fn selection(&self) -> Option<&SelectionFailed> {
        match self {
            StepError::SelectionFailed(failed) => Some(failed),
            _ => None,
        }
    }

    /// Where it happened, outer to inner: the
    /// [`path`](FiringFailed::path) of the failed firing or of the
    /// selection. Empty for the net that was stepped.
    pub fn path(&self) -> &[PathStep] {
        match self {
            StepError::FiringFailed(failed) => &failed.path,
            StepError::SelectionFailed(failed) => &failed.path,
            StepError::FunctionStillRunning(refused) => &refused.path,
            StepError::ThreadUnavailable(refused) => &refused.path,
            StepError::NoSpawner(refused) => &refused.path,
            StepError::WaitWouldBlock(refused) => &refused.path,
            StepError::NetHeld(refused) => &refused.path,
        }
    }

    /// The same error one level further out: `step` goes in front of its
    /// path, and for a failed firing `nested_id`, the id of the net it
    /// leads to, in front of its nested ids, for a choice the id of the net
    /// that chose when it has none yet.
    pub(crate) fn one_level_out(mut self, step: PathStep, nested_id: NetId) -> StepError {
        match &mut self {
            StepError::FiringFailed(failed) => {
                failed.path.insert(0, step);
                failed.nested_ids.insert(0, nested_id);
            }
            StepError::SelectionFailed(failed) => {
                failed.path.insert(0, step);
                // The first level out is the one that leads to the net
                // that chose.
                if failed.chose.is_none() {
                    failed.chose = ChoseIn::of(nested_id);
                }
            }
            StepError::FunctionStillRunning(refused) => refused.path.insert(0, step),
            StepError::ThreadUnavailable(refused) => refused.path.insert(0, step),
            StepError::NoSpawner(refused) => refused.path.insert(0, step),
            StepError::WaitWouldBlock(refused) => refused.path.insert(0, step),
            // The way down from the net that holds it, which a level out
            // does not change.
            StepError::NetHeld(_) => {}
        }
        self
    }

    /// The same error with its way named from `net`, the net its path leads
    /// down from.
    pub(crate) fn named_from(mut self, net: &crate::Net) -> StepError {
        match &mut self {
            StepError::FiringFailed(failed) => failed.names = net.way_names(&failed.path),
            StepError::SelectionFailed(failed) => failed.names = net.way_names(&failed.path),
            StepError::FunctionStillRunning(refused) => {
                refused.names = net.way_names(&refused.path);
            }
            StepError::ThreadUnavailable(refused) => {
                refused.names = net.way_names(&refused.path);
            }
            StepError::NoSpawner(refused) => refused.names = net.way_names(&refused.path),
            StepError::WaitWouldBlock(refused) => refused.names = net.way_names(&refused.path),
            // Named from the net that holds it, as it was made.
            StepError::NetHeld(_) => {}
        }
        self
    }
}

impl FiringFailed {
    /// What the firing failed with, as its [`Failed`](crate::Event::Failed)
    /// says it: the [`error`](FiringFailed::error), and the
    /// [`later`](FiringFailed::later) failure after it, if there is one.
    pub fn error_text(&self) -> String {
        failure_text(&*self.error, self.later.as_deref())
    }

    /// Whether it is a cancel asked for: a failure as cancelled but for an
    /// async function whose executor let go of its task, which no cancel
    /// asked for, and which ends a run as any other failure does.
    pub(crate) fn cancel_asked(&self) -> bool {
        self.kind == crate::event::FailureKind::Cancelled
            && !self.error.is::<crate::firing::LetGo>()
    }

    /// Whether it ends a run the firing fails in (`firing.md` 4): neither a
    /// cancel asked for, nor a failure that switched its transition off
    /// ([`switched_off_when_failed`](crate::TransitionBuilder::switched_off_when_failed)).
    pub(crate) fn ends_a_run(&self) -> bool {
        !self.cancel_asked() && !self.switched_off
    }

    /// The failure of the firing `watch` watches, of `transition`, named
    /// `name`, that ran out of a limit, its real-time limit or its
    /// deadline, as the net that ended it reported it.
    pub(crate) fn ran_out(
        watch: &crate::firing::FunctionWatch,
        transition: TransitionId,
        name: String,
        abandoned: bool,
    ) -> FiringFailed {
        let (kind, error) = watch.ran_out_failure(transition, name.clone(), (abandoned, false));
        FiringFailed {
            firing: watch.firing,
            transition,
            kind,
            error: std::sync::Arc::from(error),
            later: watch.take_came_to().map(|came_to| Box::new(came_to.later)),
            name: name.into_boxed_str(),
            path: Vec::new(),
            nested_ids: Vec::new(),
            names: None,
            switched_off: false,
        }
    }

    /// The same failure, of a firing in the net `way` leads down to: its
    /// path and nested ids are the way's, which the concurrent driver keeps
    /// for each firing it launches inside.
    pub(crate) fn along(mut self, way: &[crate::deep::Level]) -> FiringFailed {
        (self.path, self.nested_ids) = crate::deep::split(way);
        self
    }
}

impl SelectionFailed {
    /// The same choice, of the net `way` leads down to, as
    /// [`FiringFailed::along`].
    pub(crate) fn along(mut self, way: &[crate::deep::Level]) -> SelectionFailed {
        self.path = way.iter().map(|level| level.step.clone()).collect();
        self.chose = way.last().and_then(|level| ChoseIn::of(level.id));
        self
    }
}

impl From<KeyRefused> for NetError {
    /// A key that cannot be read as [`NetError::KeyRefused`].
    fn from(refused: KeyRefused) -> NetError {
        NetError::KeyRefused {
            refused: Box::new(refused),
            also: Box::default(),
        }
    }
}

impl From<StepError> for NetError {
    /// A failed firing as [`NetError::FiringFailed`], and a selection as
    /// [`NetError::SelectionFailed`].
    fn from(error: StepError) -> NetError {
        match error {
            StepError::FiringFailed(failed) => NetError::FiringFailed(failed),
            StepError::SelectionFailed(failed) => NetError::SelectionFailed(failed),
            StepError::FunctionStillRunning(refused) => NetError::FunctionStillRunning(refused),
            StepError::ThreadUnavailable(refused) => NetError::ThreadUnavailable(refused),
            StepError::NoSpawner(refused) => NetError::NoSpawner(refused),
            StepError::WaitWouldBlock(refused) => NetError::WaitWouldBlock(refused),
            StepError::NetHeld(refused) => NetError::NetHeld(refused),
        }
    }
}

/// A [`Completed`] that [`Net::land`](crate::Net::land) did
/// not land, and why.
///
/// [`error`](LandError::error) says why: the reasons are
/// [`NetError`]'s. For the two that leave the firing as it was,
/// [`NetError::ForeignFiring`] and [`NetError::NotInFlight`], the
/// `Completed` comes back too,
/// [`completed`](LandError::completed), outputs and all, so the caller
/// can hand it to the net that launched it, where it lands rather than
/// failing as a dropped firing does. For [`NetError::FiringFailed`] there is
/// nothing to give back: the firing was landed as a failure, its
/// transition is no longer in flight and the net is consistent.
///
/// Its message is the error's, and so is its
/// [`source`](std::error::Error::source). `?` turns it into a
/// [`NetError`], dropping a `Completed` it carries, or into a
/// `Box<dyn Error + Send + Sync>`, which keeps it.
#[derive(Debug)]
pub(crate) struct LandError {
    /// Why the `Completed` did not land: boxed, as the `Completed` is.
    error: Box<NetError>,
    /// The `Completed`, when the net left it as it was: boxed, so that the
    /// `Result` that `land` returns stays small, a firing that lands
    /// included.
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "this crate's tests alone hand a firing back")
    )]
    completed: Option<Box<Completed>>,
}

impl LandError {
    /// A refusal that leaves the firing as it was: the `Completed` goes
    /// back to the caller.
    pub(crate) fn handed_back(error: NetError, completed: Completed) -> LandError {
        LandError {
            error: Box::new(error),
            completed: Some(Box::new(completed)),
        }
    }

    /// A firing landed as a failure: nothing to give back.
    pub(crate) fn failed(failed: FiringFailed) -> LandError {
        LandError {
            error: Box::new(NetError::FiringFailed(failed)),
            completed: None,
        }
    }

    /// Why the `Completed` did not land: [`NetError::ForeignFiring`],
    /// [`NetError::NotInFlight`] or [`NetError::FiringFailed`].
    pub(crate) fn error(&self) -> &NetError {
        &self.error
    }

    /// The `Completed`, when the net left it as it was, for every reason
    /// but [`NetError::FiringFailed`].
    #[cfg(test)]
    pub(crate) fn completed(&self) -> Option<&Completed> {
        self.completed.as_deref()
    }

    /// The error and the `Completed`, when there is one, taken apart.
    #[cfg(test)]
    pub(crate) fn into_parts(self) -> (NetError, Option<Completed>) {
        (*self.error, self.completed.map(|completed| *completed))
    }
}

impl std::fmt::Display for LandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.error, f)
    }
}

impl std::error::Error for LandError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&*self.error)
    }
}

impl From<LandError> for NetError {
    /// The error alone. A `Completed` the error carried is dropped, and its
    /// transition stays in flight in the net that launched it; take it
    /// with [`into_parts`](LandError::into_parts) to keep it.
    fn from(error: LandError) -> NetError {
        *error.error
    }
}

/// One level of a [`FiringFailed::path`]: which net, one level down, the
/// failure came up from.
///
/// A path names a net by the places that lead to it, from the net that was
/// asked down. Each step names a place of the net the steps before it
/// reach, and no step is text joined with a separator, so a place may be
/// called anything.
///
/// With the `serde` feature it is `Serialize`, by variant:
/// `{"token": {"place": 2, "token": 5, "net": "cabin"}}`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum PathStep {
    /// One of the inner nets of a token in a nested place
    /// ([`place_nested`](crate::NetBuilder::place_nested)).
    Token {
        /// The nested place.
        place: PlaceId,
        /// The token, by the id it has in that place.
        token: TokenId,
        /// The inner net's name, as [`Nested::nets`](crate::Nested::nets)
        /// gave it.
        net: String,
    },
    /// The subnet of a subnet place
    /// ([`subnet_place`](crate::NetBuilder::subnet_place)), which has no
    /// token to name.
    Subnet {
        /// The subnet place.
        place: PlaceId,
    },
}

impl PathStep {
    /// The place this step goes through: the nested place or the subnet
    /// place.
    pub fn place(&self) -> PlaceId {
        match self {
            PathStep::Token { place, .. } | PathStep::Subnet { place } => *place,
        }
    }
}

/// Which refusal a [`NetError::EncapsulatedNet`] was. Each says, in the error's
/// message, how to make the write land.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum EncapsulatedRefusal {
    /// The net is encapsulated and the place is not one of its ports; a window,
    /// the place a net has for a port of one of its subnet places, never
    /// is one. Mark the place as a port, start the net with the token in its
    /// definition, or declare the net exposed.
    NotAPort,
    /// A transition function changed a place of a net it holds that the
    /// input arc which handed it the net does not name in its
    /// [`reaching`](crate::TakeArc::reaching): a port of an encapsulated
    /// net, or any place of an exposed one. Name the place there, beside
    /// any the arc names already.
    Undeclared,
    /// A transition function wrote a net inside the net it holds, a net one
    /// of its tokens carries or a subnet, at any depth, at a port or not,
    /// encapsulated or exposed: through a handle to the inner net's place,
    /// or through a window of the net it holds. An arc names ports of the
    /// net it hands over, not of the nets inside it. Put the token at a port
    /// of the net the function holds, and let a transition of that net carry
    /// it further in.
    Deeper,
    /// The net is inside `net`, which is encapsulated, and the writer is outside
    /// it: the program, its drivers, the runner, or a transition function
    /// that does not hold `net`. Put the token at a port of `net` and let
    /// one of its transitions carry it in, or declare `net` exposed.
    Around {
        /// The nearest encapsulated net around, named as
        /// [`EncapsulatedNet::net`](NetError::EncapsulatedNet) is.
        net: String,
    },
}

/// One piece of a message that names nets: words, or a net, which the
/// message's own wording, a caller's phrases ([`NetError::message_naming`])
/// or a caller's names ([`Net::drain_events_naming`](crate::Net::drain_events_naming))
/// write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Piece {
    Text(String),
    /// The net in place `which` of the message, 0 for the net it names
    /// first and 1 for the encapsulated net around, named `again` when the
    /// message has named it already.
    Net {
        which: usize,
        again: bool,
    },
    /// A net the message names by itself: its id, where the message knows
    /// it, its name in the message, the template that built it or its id's
    /// `Debug` form, and how the message's own wording writes it, `net
    /// "Cabin"`.
    Named {
        id: Option<NetId>,
        name: String,
        own: String,
    },
    /// Words the message writes with the library's ids, `own`, and a
    /// reader outside the process without them, `outside`: an id beside a
    /// name, a token by its id's `Debug` form, a way down by its ids.
    Ids {
        own: String,
        outside: String,
    },
}

impl Piece {
    pub(crate) fn text(text: impl Into<String>) -> Piece {
        Piece::Text(text.into())
    }

    /// `own` in the message's own words, and `outside` for a reader
    /// outside the process.
    fn ids(own: impl Into<String>, outside: impl Into<String>) -> Piece {
        Piece::Ids {
            own: own.into(),
            outside: outside.into(),
        }
    }

    /// The net `id`, named `name` in a message, which writes it `net
    /// "Cabin"`.
    pub(crate) fn named(id: Option<NetId>, name: &str) -> Piece {
        Piece::Named {
            id,
            name: name.to_owned(),
            own: format!("net {name:?}"),
        }
    }
}

/// How a message writes one net: by the error's own name for it, or in the
/// phrases a caller gave ([`NetError::message_naming`]).
#[derive(Debug, Clone, Copy)]
enum Wording<'a> {
    /// The error's own name, `"Post"` or `"NetId(7)"`.
    Own(&'a str),
    /// Whole phrases: where the message first names the net, and where it
    /// names it again.
    Given(&'a str, &'a str),
}

impl Wording<'_> {
    /// The net where a sentence first says which net: `net "Post"`.
    fn net(self) -> String {
        match self {
            Wording::Own(name) => format!("net {name:?}"),
            Wording::Given(first, _) => first.to_owned(),
        }
    }

    /// The net named again: `"Post"`.
    fn again(self) -> String {
        match self {
            Wording::Own(name) => format!("{name:?}"),
            Wording::Given(_, again) => again.to_owned(),
        }
    }
}

/// `pieces` written out in the message's own words, each net in place
/// `which` as `words[which]` says.
fn worded(pieces: &[Piece], words: &[Wording<'_>]) -> String {
    written(pieces, words, false)
}

/// `pieces` written out, each net in place `which` as `words[which]` says,
/// and the library's ids as the message's own words write them or, where
/// `outside`, as a reader outside the process is told them.
fn written(pieces: &[Piece], words: &[Wording<'_>], outside: bool) -> String {
    pieces
        .iter()
        .map(|piece| match piece {
            Piece::Text(text) => text.clone(),
            Piece::Net {
                which,
                again: false,
            } => words[*which].net(),
            Piece::Net { which, again: true } => words[*which].again(),
            Piece::Named { own, .. } => own.clone(),
            Piece::Ids { own, .. } if !outside => own.clone(),
            Piece::Ids { outside, .. } => outside.clone(),
        })
        .collect()
}

/// `pieces` written out in the message's own words, for a message whose
/// every net is [`Piece::Named`].
pub(crate) fn own_words(pieces: &[Piece]) -> String {
    worded(pieces, &[])
}

/// The pieces of the message of a [`NetError::BeyondReach`] or a
/// [`NetError::RemovalBeyondReach`], the net written to in place 0; where it
/// `follows` another reason, without the act refused.
fn beyond_reach_pieces(error: &NetError, follows: bool) -> Vec<Piece> {
    let (act, place, transition, arc, words) = match error {
        NetError::BeyondReach {
            place,
            transition,
            arc,
            most,
            put,
            ..
        } => (PUT, place, transition, arc, beyond_reach_words(*most, *put)),
        NetError::RemovalBeyondReach {
            place,
            transition,
            arc,
            most,
            removed,
            ..
        } => (
            REMOVE,
            place,
            transition,
            arc,
            removal_beyond_reach_words(*most, *removed),
        ),
        other => unreachable!("a write beyond an arc's reach: {other}"),
    };
    let net = Piece::Net {
        which: 0,
        again: false,
    };
    if follows {
        return vec![
            Piece::text(format!(
                "arc {arc:?} of transition {transition:?} reaches place {place:?} of "
            )),
            net,
            Piece::text(format!(" {words}")),
        ];
    }
    vec![
        Piece::text(format!("cannot {act} {place:?} of ")),
        net,
        Piece::text(format!(
            " from a transition function: arc {arc:?} of transition {transition:?} reaches it \
             {words}"
        )),
    ]
}

/// The pieces of the message of a [`NetError::EncapsulatedNet`]: the net written
/// to is in place 0, and the encapsulated net around in place 1 for
/// [`EncapsulatedRefusal::Around`], or the net written to again for an import
/// without it.
pub(crate) fn encapsulated_pieces(
    place: Option<&str>,
    act: &str,
    why: &EncapsulatedRefusal,
) -> Vec<Piece> {
    let around = usize::from(matches!(why, EncapsulatedRefusal::Around { .. }));
    let net = Piece::Net {
        which: 0,
        again: false,
    };
    let around_first = Piece::Net {
        which: around,
        again: false,
    };
    let around_again = || Piece::Net {
        which: around,
        again: true,
    };
    let Some(place) = place else {
        // An import, which writes every place: only an encapsulated net around
        // refuses it.
        return vec![
            Piece::text(format!("cannot {act} ")),
            net,
            Piece::text(": the net is inside "),
            around_first,
            Piece::text(
                ", which is encapsulated, and an import replaces the tokens of every place, so from \
                 outside ",
            ),
            around_again(),
            Piece::text(" it is not done. Import a marking into "),
            around_again(),
            Piece::text(" as a whole, which loads the nets inside it, or declare "),
            around_again(),
            Piece::text(" exposed"),
        ];
    };
    match why {
        EncapsulatedRefusal::Around { .. } => vec![
            Piece::text(format!("cannot {act} {place:?} of ")),
            net,
            Piece::text(": the net is inside "),
            around_first,
            Piece::text(", which is encapsulated, so from outside "),
            around_again(),
            Piece::text(" nothing inside it is written. Put the token at a port of "),
            around_again(),
            Piece::text(" and let one of its transitions carry it in, or declare "),
            around_again(),
            Piece::text(" exposed"),
        ],
        EncapsulatedRefusal::Deeper => vec![
            Piece::text(format!("cannot {act} {place:?} of ")),
            net,
            Piece::text(
                " from a transition function: the net is inside the net the function holds, and \
                 an arc's reaching names ports of the net it hands over, not of the nets inside \
                 it. Put the token at a port of the net the function holds, and let a transition \
                 of that net carry it further in",
            ),
        ],
        EncapsulatedRefusal::Undeclared => vec![
            Piece::text(format!("cannot {act} {place:?} of ")),
            net,
            Piece::text(format!(
                " from a transition function: the arc that hands the function the net does not \
                 name the place in its reaching. Name it there, .reaching([{place:?}]), beside any \
                 place the arc names already"
            )),
        ],
        EncapsulatedRefusal::NotAPort => vec![
            Piece::text(format!("cannot {act} {place:?} from outside ")),
            net,
            Piece::text(format!(
                ", which is encapsulated: from outside it, tokens are written only at its ports, and \
                 {place:?} is not one. Mark the place as a port, start the net with the token in \
                 its definition, or declare the net exposed"
            )),
        ],
    }
}

/// A parameter whose value a save does not keep, in words.
#[cfg(feature = "serde")]
fn param_not_kept_words(name: &str, why: &str) -> String {
    format!(
        "parameter {name:?} cannot be saved: {why}. A parameter is data, written into a save and \
         read back as it was; a connection, a client, an open file or a function is made by a \
         transition function from details held in parameters"
    )
}

/// A refused key, in words: the place, the key, and the value its function
/// gave, which is a number with a fraction that is not finite.
fn key_sentence(place: &str, key: &str, value: &KeyValue) -> String {
    format!(
        "place {place:?} refuses a token whose key {key:?} is {value}: a number with a fraction \
         is finite"
    )
}

/// A key's value in a sentence: a string in quotes, so that `"3"` reads
/// apart from `3`, and any other as Rust writes it.
fn value_words(value: &KeyValue) -> String {
    match value {
        KeyValue::Str(value) => format!("{value:?}"),
        KeyValue::Int(value) => value.to_string(),
        KeyValue::Bool(value) => value.to_string(),
        // `1.0`, not the `1` of a whole number.
        KeyValue::Float(value) => format!("{value:?}"),
    }
}

/// The message of a [`NetError::QuantitativePlace`]. The id is written once,
/// beside the place's first name, as the other messages write it.
fn quantitative_place_words(
    place: &PlaceId,
    name: &str,
    subnet: Option<&str>,
    act: &str,
) -> String {
    let (kind, of) = match subnet {
        None => ("place", String::new()),
        Some(subnet) => ("port", format!(" of subnet place {subnet:?}")),
    };
    format!(
        "{act} {kind} {name:?} ({place:?}){of} is refused: {kind} {name:?}{of} is a quantitative \
         place, which holds a number and no tokens"
    )
}

/// The message of a [`NetError::NotQuantitative`], worded as
/// [`quantitative_place_words`] is.
fn not_quantitative_words(
    place: &PlaceId,
    name: &str,
    (subnet, holds_a_subnet): (Option<&str>, bool),
    act: &str,
) -> String {
    let (kind, of) = match subnet {
        None => ("place", String::new()),
        Some(subnet) => ("port", format!(" of subnet place {subnet:?}")),
    };
    let why = if holds_a_subnet {
        "is a subnet place, which holds no number of its own; name one of its ports"
    } else {
        "holds tokens and is no quantitative place"
    };
    format!("{act} {kind} {name:?} ({place:?}){of} is refused: {kind} {name:?}{of} {why}")
}

/// The message of a [`KeyRefused`], and of each beside it, joined by
/// [`THEN`].
fn key_refused_words(refused: &KeyRefused) -> String {
    let mut words = key_refused_sentence(&refused.name, refused.key, &refused.token, &refused.why);
    for other in &refused.also {
        words.push_str(THEN);
        words.push_str(&key_refused_sentence(
            &other.name,
            other.key,
            &other.token,
            &other.why,
        ));
    }
    words
}

/// The words of a key that cannot be read: a token refused as it would
/// land, or, with `token`, one resting in the place whose net changed.
fn key_refused_sentence(place: &str, key: &str, token: &Option<TokenId>, why: &KeyFault) -> String {
    match (token, why) {
        (None, KeyFault::NotFinite(value)) => key_sentence(place, key, value),
        (None, KeyFault::Panicked(message)) => format!(
            "place {place:?} refuses a token whose key {key:?} cannot be read: its key function \
             panicked: {message}"
        ),
        (Some(token), why) => {
            let what = match why {
                KeyFault::NotFinite(value) => {
                    format!("is {value}: a number with a fraction is finite")
                }
                KeyFault::Panicked(message) => {
                    format!("cannot be read: its key function panicked: {message}")
                }
            };
            format!(
                "the key {key:?} of token {token} in place {place:?} {what}; the token's net \
                 changed, and it rests without keys"
            )
        }
    }
}

/// The message of a [`PassOnRefused`].
fn pass_on_sentence(name: &str, transition: &TransitionId, why: &PassOnFault) -> String {
    let what = match why {
        PassOnFault::NotThisFiring => {
            "passed on a token another firing was lent: a transition function passes on the \
             tokens its own firing lent it, each once"
        }
        PassOnFault::Twice => {
            "passed on one token twice: a transition function passes on the tokens its own \
             firing lent it, each once"
        }
        PassOnFault::RealNet => {
            "carried a token on with a real net where a stand-in belongs: a token with a net of \
             its own is a new token"
        }
        PassOnFault::NetsDiffer => {
            "carried a token on in one that lists its nets otherwise: the new token holds a \
             stand-in for each net of the old, under its name, in its order"
        }
        PassOnFault::StandIn => {
            "made a token that holds a stand-in net: a stand-in belongs only in a token carried on"
        }
    };
    format!("transition {name:?} ({transition:?}) {what}")
}

/// Who reads the amount that a [`NetError::AmountBeingRead`] is refused for,
/// and who waits for it. Hidden: its name is not settled.
#[doc(hidden)]
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AmountReadBy {
    /// The transition of the firing that reads the most, the lowest id of
    /// several, at a port one of the port's own net before one of the net around,
    /// with its name.
    pub reader: Option<(TransitionId, Box<str>)>,
    /// That firing, in the same net.
    pub firing: Option<FiringId>,
    /// The transition asked to fire, with its name; `None` for a write.
    pub transition: Option<(TransitionId, Box<str>)>,
    /// The way down to that firing's net from the one asked: empty for its own.
    pub path: Vec<PathStep>,
    /// The way's place and net by name, for the message; `None` for the net
    /// asked.
    pub names: Option<Box<CarrierNames>>,
}

/// What a refusal names by name on the way down to a net inside the net
/// asked, beside the way's [`PathStep`]s: the place the way leaves the net
/// asked by, the net it leads to, and the net its first step leads to where
/// that is another. A [`NetError::CarrierBusy`] names so the net its firing is
/// in, and every other refusal that speaks of a net inside the net asked
/// (a firing's, a reader's, a hold's, a choice's, a thread's, an abandoned
/// function's, what is due on the clock) the net it speaks of. A net is named by the template that built it, or by its id's
/// `Debug` form, `NetId(7)`, when no template did.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CarrierNames {
    /// The place of the net asked that the way leaves by: the place of the
    /// token whose net it goes into, or a subnet place.
    pub place: String,
    /// The net the way leads to.
    pub net: String,
    /// The net the way's first step leads to, when the way goes on inside
    /// it; `None` when the way is that one step.
    pub carrier: Option<String>,
    /// The ids of [`net`](CarrierNames::net) and of
    /// [`carrier`](CarrierNames::carrier), for a caller that names nets its
    /// own way ([`NetMention`](crate::NetMention)).
    pub(crate) ids: (NetId, Option<NetId>),
    /// For a [`NetError::InFlight`] that refuses a write: the token that
    /// carries the net.
    pub(crate) carried: Option<Carried>,
}

/// What carries the net of the firing a [`NetError::InFlight`] of a refused
/// write names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Carried {
    /// The token that would leave its place with the net; `None` for one
    /// given, whose net would come in with it.
    pub(crate) token: Option<TokenId>,
    /// The net the token carries, which the firing is in or below.
    pub(crate) net: (NetId, String),
}

impl CarrierNames {
    /// The names of a way that leaves the net asked by `place` and leads to
    /// `net`, by its id and its name, the net its first step leads to being
    /// `carrier` where the way goes on inside it.
    pub(crate) fn new(
        place: String,
        (net_id, net): (NetId, String),
        carrier: Option<(NetId, String)>,
    ) -> CarrierNames {
        let (carrier_id, carrier) = carrier.unzip();
        CarrierNames {
            place,
            net,
            carrier,
            ids: (net_id, carrier_id),
            carried: None,
        }
    }

    /// The net the way leads to, as a message names it.
    fn net_piece(&self) -> Piece {
        Piece::named(Some(self.ids.0), &self.net)
    }

    /// The net the way's first step leads to, where it is named.
    fn carrier_piece(&self) -> Option<Piece> {
        self.carrier
            .as_deref()
            .map(|carrier| Piece::named(self.ids.1, carrier))
    }
}

/// What a transition that waits would do with the token a
/// [`NetError::CarrierBusy`] names, whose net has a firing in flight,
/// reserved or between tries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum TokenUse {
    /// Take it.
    Take,
    /// Read it.
    Read,
    /// Neither: its reset arc's filter over all would be handed it, and not
    /// take it.
    Handed,
    /// Neither: it is another token at one of its places, named where none
    /// of those above is in use.
    AtPlace,
    /// Not of a token: change a subnet that another firing reads whole, at its ports
    /// ([`SubnetInUse`](crate::SubnetInUse)).
    Change,
}

/// [`NetError::CarrierBusy`]'s message: the firing that holds the token,
/// with the net it is in and the place of the token that carries that net,
/// and why the arc passes the token over, or, for a token a filter over all
/// would be handed, why the transition waits for it.
pub(crate) fn carrier_busy_pieces(error: &NetError) -> Vec<Piece> {
    let NetError::CarrierBusy {
        name,
        net,
        busy_name,
        token_use,
        reserved,
        between_tries,
        names,
        ..
    } = error
    else {
        unreachable!("the words of a CarrierBusy");
    };
    let (mut pieces, why) = carrier_pieces(
        busy_name,
        UnderWay::of(*reserved, *between_tries),
        (Piece::named(Some(*net), &names.net), names.carrier_piece()),
        *token_use,
        &format!("place {:?}", names.place),
    );
    pieces.insert(
        0,
        Piece::text(format!("transition {name:?} waits for a free token: ")),
    );
    pieces.push(Piece::text(format!(", and {why}")));
    pieces
}

/// A firing of transition `busy_name`, `under_way` so, in the net `net`,
/// a net inside the net `carrier` where that is named, which the
/// token at `place` carries, as a transition that would `token_use` it is
/// told it: who holds the token, and why the transition waits, with when
/// to fire it again. What [`NetError::CarrierBusy`] and
/// [`Net::waiting`](crate::Net::waiting) say.
pub(crate) fn carrier_said(
    busy_name: &str,
    under_way: UnderWay,
    (net, carrier): (&str, Option<&str>),
    token_use: TokenUse,
    place: &str,
) -> (String, String) {
    let (who, why) = carrier_pieces(
        busy_name,
        under_way,
        (
            Piece::named(None, net),
            carrier.map(|carrier| Piece::named(None, carrier)),
        ),
        token_use,
        place,
    );
    (own_words(&who), why)
}

/// [`carrier_said`], who holds the token in pieces, `net` and `carrier`
/// the nets it names.
fn carrier_pieces(
    busy_name: &str,
    under_way: UnderWay,
    (net, carrier): (Piece, Option<Piece>),
    token_use: TokenUse,
    place: &str,
) -> (Vec<Piece>, String) {
    let (stage, until) = (under_way.stage(), under_way.until());
    let once = match under_way {
        UnderWay::InFlight => "that firing has landed",
        UnderWay::Reserved => "that firing has landed or has been cancelled",
        UnderWay::BetweenTries => "that firing has ended",
    };
    let why = match (token_use, under_way) {
        (TokenUse::Handed, _) => HANDED_WHY.to_owned(),
        (_, UnderWay::InFlight) => {
            "a token whose net, at any depth, has a firing in flight is taken only by an arc \
             that only passes its tokens on, of a transition that has one try and does not wait \
             for its launch"
                .to_owned()
        }
        (_, UnderWay::Reserved | UnderWay::BetweenTries) => format!(
            "an arc that takes passes over a token whose net, at any depth, has a firing {stage}, \
             unless every token the arc takes is passed on, so that the firing lands in the tree \
             it began in, or the arc declares that it cancels what is reserved"
        ),
    };
    let mut who = vec![
        Piece::text(format!(
            "a firing of transition {busy_name:?} is {stage} in "
        )),
        net,
    ];
    if let Some(carrier) = carrier {
        who.extend([Piece::text(", a net inside "), carrier]);
    }
    who.push(Piece::text(format!(
        ", which {} at {place} carries, {until}",
        token_use_words(token_use)
    )));
    (who, format!("{why}. Fire it again once {once}"))
}

/// The token a transition that would `token_use` it waits for, in words:
/// `a token it would take`, `a token it would read`, `a token its filter
/// would be handed` or `a token`.
pub(crate) fn token_use_words(token_use: TokenUse) -> &'static str {
    match token_use {
        TokenUse::Take => "a token it would take",
        TokenUse::Read => "a token it would read",
        TokenUse::Handed => "a token its filter would be handed",
        TokenUse::AtPlace => "a token",
        TokenUse::Change => "a subnet it would change",
    }
}

/// What a firing that reads a token is, after its name, and until when it reads
/// it: a clause of its own for one between tries, and nothing for any other.
pub(crate) fn reads_until(between_tries: bool) -> (&'static str, &'static str) {
    match between_tries {
        true => (", between tries,", UnderWay::BetweenTries.until()),
        false => ("", UnderWay::InFlight.until()),
    }
}

/// Why a transition waits for a token a firing reads, which it `takes` or its
/// filter would be handed, with when to fire it again: once the firing, or its
/// function that `keeps` the token, lets it go.
pub(crate) fn waits_for_a_read(takes: bool, keeps: bool, between_tries: bool) -> String {
    let why = if takes { TAKER_WHY } else { HANDED_WHY };
    let once = once_let_go(keeps, between_tries);
    format!("{why}. Fire it again once {once}")
}

/// What has happened once a firing lets go of a token it reads, or that its
/// abandoned function `keeps`: one `between_tries` whose last try's function is
/// abandoned reads it after that has returned too.
pub(crate) fn once_let_go(keeps: bool, between_tries: bool) -> &'static str {
    match (keeps, between_tries) {
        (true, true) => "the function has returned and that firing has ended",
        (true, false) => "the function has returned",
        (false, true) => "that firing has ended",
        (false, false) => "that firing has landed",
    }
}

/// Until when the abandoned function of a firing keeps a token it was handed,
/// and, where that firing is `between_tries`, that the firing reads it too.
pub(crate) fn kept_until(between_tries: bool) -> String {
    match between_tries {
        true => format!(
            "until it returns, and the firing, between tries, reads it, {}",
            UnderWay::BetweenTries.until()
        ),
        false => "until it returns".to_owned(),
    }
}

/// Why a transition waits for a token a firing reads and it would take.
const TAKER_WHY: &str = "a firing that takes a token needs it alone, and one being read is held, \
                         shared, until its firing lands";

/// Why a transition waits for a token its reset arc's filter over all
/// would be handed and not take.
pub(crate) const HANDED_WHY: &str =
    "its filter is handed every token the other arcs leave, none in use, so it waits while one is";

/// Why a firing that would take a token an abandoned function keeps waits, and
/// when the change can be made, its firing `between_tries` or over.
pub(crate) fn abandoned_token_why(between_tries: bool) -> String {
    format!(
        "a firing that ran out of time, passed its deadline or was cancelled keeps every token \
         it was handed in use, those put back included, while its function, abandoned, has not \
         returned. Make the change once {}",
        once_let_go(true, between_tries)
    )
}

/// How a firing whose function was abandoned for `kind` ended: `ran out of
/// time`, `passed its deadline`, `was cancelled`.
pub(crate) fn abandoned_how(kind: crate::event::FailureKind) -> &'static str {
    use crate::event::FailureKind;
    match kind {
        FailureKind::TimedOut => "ran out of time",
        FailureKind::DeadlinePassed => "passed its deadline",
        _ => "was cancelled",
    }
}

/// What of a full place's tokens firings hold, for a [`NetError::PlaceFull`]:
/// `, 1 of them held by firings reserved, in flight or between tries`, or
/// nothing where they hold none.
fn held_by_firings(held: u32, present: u32) -> String {
    match held.saturating_sub(present) {
        0 => String::new(),
        firings => {
            format!(", {firings} of them held by firings reserved, in flight or between tries")
        }
    }
}

/// What the firing that holds a subnet still does, in a refusal's words, as
/// the two fields say: `is in flight`, `is reserved` or `is between tries,
/// until it lands, fails for good or is cancelled`.
fn subnet_held_words(reserved: bool, between_tries: bool) -> String {
    let under_way = UnderWay::of(reserved, between_tries);
    match under_way {
        UnderWay::InFlight => "is in flight".to_owned(),
        UnderWay::Reserved => "is reserved".to_owned(),
        UnderWay::BetweenTries => format!("is between tries, {}", under_way.until()),
    }
}

/// What joins the reasons of a refusal that tells several in its message.
pub(crate) const ALSO: &str = "; also, ";

/// How many reasons of one kind such a message says.
const SAID_OF_A_KIND: usize = 3;

/// Which of the reasons of a refused write its message says, by their
/// `kinds` in their order: each by its position, with how many more of its
/// kind there are that it leaves out, said after it. Of one kind it says the
/// first [`SAID_OF_A_KIND`].
fn reasons_said<K: PartialEq>(kinds: &[K]) -> Vec<(usize, usize)> {
    kinds
        .iter()
        .enumerate()
        .filter_map(|(at, kind)| {
            let same = |kinds: &[K]| kinds.iter().filter(|each| *each == kind).count();
            // Counted no further than it matters: a refused write may have
            // as many reasons as it gives tokens.
            let before = kinds[..at]
                .iter()
                .filter(|each| *each == kind)
                .take(SAID_OF_A_KIND)
                .count();
            match (before + 1).cmp(&SAID_OF_A_KIND) {
                std::cmp::Ordering::Less => Some((at, 0)),
                std::cmp::Ordering::Equal => Some((at, same(&kinds[at + 1..]))),
                std::cmp::Ordering::Greater => None,
            }
        })
        .collect()
}

/// The other faults a [`BuildError`] tells, by reference or to be changed as the
/// error itself is given; `None` for one no build makes.
macro_rules! also_of {
    ($error:expr) => {
        match $error {
            BuildError::DuplicatePlaceName { also, .. } => Some(also),
            BuildError::DuplicateTransitionName { also, .. } => Some(also),
            BuildError::ArcCannotSharePlace { also, .. } => Some(also),
            BuildError::ArcsOfAllShareRoom { also, .. } => Some(also),
            BuildError::DuplicateOutputPlace { also, .. } => Some(also),
            BuildError::InvalidOutputCount { also, .. } => Some(also),
            BuildError::OutputNamesNoTakingArc { also, .. } => Some(also),
            BuildError::OutputDoesNotFit { also, .. } => Some(also),
            BuildError::QuantitativePlaceRefused { also, .. } => Some(also),
            BuildError::AmountArcsRefused { also, .. } => Some(also),
            BuildError::ArcLimitsRefused { also, .. } => Some(also),
            BuildError::InvalidPlaceLimit { also, .. } => Some(also),
            BuildError::InitialMarkingOverCapacity { also, .. } => Some(also),
            BuildError::UnroutableOutput { also, .. } => Some(also),
            BuildError::AmbiguousOutput { also, .. } => Some(also),
            BuildError::UnreachableOutput { also, .. } => Some(also),
            BuildError::TransitionFunctionGivesPlacement { also, .. } => Some(also),
            BuildError::ReachIntoNoNets { also, .. } => Some(also),
            BuildError::ReachOnArcThatDoesNotTake { also, .. } => Some(also),
            BuildError::CancelsReservedInNoNets { also, .. } => Some(also),
            BuildError::CancelsReservedOnArcThatDoesNotTake { also, .. } => Some(also),
            BuildError::EmptyReachName { also, .. } => Some(also),
            BuildError::InvalidReach { also, .. } => Some(also),
            BuildError::ReachWithoutMost { also, .. } => Some(also),
            BuildError::ReachesAnAmount { also, .. } => Some(also),
            BuildError::NetsShareName { also, .. } => Some(also),
            BuildError::EmptyName { also, .. } => Some(also),
            BuildError::DuplicateArcName { also, .. } => Some(also),
            BuildError::InvalidCount { also, .. } => Some(also),
            BuildError::InvalidAtLeast { also, .. } => Some(also),
            BuildError::InvalidRealTimeLimit { also, .. } => Some(also),
            BuildError::InvalidTries { also, .. } => Some(also),
            BuildError::WaitWithoutTries { also, .. } => Some(also),
            BuildError::WaitRefused { also, .. } => Some(also),
            BuildError::InvalidRecheckInterval { also, .. } => Some(also),
            BuildError::InvalidClockRate { also, .. } => Some(also),
            BuildError::InvalidClockStart { also, .. } => Some(also),
            BuildError::InvalidAutoConcurrency { also, .. } => Some(also),
            BuildError::InvalidBatch { also, .. } => Some(also),
            BuildError::BatchRefused { also, .. } => Some(also),
            BuildError::AsyncRefused { also, .. } => Some(also),
            BuildError::InvalidPerThread { also, .. } => Some(also),
            BuildError::PerThreadInline { also, .. } => Some(also),
            BuildError::InvalidPriority { also, .. } => Some(also),
            BuildError::PriorityRefused { also, .. } => Some(also),
            BuildError::SelectorRefused { also, .. } => Some(also),
            BuildError::TimingRefused { also, .. } => Some(also),
            BuildError::DeadlineRefused { also, .. } => Some(also),
            BuildError::FilterRefused { also, .. } => Some(also),
            BuildError::CompletionCriterionRefused { also, .. } => Some(also),
            BuildError::GuardRefused { also, .. } => Some(also),
            BuildError::BindingFunctionRefused { also, .. } => Some(also),
            BuildError::SeedKeyRefused { also, .. } => Some(also),
            BuildError::InFlight { also, .. } => Some(also),
            BuildError::NotNested { also, .. } => Some(also),
            BuildError::DuplicateKeyName { also, .. } => Some(also),
            BuildError::ReservedKeyName { also, .. } => Some(also),
            BuildError::MissingParam { also, .. } => Some(also),
            BuildError::ParamTypeMismatch { also, .. } => Some(also),
            #[cfg(feature = "serde")]
            BuildError::ParamNotSerializable { also, .. } => Some(also),
            BuildError::DuplicateParamName { also, .. } => Some(also),
            BuildError::DuplicateFunctionName { also, .. } => Some(also),
            BuildError::StandardFunctionName { also, .. } => Some(also),
            BuildError::InputNamedAsParam { also, .. } => Some(also),
            BuildError::SourceTransition { also, .. } => Some(also),
            BuildError::Cycle { also, .. } => Some(also),
            BuildError::DuplicateControlName { also, .. } => Some(also),
            BuildError::LaunchControlNode { also, .. } => Some(also),
            BuildError::CancelControlNode { also, .. } => Some(also),
            BuildError::DuplicateGroupName { also, .. } => Some(also),
            BuildError::PlaceInTwoGroups { also, .. } => Some(also),
            BuildError::TransitionInTwoGroups { also, .. } => Some(also),
            BuildError::PortInGroup { also, .. } => Some(also),
            BuildError::NoSuchPort { also, .. } => Some(also),
            BuildError::PortTypeMismatch { also, .. } => Some(also),
            BuildError::PortIsSubnetPlace { also, .. } => Some(also),
            BuildError::PortOption { also, .. } => Some(also),
            BuildError::ArcOnSubnetPlace { also, .. } => Some(also),
            BuildError::Control(_) => None,
        }
    };
}

impl BuildError {
    /// Each fault of the net, this error first.
    ///
    /// Hidden: for the runner crate, which words each for its readers.
    #[doc(hidden)]
    pub fn reasons(&self) -> impl Iterator<Item = &BuildError> {
        std::iter::once(self).chain(also_of!(self).into_iter().flat_map(|also| also.iter()))
    }

    /// The message, each fault it says worded by `say`, which is handed the fault
    /// and its own words.
    ///
    /// Hidden: for the runner crate, which names a net and a transition as its
    /// readers know them.
    #[doc(hidden)]
    pub fn message_by(&self, say: impl Fn(&BuildError, String) -> String) -> String {
        let faults: Vec<&BuildError> = self.reasons().collect();
        let words = faults.iter().map(|fault| say(fault, fault.alone()));
        told_together(fault_kinds(&faults).into_iter().zip(words).collect())
    }

    /// The error that tells `faults`, those of one net in their order: the
    /// first, with the others beside it; `None` for none.
    pub(crate) fn of_faults(faults: impl IntoIterator<Item = BuildError>) -> Option<BuildError> {
        let mut faults = faults.into_iter();
        let mut first = faults.next()?;
        if let Some(also) = also_of!(&mut first) {
            also.extend(faults);
        }
        Some(first)
    }

    /// This fault alone, in its own words.
    fn alone(&self) -> String {
        let mut alone = self.clone();
        if let Some(also) = also_of!(&mut alone) {
            also.clear();
        }
        alone.to_string()
    }

    /// Whether it is of a token that a net starts with, of which several may be
    /// refused for one reason.
    pub(crate) fn is_of_a_token(&self) -> bool {
        self.token_reason().is_some()
    }

    /// The reason a place refuses a token that the net starts with: the place,
    /// and the arc whose reach cannot enter the token's net.
    fn token_reason(&self) -> Option<(&str, Option<[&str; 3]>)> {
        match self {
            BuildError::SeedKeyRefused { place, .. }
            | BuildError::InFlight { place, .. }
            | BuildError::NetsShareName { place, .. } => Some((place, None)),
            BuildError::ReachWithoutMost {
                place,
                transition,
                arc,
                reached,
                ..
            } => Some((place, Some([transition, arc, reached]))),
            BuildError::ReachesAnAmount {
                place,
                transition,
                arc,
                reached,
                ..
            } => Some((place, Some([transition, arc, reached]))),
            _ => None,
        }
    }
}

/// What kind of fault each of `faults`, those of one net in their order, is among
/// the others: each its own, but those of the tokens that one place refuses for one
/// reason are of one, of which the first three are said.
fn fault_kinds<'a>(faults: &[&'a BuildError]) -> Vec<impl PartialEq + use<'a>> {
    let kind = |(at, fault): (usize, &&'a BuildError)| match fault.token_reason() {
        Some(reason) => (0, Some((std::mem::discriminant(*fault), reason))),
        None => (at + 1, None),
    };
    faults.iter().enumerate().map(kind).collect()
}

/// What the message of `error` says after its first fault: `; also, <fault>`
/// for each other.
fn told_also(error: &BuildError) -> String {
    let faults: Vec<&BuildError> = error.reasons().collect();
    let words = faults.iter().enumerate().map(|(at, fault)| match at {
        0 => String::new(), // said before this
        _ => fault.alone(),
    });
    told_together(fault_kinds(&faults).into_iter().zip(words).collect())
}

/// `words`, those of the first fault of `error`, less a full stop that ends them
/// where another follows.
fn followed(error: &BuildError, words: String) -> String {
    match error.reasons().nth(1) {
        Some(_) => leading(&words).to_owned(),
        None => words,
    }
}

/// The pieces of the message of `error`, with every other fault it tells.
pub(crate) fn build_pieces(error: &BuildError) -> Vec<Piece> {
    let faults: Vec<&BuildError> = error.reasons().collect();
    let mut pieces = Vec::new();
    for (at, more) in reasons_said(&fault_kinds(&faults)) {
        if at > 0 {
            without_full_stop(&mut pieces);
            pieces.push(Piece::text(ALSO));
        }
        pieces.extend(match faults[at] {
            fault @ BuildError::InFlight { .. } => build_in_flight_pieces(fault),
            // A control's transition the net does not have, by its id.
            fault @ (BuildError::LaunchControlNode { transition, .. }
            | BuildError::CancelControlNode { transition, .. })
                if transition.starts_with("TransitionId(") =>
            {
                let words = fault.alone();
                let (before, after) = words
                    .rsplit_once(transition.as_str())
                    .expect("it names the transition");
                vec![
                    Piece::text(before),
                    Piece::ids(transition, "a transition this net does not have"),
                    Piece::text(after),
                ]
            }
            fault => vec![Piece::text(fault.alone())],
        });
        if more > 0 {
            without_full_stop(&mut pieces);
            pieces.push(Piece::text(format!(", and {more} more")));
        }
    }
    pieces
}

/// The message of a write refused for `reasons`, each of a kind and in its
/// words, the first in the words it has alone and each other without the
/// act refused: `<first>; also, <reason>; also, <reason>`, of one kind the
/// first three and `, and N more`, each but the last less a full stop that
/// ends it.
///
/// Hidden: for the runner crate, which knows reasons the library cannot
/// meet: the firings that hold a net, and a token that does not decode.
#[doc(hidden)]
pub fn told_together<K: PartialEq>(reasons: Vec<(K, String)>) -> String {
    let (kinds, words): (Vec<K>, Vec<String>) = reasons.into_iter().unzip();
    let said = reasons_said(&kinds);
    let last = said.len().saturating_sub(1);
    let mut text = String::new();
    for (nth, (at, more)) in said.into_iter().enumerate() {
        if nth > 0 {
            text.push_str(ALSO);
        }
        text.push_str(match nth == last && more == 0 {
            true => &words[at],
            false => leading(&words[at]),
        });
        if more > 0 {
            let _ = write!(text, ", and {more} more");
        }
    }
    text
}

/// What kind of reason a refusal is among those of one write: those of one
/// kind are the same reason several times. A net with a firing that would
/// come in and one that would leave are two.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReasonKind(KindOf);

/// What a [`ReasonKind`] tells apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KindOf {
    /// A refusal of the net's, and whether it is of a net that would come in.
    Net(std::mem::Discriminant<NetError>, bool),
    /// What was given does not decode.
    #[cfg(feature = "serde")]
    Unread(std::mem::Discriminant<CommandError>),
    /// A saved form's switches and its counts, which are two kinds apart from
    /// any other part.
    #[cfg(feature = "serde")]
    Part(&'static str),
    /// What is not there or is left out, told alone and each by its name,
    /// however many: no two are one kind.
    #[cfg(feature = "serde")]
    Absent,
}

impl ReasonKind {
    fn is_absent(self) -> bool {
        #[cfg(feature = "serde")]
        let absent = self.0 == KindOf::Absent;
        #[cfg(not(feature = "serde"))]
        let absent = false;
        absent
    }
}

/// `kinds`, those of the reasons told together, each with its place where no
/// other is of its kind.
fn told_apart(kinds: Vec<ReasonKind>) -> Vec<(ReasonKind, usize)> {
    kinds
        .into_iter()
        .enumerate()
        .map(|(at, kind)| (kind, if kind.is_absent() { at } else { 0 }))
        .collect()
}

/// A net that the message of a refused write names in a numbered place
/// ([`Piece::Net`]), by the error's own name for it.
#[derive(Debug, Clone, Copy)]
pub(crate) enum RefusalNet<'a> {
    /// The net written to.
    Written(&'a str),
    /// An encapsulated net around it.
    Around(&'a str),
    /// The net a transition function's writes land in.
    Landing(&'a str),
}

/// The message of a refusal of a write, with every other reason it tells.
fn refusal_words(error: &NetError) -> String {
    let (pieces, nets) = refusal_pieces(error).expect("a refusal of a write");
    refusal_own_words(&pieces, nets)
}

/// `pieces` in the message's own words, `nets` those in its numbered places.
fn refusal_own_words(pieces: &[Piece], nets: Vec<RefusalNet<'_>>) -> String {
    let words: Vec<Wording<'_>> = nets
        .into_iter()
        .map(|net| match net {
            RefusalNet::Written(own) | RefusalNet::Around(own) | RefusalNet::Landing(own) => {
                Wording::Own(own)
            }
        })
        .collect();
    worded(pieces, &words)
}

/// `pieces` for a reader outside the process, `nets` those in its numbered
/// places: the net written to and the nearest encapsulated net around in the
/// phrases the caller gives, `None` for the error's own name
/// ([`NetError::message_naming`]).
fn refusal_naming(
    pieces: &[Piece],
    nets: Vec<RefusalNet<'_>>,
    net: Option<(&str, &str)>,
    mut around: Option<(&str, &str)>,
) -> String {
    let words: Vec<Wording<'_>> = nets
        .into_iter()
        .map(|named| match named {
            RefusalNet::Written(own) => wording(net, own),
            // The nearest net around is told first.
            RefusalNet::Around(own) => wording(around.take(), own),
            RefusalNet::Landing(own) => Wording::Own(own),
        })
        .collect();
    written(pieces, &words, true)
}

/// The phrases a caller gave for a net, or else the error's own name for it.
fn wording<'a>(given: Option<(&'a str, &'a str)>, own: &'a str) -> Wording<'a> {
    match given {
        Some((first, again)) => Wording::Given(first, again),
        None => Wording::Own(own),
    }
}

/// The pieces of the message of a refusal of a write, with every other
/// reason it tells ([`told_together`] says how), and the net in each of
/// its numbered places; `None` for an error that no write is refused with
/// beside others.
pub(crate) fn refusal_pieces(error: &NetError) -> Option<(Vec<Piece>, Vec<RefusalNet<'_>>)> {
    let also = error.also_list()?;
    #[cfg(feature = "serde")]
    if error.reasons().any(|each| each.of_its_subnet().is_some()) {
        let mut reasons = Vec::new();
        save_reasons(error, &[], &mut reasons);
        let kinds: Vec<ReasonKind> = reasons.iter().map(|(kind, _)| *kind).collect();
        return Some(joined(&kinds, |at| (reasons[at].1.clone(), Vec::new())));
    }
    if also.is_empty() {
        return Some((refusal_alone(error), refusal_nets(error)));
    }
    let reasons: Vec<&NetError> = std::iter::once(error).chain(also).collect();
    let said = |at: usize| {
        let pieces = match at {
            0 => refusal_alone(error),
            at => reason_pieces(reasons[at]),
        };
        (pieces, refusal_nets(reasons[at]))
    };
    if let NetError::SubnetHeld {
        names_each: true, ..
    } = error
    {
        // Each a kind of its own, so that every one is said.
        let each: Vec<usize> = (0..reasons.len()).collect();
        return Some(joined(&each, said));
    }
    let kinds = told_apart(reasons.iter().map(|each| each.reason_kind()).collect());
    Some(joined(&kinds, said))
}

/// Adds to `found` every reason `error` tells for a refused save, a subnet's
/// among them, in their order: each its kind and its pieces, after `within`,
/// those that name the subnet places it is met in. The reasons of a save
/// name no net.
#[cfg(feature = "serde")]
fn save_reasons(error: &NetError, within: &[Piece], found: &mut Vec<(ReasonKind, Vec<Piece>)>) {
    for reason in error.reasons() {
        match reason.of_its_subnet() {
            Some((name, place, inner)) => {
                let within = [within, &cannot_save_subnet_pieces(name, place)].concat();
                save_reasons(inner, &within, found);
            }
            None => found.push((
                reason.reason_kind(),
                [within, &refusal_alone(reason)].concat(),
            )),
        }
    }
}

/// What a reason met in the subnet of `place` begins with, where it refuses
/// a save.
#[cfg(feature = "serde")]
fn cannot_save_subnet_pieces(name: &str, place: PlaceId) -> Vec<Piece> {
    let mut pieces = Vec::from(place_pieces(name, place));
    pieces.push(Piece::text(" holds a subnet that cannot be saved: "));
    pieces
}

/// The pieces of reasons told together, of these `kinds` in their order,
/// each with the nets in its numbered places as `say` gives them, by its
/// position: `<first>; also, <reason>`, of one kind the first three and how
/// many more.
fn joined<'a, K: PartialEq>(
    kinds: &[K],
    say: impl Fn(usize) -> (Vec<Piece>, Vec<RefusalNet<'a>>),
) -> (Vec<Piece>, Vec<RefusalNet<'a>>) {
    let (mut pieces, mut nets) = (Vec::new(), Vec::new());
    for (at, more) in reasons_said(kinds) {
        if at > 0 {
            without_full_stop(&mut pieces);
            pieces.push(Piece::text(ALSO));
        }
        let before = nets.len();
        let (said, named) = say(at);
        pieces.extend(said.into_iter().map(|piece| match piece {
            Piece::Net { which, again } => Piece::Net {
                which: before + which,
                again,
            },
            piece => piece,
        }));
        nets.extend(named);
        if more > 0 {
            without_full_stop(&mut pieces);
            pieces.push(Piece::text(format!(", and {more} more")));
        }
    }
    (pieces, nets)
}

/// The pieces of the message of `reasons` told together, in their order.
#[cfg(feature = "serde")]
pub(crate) fn reasons_pieces<'a>(
    reasons: &[&'a CommandError],
) -> (Vec<Piece>, Vec<RefusalNet<'a>>) {
    let kinds = told_apart(reasons.iter().map(|each| each.reason_kind()).collect());
    joined(&kinds, |at| command_reason(reasons[at], at > 0))
}

/// The pieces of `error` as one reason, without the others it tells, as it
/// leads or as it `follows` another, and the nets it names in numbered
/// places.
#[cfg(feature = "serde")]
fn command_reason(error: &CommandError, follows: bool) -> (Vec<Piece>, Vec<RefusalNet<'_>>) {
    let pieces = match error {
        CommandError::Net(reason) => {
            let pieces = match follows {
                true => reason_pieces(reason),
                false => refusal_alone(reason),
            };
            return (pieces, refusal_nets(reason));
        }
        CommandError::NotSerializable { place, name } => {
            let mut pieces = Vec::from(place_pieces(name, *place));
            pieces.push(Piece::text(" is not marked serializable"));
            pieces
        }
        CommandError::InBuiltWith { source } => {
            let mut pieces = vec![Piece::text(IN_BUILT_WITH)];
            pieces.extend(command_reason(source, follows).0);
            pieces
        }
        other => vec![Piece::text(other.to_string())],
    };
    (pieces, Vec::new())
}

/// Drops one full stop that ends `pieces`, as another reason follows.
fn without_full_stop(pieces: &mut [Piece]) {
    if let Some(Piece::Text(text)) = pieces.last_mut() {
        text.truncate(leading(text).len());
    }
}

/// The nets the words of one refusal of a write name in numbered places, in
/// their order: as [`encapsulated_pieces`] numbers them, and the net a
/// function's writes land in.
pub(crate) fn refusal_nets(error: &NetError) -> Vec<RefusalNet<'_>> {
    match error {
        NetError::EncapsulatedNet { net, why, .. } => match why {
            EncapsulatedRefusal::Around { net: around } => {
                vec![RefusalNet::Written(net), RefusalNet::Around(around)]
            }
            _ => vec![RefusalNet::Written(net)],
        },
        NetError::BeyondReach { net, .. } | NetError::RemovalBeyondReach { net, .. } => {
            vec![RefusalNet::Written(net)]
        }
        NetError::BelowMinimum {
            landing: Some(net), ..
        } => vec![RefusalNet::Landing(net)],
        _ => Vec::new(),
    }
}

/// `place "Shelf"` with the id `Display` writes beside it.
fn place_pieces(name: &str, place: PlaceId) -> [Piece; 2] {
    [
        Piece::text(format!("place {name:?}")),
        Piece::ids(format!(" ({place:?})"), ""),
    ]
}

/// The pieces of a refusal of a write in the words it has alone, whatever
/// other reasons it tells.
pub(crate) fn refusal_alone(error: &NetError) -> Vec<Piece> {
    let at_place = |name: &str, place: PlaceId, rest: String| {
        let mut pieces = Vec::from(place_pieces(name, place));
        pieces.push(Piece::text(rest));
        pieces
    };
    match error {
        NetError::TypeMismatch {
            place,
            name,
            expected,
            found,
            ..
        } => at_place(name, *place, format!(" holds {expected}, not {found}")),
        NetError::KeyRefused { refused, .. } => vec![Piece::text(key_refused_words(refused))],
        #[cfg(feature = "serde")]
        NetError::ParamNotSerializable { name, why, .. } => {
            vec![Piece::text(param_not_kept_words(name, why))]
        }
        NetError::ParamBreaksLimits { name, why, .. }
        | NetError::ParamBreaksCriterion { name, why, .. } => {
            vec![Piece::text(format!("parameter {name:?} is refused: {why}"))]
        }
        NetError::NetsShareName { place, name, .. } => {
            vec![Piece::text(nets_share_name_words(place, name))]
        }
        NetError::ReachWithoutMost {
            arriving,
            transition,
            arc,
            reached,
            capacity,
            ..
        } => vec![Piece::text(reach_without_most_message(
            arriving.as_deref(),
            transition,
            arc,
            reached,
            *capacity,
        ))],
        NetError::ReachesAnAmount {
            arriving,
            net,
            transition,
            arc,
            reached,
            ..
        } => vec![Piece::text(reaches_an_amount_words(
            arriving, net, transition, arc, reached,
        ))],
        NetError::EncapsulatedNet {
            place, act, why, ..
        } => encapsulated_pieces(place.as_deref(), act, why),
        NetError::NoSuchToken {
            place, name, token, ..
        } => {
            let mut pieces = Vec::from(place_pieces(name, *place));
            pieces.extend([
                Piece::text(" holds no token "),
                Piece::ids(format!("{token:?}"), token.to_string()),
            ]);
            pieces
        }
        NetError::BeyondReach { .. } | NetError::RemovalBeyondReach { .. } => {
            beyond_reach_pieces(error, false)
        }
        NetError::RemovedAlready {
            place, name, token, ..
        } => {
            let mut pieces = Vec::from(place_pieces(name, *place));
            pieces.extend([
                Piece::text(" loses token "),
                Piece::ids(format!("{token:?}"), token.to_string()),
                Piece::text(
                    " once: this transition function removed it already, and the removal lands \
                     with the firing",
                ),
            ]);
            pieces
        }
        NetError::TooFewTokens {
            place,
            name,
            holds,
            count,
            ..
        } => {
            let tokens = if *holds == 1 { "token" } else { "tokens" };
            at_place(
                name,
                *place,
                format!(" holds {holds} {tokens}, not {count}"),
            )
        }
        NetError::PlaceFull {
            place,
            name,
            capacity,
            held,
            present,
            adding,
            ..
        } => at_place(
            name,
            *place,
            format!(
                " has a capacity of {capacity} and holds {held}{}, so it has room for {} and not \
                 for {adding}",
                held_by_firings(*held, *present),
                capacity.saturating_sub(*held)
            ),
        ),
        NetError::UnfitAmount {
            place, name, why, ..
        } => at_place(name, *place, format!(": {why}")),
        NetError::AmountPastCapacity {
            place, name, why, ..
        }
        | NetError::AmountBelowMinimum {
            place, name, why, ..
        } => at_place(name, *place, format!(" {why}")),
        NetError::AmountBeingRead {
            place,
            name,
            present,
            reading,
            read_by,
            between_tries,
            why,
            ..
        } => {
            let AmountReadBy {
                reader,
                firing,
                transition,
                path,
                names,
            } = &**read_by;
            let (mut pieces, rest) = match transition {
                None => {
                    let says = format!("firings read {reading} of the {present} that ");
                    (vec![Piece::text(says)], format!(" holds{why}"))
                }
                Some((_, waits)) => {
                    let reader = firing.zip(reader.as_ref().map(|(_, name)| &**name));
                    let says = crate::amount_arcs::waiting_words(waits, reader);
                    let mut pieces = vec![Piece::text(says)];
                    pieces.extend(way_pieces(path, names.as_deref()));
                    let said = (*between_tries, !path.is_empty());
                    let reads = crate::amount_arcs::reads_words(*reading, *present, said);
                    pieces.push(Piece::text(reads));
                    (pieces, why.to_string())
                }
            };
            pieces.extend(at_place(name, *place, rest));
            pieces
        }
        NetError::WithinTolerance {
            place, name, why, ..
        } => {
            let named = format!("place {name:?}");
            let (before, after) = why.split_once(&named).expect("it names the place");
            vec![
                Piece::text(format!("{before}{named}")),
                Piece::ids(format!(" ({place:?})"), ""),
                Piece::text(after.to_owned()),
            ]
        }
        NetError::BelowMinimum {
            place,
            name,
            minimum,
            present,
            left,
            landing,
            ..
        } => match landing {
            None => at_place(
                name,
                *place,
                format!(
                    " keeps {minimum}, and it would be left with {left} of the {present} present"
                ),
            ),
            // The writes of a transition function judged as its firing
            // lands, which says when a removal is judged.
            Some(_) => vec![
                Piece::text("landing the transition function's writes into "),
                Piece::Net {
                    which: 0,
                    again: false,
                },
                Piece::text(format!(
                    " is refused: place {name:?} keeps {minimum}, and it would be left with {left} \
                     of the {present} present. A transition function's removal is checked against \
                     the minimum as its firing lands, so a function that removes puts others there \
                     before it returns"
                )),
            ],
        },
        NetError::SubnetHeld {
            place,
            name,
            firing,
            between_tries,
            kept: Some(kept),
            ..
        } => vec![Piece::text(crate::whole_subnet::kept_words(
            *kept,
            &firing_of(*firing, name),
            place,
            *between_tries,
        ))],
        NetError::SubnetHeld {
            place,
            transition,
            name,
            firing,
            reserved,
            between_tries,
            reads,
            ..
        } => vec![
            Piece::text(format!(
                "the subnet of place {place:?} is held still while {}",
                firing_of(*firing, name)
            )),
            Piece::ids(format!(" ({transition:?})"), ""),
            Piece::text(format!(
                ", which {}, {}",
                match reads {
                    true => "reads the whole subnet",
                    false => "has an arc on one of its ports",
                },
                subnet_held_words(*reserved, *between_tries)
            )),
        ],
        NetError::BeingRead { .. } => being_read_pieces(error),
        NetError::InFlight { .. } => in_flight_pieces(error),
        #[cfg(feature = "serde")]
        NetError::InvalidToken {
            place,
            name,
            expected,
            source,
            ..
        } => at_place(
            name,
            *place,
            format!(": token does not parse as {expected}: {source}"),
        ),
        #[cfg(feature = "serde")]
        NetError::CannotLoadSubnet { .. } => in_subnet_pieces(error),
        #[cfg(feature = "serde")]
        NetError::CannotLoadPart { source, .. } => command_reason(source, false).0,
        #[cfg(feature = "serde")]
        NetError::MalformedSave { why, .. } => vec![Piece::text(&**why)],
        #[cfg(feature = "serde")]
        NetError::UnknownPlace { name, .. } => {
            vec![Piece::text(format!("no place named {name:?}"))]
        }
        #[cfg(feature = "serde")]
        NetError::HoldsNoNets { name, .. } => vec![Piece::text(format!(
            "the net holds no nets in place {name:?}"
        ))],
        #[cfg(feature = "serde")]
        NetError::IncompleteSave { part, missing, .. } => {
            vec![Piece::text(left_out_words(part, missing))]
        }
        #[cfg(feature = "serde")]
        NetError::BuiltOtherwise {
            params,
            says_built_with,
            ..
        } => {
            let named = first_names(params, SAID_OF_A_KIND);
            vec![Piece::text(if *says_built_with {
                format!(
                    "the saved net was built with another value of parameter {named} than this net"
                )
            } else {
                format!(
                    "the saved net gives parameter {named} another value than this net was built \
                     with, and does not say what its own was built with"
                )
            })]
        }
        #[cfg(feature = "serde")]
        NetError::SavedFromAnotherTemplate { saved, built, .. } => vec![Piece::text(format!(
            "the saved net is a {saved:?}, this net a {built:?}"
        ))],
        #[cfg(feature = "serde")]
        NetError::SubnetNotSaved { place, name, .. } => {
            let mut pieces = vec![Piece::text("subnet ")];
            pieces.extend(place_pieces(name, *place));
            pieces.push(Piece::text(
                " holds a net built without a template, so it has no saved form to load",
            ));
            pieces
        }
        #[cfg(feature = "serde")]
        NetError::CannotSaveSubnet {
            place,
            name,
            source,
            ..
        } => {
            let mut pieces = cannot_save_subnet_pieces(name, *place);
            // The subnet's own refusal, with every other it tells; the
            // reasons of a save name no net.
            let own = source.downcast_ref::<NetError>().and_then(refusal_pieces);
            pieces.extend(match own {
                Some((own, _)) => own,
                None => vec![Piece::text(source.to_string())],
            });
            pieces
        }
        #[cfg(feature = "serde")]
        NetError::NotSerializable { place, name, .. } => {
            at_place(name, *place, " is not marked serializable".to_owned())
        }
        #[cfg(feature = "serde")]
        NetError::CannotDuplicate {
            place,
            name,
            token,
            source,
            ..
        } => {
            let mut pieces = at_place(name, *place, ": token ".to_owned());
            pieces.extend([
                Piece::ids(format!("{token:?}"), token.to_string()),
                Piece::text(" cannot be duplicated: "),
            ]);
            // Its net's own refusal, with every other it tells.
            match refusal_pieces(source) {
                Some((own, nets)) if nets.is_empty() => pieces.extend(own),
                _ => pieces.push(Piece::text(source.to_string())),
            }
            pieces
        }
        #[cfg(feature = "serde")]
        NetError::CannotSerialize {
            place,
            name,
            token,
            source,
            ..
        } => {
            let mut pieces = at_place(name, *place, ": token ".to_owned());
            pieces.extend([
                Piece::ids(format!("{token:?}"), token.to_string()),
                Piece::text(format!(" cannot be serialised: {source}")),
            ]);
            pieces
        }
        other => unreachable!("no write is refused so beside others: {other}"),
    }
}

/// The pieces of the reason a refusal of a write gives, where it follows
/// another: without the act refused, which the first has said.
pub(crate) fn reason_pieces(error: &NetError) -> Vec<Piece> {
    let net = |which, again| Piece::Net { which, again };
    match error {
        NetError::EncapsulatedNet {
            place: Some(place),
            why: EncapsulatedRefusal::NotAPort,
            ..
        } => vec![
            net(0, false),
            Piece::text(format!(
                " is encapsulated and place {place:?} is not one of its ports, so from outside it \
                 is not written. To make it land, start the net with the token in its definition, \
                 mark the place as a port, or declare the net exposed."
            )),
        ],
        NetError::EncapsulatedNet {
            place: Some(_),
            why: EncapsulatedRefusal::Around { .. },
            ..
        } => vec![
            net(0, false),
            Piece::text(" is inside "),
            net(1, false),
            Piece::text(", which is encapsulated, so from outside "),
            net(1, true),
            Piece::text(" nothing inside it is written. Put the token at a port of "),
            net(1, true),
            Piece::text(" and let one of its transitions carry it in, or declare "),
            net(1, true),
            Piece::text(" exposed."),
        ],
        NetError::EncapsulatedNet {
            place: Some(place),
            why: EncapsulatedRefusal::Undeclared,
            ..
        } => vec![
            Piece::text("the arc that hands the transition function "),
            net(0, false),
            Piece::text(format!(
                " does not name place {place:?} in its reaching, and a transition function \
                 changes only the places its arc reaches. Name it there, .reaching([{place:?}]), \
                 beside any place the arc names already"
            )),
        ],
        NetError::BeyondReach { .. } | NetError::RemovalBeyondReach { .. } => {
            beyond_reach_pieces(error, true)
        }
        NetError::ReachWithoutMost {
            arriving: None,
            transition,
            arc,
            reached,
            capacity,
            ..
        } => vec![Piece::text(format!(
            "place {reached:?} has a capacity of {capacity}, and {}",
            reach_without_most(transition, arc, reached)
        ))],
        NetError::RemovedAlready {
            place, name, token, ..
        } => {
            let mut pieces = vec![
                Piece::text("this transition function removed token "),
                Piece::ids(format!("{token:?}"), token.to_string()),
                Piece::text(" of "),
            ];
            pieces.extend(place_pieces(name, *place));
            pieces.push(Piece::text(
                " already, and the removal lands with the firing",
            ));
            pieces
        }
        NetError::BeingRead {
            token,
            reader,
            firing,
            abandoned,
            between_tries,
            path,
            names,
            ..
        } => {
            // The net of its firing, across a port.
            let of = |pieces: &mut Vec<Piece>| match names {
                Some(names) => pieces.extend([Piece::text(" of "), names.net_piece()]),
                None => pieces.extend(way_pieces(path, None)),
            };
            let token = Piece::ids(format!("{token:?}"), token.to_string());
            let (Some((_, reader)), Some(firing)) = (reader, firing) else {
                return vec![
                    Piece::text("a firing of a net around this one reads token "),
                    token,
                    Piece::text(", until it lands"),
                ];
            };
            let firing = firing_of(*firing, reader);
            match abandoned {
                None => {
                    let mut pieces = vec![Piece::text(firing)];
                    of(&mut pieces);
                    let (stage, until) = reads_until(*between_tries);
                    pieces.extend([
                        Piece::text(format!("{stage} reads token ")),
                        token,
                        Piece::text(format!(", {until}")),
                    ]);
                    pieces
                }
                Some(kind) => {
                    let mut pieces = vec![Piece::text(format!("the function of {firing}"))];
                    of(&mut pieces);
                    pieces.extend([
                        Piece::text(format!(
                            ", abandoned when its firing {}, was handed token ",
                            abandoned_how(*kind)
                        )),
                        token,
                        Piece::text(format!(", {}", kept_until(*between_tries))),
                    ]);
                    pieces
                }
            }
        }
        NetError::InFlight {
            name,
            firing,
            path,
            reserved,
            between_tries,
            names: Some(names),
            ..
        } if names.carried.is_some() => {
            let carried = names.carried.as_ref().expect("just found");
            let mut pieces = match carried.token {
                Some(token) => vec![
                    Piece::text("token "),
                    Piece::ids(format!("{token:?}"), token.to_string()),
                ],
                None => vec![Piece::text("a token given")],
            };
            let (id, own) = &carried.net;
            pieces.extend([
                Piece::text(" carries "),
                Piece::named(Some(*id), own),
                Piece::text(format!(", and firing {firing} of ")),
            ]);
            // Of a way that begins at the token, its first step leads to
            // the net the token carries.
            let steps = path.len() - usize::from(carried.token.is_some());
            if steps == 0 {
                pieces.push(Piece::text(format!("its transition {name:?}")));
            } else {
                pieces.extend([
                    Piece::text(format!("transition {name:?} of ")),
                    names.net_piece(),
                    Piece::text(", inside it,"),
                ]);
            }
            pieces.push(Piece::text(match UnderWay::of(*reserved, *between_tries) {
                UnderWay::InFlight => " is in flight until it lands",
                UnderWay::Reserved => " is reserved",
                UnderWay::BetweenTries => " is between tries",
            }));
            pieces
        }
        // One that a load would replace what it lands in.
        NetError::InFlight {
            name,
            firing,
            path,
            reserved,
            between_tries,
            names,
            ..
        } => {
            let under_way = UnderWay::of(*reserved, *between_tries);
            let mut pieces = vec![Piece::text(format!(
                "{} is {}",
                firing_of(*firing, name),
                under_way.stage()
            ))];
            pieces.extend(way_pieces(path, names.as_deref()));
            if under_way == UnderWay::InFlight {
                let clause = if path.is_empty() { "" } else { "," };
                pieces.push(Piece::text(format!("{clause} until it lands")));
            }
            pieces
        }
        NetError::EncapsulatedNet {
            place: None,
            why: EncapsulatedRefusal::Around { .. },
            ..
        } => vec![
            net(0, false),
            Piece::text(" is inside "),
            net(1, false),
            Piece::text(
                ", which is encapsulated, and an import replaces the tokens of every place, so \
                 from outside ",
            ),
            net(1, true),
            Piece::text(" it is not done. Import a marking into "),
            net(1, true),
            Piece::text(" as a whole, which loads the nets inside it, or declare "),
            net(1, true),
            Piece::text(" exposed."),
        ],
        other => refusal_alone(other),
    }
}

/// The pieces of a [`NetError::CannotLoadSubnet`]: its subnet place, and its
/// reason, which names no act wherever it stands.
#[cfg(feature = "serde")]
fn in_subnet_pieces(error: &NetError) -> Vec<Piece> {
    let NetError::CannotLoadSubnet {
        place,
        name,
        source,
        ..
    } = error
    else {
        unreachable!("the words of a CannotLoadSubnet");
    };
    let mut pieces = vec![Piece::text("in subnet ")];
    pieces.extend(place_pieces(name, *place));
    pieces.push(Piece::text(": "));
    pieces.extend(match source.downcast_ref::<CommandError>() {
        Some(reason) => command_reason(reason, false).0,
        None => vec![Piece::text(source.to_string())],
    });
    pieces
}

impl NetError {
    /// The other reasons a write was refused for
    /// ([the reasons of a refused write](NetError#the-reasons-of-a-refused-write)):
    /// the field `also` of this error, `None` for a variant without one.
    fn also_list(&self) -> Option<&Vec<NetError>> {
        match self {
            NetError::NoSuchToken { also, .. }
            | NetError::TypeMismatch { also, .. }
            | NetError::InFlight { also, .. }
            | NetError::EncapsulatedNet { also, .. }
            | NetError::BeyondReach { also, .. }
            | NetError::RemovalBeyondReach { also, .. }
            | NetError::RemovedAlready { also, .. }
            | NetError::PlaceFull { also, .. }
            | NetError::TooFewTokens { also, .. }
            | NetError::BelowMinimum { also, .. }
            | NetError::UnfitAmount { also, .. }
            | NetError::WithinTolerance { also, .. }
            | NetError::AmountBeingRead { also, .. }
            | NetError::AmountPastCapacity { also, .. }
            | NetError::AmountBelowMinimum { also, .. }
            | NetError::ReachWithoutMost { also, .. }
            | NetError::ReachesAnAmount { also, .. }
            | NetError::NetsShareName { also, .. }
            | NetError::BeingRead { also, .. }
            | NetError::SubnetHeld { also, .. }
            | NetError::ParamBreaksLimits { also, .. }
            | NetError::ParamBreaksCriterion { also, .. }
            | NetError::KeyRefused { also, .. } => Some(also),
            #[cfg(feature = "serde")]
            NetError::ParamNotSerializable { also, .. }
            | NetError::InvalidToken { also, .. }
            | NetError::CannotLoadSubnet { also, .. }
            | NetError::MalformedSave { also, .. }
            | NetError::IncompleteSave { also, .. }
            | NetError::BuiltOtherwise { also, .. }
            | NetError::SavedFromAnotherTemplate { also, .. }
            | NetError::CannotLoadPart { also, .. }
            | NetError::UnknownPlace { also, .. }
            | NetError::HoldsNoNets { also, .. }
            | NetError::SubnetNotSaved { also, .. }
            | NetError::CannotSaveSubnet { also, .. }
            | NetError::NotSerializable { also, .. }
            | NetError::CannotDuplicate { also, .. }
            | NetError::CannotSerialize { also, .. } => Some(also),
            _ => None,
        }
    }

    /// [`CommandError::first_of_a_load`] of the marking of a copy, each of
    /// whose reasons is one of the net's.
    #[cfg(feature = "serde")]
    pub(crate) fn first_of_a_copy(reasons: Vec<CommandError>) -> NetError {
        match CommandError::first_of_a_load(reasons) {
            CommandError::Net(reason) => reason,
            source => NetError::CannotLoadPart {
                source: Box::new(source),
                also: Box::default(),
            },
        }
    }

    /// The first of `reasons`, those a write is refused for in their order,
    /// telling the others; `Ok` where there is none.
    pub(crate) fn first_of(reasons: Vec<NetError>) -> Result<(), NetError> {
        let mut reasons = reasons.into_iter();
        let Some(mut first) = reasons.next() else {
            return Ok(());
        };
        match &mut first {
            NetError::NoSuchToken { also, .. }
            | NetError::TypeMismatch { also, .. }
            | NetError::InFlight { also, .. }
            | NetError::EncapsulatedNet { also, .. }
            | NetError::BeyondReach { also, .. }
            | NetError::RemovalBeyondReach { also, .. }
            | NetError::RemovedAlready { also, .. }
            | NetError::PlaceFull { also, .. }
            | NetError::TooFewTokens { also, .. }
            | NetError::BelowMinimum { also, .. }
            | NetError::UnfitAmount { also, .. }
            | NetError::WithinTolerance { also, .. }
            | NetError::AmountBeingRead { also, .. }
            | NetError::AmountPastCapacity { also, .. }
            | NetError::AmountBelowMinimum { also, .. }
            | NetError::ReachWithoutMost { also, .. }
            | NetError::ReachesAnAmount { also, .. }
            | NetError::NetsShareName { also, .. }
            | NetError::BeingRead { also, .. }
            | NetError::SubnetHeld { also, .. }
            | NetError::ParamBreaksLimits { also, .. }
            | NetError::ParamBreaksCriterion { also, .. }
            | NetError::KeyRefused { also, .. } => **also = reasons.collect(),
            #[cfg(feature = "serde")]
            NetError::ParamNotSerializable { also, .. }
            | NetError::InvalidToken { also, .. }
            | NetError::CannotLoadSubnet { also, .. }
            | NetError::MalformedSave { also, .. }
            | NetError::IncompleteSave { also, .. }
            | NetError::BuiltOtherwise { also, .. }
            | NetError::SavedFromAnotherTemplate { also, .. }
            | NetError::CannotLoadPart { also, .. }
            | NetError::UnknownPlace { also, .. }
            | NetError::HoldsNoNets { also, .. }
            | NetError::SubnetNotSaved { also, .. }
            | NetError::CannotSaveSubnet { also, .. }
            | NetError::NotSerializable { also, .. }
            | NetError::CannotDuplicate { also, .. }
            | NetError::CannotSerialize { also, .. } => **also = reasons.collect(),
            other => debug_assert!(
                reasons.next().is_none(),
                "told alone, whatever else holds: {other}"
            ),
        }
        Err(first)
    }

    /// The first of `held`, a [`NetError::SubnetHeld`] for each firing that
    /// holds one subnet, at least one, telling every other in its message.
    pub(crate) fn naming_each(held: Vec<NetError>) -> NetError {
        let mut first = NetError::first_of(held).expect_err("a firing holds the subnet");
        if let NetError::SubnetHeld { names_each, .. } = &mut first {
            *names_each = true;
        }
        first
    }

    /// Each reason a refused write tells, this error first.
    ///
    /// Hidden: for the runner crate, which answers each with a code and
    /// words of its own.
    #[doc(hidden)]
    pub fn reasons(&self) -> impl Iterator<Item = &NetError> {
        std::iter::once(self).chain(self.also_list().into_iter().flatten())
    }

    /// The place, by its name and its id, and the reasons of its subnet,
    /// where this refuses a save for what the subnet's own save tells.
    #[cfg(feature = "serde")]
    fn of_its_subnet(&self) -> Option<(&str, PlaceId, &NetError)> {
        let NetError::CannotSaveSubnet {
            place,
            name,
            source,
            ..
        } = self
        else {
            return None;
        };
        let inner = source.downcast_ref::<NetError>()?;
        inner.also_list().map(|_| (&**name, *place, inner))
    }

    /// What kind of reason this is among those of one write, for
    /// [`told_together`].
    #[doc(hidden)]
    pub fn reason_kind(&self) -> ReasonKind {
        #[cfg(feature = "serde")]
        match self {
            // The reason met there: a subnet's and its net's are one kind.
            NetError::CannotLoadSubnet { source, .. } => {
                return match source.downcast_ref::<CommandError>() {
                    Some(reason) => reason.reason_kind(),
                    None => ReasonKind(KindOf::Absent),
                };
            }
            NetError::CannotLoadPart { source, .. } => return source.reason_kind(),
            NetError::UnknownPlace { .. }
            | NetError::HoldsNoNets { .. }
            | NetError::IncompleteSave { .. }
            | NetError::SavedFromAnotherTemplate { .. }
            | NetError::BuiltOtherwise { .. } => return ReasonKind(KindOf::Absent),
            // A key that no saved form has is a name that is not there.
            NetError::MalformedSave { what, why, .. } if *why == no_key_words(what) => {
                return ReasonKind(KindOf::Absent);
            }
            NetError::MalformedSave { what, .. } => {
                let part = [
                    "params",
                    "built_with",
                    "switched_on",
                    "autonomous",
                    "counts",
                ]
                .into_iter()
                .find(|part| part == what);
                return ReasonKind(KindOf::Part(part.unwrap_or("")));
            }
            _ => {}
        }
        let enters = matches!(
            self,
            NetError::InFlight { names: Some(names), .. }
                if names.carried.as_ref().is_some_and(|carried| carried.token.is_none())
        );
        ReasonKind(KindOf::Net(std::mem::discriminant(self), enters))
    }
}

/// What begins a reason about a part of what a saved form says its net was
/// built with, before the words of the same in its `params`.
#[cfg(feature = "serde")]
const IN_BUILT_WITH: &str = "in \"built_with\": ";

/// What a [`NetError::MalformedSave`] says of `key`, which no saved form has.
#[cfg(feature = "serde")]
pub(crate) fn no_key_words(key: &str) -> String {
    format!("a saved net has no key {key:?}")
}

/// What a [`NetError::IncompleteSave`] says of the `missing` of `part`.
#[cfg(feature = "serde")]
fn left_out_words(part: &str, missing: &[String]) -> String {
    let within = if part == "built_with" {
        IN_BUILT_WITH
    } else {
        ""
    };
    let (verb, said) = match part {
        "keys" => ("leaves out", missing.len()),
        "params" | "built_with" => ("gives no parameter", SAID_OF_A_KIND),
        "switched_on" => ("gives no switch for transition", SAID_OF_A_KIND),
        "autonomous" => (
            "does not say whether nets are autonomous in place",
            SAID_OF_A_KIND,
        ),
        "numbers" => ("gives no number for quantitative place", SAID_OF_A_KIND),
        _ => ("gives no entry for subnet place", SAID_OF_A_KIND),
    };
    format!(
        "{within}the saved net {verb} {}",
        first_names(missing, said)
    )
}

/// The first `said` of `names`, and how many more there are.
#[cfg(feature = "serde")]
fn first_names(names: &[String], said: usize) -> String {
    let first: Vec<String> = names.iter().take(said).map(|n| format!("{n:?}")).collect();
    let more = match names.len() - first.len() {
        0 => String::new(),
        more => format!(", and {more} more"),
    };
    format!("{}{more}", first.join(", "))
}

/// [`BuildError::InFlight`]'s message: the place, and the transition, by
/// its name and its id, what its firings are, and where it is.
pub(crate) fn build_in_flight_pieces(error: &BuildError) -> Vec<Piece> {
    let BuildError::InFlight {
        place,
        transition,
        name,
        path,
        reserved,
        between_tries,
        names,
        ..
    } = error
    else {
        unreachable!("the words of an InFlight");
    };
    let stage = UnderWay::of(*reserved, *between_tries).stage();
    let mut pieces = vec![
        Piece::text(format!(
            "place {place:?} is given a net that cannot come under this net's clock: transition \
             {name:?}"
        )),
        Piece::ids(format!(" ({transition:?})"), ""),
        Piece::text(format!(" is {stage}")),
    ];
    pieces.extend(way_pieces(path, names.as_deref()));
    pieces
}

/// [`NetError::InFlight`]'s message: the transition, by its name and its
/// id, what its firings are, and where it is.
pub(crate) fn in_flight_pieces(error: &NetError) -> Vec<Piece> {
    let NetError::InFlight {
        transition,
        name,
        path,
        reserved,
        between_tries,
        names,
        ..
    } = error
    else {
        unreachable!("the words of an InFlight");
    };
    let stage = UnderWay::of(*reserved, *between_tries).stage();
    let mut pieces = vec![
        Piece::text(format!("transition {name:?}")),
        Piece::ids(format!(" ({transition:?})"), ""),
        Piece::text(format!(" is {stage}")),
    ];
    pieces.extend(way_pieces(path, names.as_deref()));
    pieces
}

/// [`NetError::BeingRead`]'s message: the act, the place, by its name and
/// its id, the token, and the firing that reads it.
pub(crate) fn being_read_pieces(error: &NetError) -> Vec<Piece> {
    let NetError::BeingRead {
        place,
        name,
        token,
        act,
        reader,
        firing,
        abandoned,
        loan,
        between_tries,
        path,
        names,
        ..
    } = error
    else {
        unreachable!("the words of a BeingRead");
    };
    let mut pieces = vec![
        Piece::text(format!("cannot {act} place {name:?}")),
        Piece::ids(format!(" ({place:?})"), ""),
        Piece::text(": "),
    ];
    if let (Some((_, reader)), Some(firing), true) = (reader, firing, loan) {
        pieces.push(Piece::text(format!(
            "a loan that {}",
            firing_of(*firing, reader)
        )));
        pieces.extend(way_pieces(path, names.as_deref()));
        // The way to the firing's net ends in a clause of its own.
        let after_way = if path.is_empty() { "" } else { "," };
        pieces.extend([
            Piece::text(format!("{after_way} was handed keeps token ")),
            Piece::ids(format!("{token:?}"), token.to_string()),
            Piece::text(", until it is dropped"),
        ]);
        return pieces;
    }
    if let (Some((_, reader)), Some(firing), Some(kind)) = (reader, firing, abandoned) {
        pieces.push(Piece::text(format!(
            "the function of {}",
            firing_of(*firing, reader)
        )));
        pieces.extend(way_pieces(path, names.as_deref()));
        pieces.extend([
            Piece::text(format!(
                ", abandoned when its firing {}, was handed token ",
                abandoned_how(*kind)
            )),
            Piece::ids(format!("{token:?}"), token.to_string()),
            Piece::text(format!(
                ", {}, and {}",
                kept_until(*between_tries),
                abandoned_token_why(*between_tries)
            )),
        ]);
        return pieces;
    }
    pieces.extend([
        Piece::text("token "),
        Piece::ids(format!("{token:?}"), token.to_string()),
        Piece::text(" is being read by "),
    ]);
    pieces.extend(reader_pieces(
        reader.as_ref().map(|(_, name)| &**name),
        path,
        names.as_deref(),
    ));
    pieces.push(Piece::text(match between_tries {
        true => format!(", between tries, {}", UnderWay::BetweenTries.until()),
        false => ", until its firing lands".to_owned(),
    }));
    pieces
}

/// [`NetError::TokensBeingRead`]'s message, in the words of a wait for a
/// free token: the transition, the firing that reads the token it would
/// take or its filter be handed, or whose abandoned function keeps it, and
/// why it waits, with when to fire it again; or the loan that keeps it.
pub(crate) fn tokens_being_read_pieces(error: &NetError) -> Vec<Piece> {
    let NetError::TokensBeingRead {
        name,
        reader,
        firing,
        abandoned,
        loan,
        between_tries,
        path,
        names,
        takes,
        ..
    } = error
    else {
        unreachable!("the words of a TokensBeingRead");
    };
    let what = if *takes {
        "a token it would take"
    } else {
        "a token its filter would be handed"
    };
    let why = match (*takes, abandoned) {
        (true, Some(_)) => abandoned_token_why(*between_tries),
        (takes, abandoned) => waits_for_a_read(takes, abandoned.is_some(), *between_tries),
    };
    let mut pieces = vec![Piece::text(format!(
        "transition {name:?} waits for a free token: "
    ))];
    let Some((_, reader)) = reader else {
        pieces.push(Piece::text(format!(
            "a firing of a net around this one reads {what}, until it lands, and {why}"
        )));
        return pieces;
    };
    let holder = match firing {
        Some(firing) => firing_of(*firing, reader),
        None => format!("the firing of transition {reader:?}"),
    };
    if *loan {
        pieces.push(Piece::text("a loan that "));
    } else if abandoned.is_some() {
        pieces.push(Piece::text("the function of "));
    }
    pieces.push(Piece::text(holder));
    pieces.extend(way_pieces(path, names.as_deref()));
    // The way to the holder's net ends in a clause of its own.
    let after_way = if path.is_empty() { "" } else { "," };
    if *loan {
        pieces.push(Piece::text(format!(
            "{after_way} was handed keeps {what}, until it is dropped"
        )));
        return pieces;
    }
    pieces.push(Piece::text(match abandoned {
        Some(kind) => format!(
            ", abandoned when its firing {}, was handed {what}, {}, and {why}",
            abandoned_how(*kind),
            kept_until(*between_tries)
        ),
        None => match reads_until(*between_tries) {
            ("", until) => format!("{after_way} reads {what}, {until}, and {why}"),
            (stage, until) => format!("{stage} reads {what}, {until}, and {why}"),
        },
    }));
    pieces
}

/// The firing a [`NetError::BeingRead`] or a [`NetError::TokensBeingRead`]
/// names: its transition, and where it is.
fn reader_pieces(
    reader: Option<&str>,
    path: &[PathStep],
    names: Option<&CarrierNames>,
) -> Vec<Piece> {
    match reader {
        Some(name) => {
            let mut pieces = vec![Piece::text(format!("the firing of transition {name:?}"))];
            pieces.extend(way_pieces(path, names));
            pieces
        }
        None => vec![Piece::text("a firing of a net around this one")],
    }
}

/// Where the net a refusal speaks of is, from the net asked, by name:
/// ` in net "Worker", a net inside net "Middle", which token 1 at place
/// "Dock" carries`, or ` in net "Desk", the subnet of place "Desk"`; nothing
/// for the net asked. By the ids ([`inside`]) where the names could not be
/// read, the way having gone from the tree before the refusal was made.
fn way_words(path: &[PathStep], names: Option<&CarrierNames>) -> String {
    own_words(&way_pieces(path, names))
}

/// [`way_words`] in pieces, each net it names by its id.
pub(crate) fn way_pieces(path: &[PathStep], names: Option<&CarrierNames>) -> Vec<Piece> {
    let Some(first) = path.first() else {
        return Vec::new();
    };
    let Some(names) = names else {
        return vec![Piece::ids(inside(path), " in a net inside this one")];
    };
    let mut pieces = vec![Piece::text(" in "), names.net_piece()];
    if let Some(carrier) = names.carrier_piece() {
        pieces.extend([Piece::text(", a net inside "), carrier]);
    }
    let place = &names.place;
    pieces.push(Piece::text(match first {
        PathStep::Token { token, .. } => {
            format!(", which token {token} at place {place:?} carries")
        }
        PathStep::Subnet { .. } => format!(", the subnet of place {place:?}"),
    }));
    pieces
}

/// The part of a [`FiringFailed`] message that says which inner net the
/// transition is in, or nothing for a transition of the net itself.
fn inside(path: &[PathStep]) -> String {
    let mut text = String::new();
    for (level, step) in path.iter().enumerate() {
        text.push_str(if level == 0 { " inside " } else { " / " });
        let _ = match step {
            PathStep::Token { place, token, net } => write!(text, "{place:?} #{token} {net:?}"),
            PathStep::Subnet { place } => write!(text, "{place:?}"),
        };
    }
    text
}

/// A transition function that panicked, as the failure its firing reports.
///
/// Panics are caught: the one place a transition function is called wraps
/// the call in [`catch_unwind`](std::panic::catch_unwind), and a placement
/// function composed after it is called within a catch of its own. The
/// panic becomes this error, and the firing fails and lands like one whose
/// transition function returned `Err`, so one panicking token does not
/// strand a transition in flight for good: of kind
/// [`FailureKind::TransitionFunction`](crate::FailureKind::TransitionFunction)
/// for the transition function's panic,
/// [`FailureKind::PlacementFunction`](crate::FailureKind::PlacementFunction)
/// for the placement function's.
///
/// A transition function is `Fn` and keeps no state between firings, so a
/// panic leaves none of the net's half changed inside it; what it holds
/// that is not the net's, a cache behind a lock say, is the author's to
/// reason about. The net's own state is not in question: nothing was
/// landed, and every token the firing took is back where it was.
///
/// Nothing can be caught under `panic = "abort"`, where the process dies at
/// the panic, as the profile asked.
///
/// `Clone`, `PartialEq` and `Eq`: it is its message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error("panicked: {message}")]
pub struct Panicked {
    /// The panic payload as text: the message a `panic!` carried, the
    /// words of a [`KeyRefused`] a call panicked with, or `"panic payload
    /// of unknown type"` for any other payload, which only
    /// [`panic_any`](std::panic::panic_any) can produce.
    pub message: String,
}

impl Panicked {
    /// Reads the message out of a caught payload.
    ///
    /// The two types `panic!` itself produces, in that order: a literal
    /// message is a `&'static str` and a formatted one a `String`. Anything
    /// else came from [`panic_any`](std::panic::panic_any) and has no text to
    /// read, so the type is not named either: `Any` cannot say what it is.
    pub(crate) fn from_payload(payload: Box<dyn Any + Send>) -> Panicked {
        Panicked::of_payload(&*payload)
    }

    /// [`from_payload`](Panicked::from_payload), the payload left with its
    /// owner.
    pub(crate) fn of_payload(payload: &(dyn Any + Send)) -> Panicked {
        let message = if let Some(message) = payload.downcast_ref::<&'static str>() {
            (*message).to_owned()
        } else if let Some(message) = payload.downcast_ref::<String>() {
            message.clone()
        } else if let Some(refused) = payload.downcast_ref::<KeyRefused>() {
            refused.to_string()
        } else {
            String::from("panic payload of unknown type")
        };
        Panicked { message }
    }
}

/// Whose real-time limit an [`BuildError::InvalidRealTimeLimit`] is, in
/// words.
fn limit_of(transition: &Option<String>) -> String {
    match transition {
        Some(name) => format!("transition {name:?}"),
        None => String::from("the net's default"),
    }
}

/// The message of a [`BuildError::DuplicateOutputPlace`]: two output arcs
/// into one place that both carry new tokens, or that both pass on
/// `passes_on`.
fn duplicate_output_words(
    transition: &str,
    place: &str,
    [first, second]: &[String; 2],
    passes_on: Option<&str>,
) -> String {
    match passes_on {
        None => format!(
            "transition {transition:?} has two output arcs to place {place:?} that carry new \
             tokens, {first:?} and {second:?}; of one transition into one place at most one \
             output arc carries new tokens. To put several tokens there, or none, declare a count \
             or a range on one arc"
        ),
        Some(arc) => format!(
            "transition {transition:?} has two output arcs to place {place:?} that pass on input \
             arc {arc:?}, {first:?} and {second:?}; of one transition into one place at most one \
             output arc passes on each input arc. Declare one arc that passes on {arc:?}"
        ),
    }
}

/// Names in quotes, the last joined by "and": `"a" and "b"`,
/// `"a", "b" and "c"`.
fn names_and(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => format!("{one:?}"),
        [first @ .., last] => {
            let first: Vec<String> = first.iter().map(|name| format!("{name:?}")).collect();
            format!("{} and {last:?}", first.join(", "))
        }
    }
}

/// The message of a [`BuildError::InvalidBatch`]: a bound of 0 or past the
/// most times a firing may be, the least first, or a least above the most.
fn batch_bounds_words(transition: &str, at_least: u64, at_most: Option<u64>) -> String {
    let largest = crate::transition::Batch::LARGEST;
    let bounds = [
        ("batch_at_least", Some(at_least)),
        ("batch_at_most", at_most),
    ];
    let refused = bounds.into_iter().filter_map(|(declares, bound)| {
        let range = match bound {
            Some(0) => "of 1 or more".to_owned(),
            Some(bound) if bound > largest => format!("of {largest} or less"),
            _ => return None,
        };
        Some(format!(
            "transition {transition:?} declares {declares}({}): a bound of a batch is a whole \
             number {range}",
            bound.unwrap_or_default()
        ))
    });
    let refused: Vec<String> = refused.collect();
    if !refused.is_empty() {
        return refused.join(ALSO);
    }
    match at_most {
        Some(most) => format!(
            "transition {transition:?} declares batch_at_least({at_least}) above \
             batch_at_most({most}): no batch firing can keep to both"
        ),
        None => format!("transition {transition:?} declares a batch from {at_least} to any"),
    }
}

#[cfg(test)]
mod tests {
    use super::{DeadlinePassed, TimedOut};
    use crate::{FiringId, TransitionId};
    use std::error::Error;
    use std::sync::Arc;
    use std::time::Duration;

    /// A failure that says `text`.
    /// A `NetError` stays under the 128 bytes past which clippy asks for a
    /// box in every function that returns one, a program's too.
    #[test]
    fn an_error_of_the_net_is_small() {
        assert!(size_of::<super::NetError>() <= 120);
        assert!(size_of::<super::BuildError>() <= 120);
        assert!(size_of::<Result<(), super::NetError>>() <= 120);
        #[cfg(feature = "serde")]
        assert!(size_of::<super::CommandError>() <= 120);
    }

    fn says(text: &str) -> Arc<dyn Error + Send + Sync> {
        Arc::new(std::io::Error::other(text.to_owned()))
    }

    /// A write refused to an abandoned function names the write, the net
    /// written to, the firing, its transition and why it was abandoned; a
    /// caller that names nets its own way names the net written to, and
    /// every other word stays.
    #[test]
    fn a_write_refused_to_an_abandoned_function_names_the_net_as_the_caller_does() {
        let refused = super::NetError::FiringAbandoned {
            firing: FiringId::new(3),
            transition: TransitionId::new(0),
            name: "Park".into(),
            kind: crate::FailureKind::DeadlinePassed,
            act: "remove a token from",
            place: crate::PlaceId::new(1),
            place_name: "Bay".into(),
            net: crate::NetId(7),
            net_name: "Garage".into(),
        };
        let words = |net: &str| {
            format!(
                "cannot remove a token from \"Bay\" of {net} from a transition function: firing 3 \
                 of transition \"Park\" passed its deadline and was abandoned, and a write by its \
                 transition function is refused, since what it writes was to land with its firing, \
                 which will not land"
            )
        };
        assert_eq!(refused.to_string(), words("net \"Garage\""));
        let garage = "net \"Garage\" (nested_id 7)";
        assert_eq!(
            refused.message_naming(Some((garage, garage)), None),
            words(garage)
        );
        assert_eq!(refused.message_naming(None, None), refused.to_string());
    }

    /// A transition waiting for a thread says the threads in use against
    /// the thread limit, the functions that use them, and when it may
    /// launch: once a call's share is given back, which no function's
    /// return does by itself. The system's refusal says so first.
    #[test]
    fn a_wait_for_a_thread_says_when_the_transition_may_launch() {
        let waiting = |refused| super::WaitingForThread {
            transition: TransitionId::new(0),
            name: "Plain".into(),
            limit: std::num::NonZeroUsize::MIN,
            in_use: std::collections::BTreeMap::from([
                (std::num::NonZeroU32::MIN, 1),
                (std::num::NonZeroU32::new(4).expect("not zero"), 2),
            ]),
            refused,
        };
        assert_eq!(
            waiting(false).to_string(),
            "transition \"Plain\" waits for a thread, since 3/2 of the thread limit of 1 is in \
             use, by functions running on threads: 1 on a thread of its own, 2 at 4 to a thread; \
             it may launch once a call's share is given back"
        );
        assert_eq!(
            waiting(true).to_string(),
            "transition \"Plain\" waits for a thread, since the system refused a thread while a \
             transition function in the net's tree runs on one, and 3/2 of the thread limit of 1 \
             is in use, by functions running on threads: 1 on a thread of its own, 2 at 4 to a \
             thread; it may launch once a call's share is given back"
        );
    }

    /// The threads in use are summed exactly: a whole number, a fraction in
    /// lowest terms, none, and past 128 bits share by share.
    #[test]
    fn the_threads_in_use_are_said_exactly() {
        let said = |pairs: &[(u32, u64)]| {
            super::threads_in_use_said(
                &pairs
                    .iter()
                    .map(|&(per_thread, count)| {
                        (
                            std::num::NonZeroU32::new(per_thread).expect("not zero"),
                            count,
                        )
                    })
                    .collect(),
            )
        };
        assert_eq!(said(&[(1, 2)]), "2");
        assert_eq!(said(&[(1, 1), (4, 2)]), "3/2");
        assert_eq!(said(&[(3, 2), (6, 2)]), "1");
        assert_eq!(said(&[(10, 5)]), "1/2");
        assert_eq!(said(&[]), "0");
        let primes = [
            4_294_967_143,
            4_294_967_161,
            4_294_967_189,
            4_294_967_197,
            4_294_967_231,
        ];
        assert_eq!(
            said(&primes.map(|prime| (prime, 1))),
            "1/4294967143 + 1/4294967161 + 1/4294967189 + 1/4294967197 + 1/4294967231"
        );
        assert_eq!(
            said(&[(1, 3), (4_294_967_143, 1), (4_294_967_161, 2)]),
            "55340228523161874516/18446742836758991023",
            "two large shares, past 64 bits and within 128"
        );
    }

    /// A limit error's source is what its function failed with, itself;
    /// two are equal where every field is and their sources say the same.
    #[test]
    fn a_limit_error_s_source_is_its_function_s_failure() {
        let timed_out = |failure: Option<Arc<dyn Error + Send + Sync>>| TimedOut {
            firing: FiringId::new(1),
            transition: TransitionId::new(0),
            name: "Dry".to_owned(),
            limit: Duration::from_secs(5),
            begun: true,
            abandoned: false,
            held_by: None,
            stopped: false,
            failure,
        };
        let cracked = timed_out(Some(says("cracked")));
        assert_eq!(
            cracked.to_string(),
            "firing 1 of transition \"Dry\" ran out of its real_time_limit of 5 s: it failed late"
        );
        assert_eq!(
            cracked.source().map(ToString::to_string).as_deref(),
            Some("cracked")
        );
        assert!(
            cracked
                .source()
                .and_then(|source| source.downcast_ref::<std::io::Error>())
                .is_some(),
            "the failure itself, not a wrapper"
        );
        assert_eq!(cracked, cracked.clone());
        assert_eq!(cracked, timed_out(Some(says("cracked"))));
        assert_ne!(cracked, timed_out(Some(says("chipped"))));
        assert_ne!(cracked, timed_out(None));
        let returned = timed_out(None);
        assert!(returned.source().is_none());
        assert!(
            returned
                .to_string()
                .ends_with(": it ended late, and its result is refused")
        );

        let passed = |failure| DeadlinePassed {
            firing: FiringId::new(1),
            transition: TransitionId::new(0),
            name: "Dry".to_owned(),
            deadline_at: crate::SystemTime::UNIX_EPOCH,
            begun: true,
            abandoned: false,
            between: false,
            at_launch: false,
            held_by: None,
            stopped: false,
            failure,
        };
        let cracked = passed(Some(says("cracked")));
        assert_eq!(
            cracked.source().map(ToString::to_string).as_deref(),
            Some("cracked")
        );
        assert_eq!(cracked, passed(Some(says("cracked"))));
        assert_ne!(cracked, passed(None));
    }

    /// A firing whose deadline passes between its tries ran no function
    /// then, and runs none again, as its words say; and it is not equal to
    /// one whose function had not begun.
    #[test]
    fn a_deadline_passed_between_tries_says_no_try_runs_again() {
        let passed = |between| DeadlinePassed {
            firing: FiringId::new(1),
            transition: TransitionId::new(0),
            name: "Dry".to_owned(),
            deadline_at: crate::SystemTime::UNIX_EPOCH,
            begun: false,
            abandoned: false,
            between,
            at_launch: false,
            held_by: None,
            stopped: false,
            failure: None,
        };
        assert!(
            passed(true)
                .to_string()
                .ends_with(": it was between tries, and its next try never runs"),
            "{}",
            passed(true)
        );
        assert!(
            passed(false)
                .to_string()
                .ends_with(": its transition function had not begun, and never runs"),
            "{}",
            passed(false)
        );
        assert_ne!(passed(true), passed(false));
    }

    /// A firing that had not landed by its deadline says so in the Python
    /// library's words; one whose deadline the clock read at its launch
    /// says its function never started, and it is not equal to one whose
    /// function had not begun when its deadline passed later.
    #[test]
    fn a_deadline_at_the_launch_says_its_function_never_started() {
        let passed = |at_launch| DeadlinePassed {
            firing: FiringId::new(1),
            transition: TransitionId::new(0),
            name: "Dry".to_owned(),
            deadline_at: crate::SystemTime::UNIX_EPOCH,
            begun: false,
            abandoned: false,
            between: false,
            at_launch,
            held_by: None,
            stopped: false,
            failure: None,
        };
        assert_eq!(
            passed(true).to_string(),
            "firing 1 of transition \"Dry\" had not landed by its net-time deadline, \
             1970-01-01T00:00:00.000Z: its deadline was its launch, so its transition function \
             never started"
        );
        assert_eq!(
            passed(false).to_string(),
            "firing 1 of transition \"Dry\" had not landed by its net-time deadline, \
             1970-01-01T00:00:00.000Z: its transition function had not begun, and never runs"
        );
        assert_ne!(passed(true), passed(false));
    }

    /// A launch refused for an abandoned function says why each it names
    /// was abandoned.
    #[test]
    fn a_function_still_running_says_why_it_was_abandoned() {
        use super::FunctionStillRunning;
        use crate::event::FailureKind;
        let still = |firing, name: &str, kind| FunctionStillRunning {
            firing: FiringId::new(firing),
            transition: TransitionId::new(0),
            name: name.to_owned(),
            path: Vec::new(),
            around: false,
            names: None,
            also: Vec::new(),
            kind,
        };
        for (kind, why) in [
            (FailureKind::TimedOut, "ran out of time"),
            (FailureKind::DeadlinePassed, "passed its deadline"),
            (FailureKind::Cancelled, "was cancelled"),
        ] {
            assert_eq!(
                still(1, "Dry", kind).to_string(),
                format!(
                    "the function of firing 1 of transition \
                     \"Dry\" has not returned, and neither its net, the nets around it nor the nets inside them launch anything until it returns: it was abandoned when its firing {why}"
                )
            );
        }
        let mut first = still(1, "Dry", FailureKind::TimedOut);
        first.also = vec![
            FunctionStillRunning {
                around: true,
                ..still(2, "Glaze", FailureKind::DeadlinePassed)
            },
            still(3, "Fire", FailureKind::Cancelled),
        ];
        assert_eq!(
            first.to_string(),
            "these functions have not returned, and neither their nets, the nets around them nor the nets inside them launch anything until they return: the function of \
             firing 1 of transition \"Dry\", abandoned when its firing ran out of time; the \
             function of firing 2 of transition \"Glaze\" (outside this net and the nets inside \
             it), abandoned when its firing passed its deadline; the function of firing 3 of \
             transition \"Fire\", abandoned when its firing was cancelled"
        );
    }

    /// A transition's name is written in double quotes, as every message
    /// writes a name, in every message that names a firing of it or its
    /// firing to come: a limit's, a deadline's or a wait's that fails, an
    /// abandoned function's, a wait that would block, and what is due
    /// first. A name that holds a single quote is written as it is, and one
    /// that holds a double quote escapes it, so neither reads as the end.
    #[test]
    fn a_transitions_name_is_written_in_double_quotes_in_every_message() {
        use super::{
            DeadlineFailed, DueFirst, FunctionStillRunning, WaitFailed, WaitWouldBlock, firing_of,
        };
        use crate::clock::DueKind;
        use crate::event::FailureKind;
        for (name, quoted) in [
            ("Dry", "\"Dry\""),
            ("Bob's kiln", "\"Bob's kiln\""),
            ("the \"big\" kiln", "\"the \\\"big\\\" kiln\""),
        ] {
            let named = format!("firing 2 of transition {quoted}");
            assert_eq!(firing_of(FiringId::new(2), name), named);
            let timed_out = TimedOut {
                firing: FiringId::new(2),
                transition: TransitionId::new(0),
                name: name.to_owned(),
                limit: std::time::Duration::from_secs(5),
                begun: true,
                abandoned: true,
                held_by: None,
                stopped: false,
                failure: None,
            };
            let passed = |at_launch| DeadlinePassed {
                firing: FiringId::new(2),
                transition: TransitionId::new(0),
                name: name.to_owned(),
                deadline_at: crate::SystemTime::UNIX_EPOCH,
                begun: false,
                abandoned: false,
                between: false,
                at_launch,
                held_by: None,
                stopped: false,
                failure: None,
            };
            let abandoned = FunctionStillRunning {
                firing: FiringId::new(2),
                transition: TransitionId::new(0),
                name: name.to_owned(),
                path: Vec::new(),
                around: false,
                names: None,
                also: Vec::new(),
                kind: FailureKind::TimedOut,
            };
            let deadline_failed = DeadlineFailed {
                firing: FiringId::new(2),
                transition: TransitionId::new(0),
                name: name.to_owned(),
                panic: None,
            };
            let wait_failed = WaitFailed {
                firing: FiringId::new(2),
                transition: TransitionId::new(0),
                name: name.to_owned(),
                panic: None,
            };
            let would_block = |firing| WaitWouldBlock {
                firing,
                transition: TransitionId::new(0),
                name: name.to_owned(),
                path: Vec::new(),
                names: None,
            };
            let due = |kind| DueFirst {
                net: crate::ids::NetId(0),
                transition: TransitionId::new(0),
                due: crate::SystemTime::UNIX_EPOCH,
                also: Box::default(),
                name: name.into(),
                path: Vec::new(),
                reached: false,
                kind,
                names: None,
            };
            for (said, starts) in [
                (timed_out.to_string(), named.clone()),
                (passed(false).to_string(), named.clone()),
                (passed(true).to_string(), named.clone()),
                (abandoned.to_string(), format!("the function of {named}")),
                (
                    deadline_failed.to_string(),
                    format!("the net_time_deadline of {named}"),
                ),
                (
                    wait_failed.to_string(),
                    format!("the wait_between_tries of {named}"),
                ),
                (
                    would_block(Some(FiringId::new(2))).to_string(),
                    format!("a wait for {named}"),
                ),
                (
                    would_block(None).to_string(),
                    format!("a wait for a firing of transition {quoted}"),
                ),
                (
                    due(DueKind::Deadline(FiringId::new(2))).to_string(),
                    format!("the clock stands still, and {named}"),
                ),
                (
                    due(DueKind::Try(FiringId::new(2))).to_string(),
                    format!("the clock stands still, and the next try of {named}"),
                ),
                (
                    due(DueKind::Fire).to_string(),
                    format!("the clock stands still, and transition {quoted} is due to fire"),
                ),
            ] {
                assert!(said.starts_with(&starts), "{said}");
            }
        }
    }

    /// Every refusal a transition function's write may meet, copied for its
    /// firing to keep, says what the one it is answered says.
    #[test]
    fn a_refusal_kept_for_a_firing_is_a_copy_of_the_one_answered() {
        use super::CarrierNames;
        use crate::event::FailureKind;
        use crate::ids::{FiringId, NetId, PlaceId, TokenId, TransitionId};
        use crate::{EncapsulatedRefusal, KeyFault, KeyRefused, NetError, PathStep};
        let (place, token) = (PlaceId(1), TokenId(2));
        let (transition, firing) = (TransitionId::new(3), FiringId::new(4));
        let net = NetId(5);
        let text = || "a \"name\"".to_owned();
        let step = || PathStep::Subnet { place };
        let names = || {
            Box::new(CarrierNames {
                place: text(),
                net: "bay".into(),
                carrier: Some("dock".into()),
                ids: (net, Some(net)),
                carried: None,
            })
        };
        for refusal in [
            NetError::NoSuchPlace { place },
            NetError::NoSuchToken {
                place,
                name: text(),
                token,
                also: Box::default(),
            },
            NetError::RemovedAlready {
                place,
                name: text(),
                token,
                also: Box::default(),
            },
            NetError::InFlight {
                transition,
                name: text(),
                firing,
                path: vec![step()],
                reserved: true,
                between_tries: true,
                names: Some(names()),
                also: Box::default(),
            },
            NetError::EncapsulatedNet {
                net: text(),
                place: Some(text()),
                act: "put a token into",
                why: EncapsulatedRefusal::Around { net: text() },
                also: Box::default(),
            },
            NetError::PlaceFull {
                place,
                name: text(),
                capacity: 6,
                held: 5,
                present: 4,
                adding: 3,
                also: Box::default(),
            },
            NetError::ReachWithoutMost {
                arriving: Some(text()),
                transition: text(),
                arc: "arc".into(),
                reached: "place".into(),
                capacity: 7,
                also: Box::default(),
            },
            NetError::ReachesAnAmount {
                arriving: "place".into(),
                net: "net".into(),
                transition: text(),
                arc: "arc".into(),
                reached: "place".into(),
                also: Box::default(),
            },
            NetError::NetsShareName {
                place: text(),
                name: "bay".into(),
                also: Box::default(),
            },
            NetError::BeyondReach {
                net: text(),
                place: "seats".into(),
                transition: "board".into(),
                arc: "bus".into(),
                most: 2,
                put: 3,
                also: Box::default(),
            },
            NetError::RemovalBeyondReach {
                net: text(),
                place: "seats".into(),
                transition: "board".into(),
                arc: "bus".into(),
                most: 2,
                removed: 3,
                also: Box::default(),
            },
            NetError::BeingRead {
                place,
                name: "Shelf".into(),
                token,
                act: "remove",
                reader: Some((transition, "Look".into())),
                firing: Some(firing),
                abandoned: Some(FailureKind::TimedOut),
                loan: false,
                between_tries: false,
                path: Box::new([step()]),
                names: Some(names()),
                also: Box::default(),
            },
            NetError::FiringAbandoned {
                firing,
                transition,
                name: "Board".into(),
                kind: FailureKind::Cancelled,
                act: "put a token into",
                place,
                place_name: "Seats".into(),
                net,
                net_name: "Bus".into(),
            },
            NetError::from(KeyRefused::new(
                net,
                place,
                text(),
                "size",
                KeyFault::Panicked("no scales".into()),
                Some(token),
            )),
        ] {
            assert_eq!(format!("{:?}", refusal.copied()), format!("{refusal:?}"));
        }
    }
}
