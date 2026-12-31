//! The engine half of the public traits.
//!
//! Each public trait in [`crate::arc`], [`crate::transition_fn`] and [`crate::guard`]
//! (`InputArc`, `InputArcs`, `OutputPlaces`, `PositionalOutputs`,
//! `IntoOutcome`, `TransitionFn`, `AsyncTransitionFn`, `GuardFn`) has a
//! supertrait here, named
//! after it with a `Sealed` suffix, which is also what a reader of the
//! public documentation sees in the trait's header. The split does two jobs at once:
//!
//! - **Sealing.** These traits are not nameable outside the crate, so no
//!   outside type can implement the public ones. Slices to come add impls
//!   here; nobody else can add impls that would collide with them. The one
//!   opening is [`crate::wiring`], a hidden module through which the code
//!   `#[derive(Inputs)]` and `#[derive(Outputs)]` generate in another crate
//!   implements [`ArcSealed`] and [`PlaceTupleSealed`] for the structs of
//!   arcs they declare.
//! - **Hiding the erased plumbing.** A public trait may not mention
//!   [`ErasedInput`](crate::erased::ErasedInput) and friends in its method
//!   signatures, but these traits may, so the engine's calling convention
//!   stays an implementation detail.
//!
//! Every impl here is written next to the impl of its public partner, by the
//! same macro, so the two halves cannot drift apart.

use std::any::{Any, TypeId};
use std::sync::Arc;

use crate::arc::{InputSpec, OutputArcRef, OutputSpec};
use crate::erased::{
    ErasedAsyncFn, ErasedCursor, ErasedFn, ErasedOutcome, OwnedCursor, Produced, RouteTable,
    RoutingProblem,
};
use crate::ids::{NetId, PlaceId};
use crate::transition_fn::Shape;

/// The engine half of [`InputArc`](crate::InputArc): what the transition
/// function parameter for this input position is, how to take it out of the
/// erased inputs, and which arcs the position says it is.
///
/// One position may wire several arcs: it describes as many as it has and
/// takes the same number of erased inputs back, in the same order. The arcs
/// and [`Param<T>`](crate::Param) describe one each; a struct of
/// arcs describes one per field. Everything downstream of the builder sees
/// only the flat list, so no other part of the engine knows that positions
/// and arcs can differ in number.
///
/// No `Copy` bound: an arc holds its name, and may hold a
/// [`Filter`](crate::Filter), and describes itself by reference.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is no input of the transition function",
    label = "not an input the transition function is handed",
    note = "an `InhibitorArc` hands the transition function nothing, so it is no input: add it on \
            the transition, `.inhibitor(InhibitorArc::new(p).named(\"none_waiting\"))`",
    note = "an arc that moves an amount stands beside the tuple: add it on the transition, \
            `.amount_arc(vat.take(0.5).named(\"syrup\"))`, and where the transition function \
            wants its number, ask with `Amount::<f64>::named(\"syrup\")` here"
)]
pub trait ArcSealed {
    /// The transition function parameter this input produces, for a
    /// function called with tokens that live for `'a`.
    ///
    /// A generic associated type, because the arcs that lend tokens lend
    /// them for the duration of one call: the read arcs produce `&'a T` or
    /// `Vec<&'a T>`, the take arcs `Lent<'a, T>` or a list of them.
    /// [`Param<T>`](crate::Param) hands over an owned value and ignores
    /// `'a`.
    type Arg<'a>;

    /// Takes this position's argument out of the inputs the engine
    /// prepared: one erased input per arc it described, from the cursor.
    ///
    /// Panics if the variant does not match the arc kind, which the engine
    /// chooses, and `expect`s the downcast, which the typed handle in the
    /// arc has already guaranteed.
    fn extract<'a>(inputs: &mut ErasedCursor<'a, '_>) -> Self::Arg<'a>;

    /// Appends what this position is, one `InputSpec` per arc it wires:
    /// a place arc with its name, its kind, the net its handle carried and
    /// its filter, or a parameter with its type (DESIGN §10).
    ///
    /// Takes `self` rather than being static because an arc's answer
    /// depends on what is inside it.
    fn describe(&self, out: &mut Vec<InputSpec>);
}

