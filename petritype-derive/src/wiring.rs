//! `#[derive(Inputs)]` and `#[derive(Outputs)]`: a transition function's
//! inputs and outputs wired to a net by field name (DESIGN §4.4, §4.5).
//!
//! Each derive reads a struct with one named field per input or output and
//! writes a second struct, the *wiring*, with the same field names and one
//! type parameter per field, plus the engine impls that make the wiring one
//! input position of a transition, or the whole of its outputs. Everything
//! they name in `petritype` is either public (`Reads`, `Accepts`,
//! `InputArc`, `OutputPlaces`) or in the hidden `petritype::wiring`
//! module, as `Routed`'s expansion names `petritype::routing`.
//!
//! The expansion names everything by its full path, `::core` for the
//! derives on the wiring and `::petritype` (or the path
//! `#[wiring(crate = "..")]` gives) for the rest, so that it compiles
//! whatever the caller has in scope under those names, a
//! `#[no_implicit_prelude]` module included.

use std::collections::HashSet;

use proc_macro2::{Ident, Span, TokenStream as TokenStream2, TokenTree};
use quote::{format_ident, quote, quote_spanned};
use syn::{Data, DeriveInput, Error, Fields, GenericParam, Lifetime, LitStr, Path, Result, Type};

/// Which of the two derives is reading a struct: its name, its key in
/// `#[wiring(..)]`, and what it says when it refuses a declaration.
struct Side {
    /// The key that names this derive's wiring alone.
    key: &'static str,
    /// How many lifetimes the struct may have.
    lifetimes: usize,
    /// A union has no fields a transition function could take or return by
    /// name.
    union: &'static str,
    /// An enum is a choice, and a wiring fills every field.
    enumeration: &'static str,
    /// Wiring by name needs names.
    tuple: &'static str,
    /// No fields is the empty tuple, which needs no derive.
    empty: &'static str,
    /// The wiring says which type each field is, so the types must be known.
    generic: &'static str,
    /// The lifetime past what `lifetimes` allows.
    lifetime: &'static str,
    /// The wiring carries bounds of its own.
    where_clause: &'static str,
}

/// `#[derive(Inputs)]`.
const INPUTS: Side = Side {
    key: "inputs",
    lifetimes: 1,
    union: "`Inputs` cannot be derived for a union: derive it on a struct with one named field \
            per input",
    enumeration: "`Inputs` cannot be derived for an enum: a transition reads every input at \
                  once, so derive it on a struct with one named field per input",
    tuple: "`Inputs` wires fields by name, so the struct needs named fields: \
            `struct Pricing { order: Order, .. }`; to wire by position, pass a tuple of arcs \
            instead",
    empty: "`Inputs` needs at least one field: a transition with no inputs takes `()`",
    generic: "`Inputs` cannot be derived for a generic struct: each field's type is what a net \
              wires against, so it must be concrete; wire a generic transition function by \
              position, with a tuple of arcs",
    lifetime: "`Inputs` allows one lifetime, the one its `Lent`, `&` and `&mut` fields borrow \
               the net's tokens for during a call",
    where_clause: "`Inputs` cannot be derived for a struct with a `where` clause: the struct of \
                   arcs it generates carries bounds of its own",
};

/// `#[derive(Outputs)]`.
const OUTPUTS: Side = Side {
    key: "outputs",
    lifetimes: 0,
    union: "`Outputs` cannot be derived for a union: derive it on a struct with one named field \
            per output",
    enumeration: "`Outputs` cannot be derived for an enum: a struct wired by name fills every \
                  output it names; to send a value to one place or another, derive `Routed` on \
                  the enum instead",
    tuple: "`Outputs` wires fields by name, so the struct needs named fields: \
            `struct Priced { order: Order, .. }`; to wire by position, return a tuple instead",
    empty: "`Outputs` needs at least one field: a transition that produces nothing returns `()`",
    generic: "`Outputs` cannot be derived for a generic struct: each field's type is what a net \
              wires against, so it must be concrete; return a tuple from a generic transition \
              function",
    lifetime: "`Outputs` cannot be derived for a type with a lifetime: a token is an owned \
               value, so every output field must be `'static`",
    where_clause: "`Outputs` cannot be derived for a struct with a `where` clause: the struct of \
                   outputs it generates carries bounds of its own",
};

