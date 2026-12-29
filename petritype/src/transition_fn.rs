//! Transition functions and outputs: the traits that let one `transition()`
//! call accept a closure of any shape, and check it against the declared
//! arcs and places.
//!
//! Three questions have to be answered at compile time:
//!
//! 1. Do the transition function's parameters match the input arcs?
//!    Answered by [`TransitionFn`], implemented for every arity from 0 to
//!    16.
//! 2. Does what the transition function returns match the output arcs?
//!    Answered by [`PositionalOutputs`], return position by return
//!    position, with [`IntoTokens`] deciding how many tokens one position
//!    is worth; a struct bound **by name** to the struct of outputs
//!    `#[derive(Outputs)]` generated for it, field by field, with
//!    [`Accepts`] deciding what may go where; or
//!    [`RoutedOutput`](crate::RoutedOutput), payload type by payload type.
//! 3. Is the return value an outcome at all? Answered by [`IntoOutcome`],
//!    which also recognises `Result` as failure rather than as data.
//!
//! A transition function with a [placement
//! function](crate::PlacementFunction) composed after it answers none of
//! question 2: it may return any type, which the placement function is
//! handed, and the [`Placement`] it answers names its output arcs itself
//! and is checked when its tokens land. The pair is a transition function
//! too, and the impls for it are written by the same arity macro.
//!
//! The answers are wrapped, once, into an
//! [`ErasedFn`](crate::erased::ErasedFn) at declaration time, so firing
//! costs no type juggling at all.

use std::any::{TypeId, type_name};
use std::error::Error;
use std::sync::Arc;

use crate::arc::{InputArc, OutputArc, OutputArcRef, OutputSpec};
use crate::arity::for_each_arity;
use crate::erased::{
    ErasedAsyncFn, ErasedFn, ErasedFuture, ErasedInputs, ErasedOutcome, ErasedOutput, OutputTarget,
    OwnedInputs, Produced, RouteTable, RoutingProblem,
};
use crate::error::Panicked;
use crate::ids::PlaceRef;
use crate::lent::{CarryOn, Out, PassOn};
use crate::placement::{Placement, WithPlacementFunction};
use crate::routing::{RouteSink, RouteSpec, RoutedOutput};
use crate::sealed::{
    AcceptsSealed, ArcSealed, OutcomeSealed, OutputPosition, PlaceTupleSealed, PositionalSealed,
    TransitionFnSealed, TupleOfPlaces,
};
use crate::wiring::{Emit, NamedOutputs};

pub mod marker {
    //! Type-level tags that tell the output forms apart.
    //!
    //! A transition function may return its outputs in more than one form,
    //! and the compiler picks the right reading by picking an impl. Two
    //! impls for the same return type would overlap, so each form carries a
    //! tag in the `Marker` parameter of [`IntoOutcome`](super::IntoOutcome)
    //! and [`TransitionFn`](super::TransitionFn), the trick Bevy's
    //! `IntoSystem` and axum's `Handler` use for the same reason.
    //!
    //! You never name these types: the compiler infers them. They are public
    //! because they appear in the traits' type arguments.

    use std::marker::PhantomData;

    /// The transition function returned a tuple: element *i* goes to output
    /// arc *i*.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub struct Positional;

    /// The transition function returned one value to be routed by type:
    /// each payload goes along the output arc its type fits, whatever order
    /// the outputs were declared in. See
    /// [`RoutedOutput`](crate::RoutedOutput).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub struct Routed;

    /// The transition function returned a struct wired by name: each field
    /// goes to the output the struct of outputs `#[derive(Outputs)]`
    /// generated for it wires to the same name. See
    /// [`Accepts`](crate::Accepts).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub struct Named;

    /// The transition function returned `Result<O, E>`, where `O` is itself
    /// an outcome in the form `M`. Failure wraps any other form rather than
    /// replacing it.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub struct Failing<M>(PhantomData<fn() -> M>);

    /// A [placement function](crate::PlacementFunction) composed after the
    /// transition function: the outputs are the
    /// [`Placement`](crate::Placement) it answers, whatever the transition
    /// function returned.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub struct Placed;

    /// A placement function composed after a transition function that
    /// returns its result directly.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub struct Plain;

    /// A placement function composed after a transition function that
    /// returns `Result<R, E>`: the placement function takes the `R`, and an
    /// `Err` fails the firing without calling it.
    ///
    /// The tag is what keeps the two wrapper impls apart: they differ only
    /// in the shape of the transition function's return type, which no
    /// where-clause of the other could rule in.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub struct Fallible;
}

/// What the type of a transition function's value for one output arc tells
/// of its tokens, read when the net is built to refuse an arc whose
/// declaration that type cannot keep to: how many it holds, and whether
/// every one is new.
///
/// Hidden: the engine's own reading of [`IntoTokens`], nameable only so
/// that the trait may carry it.
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    /// How many tokens a value of the type holds.
    pub(crate) holds: Holds,
    /// Whether the tokens it holds are new or passed on.
    pub(crate) kind: Kind,
}

/// How many tokens a value of a type holds, as its type tells: [`Shape`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Holds {
    /// Exactly one.
    One,
    /// None or one: an `Option`.
    NoneOrOne,
    /// Any number: a `Vec`.
    Several,
    /// The type does not say.
    Untold,
}

/// Whether the tokens a value of a type holds are new or passed on, as its
/// type tells: [`Shape`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// Every one is new: a token the transition function made, or one
    /// carried on.
    New,
    /// Every one is a token the firing took, passed on.
    PassedOn,
    /// The type does not say.
    Either,
}

impl Shape {
    /// A type that tells nothing, which only the landing checks.
    pub(crate) const UNTOLD: Shape = Shape {
        holds: Holds::Untold,
        kind: Kind::Either,
    };

    const fn of(holds: Holds, kind: Kind) -> Shape {
        Shape { holds, kind }
    }
}

/// How many tokens a transition function's value for one positional output
/// arc is worth.
///
/// For an output arc to a place of type `T`, the value may be:
///
/// - `T`, a [`PassOn<T>`], a [`CarryOn<T>`] or an [`Out<T>`]: exactly one
///   token;
/// - an `Option` of one of those: zero or one;
/// - a `Vec` of one of those: as many as it holds, in order.
///
/// The arc declares how many it carries ([`OutputArc`]): nothing for one,
/// `at_most(1)` for an `Option`, a count or a range for a `Vec`, and
/// `passing_on` for tokens passed on, never for new ones, a carried-on one
/// included. The net refuses, when it is built, an arc whose declaration
/// the value's type cannot keep to.
///
/// The place's type decides which reading applies, so there is no ambiguity
/// when `T` is itself an `Option` or a `Vec`: a value of type `Option<u32>`
/// feeding a `PlaceRef<Option<u32>>` is **one** token holding an `Option`,
/// while the same value feeding a `PlaceRef<u32>` is zero or one `u32`.
/// Several tokens into a `Vec<u32>` place therefore need a
/// `Vec<Vec<u32>>`.
#[diagnostic::on_unimplemented(
    message = "an output slot of type `{Self}` does not fit an output place of type `{T}`",
    label = "not `{T}`, `PassOn<{T}>` or `Out<{T}>`, or an `Option` or a `Vec` of one",
    note = "a positional output slot holds one token (`{T}`, `PassOn<{T}>` from a loan's \
            `pass_on()`, or `Out<{T}>`), zero or one (an `Option` of one) or many (a `Vec` of one)"
)]
pub trait IntoTokens<T> {
    /// Hands over each token this value produced, in order.
    ///
    /// `&mut dyn FnMut` rather than a generic sink: this is called once per
    /// output arc per firing, the work is a push into a `Vec`, and one
    /// indirection costs less than an impl per value type per arity.
    fn for_each_token(self, push: &mut dyn FnMut(Out<T>));

    /// What the type tells of the tokens a value of it holds, which the
    /// net checks against its arc's declaration when it is built: nothing,
    /// unless an impl says.
    #[doc(hidden)]
    const SHAPE: Shape = Shape::UNTOLD;
}

/// One value, one token.
impl<T> IntoTokens<T> for T {
    const SHAPE: Shape = Shape::of(Holds::One, Kind::New);

    fn for_each_token(self, push: &mut dyn FnMut(Out<T>)) {
        push(Out::New(self));
    }
}

/// Zero or one token: the value that says "maybe nothing came of it".
impl<T> IntoTokens<T> for Option<T> {
    const SHAPE: Shape = Shape::of(Holds::NoneOrOne, Kind::New);

    fn for_each_token(self, push: &mut dyn FnMut(Out<T>)) {
        if let Some(value) = self {
            push(Out::New(value));
        }
    }
}

/// As many tokens as the vector holds, in order.
impl<T> IntoTokens<T> for Vec<T> {
    const SHAPE: Shape = Shape::of(Holds::Several, Kind::New);

    fn for_each_token(self, push: &mut dyn FnMut(Out<T>)) {
        for value in self {
            push(Out::New(value));
        }
    }
}