/// The engine half of [`KeyType`](crate::KeyType): the kind a key type's
/// values are, and how one becomes a key value.
pub trait KeyTypeSealed {
    /// The kind of every value of this type.
    const KIND: crate::KeyKind;

    /// Whether a value of this type may be no value: an `Option` of a key
    /// type.
    const OPTIONAL: bool;

    /// This value as a key value, of [`KIND`](KeyTypeSealed::KIND), or
    /// `None` for a key that is absent.
    fn into_key(self) -> Option<crate::KeyValue>;
}

/// What no type is: the bound on the methods a [`NamedArc`](crate::NamedArc)
/// answers only to say that a name is written last, so that
/// `.named(..).filter(..)` is refused with that sentence rather than with
/// a guess at another trait's `filter`.
#[diagnostic::on_unimplemented(
    message = "an arc's name is written last",
    label = "this comes after `.named(..)`",
    note = "write the arc's other methods before its name: \
            `TakeArc::new(p).filter(f).named(\"order\")`"
)]
pub trait NameWrittenLast {}

#[diagnostic::on_unimplemented(
    message = "only a take or a read arc declares `list_of`",
    label = "this arc hands every token, or a whole subnet",
    note = "`list_of(n)` has a `TakeArc` or a `ReadArc` hand the transition function a list of `n` \
            tokens; a `ResetArc` or a `SurveyArc` hands every token as a list, and says how many \
            must be there with `.at_least(n)`",
    note = "a `ReadArc` made from a subnet place reads the whole subnet, which is always one net, \
            and declares no list"
)]
pub trait ListOfOnTakeOrRead {}

#[diagnostic::on_unimplemented(
    message = "only an arc that takes all tokens declares `at_most`",
    label = "this arc moves a number of tokens, or none",
    note = "`ResetArc::new(p).at_most(n)` moves no more than `n` tokens a firing and leaves the \
            rest in the place; an arc of a number always moves that many, a `SurveyArc` reads \
            every token that is left, and an `InhibitorArc` moves nothing"
)]
pub trait AtMostOnAll {}

#[diagnostic::on_unimplemented(
    message = "a binding function has no limits of its own",
    label = "declare this on the arc it decides",
    note = "an arc that takes all declares the least and the most one firing moves through it: \
            `ResetArc::new(p).at_least(1).at_most(4).named(\"parcels\")`, each a `u32` or a net \
            parameter, and `BindingFunction::as_much_as_fits(\"parcels\")` moves the most that \
            fits within them"
)]
pub trait LimitsOnTheArc {}

#[diagnostic::on_unimplemented(
    message = "only an inhibitor arc or an output arc has a count",
    label = "this arc has no count",
    note = "a `TakeArc` or a `ReadArc` says how many tokens it hands the transition function, as a \
            list, with `.list_of(n)`, a 1 included, and hands one token as it is with none; a \
            `ResetArc` or a `SurveyArc` hands every token, and says how many must be there with \
            `.at_least(n)`"
)]
pub trait CountOnInhibitorOrOutput {}

#[diagnostic::on_unimplemented(
    message = "only an arc that takes has a reach",
    label = "this arc does not take",
    note = "a reach names the ports a transition function writes at in the nets of the tokens it \
            took: `TakeArc::new(p).reaching([..])` or `ResetArc::new(p).reaching([..])`; a \
            function that reads a token only reads the net it carries, and an inhibitor arc hands \
            it nothing",
    note = "to work on a carried net where its token stands, take the token with the reach and \
            pass it on to its own place, `(token.pass_on(),)`: it keeps its id and its position"
)]
pub trait ReachOnTake {}

#[diagnostic::on_unimplemented(
    message = "only an arc that takes cancels what is reserved",
    label = "this arc does not take",
    note = "only an arc that takes consumes the tokens it is handed, so only it cancels the \
            firings reserved in the nets they carry: `TakeArc::new(p).cancels_reserved()` or \
            `ResetArc::new(p).cancels_reserved()`; or leave the declaration out"
)]
pub trait CancelsOnTake {}

