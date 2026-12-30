# In Python

Python settles at run time what a list, a `None` or an annotation
means, so the same value could be read in two ways. These rules say
which way the library reads each one, and when it checks.
`in-rust.md` is the twin of this file.

## What a transition function is handed

### 1. Arguments by arc name

Each input arc of tokens that takes or reads hands the transition
function an argument under the arc's name.

- An arc that declares no `list_of` hands one token.
- An arc that declares `list_of`, even `list_of=1`, hands a list,
  oldest first. In a batch firing the list is as `firing.md` 32 says.

The arc decides which of the two it is. The annotation never does. The
annotations of a binding function say only which arcs it decides
(rule 24).

An arc of an amount is handed only to an argument that has the arc's
name (rule 20).

### 2. Annotations of the arguments

When the net is built, the library checks the annotations of the
arguments:

- An arc that declares `list_of` needs its argument annotated
  `list[T]`, where `T` is the type of its place, or `list[Any]`.
- An arc that declares no `list_of` needs no annotation. If one is
  given, it must be `T` or `Any`.

Annotations are compared as written. `Annotated` and a type alias are
looked through, and `Any` agrees with anything. So these are refused:

- `Optional[int]` or `float` for a place of `int`;
- a base class for a place of its subclass;
- `list[...]` with no `list_of`, at a place of `Any`.

### 3. Annotations that the library cannot read

The library reads no annotation of a `functools.partial` or of a
callable object.

Under `from __future__ import annotations`, a class that is defined
inside a function leaves the annotations of its body as text. Such
annotations are refused wherever they are checked.

### 4. A place of lists

At a place of lists (rule 7), one token is one list, which may be `[]`.
An arc that declares `list_of` hands a list of lists.

### 5. Copies

**What is copied.** A token of a frozen type is handed as itself. Any
other token is handed as a deep copy. So a change to a copy never
reaches the token in its place, except for what a `Shared` inside the
token holds.

- Carried nets are not copied.
- A net's parameter is copied in the same way wherever it is read,
  `net.params` included. The value that is given for a parameter is
  copied too.

**What frozen means.** A class is judged by the annotations of its
fields, not by what the fields hold. A tuple or a frozenset is judged
by its values. These are frozen:

- a value whose type is exactly `None`, `bool`, `int`, `float`,
  `complex`, `str`, `bytes`, `Decimal`, `Fraction`, `UUID` or a
  `datetime` type. A subclass is not frozen;
- an enum member;
- a `Shared`;
- a tuple or a frozenset of frozen values;
- a frozen dataclass whose fields are annotated frozen;
- a frozen pydantic model with no extra fields and no private
  attributes, whose fields are annotated frozen.

What a `Shared` holds can change. So can anything else in a token of a
frozen type that is able to change in spite of its type. The author of
the function must leave these unchanged (`firing.md` 11).

**A copy that raises.**

- If a copy raises as a firing takes its tokens, that is an error
  before the firing. Nothing is taken.
- If a copy raises as a later try launches, the firing fails there,
  with the kind `token_copy`. No further tries are made, even if some
  remain. Its tokens are returned.

## What a transition function returns

### 6. Results and placements

**A result.** A transition function returns one of two things:

- `Results(arc=value, ...)`, which gives values by output arc name;
- any other value, which is given by type. It goes along the one output
  arc whose place it lands in.

An arc that must carry a token and that is left out of the result fails
the firing.

**An arc that leaves its amount to the function.** Such an arc is
declared as `Arcs.output(name, place, at_least=0.1, at_most=2.0)`. The
value given along it is the amount, a number. If the arc is left out,
or is given `None`, it puts nothing. That counts as an amount of 0,
which is checked against the arc's limits like any other amount. So it
fails the firing if the least is above 0
(`quantitative-places.md` 38).

**A placement function.** If the transition has a placement function,
it is handed what the transition function returns, as its one argument.
It answers the result as a `Placement`: an ordered list of output arc
names and tokens.

- A placement function that names any other argument, with or without
  a default, is refused when the net is built. So is one that is async.
- If it reads a net, the read is refused with `NotCarriedError`. If it
  changes a net, the change is refused with `ReadOnlyError`. Its firing
  then fails, even if the function caught the refusal.

**Neither is a token.** A `Results` and a `Placement` are never tokens.
A transition function that returns a `Placement` is refused.

