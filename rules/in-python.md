# In Python

Python settles at run time what a list, a `None` or an annotation means,
so the same value could be read two ways. These rules say which way the
library reads each, and when it checks; `in-rust.md` is its twin.

## What a transition function is handed

1. Each input arc of tokens that takes or reads hands the transition
   function an argument under the arc's name: one token, or, where it
   declares `list_of`, a 1 included, a list, oldest first (in a batch,
   as `firing.md` 32 says). The arc decides, never the annotation; a
   binding function's annotations say only which arcs it decides
   (rule 24). An arc of an amount is handed only to an argument of its
   name (rule 20).
2. When the net is built, an arc that declares `list_of` needs its
   argument annotated `list[T]`, for its place's `T`, or `list[Any]`.
   One that declares none needs no annotation; if given, it is `T` or
   `Any`. Annotations are compared as written, `Annotated` and a type
   alias looked through and `Any` agreeing with anything:
   `Optional[int]` or `float` for a place of `int`, or a base class for
   a place of its subclass, is refused, and so is `list[...]` with no
   `list_of` at a place of `Any`.
3. The library reads no annotation of a `functools.partial` or a
   callable object. Under `from __future__ import annotations`, a class
   defined inside a function leaves its body's annotations as text,
   refused where they are checked.
4. At a place of lists (rule 7) one token is one list, possibly `[]`,
   and an arc that declares `list_of` hands a list of lists.
5. A token of a frozen type is handed as itself, any other as a deep
   copy, so a change to a copy never reaches the token in its place,
   but for what a `Shared` in it holds. Carried nets are not copied. A
   net's parameter is copied alike wherever it is read, `net.params`
   included, and so is the value given for one.
   Frozen, a class judged by its fields' annotations and not by what
   they hold, a tuple or frozenset by its values:
   - exactly `None`, `bool`, `int`, `float`, `complex`, `str`, `bytes`,
     `Decimal`, `Fraction`, `UUID` or a `datetime` type, not a subclass;
   - an enum member, a `Shared`, and a tuple or frozenset of frozen
     values;
   - a frozen dataclass, or a frozen pydantic model with no extra fields
     or private attributes, whose fields are annotated frozen.

   What a `Shared` holds, and anything else in a token of a frozen type
   that can change all the same, is the author's to leave unchanged
   (`firing.md` 11).

   A copy that raises as a firing takes its tokens is an error before
   the firing, nothing taken; one that raises as a later try launches
   fails the firing there, whatever tries remain, of kind `token_copy`,
   its tokens back.

## What a transition function returns

6. A transition function returns `Results(arc=value, ...)`, by output
   arc name, or any other value, given by type along the one output arc
   whose place it lands in. An arc left out that must carry a token
   fails the firing. Along an arc that leaves its amount to the
   function, `Arcs.output(name, place, at_least=0.1, at_most=2.0)`, the
   value is that amount, a number, and an arc left out or given `None`
   puts nothing: an amount of 0, judged by the arc's limits as any
   other, which fails the firing where the least is above 0
   (`quantitative-places.md` 38).

   A placement function, where the transition has one, is handed what
   the transition function returns as its one argument, and answers the
   result, a `Placement`: an ordered list of output arc names and
   tokens. One that names any other argument, a default or not, or that
   is async, is refused when the net is built. It is refused a reading
   of a net with `NotCarriedError` and a change with `ReadOnlyError`,
   and its firing then fails, even where it caught the refusal.

   Neither a `Results` nor a `Placement` is ever a token, and a
   transition function that returns a `Placement` is refused.
7. A place of lists is one whose declared type is `list` or `list[T]`, a
   type alias, `Annotated` and `Optional` around it looked through; a
   place of `Any`, of any other union (`list[int] | list[str]` too), of
   `Sequence[T]` or of a tuple is not.
   - A list given at a place of lists, along an arc of exactly 1 or 0 to
     1 (rule 9), is one token, `[]` included.
   - Any other list is a token per element, and `[]` none.
   - Any other value, a tuple or a set included, is one token.
