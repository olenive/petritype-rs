//! Error types. All are `#[non_exhaustive]`: match with a `_` arm.

use std::any::Any;

use std::fmt::Write as _;

use crate::firing::Completed;
use crate::ids::{FiringId, NetId, PlaceId, TokenId, TransitionId};
use crate::keys::{KeyKind, KeyValue};

/// A net that cannot be built, returned by
/// [`NetBuilder::build`](crate::NetBuilder::build).
///
/// Build errors are wiring mistakes that the type system cannot catch. They
/// are found once, before the net runs.
///
/// `Clone`, `PartialEq` and `Eq` (since 0.4.0), so a test compares one with
/// `assert_eq!` and a caller keeps a copy of one it reports.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum BuildError {
    /// Two places were given the same name. Names identify places to a reader
    /// and to [`Net::place_named`](crate::Net::place_named), so they must be
    /// unique.
    #[error("duplicate place name: {name:?}")]
    DuplicatePlaceName {
        /// The name used more than once.
        name: String,
    },
    /// Two transitions were given the same name, which
    /// [`Net::transition_named`](crate::Net::transition_named) and every
    /// diagram would then be unable to tell apart.
    #[error("duplicate transition name: {name:?}")]
    DuplicateTransitionName {
        /// The name used more than once.
        name: String,
    },
    /// One transition reads one place through two or more input arcs, and
    /// one of them is of a kind that cannot share its place (since 0.4.0;
    /// until then any two arcs on one place were refused, as
    /// `DuplicateInputPlace`).
    ///
    /// Several arcs of one transition may read one place when each takes
    /// tokens of its own: [`TakeArc`](crate::TakeArc)s, with or without a
    /// filter or a [count](crate::TakeArc::count). An
    /// [`InhibitorArc`](crate::InhibitorArc) takes nothing and may stand
    /// beside any arc. Every other arc is refused beside another arc on its
    /// place:
    /// a read or a survey arc lends the body tokens where they lie, and a
    /// [`ResetArc`](crate::ResetArc) takes every token, each a token that
    /// another arc of the same firing may take. Take two tokens through two
    /// take arcs, every token through one reset arc, or split the work between
    /// two transitions. Reported for the first place in arc order that a
    /// second arc reads, with the first kind there that cannot share.
    #[error(
        "transition {transition:?} reads place {place:?} through a {} and another input arc; \
         only TakeArcs share a place, each taking tokens of its own, and InhibitorArcs, \
         which take none",
        .kind.written()
    )]
    ArcCannotSharePlace {
        /// The transition whose arcs they are.
        transition: String,
        /// The place read through more than one arc.
        place: String,
        /// The kind of the first arc on the place that cannot share it.
        kind: crate::arc::ArcKind,
    },
    /// Two output arcs of one transition go to one place (since 0.4.0;
    /// until then the net built, and a positional body filled both slots
    /// into the place).
    ///
    /// An output arc is one element of what the body returns, and an element
    /// already carries any number of tokens: return a `Vec<T>` (or an
    /// `Option<T>`) for one output arc to put several tokens, or none, into
    /// one place. Reported for the first transition, and the first place in
    /// output order, that two arcs name.
    #[error(
        "transition {transition:?} has two output arcs to place {place:?}; a transition has at \
         most one output arc to a place. To put two tokens there, return them as a Vec in one \
         slot"
    )]
    DuplicateOutputPlace {
        /// The transition whose output arcs they are.
        transition: String,
        /// The place two of them go to.
        place: String,
    },
    /// A transition whose body [routes](crate::RoutedOutput) its outputs by
    /// type may emit a payload of a type none of its output places holds.
    ///
    /// Either an output place is missing from the declaration, or the body
    /// returns a payload the net has nowhere to put. A positional body,
    /// where the position rather than the type picks the place, has no such
    /// question to answer.
    #[error("transition {transition:?} routes {type_name} to no output place")]
    UnroutableOutput {
        /// The transition whose body it is.
        transition: String,
        /// The payload type with nowhere to go.
        type_name: &'static str,
    },
    /// Two of a transition's output places hold the same type, so that type
    /// no longer picks one of them.
    ///
    /// Routing by type is only unambiguous while the types are distinct.
    /// Return a tuple instead, where order picks the place, or give one of
    /// the two places a newtype of its own so that the types differ again.
    #[error("transition {transition:?} has more than one output place of type {type_name}")]
    AmbiguousOutput {
        /// The transition whose output places they are.
        transition: String,
        /// The payload type with more than one destination.
        type_name: &'static str,
    },
    /// A transition declares an output place that no payload type of its
    /// routed body can reach.
    ///
    /// The declaration is what a diagram draws, so an arc no token can
    /// travel is a lie about the net. Drop the output place, or return a
    /// value that can reach it.
    #[error("transition {transition:?} can route nothing to output place {place:?}")]
    UnreachableOutput {
        /// The transition whose output place it is.
        transition: String,
        /// The place nothing can reach.
        place: String,
    },
    /// An arc names ports it reaches
    /// ([`reaching`](crate::TakeArc::reaching)) on a place whose tokens
    /// carry no nets, so there is nothing for it to
    /// reach (since 2026-11-23). Declare the place with
    /// [`place_nested`](crate::NetBuilder::place_nested), or drop the
    /// names.
    #[error(
        "transition {transition:?} names ports it reaches through place {place:?}, whose \
         tokens carry no nets"
    )]
    ReachIntoNoNets {
        /// The transition whose arc it is.
        transition: String,
        /// The place it reads.
        place: String,
    },
    /// An arc that does not take names ports it
    /// [reaches](crate::TakeArc::reaching) (since 2026-12-05): only a body
    /// that took a token writes into the net it carries, and one that reads
    /// it only reads the net. The typed API refuses this when it compiles,
    /// since only [`TakeArc`](crate::TakeArc) and
    /// [`ResetArc`](crate::ResetArc) have `reaching`; this is the check
    /// behind that. Take the token with the reach, and pass it on to its
    /// place to leave it where it stands.
    #[error(
        "transition {transition:?} names ports that its arc {arc:?} on place {place:?} \
         reaches, and only an arc that takes reaches into a token's net"
    )]
    ReachOnArcThatDoesNotTake {
        /// The transition whose arc it is.
        transition: String,
        /// The arc's name.
        arc: String,
        /// The place it reads.
        place: String,
    },
    /// An arc names a port it reaches by the empty string, which no place
    /// is called.
    #[error(
        "transition {transition:?} names a port it reaches through place {place:?} by \
             the empty string"
    )]
    EmptyReachName {
        /// The transition whose arc it is.
        transition: String,
        /// The place it reads.
        place: String,
    },
    /// A name was given as the empty string, which no name may be (since
    /// 2026-11-28): a name has at least one character, any character, a
    /// space included. Reported, before every other check but a port's, for
    /// the first such name in this order: the places and subnet places, the
    /// keys of each place, the transitions, the groups, the controls, the
    /// parameters and the templates registered for the net's
    /// tokens. A port's name is its subnet's place's, already refused there.
    ///
    /// Two names keep `""`, each with a meaning: the name
    /// [`Nested::nets`](crate::Nested::nets) gives a bare [`Net`](crate::Net)
    /// carried as a token, which is its own unnamed inner net, and a
    /// reach's port names, which [`EmptyReachName`](BuildError::EmptyReachName)
    /// refuses as before.
    #[error("{what} is named by the empty string: a name has at least one character")]
    EmptyName {
        /// What was named.
        what: Named,
    },
    /// Two input arcs of one transition have one name, or two output arcs
    /// (since 2026-12-02). An arc is known by its transition, its direction
    /// and its name, so a name is unique among a transition's inputs and
    /// among its outputs; an input and an output may share one. Reported
    /// for the first transition, inputs before outputs, and the first name
    /// in arc order that an arc after it repeats.
    #[error("transition {transition:?} has two {direction} arcs named {name:?}")]
    DuplicateArcName {
        /// The transition whose arcs they are.
        transition: String,
        /// `"input"` or `"output"`.
        direction: &'static str,
        /// The name used more than once.
        name: String,
    },
    /// An input arc declares a count it cannot have (since 2026-12-02): 0
    /// or 1 on a take or a read arc, whose count is 1 when none is written
    /// and is written only above that ([`TakeArc::count`](crate::TakeArc::count),
    /// [`ReadArc::count`](crate::ReadArc::count)), or 0 on an
    /// [`InhibitorArc`](crate::InhibitorArc), which no place could ever
    /// hold fewer tokens than. Reported for the first such arc in
    /// transition order and then arc order.
    #[error("arc {arc:?} of transition {transition:?} has a count of {count}: {why}")]
    InvalidCount {
        /// The transition whose arc it is.
        transition: String,
        /// The arc's name.
        arc: String,
        /// The count declared.
        count: u32,
        /// Why it is refused, in words: "one token needs no count".
        why: &'static str,
    },
    /// A real-time limit that is no limit (since 2026-12-06): zero, which
    /// no firing could keep to, or a duration the clock cannot count to
    /// from now, which would never end a firing
    /// ([`TransitionBuilder::real_time_limit`](crate::TransitionBuilder::real_time_limit),
    /// [`NetBuilder::real_time_limit`](crate::NetBuilder::real_time_limit)).
    #[error("{} has a real-time limit of {limit:?}: a limit is more than zero, and finite", limit_of(.transition))]
    InvalidRealTimeLimit {
        /// The transition whose own limit it is, or `None` for the net's
        /// default.
        transition: Option<String>,
        /// The limit given.
        limit: std::time::Duration,
    },
    /// A transition that reads external state and asks to be asked again
    /// after an interval of zero, or one the clock cannot count to
    /// ([`ExternalState::recheck_every`](crate::ExternalState::recheck_every)).
    #[error(
        "transition {transition:?} asks to be rechecked every {interval:?}: an interval is more \
         than zero, and finite"
    )]
    InvalidRecheckInterval {
        /// The transition.
        transition: String,
        /// The interval given.
        interval: std::time::Duration,
    },
    /// An auto-concurrency of 0 (since 2026-12-07), which would never let
    /// the transition fire
    /// ([`TransitionBuilder::auto_concurrency`](crate::TransitionBuilder::auto_concurrency)).
    /// Reported for the first such transition in declaration order.
    #[error(
        "transition {transition:?} has an auto-concurrency of 0: at least one firing must be \
         allowed in flight"
    )]
    InvalidAutoConcurrency {
        /// The transition.
        transition: String,
    },
    /// A `per_thread` of 0 (since 2026-12-07), which would give one body
    /// more than every thread a run has
    /// ([`TransitionBuilder::per_thread`](crate::TransitionBuilder::per_thread)).
    /// Reported for the first such transition in declaration order.
    #[error(
        "transition {transition:?} has a per_thread of 0: at least one of its bodies must share a \
         thread"
    )]
    InvalidPerThread {
        /// The transition.
        transition: String,
    },
    /// A `per_thread` other than 1 on an inline transition (since
    /// 2026-12-07): an inline body runs on the thread that runs its firing,
    /// uses none of a run's threads, and so shares none
    /// ([`TransitionBuilder::per_thread`](crate::TransitionBuilder::per_thread),
    /// [`TransitionBuilder::inline`](crate::TransitionBuilder::inline)).
    /// Reported for the first such transition in declaration order.
    #[error(
        "transition {transition:?} is inline and declares {per_thread} per thread: an inline \
         body uses none of a run's threads, so it shares none; leave per_thread at 1"
    )]
    PerThreadInline {
        /// The transition.
        transition: String,
        /// The `per_thread` it declared.
        per_thread: u32,
    },
    /// A declared priority that is not a finite number, `NaN` or an
    /// infinity (since 2026-12-07,
    /// [`Priority::number`](crate::priority::Priority::number)). Reported
    /// for the first such transition in declaration order.
    #[error(
        "transition {transition:?} has a priority that is not a finite number: a priority is a \
         finite number, or a function that answers one"
    )]
    InvalidPriority {
        /// The transition.
        transition: String,
    },
    /// A transition's priority function asks what cannot be asked of its
    /// arcs and the net's parameters (since 2026-12-07): see
    /// [`FunctionRefusal`], which says what. Reported for the first such
    /// transition, after its guard.
    #[error("the priority of transition {transition:?}: {refusal}")]
    PriorityRefused {
        /// The transition.
        transition: String,
        /// What is refused, boxed to keep every `Result` with a
        /// `BuildError` small.
        refusal: Box<FunctionRefusal>,
    },
    /// The net's selector asks for what the net's parameters cannot hand it
    /// (since 2026-12-07): see [`FunctionRefusal`], which says what.
    #[error("the selector: {refusal}")]
    SelectorRefused {
        /// What is refused, boxed to keep every `Result` with a
        /// `BuildError` small.
        refusal: Box<FunctionRefusal>,
    },
    /// An input arc's filter asks what cannot be asked of its place (since
    /// 2026-12-02): see
    /// [`FilterRefusal`], which says what. Reported for the first such arc
    /// in transition order and then arc order.
    #[error("arc {arc:?} of transition {transition:?}: {refusal}")]
    FilterRefused {
        /// The transition whose arc it is.
        transition: String,
        /// The arc's name.
        arc: String,
        /// What is refused, boxed to keep every `Result` with a
        /// `BuildError` small.
        refusal: Box<FilterRefusal>,
    },
    /// A transition's guard asks what cannot be asked of its arcs (since
    /// 2026-12-03): see [`GuardRefusal`], which says what. Reported for the
    /// first such transition, after its arcs.
    #[error("the guard of transition {transition:?}: {refusal}")]
    GuardRefused {
        /// The transition.
        transition: String,
        /// What is refused, boxed to keep every `Result` with a
        /// `BuildError` small.
        refusal: Box<GuardRefusal>,
    },
    /// A token [seeded](crate::NetBuilder::seed) in a place has a key its
    /// place refuses (since 2026-12-02): a number with a fraction that is
    /// not finite, or a key function that panics (since 2026-12-04). See
    /// [`KeyRefused`].
    #[error("{}", key_refused_sentence(.place, .key, .why))]
    SeedKeyRefused {
        /// The place.
        place: String,
        /// The key.
        key: String,
        /// Why the place refuses it.
        why: KeyFault,
    },
    /// A control no widget can show. Never returned by
    /// [`build`](crate::NetBuilder::build), since a
    /// [`Control`](crate::control::Control) is checked as it is made: it is
    /// here so that a function that builds a net, and returns a
    /// `BuildError`, can make its controls with `?`.
    #[error(transparent)]
    Control(#[from] ControlError),
    /// A place that holds no nets was given a
    /// [`stepping`](crate::NetBuilder::stepping) rule.
    ///
    /// The rule says how the nets in a place take their turns beside the
    /// net around them ([`Stepping`](crate::Stepping)), and an ordinary
    /// place has none, so the rule would say nothing. Nor does a port of a
    /// subnet place ([`port_of`](crate::NetBuilder::port_of)): the nets its
    /// tokens carry are the subnet's to step, under the rule the subnet's
    /// definition gives the port. Declare the place with
    /// [`place_nested`](crate::NetBuilder::place_nested), give the rule to a
    /// [`subnet_place`](crate::NetBuilder::subnet_place), or drop it.
    /// Reported for the first such place given one.
    #[error("place {place:?} is given a stepping rule but holds no nets")]
    NotNested {
        /// The place that was given the rule.
        place: String,
    },
    /// A place declares two keys of one name with
    /// [`key`](crate::NetBuilder::key).
    ///
    /// A token has one value per key, and a filter asks for a key by name,
    /// so two keys of one name would make a filter ambiguous. Rename one, or
    /// drop it. Reported for the first name declared again; the first key
    /// of that name is the one kept until then.
    #[error("place {place:?} declares the key {name:?} more than once")]
    DuplicateKeyName {
        /// The place the keys were declared on.
        place: String,
        /// The name given more than once.
        name: String,
    },
    /// A transition asks for a parameter by a name
    /// ([`Param::<T>::named`](crate::Param::named)) that the net was not
    /// given with [`NetBuilder::param`](crate::NetBuilder::param).
    ///
    /// A parameter is not a place: there is no empty state for one to be in,
    /// and a body is handed a clone of the value whenever it fires. So the
    /// value has to exist before the net does, and a net that cannot supply
    /// one is refused rather than left to fail at its first firing. The
    /// reverse, a parameter no transition asks for, is fine: it is a value
    /// the net carries, for a guard, a filter or a reader.
    ///
    /// Reported for the first transition in declaration order that asks for
    /// one, and within it for the first such input in the order the inputs
    /// were written.
    #[error(
        "transition {transition:?} asks for a parameter named {name:?}, which the net does not have"
    )]
    MissingParam {
        /// The transition that asked for it.
        transition: String,
        /// The name it asked for.
        name: String,
    },
    /// A transition asks for a parameter by a name the net has, at another
    /// type than the parameter's (since 2026-12-02, when parameters came to
    /// be found by name). Reported as [`MissingParam`](BuildError::MissingParam) is.
    #[error(
        "transition {transition:?} asks for parameter {name:?} as {asked}, but it is of type \
         {has}"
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
    },
    /// Two parameters were given one name, with
    /// [`param`](crate::NetBuilder::param) or `serializable_param`.
    ///
    /// The name is how a transition, a filter and a command pick a
    /// parameter out, as a place's name is how they pick a place.
    #[error("duplicate parameter name: {name:?}")]
    DuplicateParamName {
        /// The name used more than once.
        name: String,
    },
    /// Two different designer's filters are given one name in one net
    /// (since 2026-12-02): a filter of one token and one over all, two of
    /// other types of token, or two functions. The name is all the wire and
    /// a drawing show of a designer's filter, so one name stands for one
    /// function; one `Filter` used on several arcs is one function. Two
    /// calls of [`Filter::function`](crate::Filter::function) with one
    /// closure expression, or one function by name, are one function, what
    /// they capture aside.
    /// Since 2026-12-03 a guard's name too: one name stands for one
    /// function in a net, guards and filters together, and two guards of
    /// one function that ask for different names are two.
    #[error("two different functions are named {name:?}")]
    DuplicateFunctionName {
        /// The name given to more than one function.
        name: String,
    },
    /// A designer's filter or guard takes the name of a standard function
    /// (`equal` and the other comparisons, `one_of`, `all_of`, `absent`,
    /// `present`, `same_key`), which a reader would take for that function
    /// (since 2026-12-03).
    #[error("a designer's function is named {name:?}, as a standard function is")]
    StandardFunctionName {
        /// The name.
        name: String,
    },
    /// An input arc is named as one of the net's parameters is (since
    /// 2026-12-02): an input's name and a parameter's are both names a
    /// transition's definition lists its inputs by, as Python's body
    /// arguments are. Rename the arc or the parameter.
    #[error(
        "transition {transition:?} has an input arc named {name:?}, as a parameter of the net is"
    )]
    InputNamedAsParam {
        /// The transition whose arc it is.
        transition: String,
        /// The name the arc and the parameter share.
        name: String,
    },
    /// A transition consumes nothing, in a net built with
    /// [`assert_no_source_transitions`](crate::NetBuilder::assert_no_source_transitions).
    ///
    /// Such a *source* transition takes no token out of any place when it
    /// fires, so having fired changes nothing about whether it can fire
    /// again, and the net never quiesces. Non-consuming arcs do not count,
    /// since the read and survey arcs leave their places as
    /// they found them, and a [`Param<T>`](crate::Param) is not a place at all; nor
    /// does a [`ResetArc`](crate::ResetArc) with no least, which takes
    /// every token there is, possibly none, and so does not hold the
    /// transition back on an empty place. Give it a
    /// [`TakeArc`](crate::TakeArc), or a reset arc
    /// [`at_least(1)`](crate::ResetArc::at_least), or drop the assertion:
    /// generators and transitions fed from outside the net are deliberate
    /// sources, and are bounded while the net runs instead.
    #[error("transition {transition:?} consumes nothing, so it could fire forever")]
    SourceTransition {
        /// The offending transition: the first one, in declaration order.
        transition: String,
    },
    /// The net's token flow has a cycle, in a net built with
    /// [`assert_acyclic`](crate::NetBuilder::assert_acyclic).
    ///
    /// Tokens can go round it for ever, so the net has no finish line the
    /// marking is working towards. Break the loop, or drop the assertion: a
    /// net that legitimately runs for ever is bounded while it runs instead.
    #[error("the net's token flow has a cycle: {}", path.join(" -> "))]
    Cycle {
        /// The nodes of the cycle by name, from the node the walk closed on
        /// round to itself: the first and the last name are the same one,
        /// and places and transitions alternate in between, but where the
        /// cycle goes through a subnet place from one of its ports to
        /// another (since 2026-11-28): the two ports are named by their
        /// subnet place and their own names, `S/In` and `S/Out`, with
        /// `(inside subnet place "S")` between them.
        path: Vec<String>,
    },
    /// Two controls were given the same name, which
    /// [`Net::press`](crate::Net::press) would then be unable to tell
    /// apart.
    #[error("duplicate control name: {name:?}")]
    DuplicateControlName {
        /// The name used more than once.
        name: String,
    },
    /// Two [groups](crate::NetBuilder::group) were given the same name. A
    /// group is known to a reader, and to
    /// [`PlaceInfo::group`](crate::PlaceInfo::group), by its name alone, so
    /// names are unique among a net's groups.
    #[error("duplicate group name: {name:?}")]
    DuplicateGroupName {
        /// The name used more than once.
        name: String,
    },
    /// A place was put in a second group with
    /// [`in_group`](crate::NetBuilder::in_group). A node is in one group or
    /// in none, so that a drawing has one frame to draw it in. Reported for
    /// the first such node, places and transitions alike, in the order
    /// they were put in groups.
    #[error("place {place:?} is put in group {second:?}, but it is in group {first:?} already")]
    PlaceInTwoGroups {
        /// The place.
        place: String,
        /// The group it was put in first, which it stays in until then.
        first: String,
        /// The group it was put in after that.
        second: String,
    },
    /// A transition was put in a second group with
    /// [`TransitionBuilder::group`](crate::TransitionBuilder::group), as
    /// [`PlaceInTwoGroups`](BuildError::PlaceInTwoGroups) for a place.
    #[error(
        "transition {transition:?} is put in group {second:?}, but it is in group {first:?} \
         already"
    )]
    TransitionInTwoGroups {
        /// The transition.
        transition: String,
        /// The group it was put in first, which it stays in until then.
        first: String,
        /// The group it was put in after that.
        second: String,
    },
    /// A port of one of the net's subnet places, the handle
    /// [`port_of`](crate::NetBuilder::port_of) gave out, was put in a group
    /// with [`in_group`](crate::NetBuilder::in_group). A port is drawn in
    /// its subnet place's box and goes where the box goes: put the subnet
    /// place in the group instead. Inside the subnet, the port is an
    /// ordinary place of the subnet's, and may be in one of its groups.
    #[error(
        "place {place:?} is a port of subnet place {subnet:?}, so it cannot be put in group \
         {group:?}: it is drawn in its subnet place's box"
    )]
    PortInGroup {
        /// The port.
        place: String,
        /// The subnet place it belongs to.
        subnet: String,
        /// The group it was put in.
        group: String,
    },
    /// [`port_of`](crate::NetBuilder::port_of) named a port the subnet does
    /// not have: no place of that name, or one its definition did not mark
    /// with [`port`](crate::NetBuilder::port). Only ports can be reached
    /// from outside. Reported, as every port problem is, before anything
    /// else the build checks.
    #[error("subnet place {subnet:?} has no port {port:?}")]
    NoSuchPort {
        /// The subnet place asked.
        subnet: String,
        /// The port name that matched no port.
        port: String,
    },
    /// [`port_of`](crate::NetBuilder::port_of) asked for a port as one type
    /// and the port holds another. The handle's type is what the outer
    /// net's arcs are checked against, so it has to be the port's.
    #[error("port {port:?} of subnet place {subnet:?} holds {expected}, not {found}")]
    PortTypeMismatch {
        /// The subnet place asked.
        subnet: String,
        /// The port.
        port: String,
        /// The type the port holds.
        expected: &'static str,
        /// The type it was asked for as.
        found: &'static str,
    },
    /// [`port`](crate::NetBuilder::port) was given a port of one of this
    /// net's own subnet places. A port is a place of the net that marks it,
    /// an ordinary place or one whose tokens carry nets, so that no arc
    /// crosses two borders: a net around this one reaches a subnet's port
    /// through a port of this net and a transition of this net between the
    /// two.
    #[error("place {place:?} is a port of subnet place {subnet:?}, so it cannot be a port here")]
    PortIsSubnetPlace {
        /// The port that was marked.
        place: String,
        /// The subnet place it belongs to.
        subnet: String,
    },
    /// A port of one of the net's subnet places, the handle
    /// [`port_of`](crate::NetBuilder::port_of) gave out, was given an option
    /// that says what the place is: a [`key`](crate::NetBuilder::key),
    /// a [`style`](crate::NetBuilder::style) or
    /// [`styled`](crate::NetBuilder::styled), a
    /// [`place_style`](crate::NetBuilder::place_style), or `serializable`
    /// (with the `serde` feature) (since 0.4.0; until then each of those
    /// calls panicked). What a port is, beyond its tokens, is said by its
    /// subnet's definition, where the port is an ordinary place: give it the
    /// option there. Reported, as every port problem is, before anything
    /// else the build checks.
    #[error(
        "place {place:?} is a port of subnet place {subnet:?}, so `{method}` is not called on it \
         here: what a port is, beyond its tokens, is declared in its subnet's definition"
    )]
    PortOption {
        /// The method called: `"key"`, `"style"`, `"styled"`,
        /// `"place_style"` or `"serializable"`.
        method: &'static str,
        /// The port.
        place: String,
        /// The subnet place it belongs to.
        subnet: String,
    },
    /// A transition has an arc on a subnet place, which holds no tokens of
    /// its own. Only the subnet's ports are reached from outside. The typed
    /// API already refuses this when it compiles, since a
    /// [`SubnetRef`](crate::SubnetRef) is no [`PlaceRef`](crate::PlaceRef);
    /// this is the check behind that.
    #[error("transition {transition:?} has an arc on subnet place {place:?}")]
    ArcOnSubnetPlace {
        /// The transition whose arc it is.
        transition: String,
        /// The subnet place.
        place: String,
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
    /// An arc of a transition, input or output (since 2026-12-02).
    Arc {
        /// The transition, by its name.
        transition: String,
    },
    /// A designer's filter or guard of a transition (since 2026-12-03):
    /// the wire and a drawing know one by its name alone.
    Function {
        /// The transition, by its name.
        transition: String,
    },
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
            Named::Function { transition } => {
                write!(f, "a filter or guard of transition {transition:?}")
            }
            Named::Group => f.write_str("a group"),
            Named::Control => f.write_str("a control"),
            Named::Parameter { type_name } => write!(f, "a parameter of type {type_name}"),
            Named::Template => f.write_str("a template"),
        }
    }
}

