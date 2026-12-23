# In Python

Python settles at run time what a list, a `None` or an annotation means,
so the same value could be read two ways. These rules say which way the
library reads each, and when it checks; `in-rust.md` is its twin.

## What a transition function is handed

1. A transition function is handed the tokens of each input arc that
   takes or reads, under the arc's name: one token for an arc that
   declares no `list_of`, and a list, oldest first, for one that declares
   it, a 1 included. The arc decides, never the annotation; a binding
   function's annotations say only which arcs it decides (rule 24).
2. An arc that declares `list_of` needs its argument annotated `list[T]`,
   for its place's `T`, or `list[Any]`, when the net is built. An arc
   that declares none needs no annotation; if given, it is the place's
   type or `Any`. Annotations are compared as written, with `Annotated`
   and a type alias looked through and `Any` agreeing with anything:
   `Optional[int]` or `float` for a place of `int`, or a base class for a
   place of its subclass, is refused, and so is `list[...]` with no
   `list_of` at a place of `Any`.
3. A `functools.partial` or a callable object has no annotation the
   library reads. Under `from __future__ import annotations`, a class
   defined inside a function leaves the annotations of its class body as
   text, refused where they are checked.
4. At a place of lists (rule 7) one token is one list, possibly `[]`, and
   an arc that declares `list_of` hands a list of lists.
5. A token of a frozen type is handed as itself, any other as a deep
   copy, so nothing a transition function does changes a token in its
   place, but what a `Shared` in it holds. Frozen: exactly `None`,
   `bool`, `int`, `float`, `complex`, `str`, `bytes`, `Decimal`,
   `Fraction`, `UUID` or a `datetime` type, not a subclass; an enum
   member; a `Shared`; a tuple or frozenset of frozen values; and a frozen
   dataclass, or a frozen pydantic model with no extra fields or private
   attributes, whose fields are annotated frozen. Carried nets are not
   copied. A copy that raises as a firing takes its tokens is an error
   before the firing, nothing taken; one that raises as a later try
   launches fails the firing there, whatever tries remain, of kind
   `token_copy`, its tokens back.

## What a transition function returns

6. A transition function returns `Results(arc=value, ...)`, by output
   arc name, or any other value, given by type along the one output arc
   whose place it lands in. A `Results` is never a token. Where the
   transition has a placement function, what the transition function
   returns is handed to it as its one argument, and the `Placement` it
   answers, an ordered list of output arc names and tokens, is the
   result. A `Placement` is never a token, and a transition function
   that returns one is refused. A placement function that names any
   other argument, a default or not, or that is async, is refused when
   the net is built. It is refused a reading of a net with
   `NotCarriedError` and a change with `ReadOnlyError`, and its firing
   then fails, even where it caught the refusal.
7. A place of lists is one whose declared type is `list` or `list[T]`
   once a type alias, `Annotated` and `Optional` around it are looked
   through; a place of `Any`, of any other union (`list[int] | list[str]`
   too), of `Sequence[T]` or of a tuple is not. A list given at a place
   of lists is one token, `[]` included, along an arc of exactly 1 or 0
   to 1 (rule 9); otherwise it is a token per element, and `[]` none. Any
   other value, a tuple or a set included, is one token.
8. By type, `[]` lands along the one output arc where a list is one
   token, nowhere where there is none, and fails the firing where there
   are two; `[100]` fits a place of `int` and an arc of exactly 1 into
   one of `list[int]`, and fails.
9. Into a place of lists, an arc of exactly 1 or 0 to 1 whatever a
   firing takes (a number that follows an input arc is the fixed number
   it takes) reads a list as the token. One of any other number reads it
   as a list of tokens, each a list, `[]` none: `[[1], []]` is two. There
   a value that is not such a list fails the firing as it lands; for a
   place of `list[T]` the annotation is `list[list[T]]`, and `list[T]` is
   refused when the net is built unless `T` admits a list.
10. A place admits `None` when its type does, as Python reads types:
    `None`, any union with an arm that admits it, a `Literal` with
    `None`, `Any` and `object`, looked through a type alias and
    `Annotated`.