### 7. A place of lists, and how a list is read

A place of lists is a place whose declared type is `list` or `list[T]`.
A type alias, `Annotated` and `Optional` around the type are looked
through. These are not places of lists: a place of `Any`; a place of
any other union, `list[int] | list[str]` included; a place of
`Sequence[T]`; a place of a tuple.

- A list that is given at a place of lists, along an arc of exactly 1
  or of 0 to 1 (rule 9), is one token. This includes `[]`. A batch
  transition is the exception (rule 19).
- Any other list is one token for each element, and `[]` is no token.
- Any other value, a tuple or a set included, is one token.

### 8. A list given by type

- `[]` lands along the one output arc where a list is one token. If
  there is no such arc, it lands nowhere. If there are two, the firing
  fails.
- `[100]` fits two arcs: one into a place of `int`, and an arc of
  exactly 1 into a place of `list[int]`. With both, the firing fails.

### 9. A list into a place of lists

Into a place of lists, how a list is read depends on the number that
the arc declares, not on what a particular firing takes. A number that
follows an input arc counts as the fixed number that the input arc
takes.

- **Exactly 1, or 0 to 1:** the list is the token.
- **Any other number:** the value is a list of tokens, each of which is
  a list. `[]` is no token, and `[[1], []]` is two tokens. A value that
  is not such a list fails the firing as it lands.

For a place of `list[T]` with such a number, the annotation is
`list[list[T]]`. `list[T]` is refused when the net is built, unless `T`
admits a list.

### 10. A place that admits `None`

A place admits `None` if its type is `None`, `Any`, `object`, a
`Literal` that contains `None`, or a union with an arm that admits
`None`. A type alias and `Annotated` are looked through.

### 11. A bare `None`

A bare `None` that a transition function gives along an output arc, by
name or by type, means:

- no token, if the arc may carry none;
- the token `None`, if the arc must carry a token and the place admits
  `None`;
- a failed firing, if the arc must carry a token and the place does not
  admit `None`.

A transition function may return `None` for no token at all, if none of
its arcs must carry a token.

### 12. Lists and `None` together

A list keeps its meaning (rules 7 and 9) along any arc.

- Where a list is one token for each element and the place admits
  `None`, `[None]` is one `None` token and `[]` is no token.
- At a place of lists that admits `None`, a bare `None` is a `None`
  token along an arc that must carry a token.

### 13. A forgotten `return`

A function that forgets its `return` gives `None` too. So the library
refuses, when the net is built, a transition that has all of these:

- no placement function;
- an output arc that must carry a token into a place that admits
  `None`;
- a transition function with no return annotation.

With a return annotation, a `None` that the function returns lands as
the token if the annotation admits `None`, and fails the firing if the
annotation excludes it. `Results(arc=None)` is taken as written.

### 14. One object given twice

**In one result.** A transition function can give one object more than
once in one result: along two arcs, or twice in one list along one arc.
The object lands as itself the first time, and as a copy of its own
each other time. A frozen object is not copied.

A token that is passed on, and a token that carries a net, is never
copied. Given more than once in one result, it fails the firing.

**A net.** Python can tell a net apart.

- Every way into a place refuses, with `ValueError`, a token whose net
  is already in a place or is held by a firing. It also refuses a net
  that is given twice (`nets-and-tokens.md` 7).
- A firing whose new token carries such a net fails as it lands.
- A `SetTokens` and a replacement are the calls that may give a net
  back.

**Two tokens that the program puts.** Python cannot tell that two
tokens that carry no net are one object. If the program puts one object
as two tokens, they are two tokens, with two ids, that share the
object. A transition function is handed copies (rule 5), so only the
program that kept the object can change both tokens.

### 15. `PassOn`

A transition function passes a token on with `PassOn(token)`, where
`token` is what the function was handed for a token that it took. The
library passes on the token that the engine kept, not the copy.

The firing fails as it lands if the copy:

- no longer equals the token that the engine kept;
- carries other nets than that token, or the same nets under other
  names;
- cannot be compared with it. This is so if its `==` raises, gives an
  answer that has no truth value, or is only the `==` of `object`.

A return annotation with `PassOn[T]` is refused when the net is built
if `T` is not frozen and has only the `==` of `object`.

## Values and types

### 16. Types that cannot be checked