/// What a transition's guard cannot ask of its arcs (since 2026-12-03),
/// refused when the net is built ([`BuildError::GuardRefused`]): an
/// `all_of` with nothing in it, a [designer's guard](crate::Guard::function)
/// that asks for what the transition and the net cannot hand it, or a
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
    /// `same_key` names an arc that hands a list rather than one token.
    #[error("same_key names arc {arc:?}, which hands a list rather than one token")]
    NotOneToken {
        /// The arc.
        arc: String,
    },
    /// `same_key` names an arc whose place another arc of the transition
    /// reads, an inhibitor arc aside.
    #[error("same_key names arc {arc:?}, whose place {place:?} another arc reads too")]
    SharedPlace {
        /// The arc.
        arc: String,
        /// Its place.
        place: String,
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

/// What a designer's priority function or selector asks for that cannot be
/// handed to it (since 2026-12-07): refused when the net is built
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

/// What a filter cannot ask of a place's tokens (since 2026-12-02): refused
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
    #[error("key {key:?} of place {place:?} is {kind}, and is compared with {value:?}")]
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
    /// a parameter of any other type is for a body or a guard to read.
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

/// A [`Control`](crate::control::Control) no widget can show, refused as
/// it is made (since 2026-11-28): a slider whose numbers are not finite,
/// whose `start` is above its `stop` or whose `step` is not above zero; a
/// select with no option; an initial value a press of the kind could not
/// carry. See [Checked as it is made](crate::control::Control#checked-as-it-is-made).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error("control {control:?}: {reason}")]
pub struct ControlError {
    /// The control's name.
    pub control: String,
    /// What no widget can show.
    pub reason: String,
}

/// A press that did not run, or whose handler refused, returned by
/// [`Net::press`](crate::Net::press).
///
/// The first two leave the net untouched: the control's handler never ran.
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
    /// The handler ran and returned `Err` with this message: it could not
    /// do what it was asked. What it did before that is in the log.
    #[error("{0}")]
    Refused(String),
    /// A [fire control](crate::control::Control::fire) pressed whose
    /// transition could not launch, refused as a [`fire`](crate::Net::fire)
    /// of it is, with the reason (since 2026-12-07; until then a transition
    /// that was not enabled was [`Pressed::Nothing`](crate::control::Pressed::Nothing),
    /// and three reasons had variants of their own). Nothing fired.
    #[error(transparent)]
    Fire(NetError),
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
    /// No transition with this id exists in this net (named
    /// `NoSuchTransition` until 2026-12-07). Usually an id from a different
    /// net, since ids are never reused within one.
    ///
    /// The id alone: a transition that does not exist has no name to report.
    #[error("no such transition: {transition:?}")]
    UnknownTransition {
        /// The offending id.
        transition: TransitionId,
    },
    /// [`Net::fire`](crate::Net::fire) was told to fire a transition that
    /// cannot fire, and `reason` says why (since 2026-12-07): it is switched
    /// off, its auto-concurrency is reached, or it has no binding, an input
    /// place too empty or its guard saying no.
    /// [`Net::enabled`](crate::Net::enabled) lists the ones that can.
    #[error("transition {name:?} is not enabled: {reason}")]
    NotEnabled {
        /// The transition that was asked to fire.
        transition: TransitionId,
        /// The transition's name, for the message; the id is the field to
        /// match on.
        name: String,
        /// Why, the first of the three that applies.
        reason: NotEnabledReason,
    },
    /// The place exists but holds no token with this id. The token may have
    /// been consumed, removed, or never have belonged to this place.
    #[error("place {name:?} ({place:?}) holds no token {token:?}")]
    NoSuchToken {
        /// The place that was searched.
        place: PlaceId,
        /// The place's name, for the message; the id is the field to match
        /// on. The place exists (only the token is missing), so there is a
        /// name to give.
        name: String,
        /// The token that was not found.
        token: TokenId,
    },
    /// A body removed a token from a net it reaches that it had removed
    /// already in the same firing: what a body writes lands with its
    /// firing, so the token is still there to see, and goes once.
    #[error(
        "place {name:?} ({place:?}) loses token {token:?} once: this body removed it already, \
         and the removal lands with the firing"
    )]
    RemovedAlready {
        /// The place the token is in.
        place: PlaceId,
        /// The place's name, for the message.
        name: String,
        /// The token removed twice.
        token: TokenId,
    },
    /// A value of the wrong type was offered to a place. Only reachable
    /// through a handle from another net or, later, through an erased
    /// command: the typed API makes this a compile error.
    #[error("place {name:?} ({place:?}) holds {expected}, not {found}")]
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
    },
    /// A firing another net launched was handed to this one to end:
    /// [`Net::wait`](crate::Net::wait) was given one still in flight there,
    /// which no call of this net could end.
    ///
    /// Checked before anything else, because a
    /// [`TransitionId`] means nothing outside its own net: every net numbers
    /// its transitions from zero, so the id would otherwise name whichever
    /// transition happens to sit at that index here. The net is untouched,
    /// and so is the net that launched the firing.
    ///
    /// The ids alone, unlike the other runtime errors: the transition belongs
    /// to the *other* net, whose names this one cannot reach.
    #[error("transition {transition:?} was launched by net {from:?}, not this one")]
    ForeignFiring {
        /// The transition the firing belongs to, in the net that launched it.
        transition: TransitionId,
        /// That net.
        from: NetId,
    },
    /// A firing's result handed to its net to land is not the one its
    /// transition has in flight: it has none, or another (matched by id
    /// since 2026-12-06). Nothing is written.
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
    /// value of another type than its own (since 2026-12-02, when
    /// parameters came to be found by name).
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
    /// [`Net::set_stepping`](crate::Net::set_stepping) was asked to change
    /// the rule of a place that holds no nets, and so has none.
    /// [`BuildError::NotNested`] is the same refusal in the builder.
    #[error("place {name:?} ({place:?}) holds no nets, so it has no stepping rule")]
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
    /// ([`NoTemplate`](NetError::NoTemplate)): such a subnet runs, but
    /// nothing knows how to build it again. A subnet of the subnet that
    /// cannot be saved is this error again in `source`, so the message
    /// names every level.
    #[cfg(feature = "serde")]
    #[error("place {name:?} ({place:?}) holds a subnet that cannot be saved: {source}")]
    CannotSaveSubnet {
        /// The subnet place, the first such one in id order.
        place: PlaceId,
        /// The place's name, for the message; the id is the field to match
        /// on.
        name: String,
        /// Why the subnet has no saved form.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// [`Net::export_marking`](crate::Net::export_marking), a save or a
    /// [`duplicate`](crate::Net::duplicate) met a place that was not marked
    /// [`serializable`](crate::NetBuilder::serializable).
    ///
    /// A marking is every place's tokens as JSON, and such a place has no
    /// encoder, so half a marking is all there could be. Every place is
    /// checked before anything is written; this names the first offender in
    /// id order. [`CommandError::NotSerializable`] is the same refusal on the
    /// way in.
    #[cfg(feature = "serde")]
    #[error("place {name:?} ({place:?}) is not marked serializable")]
    NotSerializable {
        /// The place with no encoder.
        place: PlaceId,
        /// The place's name, for the message; the id is the field to match
        /// on.
        name: String,
    },
    /// A token's own `Serialize` refused, on the way to a marking: most
    /// often a token holding a [`Net`](crate::Net) that no template built,
    /// which cannot be saved because it could not be restored.
    #[cfg(feature = "serde")]
    #[error("place {name:?} ({place:?}): token {token:?} cannot be serialised: {source}")]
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
    },
    /// [`Net::duplicate`](crate::Net::duplicate) was asked of a net that no template
    /// built: there is no factory to build the copy with. Build the net
    /// through [`Templates::build`](crate::Templates::build) to give it one.
    #[cfg(feature = "serde")]
    #[error("the net was not built from a template, so it cannot be rebuilt")]
    NoTemplate,
    /// A transition is in flight where none may be. A duplicate or a save of a
    /// net with one (`Net::duplicate` and `Serialize`, with the `serde`
    /// feature): the tokens that firing took are in no place, so a copy
    /// would silently lose them.
    /// A [`subnet_scope`](crate::Net::subnet_scope) while one that has an
    /// arc on the subnet's ports is airborne: the subnet is held still
    /// until it lands. An import (`Net::import_marking`, with the `serde`
    /// feature) while one of the net's own, or one of a subnet's at any
    /// depth, is airborne (since 2026-11-28): it would land into the marking
    /// imported. Land the firing first; a driver never returns with
    /// one airborne.
    #[error("transition {name:?} ({transition:?}){} is in flight", inside(.path))]
    InFlight {
        /// The first transition in flight, in declaration order.
        transition: TransitionId,
        /// Its name, for the message.
        name: String,
        /// Where the transition is, when it is not in the net asked: one
        /// [`PathStep::Subnet`] per level, outer to inner, as
        /// [`FiringFailed::path`] names them. Empty for one of the net's own
        /// (since 2026-11-28).
        path: Vec<PathStep>,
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
    /// [`Net::snapshot`](crate::Net::snapshot) could not duplicate one token of a
    /// nested place; `source` says why. The first such token, in place
    /// order and then token order; nothing is returned, as with
    /// [`NoClonePlace`](NetError::NoClonePlace).
    #[cfg(feature = "serde")]
    #[error("place {name:?} ({place:?}): token {token:?} cannot be duplicated: {source}")]
    CannotDuplicate {
        /// The nested place holding the token.
        place: PlaceId,
        /// The place's name, for the message.
        name: String,
        /// The token whose duplicate failed.
        token: TokenId,
        /// Why: [`NotDuplicable`](NetError::NotDuplicable),
        /// [`NoTemplate`](NetError::NoTemplate) or whatever else the token's
        /// duplicate returned.
        #[source]
        source: Box<NetError>,
    },
    /// [`Net::duplicate`](crate::Net::duplicate) built a fresh net from the template
    /// and could not make it a copy: the factory failed this time, or the
    /// marking it exported did not load back into what the factory built.
    #[cfg(feature = "serde")]
    #[error("the net could not be rebuilt from template {template:?}: {source}")]
    RebuildFailed {
        /// The template the net was built from.
        template: String,
        /// The factory's error, or the [`CommandError`] of the import.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// A write from outside a net that the rule of encapsulated nets refuses: see
    /// [`Net::is_encapsulated`](crate::Net::is_encapsulated).
    /// [`why`](EncapsulatedRefusal) says which refusal it was, and the message
    /// says how to put it right.
    ///
    /// Every net is encapsulated unless its definition declares it exposed: from
    /// outside it (a body of the net around it, the program and its drivers,
    /// a runner's `inject`), tokens are put, taken, removed, replaced or set
    /// only at its ports, and a net that marks no port takes none. A body
    /// writes only the ports its arc names in its
    /// [`reaching`](crate::TakeArc::reaching), and no place of an encapsulated net inside
    /// the net it holds. An encapsulated net shields the nets inside it: from
    /// outside it, nothing inside it is written or loaded. The net is
    /// unchanged. A body that meets it fails its firing with it, whether or
    /// not the body passed it on.
    #[error("{}", encapsulated_message(.net, .place, .act, .why))]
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
    },
    /// An act that needs a token alone, asked of a token a firing in flight
    /// reads (since round 7a of stage 2): removing or replacing it,
    /// setting the tokens of its place, or reaching into the nets it
    /// carries ([`Net::nested_scope`](crate::Net::nested_scope)), by the
    /// program, a command or a body writing into a net it reaches. Any
    /// number of firings may read a token, and it stays in its place, but
    /// nothing changes it, takes it away or runs its nets until every
    /// reader has landed. The net is unchanged.
    #[error(
        "cannot {act} place {name:?} ({place:?}): token {token:?} is being read by {}, until its \
         firing lands",
        reader_words(.reader.as_ref(), .path)
    )]
    BeingRead {
        /// The place, as the caller named it.
        place: PlaceId,
        /// Its name, for the message.
        name: String,
        /// The token being read.
        token: TokenId,
        /// What was asked: `"remove a token from"`, `"replace a token in"`,
        /// `"set the tokens of"` or `"reach into a token of"`.
        act: &'static str,
        /// The first transition, in declaration order, whose firing in
        /// flight reads the token, with its name; `None` for a firing of a
        /// net around the one asked, which it cannot name.
        reader: Option<(TransitionId, String)>,
        /// Where that transition is when it is not in the net asked: the
        /// subnet whose port holds the token, as [`FiringFailed::path`]
        /// names it.
        path: Vec<PathStep>,
    },
    /// A transition that is enabled and cannot launch now (since round 7a
    /// of stage 2; named `CannotLaunch` until 2026-12-07): every binding it
    /// has takes a token that a firing in flight reads, or, for a reset
    /// arc, one of the tokens it would take is being read. A taker passes
    /// over a token being read for the
    /// oldest free token, so it waits only when no free token fits. It
    /// stays [enabled](crate::Net::enabled), and launches once a reader
    /// lands; nothing holds the readers back for it. The net is untouched.
    #[error(
        "transition {name:?} cannot launch now: a token it would take is being read by {}, until \
         its firing lands",
        reader_words(.reader.as_ref(), .path)
    )]
    TokensBeingRead {
        /// The transition asked to launch or fire.
        transition: TransitionId,
        /// Its name, for the message.
        name: String,
        /// As for [`BeingRead`](NetError::BeingRead): the first transition
        /// whose firing reads a token this one would take.
        reader: Option<(TransitionId, String)>,
        /// As for [`BeingRead`](NetError::BeingRead).
        path: Vec<PathStep>,
    },
    /// A transition that is enabled and cannot launch now because every
    /// binding it has takes or reads a token whose carried net has a firing
    /// in flight, at any depth, whoever launched it (since round 7a of stage
    /// 2; until then only the concurrent driver passed such a token over),
    /// or, for a reset arc, one of the tokens it would take carries such a
    /// net. A landing inside never waits for an arc of the net around it,
    /// so every arc but an inhibitor arc passes the token over until the
    /// firing lands. It stays [enabled](crate::Net::enabled). The net is
    /// untouched.
    #[error(
        "transition {name:?} cannot launch now: a token it would take or read carries a net in \
         which transition {busy_name:?}{} is in flight, until it lands",
        inside(.path)
    )]
    CarrierBusy {
        /// The transition asked to launch or fire.
        transition: TransitionId,
        /// Its name, for the message.
        name: String,
        /// The net in which the firing is in flight, a net the token
        /// carries or one inside it.
        net: NetId,
        /// The transition in flight there, the first in walk order.
        busy: TransitionId,
        /// Its name, for the message.
        busy_name: String,
        /// The way down to that net from the net asked, the token first, as
        /// [`FiringFailed::path`] names it.
        path: Vec<PathStep>,
    },
    /// A transition that is enabled and not firable, held back by one of
    /// higher priority (since 2026-12-07). See [`Outranked`].
    #[error(transparent)]
    Outranked(#[from] Outranked),
    /// The net is held still, and launches nothing (since 2026-12-07): see
    /// [`NetHeld`]. Nothing changed.
    #[error(transparent)]
    NetHeld(#[from] NetHeld),
    /// A transition firable and able to launch, but for a thread: its body
    /// would take the net past the capacity in threads it was launched
    /// with (since 2026-12-07). See [`WaitingForThread`]. Nothing changed.
    #[error(transparent)]
    WaitingForThread(#[from] WaitingForThread),
    /// A firing failed: its [`FiringFailed`], which `?` turns into a
    /// `NetError`, from [`Outcome::into_result`](crate::Outcome::into_result)
    /// say. The calls that launch, [`Net::fire`](crate::Net::fire) and
    /// [`Net::step`](crate::Net::step), report a failure in the firing's
    /// [`Outcome`](crate::Outcome) (since 2026-12-07).
    #[error(transparent)]
    FiringFailed(#[from] FiringFailed),
    /// The choice of what to fire could not be made (since 2026-11-28): a
    /// priority that is not a finite number, or a selector that declined
    /// or answered with a transition it was not offered. See
    /// [`SelectionFailed`]. Nothing changed.
    #[error(transparent)]
    SelectionFailed(#[from] SelectionFailed),
    /// A token was refused for its keys (since 2026-12-02): see
    /// [`KeyRefused`].
    #[error(transparent)]
    KeyRefused(#[from] KeyRefused),
    /// A query's filter asks what cannot be asked of a place it covers
    /// (since 2026-12-02): see [`FilterRefusal`], which says what. Nothing
    /// was read. Boxed, to keep every `Result` with a `NetError` small.
    #[error("{0}")]
    FilterRefused(Box<FilterRefusal>),
    /// The net launches nothing while a function the engine abandoned
    /// still runs (since 2026-12-06): see [`FunctionStillRunning`]. Nothing
    /// changed.
    #[error(transparent)]
    FunctionStillRunning(#[from] FunctionStillRunning),
    /// No thread could be had for the body of a transition that is not
    /// inline (since 2026-12-06): see [`ThreadUnavailable`]. Nothing
    /// changed.
    #[error(transparent)]
    ThreadUnavailable(#[from] ThreadUnavailable),
    /// A write into a net a body was lent, by the body of a firing the
    /// engine abandoned once its time was up (since 2026-12-06): refused,
    /// as its result is. The body runs on, but nothing it does lands.
    #[error("firing {firing} ran out of time and was abandoned: a write by its body is refused")]
    FiringAbandoned {
        /// The abandoned firing.
        firing: FiringId,
    },
}

/// A net refusing to launch while a function the engine abandoned still
/// runs (since 2026-12-06): `fire`, `step`, a press of a fire control and a
/// run are refused, in the net the program holds
/// and in every net inside it, wherever the function's firing was.
///
/// A body cannot be stopped. One whose firing ran past its
/// [real-time limit](crate::TransitionBuilder::real_time_limit), or was
/// [cancelled](crate::Net::cancel_in_flight), is abandoned: its firing
/// fails, and the function runs on. So that runaway
/// functions cannot pile up, and nothing in the net fires beside one still
/// acting outside it, the net waits for it. Reads and saves work, and so
/// does putting a token in. [`Net::abandoned`](crate::Net::abandoned) lists
/// the functions; each logs [`Event::FunctionReturned`](crate::Event::FunctionReturned)
/// as it returns, at the net's next call that changes it. The first one
/// found is named here.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error(
    "the net launches nothing while the function of firing {firing} of transition {name:?}{}{} \
     still runs: it was abandoned when its firing ran out of time or was cancelled",
    inside(.path),
    if *.around { " in a net around this one or one it replaced" } else { "" }
)]
pub struct FunctionStillRunning {
    /// The firing whose function still runs.
    pub firing: FiringId,
    /// Its transition, in the net it was in.
    pub transition: TransitionId,
    /// That transition's name, for the message.
    pub name: String,
    /// The way down to the net it was in, from the net asked: empty for
    /// the net's own, and for one [`around`](FunctionStillRunning::around).
    pub path: Vec<PathStep>,
    /// Whether it was in a net around the one asked, which lent this one
    /// by a [scope](crate::Net::nested_scope), or in a net this one replaced
    /// ([`continue_abandoned`](crate::Net::continue_abandoned)).
    pub around: bool,
}

/// A transition asked to launch that is enabled and not firable (since
/// 2026-12-07): a transition of higher [priority](crate::priority) in its
/// net is firable or has a firing in flight, and holds it back, in every
/// way of running. Nothing changed, and it may be asked again once that has
/// landed or stopped being firable. Named, as the Python library names it
/// (since 2026-12-07): the first firable transition in declaration order of
/// the highest priority there is, and only where none is firable, the
/// transition of the earliest launched firing in flight at that priority.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub struct Outranked {
    /// The transition asked to launch.
    pub transition: TransitionId,
    /// Its name, for the message.
    pub name: String,
    /// The transition of higher priority that holds it back.
    pub by: TransitionId,
    /// Its name, for the message.
    pub by_name: String,
    /// The priority it holds it back with, the highest there is: a finite
    /// number (since 2026-12-07).
    pub by_priority: f64,
    /// Whether it holds it back by a firing in flight, rather than by being
    /// firable.
    pub in_flight: bool,
}

/// `by_priority` is a priority, always a finite number, so equal to itself.
impl Eq for Outranked {}

/// Each transition named by its name, as a runner tells it on the wire.
impl std::fmt::Display for Outranked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (firing, state) = if self.in_flight {
            ("a firing of ", "is in flight")
        } else {
            ("", "is firable")
        };
        write!(
            f,
            "transition {:?} is outranked: {firing}transition {:?}, of priority {}, {state}; a \
             priority holds the transitions of lower priority in its net back",
            self.name, self.by_name, self.by_priority
        )
    }
}

/// No thread could be had for the body of a transition that is not inline
/// (since 2026-12-06), so it did not launch: no token was taken, no firing
/// made and no id spent. In a browser, which has no threads, only an
/// [inline](crate::TransitionBuilder::inline) transition launches.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error(
    "transition {name:?}{} cannot launch: no thread can be had for its body, which is not \
     inline: {reason}",
    inside(.path)
)]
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
}