8. By type, `[]` lands along the one output arc where a list is one
   token, nowhere where there is none, and fails the firing where there
   are two; `[100]` fits a place of `int` and an arc of exactly 1 into
   one of `list[int]`, and fails.
9. Into a place of lists, how a list is read depends on the number the
   arc carries whatever a firing takes (a number that follows an input
   arc is the fixed number it takes):
   - Exactly 1 or 0 to 1: the list is the token.
   - Any other number: it is a list of tokens, each a list, `[]` none:
     `[[1], []]` is two. A value that is not such a list fails the
     firing as it lands. For a place of `list[T]` the annotation is
     `list[list[T]]`, and `list[T]` is refused when the net is built
     unless `T` admits a list.
10. A place admits `None` when its type, a type alias and `Annotated`
    looked through, is `None`, `Any`, `object`, a `Literal` with `None`,
    or a union with an arm that admits it.
11. A bare `None` a transition function gives along an output arc, by
    name or by type, is no token where the arc may carry none. Where the
    arc must carry a token, it is that token if the place admits `None`,
    and fails the firing if not. A transition function none of whose
    arcs must carry a token may return `None` for no token at all.
12. A list keeps its meaning (rules 7 and 9) along any arc: where it is
    a token per element and the place admits `None`, `[None]` is one
    `None` token and `[]` none. At a place of lists that admits `None`,
    a bare `None` is a `None` token along an arc that must carry a
    token.
13. A forgotten `return` gives `None` too. So a transition with no
    placement function and an output arc that must carry a token into a
    place that admits `None` is refused when the net is built unless its
    transition function has a return annotation. A `None` the function
    returns lands as the token where the annotation admits `None`, and
    fails the firing where it excludes it; `Results(arc=None)` is taken
    as written.
14. One object given along two arcs lands as itself along the first and
    as a copy along each other, unless it is frozen. A token passed on,
    or one that carries a net, is never copied: along two arcs it fails.
    - Python tells a net apart: every way in refuses with `ValueError` a
      token whose net rests in a place or a firing holds, and a net
      given twice (`nets-and-tokens.md` 7); a firing whose new token
      carries one fails as it lands. A `SetTokens` and a replacement are
      the calls that may give a net back.
    - Python cannot tell that two other tokens are one object. Put as
      one, they are two tokens, with two ids, that share it, and since a
      transition function is handed copies (rule 5), only the program
      that kept the object changes both.
15. `PassOn(token)`, of what the transition function was handed for a
    token it took, passes on the token the engine kept. The firing fails
    as it lands where a copy no longer equals that token, carries other
    nets than it, or the same under other names, or cannot be compared:
    its `==` raises, gives an answer with no truth value, or is only
    `object`'s. A return annotation with `PassOn[T]` is refused when the
    net is built where `T` is not frozen and has only `object`'s `==`.

## Values and types

16. A token is checked against its place's type wherever it enters. A
    place's type is refused wherever that check would meet a type it
    cannot check against: a `NewType`, a `TypedDict`, a `Protocol` not
    marked `@runtime_checkable` or a type alias with type parameters.
17. A value fits a type strictly: `True` is no `int`, `1` no `float` and
    `1.0` no `int` (a place of `int | float` takes both); a `dict` is no
    pydantic model and is never made one. A subclass's instance fits its
    base class, and every value fits `Any`. Lists, sets, tuples and
    mappings are checked element by element; a `Callable`, an iterator,
    a generic class of your own and a pydantic model by their class
    alone. A token is checked wherever it enters a place, and each
    token of a put is one whole token, a list among them too, never a
    token per element. Seeding and writes from outside take `None`
    wherever the place admits it.