A token is checked against the type of its place wherever it enters a
place.

A place's type is refused wherever that check would meet a type that it
cannot check against: a `NewType`, a `TypedDict`, a `Protocol` that is
not marked `@runtime_checkable`, or a type alias with type parameters.

### 17. How a value fits a type

A value fits a type strictly.

- `True` is not an `int`, `1` is not a `float`, and `1.0` is not an
  `int`. A place of `int | float` takes both `1` and `1.0`.
- A `dict` is not a pydantic model, and is never turned into one.
- An instance of a subclass fits its base class.
- Every value fits `Any`.
- Lists, sets, tuples and mappings are checked element by element.
- A `Callable`, an iterator, a generic class of the program's own and a
  pydantic model are checked by their class alone.

A token is checked wherever it enters a place. Each token of a put is
one whole token. A list among them is one token too, never one token
for each element.

Seeding and writes from outside accept `None` wherever the place admits
it.

**In JSON.** The classes that `from-outside.md` 11 speaks of are the
pydantic models of a union.

- `Net` is not one of them.
- An instance of a subclass is written under the name of the member
  that it fits. If it fits several, it is written under the nearest of
  them. A save refuses it, since it would be read back as the member
  (`from-outside.md` 10). The refusal says how to declare the place.
- A generic model that is given its argument is named with it, as
  `Box[int]`.
- A union has no JSON form if JSON would write a value of one of its
  types as it writes a value of another. Examples are `int | float`,
  two models of the same name, and a model beside a dict or a `Net`. A
  save of a net that has a place of such a type is refused. The refusal
  names the place and says why.
- In a field of a model, a dict beside two models is allowed. A save
  refuses a value there that would be read back as another. Two models
  of the same name in a field give the type no JSON form.
- A class or a field that has a serializer of its own writes itself. A
  union in it is written as that serializer writes it.

### 18. The return annotation

A return annotation is checked when the net is built. Each arm of a
union is checked alone. The annotation is compared as written, so these
are refused: `Dog` for a place of `Animal`; `float` for a place of
`int`; a bare `list` at a place that is not a place of lists.

- Each output place must be one that an arm other than `None` lands
  in.
- An arm other than `Any` that lands along two output arcs is refused.

If the arms land along one arc and name a class other than `object`,
that arc is checked too. Every row of this table that fits is applied.
A `T` that is not passed on is a new token.

| Annotation | The arc it needs |
| --- | --- |
| `T` | exactly 1 |
| `Optional[T]` | 0 to 1, or exactly 1 into a place that admits `None` |
| `list[T]` | one that declares how many, which into a place of lists is also other than 1 or 0 to 1 |
| `PassOn[T]` | one that passes on |
| a new token | one that does not pass on |

`None` alone needs each arc to allow no token, or its place to admit
`None`.

**What is checked only when the firing lands.**

- With no annotation (except as rule 13 says), with `Any`, or with a
  placement function, the result is checked as the firing lands.
- With `Results` among the arms, the build refuses only an arm other
  than `Any` that lands along two output arcs. The rest is checked as
  the firing lands.

### 19. A batch transition

On a batch transition (`firing.md` 29), a transition function gives a
list along every output arc of tokens.

- A value that is not a list fails the firing as it lands.
- Into a place of lists, a list is read as a list of tokens, each of
  which is a list (rule 9). This holds even for an arc of one token for
  each time.
- Where a return annotation is checked (rule 18), each arc needs
  `list[T]` or `list[PassOn[T]]`. This includes an arc that declares no
  number. `T` and `Optional[T]` are refused.
- `batch_at_most=None` means any.
- The firing that the function asks for has `times`. On any other
  transition `times` is `None`.

## A transition function's signature

### 20. The signature

The library checks, when the net is built, that the arguments of a
transition function agree with the input arcs and the constants of its
transition.

**A constant.** A constant is plain data, as JSON holds it, that a
transition declares for its function (`kwargs`). It is fixed when the
transition is built.

**What the function is handed.** The function is handed everything by
keyword:

- the tokens of each arc that takes or reads, under the arc's name;
- a copy of each constant;
- the net's parameters that it names;
- an amount that the binding function gives, under the amount's name
  (`quantitative-places.md` 27);
- its firing, as `firing`.

**Refused when the net is built:**

- an argument with no default that none of these supplies. Nothing
  supplies a positional-only argument;