#[diagnostic::on_unimplemented(
    message = "only a reset or a survey arc has a filter over all",
    label = "this arc does not take or read all",
    note = "a filter over all is handed every token and returns the ones to use, which \
            only an arc that takes or reads all can do: `ResetArc::new(p).filter_all(..)` or \
            `SurveyArc::new(p).filter_all(..)`; an arc of one token, or of a list, takes \
            a filter of one token, `.filter(Filter::function(\"name\", |t: &T| ..))`"
)]
pub trait FilterAllOnAll {}

/// The engine half of [`InputArcs`](crate::InputArcs): the erased
/// description of a tuple of inputs, in declaration order.
pub trait ArcTupleSealed {
    /// Appends one [`InputSpec`] per arc of every input position, in tuple
    /// order, so the builder can check the stamps, record the wiring, and
    /// keep the order the transition function's arguments are taken in.
    fn describe(&self, out: &mut Vec<InputSpec>);
}

/// The engine half of [`OutputPlaces`](crate::OutputPlaces): the erased
/// description of a tuple of output arcs, or of the struct of outputs that
/// `#[derive(Outputs)]` generates, in declaration order.
pub trait PlaceTupleSealed {
    /// Appends the place, its net, the arc's name and what it declares for
    /// each output arc.
    fn describe(&self, out: &mut Vec<OutputSpec>);

    /// Appends `(type id, type name)` for the token type of each output
    /// place.
    ///
    /// Static, because routing is resolved from types alone: the handles
    /// say which places a transition writes to, and this says what they
    /// hold, which is the half a payload type is matched against.
    fn describe_types(out: &mut Vec<(TypeId, &'static str)>);
}

/// One position of a tuple of outputs: an output arc of tokens, or one into a
/// quantitative place that leaves its amount to the transition function.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is no output arc of a tuple of outputs",
    label = "not an output arc with its name",
    note = "an output arc is a place with its name, `invoices.named(\"invoice\")`, or \
            `water.put_by_function().at_most(2.0).named(\"dissolved\")` for one whose amount the \
            transition function gives; an arc that puts a fixed amount stands beside the tuple: add \
            it on the transition, `.amount_arc(tank.put(1.0).named(\"mix\"))`",
    note = "a struct of outputs that `#[derive(Outputs)]` generated is the whole of a transition's \
            outputs, never a position of a tuple"
)]
pub trait OutputPosition {
    /// What a value of the position is made of: the token type of the arc's
    /// place, or [`GivenAmount`](crate::amount_given::GivenAmount).
    type Token: Send + Sync + 'static;

    /// The spec the builder records for the arc.
    fn spec(&self) -> OutputSpec;
}

/// Tuples of place handles, and nothing else: the outputs the routed form
/// resolves its payload types against.
///
/// A struct of outputs that `#[derive(Outputs)]` generated is
/// [`OutputPlaces`](crate::OutputPlaces) too, but it says where each field
/// of one struct goes, by name; the routed form is kept off it, so that a
/// struct that derives both `Routed` and `Outputs` is unambiguous: bound by
/// name where its own struct of outputs is the outputs, routed by type
/// where a tuple is.
pub trait TupleOfPlaces {}

/// The engine half of [`Accepts`](crate::Accepts): where one output field
/// goes, and how its value becomes tokens there.
pub trait AcceptsSealed<V> {
    /// The token type of its place.
    type Token;

    /// The spec of this output as the arc named `name`: its place, the
    /// place's net, and what it declares.
    fn spec(&self, name: String) -> OutputSpec;

    /// The handle of this output as the arc named `name`.
    fn arc_ref(&self, name: &str) -> OutputArcRef<Self::Token>;