11. A bare `None` a transition function gives along an output arc, by
    name or by type, is no token along an arc that may carry none. Along
    an arc that must carry a token it is that token where the place
    admits `None`, and fails the firing where it does not. A transition
    function none of whose arcs must carry a token may return `None` for
    no token at all.
12. A list keeps its meaning (rules 7 and 9) along any arc: where it is a
    token per element and the place admits `None`, `[None]` is one `None`
    token and `[]` none. At a place of lists that admits `None`, a bare
    `None` is a `None` token along an arc that must carry a token.
13. A transition with no placement function and an output arc that must
    carry a token into a place that admits `None` is refused when the net
    is built unless its transition function has a return annotation,
    since a forgotten `return` gives `None` too. A `None` the function
    returns lands as the token where the annotation admits `None`, and
    fails the firing where it excludes it; `Results(arc=None)` is taken
    as written.
14. One object given along two arcs lands as itself along the first and
    as a copy along each other, unless it is frozen. A token passed on,
    or one that carries a net, is never copied: along two arcs it fails.
    Python tells a net apart: every way in refuses with `ValueError` a
    token whose net rests in a place or a firing holds, and a net given
    twice (`nets-and-tokens.md` 7), and a firing whose new token carries
    one fails as it lands. A `SetTokens` and a replacement are the calls
    that may give a net back. Python cannot tell that two tokens that
    are not nets are one object: put as one, they are two tokens, with
    two ids, that share it, and since a transition function is handed
    copies (rule 5), only the program that kept the object changes both.
15. `PassOn(token)`, of what the transition function was handed for a
    token it took, passes on the token the engine kept; a copy that no
    longer equals it fails the firing as it lands, as does any copy of a
    class with no `==` of its own.

## Values and types

16. A token is checked against its place's type wherever it enters. A
    `NewType`, a `TypedDict`, a `Protocol` not marked
    `@runtime_checkable` and a type alias with type parameters cannot be
    checked against, and a place's type is refused wherever a token's
    check would meet one in it.
17. A value fits a type strictly: `True` is no `int`, `1` no `float` and
    `1.0` no `int` (a place of `int | float` takes both); a `dict` is no
    pydantic model and is never made one. A subclass's instance fits its
    base class, and every value fits `Any`. A token is checked wherever
    it enters a place, and a put is one whole token. Seeding and writes
    from outside take `None` wherever the place admits it. Lists, sets,
    tuples and mappings are checked element by element; a `Callable`, an
    iterator, a generic class of your own and a pydantic model by their
    class alone.
18. A return annotation is checked when the net is built, each arm of a
    union alone: each output place must be one an arm but `None` lands
    in, and an arm but `Any` landing along two output arcs is refused.
    Where the arms land along one arc and name a class but `object`, `T`
    needs an arc of exactly 1; `Optional[T]` one of 0 to 1, or of exactly
    1 into a place that admits `None`; `list[T]` one that declares how
    many, into a place of lists other than 1 or 0 to 1; `PassOn[T]` an arc
    that passes on, and a new token one that does not. `None` alone needs
    each arc to allow no token or its place to admit `None`. It is
    compared as written: `Dog` for a place of `Animal`, `float` for `int`,
    or a bare `list` at a place not of lists, is refused. With no
    annotation (but rule 13), `Any` or a placement function the result is
    checked as the firing lands. With `Results` among the arms, the build
    refuses only an arm, but `Any`, that lands along two output arcs; the
    rest is checked as the firing lands.
19. On a batch transition (`firing.md` 29) a transition function gives a
    list along every output arc. Where a return annotation is checked
    (rule 18), `T` and `Optional[T]` along an arc are refused and
    `list[T]` or `list[PassOn[T]]` asked for, an arc that declares no
    number included. A value that is not a list fails the firing as it
    lands, and into a place of lists a list is read as a list of tokens,
    each a list (rule 9). `batch_at_most=None` is any. The firing it asks
    for has `times`, `None` on any other transition.

## A transition function's signature