- an arc that takes or reads, or a constant, under a name that no
  argument receives by keyword. This is allowed if the function accepts
  any keyword (`**kwargs`).

An arc of an amount needs no argument. It is handed only to an argument
that has its name, never through `**kwargs`.

**How the signature is read.** The signature is read as
`inspect.signature` reads it. This includes the signature of a
`functools.partial`, of a callable object and of an async function. A
signature that it cannot read, such as that of the builtin `max`, is
not checked. A mismatch then fails the firing.

**Names.** Whatever the signature is, no two of these share a name: the
input arcs of a transition, its constants, and the net's parameters.

## An async transition function

### 21. Which functions are async

A transition function is async if it is a coroutine function, or a
callable object whose `__call__` is a coroutine function. This holds
for the function alone and within any nesting of `functools.partial`.

- An async generator function, in any of these forms, is refused when
  the net is built.
- An awaitable that any other function returns fails the firing as it
  lands.
- The executor of an async function (`firing.md` 14) is the event loop
  that is running at its launch. A launch with no loop running is
  refused.
- Every wait is awaited, so the loop runs the function meanwhile.

### 22. Stopping an async function, and exceptions no firing catches

**A stopped async function** (`firing.md` 18). Its task is cancelled.
If the call that notices runs on the task's loop, the task is given one
turn of the loop.

- A task that the program had cancelled already is given a turn first,
  so that the cancellation reported is the program's.
- A task that has not ended after that turn, because it caught the
  cancel or is awaiting as it cleans up, is abandoned until it ends or
  its loop closes.

**A call that cancels everything under way, in a task that is itself
cancelled.** If the task that runs such a call is cancelled during such
a turn, the call raises that cancellation. The next call that lands
ends each firing, reserved or between tries, whose cancel the first
call had asked (`firing.md` 23).

**An async function that raises `CancelledError` itself.** Such a
function counts as stopped by something other than the library, unless
the library had cancelled its task.

- Whether its limit had passed by then (`firing.md` 18) is judged by
  the moment at which it ended. If it never began, or its loop closed
  first, it is judged by the moment at which that is noticed.
- Anything else that it raises as it is stopped is its failure
  (`firing.md` 19, 20).

**An exception that no firing catches.** This is `SystemExit`,
`KeyboardInterrupt`, or another `BaseException` that is not an
`Exception`. The cancellation of an async function is not included.

- It fails the firing of the transition function or placement function
  that raised it. The firing fails as cancelled, in the exception's own
  words. No further tries are made, even if some remain. If the
  function ended past its limit, the firing fails by the limit, and the
  exception is reported after it.
- From an inline function, the exception then goes on out of the call
  that ran the function.
- From an async function, asyncio sends a `SystemExit` or a
  `KeyboardInterrupt` out of the event loop.
- Before the exception leaves a step, the inline firings that the step
  launched before it land.
- Before the exception leaves a run, every firing in the run's tree
  whose function has returned lands. This does not happen if the
  exception is a cancellation.

## An abandoned transition function

### 23. What an abandoned function may read

Once its firing has ended, an abandoned transition function
(`firing.md` 17) is refused every read of a net of its tree, with
`NotCarriedError`, and every change, with `ReadOnlyError`. It can read
and change a net that it built itself.

## A binding function

### 24. Declaring a binding function

A binding function is a designer's function or a standard one:

- `BindingFunctions.function(f)`, for a designer's function. `name=` is
  given if `f` has no name of its own.
- One of the standard binding functions:
  - `cut_to_limits(f)`, which takes `f` as `function` does;
  - `as_much_as_fits(arc)`;
  - `declaration_order(*arcs)`;
  - `even_shares(*arcs)`.

**Limits and amounts on arcs.**

- A limit of an arc is an `int` or a `Parameter`:
  `Arcs.take(..., list_of="all", at_least=1, at_most=Parameter("load"))`.
- An amount is named by a string:
  `Arcs.take(..., amount="extent", at_most=2.0)`. Its limits are
  numbers of the place's kind. The amount is given under that name, as
  in `as_much_as_fits("extent")`.

**Type hints of a designer's function.** Each argument carries a type
hint. The hints are read with `typing.get_type_hints` when the net is
built. A type alias and `Annotated` are looked through.

- `Candidates[T]`, or `Candidates`, says that the function decides that
  arc.