    /// `(type id, type name)` of the tokens that place holds.
    fn token_type() -> (TypeId, &'static str);

    /// What the field's type tells of its tokens.
    fn shape() -> Shape;

    /// Appends `(target, token)` for every token `value` is worth, each
    /// addressed to output `index`.
    fn push(value: V, index: usize, out: &mut Produced);
}

/// The engine half of [`PositionalOutputs`](crate::PositionalOutputs):
/// turning a returned tuple into tokens tagged with their output index.
pub trait PositionalSealed<Out> {
    /// Appends `(target, token)` for every token this return value produced,
    /// element by element. The target is always an
    /// [`Index`](OutputTarget::Index): an element's position *is* its output
    /// arc's index.
    fn push_erased(self, out: &mut Produced);

    /// Appends what each element's type tells of its tokens, in order.
    fn shapes(out: &mut Vec<Shape>);
}

/// The engine half of [`IntoOutcome`](crate::IntoOutcome): turning whatever
/// the transition function returned into the one shape the engine lands.
pub trait OutcomeSealed<Out, M> {
    /// Resolves this output form against those output places, once, when the
    /// transition is declared.
    ///
    /// Only the routed form has anything to resolve; the others answer with
    /// an empty table. The `Err` is stashed by
    /// [`transition`](crate::NetBuilder::transition), which must stay
    /// infallible, and reported by
    /// [`build`](crate::NetBuilder::build), which knows the transition's
    /// name.
    fn routing() -> Result<RouteTable, Vec<RoutingProblem>>;

    /// What the type tells of the tokens along each output arc, in order,
    /// for the net to check against what each arc declares when it is
    /// built; empty for a form whose type tells nothing per arc.
    fn shapes() -> Vec<Shape>;

    /// Consumes the transition function's return value, sending each token
    /// along the output arc the form says it belongs to.
    fn into_outcome(self, routes: &RouteTable) -> ErasedOutcome;
}

/// The engine half of [`TransitionFn`](crate::TransitionFn): wrapping a
/// typed transition function into an erased one.
pub trait TransitionFnSealed<E, O, M> {
    /// Wraps this transition function, once, at declaration time. The
    /// wrapper extracts one argument per input position, each from as many
    /// erased inputs as the position described arcs, calls the function,
    /// and converts what it returns.
    ///
    /// The routing table is resolved here too, where the return type and the
    /// output places are both in scope, and captured by the wrapper, which
    /// is why no table is stored beside the transition. A table that cannot
    /// be resolved comes back as the second half of the pair, for
    /// [`build`](crate::NetBuilder::build) to refuse the net with.
    fn into_erased(self) -> (ErasedFn, Vec<RoutingProblem>);

    /// What the type of the outcome tells of each output arc's tokens:
    /// [`OutcomeSealed::shapes`] of the form the outputs are read from.
    fn shapes() -> Vec<Shape>;

    /// The name of the [placement function](crate::PlacementFunction)
    /// composed after this transition function, with that function's type,
    /// which tells two functions of one name apart; `None` for a transition
    /// function without one.
    fn placement_function(&self) -> Option<(String, TypeId)> {
        None
    }
}

/// What an input position hands an async function: the owned argument in
/// place of [`ArcSealed::Arg`], which borrows for one call. Written for
/// the arcs, a parameter and [`AskFiring`](crate::AskFiring), and not for
/// a struct of arcs.
pub trait AsyncArcSealed {
    /// The owned argument: a [`Loan`](crate::Loan) for a take,
    /// [`ReadLoan`](crate::ReadLoan) for a read, a list of either where a
    /// function on a thread is handed a list, a parameter's clone, or the
    /// firing.
    type Owned;

    /// Takes this position's argument out of the owned inputs.
    fn extract_owned(inputs: &mut OwnedCursor<'_>) -> Self::Owned;
}

/// The engine half of [`AsyncTransitionFn`](crate::AsyncTransitionFn):
/// wrapping a typed async function into an erased one, as
/// [`TransitionFnSealed`] wraps a function on a thread.
pub trait AsyncTransitionFnSealed<E, O, M> {
    /// Wraps this function, once, at declaration time, its routing
    /// resolved as [`TransitionFnSealed::into_erased`] resolves it.
    fn into_erased_async(self) -> (ErasedAsyncFn, Vec<RoutingProblem>);