/// Why a transition asked to fire is not enabled (since 2026-12-07): the
/// first of these that applies, in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum NotEnabledReason {
    /// It is switched off ([`Net::switch_off`](crate::Net::switch_off)).
    SwitchedOff,
    /// Its [auto-concurrency](crate::TransitionBuilder::auto_concurrency)
    /// is reached: this many of its firings are in flight.
    AutoConcurrencyReached {
        /// Its auto-concurrency.
        auto_concurrency: u32,
    },
    /// It has no binding: an input place holds too few tokens, an
    /// inhibitor arc's place too many, or a filter or its guard says no.
    NoBinding,
}

impl std::fmt::Display for NotEnabledReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NotEnabledReason::SwitchedOff => f.write_str("switched off"),
            NotEnabledReason::AutoConcurrencyReached { auto_concurrency } => {
                write!(f, "its auto-concurrency, {auto_concurrency}, is reached")
            }
            NotEnabledReason::NoBinding => f.write_str("no binding"),
        }
    }
}

/// A net held still, which launches nothing (since 2026-12-07): a
/// firable transition of a net around it waits for a token that carries
/// this net, or a net around this one, while that token's nets have a
/// firing in flight, so that what is in flight lands and the token comes
/// free. The hold is the nets' own, whoever drives them: a
/// [`fire`](crate::Net::fire) or a [`step`](crate::Net::step) asked of a
/// held net is refused, and so is a run when it starts. It lasts until the
/// next choice of the net around (an unnamed `fire`, a `step` or a step of
/// a run) at which that transition is offered, or is no longer firable.
/// Nothing changed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error(
    "the net is held still: transition {name:?} of the net {net:?} around it waits for the \
     token that carries the net{}",
    inside(.path)
)]
pub struct NetHeld {
    /// The transition that waits for the token.
    pub transition: TransitionId,
    /// Its name, for the message.
    pub name: String,
    /// The net it is in, around the net asked.
    pub net: NetId,
    /// The way down from that net to the net it holds, the net asked or a
    /// net around it, as [`FiringFailed::path`] names it.
    pub path: Vec<PathStep>,
}

