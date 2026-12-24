//! The derives of [petritype]: `#[derive(Routed)]`, which lets a transition
//! function return a value routed along the output arc its type
//! fits, and `#[derive(Inputs)]` and `#[derive(Outputs)]`, which wire a
//! transition function's inputs and outputs to a net by field name.
//!
//! The macros are re-exported by the `petritype` crate, which is where they
//! are documented and where the examples live; there is no reason to depend
//! on this crate directly.
//!
//! [petritype]: https://docs.rs/petritype

#![warn(missing_docs, missing_debug_implementations, unreachable_pub)]
#![forbid(unsafe_code)]

mod wiring;

use proc_macro::TokenStream;
use proc_macro2::TokenStream as TokenStream2;
use quote::quote;
use syn::{
    Data, DataEnum, DeriveInput, Error, Fields, GenericParam, LitStr, Path, Result,
    parse_macro_input, parse_quote,
};

/// What a variant that is not `Variant(T)` or `Variant` is told.
const ONE_PAYLOAD: &str = "a routed variant carries exactly one payload, `Variant(T)`";

/// The same, for a variant whose fields are named: there is no order to route
/// by, and a payload type of its own is what the author wants.
const NAMED_PAYLOAD: &str = "a routed variant carries exactly one payload, `Variant(T)`, not named fields: \
     give the fields a struct of their own and route that";

/// Unions have no variants to route by and no fields that can be moved out
/// safely.
const UNION: &str = "`Routed` cannot be derived for a union: derive it on an enum, whose variants \
                     carry the payloads, or on a struct, which is routed whole";

/// A token is an owned value that may outlive the firing that made it.
const LIFETIME: &str = "`Routed` cannot be derived for a type with a lifetime: a token is an owned \
                        value, so every routed payload must be `'static`";

/// What `#[routed(..)]` accepts.
const ROUTED_OPTION: &str = "expected `crate = \"path\"`";

