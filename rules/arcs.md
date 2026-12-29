# Arcs

## Every arc

1. Every arc has a name, never empty, unique among its transition's
   input arcs or among its output arcs. No input arc has a net
   parameter's name.
2. What an arc declares is checked before the net runs, and so is the
   transition function's type where it tells how many tokens an arc
   hands over or carries: a type that disagrees with the arc is refused.

## Input arcs

3. An input arc that takes or reads declares which it does, how many
   tokens, or at a quantitative place how much, and which ones (any, or
   those its filter accepts). An arc that takes may declare that it
   cancels what is reserved in the nets its tokens carry
   (`nets-inside-nets.md` 20). Refused when the net is built: that
   declaration on any other arc, and on a place not declared to hold
   nets (`nets-inside-nets.md` 1).
4. At a place of tokens how many is one, unless the arc declares a list
   (`list_of`): a number, the arc weight, 1 or more, which declares no
   limits; or all, with an `at least` that is 0 unless declared and, on
   an arc that takes, an `at most`, none unless declared. The
   literature's names follow: an arc takes a number, a reset arc takes
   all and declares no `at most`, a read arc reads a number. An arc that
   reads all is a survey arc, Petritype's own name. Whatever only counts
   tokens reads the weight, 1 where no list is declared. At a
   quantitative place the weight is the arc's amount
   (`quantitative-places.md` 20).
5. An arc that declares no list hands the transition function one token,
   a list itself at a place of lists; one that declares a list, even of
   1, hands a list, oldest first. A guard or a priority asking for the
   arc is handed the same. An arc of a number hands that many tokens its
   filter accepts, picked by the search for a binding (`enabling.md`) or
   its binding function (`enabling.md` 16), and its transition waits
   until there are that many. In a batch firing one that takes hands
   that many for each time; one that reads reads once (`firing.md` 32).
6. An arc of all hands the function every token its filter accepts,
   within its place's limits (`places.md`), or those its binding
   function chooses (`enabling.md` 16). With `at least` n its transition
   waits until there are n. With none it never keeps its transition from
   being enabled, so a reset arc is enabled on an empty place and a
   survey arc needs no token. A survey arc leaves out a token in use. An
   arc that takes all and that no binding function decides cannot launch
   while a token it would take is in use, or, with a filter over all
   (rule 11), while any token the other arcs leave is.

   With `at most` n one firing moves n tokens at most through an arc
   that takes all, the oldest where no binding function decides it, and
   the rest stay in the place. Both limits of such an arc may be net
   parameters, read as they stand; an `at most` is 1 or more. Refused is
   an `at least` above the `at most`, or a parameter that holds no such
   number: when the net is built, and as a parameter is set, which then
   keeps its value, every reason told.
7. A taken token is out of its place from the firing's first moment, its
   reservation or else its launch. Landing consumes it unless it is
   passed on. If the firing fails it is back where it stood in its
   place, and in use until any function it was handed returns.
8. A read token stays in its place, held and shared, from the firing's
   first moment until the firing ends, and until its function returns
   where that is later. So what a firing read is still true when it
   lands.
9. An inhibitor arc enables its transition only while its place holds
   fewer than its count, 1 unless declared, of the tokens its filter
   accepts. It counts a token being read and a token its own transition
   would take or read, not a token out with a firing. It hands over
   nothing and holds nothing. The literature's plain inhibitor arc, a
   test for an empty place, is one of count 1 with no filter. At a
   quantitative place it counts the amount (`quantitative-places.md`
   34).
10. Input arcs of one transition may share a place, each with tokens of
    its own (`enabling.md` 1). They choose in this order, whatever the
    order declared:
    - the arcs of a number the engine picks, by the search;
    - the arcs its binding function decides, if any, by its answer
      (`enabling.md` 20);
    - an arc that takes all and that it does not decide, which takes the
      tokens its filter accepts that none of them chose and that may
      leave (`places.md` 11), up to its `at most`;
    - a survey arc, which reads every such token that is left.

    An `at least` counts what its arc gets. Refused when the net is
    built, of one transition on one place: two survey arcs, and two
    arcs that take all unless its binding function decides both.

