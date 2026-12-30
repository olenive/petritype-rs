# In Rust

Rust settles, when the program compiles, what Python settles when a net
is built or run: what a list or an absent value means. Rust reads this
from the types of an arc and of a transition function. These rules say
which types mean what. `in-python.md` is the twin of this file.

## What a transition function is handed

### 1. The parameter for each arc

Each arc that takes or reads fixes, by its type, the parameter that the
transition function has for it. This is settled when the program
compiles. An async function's parameters are in rule 16.

| Arc | Parameter |
| --- | --- |
| `TakeArc` | `Lent<T>` |
| `TakeArc` with `list_of`, `ResetArc` | `Vec<Lent<T>>` |
| `ReadArc` | `&T` |
| `ReadArc` with `list_of`, `SurveyArc` | `Vec<&T>` |

- Each list is oldest first. In a batch firing it is as `firing.md` 32
  says.
- `list_of(1)` hands a list of one.
- A parameter of another type does not compile.
- The parameter types of a closure are written out.

**A net parameter.** A `Param<T>` hands `T`, which is a clone of the
parameter's value. A `Param<T>` of another type than the net's
parameter is refused when the net is built.

If a clone panics as a later try launches, the firing fails there, with
the kind `FailureKind::ParameterCopy`. No further tries are made, even
if some remain. Its tokens are returned.

### 2. A `Lent<T>`

A `Lent<T>` reads its token through `&T`. It compares with `==` and `<`
as the token does, although it is not `Ord`. Neither a `Lent<T>` nor a
`&T` gives `&mut T`. A `Lent` lasts for the function's call.

### 3. A place of `Vec<U>`

At a place of `Vec<U>`, a take that declares no list hands
`Lent<Vec<U>>`, and a take with `list_of` hands `Vec<Lent<Vec<U>>>`.
The arc's type says which of the two it is, so no value is read in two
ways.

### 4. No arc copies a token

No arc copies a token. A transition function borrows each token, and
the engine keeps the token. So no arc needs a token type to be `Clone`.
The function clones what it wants to keep.

A place declared with `place` still needs its token type to be `Clone`.
A place declared with `place_no_clone` does not (rule 11).

The compiler does not refuse a change to a lock or an atomic inside a
token that the function borrows. The author of the function must leave
these unchanged (`firing.md` 11).

## What a transition function returns

### 5. The three forms of a result

The return type of a transition function picks the form of its result:

- **By position:** a tuple, with one position for each output arc, in
  order. A tuple for one arc is written `(x,)`.
- **By name:** a struct that derives `Outputs`, with a field for each
  arc.
- **By type:** a type that derives `Routed`, or an `Either`, an
  `Option` or a `Vec` of such types.

A bare value is none of these forms, and does not compile.

**A `Result`.** A transition function can return a `Result` of any of
the three forms, whose error is a `std::error::Error`. An `Err` fails
the try, and is never routed. If the firing has tries left, it tries
again; otherwise the firing fails (`firing.md` 25).

**With a placement function.** The transition function can return any
type except a `Placement`, which is refused when the net is built. The
placement function is handed what the transition function returns. It
answers a `Placement` of output arcs and tokens, in the order in which
the tokens land. Each arc is named by a handle that is taken from the
arc as it is declared, and that carries the type of the arc's place.

### 6. What a position or a field holds

For an arc to a place of `T`, a position or a field holds:

- for one token: `T`, `PassOn<T>`, `CarryOn<T>` or `Out<T>`;
- for none or one: an `Option` of one of these;
- for any number: a `Vec` of one of these, in order.

A `CarryOn<T>` is a new token that is built around stand-ins. As the
firing lands, the engine moves the nets of the taken token into it. It
lands under a new id, along an arc that does not pass on.

For an arc that leaves its amount to the function (rule 27), the
position or field holds a number, or an `Option` of a number.

### 7. The place's type decides

The type of the place decides how a value is read. This is settled when
the program compiles.