    /// What the type of the outcome tells of each output arc's tokens.
    fn shapes() -> Vec<Shape>;

    /// The name and the type of the placement function composed after this
    /// function: [`TransitionFnSealed::placement_function`].
    fn placement_function(&self) -> Option<(String, TypeId)> {
        None
    }
}

/// The engine half of [`PlaceHandle`](crate::PlaceHandle): which place of
/// which net the handle names, whatever the place holds.
pub trait PlaceHandleSealed {
    /// `(place, net)` of the place this handle names.
    fn handle(&self) -> (PlaceId, NetId);
}

/// A handle whose place may be a port
/// ([`NetBuilder::port`](crate::NetBuilder::port)): any but a subnet
/// place's.
#[diagnostic::on_unimplemented(
    message = "a port is a place of tokens or a quantitative place, not `{Self}`",
    label = "names no place that may be a port",
    note = "a subnet place holds a net: mark the ports in the subnet's own definition"
)]
pub trait PortHandleSealed: PlaceHandleSealed {}

/// A handle whose place holds tokens, which a completion criterion's filter chooses
/// among.
#[diagnostic::on_unimplemented(
    message = "a completion criterion on a quantitative place has no filter",
    label = "a quantitative place holds an amount and no tokens for a filter to choose among"
)]
pub trait HoldsTokensSealed {}

/// The engine half of [`GuardFn`](crate::GuardFn): the function erased.
pub trait GuardFnSealed<Names, Args> {
    /// Wraps the function, once, when the guard is made: the wrapper takes
    /// each argument from the inputs, in the order of the names, and calls
    /// it.
    fn erase(self, names: Names) -> ErasedGuard;
}

/// The erased form of a designer's guard, asked of what it names, in the
/// order of its names.
pub(crate) type ErasedGuardFn = dyn Fn(&[GuardInput<'_>]) -> bool + Send + Sync;

/// A designer's guard erased: the names it asks for, what each argument
/// is, and the wrapper.
pub struct ErasedGuard {
    pub(crate) asks: Vec<String>,
    pub(crate) handed: Vec<Handed>,
    pub(crate) call: Arc<ErasedGuardFn>,
}

impl std::fmt::Debug for ErasedGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ErasedGuard")
            .field("asks", &self.asks)
            .finish_non_exhaustive()
    }
}

/// The engine half of [`PriorityFn`](crate::priority::PriorityFn): the
/// function erased, as a guard's is.
pub trait PriorityFnSealed<Names, Args> {
    /// Wraps the function, once, when the priority is made.
    fn erase(self, names: Names) -> ErasedPriority;
}

/// The erased form of a priority function, asked of what it names, in the
/// order of its names.
pub(crate) type ErasedPriorityFn = dyn Fn(&[GuardInput<'_>]) -> f64 + Send + Sync;

/// A priority function erased: the names it asks for, what each argument
/// is, and the wrapper.
pub struct ErasedPriority {
    pub(crate) asks: Vec<String>,
    pub(crate) handed: Vec<Handed>,
    pub(crate) call: Arc<ErasedPriorityFn>,
}

impl std::fmt::Debug for ErasedPriority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ErasedPriority")
            .field("asks", &self.asks)
            .finish_non_exhaustive()
    }
}

/// The engine half of [`SelectorFn`](crate::priority::SelectorFn): the
/// function erased, as a guard's is, the transitions offered handed first.
pub trait SelectorFnSealed<Names, Args> {
    /// Wraps the function, once, when the selector is made.
    fn erase(self, names: Names) -> ErasedSelector;
}

/// The erased form of a selector: handed the transitions offered and the
/// parameters it names, in the order of its names.
pub(crate) type ErasedSelectorFn = dyn Fn(&[crate::priority::Offered<'_>], &[GuardInput<'_>]) -> Option<crate::ids::TransitionId>
    + Send
    + Sync;