/// What `#[wiring(..)]` accepts.
const OPTION: &str = "expected `arcs = \"Name\"`, `inputs = \"Name\"`, `outputs = \"Name\"` or \
                      `crate = \"path\"`";

/// A struct the derive accepts: its name, visibility and fields, and the
/// names the expansion gives the wiring and its parts.
struct Shape<'a> {
    /// The struct the transition function takes or returns.
    name: &'a Ident,
    /// Its visibility, which the wiring and its fields copy.
    vis: &'a syn::Visibility,
    /// The wiring's name: `<name>Arcs` unless an attribute says otherwise.
    arcs: Ident,
    /// The struct's one lifetime, if it has one.
    lifetime: Option<&'a Lifetime>,
    /// The named fields, in declaration order.
    fields: Vec<(&'a Ident, &'a Type)>,
    /// One type parameter of the wiring per field, `F0` upwards, renamed if
    /// a name the expansion writes already uses one of those names.
    params: Vec<Ident>,
    /// The path `#[wiring(crate = "..")]` names `petritype` by, if it
    /// names one: [`krate`](Shape::krate) writes it.
    krate: Option<Path>,
}

impl Shape<'_> {
    /// The path the expansion names `petritype` by, where it writes it at
    /// `span`: `::petritype` spanned there, as if written there, or the
    /// path the author gave, spanned at the string it was given in, so that
    /// a path to nothing is reported at the attribute.
    fn krate(&self, span: Span) -> TokenStream2 {
        match &self.krate {
            None => quote_spanned!(span=> ::petritype),
            Some(path) => quote!(#path),
        }
    }

    /// The same path in a field's bound: spanned at the field, whichever
    /// path it is, so that a bound the field's input does not meet is
    /// reported at the field.
    fn krate_in_bound(&self, span: Span) -> TokenStream2 {
        respan(self.krate(span), span)
    }
}

/// A field's name as the arc it wires is named: the identifier, without
/// the `r#` of a raw one.
fn field_name(field: &Ident) -> String {
    let name = field.to_string();
    name.strip_prefix("r#").map_or(name.clone(), str::to_owned)
}

/// Some tokens with every span set to `span`.
fn respan(tokens: TokenStream2, span: Span) -> TokenStream2 {
    tokens
        .into_iter()
        .map(|mut token| {
            if let TokenTree::Group(group) = &token {
                let mut inner =
                    proc_macro2::Group::new(group.delimiter(), respan(group.stream(), span));
                inner.set_span(span);
                token = TokenTree::Group(inner);
            }
            token.set_span(span);
            token
        })
        .collect()
}