/// A transition firable and able to launch as far as its tokens go, whose
/// body would take the net past its capacity in threads (since 2026-12-07):
/// every launch is judged against the capacity its caller states, the
/// `threads` of [`Launch`](crate::Launch) or of a run's
/// [`Mode`](crate::drivers::Mode), and the bodies of the net and of every
/// net inside it in flight on a thread, each using `1 / per_thread` of one.
/// Where the system refuses a thread below the cap while such a body is in
/// flight, that is the cap reached too, `refused` true. Nothing changed: it
/// may be asked again once a body has returned.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error(
    "transition {name:?} waits for a thread: {}",
    thread_words(*.cap, .in_use, *.refused)
)]
pub struct WaitingForThread {
    /// The transition that waits.
    pub transition: TransitionId,
    /// Its name, for the message.
    pub name: String,
    /// The capacity in threads the launch was judged against.
    pub cap: std::num::NonZeroUsize,
    /// What is in use: how many bodies are in flight on a thread at each
    /// `per_thread`, in increasing order of it.
    pub in_use: std::collections::BTreeMap<std::num::NonZeroU32, u64>,
    /// Whether the system refused a thread below the cap.
    pub refused: bool,
}

/// The words of a [`WaitingForThread`]: the cap and what is in use.
fn thread_words(
    cap: std::num::NonZeroUsize,
    in_use: &std::collections::BTreeMap<std::num::NonZeroU32, u64>,
    refused: bool,
) -> String {
    let used: Vec<String> = in_use
        .iter()
        .map(|(per_thread, count)| match per_thread.get() {
            1 => format!("{count} on a thread of its own"),
            share => format!("{count} at {share} to a thread"),
        })
        .collect();
    let used = if used.is_empty() {
        String::from("none")
    } else {
        used.join(", ")
    };
    let why = if refused {
        "the system refused a thread"
    } else {
        "its body does not fit"
    };
    format!("{why}, with a capacity of {cap} threads and bodies in flight: {used}")
}