/// A selector erased: the parameters it asks for, what each argument is,
/// and the wrapper.
pub struct ErasedSelector {
    pub(crate) asks: Vec<String>,
    pub(crate) handed: Vec<Handed>,
    pub(crate) call: Arc<ErasedSelectorFn>,
}

impl std::fmt::Debug for ErasedSelector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ErasedSelector")
            .field("asks", &self.asks)
            .finish_non_exhaustive()
    }
}

/// The engine half of [`TimingFn`](crate::timing::TimingFn): the function
/// erased, as a guard's is, the start handed first.
pub trait TimingFnSealed<Names, Args> {
    /// Wraps the function, once, when the timing is made.
    fn erase(self, names: Names) -> ErasedTiming;
}

/// The erased form of a timing function: handed the start and the
/// parameters it names, in the order of its names.
pub(crate) type ErasedTimingFn = dyn Fn(crate::clock::SystemTime, &[GuardInput<'_>]) -> Option<crate::clock::SystemTime>
    + Send
    + Sync;

/// A timing function erased: the parameters it asks for, what each
/// argument is, and the wrapper.
pub struct ErasedTiming {
    pub(crate) asks: Vec<String>,
    pub(crate) handed: Vec<Handed>,
    pub(crate) call: Arc<ErasedTimingFn>,
}

impl std::fmt::Debug for ErasedTiming {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ErasedTiming")
            .field("asks", &self.asks)
            .finish_non_exhaustive()
    }
}

/// The engine half of [`WaitFn`](crate::timing::WaitFn): the function
/// erased, as a timing's is, the start and the number of the try handed
/// first.
pub trait WaitFnSealed<Names, Args> {
    /// Wraps the function, once, when the wait is made.
    fn erase(self, names: Names) -> ErasedWait;
}

/// The erased form of a designer's wait between tries: handed the start,
/// the number of the try that failed and the parameters it names, in the
/// order of its names.
pub(crate) type ErasedWaitFn = dyn Fn(crate::clock::SystemTime, u32, &[GuardInput<'_>]) -> Option<crate::clock::SystemTime>
    + Send
    + Sync;

/// A wait function erased: the parameters it asks for, what each argument
/// is, and the wrapper.
pub struct ErasedWait {
    pub(crate) asks: Vec<String>,
    pub(crate) handed: Vec<Handed>,
    pub(crate) call: Arc<ErasedWaitFn>,
}

impl std::fmt::Debug for ErasedWait {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ErasedWait")
            .field("asks", &self.asks)
            .finish_non_exhaustive()
    }
}

/// What one argument of a designer's guard is, or what one input hands a
/// guard: one value or a list, of one type.
#[derive(Clone, Copy, Debug)]
pub struct Handed {
    /// A list of tokens, `&[&T]`, rather than one value, `&T`.
    pub(crate) list: bool,
    /// `TypeId::of::<T>()`.
    pub(crate) type_id: TypeId,
    /// `std::any::type_name::<T>()`, for a refusal's message.
    pub(crate) type_name: &'static str,
}

/// One input a guard asks for, erased: one token or a parameter's value, or
/// a list of tokens, oldest first.
#[derive(Debug)]
pub enum GuardInput<'a> {
    /// One token, or a parameter's value.
    One(&'a dyn Any),
    /// A list of tokens, oldest first.
    Many(Vec<&'a dyn Any>),
}

/// What one argument of a designer's guard may be: `&T`, handed one token
/// or a parameter's value, or `&[&T]`, handed a list of tokens. Implemented
/// beside [`GuardFn`](crate::GuardFn), in `guard.rs`.
#[diagnostic::on_unimplemented(
    message = "a guard, a priority or a selector is handed `&T` or `&[&T]`, not `{Self}`",
    label = "a guard, a priority or a selector cannot take `{Self}`",
    note = "a guard or a priority is handed by reference what the transition function is handed \
            for an arc: `&T` for an arc that declares no list and for a parameter, `&[&T]` for an \
            arc that declares `list_of` or takes or reads all, oldest first; a selector names \
            parameters alone"
)]
pub trait GuardArg {
    /// The argument as the guard is handed it, borrowed for `'v`.
    type Of<'v>;

    /// What is gathered for this argument before the guard is called, that
    /// it borrows: a list's tokens are gathered into a `Vec` whose slice
    /// the guard is handed.
    type Gathered<'a>;

    /// What it is, for the build to check against what its input hands.
    fn handed() -> Handed;

    /// Takes the argument out of its input. The `expect`s cannot fire: the
    /// build checked the input against [`handed`](GuardArg::handed).
    fn gather<'a>(input: &GuardInput<'a>) -> Self::Gathered<'a>;

    /// The argument, borrowing what was gathered.
    fn view<'v>(gathered: &'v Self::Gathered<'_>) -> Self::Of<'v>;
}