Drawn: at the transition, an arrowhead for an arc that takes or reads
and a small circle for an inhibitor arc. At the place, nothing for one
token; the number wherever a list is declared, a 1 included, so that a
number says the transition function gets a list; an inhibitor arc's
count above 1; a square for all, hollow for a least of 0 and filled for
more, a least above 1 written in or beside it, or, with an `at most`,
both limits, `0..5` or `2..<load>`, a net parameter in angle brackets.
An arc that cancels what
is reserved writes `cancels reserved` there, and one its binding
function decides `chosen`, each on a line above any number,
`cancels reserved` first. An arc that takes is a solid line, dashed
where it has a filter; the filter of rule 12 that asks of no key is
written at its arc, `nothing in flight inside`, on a line after those
two and above any number; a read or inhibitor arc with no filter is
dotted grey. An arc that takes or reads has its name
written at it where another arc of its transition takes or reads at its
place; an inhibitor arc is neither named nor counted.

## Filters

11. A filter is a function. On an arc of a number it is asked of one
    token and says yes or no. An arc of all that no binding function
    decides, and no other arc, may instead have a filter over all:
    handed every token free to the arc, none in use, oldest first, it
    returns those to use, each once, in any order. A token returned
    twice, or one it was not handed, is an error, as a guard's that
    raises (`firing.md` 22). Where a launch finds no binding, it is
    handed the tokens in use as well, to tell whether its transition
    waits for one (`enabling.md` 8) or a place's limit holds it back
    (`places.md` 13).
12. The standard filters compare a key with a fixed value or a net
    parameter (equal, not equal, less than, at most, greater than, at
    least), ask whether it is one of a set of values, absent or present,
    or join several filters (all of).

    One standard filter asks of no key: nothing in flight inside
    accepts a token none of whose nets has a firing in flight, at any
    depth; a firing reserved or between tries is not counted. It is a
    filter of an arc alone, refused when the net is built at a place
    that holds no nets, and in a join it is asked last. A token it
    refuses is passed over as any a filter refuses. While it has
    accepted no token and its transition has no binding, the
    transition's status says that it waits for work inside a token to
    end, and names the firing in flight in the first token refused. That
    is told only of an arc that takes or reads and needs a token, where
    the search came to it or every part of its filter is a standard one,
    and of a transition that is switched on and may have one more firing
    (`enabling.md` 6). It holds no net still (`nets-inside-nets.md`
    21): a net in which a function always runs can keep its transition
    waiting. A net may wait otherwise too, by its own places and arcs or
    by a guard on what the net inside holds.
13. A token that lacks a key passes "not equal" and "absent" on that
    key, and fails every other standard filter on it.
14. Refused when the net is built:
    - a standard filter on a key its place does not declare;
    - equality on a key with a fraction;
    - an order on a key that is true or false;
    - a fixed value or a parameter's value of another kind than the key,
      though a whole number serves for a key with a fraction unless it
      is too large for a number with a fraction;
    - a parameter the net lacks.

    A set or a load that would give a parameter such a value is refused
    in the same words.

## Output arcs

15. A transition function may return its results by output arc name, or
    by type, each value then going along the one output arc whose place
    it fits; or a placement function says what goes along which output
    arc and in what order. A value given by type that fits two output
    arcs is refused when the net is built where the function's type
    shows it, else as the firing lands. A transition with no output arc,
    or none but arcs that put a fixed amount, returns nothing.

    A placement function is handed only what the transition function
    returned, and reads and changes no net. It answers an ordered list
    of output arcs and tokens, tokens passed on among them, and only it
    may. It runs right after the transition function, where that ran, as
    one with it: its time counts under the real-time limit and the
    deadline (`time.md` 17), a note the transition function handed back
    is kept (`firing.md` 12), and its own failure is as the transition
    function's would be, tried again while tries remain (`firing.md` 17,
    20, 25). Its answer is judged as the firing lands, and one that
    cannot be placed fails the firing whatever tries remain.
