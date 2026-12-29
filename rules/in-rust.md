# In Rust

Rust settles when the program compiles what Python settles as a net is
built or run: what a list or an absent value means, read from the types
of an arc and of a transition function. These rules say which types say
what; `in-python.md` is its twin.

## What a transition function is handed

1. Each arc that takes or reads fixes the transition function's
   parameter for it by its type when the program compiles (an async
   one's as rule 16 says):

   | Arc | Parameter |
   | --- | --- |
   | `TakeArc` | `Lent<T>` |
   | `TakeArc` with `list_of`, `ResetArc` | `Vec<Lent<T>>` |
   | `ReadArc` | `&T` |
   | `ReadArc` with `list_of`, `SurveyArc` | `Vec<&T>` |

   Each list is oldest first (in a batch, as `firing.md` 32 says), and a
   `list_of(1)` hands a list of one. A parameter of another type does
   not compile, and a closure's parameter types are written out.

   A `Param<T>` hands `T`, a clone; one of another type than the net's
   parameter is refused when the net is built. A clone that panics as a
   later try launches fails the firing there, whatever tries remain, of
   kind `FailureKind::ParameterCopy`, its tokens back.
2. A `Lent<T>` reads its token through `&T` and compares with `==` and
   `<` as the token does, though it is not `Ord`; neither gives
   `&mut T`, and a `Lent` lasts the function's call.
3. At a place of `Vec<U>`, a take that declares no list hands
   `Lent<Vec<U>>` and one with `list_of` hands `Vec<Lent<Vec<U>>>`: the
   arc's type says which, so no value is read two ways.
4. No arc copies a token: a transition function borrows each token the
   engine keeps, so no arc needs a token type to be `Clone`. It clones
   what it keeps. The compiler does not refuse changing a lock or an
   atomic inside a token it borrows; leaving it unchanged is the
   author's to keep (`firing.md` 11).

## What a transition function returns

5. The return type picks the form:
   - by position, a tuple, one position per output arc in order, `(x,)`
     for one;
   - by name, a struct deriving `Outputs`, a field per arc;
   - by type, a type deriving `Routed`, or an `Either`, `Option` or
     `Vec` of such types.

   A `Result` of any of them, its error a `std::error::Error`, fails the
   firing on `Err`, and never routes. A bare value is no form and does
   not compile.

   With a placement function, the transition function may return any
   type except a `Placement`, which is refused when the net is built.
   The placement function is handed it and answers a `Placement` of
   output arcs and tokens, in the order its tokens land, each arc named
   by a handle taken from it as declared, which carries its place's
   type.
6. For an arc to a place of `T`, a position or a field holds `T`,
   `PassOn<T>`, `CarryOn<T>` or `Out<T>` for one token, an `Option` of
   one for none or one, and a `Vec` of one for any number, in order. A
   `CarryOn<T>` is a new token, built around stand-ins, into which the
   engine moves the taken token's nets as the firing lands; it lands
   under a new id, along an arc that does not pass on. For an arc that
   leaves its amount to the function (27) it holds a number, or an
   `Option` of one.
7. The place's type decides, when the program compiles:

   | Place | One token | None or one | Any number, along an arc that declares how many |
   | --- | --- | --- | --- |
   | `u32` | `u32` | `Option<u32>` | `Vec<u32>` |
   | `Vec<u32>` | `Vec<u32>` | `Option<Vec<u32>>` | `Vec<Vec<u32>>` |
   | `Option<u32>` | `Option<u32>`, `None` included | `Option<Option<u32>>` | `Vec<Option<u32>>` |

8. Refused when the net is built: one token along an arc that is not
   exactly 1, an `Option` along one that is not 0 to 1, a `Vec` along
   one that declares nothing, new tokens along an arc that passes on,
   and `PassOn` along one that does not. Checked as the firing lands:
   whether an `Out<T>` is new, how many tokens a routed value or a
   `Placement` gives an arc, and that a `Placement`'s arcs are the
   transition's own.
9. Routing goes by exact type: each payload along the one output arc
   whose place holds its type, a payload that is a `Vec` as one token; a
   `Vec` of routed values is several. Refused when the net is built: a
   payload type no output arc fits, two output arcs that fit one type,
   and an output arc no payload reaches.
10. `pass_on` takes the loan by value, so a token is passed on once; a
    value for two arcs is two values, the function cloning it. Both are
    settled when the program compiles.

## Bounds

11. Each bound is settled when the program compiles:

    | Type | Bound |
    | --- | --- |
    | A token | `Debug + Clone + Send + Sync + 'static` |
    | of a `place_no_clone` | without `Clone` |
    | of a `place_nested` | `Nested` in place of `Clone` |
    | A parameter | `Clone + Send + Sync + 'static`, and with the `serde` feature `Serialize + DeserializeOwned` |
    | A transition function | `Fn + Send + Sync + 'static` |
    | An async one's future | `Send + 'static`, on every target |

    So a transition function may run on another thread. It keeps no
    state of the net's between firings, since what must be remembered is
    a token, and it changes what it captured only through a lock or an
    atomic. An async one's future owns all it uses.

    A snapshot is an owned copy of everything a reader of the net can
    see, its marking, switches, firings in flight, parameters and
    counts, taken without changing the net. One of a net with a
    `place_no_clone`, or, without the `serde` feature, with a
    `place_nested`, is refused when asked.
12. With the `serde` feature, a place's tokens are saved only once it is
    marked `serializable`, which needs `Serialize + DeserializeOwned`
    when the program compiles. A save, an export of the marking or a
    duplicate of a net with a place not so marked, or holding a token
    whose `Serialize` refuses, is refused when asked.

    With the feature a parameter's value is written and read back as
    `from-outside.md` 6 asks, compared by all that its `Serialize`
    tells; without it nothing is saved, and nothing is asked.

## Batch firing

13. On a batch transition (`firing.md` 29) every output position or
    field of what the transition function returns is a `Vec`, an arc
    that declares nothing included; one token or an `Option` along an
    output arc is refused when the net is built. `batch_at_most_any`
    unsets a most. The firing the function asks for has `times`, `None`
    on any other transition: an `Option<u64>` wherever it is told. A
    bound is a `u64`, refused above 2^63 - 1 when the net is built
    (`firing.md` 29). An arc of a fixed amount is declared as on any
    other transition (25), for one time.

## An async transition function

14. A transition function is async where the builder declares it so,
    `transition_async`, its closure returning a future (`firing.md` 14).
    Not built yet, and refused when the net is built: an async
    transition function on an arc that reaches into the nets its tokens
    carry (`nets-inside-nets.md` 11) or that cancels what is reserved
    (`arcs.md` 3).
15. Its executor is a `Spawner` the program hands the net after it is
    built, made as one of two kinds: one runs work on threads of its
    own, the other only on the thread that calls the net. It is held in
    memory only, as `wake_on_return` is: the outermost net's serves
    every net in its tree, and a net rebuilt, restored, duplicated or
    taken out of its tree has none until given one. `wake_on_return` is
    called at an async function's return as at a thread's.
16. An async transition function is handed an owned loan of each token
    it takes or reads, `Loan<T>` or `ReadLoan<T>`, read and compared as
    a `Lent` is; a list of loans where a function on a thread is handed
    a list (a list arc, a batch firing); a parameter's clone; and its
    firing. A loan moved out of the future keeps its token in use until
    it is dropped, and counts until then as its abandoned function does
    for `firing.md` 23 and `nets-inside-nets.md` 20: what a cancel asked
    in that token's net ends once the loan is back. The net whose
    function was handed the loan finds it dropped at the next call that
    lands, of that net or of one around it, or as it lends a net inside
    it to a scope (rule 19); `waiting` and `token_held_by` say what was
    last found. A run waits for no
    loan the program keeps, since nothing tells it when one is dropped:
    one that ends while such a loan keeps a token whose net has a firing
    in flight or something enabled is not at rest (`firing.md` 4), and
    where the net waits for nothing else it names that token and the
    firing the loan was handed in.
17. A stopped async transition function's future is dropped
    (`firing.md` 18): at once if it is waiting, else as soon as the step
    it is in returns, the function abandoned until then. None of its
    code runs after that except its `Drop`, a panic of which is its
    failure (`firing.md` 19, 20). A task its executor lets go of is
    judged by the time as it is dropped (`firing.md` 18).
18. Where the net's executor runs work only on the calling thread, a
    call that would block on an async function is refused, saying why,
    and does nothing of what it was asked, since nothing runs the
    function while that thread waits:
    - a wait for a firing in flight, for a try not yet launched or for
      an abandoned function's return, a fire that waits included;
    - a step that waits, before it launches anything, where any firable
      transition's function is async, since which of them it would
      launch is known only once it has launched.

    A call so refused still lands what has returned and launches the
    tries that are due, as every call does (`firing.md` 2). A run that
    comes to such a wait ends with that error, its firings in flight
    left for `catch_up`.

## A net a scope lends

19. A call on a net a scope lends (`nested_scope`, `subnet_scope`)
    reaches that net and the nets inside it; the nets around it are the
    scope's until it ends. There a result that has come back around
    keeps its thread until the scope ends, and a try due around is not
    launched (`firing.md` 2). A run holds the nets around it so until it
    ends, so no firing there takes hold of its net while it sleeps
    (`time.md` 21). An observer may be attached to a subnet while a
    firing holds it at a port. To a net that a token carries it may not
    while a firing reads or has taken the token, since `observe` needs
    the net to itself.

## An abandoned transition function

20. An abandoned transition function (`firing.md` 17) reads the nets of
    its tree as it was handed them: what it borrows cannot change until
    it returns, as the compiler holds, except through a lock or an
    atomic (rule 4).

## A binding function

21. A binding function, `BindingFunction::function(name, asks, gives,
    f)`, is handed what `asks` names, each parameter's type read when
    the net is built, as a guard's are:

    | Asked for | Handed |
    | --- | --- |
    | a net parameter, or an arc the engine picks that declares no list | `&T` |
    | an arc the engine picks that declares a list, or a survey arc | `&[&T]` |
    | an arc it decides | `Candidates<'_, T>`, which derefs to `[&T]`, oldest first, with `.level()`, its place's `Level<i64>`, and `.at_least` and `.at_most`, the arc's limits, the latter `None` for none |
    | an output arc | `&Level<i64>` |
    | an arc at a quantitative place, input or output | `&AmountArc<Q>` (25) |

    It answers an `Option` of a tuple in the order of `gives`: for each
    arc a `Vec<&T>` of its candidates, matched as `filter_all` matches,
    and for each amount an `i64` or an `f64`, as its places hold; or
    `None` where nothing can move. An arc or an amount left out of
    `gives`, a name there that is neither and a number of the other type
    are refused when the net is built; any other error (`enabling.md`
    19) panics, as a guard that fails does. The standard ones are
    `BindingFunction::as_much_as_fits(name)`, an arc's or an amount's,
    `::declaration_order(arcs)`, `::even_shares(arcs)` and
    `::cut_to_limits(name, asks, gives, f)`, which takes what `function`
    does. A refusal when the net is built is
    `BuildError::BindingFunctionRefused`, or, of an amount left out or
    of the other type, `BuildError::AmountArcsRefused`, hidden for now.

    A limit of an arc that takes all is a `u32`, or a `Parameter` that
    holds one: `ResetArc::new(p).at_least(1)` and
    `.at_most(Parameter::named("load"))`. A survey arc's `at_least` is a
    `u32` alone. `at_most` on any other input arc of tokens does not
    compile.

## A refused write

22. A refused write (`from-outside.md` 2) is the `NetError` of the
    reason that leads; its `also` holds the others, each a `NetError` of
    its own, in their order. What does not exist is told alone, by a
    variant with no `also`. No scope lends a net a firing holds (19), so
    the library tells no other reason of a write into one; the runner
    reads the net and tells them all.

    A token given as JSON that does not decode is
    `NetError::InvalidToken`. A refused load is told alike, each reason
    of a subnet as a `NetError::CannotLoadSubnet` whose source is that
    reason, and one about a parameter or a transition of the net itself
    as a `NetError::CannotLoadPart` whose source is it. The names a
    load gives that are not there are told by the
    first of them, whose `also` holds the others; a restore tells every
    reason in words alone.

## A quantitative place

23. A quantitative place is `NetBuilder::quantitative_place::<Q>(name)`,
    `Q` an `i64` or an `f64`; `seed_amount` gives its initial number,
    and `capacity` and `minimum` take numbers of `Q`.
    `absolute_tolerance` and `relative_tolerance`
    (`quantitative-places.md` 7) take a `QuantityRef<f64>`, so one on a
    place of `i64` or of tokens does not compile, and `Level` has both by
    those names, `None` in whole numbers. Its handle,
    `QuantityRef<Q>`, is no `PlaceRef`: an act on tokens there does not
    compile, and one that names the place by its id or by a string is
    refused, `NetError::QuantitativePlace`. A read by an id that answers
    no error finds no token there. `Net::level` reads a level, of a
    place in a subnet in that subnet (`Net::subnet`). A level is made
    by hand in named steps, `Level::of(amount)`, one for each other
    figure and `build` at the end. `absolute_tolerance` and
    `relative_tolerance` are steps of a level of `f64` alone. `build`
    answers every `LevelRefusal`, in order, in one `LevelRefused`.
24. `Net::add_amount`, `remove_amount` and `set_amount` write one, by
    its handle, in the net it is in; the commands are
    `Command::AddAmount`, `RemoveAmount` and `SetAmount`, and one names
    a port by the place the net around has for it. An observer is told
    `Event::AmountAdded` and `AmountRemoved`. The errors are
    `NetError::UnfitAmount`, `WithinTolerance` and `AmountBeingRead`,
    and for the place's two limits `AmountPastCapacity` and
    `AmountBelowMinimum`, both hidden for now. No transition function
    writes one: a `CarriedNet` has no such call.
25. An arc there is given to `amount_arc` on the transition, beside its
    tuples: `place.take(q)`, `place.read(q)`, `place.survey()`, with
    `.at_least(q)` where wanted, `place.inhibit_from(q)` or
    `place.put(q)`, each then `.named(arc)`. `q` is of the place's type,
    an inhibitor's is always written, and no result goes along such an
    arc. A guard and a priority function that name one that takes, reads
    or surveys are handed an `&AmountArc<Q>`, and a transition function
    asks for an `AmountArc<Q>` with `Amount::<Q>::named(arc)` among its
    inputs. It has `arc_amount`, an `Option`, `None` to a binding
    function where the amount is not settled yet, `level`, `at_least`
    and `at_most`, the last `None` for none. Where limits of one sort,
    an arc's most, a minimum or the room, hold a transition back both
    for tokens and for an amount, the one for tokens is told.
26. A transition with no transition function is
    `NetBuilder::transition_no_function(name)`, its arcs of tokens given
    one by one with `input_arc(arc)`, hidden for now. What
    `quantitative-places.md` 39 refuses does not compile there, but for
    a reach and a transition that takes and puts no amount, which are
    refused when the net is built. A launch that hands it a value is
    refused, `NetError::LaunchValueForNoFunction`, hidden for now.
27. An arc that leaves its amount to the transition function is
    `place.put_by_function()`, with `at_least(q)` where wanted and
    `at_most(q)` or `at_most_any()`, among the transition's outputs: in
    a tuple `named(arc)` last, in a struct named by its field. The
    function gives a number of the place's type in that position or
    field, or an `Option` of one, where `None` puts nothing, an amount
    of 0 judged by the arc's limits (`quantitative-places.md` 38); it is
    never routed by its type. An arc with no most does not compile.
28. An arc that names its amount is `place.take_named(amount)` or
    `place.put_named(amount)`, with `at_least(q)` and `at_most(q)` where
    wanted, then `named(arc)`, given to `amount_arc`. Each limit, and
    each of 27, is a number of `Q` or a `Parameter` that holds a `Q`; a
    parameter of another type is refused when the net is built. A guard
    and a priority function name an amount as they name an arc, and are
    handed `&Q`; a transition function asks for an arc that moves it.
29. A quantitative port of a subnet is
    `NetBuilder::quantitative_port_of::<Q>(subnet, name)`, hidden for
    now, a `QuantityRef<Q>`: the net around reads, writes and makes arcs
    by it as at its own places. What the port declares, its initial
    number included, is said where the subnet is defined, and refused on
    this handle. A net refused as it arrives because an arc reaches a
    quantitative place in it (`nets-inside-nets.md` 19) is a
    `NetError::ReachesAnAmount`, or a `BuildError::ReachesAnAmount` in
    the initial marking, both hidden for now.
30. A net with quantitative places is saved and loaded, and the protocol
    runner serves it, as any other. A real in a request is the `f64`
    nearest to its text. A program that reads a saved text by
    `serde_json` alone may be handed a real a last digit off, unless
    that crate's feature `float_roundtrip` is on. A whole number in JSON
    serves for the real nearest to it; an `i64` in a `Command` of a
    program's own, only where an `f64` holds it exactly.