/// What a firing that ran past its transition's real-time limit fails with
/// (since 2026-12-06): the [`FiringFailed::error`] of a failure of kind
/// [`FailureKind::TimedOut`](crate::FailureKind::TimedOut). Its words say
/// whether its function was abandoned, in the Python library's words:
/// `firing 3 of transition 'Glaze' ran past its real_time_limit of 0.05 s:
/// its function still runs, abandoned, and no net launches beside it until
/// it returns`, or `...: it ended late, and its result is refused`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error(
    "firing {firing} of transition {} ran past its real_time_limit of {} s: {}",
    python_repr(.name),
    seconds_g(*.limit),
    if *.abandoned {
        "its function still runs, abandoned, and no net launches beside it until it returns"
    } else {
        "it ended late, and its result is refused"
    }
)]
pub struct TimedOut {
    /// The firing that ran out of time.
    pub firing: FiringId,
    /// Its transition.
    pub transition: TransitionId,
    /// That transition's name, for the message.
    pub name: String,
    /// The limit.
    pub limit: std::time::Duration,
    /// Whether its function still ran, and the engine abandoned it
    /// ([`Net::abandoned`](crate::Net::abandoned)); false when it had
    /// returned, late.
    pub abandoned: bool,
}

/// `text` as Python's `repr` writes a string: in single quotes, or in
/// double quotes when it holds a single quote and no double quote, so that
/// both libraries word a [`TimedOut`] alike.
fn python_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(text.len() + 2);
    out.push(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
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
    /// This error's message with the nets it names written as the caller
    /// names them (since 2026-11-30): a runner by the names on its wire,
    /// say, where the message says `NetId(7)` of a net no template built.
    ///
    /// `net` is for the net a [`EncapsulatedNet`](NetError::EncapsulatedNet)
    /// names first, `around` for the encapsulated net around of
    /// [`EncapsulatedRefusal::Around`]. Each is two whole
    /// phrases, how the message first names the net and how it names it
    /// again: `("net \"Cabin\" (nested_id 17)", "net \"Cabin\" (nested_id
    /// 17)")`, or `("a net that is not loaded", "that net")`. `None` keeps
    /// the error's own wording for that net. Every other word is the
    /// error's own, and any other error's message is its `Display`.
    ///
    /// ```
    /// use petritype::{EncapsulatedRefusal, NetError};
    ///
    /// let refused = NetError::EncapsulatedNet {
    ///     net: "Cabin".into(),
    ///     place: Some("Galley".into()),
    ///     act: "put a token into",
    ///     why: EncapsulatedRefusal::NotAPort,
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
        fn wording<'a>(given: Option<(&'a str, &'a str)>, own: &'a str) -> Wording<'a> {
            match given {
                Some((first, again)) => Wording::Given(first, again),
                None => Wording::Own(own),
            }
        }
        match self {
            NetError::EncapsulatedNet {
                net: own,
                place,
                act,
                why,
            } => {
                let net = wording(net, own.as_str());
                let around = match why {
                    EncapsulatedRefusal::Around { net: own } => Some(wording(around, own.as_str())),
                    _ => None,
                };
                encapsulated_sentence(net, place.as_deref(), act, why, around)
            }
            other => other.to_string(),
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
    /// A token in a JSON command did not parse as the place's type.
    ///
    /// The JSON is well-formed but the wrong shape: `"seven"` for a place of
    /// `u32`. Nothing is applied: the command is rejected at the first token
    /// that fails, before the net is touched.
    #[cfg(feature = "serde")]
    #[error("place {name:?} ({place:?}): token does not parse as {expected}: {source}")]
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
    },
    /// A JSON command named a place that does not exist.
    ///
    /// The JSON form addresses places by name rather than by
    /// [`PlaceId`], because a name is what an author or a saved file knows
    /// and it survives a change in declaration order.
    ///
    /// The name alone, and no id: the place does not exist, so there is no id
    /// to report, and the name is what the sender said.
    #[cfg(feature = "serde")]
    #[error("no place named {name:?}")]
    NoSuchPlaceName {
        /// The name that matched no place.
        name: String,
    },
    /// A JSON command named a transition that does not exist.
    ///
    /// The name alone, as for
    /// [`NoSuchPlaceName`](CommandError::NoSuchPlaceName): nothing exists to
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
    #[error("no parameter named {name:?}")]
    NoSuchParamName {
        /// The name that matched no parameter.
        name: String,
    },
    /// A marking's entry for a subnet place did not load into its subnet
    /// ([`Net::import_marking`](crate::Net::import_marking), and so a
    /// restore): it is not a list of one subnet in its saved form, the
    /// subnet it holds was saved from another template than the one that
    /// built this net's subnet, this net's subnet was built without a
    /// template, or the saved subnet's marking, parameters or switches do
    /// not fit it.
    ///
    /// `source` says which, in the subnet's own words: a [`CommandError`]
    /// of the subnet's import, this error again for a subnet of the subnet,
    /// so that the message names every level.
    #[cfg(feature = "serde")]
    #[error("place {name:?} ({place:?}): the saved subnet does not load: {source}")]
    CannotLoadSubnet {
        /// The subnet place.
        place: PlaceId,
        /// The place's name, for the message; the id is the field to match
        /// on.
        name: String,
        /// Why the entry did not load.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    /// A JSON command named a parameter, or
    /// [`Command::to_json`](crate::Command::to_json) was given a
    /// [`SetParam`](crate::Command::SetParam) of one, that was not given
    /// with [`serializable_param`](crate::NetBuilder::serializable_param),
    /// so it has no JSON form to cross a wire in.
    ///
    /// Serialisation is opt-in per parameter, as it is per place.
    #[cfg(feature = "serde")]
    #[error("parameter {name:?} does not cross a wire: it was not given with serializable_param")]
    ParamNotSerializable {
        /// The parameter.
        name: String,
    },
    /// [`Command::to_json`](crate::Command::to_json) was given a command at
    /// a window, the place a net has for a port of one of its subnet places
    /// ([`port_of`](crate::NetBuilder::port_of)), since 2026-11-28.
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
    /// `Serialize` refused (since 2026-11-28; until then its error's text
    /// was written as the token).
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
    /// whose own `Serialize` refused (since 2026-11-28; until then its
    /// error's text was written as the value).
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
    /// The parameter twin of [`InvalidToken`](CommandError::InvalidToken),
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
}