/// A token passed on: one token, the one the transition function was lent.
impl<T> IntoTokens<T> for PassOn<T> {
    const SHAPE: Shape = Shape::of(Holds::One, Kind::PassedOn);

    fn for_each_token(self, push: &mut dyn FnMut(Out<T>)) {
        push(Out::PassedOn(self));
    }
}

/// Zero or one token passed on.
impl<T> IntoTokens<T> for Option<PassOn<T>> {
    const SHAPE: Shape = Shape::of(Holds::NoneOrOne, Kind::PassedOn);

    fn for_each_token(self, push: &mut dyn FnMut(Out<T>)) {
        if let Some(token) = self {
            push(Out::PassedOn(token));
        }
    }
}

/// Tokens passed on, in order: part of a list the transition function was
/// lent, or all of it.
impl<T> IntoTokens<T> for Vec<PassOn<T>> {
    const SHAPE: Shape = Shape::of(Holds::Several, Kind::PassedOn);

    fn for_each_token(self, push: &mut dyn FnMut(Out<T>)) {
        for token in self {
            push(Out::PassedOn(token));
        }
    }
}

/// A new token that carries on the nets of the one the transition function
/// was lent.
impl<T> IntoTokens<T> for CarryOn<T> {
    const SHAPE: Shape = Shape::of(Holds::One, Kind::New);

    fn for_each_token(self, push: &mut dyn FnMut(Out<T>)) {
        push(Out::CarriedOn(self));
    }
}

/// Zero or one token carried on.
impl<T> IntoTokens<T> for Option<CarryOn<T>> {
    const SHAPE: Shape = Shape::of(Holds::NoneOrOne, Kind::New);

    fn for_each_token(self, push: &mut dyn FnMut(Out<T>)) {
        if let Some(token) = self {
            push(Out::CarriedOn(token));
        }
    }
}

/// Tokens carried on, in order.
impl<T> IntoTokens<T> for Vec<CarryOn<T>> {
    const SHAPE: Shape = Shape::of(Holds::Several, Kind::New);

    fn for_each_token(self, push: &mut dyn FnMut(Out<T>)) {
        for token in self {
            push(Out::CarriedOn(token));
        }
    }
}

/// One token, new or passed on.
impl<T> IntoTokens<T> for Out<T> {
    const SHAPE: Shape = Shape::of(Holds::One, Kind::Either);

    fn for_each_token(self, push: &mut dyn FnMut(Out<T>)) {
        push(self);
    }
}

/// Zero or one token, new or passed on.
impl<T> IntoTokens<T> for Option<Out<T>> {
    const SHAPE: Shape = Shape::of(Holds::NoneOrOne, Kind::Either);

    fn for_each_token(self, push: &mut dyn FnMut(Out<T>)) {
        if let Some(token) = self {
            push(token);
        }
    }
}

/// Tokens new or passed on, in order.
impl<T> IntoTokens<T> for Vec<Out<T>> {
    const SHAPE: Shape = Shape::of(Holds::Several, Kind::Either);

    fn for_each_token(self, push: &mut dyn FnMut(Out<T>)) {
        for token in self {
            push(token);
        }
    }
}

/// A tuple of output arcs, `()` to sixteen of them, each a place with its
/// name ([`PlaceRef::named`]) and what it declares ([`OutputArc`]), or a
/// struct of outputs wired by name: a transition's outputs.
///
/// The tuple is positional, so its order is the order of the return
/// positions in what the transition function returns. A single output still
/// needs the trailing comma: `(count.named("count"),)`.
///
/// The struct is the one `#[derive(Outputs)]` generates for a struct the
/// transition function returns: the same field names, each wired to a place
/// that [`Accepts`] that field's type, the field naming the arc. It is the
/// whole of the outputs, never a position inside a tuple, and its fields
/// are the transition's output arcs in field order.
///
/// An arc into a quantitative place whose amount the function gives
/// ([`QuantityRef::put_by_function`](crate::QuantityRef::put_by_function))
/// stands beside those of tokens in either.
#[diagnostic::on_unimplemented(
    message = "a transition's outputs must be a tuple of output arcs",
    label = "not a tuple of output arcs",
    note = "write `(heavy.named(\"heavy\"), light.named(\"light\"))`, or `()` for a transition \
            that produces nothing; a single output needs the trailing comma: \
            `(count.named(\"count\"),)`",
    note = "or wire them by name: derive `Outputs` on the struct the transition function returns \
            and pass the `...Arcs` struct it generates, whole, as the outputs"
)]
pub trait OutputPlaces: PlaceTupleSealed {}

/// An output that can take a field of type `V` of a struct a transition
/// function returns: the bound on every field of the struct of outputs
/// `#[derive(Outputs)]` generates.
///
/// In a struct of outputs a field is a place handle, for an arc that
/// declares nothing, or an [`OutputArc::new`] with what the arc declares,
/// and the field's name is the output arc's: the arc puts the tokens the
/// field is worth at the back of its place. A place of type `T` takes a
/// field of type `T`, a [`PassOn<T>`], a [`CarryOn<T>`] or an [`Out<T>`]
/// (one token), an `Option` of one (zero or one) or a `Vec` of one (as many
/// as it holds), as a return position does ([`IntoTokens`]), and the
/// place's type decides which reading applies.
/// This trait is where another kind of output would be added (one that
/// replaces a place's token, or puts at the front) with an impl of its
/// own beside this one.
///
/// ```
/// use petritype::{Inputs, Launch, Lent, NetBuilder, OutputArc, Outputs, PassOn, TakeArc};
///
/// #[derive(Inputs)]
/// struct Parcel<'a> {
///     weight: Lent<'a, u32>,
/// }
///
/// // The library side: one field per output, no place in sight. A weight
/// // is passed on to one place or the other, as it was taken.
/// #[derive(Outputs)]
/// struct Weighed {
///     heavy: Option<PassOn<u32>>,
///     light: Option<PassOn<u32>>,
///     log: Vec<String>,
/// }
///
/// fn weigh(p: Parcel<'_>) -> Weighed {
///     let heavy = *p.weight > 10;
///     let log = vec![format!("weighed {}", *p.weight)];
///     let weight = p.weight.pass_on();
///     let (heavy, light) = if heavy { (Some(weight), None) } else { (None, Some(weight)) };
///     Weighed { heavy, light, log }
/// }
///
/// // The net side: each field wired to a place that accepts its type, with
/// // what the arc declares: the weight passed on, or not, to each of heavy
/// // and light, and one line of log.
/// let mut b = NetBuilder::new();
/// let inbox = b.place::<u32>("Inbox");
/// let heavy = b.place::<u32>("Heavy");
/// let light = b.place::<u32>("Light");
/// let log = b.place::<String>("Log");
/// b.seed(inbox, [30]);
/// b.transition(
///     "Weigh",
///     (ParcelArcs { weight: TakeArc::new(inbox) },),
///     WeighedArcs {
///         heavy: OutputArc::new(heavy).passing_on("weight").at_least(0),
///         light: OutputArc::new(light).passing_on("weight").at_least(0),
///         log: OutputArc::new(log).count(1),
///     },
///     weigh,
/// );
/// let mut net = b.build()?;
/// net.fire_with(None, Launch::WAIT)?;
/// assert_eq!((net.count(heavy.id()), net.count(light.id()), net.count(log.id())), (1, 0, 1));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot take a field of type `{V}`",
    label = "this output does not accept `{V}`",
    note = "an output place of type `T` takes a field of type `T`, `PassOn<T>` or `Out<T>` (one \
            token), an `Option` of one (zero or one) or a `Vec` of one (any number); one into a \
            quantitative place, `put_by_function()` with its most, takes a number of the place's \
            type, or an `Option` of one"
)]
pub trait Accepts<V>: AcceptsSealed<V> {}

/// The tokens go where every positional token goes: an index, the field's
/// position among the outputs, which the engine resolves to this place.
impl<T: Send + Sync + 'static, V: IntoTokens<T>> AcceptsSealed<V> for PlaceRef<T> {
    type Token = T;

    fn spec(&self, name: String) -> OutputSpec {
        OutputSpec {
            place: self.id(),
            net: self.net(),
            name,
            declared: Default::default(),
            left: None,
        }
    }

    fn arc_ref(&self, name: &str) -> OutputArcRef<T> {
        OutputArcRef::new(*self, name)
    }

    fn token_type() -> (TypeId, &'static str) {
        (TypeId::of::<T>(), type_name::<T>())
    }

    fn shape() -> Shape {
        V::SHAPE
    }

    fn push(value: V, index: usize, out: &mut Produced) {
        value.for_each_token(&mut |token| {
            out.push((OutputTarget::Index(index), ErasedOutput::from(token)));
        });
    }
}

/// `do_not_recommend`, so that a field of the wrong type is reported as
/// this trait's failure, which names the field's type and the place's,
/// rather than as the [`IntoTokens`] inside it.
#[diagnostic::do_not_recommend]
impl<T: Send + Sync + 'static, V: IntoTokens<T>> Accepts<V> for PlaceRef<T> {}