18. A return annotation is checked when the net is built, each arm of a
    union alone. It is compared as written: `Dog` for a place of
    `Animal`, `float` for `int`, or a bare `list` at a place not of
    lists, is refused. Each output place must be one an arm other than
    `None` lands in, and an arm other than `Any` landing along two
    output arcs is refused. Where the arms land along one arc and name a
    class other than `object`, that arc is checked too, by every row
    that fits, a `T` that is not passed on being a new token:

    | Annotation | The arc it needs |
    | --- | --- |
    | `T` | exactly 1 |
    | `Optional[T]` | 0 to 1, or exactly 1 into a place that admits `None` |
    | `list[T]` | one that declares how many, which into a place of lists is also other than 1 or 0 to 1 |
    | `PassOn[T]` | one that passes on |
    | a new token | one that does not pass on |

    `None` alone needs each arc to allow no token or its place to admit
    `None`. With no annotation (except as rule 13 says), `Any` or a
    placement function the result is checked as the firing lands. With
    `Results` among the arms, the build refuses only an arm other than
    `Any` landing along two output arcs; the rest is checked as the
    firing lands.
19. On a batch transition (`firing.md` 29) a transition function gives a
    list along every output arc. A value that is not a list fails the
    firing as it lands, and into a place of lists a list is read as a
    list of tokens, each a list (rule 9). Where a return annotation is
    checked (rule 18), each arc needs `list[T]` or `list[PassOn[T]]`,
    one that declares no number included; `T` and `Optional[T]` are
    refused. `batch_at_most=None` is any. The firing it asks for has
    `times`, `None` on any other transition.

## A transition function's signature

20. A transition function's arguments agree with its transition's input
    arcs and constants when the net is built. A constant is plain data,
    as JSON holds it, that a transition declares for its function
    (`kwargs`), fixed when the transition is built. The function is
    handed everything by keyword: the tokens of each arc that takes or
    reads, under the arc's name, a copy of each constant, the net's
    parameters it names, and its firing as `firing`. Refused:
    - an argument with no default that none of these supplies, and none
      supplies a positional-only one;
    - an arc that takes or reads, or a constant, under a name no
      argument receives by keyword, unless the function accepts any
      keyword (`**kwargs`); an arc of an amount needs no argument, and
      is handed only to an argument of its name, never through
      `**kwargs`.

    The signature is read as `inspect.signature` reads it, a
    `functools.partial`'s, a callable object's and an async function's
    too; one it cannot read, a builtin such as `max`, is not checked,
    and a mismatch fails the firing. Whatever the signature, no two of a
    transition's input arcs, its constants and the net's parameters
    share a name.

## An async transition function

21. A transition function is async when it is a coroutine function, or a
    callable object whose `__call__` is one, alone or within any nesting
    of `functools.partial`; an async generator function, in any of these
    ways, is refused when the net is built. An awaitable that any other
    function returns fails the firing as it lands. An async one's
    executor (`firing.md` 14) is the event loop running at its launch,
    and a launch with none running is refused. Every wait is awaited, so
    the loop runs the function meanwhile.
22. How an async transition function is stopped, and what follows an
    error that no firing catches:
    - A stopped async one (`firing.md` 18) has its task cancelled and,
      where the call that notices runs on the task's loop, given one
      turn of it; one the program had cancelled already has a turn
      first, so that the cancellation told is the program's. One whose
      task has not ended after that turn, having caught the cancel or
      awaiting as it cleans up, is abandoned until its task ends or its
      loop closes.
    - A cancel of all under way whose own task is cancelled in such a
      turn raises that, and the next call that lands ends each firing
      reserved or between tries it had asked (`firing.md` 23).
    - An async function that raises `CancelledError` itself is stopped
      by something other than the library, unless the library had
      cancelled its task; whether its limit had passed by then
      (`firing.md` 18) is judged by when it ended, or, where it never
      began or its loop closed first, by when that is noticed. Anything
      else it raises as it is stopped is its failure (`firing.md` 19,
      20).
    - What no firing catches, `SystemExit`, `KeyboardInterrupt` or
      another `BaseException` that is no `Exception`, an async
      function's cancellation aside, fails the firing of the transition
      function or placement function that raised it as cancelled in its
      own words, whatever tries remain, or after its limit where it
      ended past it; an inline function's then goes on out of the call
      that ran it, and asyncio sends an async one's `SystemExit` or
      `KeyboardInterrupt` out of the event loop. Before it goes out of a
      step, the inline firings the step launched before it land; out of
      a run, unless it is a cancellation, every firing in the run's tree
      whose function has returned lands.

