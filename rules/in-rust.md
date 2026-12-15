# In Rust

Rust settles when the program compiles what Python settles as a net is
built or run: what a list or an absent value means, read from the types
of an arc and of a body. These rules say which types say what;
`in-python.md` is its twin.

## What a body is handed

1. Each arc that takes or reads fixes its body parameter by its type when
   the program compiles: a `TakeArc` hands `Lent<T>`; a `TakeArc` with
   `list_of`, and a `ResetArc`, hand `Vec<Lent<T>>`; a `ReadArc` hands
   `&T`; a `ReadArc` with `list_of`, and a `SurveyArc`, hand `Vec<&T>`;
   each list oldest first. A `list_of(1)` hands a list of one. A
   parameter of another type does not compile, and a closure's parameter
   types are written out. A `Param<T>` hands `T`, a clone; one of another
   type than the net's parameter is refused when the net is built.
2. A `Lent<T>` reads its token through `&T` and compares with `==` and
   `<` as the token does, though it is not `Ord`; neither gives `&mut T`,
   and a loan lasts the body's call.
3. At a place of `Vec<U>`, a take that declares no list hands
   `Lent<Vec<U>>` and one with `list_of` hands `Vec<Lent<Vec<U>>>`: the
   arc's type says which, so no value is read two ways.
4. No arc copies a token: a body borrows each token the engine keeps, so
   no arc needs a token type to be `Clone`. A body clones what it keeps.

## What a body returns

5. The return type picks the form: a tuple, one position per output arc
   in order, `(x,)` for one; a struct deriving `Outputs`, a field per arc
   by name; a type deriving `Routed`, or an `Either`, `Option` or `Vec`
   of such types, by type; or a `Distribution` of places and tokens. A
   `Result` of any of them, its error a `std::error::Error`, fails the
   firing on `Err`, and never routes. With an output distribution
   function, the form is read from what that function returns. A bare
   value is no form and does not compile.
6. For an arc to a place of `T`, a position or a field holds `T`,
   `PassOn<T>`, `CarryOn<T>` or `Out<T>` for one token, an `Option` of
   one for none or one, and a `Vec` of one for any number, in order. A
   `CarryOn<T>` is a new token, built around stand-ins, into which the
   engine moves the taken token's nets as the firing lands; it lands
   under a new id, along an arc that does not pass on.
7. The place's type decides, when the program compiles: `Vec<u32>` is one
   token at a place of `Vec<u32>` and one per element at a place of
   `u32`; `Option<u32>` is one token at a place of `Option<u32>`, `None`
   included, and none or one at a place of `u32`; none or one for a place
   of `Option<u32>` is an `Option<Option<u32>>`. Several tokens for a
   place of `Vec<u32>` are a `Vec<Vec<u32>>`, along an arc that declares
   how many.
8. Refused when the net is built: one token along an arc that is not
   exactly 1, an `Option` along one that is not 0 to 1, a `Vec` along one
   that declares nothing, new tokens along an arc that passes on, and
   `PassOn` along one that does not. Whether an `Out<T>` is new, and how
   many tokens a routed value or a `Distribution` gives an arc, are
   checked as the firing lands.
9. Routing goes by exact type: each payload to the one output place of
   its type, a payload that is a `Vec` as one token; a `Vec` of routed
   values is several. Refused when built: a payload type with no output
   place, two output places of one type, and an output place no payload
   reaches.
10. `pass_on` takes the loan by value, so a token is passed on once; a
    value for two arcs is two values, the body cloning it. Both are
    settled when the program compiles.

## Bounds

11. A token type is `Debug + Clone + Send + Sync + 'static`; a
    `place_no_clone` drops `Clone`, and a snapshot of its net is then
    refused when asked; a `place_nested` type implements `Nested` in
    place of `Clone`. A snapshot is an owned copy of everything a reader
    of the net can see, its marking, switches, firings in flight,
    parameters and counts, taken without changing the net. A body is
    `Fn + Send + Sync + 'static`, so it keeps no state and may run on
    another thread; a parameter is `Clone + Send + Sync + 'static`. Each
    bound is settled when the program compiles.
12. With the `serde` feature, a place's tokens are saved only once it is
    marked `serializable`, which needs `Serialize + DeserializeOwned`
    when the program compiles. A save, an export of the marking or a
    duplicate of a net with a place not so marked is refused when asked,
    and so is one holding a token whose `Serialize` refuses.

## Batch firing

13. On a batch transition (`firing.md` 27) every output position or
    field of the body is a `Vec`, an arc that declares nothing included.
    Refused when the net is built: one token or an `Option` along an
    output arc of a batch transition. `batch_at_most_any` unsets a most.
    The firing a body asks for has `times`, `None` on any other
    transition.