- For an arc at a quantitative place, the hint is `AmountArc`, or
  `AmountArc[float]` at a real place, or `Any`. Another hint for such
  an arc is refused.
- The hint of any other argument is not checked, with two exceptions
  that are refused: a `Level[float]` for a place of tokens (rule 30),
  and `Candidates` for a net parameter (`enabling.md` 21).

**Refused when the net is built:**

- an argument with no hint;
- hints that cannot be read;
- a `functools.partial` or a callable object, whose hints the library
  does not read.

**Refused when the binding function is created:** an async function,
and a function that asks for nothing.

### 25. What a binding function is handed and answers

**What it is handed.**

- For each arc that it decides: a `Candidates`. This is a sequence that
  cannot be changed. It holds the tokens themselves, as a guard is
  handed them, oldest first. It has `.level`, a frozen `Level` (which
  is a `Level[int]`), and `.at_least` and `.at_most`. `.at_most` is
  `None` if the arc has none.
- For an arc at a quantitative place: an `AmountArc` (rule 30). Its
  `arc_amount` is `None` for an amount that is not settled yet.

**What it answers.** It answers `None` if nothing can move. Otherwise
it answers a `dict` by name:

- each amount that it gives, as a number;
- for each arc that it decides, a list of the tokens that the arc
  takes, or `[]` for none.

**How tokens in the answer are recognised.** Each token in the answer
is recognised by identity among the tokens that the function was
handed, as the tokens that a filter over all returns are.

One object can be several tokens of a place. Each time the answer gives
that object, along any arc, the engine takes it to be the oldest of
those tokens that the answer has not yet given. The engine reads the
arcs in the order in which they are declared.

This matters, for example, when an object was changed between two
puts, and an arc that is declared later has a filter that accepts only
the older of its two tokens. The answer is then refused as one token
for two arcs. To avoid this, declare that arc first.

**Errors.** These are raised when the function is asked:

- `TypeError`, for an answer that is neither `None` nor a `dict`, or
  that gives an arc something that is not a collection;
- `ValueError`, for an error of `enabling.md` 19.

## A refused write

### 26. The errors of a refused write

A refused write (`from-outside.md` 2) raises the reason that leads. Its
`also` holds the other reasons, each as an error of its own, in their
order.

Each error is the library's own class, and is also a plain Python
error:

| The library's error | It is also a |
| --- | --- |
| `NoSuchTokenError`, `IncompleteSaveError` | `KeyError` |
| `TooFewTokensError`, `KeyFailedError`, `NetInTwoPlacesError`, `ReachWithoutMostError`, `EncapsulatedNetError`, `PlaceFullError`, `BelowMinimumError`, `BeyondReachError`, `RemovalBeyondReachError`, `RemovedAlreadyError`, `ParamNotSerializableError` | `ValueError` |
| `TypeMismatchError`, `ParamTypeMismatchError`, `MalformedSaveError` | `TypeError` and `ValueError` |
| `SubnetNotSavedError` | `TypeError` |

**What a firing holds** is a `HeldByFiringError`. Its kinds are:

- `SubnetHeldError`, for a subnet;
- `BeingReadError`, for a token that is being read;
- `InFlightError`, for a token whose net has a firing under way.

**Reported alone.** A malformed call or command, and one that names
something that does not exist, is reported alone. A place that the net
lacks is an `UnknownPlaceError`, which is a `KeyError`. Anything else
is a plain `ValueError` or `KeyError`.

A transition function's write and a load are refused in the same way.

**Other refusals.** Other refusals have errors of their own in the same
way. Each is named after the wire's code, where the wire has one:

- `BeforeNowError`, `NothingDueError`, `BuiltOtherwiseError` and
  `ParamBreaksLimitsError`, each a `ValueError`;
- `NotSerializableError`, a `TypeError`.

What a refusal says in its words it also holds in fields. The fields
have the names that the wire gives them.

### 27. A refused command

A command that is taken from a run's inbox and refused, a malformed
command included, is reported to the net's observers as
`CommandRefused`, with the command and the refusal.

- The run then drops the command with a warning and goes on.
- Under `strict`, and wherever an encapsulated net refuses the command,
  the run raises the refusal instead.

The refusal of a call is raised to its caller alone. So is the refusal
of a command that a function of the net gives: the question or the
firing of that function fails with it.