| Place | One token | None or one | Any number, along an arc that declares how many |
| --- | --- | --- | --- |
| `u32` | `u32` | `Option<u32>` | `Vec<u32>` |
| `Vec<u32>` | `Vec<u32>` | `Option<Vec<u32>>` | `Vec<Vec<u32>>` |
| `Option<u32>` | `Option<u32>`, `None` included | `Option<Option<u32>>` | `Vec<Option<u32>>` |

### 8. What is checked at build, and what when the firing lands

In this rule the three forms are those of rule 7. "One token" is a
value of the place's token type. "An `Option`" is an `Option` around
that type, and "a `Vec`" is a `Vec` around it. A place whose token type
is itself an `Option` or a `Vec` reads them as the table of rule 7
shows.

**Refused when the net is built:**

- one token along an arc that is not exactly 1;
- an `Option` along an arc that is not 0 to 1;
- a `Vec` along an arc that declares nothing;
- new tokens along an arc that passes on;
- a `PassOn` along an arc that does not pass on.

**Checked as the firing lands:**

- whether an `Out<T>` is new;
- how many tokens a routed value or a `Placement` gives an arc;
- that the arcs of a `Placement` are the transition's own.

### 9. Routing by type

Routing goes by exact type. Each payload goes along the one output arc
whose place holds its type.

- A payload that is a `Vec` is one token.
- A `Vec` of routed values is several tokens.

**Refused when the net is built:**

- a payload type that no output arc fits;
- two output arcs that fit one type;
- an output arc that no payload reaches.

### 10. Passing on, and one value for two arcs

`pass_on` takes the loan by value, so a token is passed on once. A
value for two arcs is two values: the function clones it. Both are
settled when the program compiles.

## Bounds

### 11. Bounds

Each bound is settled when the program compiles.

| Type | Bound |
| --- | --- |
| A token | `Debug + Clone + Send + Sync + 'static` |
| A token of a `place_no_clone` | the same without `Clone` |
| A token of a `place_nested` | the same with `Nested` in place of `Clone` |
| A parameter | `Clone + Send + Sync + 'static`, and with the `serde` feature `Serialize + DeserializeOwned` |
| A transition function | `Fn + Send + Sync + 'static` |
| The future of an async transition function | `Send + 'static`, on every target |

**What the bounds mean for a transition function.**

- A transition function can run on another thread.
- It keeps no state of the net between firings. Whatever must be
  remembered is a token.
- It changes what it captured only through a lock or an atomic.
- The future of an async function owns everything that it uses.

**A snapshot.** A snapshot is an owned copy of everything that a reader
of the net can see: its marking, its switches, its firings in flight,
its parameters and its counts. Taking a snapshot does not change the
net.

A snapshot is refused when it is asked for if the net has a
`place_no_clone`. Without the `serde` feature, it is also refused if
the net has a `place_nested`.

### 12. Saving with the `serde` feature

**Tokens.** With the `serde` feature, the tokens of a place are saved
only if the place is marked `serializable`. That needs
`Serialize + DeserializeOwned`, checked when the program compiles.

A save, an export of the marking and a duplicate are refused when they
are asked for if the net has a place that is not so marked, or a place
that holds a token whose `Serialize` refuses.

An enum is written as serde writes it by default, each variant under
its name. This is the form that `from-outside.md` 11 gives for one of
several classes. An enum that the program marks `untagged` is written
without the names; `from-outside.md` 10 then decides whether its tokens
are saved.

Of two variants of an untagged enum that have the same fields, the
later is read back as the earlier, so its tokens are not saved. Inside
a token, the library sees this only where the two variants hold types
of two names. Give such an enum a tag, or leave `untagged` out.

**A duplicate.** A duplicate is also refused for a token that
`from-outside.md` 10 does not save. A net that no template built is
copied from its definition, and the copy shares the designer's
functions with it. A net of a template is built again by its template.
A token that carries a net which no template built is copied by its
type's `Nested::duplicate`.