impl CommandError {
    /// This error's message for a reader outside the process (since
    /// 2026-11-30): the place it names first by its name alone, without the
    /// id `Display` writes beside it, and the nets a refusal names as the
    /// caller names them, as [`NetError::message_naming`] does with `net`
    /// and `around`. A cause it quotes keeps its own words, and any other
    /// error's message is its `Display`.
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
        | CommandError::InvalidToken { place, name, .. }
        | CommandError::CannotLoadSubnet { place, name, .. }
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
/// [`Match::json`](crate::Match::json) (since 2026-11-28; until then the
/// reason's text stood in for the value, and a `NaN` or an infinity was
/// written as `null`).
///
/// Its own `Serialize` refused, as a token holding a net that no template
/// built does, or it holds a `NaN` or an infinity, which JSON has no number
/// for, as the Python library holds. The same token is refused by a save
/// ([`NetError::CannotSerialize`]) and by
/// [`Command::to_json`](crate::Command::to_json)
/// ([`CommandError::CannotEncodeToken`]). Its label, its `Debug`, is
/// unaffected.
#[cfg(feature = "serde")]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error("the token has no JSON form: {message}")]
pub struct NoJsonForm {
    /// Why: what its `Serialize` said, or which number JSON cannot write
    /// and where in the token it is.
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
    /// template by the empty string (since 2026-11-28): a template's name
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

/// A firing whose body returned `Err` or panicked, or whose outputs could
/// not land.
///
/// It is the firing's [`Outcome`](crate::Outcome) once it has failed, and
/// by then the net is consistent again: the transition is not in flight,
/// nothing was landed, and every token the firing took is back in its
/// place, where it was among the others, with its id.
/// [`Event::Failed`](crate::Event::Failed) records which tokens those
/// were.
///
/// A panicking body arrives here like any other failure, with
/// [`BodyPanicked`] as the [`error`](FiringFailed::error). Downcast it to
/// tell the two apart.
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
#[error("transition {name:?} ({transition:?}){} failed: {error}", inside(.path))]
pub struct FiringFailed {
    /// The firing's id in its net (since 2026-12-06).
    pub firing: FiringId,
    /// The transition whose body failed.
    pub transition: TransitionId,
    /// The transition's name, for the message; the id is the field to match
    /// on.
    pub name: String,
    /// How it failed, as its [`Failed`](crate::Event::Failed) says (since
    /// 2026-12-07).
    pub kind: crate::event::FailureKind,
    /// What the body returned, erased at the arc of the typed API so that
    /// the engine speaks one error type whatever bodies return. It is also
    /// this error's [`source`](std::error::Error::source). Shared (since
    /// 2026-12-07, boxed until then), so that a failure can be kept with the
    /// [`Firing`](crate::Firing) it ended and handed on as well.
    #[source]
    pub error: std::sync::Arc<dyn std::error::Error + Send + Sync>,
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
    /// inside, and printed in the message as
    /// `inside PlaceId(1) / PlaceId(0) #5 "cabin"`: a subnet place's level
    /// by its place, a token's by its place, its token and its net.
    pub path: Vec<PathStep>,
    /// The nested id of the net each step of [`path`](FiringFailed::path)
    /// leads to, in the same order, as
    /// [`Firing::nested_ids`](crate::Firing::nested_ids) gives them
    /// (since 0.4.0): what tells apart two nets of one name in one token,
    /// which the path names alike. Empty for a firing of the net's own.
    pub nested_ids: Vec<NetId>,
}

/// A token whose keys its place refuses (since 2026-12-02): a key's
/// function ([`NetBuilder::key`](crate::NetBuilder::key)) gave a number with
/// a fraction that is not finite, which no filter could compare, or
/// panicked, so that nobody could read the key.
///
/// The token is not written. A firing that would land it fails, with this
/// as its [`FiringFailed::error`], before any of its outputs land; an
/// inject or a command that carries it is refused with
/// [`NetError::KeyRefused`], the net unchanged, and `put`, `extend` and
/// `set_tokens` panic with its message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error("{}", key_refused_sentence(.name, .key, .why))]
pub struct KeyRefused {
    /// The place the token was for.
    pub place: PlaceId,
    /// The place's name, for the message; the id is the field to match on.
    pub name: String,
    /// The key.
    pub key: &'static str,
    /// Why the place refuses it.
    pub why: KeyFault,
}

/// Why a place refuses a token's key: [`KeyRefused::why`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum KeyFault {
    /// The key function gave a number with a fraction that is not finite:
    /// this one.
    NotFinite(KeyValue),
    /// The key function panicked (since 2026-12-04), with this message;
    /// until then the panic reached the caller of the landing or the
    /// inject, and a firing's token landed with no keys to read.
    Panicked(String),
}

/// A token a firing passed on that it may not pass on (since 2026-12-04):
/// one it did not take, or one it passed on twice; or, since 2026-12-05, a
/// token carried on that does not take its nets, or a stand-in net where
/// none belongs. The firing fails with
/// this as its [`FiringFailed::error`], before any of its outputs land, and
/// its tokens are back in their places.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error("{}", pass_on_sentence(.name, .transition, .why))]
pub struct PassOnRefused {
    /// The transition whose firing passed the token on.
    pub transition: TransitionId,
    /// Its name, for the message; the id is the field to match on.
    pub name: String,
    /// What was wrong with it.
    pub why: PassOnFault,
}

/// What was wrong with a token passed on: [`PassOnRefused::why`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PassOnFault {
    /// It was lent to another firing, of this net or another: a body keeps
    /// a [`PassOn`](crate::PassOn) past its own firing.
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
    /// token a body carries on.
    StandIn,
}