### 28. An observer that tries to change its tree

A change that an observer makes to its tree (`from-outside.md` 8) is
refused with `ReadOnlyError`. Reading the tree's events out is refused
in the same way.

- An async call is judged when its coroutine begins to run. A wait is
  judged again each time it looks.
- A task that the observer creates is judged when it runs, which is
  after the change. An eager task, which runs at once, is refused.

Python cannot tell two things: a change made on another thread that the
observer starts; and a run or a cancel that was begun earlier and that
the observer steps on by hand.

A `logging` handler that is called for an observer's failure is held to
the same rule. A handler that is called for any other line is the
program's own.

### 29. Autonomous places, notes and the inbox

- Whether a place's nets are autonomous is changed by assigning
  `autonomous`. It is `True` or `False`.
- A firing's note is text that holds no half of a character. Otherwise
  a `ValueError` is raised. An error's text may hold half of a
  character, which the wire writes as `\ud83d`.
- A run's `drain_inbox` applies the run's commands and lands nothing.
  It is no run: a launch it makes is counted by no run, and meets no
  number of launches past which a run fails (`firing.md` 4).

### 30. Quantitative places in Python

**Declaring one.** A quantitative place is
`QuantitativePlace(name, kind, amount)`. `kind` is the word `"whole"`
or `"real"`.

- A whole number is an `int`, and never a `bool`.
- A real is a `float`. An `int` is accepted where a float holds it
  exactly.
- `absolute_tolerance=0.01` and `relative_tolerance=1e-6`, by keyword,
  belong to a real place only. `Level` has both under those names.
  They are `None` in whole numbers.

**Levels.** `NestedNets.level` reads the level of a place. It is a
`Level[int]`, which plain `Level` is too, or a `Level[float]` at a real
place.

- A level made by hand requires `amount` alone. The other figures are
  given by keyword. `room=None` means that the room is left out.
- A level made by hand is refused with one `ValidationError`. Its
  reasons are joined by `; also, `. What pydantic itself refuses is
  reported before them.
- Figures of the other kind are refused.
- A net whose binding function asks for a `Level[float]` of a place of
  tokens is refused.

**Writes.**

- An operation on tokens at a quantitative place raises
  `QuantitativePlaceError`.
- `NestedNets.add_amount`, `remove_amount` and `set_amount` write an
  amount. The commands are `AddAmount`, `RemoveAmount` and `SetAmount`.
- An observer is told `AmountAdded` and `AmountRemoved`.
- The errors are `UnfitAmountError`, `WithinToleranceError`,
  `AmountBeingReadError`, `PlaceFullError` and `BelowMinimumError`.

**A reach.** A net whose quantitative place a reach names is refused
with `QuantitativePlaceError`.

**Arcs and transitions.**

- An arc at a quantitative place is one of:
  `Arcs.take(name, place, amount=0.5)`;
  `Arcs.output(name, place, amount=0.5)`; `Arcs.read` with a number,
  or with `amount="all"` for a survey; `Arcs.inhibit`.
- A transition with no transition function is
  `Transition(name, None, ...)`.
- What a function is handed for an arc at a quantitative place is an
  `AmountArc`, with
  `arc_amount`, `level`, `at_least` and `at_most`. `at_most` is `None`
  if the arc has none. At a real place it is an `AmountArc[float]`.

### 31. When parts are validated in Python

Python makes the parts of a net before the net. So the library
validates a place, an arc, a reach, a timing, a transition and a
control when each is created. A part that is wrong by itself is
refused then, and the refusal reports every fault of that part
(`nets-and-tokens.md` 16). A control-map, which stands outside the net,
is validated in the same way.

When the net is built, the library validates each part again by the
same rules, and validates the parts against one another. It reports
every fault together (`nets-and-tokens.md` 2).

**A part made without its check.** A program can make a part without
the check of its creation, with pydantic's `model_construct`. When the
net is built, the library reports the faults that such a part has by
itself. It also checks the part against the other parts, in everything
that does not depend on a value it found faulty
(`nets-and-tokens.md` 2). A place whose name is faulty is not checked
against the other parts. The library checks every other part in full.

**A control.** A control is no part of the net, so the build of the
net does not validate it. The library validates a control again when a
runner reads the control-map beside the net: when it loads the net and
when it resets it.