**Handles.** A handle to a place, a transition or an arc is taken by
the net that it was handed out for, by every duplicate of that net and
by duplicates of those. It means the place, transition or arc of the
net that it is given to. Every other net refuses it, a net restored
from the first net's save among them. A duplicate of a net of a
template takes the original's handles only if the template declared
the same names, types and arcs in the same order. Otherwise it takes
its own handles alone.

**Parameters.** With the feature, a parameter's value is written and
read back as `from-outside.md` 6 asks. The two values are compared by
everything that the value's `Serialize` writes. Without the feature,
nothing is saved, and nothing is asked of a parameter.

## Batch firing

### 13. A batch transition

On a batch transition (`firing.md` 29):

- Every output position or field of what the transition function
  returns is a `Vec`. This includes an arc that declares nothing. One
  token or an `Option` along an output arc is refused when the net is
  built.
- `batch_at_most_any` removes a most.
- The firing that the function asks for has `times`. It is an
  `Option<u64>` wherever it is reported, and it is `None` on any other
  transition.
- A bound is a `u64`. A bound above 2^63 - 1 is refused when the net is
  built (`firing.md` 29).
- An arc of a fixed amount is declared as on any other transition
  (rule 25), with the amount for one time.

## An async transition function

### 14. Declaring an async transition function

A transition function is async if the builder declares it so, with
`transition_async`. Its closure returns a future (`firing.md` 14).

**Not built yet.** An async transition function cannot yet be used on
an arc that reaches into the nets that its tokens carry
(`nets-inside-nets.md` 11), or on an arc that cancels what is reserved
(`arcs.md` 3). Both are refused when the net is built.

### 15. The executor

The executor of an async function is a `Spawner`. The program hands it
to the net after the net is built. There are two kinds of `Spawner`:

- one runs work on threads of its own;
- the other runs work only on the thread that calls the net.

A `Spawner` is held in memory only, as `wake_on_return` is. The
`Spawner` of the outermost net serves every net in its tree. A net that
is rebuilt, restored, duplicated or taken out of its tree has no
`Spawner` until it is given one.

`wake_on_return` is called when an async function returns, as it is
when a thread returns.

### 16. What an async transition function is handed

An async transition function is handed:

- an owned loan of each token that it takes or reads: a `Loan<T>` or a
  `ReadLoan<T>`. A loan is read and compared as a `Lent` is;
- a list of loans, wherever a function on a thread is handed a list (a
  list arc, a batch firing);
- a clone of each parameter;
- its firing.

**A loan that is moved out of the future.** Such a loan keeps its token
in use until the loan is dropped. Until then, the loan counts as an
abandoned function does for `firing.md` 23 and
`nets-inside-nets.md` 20: what a cancel asked in that token's net ends
once the loan is back.

**When a dropped loan is noticed.** The net whose function was handed
the loan finds that the loan has been dropped at one of these moments:

- the next call that lands, of that net or of a net around it;
- when it lends a net inside it to a scope (rule 19).

`waiting` and `token_held_by` report what was found at the last such
moment. So they can still report a loan after the program has dropped
it, until one of these moments comes.

**A run does not wait for a loan that the program keeps,** because
nothing tells the run when the loan is dropped.

- A run that ends while such a loan keeps a token whose net has a
  firing in flight or something enabled is not at rest (`firing.md` 4).
- If the net waits for nothing else, the answer to what it waits for
  (`time.md` 20) names that token, and the firing in which the loan
  was handed.

### 17. Stopping an async transition function

The future of a stopped async transition function is dropped
(`firing.md` 18).

- If the future is waiting, it is dropped at once.
- Otherwise it is dropped as soon as the step that it is in returns.
  The function is abandoned until then.

After that, none of its code runs except its `Drop`. A panic in its
`Drop` is its failure (`firing.md` 19, 20).