/// Routes a returned value along the output arc its type fits.
///
/// On an **enum**, each single-field tuple variant `V(P)` emits its payload
/// along the output arc `P` fits, and a unit variant emits nothing:
///
/// ```ignore
/// #[derive(Routed)]
/// enum Outcome {
///     Ok(SuccessfulScrape),        // along the arc SuccessfulScrape fits
///     Unsure(UncertainScrape),     // along the arc UncertainScrape fits
///     Nothing,                     // no token at all
/// }
/// ```
///
/// On a **struct**, the whole value is the payload, routed by the struct's
/// own type. That is how a bare value is routed, since
/// routing is by type and a std type such as `u32` cannot carry one.
///
/// A payload is a leaf: `V(Vec<Job>)` sends one `Vec<Job>` token to a
/// `Vec<Job>` place, it does not spread the jobs over a `Job` place.
///
/// The expansion is an implementation of `petritype::RoutedOutput`; the
/// crate's documentation of that trait says what the resulting net must
/// satisfy, and `NetBuilder::build` reports it when it does not. It names
/// everything by its full path and is `#[automatically_derived]`, so it
/// compiles in a `#[no_implicit_prelude]` module. `#[routed(crate =
/// "path")]` names `petritype` by another path, for a caller that reaches
/// it through a renamed dependency or a re-export.
#[proc_macro_derive(Routed, attributes(routed))]
pub fn derive_routed(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    routed(input)
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

/// The derive proper, with errors as values so that every one of them is
/// reported through [`Error::into_compile_error`] and spanned at the piece of
/// the declaration that has to change.
fn routed(input: DeriveInput) -> Result<TokenStream2> {
    if let Some(lifetime) = input.generics.lifetimes().next() {
        return Err(Error::new_spanned(lifetime, LIFETIME));
    }
    let krate = routed_crate(&input)?;

    let name = &input.ident;
    let (payloads, arms) = match &input.data {
        Data::Enum(data) => variants(data)?,
        // A struct is a leaf: it is its own payload, whatever its fields are.
        Data::Struct(_) => (
            vec![quote!(spec.payload::<Self>();)],
            vec![quote!(value => sink.push(value),)],
        ),
        Data::Union(data) => return Err(Error::new_spanned(data.union_token, UNION)),
    };

    // A payload type is stored as a token, so a generic one has to be able to
    // be: the bounds of the trait itself, pushed onto each type parameter.
    // Nothing is added for lifetimes (rejected above) or const parameters.
    let mut generics = input.generics.clone();
    for param in &mut generics.params {
        if let GenericParam::Type(parameter) = param {
            parameter.bounds.push(parse_quote!(::core::marker::Send));
            parameter.bounds.push(parse_quote!(::core::marker::Sync));
            parameter.bounds.push(parse_quote!('static));
        }
    }
    let (impl_generics, type_generics, where_clause) = generics.split_for_impl();

    Ok(quote! {
        #[automatically_derived]
        impl #impl_generics #krate::routing::RoutedOutput for #name #type_generics
        #where_clause
        {
            fn describe(spec: &mut #krate::routing::RouteSpec) {
                #(#payloads)*
            }

            fn emit(self, sink: &mut #krate::routing::RouteSink<'_>) {
                match self {
                    #(#arms)*
                }
            }
        }
    })
}

/// The path the expansion names `petritype` by: `#[routed(crate = "..")]`,
/// given once, or `::petritype`.
fn routed_crate(input: &DeriveInput) -> Result<Path> {
    let mut krate: Option<Path> = None;
    for attr in &input.attrs {
        if !attr.path().is_ident("routed") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            if !meta.path.is_ident("crate") {
                return Err(meta.error(ROUTED_OPTION));
            }
            let value: LitStr = meta.value()?.parse()?;
            if krate.is_some() {
                return Err(Error::new_spanned(
                    &meta.path,
                    "`crate` is given more than once in `#[routed(..)]`: give it once",
                ));
            }
            krate = Some(value.parse::<Path>().map_err(|_| {
                Error::new(
                    value.span(),
                    "the crate must be a path, such as `::petritype`",
                )
            })?);
            Ok(())
        })?;
    }
    Ok(krate.unwrap_or_else(|| parse_quote!(::petritype)))
}

/// One payload declaration and one match arm per variant, in declaration
/// order.
///
/// An enum with no variants yields no arms, which is what `match self {}` on
/// an uninhabited value wants.
fn variants(data: &DataEnum) -> Result<(Vec<TokenStream2>, Vec<TokenStream2>)> {
    let mut payloads = Vec::new();
    let mut arms = Vec::new();

    for variant in &data.variants {
        let name = &variant.ident;
        match &variant.fields {
            // Nothing to route, and nothing to check: the variant is a fact
            // about the firing, not a value the net carries.
            Fields::Unit => arms.push(quote!(Self::#name => {})),
            Fields::Unnamed(fields) if fields.unnamed.is_empty() => {
                arms.push(quote!(Self::#name() => {}));
            }
            Fields::Unnamed(fields) if fields.unnamed.len() == 1 => {
                let payload = &fields.unnamed[0].ty;
                payloads.push(quote!(spec.payload::<#payload>();));
                arms.push(quote!(Self::#name(payload) => sink.push(payload),));
            }
            Fields::Unnamed(fields) => return Err(Error::new_spanned(fields, ONE_PAYLOAD)),
            Fields::Named(fields) => return Err(Error::new_spanned(fields, NAMED_PAYLOAD)),
        }
    }

    Ok((payloads, arms))
}

/// Wires a transition function's inputs to a net by field name.
///
/// On a struct with one named field per input, it generates a second
/// struct, the *wiring*, named after the first with `Arcs` appended: the
/// same field names, one type parameter per field, each bounded by
/// `petritype::Reads<field type>`. A net fills each field with any input
/// that reads that type, and passes the wiring where an input goes:
///
/// ```ignore
/// #[derive(Inputs)]
/// pub struct Pricing<'a> {
///     pub order: Lent<'a, Order>,
///     pub promos: Vec<Lent<'a, Promo>>,
///     pub prices: Prices,
/// }
///
/// b.transition(
///     "Price Order",
///     (PricingArcs {
///         order: TakeArc::new(orders),
///         promos: ResetArc::new(promos),
///         prices: Param::named("prices"),
///     },),
///     (priced.named("priced").passing_on("order"),),
///     |p: Pricing<'_>| (p.order.pass_on(),),
/// );
/// ```
///
/// The field names its arc, so an arc in the wiring has no name of its own:
/// `TakeArc::new(orders)`, never `.named(..)`, which does not compile
/// there.
///
/// The wiring is one input position: the transition function takes a
/// `Pricing<'_>` there, and the transition's arcs are its fields' arcs in
/// field order, which is what the read API and the wire report. Like any
/// input it goes in the input tuple, a lone one with the trailing comma. It
/// is as visible as the struct, fields included, and `Clone`, `Copy` and
/// `Debug` where its inputs are (an arc carries its name, so it is `Clone`
/// and not `Copy`).
///
/// The struct may have one lifetime, for the fields that borrow tokens for
/// a call: `Lent<'a, T>`, which a `TakeArc` fills, `Vec<Lent<'a, T>>`,
/// which a `ResetArc` or a `TakeArc` that declares `list_of` fills, `&'a T`,
/// which a `ReadArc` fills, and `Vec<&'a T>`, which a `SurveyArc` or a
/// `ReadArc` that declares `list_of` fills; the transition function then
/// takes `Pricing<'_>`. It may not have type or const parameters (a field's
/// type is what the net wires against), and needs at least one named field.
///
/// `#[wiring(arcs = "Name")]` names the wiring something else, and
/// `#[wiring(inputs = "Name")]` does so for this derive alone, for a struct
/// that also derives `Outputs`. `#[wiring(crate = "path")]` names
/// `petritype` by another path, for a caller that reaches it through a
/// renamed dependency or a re-export. A key given twice is refused. The
/// expansion names everything by its full path and its impls are
/// `#[automatically_derived]`, so it compiles in a `#[no_implicit_prelude]`
/// module, and its type parameters are named so that none is a name the
/// struct or its field types use (a struct called `F0` keeps its name).
///
/// The expansion implements the engine traits of `petritype::wiring` for
/// the wiring; the crate's documentation of `Reads` says what may fill a
/// field.
#[proc_macro_derive(Inputs, attributes(wiring))]
pub fn derive_inputs(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    wiring::inputs(&input)
        .unwrap_or_else(Error::into_compile_error)
        .into()
}

/// Wires a transition function's outputs to a net by field name.
///
/// On a struct a transition function returns, with one named field per
/// output, it generates the struct of outputs, named after it with `Arcs`
/// appended: the same field names, one type parameter per field, each
/// bounded by `petritype::Accepts<field type>`. A net fills each field with
/// a place that accepts that type (a field `T`, `PassOn<T>` or `Out<T>` one
/// token, an `Option` of one zero or one, a `Vec` of one any number, into a
/// place of `T`): the bare place for an arc that declares nothing, which
/// carries one new token, or `OutputArc::new(place)` with what the arc
/// declares, how many tokens and whose. It passes the struct of outputs,
/// whole, as the transition's outputs:
///
/// ```ignore
/// #[derive(Outputs)]
/// pub struct Priced {
///     pub order: Order,
///     pub note: Option<Note>,
///     pub restock: Vec<Item>,
/// }
///
/// b.transition(
///     "Price Order",
///     (TakeArc::new(orders).named("order"),),
///     PricedArcs {
///         order: priced,
///         note: OutputArc::new(log).at_most(1),
///         restock: OutputArc::new(restock).at_most_any(),
///     },
///     price,
/// );
/// ```
///
/// Returning the struct, or a `Result` of it, is then the *named* output
/// form, beside the positional and the routed ones: each field's tokens go
/// to the place wired to its name. The transition's output arcs are the
/// fields', each named by its field, in field order. A struct that also
/// derives `Routed` is routed by type where the outputs are a tuple, and
/// wired by name where they are its own struct of outputs.
///
/// For each field the struct of outputs has a method named for it with
/// `_arc_ref` after it, `arcs.note_arc_ref()`, giving the handle of that
/// arc (`petritype::OutputArcRef`), for a placement function's
/// `Placement` to put tokens along.
///
/// The struct may not have lifetimes (a token is an owned value), type or
/// const parameters, and needs at least one named field.
/// `#[wiring(arcs = "Name")]` names the struct of outputs something else,
/// and `#[wiring(outputs = "Name")]` does so for this derive alone, for a
/// struct that also derives `Inputs`. `#[wiring(crate = "path")]` and the
/// rest are as for `Inputs`.
#[proc_macro_derive(Outputs, attributes(wiring))]
pub fn derive_outputs(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    wiring::outputs(&input)
        .unwrap_or_else(Error::into_compile_error)
        .into()
}