## An abandoned transition function

23. Once its firing has ended, an abandoned transition function
    (`firing.md` 17) is refused every reading of a net of its tree with
    `NotCarriedError`, as it is every change with `ReadOnlyError`; a net
    it built it reads and changes.

## A binding function

24. A binding function is `BindingFunctions.function(f)`, given `name=`
    where `f` has no name of its own, or a standard one:
    `cut_to_limits(f)`, which takes `f` as `function` does,
    `as_much_as_fits(arc)`, `declaration_order(*arcs)` or
    `even_shares(*arcs)`. A limit of an arc is an `int` or a
    `Parameter`:
    `Arcs.take(..., list_of="all", at_least=1, at_most=Parameter("load"))`.
    An amount is named by a string,
    `Arcs.take(..., amount="extent", at_most=2.0)`, its limits numbers
    of the place's kind, and given by it, `as_much_as_fits("extent")`.
    Each argument of a designer's carries a type hint, read with
    `typing.get_type_hints` when the net is built, a type alias and
    `Annotated` looked through: `Candidates[T]`, or `Candidates`, says
    it decides that arc. For an arc at a quantitative place the hint is
    `AmountArc`, `AmountArc[float]` at a real one, or `Any`. Any other
    is not checked.
    - Refused when the net is built: an argument with no hint, hints
      that cannot be read, and a `functools.partial` or a callable
      object, whose hints the library does not read.
    - Refused as it is made: an async function and one that asks for
      nothing.
25. It is handed, for each arc it decides, a `Candidates`: a sequence
    that cannot be changed of the tokens themselves, as a guard is
    handed them, oldest first, with `.level`, a frozen `Level`, which is
    `Level[int]`, and `.at_least` and `.at_most`, the latter `None` for
    none. For an arc at a quantitative place it is handed an `AmountArc`
    (30), its `arc_amount` `None` for an amount not settled yet. It
    answers `None` where nothing can move, or a `dict` by name: each
    amount it gives, a number, and for each arc it decides a list of the
    tokens the arc takes, `[]` for none, each known by identity among
    those it was handed, as a filter over all's are. Where one object
    stands there several times, each time it is given, along any arc, is
    the oldest of its tokens not yet given. The arcs are read in the
    order declared: where an object was changed between two puts and an
    arc declared later has a filter that accepts only its older token,
    the answer is refused as one token for two arcs, so declare that arc
    first. An answer that is neither, or gives an arc what is no
    collection, raises `TypeError`, and an error of `enabling.md` 19
    `ValueError`, as it is asked.

## A refused write

26. A refused write (`from-outside.md` 2) raises the reason that leads;
    its `also` holds the others, each an error of its own, in their
    order. Each is the library's own error and still the plain one:
    `NoSuchTokenError` and `IncompleteSaveError` a `KeyError`;
    `TooFewTokensError`,
    `KeyFailedError`, `NetInTwoPlacesError`, `ReachWithoutMostError`,
    `EncapsulatedNetError`, `PlaceFullError`, `BelowMinimumError`,
    `BeyondReachError`, `RemovalBeyondReachError`,
    `RemovedAlreadyError` and `ParamNotSerializableError` a
    `ValueError`;
    `TypeMismatchError`, `ParamTypeMismatchError` and
    `MalformedSaveError` each a `TypeError` and a `ValueError`;
    `SubnetNotSavedError` a `TypeError`. What a firing holds is a
    `HeldByFiringError`: a subnet a `SubnetHeldError`, a token being
    read a `BeingReadError`, one whose net has a firing under way an
    `InFlightError`. A malformed call or command, and one that names
    what does not exist, is told alone; a place the net lacks by an
    `UnknownPlaceError`, a `KeyError`, any other by a plain `ValueError`
    or `KeyError`. A transition function's write is refused so too, and
    so is a load.

    Other refusals have errors of their own in the same way, each named
    for the wire's code where the wire has one: `BeforeNowError`,
    `NothingDueError`, `BuiltOtherwiseError` and
    `ParamBreaksLimitsError` a `ValueError`; `NotSerializableError` a
    `TypeError`. What a refusal says in its words it also holds in
    fields, named as the wire names them.