A task that its executor lets go of is judged by the time at which it
is dropped (`firing.md` 18).

### 18. A call that would block on the calling thread

If the net's executor runs work only on the calling thread, a call that
would block on an async function is refused, because nothing runs the
function while that thread waits. The refusal says why, and the call
does none of what it was asked to do. These calls are refused:

- a wait for a firing in flight, for a try that is not yet launched, or
  for the return of an abandoned function. A fire that waits is
  included;
- a step that waits, if the function of any firable transition is
  async. It is refused before it launches anything, because which
  transitions it would launch is known only once it has launched them.

A call that is refused in this way still lands what has returned and
launches the tries that are due, as every call does (`firing.md` 2).

A run that comes to such a wait ends with that error. Its firings in
flight are left for `catch_up`.

## A net that a scope lends

### 19. A call on a net that a scope lends

A call on a net that a scope lends (`nested_scope`, `subnet_scope`)
reaches that net and the nets inside it. The nets around it belong to
the scope until the scope ends. In the nets around, until the scope
ends:

- a result that has come back keeps its thread;
- a try that is due is not launched (`firing.md` 2);
- a wait for a firing that has not ended there is refused
  (`firing.md` 27).

A run until an instant of a net that a scope lends, on a clock that
stands still (`time.md` 26), does nothing in the nets around. A try, a
deadline or a firing in flight there is a thing that it cannot do. It
never moves the clock past one, and it ends at the first, naming it
(`firing.md` 36).

- Such a run names every firing that is in flight in the nets around
  as it ends, whatever else kept it from moving the clock.
- A transition that is due in a net around can wait for a token in
  use besides. The run does not name that token: to find it would ask
  functions of nets that the scope holds.
- A firing around that holds the run's net does not arise: a scope is
  refused while such a firing holds the net.
- The nets that one token carries are lent together, and each is
  around the others. A run goes by what is due in them, and by what
  is in flight there, as each change and each call of them left it.
- The horizon (`time.md` 25) cannot be changed while a scope lasts.

A run holds the nets around it in the same way until the run ends. So
no firing in those nets takes hold of the run's net while the run
sleeps (`time.md` 21).

**Observers.**

- An observer can be attached to a subnet while a firing holds the
  subnet at a port.
- An observer cannot be attached to a net that a token carries while a
  firing reads or has taken the token, because `observe` needs the net
  to itself.

## An abandoned transition function

### 20. What an abandoned function reads

An abandoned transition function (`firing.md` 17) reads the nets of its
tree as it was handed them. What it borrows cannot change until it
returns, which the compiler guarantees. The exception is a change
through a lock or an atomic (rule 4).

## A binding function

### 21. A binding function

A binding function is declared with
`BindingFunction::function(name, asks, gives, f)`. It is handed what
`asks` names. The type of each of its parameters is read when the net
is built, as a guard's are.

| Asked for | Handed |
| --- | --- |
| a net parameter, or an arc the engine picks that declares no list | `&T` |
| an arc the engine picks that declares a list, or a survey arc | `&[&T]` |
| an arc it decides | `Candidates<'_, T>`, which derefs to `[&T]`, oldest first, with `.level()`, its place's `Level<i64>`, and `.at_least` and `.at_most`, the arc's limits, the latter `None` for none |
| an output arc | `&Level<i64>` |
| an arc at a quantitative place, input or output | `&AmountArc<Q>` (rule 25) |

**What it answers.** It answers an `Option` of a tuple, in the order of
`gives`:

- for each arc, a `Vec<&T>` of its candidates, which are matched as
  `filter_all` matches them;
- for each amount, an `i64` or an `f64`, whichever its places hold.

It answers `None` if nothing can move.

**Errors.**

- Refused when the net is built: an arc or an amount that is left out
  of `gives`; a name in `gives` that is neither an arc nor an amount;
  a number of the other type.
- Any other error (`enabling.md` 19) panics, as a guard that fails
  does.