/// An output arc without a name, [`OutputArc::new`], takes a field as its
/// place does, with what it declares.
impl<T: Send + Sync + 'static, V: IntoTokens<T>> AcceptsSealed<V> for OutputArc<T, ()> {
    type Token = T;

    fn spec(&self, name: String) -> OutputSpec {
        self.spec_named(name)
    }

    fn arc_ref(&self, name: &str) -> OutputArcRef<T> {
        OutputArcRef::new(self.place(), name)
    }

    fn token_type() -> (TypeId, &'static str) {
        (TypeId::of::<T>(), type_name::<T>())
    }

    fn shape() -> Shape {
        V::SHAPE
    }

    fn push(value: V, index: usize, out: &mut Produced) {
        <PlaceRef<T> as AcceptsSealed<V>>::push(value, index, out);
    }
}

#[diagnostic::do_not_recommend]
impl<T: Send + Sync + 'static, V: IntoTokens<T>> Accepts<V> for OutputArc<T, ()> {}

/// What a transition function returns when its outputs are positional: a
/// tuple with one element per output arc.
///
/// Element *i* must be [`IntoTokens`] for output arc *i*'s token type, which is
/// what makes a wrong order between differently-typed places a compile error.
/// Two arcs into places of the *same* type, or into one place, are
/// distinguished only by order, and the author has to care anyway.
#[diagnostic::on_unimplemented(
    message = "a transition function must return one slot per output arc",
    label = "`{Self}` does not match the output arcs",
    note = "outputs `{Outputs}` want a tuple of that many slots, where slot i is `T`, \
            `Option<T>` or `Vec<T>` for the token type of output arc i",
    note = "a value that is not a tuple is routed by type instead: derive `Routed` on the enum \
            or struct you return, so that each payload goes along the output arc its type fits; \
            or wired by name: derive `Outputs` on the struct you return"
)]
pub trait PositionalOutputs<Outputs>: PositionalSealed<Outputs> {}

/// What a transition function may return.
///
/// One of the output forms, or `Result<Outputs, E>` of one. A `Result` always
/// means failure, never routing: a transition function that wants to send a
/// value to one place or another returns data that says so, not an `Err`.
///
/// The three forms are told apart by the return type, and the outputs:
///
/// - **positional**: a tuple, one return position per output arc,
///   matched by order ([`PositionalOutputs`]);
/// - **named**: a struct that derives `Outputs`, whose fields go to the
///   outputs of the same names in the struct of outputs generated for it
///   ([`Accepts`]), when that struct is the outputs;
/// - **routed**: a value that is not a tuple, matched by type
///   ([`RoutedOutput`](crate::RoutedOutput)), which is what
///   [`#[derive(Routed)]`](crate::Routed) implements, when the outputs are a
///   tuple.
///
/// A [`Placement`] is none of them: only a
/// [placement function](crate::PlacementFunction) answers one, and a
/// transition function that returns one does not compile, or, beside a
/// placement function, is refused when the net is built.
///
/// # How the output forms plug in
///
/// The `Marker` parameter is what keeps them from colliding. Positional
/// outputs are `impl<O: PositionalOutputs<Outputs>> IntoOutcome<Outputs,
/// marker::Positional> for O`, and named and routed ones the same shape
/// under [`marker::Named`] and [`marker::Routed`]. Because the tags differ,
/// none of the impls overlaps another, and the compiler picks the form by
/// picking the impl whose bounds hold. The routed impl asks for a tuple of
/// outputs, so that a struct that derives both `Routed` and `Outputs` is
/// read by name where its own struct of outputs is the outputs, and by type
/// where a tuple is. `Result` needs no new impl for any of them:
/// [`marker::Failing<M>`] carries the inner form's tag.
///
/// A transition function wrapped with
/// [`placement_function`](crate::PlacementFunction::placement_function)
/// adds nothing here: the wrapper is a *transition function* whose outputs
/// are the placement its placement function answers, so what the function
/// inside returns need not be an outcome at all.
#[diagnostic::on_unimplemented(
    message = "a transition function must return its outputs, or a `Result` of them",
    label = "`{Self}` is not a transition outcome",
    note = "positional: outputs `{Outputs}` want a tuple of that many slots, where slot i is \
            `T`, `Option<T>` or `Vec<T>` for the token type of output arc i, and `()` for no \
            outputs at all",
    note = "an output arc that leaves its amount to the transition function, `put_by_function()`, \
            wants a number of its place's type in its slot, or an `Option` of one",
    note = "named: the struct whose `#[derive(Outputs)]` generated the outputs' `...Arcs` \
            struct, each field going to the output of the same name",
    note = "routed: a value that is not a tuple, whose every payload goes along the output arc \
            its type fits. Derive `Routed` on the enum or struct you return",
    note = "any of these may be wrapped in `Result<_, E>` where \
            `E: std::error::Error + Send + Sync + 'static`; a `Result` always means failure, \
            never routing",
    note = "a `Placement` is answered by a placement function, never by a transition function: \
            return the value and declare `f.placement_function(\"name\", |value| \
            Placement::new().along(&arc, token))`, with each arc's handle from `arc_ref()`"
)]
pub trait IntoOutcome<Outputs, Marker>: OutcomeSealed<Outputs, Marker> {}

impl<Outputs, O: PositionalOutputs<Outputs>> OutcomeSealed<Outputs, marker::Positional> for O {
    /// Nothing to resolve: an element's index *is* its output arc's index.
    fn routing() -> Result<RouteTable, Vec<RoutingProblem>> {
        Ok(RouteTable::empty())
    }

    fn shapes() -> Vec<Shape> {
        let mut shapes = Vec::new();
        <O as PositionalSealed<Outputs>>::shapes(&mut shapes);
        shapes
    }

    fn into_outcome(self, _routes: &RouteTable) -> ErasedOutcome {
        let mut tokens = Vec::new();
        PositionalSealed::push_erased(self, &mut tokens);
        ErasedOutcome::Ok(tokens)
    }
}

impl<Outputs, O: PositionalOutputs<Outputs>> IntoOutcome<Outputs, marker::Positional> for O {}

/// The routed form: the payload types of what the transition function
/// returns are matched against the types of the output places, and each
/// emitted payload is tagged with the index that match gave it.
///
/// No overlap with the positional impl above, although both are written for a
/// bare `O`: the marker differs, and nothing implements both
/// [`PositionalOutputs`] (tuples only) and
/// [`RoutedOutput`](crate::RoutedOutput) (never a tuple).
impl<Outputs, O> OutcomeSealed<Outputs, marker::Routed> for O
where
    Outputs: OutputPlaces + TupleOfPlaces,
    O: RoutedOutput,
{
    fn routing() -> Result<RouteTable, Vec<RoutingProblem>> {
        let mut spec = RouteSpec::new();
        O::describe(&mut spec);
        let mut outputs = Vec::new();
        <Outputs as PlaceTupleSealed>::describe_types(&mut outputs);
        RouteTable::resolve(spec.payloads(), &outputs)
    }

    /// Nothing told: how many payloads go along each arc is the value's to
    /// say, and a hand-written routed output may emit anything.
    fn shapes() -> Vec<Shape> {
        Vec::new()
    }

    fn into_outcome(self, routes: &RouteTable) -> ErasedOutcome {
        let mut tokens = Vec::new();
        self.emit(&mut RouteSink::new(routes, &mut tokens));
        ErasedOutcome::Ok(tokens)
    }
}

impl<Outputs, O> IntoOutcome<Outputs, marker::Routed> for O
where
    Outputs: OutputPlaces + TupleOfPlaces,
    O: RoutedOutput,
{
}

/// The named form: a struct whose fields are wired by name to the struct of
/// outputs `#[derive(Outputs)]` generated for it, which is what implements
/// [`NamedOutputs`] for the pair.
///
/// No overlap with the positional and routed impls: the marker differs.
/// The struct of outputs lists its fields as the transition's output arcs,
/// in field order, so the tokens of field *i* go to output *i*, the arc
/// named for that field.
impl<Outputs, O: NamedOutputs<Outputs>> OutcomeSealed<Outputs, marker::Named> for O {
    /// Nothing to resolve: a field's position among the outputs is known.
    fn routing() -> Result<RouteTable, Vec<RoutingProblem>> {
        Ok(RouteTable::empty())
    }

    fn shapes() -> Vec<Shape> {
        let mut shapes = Vec::new();
        <O as NamedOutputs<Outputs>>::shapes(&mut shapes);
        shapes
    }

    fn into_outcome(self, _routes: &RouteTable) -> ErasedOutcome {
        let mut tokens = Vec::new();
        self.emit(&mut Emit::new(&mut tokens));
        ErasedOutcome::Ok(tokens)
    }
}

impl<Outputs, O: NamedOutputs<Outputs>> IntoOutcome<Outputs, marker::Named> for O {}