/// A choice of the next transition that could not be made (since
/// 2026-11-28): an enabled transition's priority is `NaN`, or a custom
/// selector named a transition it was not offered; [`why`](SelectionFailed::why)
/// says which. Until then a `NaN` priority counted as `0.0` and such an
/// answer fired nothing. The Python library raises `ValueError` in both
/// cases.
///
/// Nothing fired and nothing in the net changed, the
/// [round robin](crate::TieBreak::RoundRobin)'s cursor included, so the
/// net is as it was and a later call asks again. It is returned by
/// [`Net::priority_of`](crate::Net::priority_of), and as
/// [`NetError::SelectionFailed`] by an unnamed [`fire`](crate::Net::fire)
/// and by [`step`](crate::Net::step). A choice made in an inner net by an
/// unnamed `fire` says where in [`path`](SelectionFailed::path), as a
/// [`FiringFailed`] does.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error("{}", selection_message(.why, .path))]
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
            why,
            path: Vec::new(),
            chose: None,
        }
    }

    /// The nested id of the net that chose, the one
    /// [`path`](SelectionFailed::path) leads to (since 2026-11-30): what
    /// tells apart two nets of one name in one token, which the path names
    /// alike. `None` for the net's own choice.
    pub fn nested_id(&self) -> Option<NetId> {
        self.chose.map(ChoseIn::id)
    }

    /// This failure's message for a reader outside the process (since
    /// 2026-11-30): the net that chose, when it is not the net that was
    /// asked, written as `net` says in place of its
    /// [`path`](SelectionFailed::path) (`the net with nested_id 7`, say),
    /// and each transition by its name alone where it has one. A
    /// transition the net does not have keeps its id, having no name.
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
            &selection_pieces(&self.why, inside_net(&self.path), false),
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
    /// An enabled transition's priority function answered an infinity
    /// (since 2026-12-07; until then it ranked as itself): a priority is a
    /// finite number. Named as [`NanPriority`](SelectionFault::NanPriority)
    /// is.
    InfinitePriority {
        /// The transition whose priority is infinite.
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
    /// The net's [selector](crate::priority::Selector) answered `None`
    /// (since 2026-12-07; until then it fired nothing): it answers one of
    /// the transitions it is offered.
    Declined {
        /// What it was offered, in declaration order, each with its name.
        offered: Vec<(TransitionId, String)>,
    },
}

/// The message of a [`SelectionFailed`].
fn selection_message(why: &SelectionFault, path: &[PathStep]) -> String {
    worded(
        &selection_pieces(why, vec![Piece::text(inside(path))], true),
        &[],
    )
}