27. A command taken from a run's inbox and refused, a malformed one too,
    is told to the net's observers as `CommandRefused`, with the command
    and the refusal. The run then drops it with a warning and goes on,
    or raises the refusal under `strict` and wherever an encapsulated
    net refuses it. A call's refusal is raised to its caller alone, and
    so is that of a command given by a function of the net, whose
    question or firing fails with it.
28. An observer's change of its tree (`from-outside.md` 8) is refused
    with `ReadOnlyError`, reading its events out included. An async
    call is judged as its coroutine begins to run, and a wait again each
    time it looks: a task the observer creates is judged when it runs,
    after the change, and an eager task, which runs at once, is refused.
    Python cannot tell a change made on another thread the observer
    starts, nor a run or a cancel begun before that the observer steps
    on by hand. A `logging` handler called for an observer's failure is
    held to the same; one called for any other line is the program's.
29. A place's stepping rule is changed by assigning `stepping`. A
    firing's note is text that holds no half of a character, else
    `ValueError`; an error's text may hold one, which the wire writes as
    `\ud83d`. A run's `drain_inbox` applies its commands and lands
    nothing.
30. A quantitative place is `QuantitativePlace(name, kind, amount)`,
    `kind` the word `"whole"` or `"real"`: a whole number is an `int`
    and never a `bool`, a real a `float`, for which an `int` serves
    where a float holds it exactly. `absolute_tolerance=0.01` and
    `relative_tolerance=1e-6`, by keyword, are a real place's alone, and
    `Level` has both by those names, `None` in whole numbers.
    `NestedNets.level` reads its level: a `Level[int]`, which plain
    `Level` is too, or a `Level[float]` at a real place. A level made by
    hand requires `amount` alone, the others by keyword, `room=None`
    being one left out. It is refused with one `ValidationError`, its
    reasons joined by `; also, `, what pydantic itself refuses told
    before them. Figures of the other kind are refused, and so is a net
    whose binding function asks for a `Level[float]` of a place of
    tokens. An act on tokens at a quantitative place raises
    `QuantitativePlaceError`. `NestedNets.add_amount`, `remove_amount`
    and `set_amount` write one, and the commands are `AddAmount`,
    `RemoveAmount` and `SetAmount`. An observer is told `AmountAdded`
    and `AmountRemoved`. The errors are `UnfitAmountError`,
    `WithinToleranceError`, `AmountBeingReadError`, `PlaceFullError` and
    `BelowMinimumError`. A net whose
    quantitative place a reach names is refused with
    `QuantitativePlaceError`. An arc there is
    `Arcs.take(name, place, amount=0.5)`,
    `Arcs.output(name, place, amount=0.5)`, `Arcs.read` with a number or
    `amount="all"`, a survey, or `Arcs.inhibit`. A transition with no
    transition function is `Transition(name, None, ...)`. What a
    function is handed for one is an `AmountArc`, with `arc_amount`,
    `level`, `at_least` and `at_most`, the last `None` for none; at a
    real place an `AmountArc[float]`.
31. Python makes a net's parts before the net, so a place, an arc, a
    reach, a timing, a transition or a control that is wrong by itself
    is refused as it is made, telling every fault of its own
    (`nets-and-tokens.md` 16). A control-map, which stands outside the
    net, is validated so too. When the net is built each part is
    validated again by the same rules, with the parts against one
    another, and every fault is told together (`nets-and-tokens.md` 2).