impl<Outputs, O, E, M> OutcomeSealed<Outputs, marker::Failing<M>> for Result<O, E>
where
    O: IntoOutcome<Outputs, M>,
    E: Error + Send + Sync + 'static,
{
    /// The inner form's resolution: wrapping outputs in a `Result` says
    /// nothing about where they go.
    fn routing() -> Result<RouteTable, Vec<RoutingProblem>> {
        <O as OutcomeSealed<Outputs, M>>::routing()
    }

    fn shapes() -> Vec<Shape> {
        <O as OutcomeSealed<Outputs, M>>::shapes()
    }

    fn into_outcome(self, routes: &RouteTable) -> ErasedOutcome {
        match self {
            Ok(outputs) => OutcomeSealed::into_outcome(outputs, routes),
            // Erased here, at the arc of the typed API, so that the engine
            // and the event log speak one error type whatever transition
            // functions return.
            Err(error) => ErasedOutcome::Err(Arc::new(error)),
        }
    }
}

impl<Outputs, O, E, M> IntoOutcome<Outputs, marker::Failing<M>> for Result<O, E>
where
    O: IntoOutcome<Outputs, M>,
    E: Error + Send + Sync + 'static,
{
}

/// A closure that can be a transition function, given those input arcs and
/// those output places.
///
/// Implemented for every `Fn` of arity 0 to 16 whose parameters are what
/// the arcs produce and whose return value is an [`IntoOutcome`]. The
/// transition function is `Fn`, so it keeps no state between firings: what
/// must be remembered is a token, which a save holds and a drawing shows.
/// It may still hold what is not the net's state, such as a connection or a
/// cache, behind a lock or an atomic. It is `Send + Sync + 'static`,
/// because it may run on another thread and the net itself must stay `Send
/// + Sync`.
///
/// It is also implemented for such a closure with a
/// [placement function](crate::PlacementFunction) composed after it: a
/// [`WithPlacementFunction`], which is a transition function of the same
/// arity whose outputs are the [`Placement`] the *function* answers. The
/// function takes the transition function's result, of any type, or, when
/// the transition function returns `Result<R, E>`, the `R` inside an `Ok`.
/// A transition function whose result is itself a `Placement` is refused
/// when the net is built
/// ([`BuildError::TransitionFunctionGivesPlacement`](crate::BuildError::TransitionFunctionGivesPlacement)).
///
/// `Marker` is inferred; see [`marker`].
#[diagnostic::on_unimplemented(
    message = "transition function parameters do not match its input arcs",
    label = "this transition function cannot be called with what `{Arcs}` produces",
    note = "one parameter per input, in order: `TakeArc` gives `Lent<T>`, `ResetArc` gives \
            `Vec<Lent<T>>`, `ReadArc` gives `&T` and `SurveyArc` gives `Vec<&T>`, whatever their \
            filter, least or reach; `Param::<T>::named(..)` gives `T`; a struct of arcs from `#[derive(Inputs)]` gives the \
            struct it was derived from",
    note = "with `.placement_function(\"name\", f)`, the placement function `f` takes exactly \
            what the transition function returns (the value inside the `Ok` if that is a \
            `Result`) and answers a `Placement`, and nothing else",
    note = "a transition function must be `Fn` and `Send + Sync + 'static`: it keeps no state \
            between firings, so what it must remember is a token, and it captures an `Arc`, a \
            `Mutex` or an atomic rather than an `Rc` or a `RefCell`"
)]
pub trait TransitionFn<Arcs, Outputs, Marker>: TransitionFnSealed<Arcs, Outputs, Marker> {}

/// [`RoutingProblem::TransitionFunctionGivesPlacement`] where `R`, what a
/// transition function with a placement function returns, is a
/// [`Placement`]: only a placement function gives one. A bound cannot
/// refuse one type and accept every other, so the type is compared here and
/// the net refused when it is built.
fn gives_placement<R: 'static>() -> Vec<RoutingProblem> {
    let gives = TypeId::of::<R>() == TypeId::of::<Placement>();
    gives
        .then_some(RoutingProblem::TransitionFunctionGivesPlacement)
        .into_iter()
        .collect()
}

/// What the placement function `place` answers for `value`, what the
/// transition function returned, as the firing's outcome. Its panic is
/// caught here, within the catch around the transition function, so that
/// the firing fails of the placement function's kind wherever the two run:
/// inline, on a thread, in a run's worker or in an async function's task.
/// [`AssertUnwindSafe`] for the transition function's reason: the function
/// is `Fn` and keeps no state between firings, and `value` is owned here
/// and dropped with the unwind.
///
/// [`AssertUnwindSafe`]: std::panic::AssertUnwindSafe
fn placed<R, G: Fn(R) -> Placement>(place: &G, value: R) -> ErasedOutcome {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| place(value))) {
        Ok(placement) => ErasedOutcome::Ok(placement.into_produced()),
        Err(payload) => ErasedOutcome::PlacementPanicked(Panicked::from_payload(payload)),
    }
}

/// The heart of declaring a transition: three impls per input arity.
/// They cover a bare closure, and a closure with a
/// [placement function](crate::PlacementFunction) composed after it, whose
/// transition function returns its result either directly or in a `Result`.
///
/// The marker is `(M, R)` for a bare transition function (the outcome form
/// and the transition function's return type), because an impl may not
/// leave a type parameter to be pinned by a where clause alone, and `R`
/// appears only in the `Fn` bound. Putting it in the marker constrains it
/// and costs nothing: the compiler infers the whole marker at the call
/// site.
///
/// The wrapped forms need the same trick, so their marker is
/// `(marker::Placed, R, tag)`: `R` is what the transition function returns,
/// and the tag is [`marker::Plain`] or [`marker::Fallible`]. The two tags
/// exist because the impls differ only in the *shape* of `R` (`R` against
/// `Result<R, E>`), which coherence cannot see, since a `Result` is a
/// perfectly good `R`. With different tags the impls cannot overlap, and at
/// a call site the compiler discards whichever one the placement function's
/// own parameter type contradicts: a function taking `Ball` rules out the
/// fallible reading of a transition function returning `Ball`, and a
/// function taking `Ball` after a transition function returning
/// `Result<Ball, E>` rules out the plain one. That is also why the crate
/// asks for annotated closure parameters: an unannotated `|ball|` leaves
/// nothing to choose by.
macro_rules! impl_transition_fn {
    ($(($t:ident, $r:ident, $i:tt)),*) => {
        impl<F, R, M, Outputs, $($t,)*> TransitionFnSealed<($($t,)*), Outputs, (M, R)> for F
        where
            $($t: InputArc,)*
            F: for<'a> Fn($(<$t as ArcSealed>::Arg<'a>,)*) -> R + Send + Sync + 'static,
            R: IntoOutcome<Outputs, M>,
        {
            #[allow(unused_mut, unused_variables)]
            fn into_erased(self) -> (ErasedFn, Vec<RoutingProblem>) {
                // Resolved here, the one place where the return type and the
                // output places are both known, and then captured: firing
                // looks an index up and no more. An unresolvable table is
                // replaced by an empty one and reported, because
                // `transition()` cannot fail and the net will not build.
                let (routes, problems) = match <R as OutcomeSealed<Outputs, M>>::routing() {
                    Ok(routes) => (routes, Vec::new()),
                    Err(problems) => (RouteTable::empty(), problems),
                };
                let erased: ErasedFn = Arc::new(move |mut inputs: ErasedInputs<'_>| {
                    // One argument per position, each taking from the one
                    // cursor as many inputs as it described arcs, in
                    // declaration order. The items borrow the inputs rather
                    // than the cursor, so a `&mut` argument may still be
                    // alive when the next one is taken.
                    let mut cursor = inputs.cursor();
                    let returned = (self)($(<$t as ArcSealed>::extract(&mut cursor),)*);
                    cursor.finish();
                    OutcomeSealed::into_outcome(returned, &routes)
                });
                (erased, problems)
            }

            fn shapes() -> Vec<Shape> {
                <R as OutcomeSealed<Outputs, M>>::shapes()
            }
        }

        impl<F, R, M, Outputs, $($t,)*> TransitionFn<($($t,)*), Outputs, (M, R)> for F
        where
            $($t: InputArc,)*
            F: for<'a> Fn($(<$t as ArcSealed>::Arg<'a>,)*) -> R + Send + Sync + 'static,
            R: IntoOutcome<Outputs, M>,
        {
        }

        // ----- the same transition function, with a placement function
        // after it ----------

        impl<F, G, R, Outputs, $($t,)*>
            TransitionFnSealed<($($t,)*), Outputs, (marker::Placed, R, marker::Plain)>
            for WithPlacementFunction<F, G>
        where
            $($t: InputArc,)*
            F: for<'a> Fn($(<$t as ArcSealed>::Arg<'a>,)*) -> R + Send + Sync + 'static,
            G: Fn(R) -> Placement + Send + Sync + 'static,
            R: 'static,
        {
            #[allow(unused_mut, unused_variables)]
            fn into_erased(self) -> (ErasedFn, Vec<RoutingProblem>) {
                // Nothing to resolve: a placement names its arcs from data,
                // and is checked when the firing lands.
                let erased: ErasedFn = Arc::new(move |mut inputs: ErasedInputs<'_>| {
                    let mut cursor = inputs.cursor();
                    let returned = (self.function)($(<$t as ArcSealed>::extract(&mut cursor),)*);
                    cursor.finish();
                    // Both halves run in flight, so the placement runs
                    // wherever the transition function ran (off-thread in
                    // concurrent mode).
                    placed(&self.place, returned)
                });
                (erased, gives_placement::<R>())
            }

            /// Nothing told: a firing names its arcs from data.
            fn shapes() -> Vec<Shape> {
                Vec::new()
            }

            fn placement_function(&self) -> Option<(String, TypeId)> {
                Some(self.named())
            }
        }

        #[diagnostic::do_not_recommend]
        impl<F, G, R, Outputs, $($t,)*>
            TransitionFn<($($t,)*), Outputs, (marker::Placed, R, marker::Plain)>
            for WithPlacementFunction<F, G>
        where
            $($t: InputArc,)*
            F: for<'a> Fn($(<$t as ArcSealed>::Arg<'a>,)*) -> R + Send + Sync + 'static,
            G: Fn(R) -> Placement + Send + Sync + 'static,
            R: 'static,
        {
        }

        impl<F, G, R, E, Outputs, $($t,)*>
            TransitionFnSealed<($($t,)*), Outputs, (marker::Placed, Result<R, E>, marker::Fallible)>
            for WithPlacementFunction<F, G>
        where
            $($t: InputArc,)*
            F: for<'a> Fn($(<$t as ArcSealed>::Arg<'a>,)*) -> Result<R, E>
                + Send + Sync + 'static,
            G: Fn(R) -> Placement + Send + Sync + 'static,
            R: 'static,
            E: Error + Send + Sync + 'static,
        {
            #[allow(unused_mut, unused_variables)]
            fn into_erased(self) -> (ErasedFn, Vec<RoutingProblem>) {
                let erased: ErasedFn = Arc::new(move |mut inputs: ErasedInputs<'_>| {
                    let mut cursor = inputs.cursor();
                    let returned = (self.function)($(<$t as ArcSealed>::extract(&mut cursor),)*);
                    cursor.finish();
                    match returned {
                        Ok(value) => placed(&self.place, value),
                        // A failure is a failure whatever would have placed
                        // it: the placement function is not called at all,
                        // because there is no result to place.
                        Err(error) => ErasedOutcome::Err(Arc::new(error)),
                    }
                });
                (erased, gives_placement::<R>())
            }

            fn shapes() -> Vec<Shape> {
                Vec::new()
            }

            fn placement_function(&self) -> Option<(String, TypeId)> {
                Some(self.named())
            }
        }

        #[diagnostic::do_not_recommend]
        impl<F, G, R, E, Outputs, $($t,)*>
            TransitionFn<($($t,)*), Outputs, (marker::Placed, Result<R, E>, marker::Fallible)>
            for WithPlacementFunction<F, G>
        where
            $($t: InputArc,)*
            F: for<'a> Fn($(<$t as ArcSealed>::Arg<'a>,)*) -> Result<R, E>
                + Send + Sync + 'static,
            G: Fn(R) -> Placement + Send + Sync + 'static,
            R: 'static,
            E: Error + Send + Sync + 'static,
        {
        }
    };
}