16. An output arc carries exactly one new token per firing unless it
    declares otherwise. In a batch firing its numbers are for one time
    (`firing.md` 33).
17. An output arc may declare:
    - an exact count: a number of 1 or more (the arc weight), or as many
      as a named input arc took; or
    - a range: a least, 0 unless given, and a most, which is a number,
      any, or as many as a named input arc took. At a quantitative place
      a range is of the amount (`quantitative-places.md` 36).
18. It may pass on the tokens one named input arc took: all of them,
    unless it declares a least alone, its most then being as many as
    that arc took, or a count or range of its own.
19. A token is passed on only along an output arc or a reach entry that
    declares it. Every token passed on is one its input arc took, passed
    on once. Its value is unchanged, except for any nets it carries that
    the transition function changed through its reach.
20. A token passed on within its net keeps its id. Back in the place it
    came from, it takes its old position; anywhere else in its net, it
    is the newest. Passed on through a port into another net, it takes
    an id of that net. Every other token an output arc carries is new,
    with a new id.
21. Output arcs of one transition may share a place where each carries
    something else: one of new tokens, and one passing on each input
    arc. A firing's tokens arrive arc by arc in the order the output
    arcs are declared, each arc's in the order given, or, with a
    placement function, in the order of its list. A token passed back to
    its own place keeps its old position (rule 20).
22. Refused when the net is built:
    - a count or a most below 1;
    - a least above a most that is a number, or that follows an arc that
      takes a number; and a least or a count above the `at most` of the
      arc of all it follows, where that is a net parameter also as the
      parameter is set or loaded;
    - a count together with a range;
    - a least with no most on an arc that does not pass on;
    - a name that is not an input arc of the same transition that takes;
    - on an arc that passes on, a fixed number above what its input arc
      takes, or a number that follows another input arc;
    - two output arcs of one transition into one place that both carry
      new tokens, or that pass on one input arc.
23. A number an output arc does not allow, a new token along one that
    passes on, or a passed-on token along one that does not, fails the
    firing as it lands: nothing is produced and its tokens go back.
    Every reason is told: a name that is no output arc, then the first
    of each output arc in the order declared, then what the function
    did wrongly in the nets it reached: each token it moved there that
    the firing may not pass on, and the first of each place reached.
    What its writes come to is judged against a place's capacity and
    minimum only where nothing else is wrong.
24. A list a transition function gives along an output arc is a token
    per element, none for an empty list. At a place whose tokens are
    lists it may be one token instead, even when empty, as each language
    reads it (`in-python.md` 9, `in-rust.md` 7). An absent value
    (`None`) is no token along an arc that may carry none. Along one
    that must carry a token it is the token where the place's type
    admits it; where it does not, the net is refused when built or the
    firing fails.
25. Where the transition function's type shows how many tokens an arc
    gets, it needs:
    - for one token, an arc of exactly 1;
    - for none or one, an arc of 0 to 1;
    - for a list of the place's elements, an arc that declares how many;
    - for tokens passed on, an arc that passes on, and for new tokens,
      one that does not.

    How each language's types are read is in `in-python.md` and
    `in-rust.md`.

Drawn: at the arc's head, nothing for one new token; otherwise the
number, `3`, `as many as parcels`, `0..1`, `2..12`, `1..any` or
`0..as many as parcels`. An arc that passes on writes
`passes on parcels` on a line above, and leaves the number out where it
is the default: as many as that arc took, or 1 where that arc takes a
fixed 1. An arc that shares its place with another output arc of its
transition has its name written at it. A placement function is a row in
its transition's box, `placement` and its name, after any guard.