- A refusal when the net is built is
  `BuildError::BindingFunctionRefused`. For an amount that is left out
  or has the other type, it is `BuildError::AmountArcsRefused`, which
  is hidden for now.

**The standard binding functions.**

- `BindingFunction::as_much_as_fits(name)`, with the name of an arc or
  of an amount;
- `BindingFunction::declaration_order(arcs)`;
- `BindingFunction::even_shares(arcs)`;
- `BindingFunction::cut_to_limits(name, asks, gives, f)`, which takes
  what `function` takes.

**Limits of arcs.**

- A limit of an arc that takes all is a `u32`, or a `Parameter` that
  holds one: `ResetArc::new(p).at_least(1)` and
  `.at_most(Parameter::named("load"))`.
- The `at_least` of a survey arc is a `u32` only.
- `at_most` on any other input arc of tokens does not compile.

## A refused write

### 22. The errors of a refused write

**A write.** A refused write (`from-outside.md` 2) is the `NetError` of
the reason that leads. Its `also` holds the other reasons, each as a
`NetError` of its own, in their order. If what a write names does not
exist, that is reported alone, by a variant that has no `also`.

No scope lends a net that a firing holds (rule 19). So the library
reports no other reason for a write into such a net. The runner reads
the net and reports them all.

A token that is given as JSON and does not decode is
`NetError::InvalidToken`.

**A load.** A refused load is reported in the same way, with these
differences:

- each reason of a subnet is a `NetError::CannotLoadSubnet`, whose
  source is that reason;
- a reason about a parameter or a transition of the net itself is a
  `NetError::CannotLoadPart`, whose source is that reason;
- a load can name several things that do not exist. They are reported
  by the first of them, whose `also` holds the others.

A restore reports every reason in words only.

## A quantitative place

### 23. Declaring a quantitative place, and its level

**Declaring one.** A quantitative place is declared with
`NetBuilder::quantitative_place::<Q>(name)`, where `Q` is `i64` or
`f64`.

- `seed_amount` gives its initial number.
- `capacity` and `minimum` take numbers of `Q`.
- `absolute_tolerance` and `relative_tolerance`
  (`quantitative-places.md` 7) take a `QuantityRef<f64>`. So a
  tolerance on a place of `i64`, or on a place of tokens, does not
  compile. `Level` has both under those names. They are `None` in whole
  numbers.

**Its handle.** The handle of a quantitative place is a
`QuantityRef<Q>`. It is not a `PlaceRef`.

- An operation on tokens through the handle does not compile.
- An operation on tokens that names the place by its id or by a string
  is refused with `NetError::QuantitativePlace`.
- A read by an id that can answer no error finds no token there.

**Levels.** `Net::level` reads a level. The level of a place in a
subnet is read in that subnet (`Net::subnet`).

A level is made by hand in named steps: `Level::of(amount)`, then one
step for each other figure, then `build` at the end.
`absolute_tolerance` and `relative_tolerance` are steps of a level of
`f64` only. `build` answers every `LevelRefusal`, in order, in one
`LevelRefused`.

### 24. Writing an amount

- `Net::add_amount`, `remove_amount` and `set_amount` write an amount,
  by the place's handle, in the net that the place is in.
- The commands are `Command::AddAmount`, `RemoveAmount` and
  `SetAmount`. A command names a port by the place that the net around
  has for it.
- An observer is told `Event::AmountAdded` and `AmountRemoved`.
- The errors are `NetError::UnfitAmount`, `WithinTolerance` and
  `AmountBeingRead`. For the place's two limits they are
  `AmountPastCapacity` and `AmountBelowMinimum`, which are both hidden
  for now.
- No transition function writes an amount: a `CarriedNet` has no call
  for it.

### 25. An arc at a quantitative place

An arc at a quantitative place is given to `amount_arc` on the
transition, beside the transition's tuples. It is one of:

- `place.take(q)`;
- `place.read(q)`;
- `place.survey()`, with `.at_least(q)` if wanted;
- `place.inhibit_from(q)`;
- `place.put(q)`.

Each is then given its name with `.named(arc)`.

- `q` has the place's type.
- The amount of an inhibitor arc is always written.
- No result goes along such an arc.

**What the functions are handed.**

- A guard and a priority function that name an arc that takes, reads or
  surveys are handed an `&AmountArc<Q>`.
- A transition function asks for an `AmountArc<Q>` with
  `Amount::<Q>::named(arc)` among its inputs.

An `AmountArc` has `arc_amount`, `level`, `at_least` and `at_most`.
`arc_amount` is an `Option`. It is `None`, to a binding function, for
an amount that is not settled yet. `at_most` is `None` if the arc has
none.

**Tokens before amounts.** Limits of one sort (an arc's most, a
minimum, or the room) can hold a transition back both for tokens and
for an amount. The limit for tokens is the one reported.

### 26. A transition with no transition function

A transition with no transition function is declared with
`NetBuilder::transition_no_function(name)`. Its arcs of tokens are
given one by one, with `input_arc(arc)`. This is hidden for now.

What `quantitative-places.md` 39 refuses does not compile on such a
transition. There are two exceptions, which are refused when the net is
built: a reach, and a transition that takes no amount and puts no
amount.

A launch that hands such a transition a value is refused with
`NetError::LaunchValueForNoFunction`, which is hidden for now.

### 27. An arc that leaves its amount to the transition function

Such an arc is declared with `place.put_by_function()`, with
`at_least(q)` if wanted, and with `at_most(q)` or `at_most_any()`. It
is declared among the transition's outputs: in a tuple, with
`named(arc)` last; in a struct, named by its field.

- The function gives a number of the place's type in that position or
  field, or an `Option` of one.
- `None` puts nothing. That counts as an amount of 0, which is checked
  against the arc's limits (`quantitative-places.md` 38).
- The amount is never routed by its type.
- An arc with no most does not compile.

### 28. An arc that names its amount

An arc that names its amount is declared with
`place.take_named(amount)` or `place.put_named(amount)`, with
`at_least(q)` and `at_most(q)` if wanted, and then `named(arc)`. It is
given to `amount_arc`.

Each limit of such an arc, and each limit of an arc of rule 27, is a
number of `Q` or a `Parameter` that holds a `Q`. A parameter of another
type is refused when the net is built.

- A guard and a priority function name an amount as they name an arc.
  They are handed `&Q`.
- A transition function asks for the amount by its name, with
  `AmountByName::<Q>::named(amount)` among its inputs, and is handed
  the `Q`. This is hidden for now. It can also ask for an arc that
  moves the amount (rule 25).

**Refused when the net is built:** a name that is not an amount of the
transition, and a `Q` of the other type.

### 29. A quantitative port

The net around a subnet gets a quantitative port of the subnet with
`NetBuilder::quantitative_port_of::<Q>(subnet, name)`, which is hidden
for now. It gives a `QuantityRef<Q>`. The net around reads, writes and
makes arcs by this handle as it does at its own places.

What the port declares, its initial number included, is declared where
the subnet is defined. It is refused on this handle.

A net can be refused as it arrives because an arc reaches a
quantitative place in it (`nets-inside-nets.md` 19). That refusal is a
`NetError::ReachesAnAmount`, or a `BuildError::ReachesAnAmount` in the
initial marking. Both are hidden for now.

### 30. Saving, loading and the runner

A net with quantitative places is saved and loaded like any other net,
and the protocol runner serves it like any other net.

- A real in a request is the `f64` nearest to its text.
- A program that reads a saved text with `serde_json` alone may be
  handed a real that is off in its last digit, unless that crate's
  feature `float_roundtrip` is on.
- A whole number in JSON is accepted for the real nearest to it.
- An `i64` in a `Command` of the program's own is accepted for a real
  only if an `f64` holds it exactly.