/// Generates the wiring for a struct of inputs; errors are spanned at the
/// part of the declaration that has to change.
pub(crate) fn inputs(input: &DeriveInput) -> Result<TokenStream2> {
    let shape = shape(input, &INPUTS)?;
    let Shape {
        name,
        vis,
        arcs,
        lifetime,
        fields,
        params,
        ..
    } = &shape;
    let krate = shape.krate(Span::call_site());

    // The lifetime the engine fills the struct at: the struct's own, so
    // that a `&'a mut T` or `&'a T` field is written as the author wrote
    // it, or a fresh one that no field type mentions.
    let at = match lifetime {
        Some(lifetime) => (*lifetime).clone(),
        None => fresh_lifetime(fields),
    };
    let value_at = match lifetime {
        Some(_) => quote!(#name<#at>),
        None => quote!(#name),
    };

    let mut reads = Vec::new();
    let mut extracts = Vec::new();
    let mut members = Vec::new();
    let mut takes = Vec::new();
    let mut describes = Vec::new();
    for ((field, ty), param) in fields.iter().zip(params) {
        // Spanned at the field, so that "required by this bound" points at
        // the field of the struct the transition function takes, which
        // names it.
        let span = field.span();
        let bound = shape.krate_in_bound(span);
        let borrows = lifetime.is_some_and(|lifetime| mentions(ty, lifetime));
        reads.push(if borrows {
            quote_spanned!(span=> #param: for<#at> #bound::Reads<#ty>)
        } else {
            quote_spanned!(span=> #param: #bound::Reads<#ty>)
        });
        extracts.push(quote_spanned!(span=>
            #param: for<#at> #bound::wiring::Extract<#at, #ty>
        ));
        let doc = format!("The input that fills `{field}`.");
        members.push(quote!(#[doc = #doc] #vis #field: #param));
        takes.push(quote!(
            #field: <#param as #krate::wiring::Extract<#at, #ty>>::extract(inputs)
        ));
        let name = field_name(field);
        describes.push(quote!({
            let from = out.len();
            #krate::wiring::ArcSealed::describe(&self.#field, out);
            #krate::wiring::wired(out, from, #name);
        }));
    }

    let doc = format!(
        "How a [`{name}`] is read off a net: one input per field, each any input that reads the \
         field's type."
    );
    let doc_more = format!(
        "Generated by `#[derive(Inputs)]`. A value of it is one input position of a transition, \
         where its transition function takes a `{name}`; the transition's arcs are its fields' \
         arcs, in field order."
    );

    let items = quote_spanned! {name.span()=>
        #[doc = #doc]
        #[doc = ""]
        #[doc = #doc_more]
        #[derive(::core::clone::Clone, ::core::marker::Copy, ::core::fmt::Debug)]
        #vis struct #arcs<#(#params),*>
        where
            #(#reads,)*
        {
            #(#members,)*
        }

    };

    // The impls are spanned at the struct's name rather than at the derive:
    // a note that an impl's bound failed then shows the struct and the
    // field whose bound it was, and rustc does not suggest writing by hand
    // an impl the author never wrote.
    let krate = shape.krate(name.span());
    let impls = quote_spanned! {name.span()=>
        #[automatically_derived]
        impl<#(#params),*> #krate::wiring::ArcSealed for #arcs<#(#params),*>
        where
            #(#extracts,)*
        {
            type Arg<#at> = #value_at;

            fn extract<#at>(
                inputs: &mut #krate::wiring::Cursor<#at, '_>,
            ) -> Self::Arg<#at> {
                #name {
                    #(#takes,)*
                }
            }

            fn describe(&self, out: &mut #krate::wiring::Specs) {
                #(#describes)*
            }
        }

        #[automatically_derived]
        impl<#(#params),*> #krate::InputArc for #arcs<#(#params),*>
        where
            #(#extracts,)*
        {
        }
    };
    Ok(quote!(#items #impls))
}

/// Generates the struct of outputs for a struct a transition function
/// returns, and the impl that makes returning it the named form.
pub(crate) fn outputs(input: &DeriveInput) -> Result<TokenStream2> {
    let shape = shape(input, &OUTPUTS)?;
    let Shape {
        name,
        vis,
        arcs,
        fields,
        params,
        ..
    } = &shape;
    let krate = shape.krate(Span::call_site());

    let mut accepts = Vec::new();
    let mut members = Vec::new();
    let mut places = Vec::new();
    let mut types = Vec::new();
    let mut emits = Vec::new();
    let mut shapes = Vec::new();
    let mut handles = Vec::new();
    for ((field, ty), param) in fields.iter().zip(params) {
        // Spanned at the field, as for inputs.
        let span = field.span();
        let bound = shape.krate_in_bound(span);
        accepts.push(quote_spanned!(span=> #param: #bound::Accepts<#ty>));
        let doc = format!("The output that takes `{field}`.");
        members.push(quote!(#[doc = #doc] #vis #field: #param));
        let name = field_name(field);
        places.push(quote!(#krate::wiring::output_place::<#param, #ty>(&self.#field, #name, out);));
        types.push(quote!(#krate::wiring::output_type::<#param, #ty>(out);));
        emits.push(quote!(out.field::<#param, #ty>(self.#field);));
        shapes.push(quote!(#krate::wiring::output_shape::<#param, #ty>(out);));
        // The field names its arc, so the handle is had from the struct, by
        // the field: `arcs.heavy_arc_ref()`, with no name to misspell.
        let method = format_ident!("{}_arc_ref", field, span = span);
        let doc = format!(
            "The handle of the output arc `{name}`, for a `Placement` to put tokens along."
        );
        handles.push(quote!(
            #[doc = #doc]
            #vis fn #method(&self) -> #krate::OutputArcRef<#krate::wiring::TokenOf<#param, #ty>> {
                #krate::wiring::output_arc_ref::<#param, #ty>(&self.#field, #name)
            }
        ));
    }

    let doc = format!(
        "Where a [`{name}`] goes in a net: one output per field, each any output that accepts \
         the field's type."
    );
    let doc_more = format!(
        "Generated by `#[derive(Outputs)]`. A value of it is the whole of a transition's \
         outputs, where its transition function returns a `{name}`; the transition's output \
         arcs are its fields', in field order."
    );
    let items = quote_spanned! {name.span()=>
        #[doc = #doc]
        #[doc = ""]
        #[doc = #doc_more]
        #[derive(::core::clone::Clone, ::core::marker::Copy, ::core::fmt::Debug)]
        #vis struct #arcs<#(#params),*>
        where
            #(#accepts,)*
        {
            #(#members,)*
        }
    };

    // Spanned at the struct's name, as for inputs.
    let krate = shape.krate(name.span());
    let impls = quote_spanned! {name.span()=>
        #[automatically_derived]
        impl<#(#params),*> #krate::wiring::PlaceTupleSealed for #arcs<#(#params),*>
        where
            #(#accepts,)*
        {
            fn describe(&self, out: &mut #krate::wiring::Places) {
                #(#places)*
            }

            fn describe_types(out: &mut #krate::wiring::PlaceTypes) {
                #(#types)*
            }
        }

        #[automatically_derived]
        impl<#(#params),*> #krate::OutputPlaces for #arcs<#(#params),*>
        where
            #(#accepts,)*
        {
        }

        impl<#(#params),*> #arcs<#(#params),*>
        where
            #(#accepts,)*
        {
            #(#handles)*
        }

        #[automatically_derived]
        impl<#(#params),*> #krate::wiring::NamedOutputs<#arcs<#(#params),*>> for #name
        where
            #(#accepts,)*
        {
            fn emit(self, out: &mut #krate::wiring::Emit<'_>) {
                #(#emits)*
            }

            fn shapes(out: &mut ::std::vec::Vec<#krate::wiring::Shape>) {
                #(#shapes)*
            }
        }
    };
    Ok(quote!(#items #impls))
}

/// Checks the declaration and reads off what the expansion needs.
fn shape<'a>(input: &'a DeriveInput, side: &Side) -> Result<Shape<'a>> {
    let lifetimes: Vec<&Lifetime> = input
        .generics
        .lifetimes()
        .map(|param| &param.lifetime)
        .collect();
    if let Some(extra) = lifetimes.get(side.lifetimes) {
        return Err(Error::new_spanned(extra, side.lifetime));
    }
    for param in &input.generics.params {
        match param {
            GenericParam::Type(param) => {
                return Err(Error::new_spanned(&param.ident, side.generic));
            }
            GenericParam::Const(param) => {
                return Err(Error::new_spanned(&param.ident, side.generic));
            }
            GenericParam::Lifetime(_) => {}
        }
    }
    if let Some(clause) = &input.generics.where_clause {
        return Err(Error::new_spanned(clause.where_token, side.where_clause));
    }

    let fields: Vec<(&Ident, &Type)> = match &input.data {
        Data::Struct(data) => match &data.fields {
            Fields::Named(named) if named.named.is_empty() => {
                return Err(Error::new_spanned(named, side.empty));
            }
            Fields::Named(named) => named
                .named
                .iter()
                .map(|field| (field.ident.as_ref().expect("a named field"), &field.ty))
                .collect(),
            Fields::Unnamed(unnamed) => return Err(Error::new_spanned(unnamed, side.tuple)),
            Fields::Unit => return Err(Error::new_spanned(&input.ident, side.empty)),
        },
        Data::Enum(data) => return Err(Error::new_spanned(data.enum_token, side.enumeration)),
        Data::Union(data) => return Err(Error::new_spanned(data.union_token, side.union)),
    };

    let Options { arcs, krate } = options(input, side)?;
    // The names the expansion writes beside the field types: the struct's,
    // the wiring's, and the path of the crate.
    let mut written = vec![input.ident.clone(), arcs.clone()];
    written.extend(
        krate
            .iter()
            .flat_map(|path| &path.segments)
            .map(|segment| segment.ident.clone()),
    );
    Ok(Shape {
        name: &input.ident,
        vis: &input.vis,
        arcs,
        lifetime: lifetimes.first().copied(),
        params: fresh_params(&fields, &written),
        fields,
        krate,
    })
}

/// What `#[wiring(..)]` says for one derive: the wiring's name and the
/// path of the crate, if it gives one.
struct Options {
    /// See [`Shape::arcs`].
    arcs: Ident,
    /// See [`Shape::krate`].
    krate: Option<Path>,
}

/// What `#[wiring(..)]` says, over every such attribute of the struct.
///
/// The wiring's name: `#[wiring(inputs = "..")]` (or `outputs`, for that
/// derive), else `#[wiring(arcs = "..")]`, else the struct's name with
/// `Arcs` appended. The other derive's key is accepted and left alone, for
/// a struct that derives both and names each wiring separately.
///
/// The crate's path: `#[wiring(crate = "..")]`, for a caller that reaches
/// `petritype` by another path, a renamed dependency or a re-export; `None`
/// for `::petritype`.
///
/// A key given twice, in one attribute or across two, is refused: the
/// second would silently replace the first.
fn options(input: &DeriveInput, side: &Side) -> Result<Options> {
    let mut general = None;
    let mut own = None;
    let mut other = None;
    let mut krate: Option<Path> = None;
    for attr in &input.attrs {
        if !attr.path().is_ident("wiring") {
            continue;
        }
        attr.parse_nested_meta(|meta| {
            let key = if meta.path.is_ident("crate") {
                "crate"
            } else if meta.path.is_ident("arcs") {
                "arcs"
            } else if meta.path.is_ident(side.key) {
                side.key
            } else if meta.path.is_ident("inputs") {
                "inputs"
            } else if meta.path.is_ident("outputs") {
                "outputs"
            } else {
                return Err(meta.error(OPTION));
            };
            let value: LitStr = meta.value()?.parse()?;
            if key == "crate" {
                if krate.is_some() {
                    return Err(Error::new_spanned(&meta.path, twice(key)));
                }
                krate = Some(value.parse::<Path>().map_err(|_| {
                    Error::new(
                        value.span(),
                        "the crate must be a path, such as `::petritype`",
                    )
                })?);
                return Ok(());
            }
            let slot = match key {
                "arcs" => &mut general,
                key if key == side.key => &mut own,
                _ => &mut other,
            };
            if slot.is_some() {
                return Err(Error::new_spanned(&meta.path, twice(key)));
            }
            *slot = Some(value.parse::<Ident>().map_err(|_| {
                Error::new(
                    value.span(),
                    "the name of the struct of arcs must be an identifier",
                )
            })?);
            Ok(())
        })?;
    }
    let arcs = own
        .or(general)
        .unwrap_or_else(|| format_ident!("{}Arcs", input.ident, span = input.ident.span()));
    Ok(Options { arcs, krate })
}

/// What a key given a second time in `#[wiring(..)]` is told.
fn twice(key: &str) -> String {
    format!("`{key}` is given more than once in `#[wiring(..)]`: give it once")
}

/// `F0`, `F1`, ...: the wiring's type parameters, one per field. If a field's
/// type, or a name in `written` (the struct's, the wiring's, the crate's
/// path), is a name of that form, an underscore is put in front of all of
/// them until none clashes, so that a bound never reads the parameter where
/// the author meant a type: a struct called `F0` keeps its name.
fn fresh_params(fields: &[(&Ident, &Type)], written: &[Ident]) -> Vec<Ident> {
    let mut used: HashSet<String> = written.iter().map(ToString::to_string).collect();
    for (_, ty) in fields {
        idents(quote!(#ty), &mut used);
    }
    let mut prefix = String::from("F");
    while (0..fields.len()).any(|index| used.contains(&format!("{prefix}{index}"))) {
        prefix.insert(0, '_');
    }
    (0..fields.len())
        .map(|index| Ident::new(&format!("{prefix}{index}"), Span::call_site()))
        .collect()
}

/// A lifetime for a struct that has none: `'a`, or the first of `'b`, `'c`,
/// ... that no field type uses, so that a `for<'a>` inside a field's type is
/// not shadowed. Past `'z`, `'petritype`, then `'petritype_1` and up, each
/// checked the same way.
fn fresh_lifetime(fields: &[(&Ident, &Type)]) -> Lifetime {
    let mut used = HashSet::new();
    for (_, ty) in fields {
        lifetimes(quote!(#ty), &mut used);
    }
    let name = ('a'..='z')
        .map(String::from)
        .chain(std::iter::once(String::from("petritype")))
        .chain((1_u64..).map(|n| format!("petritype_{n}")))
        .find(|name| !used.contains(name))
        .expect("there is always a name no field type uses");
    Lifetime::new(&format!("'{name}"), Span::call_site())
}

/// Whether a field's type mentions the struct's lifetime: such a field is
/// bounded `for<'a>`, since the wiring itself has no lifetime.
fn mentions(ty: &Type, lifetime: &Lifetime) -> bool {
    let mut used = HashSet::new();
    lifetimes(quote!(#ty), &mut used);
    used.contains(&lifetime.ident.to_string())
}

/// Every identifier in some tokens, groups included.
fn idents(tokens: TokenStream2, out: &mut HashSet<String>) {
    for token in tokens {
        match token {
            TokenTree::Ident(ident) => {
                out.insert(ident.to_string());
            }
            TokenTree::Group(group) => idents(group.stream(), out),
            TokenTree::Punct(_) | TokenTree::Literal(_) => {}
        }
    }
}

/// The name of every lifetime in some tokens, without its quote: a lifetime
/// is a `'` joined to the identifier after it.
fn lifetimes(tokens: TokenStream2, out: &mut HashSet<String>) {
    let mut quoted = false;
    for token in tokens {
        match token {
            TokenTree::Punct(punct) => quoted = punct.as_char() == '\'',
            TokenTree::Ident(ident) => {
                if quoted {
                    out.insert(ident.to_string());
                }
                quoted = false;
            }
            TokenTree::Group(group) => {
                lifetimes(group.stream(), out);
                quoted = false;
            }
            TokenTree::Literal(_) => quoted = false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use syn::parse_quote;

    /// The message a derive refuses this declaration with.
    fn refusal(derive: fn(&DeriveInput) -> Result<TokenStream2>, input: DeriveInput) -> String {
        match derive(&input) {
            Ok(_) => panic!("expected the derive to refuse this declaration"),
            Err(error) => error.to_string(),
        }
    }

    #[test]
    fn the_derives_refuse_what_they_cannot_wire_by_name() {
        for (derive, side) in [(inputs as fn(&_) -> _, &INPUTS), (outputs, &OUTPUTS)] {
            let refused = |input| refusal(derive, input);
            assert_eq!(
                refused(parse_quote!(
                    enum E {
                        A(u32),
                    }
                )),
                side.enumeration
            );
            assert_eq!(refused(parse_quote!(union U { a: u32 })), side.union);
            assert_eq!(
                refused(parse_quote!(
                    struct S(u32);
                )),
                side.tuple
            );
            assert_eq!(
                refused(parse_quote!(
                    struct S;
                )),
                side.empty
            );
            assert_eq!(
                refused(parse_quote!(
                    struct S {}
                )),
                side.empty
            );
            assert_eq!(
                refused(parse_quote!(
                    struct S<T> {
                        a: T,
                    }
                )),
                side.generic
            );
            assert_eq!(
                refused(parse_quote!(
                    struct S<const N: usize> {
                        a: [u32; N],
                    }
                )),
                side.generic
            );
            assert_eq!(
                refused(parse_quote!(
                    struct S
                    where
                        u32: Copy,
                    {
                        a: u32,
                    }
                )),
                side.where_clause
            );
            assert_eq!(
                refused(parse_quote!(
                    #[wiring(name = "X")]
                    struct S {
                        a: u32,
                    }
                )),
                OPTION
            );
        }
        assert_eq!(
            refusal(
                inputs,
                parse_quote!(
                    struct S<'a, 'b> {
                        a: &'a mut u32,
                        b: &'b mut u32,
                    }
                )
            ),
            INPUTS.lifetime
        );
        assert_eq!(
            refusal(
                outputs,
                parse_quote!(
                    struct S<'a> {
                        a: &'a u32,
                    }
                )
            ),
            OUTPUTS.lifetime
        );
        assert!(
            inputs(&parse_quote!(
                struct S<'a> {
                    a: &'a mut u32,
                }
            ))
            .is_ok()
        );
    }

    #[test]
    fn the_wiring_is_named_after_the_struct_unless_an_attribute_says_otherwise() {
        let named =
            |input: DeriveInput, side: &Side| options(&input, side).unwrap().arcs.to_string();
        assert_eq!(
            named(
                parse_quote!(
                    struct Pricing {
                        a: u32,
                    }
                ),
                &INPUTS
            ),
            "PricingArcs"
        );
        assert_eq!(
            named(
                parse_quote!(
                    #[wiring(arcs = "Wiring")]
                    struct Pricing {
                        a: u32,
                    }
                ),
                &OUTPUTS
            ),
            "Wiring"
        );
        let both: DeriveInput = parse_quote!(
            #[wiring(arcs = "Both", inputs = "In", outputs = "Out")]
            struct Pricing {
                a: u32,
            }
        );
        assert_eq!(named(both.clone(), &INPUTS), "In");
        assert_eq!(named(both, &OUTPUTS), "Out");
    }

    #[test]
    fn the_crate_is_petritype_unless_an_attribute_says_otherwise() {
        let krate = |input: DeriveInput| {
            let path = options(&input, &INPUTS).unwrap().krate;
            quote!(#path).to_string()
        };
        assert_eq!(
            krate(parse_quote!(
                struct Pricing {
                    a: u32,
                }
            )),
            ""
        );
        assert_eq!(
            krate(parse_quote!(
                #[wiring(crate = "engine::petritype")]
                struct Pricing {
                    a: u32,
                }
            )),
            "engine :: petritype"
        );
    }

    #[test]
    fn a_key_given_twice_is_refused() {
        for input in [
            parse_quote!(
                #[wiring(arcs = "A", arcs = "B")]
                struct S {
                    a: u32,
                }
            ),
            parse_quote!(
                #[wiring(arcs = "A")]
                #[wiring(arcs = "B")]
                struct S {
                    a: u32,
                }
            ),
        ] {
            assert_eq!(refusal(inputs, input), twice("arcs"));
        }
        for (key, input) in [
            (
                "inputs",
                parse_quote!(
                    #[wiring(inputs = "A", inputs = "B")]
                    struct S {
                        a: u32,
                    }
                ),
            ),
            (
                "crate",
                parse_quote!(
                    #[wiring(crate = "::petritype", crate = "::petritype")]
                    struct S {
                        a: u32,
                    }
                ),
            ),
        ] {
            assert_eq!(refusal(inputs, input), twice(key));
        }
        // Each key once, the other derive's too, is fine.
        assert!(
            inputs(&parse_quote!(
                #[wiring(arcs = "E", inputs = "I", outputs = "O", crate = "::petritype")]
                struct S {
                    a: u32,
                }
            ))
            .is_ok()
        );
    }

    #[test]
    fn the_parameters_and_the_lifetime_never_clash_with_a_field_type() {
        let a: Ident = parse_quote!(a);
        let b: Ident = parse_quote!(b);
        let plain: Type = parse_quote!(Vec<Order>);
        let clashing: Type = parse_quote!(Option<F1>);
        let names = |fields: &[(&Ident, &Type)], written: &[Ident]| -> Vec<String> {
            fresh_params(fields, written)
                .iter()
                .map(ToString::to_string)
                .collect()
        };
        assert_eq!(names(&[(&a, &plain), (&b, &plain)], &[]), ["F0", "F1"]);
        assert_eq!(names(&[(&a, &plain), (&b, &clashing)], &[]), ["_F0", "_F1"]);
        // A struct called `F1`, or a wiring called `F0`, is a name too.
        let f1: Ident = parse_quote!(F1);
        let f0: Ident = parse_quote!(F0);
        assert_eq!(names(&[(&a, &plain), (&b, &plain)], &[f1]), ["_F0", "_F1"]);
        assert_eq!(names(&[(&a, &plain)], &[f0]), ["_F0"]);

        let higher: Type = parse_quote!(Box<dyn for<'a> Fn(&'a u32) + Send + Sync>);
        assert_eq!(fresh_lifetime(&[(&a, &plain)]).to_string(), "'a");
        assert_eq!(fresh_lifetime(&[(&a, &higher)]).to_string(), "'b");
        // Every letter taken, and the fallback too: the next one free.
        let letters: String = ('a'..='z')
            .map(|c| format!("&'{c} u32, "))
            .chain(["&'petritype u32".to_owned()])
            .collect();
        let crowded: Type = syn::parse_str(&format!("({letters})")).unwrap();
        assert_eq!(
            fresh_lifetime(&[(&a, &crowded)]).to_string(),
            "'petritype_1"
        );

        let borrowed: Type = parse_quote!(&'x mut u32);
        let x: Lifetime = parse_quote!('x);
        assert!(mentions(&borrowed, &x));
        assert!(!mentions(&plain, &x));
    }
}