for_each_arity!(impl_transition_fn);

/// A closure that can be a transition's async function, given those input
/// arcs and those output places: what
/// [`NetBuilder::transition_async`](crate::NetBuilder::transition_async)
/// takes.
///
/// Implemented for every `Fn` of arity 0 to 16 whose parameters are what
/// the arcs hand an async function, owned, and that returns a future whose
/// output is an [`IntoOutcome`], and for such a closure, its future's output
/// of any type, with a [placement function](crate::PlacementFunction)
/// composed after it, which is never async and runs in the same task once
/// the future's value is ready; an output that is itself a [`Placement`] is
/// refused when the net is built. The closure is `Fn + Send + Sync + 'static`, so
/// it keeps no state, and its future owns all it uses (`'static`) and is
/// `Send`, on every target.
///
/// `Marker` is inferred; see [`marker`].
#[diagnostic::on_unimplemented(
    message = "an async function's parameters or its future do not fit its arcs",
    label = "this cannot be the async function of `{Arcs}`",
    note = "one parameter per input, in order, each owned: `TakeArc` gives `Loan<T>`, \
            `ResetArc` and `TakeArc::list_of` give `Vec<Loan<T>>`, `ReadArc` gives \
            `ReadLoan<T>`, `SurveyArc` and `ReadArc::list_of` give `Vec<ReadLoan<T>>`, \
            `Param::<T>::named(..)` gives `T` and `AskFiring` gives `FiringInfo`; a struct of \
            arcs is not taken",
    note = "the closure returns a future, usually `async move {{ .. }}`, that owns all it uses and \
            is `Send`, and whose output is the transition's outputs, or a `Result` of them",
    note = "with `.placement_function(\"name\", f)`, the placement function `f` is never async: \
            it takes exactly what the future gives (the value inside the `Ok` if that is a \
            `Result`) and answers a `Placement`",
    note = "the closure is `Fn + Send + Sync + 'static`: it keeps no state between firings"
)]
pub trait AsyncTransitionFn<Arcs, Outputs, Marker>:
    crate::sealed::AsyncTransitionFnSealed<Arcs, Outputs, Marker>
{
}

/// The async twin of [`impl_transition_fn`]: three impls per input arity, a bare
/// closure and a closure with a placement function after it, plain or
/// fallible. The future's type and its output are in the marker,
/// as the transition function's return type is in [`impl_transition_fn`]'s.
macro_rules! impl_async_transition_fn {
    ($(($t:ident, $r:ident, $i:tt)),*) => {
        impl<F, Fut, R, M, Outputs, $($t,)*>
            crate::sealed::AsyncTransitionFnSealed<($($t,)*), Outputs, (M, R, Fut)> for F
        where
            $($t: InputArc + crate::sealed::AsyncArcSealed,)*
            F: Fn($(<$t as crate::sealed::AsyncArcSealed>::Owned,)*) -> Fut
                + Send + Sync + 'static,
            Fut: std::future::Future<Output = R> + Send + 'static,
            R: IntoOutcome<Outputs, M>,
        {
            #[allow(unused_mut, unused_variables)]
            fn into_erased_async(self) -> (ErasedAsyncFn, Vec<RoutingProblem>) {
                let (routes, problems) = match <R as OutcomeSealed<Outputs, M>>::routing() {
                    Ok(routes) => (routes, Vec::new()),
                    Err(problems) => (RouteTable::empty(), problems),
                };
                let routes = Arc::new(routes);
                let erased: ErasedAsyncFn = Arc::new(move |mut inputs: OwnedInputs| {
                    let mut cursor = inputs.cursor();
                    let future = (self)(
                        $(<$t as crate::sealed::AsyncArcSealed>::extract_owned(&mut cursor),)*
                    );
                    cursor.finish();
                    let routes = Arc::clone(&routes);
                    let erased: ErasedFuture = Box::pin(async move {
                        OutcomeSealed::into_outcome(future.await, &routes)
                    });
                    erased
                });
                (erased, problems)
            }

            fn shapes() -> Vec<Shape> {
                <R as OutcomeSealed<Outputs, M>>::shapes()
            }
        }

        impl<F, Fut, R, M, Outputs, $($t,)*>
            AsyncTransitionFn<($($t,)*), Outputs, (M, R, Fut)> for F
        where
            $($t: InputArc + crate::sealed::AsyncArcSealed,)*
            F: Fn($(<$t as crate::sealed::AsyncArcSealed>::Owned,)*) -> Fut
                + Send + Sync + 'static,
            Fut: std::future::Future<Output = R> + Send + 'static,
            R: IntoOutcome<Outputs, M>,
        {
        }

        impl<F, G, Fut, R, Outputs, $($t,)*>
            crate::sealed::AsyncTransitionFnSealed<
                ($($t,)*),
                Outputs,
                (marker::Placed, R, Fut, marker::Plain),
            >
            for WithPlacementFunction<F, G>
        where
            $($t: InputArc + crate::sealed::AsyncArcSealed,)*
            F: Fn($(<$t as crate::sealed::AsyncArcSealed>::Owned,)*) -> Fut
                + Send + Sync + 'static,
            Fut: std::future::Future<Output = R> + Send + 'static,
            G: Fn(R) -> Placement + Send + Sync + 'static,
            R: 'static,
        {
            #[allow(unused_mut, unused_variables)]
            fn into_erased_async(self) -> (ErasedAsyncFn, Vec<RoutingProblem>) {
                let WithPlacementFunction { function, place, .. } = self;
                let place = Arc::new(place);
                let erased: ErasedAsyncFn = Arc::new(move |mut inputs: OwnedInputs| {
                    let mut cursor = inputs.cursor();
                    let future = (function)(
                        $(<$t as crate::sealed::AsyncArcSealed>::extract_owned(&mut cursor),)*
                    );
                    cursor.finish();
                    let place = Arc::clone(&place);
                    // The placement function runs in the same task, right
                    // after the function's value is ready.
                    let erased: ErasedFuture =
                        Box::pin(async move { placed(&*place, future.await) });
                    erased
                });
                (erased, gives_placement::<R>())
            }

            fn shapes() -> Vec<Shape> {
                Vec::new()
            }

            fn placement_function(&self) -> Option<(String, TypeId)> {
                Some(self.named())
            }
        }

        #[diagnostic::do_not_recommend]
        impl<F, G, Fut, R, Outputs, $($t,)*>
            AsyncTransitionFn<($($t,)*), Outputs, (marker::Placed, R, Fut, marker::Plain)>
            for WithPlacementFunction<F, G>
        where
            $($t: InputArc + crate::sealed::AsyncArcSealed,)*
            F: Fn($(<$t as crate::sealed::AsyncArcSealed>::Owned,)*) -> Fut
                + Send + Sync + 'static,
            Fut: std::future::Future<Output = R> + Send + 'static,
            G: Fn(R) -> Placement + Send + Sync + 'static,
            R: 'static,
        {
        }

        impl<F, G, Fut, R, E, Outputs, $($t,)*>
            crate::sealed::AsyncTransitionFnSealed<
                ($($t,)*),
                Outputs,
                (marker::Placed, Result<R, E>, Fut, marker::Fallible),
            >
            for WithPlacementFunction<F, G>
        where
            $($t: InputArc + crate::sealed::AsyncArcSealed,)*
            F: Fn($(<$t as crate::sealed::AsyncArcSealed>::Owned,)*) -> Fut
                + Send + Sync + 'static,
            Fut: std::future::Future<Output = Result<R, E>> + Send + 'static,
            G: Fn(R) -> Placement + Send + Sync + 'static,
            R: 'static,
            E: Error + Send + Sync + 'static,
        {
            #[allow(unused_mut, unused_variables)]
            fn into_erased_async(self) -> (ErasedAsyncFn, Vec<RoutingProblem>) {
                let WithPlacementFunction { function, place, .. } = self;
                let place = Arc::new(place);
                let erased: ErasedAsyncFn = Arc::new(move |mut inputs: OwnedInputs| {
                    let mut cursor = inputs.cursor();
                    let future = (function)(
                        $(<$t as crate::sealed::AsyncArcSealed>::extract_owned(&mut cursor),)*
                    );
                    cursor.finish();
                    let place = Arc::clone(&place);
                    let erased: ErasedFuture = Box::pin(async move {
                        match future.await {
                            Ok(value) => placed(&*place, value),
                            // No result to place: the function is not called.
                            Err(error) => ErasedOutcome::Err(Arc::new(error)),
                        }
                    });
                    erased
                });
                (erased, gives_placement::<R>())
            }

            fn shapes() -> Vec<Shape> {
                Vec::new()
            }

            fn placement_function(&self) -> Option<(String, TypeId)> {
                Some(self.named())
            }
        }

        #[diagnostic::do_not_recommend]
        impl<F, G, Fut, R, E, Outputs, $($t,)*>
            AsyncTransitionFn<
                ($($t,)*),
                Outputs,
                (marker::Placed, Result<R, E>, Fut, marker::Fallible),
            >
            for WithPlacementFunction<F, G>
        where
            $($t: InputArc + crate::sealed::AsyncArcSealed,)*
            F: Fn($(<$t as crate::sealed::AsyncArcSealed>::Owned,)*) -> Fut
                + Send + Sync + 'static,
            Fut: std::future::Future<Output = Result<R, E>> + Send + 'static,
            G: Fn(R) -> Placement + Send + Sync + 'static,
            R: 'static,
            E: Error + Send + Sync + 'static,
        {
        }
    };
}

