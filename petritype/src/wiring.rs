//! What the code `#[derive(Inputs)]` and `#[derive(Outputs)]` generate
//! names: the engine traits and types a struct of arcs implements and
//! calls, public so that a derive in another crate can reach them, and
//! hidden because nothing else should.
//!
//! The derives are the documented way to wire a transition function to a
//! net by field name; [`Inputs`](crate::Inputs) and
//! [`Outputs`](crate::Outputs) say what they generate and why. This module
//! is to them what [`routing`](crate::routing) is to
//! [`Routed`](crate::Routed), with one difference: `routing` is a public
//! API in its own right, and this is not. Nothing here is covered by the
//! crate's stability promises, and an impl written by hand against it is a
//! contract the author keeps alone: a position that describes one number of
//! arcs and takes another panics the firing.

use std::any::TypeId;

pub use crate::erased::ErasedCursor as Cursor;
pub use crate::sealed::{AcceptsSealed, ArcSealed, PlaceTupleSealed};

use crate::arc::{InputSpec, OutputArcRef, OutputSpec, Reads};
use crate::erased::Produced;
use crate::transition_fn::Accepts;
pub use crate::transition_fn::Shape;

/// What [`ArcSealed::describe`] appends to: one spec per arc, in order.
///
/// An alias, so that the generated impl can spell the parameter's type
/// without the spec itself being nameable.
pub type Specs = Vec<InputSpec>;

/// The engine half of [`Reads<V>`](crate::Reads): takes a field's value out
/// of the erased inputs, as the arc's own extractor does.
///
/// Separate from `Reads` because of the arcs that lend their tokens: a
/// field of type `Lent<'a, T>`, `&'a T` or `Vec<&'a T>` borrows for the
/// struct's lifetime `'a`, which only the cursor's own lifetime can fill:
/// `ReadArc<T>` reads `&'a T` for every `'a`, and extracts `&'a T` at the
/// cursor's `'a` alone, and a take or a survey arc likewise. The derive asks for this trait
/// `for<'a>`, with the struct's lifetime (or a fresh one) standing in for
/// the cursor's, and for `Reads` on the wiring struct itself, where the
/// message is written.
///
/// Implemented beside each `Reads` impl, for the arcs and
/// [`Param<T>`](crate::Param), with the same bounds.
#[diagnostic::on_unimplemented(
    message = "`{Self}` cannot fill a field of type `{V}`",
    label = "this input does not read `{V}`",
    note = "each input reads one shape: `Lent<T>` from `TakeArc`; `Vec<Lent<T>>` from `ResetArc` \
            or `TakeArc::list_of`; `T` from `Param::<T>::named(..)`; `&T` from `ReadArc`; \
            `Vec<&T>` from `SurveyArc` or `ReadArc::list_of`; `FiringInfo` from `AskFiring`; an \
            `InhibitorArc` reads nothing and is added on the transition"
)]
pub trait Extract<'a, V>: Reads<V> {
    /// Takes this field's value: one erased input, from the cursor.
    fn extract(inputs: &mut Cursor<'a, '_>) -> V;
}

/// What [`PlaceTupleSealed::describe`] appends to: one spec per output.
pub type Places = Vec<OutputSpec>;

/// What [`PlaceTupleSealed::describe_types`] appends to: the token type of
/// each output.
pub type PlaceTypes = Vec<(TypeId, &'static str)>;

/// Appends the output arc a field is wired to, the field naming the arc.
pub fn output_place<F: Accepts<V>, V>(field: &F, name: &'static str, out: &mut Places) {
    out.push(field.spec(name.to_owned()));
}

/// The token type of the place an output field of type `V` is wired to by
/// `F`.
pub type TokenOf<F, V> = <F as AcceptsSealed<V>>::Token;

/// The handle of the output arc a field is wired to, the field naming the
/// arc: what the method `#[derive(Outputs)]` writes for each field gives.
pub fn output_arc_ref<F: Accepts<V>, V>(
    field: &F,
    name: &'static str,
) -> OutputArcRef<TokenOf<F, V>> {
    field.arc_ref(name)
}

/// Appends what a field's type tells of the tokens it is worth.
pub fn output_shape<F: Accepts<V>, V>(out: &mut Vec<Shape>) {
    out.push(F::shape());
}

/// Names the input arcs a field described, from `from` on, by that field:
/// in a wiring the field names its arc, which has no name of its own.
pub fn wired(out: &mut Specs, from: usize, name: &'static str) {
    for spec in &mut out[from..] {
        if let InputSpec::Arc { name: named, .. } = spec {
            *named = name.to_owned();
        }
    }
}

/// Appends the token type of the place an output field is wired to.
pub fn output_type<F: Accepts<V>, V>(out: &mut PlaceTypes) {
    out.push(F::token_type());
}

/// A struct a transition function returns, wired by name to `Outputs`, the
/// struct of outputs `#[derive(Outputs)]` generated for it: the named
/// return form ([`marker::Named`](crate::marker::Named)).
///
/// The derive implements it for the returned struct, once for its own
/// struct of outputs, which is how the named form is chosen: only that
/// struct's outputs make the impl apply.
pub trait NamedOutputs<Outputs> {
    /// Hands each field to [`Emit::field`], in field order: the order the
    /// struct of outputs described its places in.
    fn emit(self, out: &mut Emit<'_>);

    /// Appends what each field's type tells of its tokens, in field order,
    /// with [`output_shape`].
    fn shapes(out: &mut Vec<Shape>);
}

/// Where [`NamedOutputs::emit`] puts a returned struct's tokens: field by
/// field, each addressed to the output of its position.
pub struct Emit<'a> {
    /// The tokens so far, each with its output index.
    out: &'a mut Produced,
    /// The output index of the next field.
    next: usize,
}

impl<'a> Emit<'a> {
    /// A sink writing into one firing's token list, starting at output 0.
    pub(crate) fn new(out: &'a mut Produced) -> Self {
        Emit { out, next: 0 }
    }

    /// Emits the next field's value, as the tokens its output makes of it.
    pub fn field<F: Accepts<V>, V>(&mut self, value: V) {
        F::push(value, self.next, self.out);
        self.next += 1;
    }
}

impl std::fmt::Debug for Emit<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Emit")
            .field("next", &self.next)
            .field("pushed", &self.out.len())
            .finish()
    }
}