/// The pieces of the message of a [`SelectionFailed`], `inside` saying
/// where the net that chose is, and each transition's id beside its name
/// when `ids` is true.
pub(crate) fn selection_pieces(why: &SelectionFault, inside: Vec<Piece>, ids: bool) -> Vec<Piece> {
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
                None => format!("{chosen:?}, which this net does not have"),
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

/// Why a step fired nothing of what it chose (since 2026-11-28): a firing
/// failed, or the choice of what to fire could not be made. Met inside the
/// deep steps and the drivers; the public calls return a [`NetError`]
/// (since 2026-12-07, when this left the public interface). A
/// [`FiringFailed`] converts into a `StepError` with `?`, and a `StepError`
/// into a [`NetError`].
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum StepError {
    /// A firing the step made failed: its body returned `Err` or panicked,
    /// or what it returned could not be landed. See [`FiringFailed`].
    #[error(transparent)]
    FiringFailed(#[from] FiringFailed),
    /// The step could not choose what to fire, and fired nothing. See
    /// [`SelectionFailed`].
    #[error(transparent)]
    SelectionFailed(#[from] SelectionFailed),
    /// The net launches nothing while a function the engine abandoned
    /// still runs, and the step fired nothing (since 2026-12-06). See
    /// [`FunctionStillRunning`].
    #[error(transparent)]
    FunctionStillRunning(#[from] FunctionStillRunning),
    /// No thread could be had for the body the step chose, and it fired
    /// nothing (since 2026-12-06). See [`ThreadUnavailable`].
    #[error(transparent)]
    ThreadUnavailable(#[from] ThreadUnavailable),
    /// The net is held still, and the step fired nothing (since
    /// 2026-12-07). See [`NetHeld`].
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
            // The way down from the net that holds it, which a level out
            // does not change.
            StepError::NetHeld(_) => {}
        }
        self
    }
}

impl FiringFailed {
    /// The failure of firing `firing` of `transition`, named `name`, that
    /// ran past its real-time limit `limit`, as the net that ended it
    /// reported it.
    pub(crate) fn timed_out(
        firing: FiringId,
        transition: TransitionId,
        name: String,
        (limit, abandoned): (std::time::Duration, bool),
    ) -> FiringFailed {
        FiringFailed {
            firing,
            transition,
            kind: crate::event::FailureKind::TimedOut,
            error: std::sync::Arc::new(TimedOut {
                firing,
                transition,
                name: name.clone(),
                limit,
                abandoned,
            }),
            name,
            path: Vec::new(),
            nested_ids: Vec::new(),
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

impl From<StepError> for NetError {
    /// A failed firing as [`NetError::FiringFailed`], and a selection as
    /// [`NetError::SelectionFailed`].
    fn from(error: StepError) -> NetError {
        match error {
            StepError::FiringFailed(failed) => NetError::FiringFailed(failed),
            StepError::SelectionFailed(failed) => NetError::SelectionFailed(failed),
            StepError::FunctionStillRunning(refused) => NetError::FunctionStillRunning(refused),
            StepError::ThreadUnavailable(refused) => NetError::ThreadUnavailable(refused),
            StepError::NetHeld(refused) => NetError::NetHeld(refused),
        }
    }
}

/// A [`Completed`] that [`Net::land`](crate::Net::land) did
/// not land, and why (since 0.4.0; until then `land` returned the
/// [`NetError`] alone and dropped the `Completed` with its body).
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
/// [`NetError`], dropping a `Completed` it carries, as `land` did
/// until 0.4.0, or into a `Box<dyn Error + Send + Sync>`, which keeps it.
#[derive(Debug)]
pub(crate) struct LandError {
    /// Why the `Completed` did not land.
    error: NetError,
    /// The `Completed`, when the net left it as it was: boxed, so that the
    /// `Result` that `land` returns stays small, a firing that lands
    /// included.
    completed: Option<Box<Completed>>,
}

impl LandError {
    /// A refusal that leaves the firing as it was: the `Completed` goes
    /// back to the caller.
    pub(crate) fn handed_back(error: NetError, completed: Completed) -> LandError {
        LandError {
            error,
            completed: Some(Box::new(completed)),
        }
    }

    /// A firing landed as a failure: nothing to give back.
    pub(crate) fn failed(failed: FiringFailed) -> LandError {
        LandError {
            error: NetError::FiringFailed(failed),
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
    pub(crate) fn into_parts(self) -> (NetError, Option<Completed>) {
        (self.error, self.completed.map(|completed| *completed))
    }
}

impl std::fmt::Display for LandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.error, f)
    }
}

impl std::error::Error for LandError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

impl From<LandError> for NetError {
    /// The error alone. A `Completed` the error carried is dropped, and its
    /// transition stays in flight in the net that launched it; take it
    /// with [`into_parts`](LandError::into_parts) to keep it.
    fn from(error: LandError) -> NetError {
        error.error
    }
}

/// One level of a [`FiringFailed::path`]: which net, one level down, the
/// failure came up from.
///
/// A path names a net by the places that lead to it, from the net that was
/// asked down. Each step names a place of the net the steps before it
/// reach, and no step is text joined with a separator, so a place may be
/// called anything.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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
    /// A body wrote a port of an encapsulated net it holds that the input arc
    /// which handed it the net does not name in its
    /// [`reaching`](crate::TakeArc::reaching). Name the port there, beside any the
    /// arc names already.
    Undeclared,
    /// A body wrote an encapsulated net inside the net it holds, a net one of its
    /// tokens carries or a subnet, at any depth, at a port or not: an arc
    /// names ports of the net it hands over, not of the nets inside it. Put
    /// the token at a port of the net the body holds, and let a transition
    /// of that net carry it further in.
    Deeper,
    /// The net is inside `net`, which is encapsulated, and the writer is outside
    /// it: the program, its drivers, the runner, or a body that does not
    /// hold `net`. Put the token at a port of `net` and let one of its
    /// transitions carry it in, or declare `net` exposed.
    Around {
        /// The nearest encapsulated net around, named as
        /// [`EncapsulatedNet::net`](NetError::EncapsulatedNet) is.
        net: String,
    },
}

/// The message of a [`NetError::EncapsulatedNet`], one for each
/// [`EncapsulatedRefusal`].
fn encapsulated_message(
    net: &str,
    place: &Option<String>,
    act: &str,
    why: &EncapsulatedRefusal,
) -> String {
    encapsulated_sentence(Wording::Own(net), place.as_deref(), act, why, None)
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
}

impl Piece {
    fn text(text: impl Into<String>) -> Piece {
        Piece::Text(text.into())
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

/// `pieces` written out, each net in place `which` as `words[which]` says.
fn worded(pieces: &[Piece], words: &[Wording<'_>]) -> String {
    pieces
        .iter()
        .map(|piece| match piece {
            Piece::Text(text) => text.clone(),
            Piece::Net {
                which,
                again: false,
            } => words[*which].net(),
            Piece::Net { which, again: true } => words[*which].again(),
        })
        .collect()
}

/// [`encapsulated_message`] with each net written as `net` and `around` say, the
/// encapsulated net around being the one [`EncapsulatedRefusal::Around`] names when
/// `around` is `None`, or the net written to for an import without it.
fn encapsulated_sentence(
    net: Wording<'_>,
    place: Option<&str>,
    act: &str,
    why: &EncapsulatedRefusal,
    around: Option<Wording<'_>>,
) -> String {
    let around = around.unwrap_or(match why {
        EncapsulatedRefusal::Around { net } => Wording::Own(net),
        _ => net,
    });
    worded(&encapsulated_pieces(place, act, why), &[net, around])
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
                " from a body: the net is inside the net the body holds, and an arc's reaching \
                 names ports of the net it hands over, not of the nets inside it. Put the token \
                 at a port of the net the body holds, and let a transition of that net carry it \
                 further in",
            ),
        ],
        EncapsulatedRefusal::Undeclared => vec![
            Piece::text(format!("cannot {act} {place:?} of ")),
            net,
            Piece::text(format!(
                " from a body: the place is a port, but the arc that hands the body the net does \
                 not name it in its reaching. Name it there, .reaching([{place:?}]), beside any \
                 port the arc names already"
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

/// A refused key, in words: the place, the key, and the value its function
/// gave, which is a number with a fraction that is not finite.
fn key_sentence(place: &str, key: &str, value: &KeyValue) -> String {
    format!(
        "place {place:?} refuses a token whose key {key:?} is {value}: a number with a fraction \
         is finite"
    )
}

/// The message of a [`KeyRefused`].
fn key_refused_sentence(place: &str, key: &str, why: &KeyFault) -> String {
    match why {
        KeyFault::NotFinite(value) => key_sentence(place, key, value),
        KeyFault::Panicked(message) => format!(
            "place {place:?} refuses a token whose key {key:?} cannot be read: its key function \
             panicked: {message}"
        ),
    }
}

/// The message of a [`PassOnRefused`].
fn pass_on_sentence(name: &str, transition: &TransitionId, why: &PassOnFault) -> String {
    let what = match why {
        PassOnFault::NotThisFiring => {
            "passed on a token another firing was lent: a body passes on the tokens its own \
             firing lent it, each once"
        }
        PassOnFault::Twice => {
            "passed on one token twice: a body passes on the tokens its own firing lent it, each \
             once"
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

/// The firing a [`NetError::BeingRead`] or a [`NetError::TokensBeingRead`]
/// names: its transition, and where it is.
fn reader_words(reader: Option<&(TransitionId, String)>, path: &[PathStep]) -> String {
    match reader {
        Some((_, name)) => {
            format!("the firing of transition {name:?}{}", inside(path))
        }
        None => "a firing of a net around this one".to_owned(),
    }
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

/// A body that panicked, as the failure its firing reports.
///
/// Panics are caught: the one place a body is called wraps the call in
/// [`catch_unwind`](std::panic::catch_unwind). The panic becomes
/// this error, and the firing fails and lands like one whose body returned
/// `Err`, so one panicking token does not strand a transition in flight for
/// good.
///
/// A body is `Fn` and keeps no state between firings, so a panic leaves
/// none of the net's half changed inside it; what it holds that is not the
/// net's, a cache behind a lock say, is the author's to reason about. The
/// net's own state is not in question: nothing was landed, and every token
/// the firing took is back where it was.
///
/// Nothing can be caught under `panic = "abort"`, where the process dies at
/// the panic, as the profile asked.
///
/// `Clone`, `PartialEq` and `Eq` (since 0.4.0): it is its message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
#[error("panicked: {message}")]
pub struct BodyPanicked {
    /// The panic payload as text: the message a `panic!` carried, or
    /// `"panic payload of unknown type"` for a payload that is neither a
    /// `&str` nor a `String`, which only
    /// [`panic_any`](std::panic::panic_any) can produce.
    pub message: String,
}

impl BodyPanicked {
    /// Reads the message out of a caught payload.
    ///
    /// The two types `panic!` itself produces, in that order: a literal
    /// message is a `&'static str` and a formatted one a `String`. Anything
    /// else came from [`panic_any`](std::panic::panic_any) and has no text to
    /// read, so the type is not named either: `Any` cannot say what it is.
    pub(crate) fn from_payload(payload: Box<dyn Any + Send>) -> BodyPanicked {
        let message = if let Some(message) = payload.downcast_ref::<&'static str>() {
            (*message).to_owned()
        } else if let Some(message) = payload.downcast_ref::<String>() {
            message.clone()
        } else {
            String::from("panic payload of unknown type")
        };
        BodyPanicked { message }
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