// ----- the binding function ---------------------------------------------------

/// The engine half of [`BindingFn`](crate::BindingFn): the function erased.
pub trait BindingFnSealed<Names, Gives, Args, Answer> {
    /// Wraps the function, once, when the binding function is made: the
    /// wrapper takes each argument from the inputs, in the order of the
    /// names it asks for, calls it, and reads off its answer where each
    /// token it gives stands.
    fn erase(self, names: Names, gives: Gives) -> ErasedBinding;
}

/// The erased form of a binding function, asked of what it names, in the
/// order of its names: `None` where it says nothing can move, else what it
/// answered for each name it gives, in the order of its gives.
pub(crate) type ErasedBindingFn =
    dyn Fn(&[BindingInput<'_>]) -> Option<Vec<Answered>> + Send + Sync;

/// What a binding function answered for one name it gives.
#[derive(Clone, Debug, PartialEq)]
pub enum Answered {
    /// For an arc it decides, the address of each token, in the order
    /// answered. The engine finds each among the candidates it handed for that
    /// arc.
    Tokens(Vec<*const ()>),
    /// For an amount its transition's arcs name, the number.
    Amount(crate::AnyAmount),
}

/// What one element of a binding function's answer holds.
#[derive(Clone, Copy, Debug)]
pub enum Gives {
    /// Tokens of this type, `Vec<&T>`.
    Tokens(Handed),
    /// An amount, `i64` or `f64`.
    Amount(crate::quantity_place::QuantityKind),
}

/// A binding function erased: the names it asks for and gives, what each
/// argument is and each arc it gives holds, and the wrapper.
pub struct ErasedBinding {
    pub(crate) asks: Vec<String>,
    pub(crate) gives: Vec<String>,
    pub(crate) handed: Vec<BindingHanded>,
    pub(crate) given: Vec<Gives>,
    pub(crate) call: Arc<ErasedBindingFn>,
}

impl std::fmt::Debug for ErasedBinding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ErasedBinding")
            .field("asks", &self.asks)
            .field("gives", &self.gives)
            .finish_non_exhaustive()
    }
}

/// What one argument of a binding function is: as a guard's, one value or
/// a list of one type ([`Handed`]), or the candidates of an arc it decides.
#[derive(Clone, Copy, Debug)]
pub struct BindingHanded {
    /// The candidates of an arc it decides, `Candidates<'_, T>`.
    pub(crate) candidates: bool,
    /// Else one value, `&T`, or a list, `&[&T]`, and the type `T`.
    pub(crate) handed: Handed,
}