for_each_arity!(impl_async_transition_fn);

/// An output arc of tokens is a position of a tuple of outputs.
impl<T: Send + Sync + 'static> OutputPosition for OutputArc<T> {
    type Token = T;

    fn spec(&self) -> OutputSpec {
        OutputArc::spec(self)
    }
}

/// One impl per output arity, for both the place tuple and the value tuple
/// that fills it.
macro_rules! impl_outputs {
    ($(($t:ident, $r:ident, $i:tt)),*) => {
        impl<$($t: OutputPosition,)*> PlaceTupleSealed for ($($t,)*) {
            #[allow(unused_variables, non_snake_case)]
            fn describe(&self, out: &mut Vec<OutputSpec>) {
                let ($($t,)*) = self;
                $(out.push($t.spec());)*
            }

            #[allow(unused_variables)]
            fn describe_types(out: &mut Vec<(TypeId, &'static str)>) {
                $(out.push((TypeId::of::<$t::Token>(), type_name::<$t::Token>()));)*
            }
        }

        impl<$($t: OutputPosition,)*> OutputPlaces for ($($t,)*) {}

        impl<$($t: Send + Sync + 'static,)*> TupleOfPlaces for ($(OutputArc<$t>,)*) {}

        impl<$($t,)* $($r,)*> PositionalSealed<($($t,)*)> for ($($r,)*)
        where
            $($t: OutputPosition,)*
            $($r: IntoTokens<$t::Token>,)*
        {
            #[allow(unused_variables, non_snake_case)]
            fn push_erased(self, out: &mut Produced) {
                let ($($r,)*) = self;
                $(
                    $r.for_each_token(&mut |token| {
                        out.push((OutputTarget::Index($i), ErasedOutput::from(token)))
                    });
                )*
            }

            #[allow(unused_variables)]
            fn shapes(out: &mut Vec<Shape>) {
                $(out.push(<$r as IntoTokens<$t::Token>>::SHAPE);)*
            }
        }

        impl<$($t,)* $($r,)*> PositionalOutputs<($($t,)*)> for ($($r,)*)
        where
            $($t: OutputPosition,)*
            $($r: IntoTokens<$t::Token>,)*
        {
        }
    };
}

for_each_arity!(impl_outputs);

/// What the tests below hand a transition function, and read off what it
/// returns, without a net: tokens taken by a firing, and the new tokens of
/// an outcome.
#[cfg(test)]
pub(crate) mod handed {
    use crate::erased::{ErasedInput, ErasedOutput, TakenToken};
    use crate::ids::NetId;
    use crate::lent::Ticket;
    use crate::place::ErasedToken;

    /// One token a firing took, lent as a take arc's argument: the `n`th
    /// of a firing of no net.
    pub(crate) fn taken(value: &mut ErasedToken, n: usize) -> TakenToken<'_> {
        TakenToken {
            value,
            carried: false,
            ticket: Ticket {
                net: NetId(u64::MAX),
                firing: crate::ids::FiringId::FIRST,
                token: n,
            },
        }
    }

    /// [`taken`] as one argument.
    pub(crate) fn take(value: &mut ErasedToken, n: usize) -> ErasedInput<'_> {
        ErasedInput::Taken(taken(value, n))
    }

    /// A new token an outcome holds.
    ///
    /// # Panics
    ///
    /// For a token passed on.
    pub(crate) fn new(output: &ErasedOutput) -> &ErasedToken {
        match output {
            ErasedOutput::New(value) => value,
            ErasedOutput::PassedOn(ticket, _) => panic!("a token passed on, {ticket:?}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arc::InputArcs;
    use crate::erased::ErasedInput;
    use crate::ids::{Family, NetId, PlaceId};
    use crate::place::ErasedToken;
    use crate::{Lent, ReadArc, ResetArc, TakeArc};

    use super::handed::{new, take, taken};

    /// Wraps a transition function exactly as `NetBuilder::transition`
    /// does, without needing a net: the tuples are only there to pin the
    /// type parameters. Panics on a routing problem, which the tests that
    /// expect one ask for with [`routing_of`] instead.
    fn erase<Arcs, Outputs, M, F>(_inputs: Arcs, _outputs: Outputs, function: F) -> ErasedFn
    where
        Arcs: InputArcs,
        Outputs: OutputPlaces,
        F: TransitionFn<Arcs, Outputs, M>,
    {
        let (function, problems) = TransitionFnSealed::into_erased(function);
        assert_eq!(problems, [], "this function's outputs resolve");
        function
    }

    /// What resolving this transition function's return type against those
    /// output places found, without a net and without firing.
    fn routing_of<Arcs, Outputs, M, F>(
        _inputs: Arcs,
        _outputs: Outputs,
        function: F,
    ) -> Vec<RoutingProblem>
    where
        Arcs: InputArcs,
        Outputs: OutputPlaces,
        F: TransitionFn<Arcs, Outputs, M>,
    {
        TransitionFnSealed::into_erased(function).1
    }

    fn place<T>(index: u32) -> PlaceRef<T> {
        PlaceRef::new(Family(NetId(0)), PlaceId(index))
    }

    #[test]
    fn a_transition_function_is_called_with_one_argument_per_arc() {
        let counter = place::<u32>(0);
        let notes = place::<String>(1);
        let function = erase(
            (
                ReadArc::new(counter).named("counter"),
                ResetArc::new(counter).at_least(1).named("counter_2"),
                TakeArc::new(notes).named("notes"),
            ),
            (counter.named("counter"), notes.named("notes")),
            |live: &u32, batch: Vec<Lent<u32>>, note: Lent<String>| {
                (
                    *live + batch.iter().map(|n| **n).sum::<u32>(),
                    format!("{note}!"),
                )
            },
        );

        let token: ErasedToken = Arc::new(10_u32);
        let (mut one, mut two): (ErasedToken, ErasedToken) = (Arc::new(1_u32), Arc::new(2_u32));
        let mut hi: ErasedToken = Arc::new(String::from("hi"));
        let outcome = function(ErasedInputs::new(vec![
            ErasedInput::Lent(&token),
            ErasedInput::TakenMany(vec![taken(&mut one, 0), taken(&mut two, 1)]),
            take(&mut hi, 2),
        ]));

        match outcome {
            ErasedOutcome::Ok(tokens) => {
                assert_eq!(tokens.len(), 2);
                assert_eq!(tokens[0].0, OutputTarget::Index(0));
                assert_eq!(*new(&tokens[0].1).downcast_ref::<u32>().unwrap(), 13);
                assert_eq!(tokens[1].0, OutputTarget::Index(1));
                assert_eq!(new(&tokens[1].1).downcast_ref::<String>().unwrap(), "hi!");
            }
            failed => panic!("unexpected failure: {failed:?}"),
        }
    }

    #[test]
    fn an_output_arc_may_be_given_one_maybe_one_or_many() {
        let numbers = place::<u32>(0);
        let function = erase(
            (),
            (
                numbers.named("numbers"),
                numbers.named("numbers_2").at_most(1),
                numbers.named("numbers_3").at_most_any(),
            ),
            || (1_u32, None::<u32>, vec![2_u32, 3]),
        );
        match function(ErasedInputs::new(Vec::new())) {
            ErasedOutcome::Ok(tokens) => {
                let targets: Vec<OutputTarget> =
                    tokens.iter().map(|(target, _)| target.clone()).collect();
                assert_eq!(
                    targets,
                    [
                        OutputTarget::Index(0),
                        OutputTarget::Index(2),
                        OutputTarget::Index(2)
                    ],
                    "the empty Option produced no token"
                );
            }
            failed => panic!("unexpected failure: {failed:?}"),
        }
    }

    #[test]
    fn an_err_return_is_a_failure_not_an_output() {
        #[derive(Debug)]
        struct Sad;
        impl std::fmt::Display for Sad {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("sad")
            }
        }
        impl Error for Sad {}

        let numbers = place::<u32>(0);
        let function = erase(
            (),
            (numbers.named("numbers"),),
            || -> Result<(u32,), Sad> { Err(Sad) },
        );
        match function(ErasedInputs::new(Vec::new())) {
            ErasedOutcome::Ok(tokens) => panic!("expected a failure, got {tokens:?} tokens"),
            ErasedOutcome::Err(error) => assert_eq!(error.to_string(), "sad"),
            other @ (ErasedOutcome::PlacementPanicked(_) | ErasedOutcome::Refused(_)) => {
                panic!("expected the function's failure, got {other:?}")
            }
        }
    }

    /// Two payload types, hand-written exactly as `#[derive(Routed)]` writes
    /// it for an enum: the unit variant emits nothing.
    #[derive(Debug)]
    enum Outcome {
        Number(u32),
        Note(String),
        Nothing,
    }

    impl RoutedOutput for Outcome {
        fn describe(spec: &mut RouteSpec) {
            spec.payload::<u32>();
            spec.payload::<String>();
        }

        fn emit(self, sink: &mut RouteSink<'_>) {
            match self {
                Outcome::Number(value) => sink.push(value),
                Outcome::Note(value) => sink.push(value),
                Outcome::Nothing => {}
            }
        }
    }

    #[test]
    fn a_routed_transition_function_sends_each_payload_along_the_arc_its_type_fits() {
        let numbers = place::<u32>(0);
        let notes = place::<String>(1);
        // Declared notes first: a routed transition function does not care
        // about the order.
        let function = erase(
            (TakeArc::new(numbers).named("numbers"),),
            (notes.named("notes"), numbers.named("numbers")),
            |n: Lent<u32>| {
                if *n == 0 {
                    Outcome::Number(7)
                } else {
                    Outcome::Note(String::from("hi"))
                }
            },
        );

        let landed = |outcome: ErasedOutcome| match outcome {
            ErasedOutcome::Ok(tokens) => tokens,
            failed => panic!("unexpected failure: {failed:?}"),
        };

        let mut zero: ErasedToken = Arc::new(0_u32);
        let tokens = landed(function(ErasedInputs::new(vec![take(&mut zero, 0)])));
        assert_eq!(tokens.len(), 1);
        assert_eq!(
            tokens[0].0,
            OutputTarget::Index(1),
            "the u32 place, whatever its position"
        );
        assert_eq!(*new(&tokens[0].1).downcast_ref::<u32>().unwrap(), 7);

        let mut one: ErasedToken = Arc::new(1_u32);
        let tokens = landed(function(ErasedInputs::new(vec![take(&mut one, 0)])));
        assert_eq!(tokens[0].0, OutputTarget::Index(0), "the String place");
        assert_eq!(new(&tokens[0].1).downcast_ref::<String>().unwrap(), "hi");
    }

    #[test]
    fn a_unit_variant_produces_nothing() {
        let numbers = place::<u32>(0);
        let notes = place::<String>(1);
        let function = erase((), (numbers.named("numbers"), notes.named("notes")), || {
            Outcome::Nothing
        });
        match function(ErasedInputs::new(Vec::new())) {
            ErasedOutcome::Ok(tokens) => assert!(tokens.is_empty()),
            failed => panic!("unexpected failure: {failed:?}"),
        }
    }

    #[test]
    fn routing_is_resolved_when_the_transition_function_is_wrapped() {
        let numbers = place::<u32>(0);
        // No place for the `String` payload, and the problem is found
        // without firing anything.
        assert!(matches!(
            routing_of((), (numbers.named("numbers"),), || Outcome::Number(1))[..],
            [RoutingProblem::Unroutable { .. }]
        ));
    }

    /// A transition function keeps no state between firings: what it must
    /// remember is a token, which it takes and hands on, so each call
    /// starts from what the last one left in the place.
    #[test]
    fn a_transition_function_remembers_through_a_token() {
        let numbers = place::<u32>(0);
        let function = erase(
            (TakeArc::new(numbers).named("numbers"),),
            (numbers.named("numbers"),),
            |count: Lent<u32>| (*count + 1,),
        );
        let mut count: ErasedToken = Arc::new(0_u32);
        for expected in 1..=3_u32 {
            match function(ErasedInputs::new(vec![take(&mut count, 0)])) {
                ErasedOutcome::Ok(mut tokens) => {
                    assert_eq!(tokens.len(), 1);
                    let (target, token) = tokens.pop().unwrap();
                    assert_eq!(target, OutputTarget::Index(0));
                    assert_eq!(*new(&token).downcast_ref::<u32>().unwrap(), expected);
                    count = Arc::clone(new(&token));
                }
                failed => panic!("unexpected failure: {failed:?}"),
            }
        }
    }
}

/// One input position that wires several arcs, below the derive that makes
/// such positions public (DESIGN §4.4): the engine's half of the change,
/// tested on a position written by hand.
#[cfg(test)]
mod several_arcs_per_position {
    use super::*;
    use crate::arc::{InputArcs, InputSpec};
    use crate::erased::{ErasedCursor, ErasedInput};
    use crate::ids::{Family, NetId, PlaceId};
    use crate::place::ErasedToken;
    use crate::sealed::ArcTupleSealed;
    use crate::test_support::Waiting;
    use crate::{
        ArcKind, BuildError, Count, Does, Lent, NetBuilder, NetError, Param, ReadArc, ResetArc,
        SurveyArc, TakeArc,
    };

    use super::handed::{new, take, taken};

    const TAKE: ArcKind = ArcKind {
        does: Does::Take,
        count: Count::One,
    };
    const READ: ArcKind = ArcKind {
        does: Does::Read,
        count: Count::One,
    };
    const SURVEY: ArcKind = ArcKind {
        does: Does::Read,
        count: Count::All {
            at_least: 0,
            at_most: None,
        },
    };

    /// Two inputs in one position, the transition function handed both as a
    /// pair: what a struct of arcs is to the engine, without the names.
    /// Test-only, and not public API in any form.
    struct Pair<A, B>(A, B);

    impl<A: InputArc, B: InputArc> ArcSealed for Pair<A, B> {
        type Arg<'a> = (A::Arg<'a>, B::Arg<'a>);

        fn extract<'a>(inputs: &mut ErasedCursor<'a, '_>) -> Self::Arg<'a> {
            let first = A::extract(inputs);
            (first, B::extract(inputs))
        }

        fn describe(&self, out: &mut Vec<InputSpec>) {
            self.0.describe(out);
            self.1.describe(out);
        }
    }

    impl<A: InputArc, B: InputArc> InputArc for Pair<A, B> {}

    #[derive(Clone)]
    #[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
    struct Scale(u32);

    /// As `tests::erase`: wraps a transition function as
    /// `NetBuilder::transition` does.
    fn erase<Arcs, Outputs, M, F>(_inputs: Arcs, _outputs: Outputs, function: F) -> ErasedFn
    where
        Arcs: InputArcs,
        Outputs: OutputPlaces,
        F: TransitionFn<Arcs, Outputs, M>,
    {
        TransitionFnSealed::into_erased(function).0
    }

    fn place<T>(index: u32) -> PlaceRef<T> {
        PlaceRef::new(Family(NetId(0)), PlaceId(index))
    }

    /// The position describes its two arcs where it stands, so the tuple's
    /// list is flat and in declaration order.
    #[test]
    fn a_position_describes_every_arc_it_binds_in_order() {
        let a = place::<u32>(0);
        let b = place::<String>(1);
        let c = place::<u32>(2);
        let mut out = Vec::new();
        ArcTupleSealed::describe(
            &(
                TakeArc::new(c).named("c"),
                Pair(TakeArc::new(a).named("a"), Param::<Scale>::named("scale")),
                ReadArc::new(b).named("b"),
            ),
            &mut out,
        );
        let kinds: Vec<Option<ArcKind>> = out
            .iter()
            .map(|spec| match spec {
                InputSpec::Arc { kind, .. } => Some(*kind),
                InputSpec::Param { .. }
                | InputSpec::Amount { .. }
                | InputSpec::AmountByName { .. }
                | InputSpec::Firing => None,
            })
            .collect();
        assert_eq!(kinds, [Some(TAKE), Some(TAKE), None, Some(READ)]);
    }

    /// Each position takes as many arguments from the one cursor as it
    /// described, a borrowed one included, and the next position starts
    /// where it stopped.
    #[test]
    fn a_transition_function_is_handed_one_argument_per_position() {
        let counter = place::<u32>(0);
        let notes = place::<String>(1);
        let function = erase(
            (
                Pair(
                    ReadArc::new(counter).named("counter"),
                    ResetArc::new(counter).at_least(1).named("counter_2"),
                ),
                TakeArc::new(notes).named("notes"),
            ),
            (counter.named("counter"), notes.named("notes")),
            |(live, batch): (&u32, Vec<Lent<u32>>), note: Lent<String>| {
                (
                    *live + batch.iter().map(|n| **n).sum::<u32>(),
                    format!("{note}!"),
                )
            },
        );

        let token: ErasedToken = Arc::new(10_u32);
        let (mut one, mut two): (ErasedToken, ErasedToken) = (Arc::new(1_u32), Arc::new(2_u32));
        let mut hi: ErasedToken = Arc::new(String::from("hi"));
        let outcome = function(ErasedInputs::new(vec![
            ErasedInput::Lent(&token),
            ErasedInput::TakenMany(vec![taken(&mut one, 0), taken(&mut two, 1)]),
            take(&mut hi, 2),
        ]));
        match outcome {
            ErasedOutcome::Ok(tokens) => {
                assert_eq!(*new(&tokens[0].1).downcast_ref::<u32>().unwrap(), 13);
                assert_eq!(new(&tokens[1].1).downcast_ref::<String>().unwrap(), "hi!");
            }
            failed => panic!("unexpected failure: {failed:?}"),
        }
    }

    /// The builder, the read API, launch and the parameter lookup see the
    /// flat list only: three arcs and a parameter, wherever the positions
    /// put them.
    #[test]
    fn a_net_sees_the_arcs_of_a_position_flat() {
        let mut b = NetBuilder::new();
        let orders = b.place::<u32>("Orders");
        let config = b.place::<String>("Config");
        let counter = b.place::<u32>("Counter");
        let out = b.place::<String>("Out");
        b.param("scale", Scale(10));
        b.seed(orders, [1, 2]);
        b.seed(config, [String::from("cfg")]);
        b.seed(counter, [0]);
        let bound = b
            .transition(
                "Bound",
                (
                    Pair(
                        TakeArc::new(orders).named("orders"),
                        ReadArc::new(config).named("config"),
                    ),
                    Param::<Scale>::named("scale"),
                    TakeArc::new(counter).named("counter"),
                ),
                (out.named("out"), counter.named("counter")),
                |(order, cfg): (Lent<u32>, &String), scale: Scale, count: Lent<u32>| {
                    (format!("{cfg}: {}", *order * scale.0), *count + 1)
                },
            )
            .id();
        let mut net = b.build().expect("the net builds");

        let (_, info) = net.transitions().next().unwrap();
        assert_eq!(
            info.inputs,
            [
                (orders.id(), TAKE),
                (config.id(), READ),
                (counter.id(), TAKE),
            ]
        );
        assert_eq!(info.params.len(), 1);
        assert_eq!(info.param_names, ["scale"]);
        assert_eq!(net.arcs().count(), 5, "three input arcs and two outputs");

        assert_eq!(net.step_one().unwrap(), Some(bound));
        assert_eq!(net.step_one().unwrap(), Some(bound));
        let written: Vec<&String> = net
            .tokens(out.id())
            .map(|(token, _)| net.token::<String>(out.id(), token).unwrap())
            .collect();
        assert_eq!(written, ["cfg: 10", "cfg: 20"]);
        let (count, _) = net.tokens(counter.id()).next().unwrap();
        assert_eq!(net.token::<u32>(counter.id(), count), Some(&2));
        assert_eq!(net.count(config.id()), 1, "a read inside a position");
        assert_eq!(net.step_one().unwrap(), None, "no order left");
    }

    /// A failing transition function has back what the arcs inside a
    /// position took, with their ids, as it does for any arc.
    #[test]
    fn a_failing_transition_function_has_back_the_tokens_a_position_took() {
        let mut b = NetBuilder::new();
        let left = b.place::<u32>("Left");
        let right = b.place::<u32>("Right");
        let out = b.place::<u32>("Out");
        b.seed(left, [1]);
        b.seed(right, [2, 3]);
        let jam = b
            .transition(
                "Jam",
                (Pair(
                    TakeArc::new(left).named("left"),
                    ResetArc::new(right).at_least(1).named("right"),
                ),),
                (out.named("out"),),
                |_: (Lent<u32>, Vec<Lent<u32>>)| -> Result<(u32,), std::fmt::Error> {
                    Err(std::fmt::Error)
                },
            )
            .id();
        let mut net = b.build().expect("the net builds");
        let before: Vec<_> = [left, right]
            .iter()
            .flat_map(|place| {
                net.tokens(place.id())
                    .map(|(token, _)| token)
                    .collect::<Vec<_>>()
            })
            .collect();

        let failure = net.fire_and_wait(jam).expect_err("the function fails");
        assert!(matches!(failure, NetError::FiringFailed(_)));
        let after: Vec<_> = [left, right]
            .iter()
            .flat_map(|place| {
                net.tokens(place.id())
                    .map(|(token, _)| token)
                    .collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(after, before, "every token back, ids kept");
    }

    /// The shared-place check counts the arcs inside a position like any
    /// other, within it and across positions; the source rule counts the
    /// arc inside it that always takes a token, and only that.
    #[test]
    fn the_build_checks_count_the_arcs_inside_a_position() {
        /// Declares one transition over places `A` and `C`.
        type Declare = fn(&mut NetBuilder, PlaceRef<u32>, PlaceRef<u32>);
        let duplicate = |declare: Declare| {
            let mut b = NetBuilder::new();
            let a = b.place::<u32>("A");
            let c = b.place::<u32>("C");
            declare(&mut b, a, c);
            matches!(
                b.build(),
                Err(BuildError::ArcCannotSharePlace { ref place, kind, .. })
                    if place == "A" && kind == SURVEY
            )
        };
        assert!(duplicate(|b, a, _| {
            b.transition(
                "Within",
                (Pair(
                    SurveyArc::new(a).named("a"),
                    SurveyArc::new(a).named("a_2"),
                ),),
                (),
                |_: (Vec<&u32>, Vec<&u32>)| (),
            );
        }));
        assert!(duplicate(|b, a, c| {
            b.transition(
                "Across",
                (
                    Pair(ReadArc::new(c).named("c"), SurveyArc::new(a).named("a")),
                    SurveyArc::new(a).named("a_2"),
                ),
                (),
                |_: (&u32, Vec<&u32>), _: Vec<&u32>| (),
            );
        }));

        let source = |reset: bool| {
            let mut b = NetBuilder::new();
            let a = b.place::<u32>("A");
            let c = b.place::<u32>("C");
            if reset {
                b.transition(
                    "Look",
                    (Pair(
                        ReadArc::new(a).named("a"),
                        ResetArc::new(c).named("c"),
                    ),),
                    (),
                    |_: (&u32, Vec<Lent<u32>>)| (),
                );
            } else {
                b.transition(
                    "Look",
                    (Pair(ReadArc::new(a).named("a"), TakeArc::new(c).named("c")),),
                    (),
                    |_: (&u32, Lent<u32>)| (),
                );
            }
            b.assert_no_source_transitions();
            b.build().map(drop)
        };
        assert!(source(false).is_ok(), "the take inside the position counts");
        assert!(matches!(
            source(true),
            Err(BuildError::SourceTransition { .. })
        ));
    }
}