20. A transition function's arguments agree with its transition's input
    arcs and constants when the net is built. It is handed everything by
    keyword: the tokens of each arc that takes or reads, under the arc's
    name, the transition's constants, the net's parameters it names, and
    its firing as `firing`. Refused: an argument with no default that
    none of these supplies, and none supplies a positional-only one; an
    arc that takes or reads, or a constant, under a name no argument
    receives by keyword, unless the function accepts any keyword
    (`**kwargs`). The signature is read as `inspect.signature` reads it,
    a `functools.partial`'s, a callable object's and an async function's
    too; one it cannot read, a builtin such as `max`, is not checked, and
    a mismatch fails the firing. Whatever the signature, no two of a
    transition's input arcs, its constants and the net's parameters share
    a name.

## An async transition function

21. A transition function is async when it is a coroutine function, or a
    callable object whose `__call__` is one, alone or within any nesting
    of `functools.partial`; an async generator function, in any of these
    ways, is refused when the net is built. Its executor (`firing.md` 14)
    is the event loop running at its launch, and a launch with none
    running is refused. Every wait is awaited, so the loop runs the
    function meanwhile.
22. A stopped async transition function (`firing.md` 18) has its task
    cancelled and, where the call that notices runs on the task's loop,
    given one turn of it; one the program had cancelled already has a
    turn first, so that the cancellation told is the program's. One
    whose task has not ended after that turn, having caught the cancel
    or awaiting as it cleans up, is abandoned until its task ends or its
    loop closes. A cancel of all under way whose own task is cancelled
    in such a turn raises that, and the next call that lands ends each
    firing reserved or between tries it had asked (`firing.md` 23). A
    function that raises `CancelledError` itself is stopped by something
    other than the library, unless the library had cancelled its task;
    whether its limit had passed by then (`firing.md` 18) is judged by
    when it ended, or, where it never began or its loop closed first, by
    when that is noticed. Anything else it raises as it is stopped is
    its failure (`firing.md` 19, 20). What no firing catches,
    `SystemExit`, `KeyboardInterrupt` or another `BaseException` that is
    no `Exception`, an async function's cancellation aside, fails the
    firing of the transition function or placement function that raised
    it as cancelled in its own words, whatever tries remain, or after
    its limit where it ended past it; an inline function's then goes on
    out of the call that ran it, and asyncio sends an async one's
    `SystemExit` or `KeyboardInterrupt` out of the event loop. Before it
    goes out of a step, the inline firings the step launched before it
    land; out of a run, unless it is a cancellation, every firing in the
    run's tree whose function has returned lands.

## An abandoned transition function

23. Once its firing has ended, an abandoned transition function
    (`firing.md` 17) is refused every reading of a net of its tree with
    `NotCarriedError`, as it is every change with `ReadOnlyError`; a
    net it built it reads.

## A binding function

24. A binding function is `BindingFunctions.function(f)`, given `name=`
    where `f` has no name of its own, or a standard one:
    `as_much_as_fits(arc, least=None, most=None)`, each bound an `int` or
    a `Parameter`, `declaration_order(*arcs)` or `even_shares(*arcs)`.
    Each argument of a designer's carries a type hint, read with
    `typing.get_type_hints` when the net is built, a type alias and
    `Annotated` looked through: `Candidates[T]`, or `Candidates`, says it
    decides that arc, and any other hint is not checked. Refused when the
    net is built: an argument with no hint, hints that cannot be read,
    and a `functools.partial` or a callable object, whose hints the
    library does not read; refused as it is made: an async function and
    one that asks for nothing.
25. It is handed, for each arc it decides, a `Candidates`: a sequence
    that cannot be changed of the tokens themselves, as a guard is handed
    them, oldest first, with `.level`, a frozen `Level`. It answers a
    `dict` of the tokens each arc it decides takes, by arc name, a list
    for each, `[]` for none, each known by identity among those it was
    handed, as a filter over all's are; or `None` where nothing can move.
    An answer that is neither, or gives an arc what is no collection,
    raises `TypeError`, and an error of `enabling.md` 19 `ValueError`,
    as it is asked.