/// One input a binding function asks for, erased: one token, a parameter's
/// value or a place's level; a list of tokens, oldest first; or the
/// candidates of an arc it decides, oldest first, with its place's level.
#[derive(Debug)]
pub enum BindingInput<'a> {
    /// One token, a parameter's value, or the [`Level`](crate::Level) of an
    /// output arc's place.
    One(&'a dyn Any),
    /// A list of tokens, oldest first.
    Many(Vec<&'a dyn Any>),
    /// The candidates of an arc it decides, oldest first, and the level of
    /// its place.
    Candidates(Vec<&'a dyn Any>, crate::Level<i64>, (u32, Option<u32>)),
}

/// What one argument of a binding function may be: `&T` or `&[&T]`, as a
/// guard's, or [`Candidates<'_, T>`](crate::Candidates). Implemented beside
/// [`BindingFn`](crate::BindingFn), in `binding_function.rs`.
#[diagnostic::on_unimplemented(
    message = "a binding function is handed `&T`, `&[&T]` or `Candidates<'_, T>`, not `{Self}`",
    label = "a binding function cannot take `{Self}`",
    note = "a binding function is handed `Candidates<'_, T>` for each input arc it decides, \
            `&T` or `&[&T]` for an arc the engine picks, as a guard is, `&Level<i64>` for an \
            output arc, `&AmountArc<i64>` or `&AmountArc<f64>` for an arc at a quantitative \
            place and `&T` for a net parameter"
)]
pub trait BindingArg {
    /// The argument as the function is handed it, borrowed for `'v`.
    type Of<'v>;

    /// What is gathered for this argument before the function is called,
    /// that it borrows.
    type Gathered<'a>;

    /// What it is, for the build to check against what its input hands.
    fn handed() -> BindingHanded;

    /// Takes the argument out of its input. The `expect`s cannot fire: the
    /// build checked the input against [`handed`](BindingArg::handed).
    fn gather<'a>(input: &BindingInput<'a>) -> Self::Gathered<'a>;

    /// The argument, borrowing what was gathered.
    fn view<'v>(gathered: &'v Self::Gathered<'_>) -> Self::Of<'v>;
}

/// The arguments of a binding function together: a tuple of
/// [`BindingArg`]s, gathered and viewed as one.
pub trait BindingArgs {
    /// The arguments as the function is handed them, borrowed for `'v`.
    type Of<'v>;

    /// What is gathered for them before the function is called.
    type Gathered<'a>;

    /// What each is, in order.
    fn handed() -> Vec<BindingHanded>;

    /// Takes each argument out of its input, in order.
    fn gather<'a>(inputs: &[BindingInput<'a>]) -> Self::Gathered<'a>;

    /// The arguments, borrowing what was gathered.
    fn view<'v>(gathered: &'v Self::Gathered<'_>) -> Self::Of<'v>;
}

/// A function that can be called with the arguments `Args` borrowed for
/// `'v`, answering tokens borrowed for `'v`: what a binding function is for
/// every `'v`, so that the tokens it answers are those it was handed.
pub trait BindingCall<'v, Args: BindingArgs, Answer: BindingAnswer> {
    /// Calls it.
    fn call_with(&self, args: Args::Of<'v>) -> Option<Answer::Of<'v>>;
}

/// What a binding function answers for one name it gives: `Vec<&T>`, some
/// of the candidates it was handed for an arc, or an amount that arcs of its
/// transition name, an `i64` or an `f64`, as their places hold.
#[diagnostic::on_unimplemented(
    message = "a binding function answers `Vec<&T>` for an arc it decides and an `i64` or an \
               `f64` for an amount, not `{Self}`",
    label = "neither the tokens of an arc it decides nor an amount",
    note = "a binding function answers `Option` of a tuple, in the order of the names it gives: \
            for an arc a `Vec<&T>` of the candidates it was handed for that arc, and for an \
            amount named with `take_named` or `put_named` a number of its place's type"
)]
pub trait BindingGive {
    /// The tokens as answered, borrowed for `'v`, or the number.
    type Of<'v>;

    /// What it is, for the build to check against its name.
    fn given() -> Gives;

    /// It, erased.
    fn answered(of: Self::Of<'_>) -> Answered;
}

/// What a binding function answers where something can move: a tuple of
/// one [`BindingGive`] for each name it gives, in order.
pub trait BindingAnswer {
    /// The answer, borrowed for `'v`.
    type Of<'v>;

    /// What each element holds, in order.
    fn given() -> Vec<Gives>;

    /// Each element, erased.
    fn answered(of: Self::Of<'_>) -> Vec<Answered>;
}

/// The names a binding function gives, a tuple of one name for
/// each element of its answer `Answer`.
pub trait GivesNames<Answer> {
    /// The names, in order.
    fn names(self) -> Vec<String>;
}
