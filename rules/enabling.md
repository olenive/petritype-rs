# Enabling and choice

## Enabled and firable

1. A binding is a choice of tokens for a transition's input arcs, as many
   as each arc needs and no token for two arcs, that their filters and
   its guard accept, while each inhibitor arc finds fewer than its count;
   an arc its binding function decides has the tokens it answers (rule
   16).
2. A transition is enabled when it is switched on, a binding exists, its
   firing fits its places' limits (`places.md`), and fewer of its firings
   are reserved, in flight or between tries than its auto-concurrency.
3. The engine searches for a binding with the arcs in declaration order
   and each arc's tokens oldest first, going back to an earlier arc's
   next token where a later arc or the guard finds nothing, or a limit
   that depends on the tokens chosen refuses them (`places.md`). It
   takes the first binding it finds. A token in use is passed over for
   as long as it stays in use. Without a binding function, where what
   its arcs of a number take would leave a place below its minimum, it
   asks nothing, an inhibitor arc's filter included. With a binding
   function it searches the arcs the function does not decide, and asks
   the function at each choice (rule 20); it judges a minimum before it
   asks anything only where arcs of a number the function does not
   decide are all that take from the place.
4. A guard is a function handed the tokens of the input arcs it names, as
   each hands the transition function (`arcs.md`), and the net parameters
   it names, never the net.
5. The standard guard "same key" pairs two input arcs of one token each,
   neither declaring a list, by a key of each. A token that lacks its
   key, or whose partner is not there, waits without holding back the
   tokens behind it. Guards are joined by "all of". On a batch
   transition (`firing.md` 29) it pairs arcs that take a list of 1, or
   one such arc with a read arc of one token. The two arcs may share a
   place.
6. Auto-concurrency is the most firings of a transition that may be
   reserved, in flight or between tries at once: a whole number of 1 or
   more, 1 unless declared. Above 1 no order is promised between them.
7. The enabling degree is how many more firings its tokens, its places'
   limits and its auto-concurrency allow now, whatever its priority,
   delay or threads: the search made again with what each firing found
   would take set aside, and what it would read in use to an arc that
   takes. A batch firing counts as one. Where a guard, filter or binding
   function fails, the transition is not enabled, unless a binding was
   found before the failure: it is then enabled, its degree the firings
   counted before it. Either way its status marks the failure.
8. A transition whose every binding needs a token in use is enabled with
   degree 0, waiting for a free token. A token is in use to an arc that
   takes while a reserved or launched firing reads it. It is in use to
   any arc but an inhibitor arc while a net it carries has a firing in
   flight at any depth. It is in use to an arc that takes while a net it
   carries has a firing reserved at any depth, unless the arc cancels what
   is reserved (`arcs.md` 3) or every token it takes is passed on. Every
   token an arc takes is passed on where an output arc of the transition
   passes the arc on and declares nothing else, or where a reach entry
   that declares nothing else passes it on into the net of a token of
   another arc whose own tokens are all passed on. A token put back while
   its function is abandoned is in use until that function returns.
9. A transition is firable when it is enabled, any delay it declares has
   passed, and no transition of higher priority in its net is firable or
   has a firing in flight.

Drawn: in the transition's box, `×3` under the name where the
auto-concurrency is above 1, and the guard as one bracketed line,
`[parcel.zone = van.zone and fits]`, a designer's guard by its name.

## Readers and takers

10. Any number of firings may read one token at once; a firing that takes
    a token needs it alone.
11. An arc that takes passes over a token in use and chooses among the
    free ones as the search does. A reset arc waits while a token it would
    take is in use, unless its binding function decides it (rule 17).

## Priority and choice

12. A priority is a finite number, 0 unless declared, or a function handed
    what a guard is handed; an answer that is not finite is an error. It
    is asked of the binding a launch would take, or, for a transition
    waiting for a free token, of its oldest binding counting the tokens in
    use. A transition with no binding has none and holds nothing back. A
    firing keeps the priority it was chosen at.
13. A priority holds back the transitions of lower priority in its own
    net: they are not firable while it is firable or has a firing in
    flight. Within one step, the transitions firable when it began may all
    launch, even after a launch makes a higher one firable.
14. When a net chooses, its selector is handed the names of the firable
    transitions that can launch now, which share one priority, of the
    timed ones only those due earliest, and the parameters it names. It
    answers one of them; a decline or a name not offered is an error. A
    net without a selector goes by its tie-break: the first declared (the
    default), the last declared, or round robin, the first declared after
    the one the tie-break chose last, wrapping round. A restored net
    starts round robin afresh.
15. A firable transition that cannot launch now, waiting for a token in
    use or for a thread (`firing.md` 15), is not offered to the selector
    and still holds lower ones back.

Drawn: `priority 5` in the transition's box, or `priority urgency` for a
function so named, where not 0; one line under the net,
`selector: prefer_urgent`, `ties: last declared` or `ties: round robin`,
and nothing for the default.

## The binding function

16. A transition may have a binding function, which says what a firing
    takes before it starts: the arcs declare the limits and it chooses
    within them. It decides each input arc that takes, of a number or of
    all, that it asks for as candidates. The engine picks the tokens of
    every other arc by its search, and an arc of all the function does
    not decide takes after its answer (`places.md` 11).
17. An arc's candidates are the free tokens its filter accepts that no
    arc the engine picks chose, oldest first: none in use, none set aside
    for an earlier firing in the enabling degree, and on an arc that
    reaches none whose net lacks the room (`nets-inside-nets.md` 18). Two
    arcs it decides on one place are handed the same candidates. No arc
    it decides waits for a token in use: where an arc of a number it
    decides has fewer candidates than its number, the function is not
    asked and that choice has no binding, whether or not tokens in use
    would make up the number.
18. It is handed what a guard is handed of the arcs the engine picks
    (rule 4); the candidates of each arc it decides, with the level of
    its place; what a survey arc it names reads of what the engine's
    picks leave, no binding where that is short of its `at least`; the
    level of the place of each output arc it names; and the parameters
    it names. A level is a place's `amount` present, `out`, `coming`,
    `minimum`, `capacity`, `available`, what is present above the
    minimum, and `room`, the capacity less what the place holds
    (`places.md` 4), in whole numbers of tokens, none below 0, and no
    capacity or room where none is declared. It is the level the
    engine's picks leave: what they take is gone from `amount`, and an
    earlier firing in the enabling degree has its tokens out and its
    room coming. At a place with a capacity the room the transition's
    output arcs of a fixed number (a number, or as many as an arc of a
    number takes) reserve there is coming too; at one without, `out`
    counts what firings reserved, in flight or between tries took from
    it, and `coming` is 0.
19. It answers the tokens each arc it decides takes, of those it was
    handed for that arc, or that nothing can move. The answer is judged,
    never cut: an arc given fewer than its `at least` is no binding, and
    an answer past a place's minimum or room holds the transition back
    by that limit (`places.md` 13). Where an arc of all it decides has
    fewer candidates than its `at least`, or than the least given to "as
    much as fits", it is not asked and that choice has no binding. An
    answer that leaves out an arc it decides, names one it does not,
    gives a token it was not handed for that arc, one token twice or for
    two arcs, or an arc of a number other than that number, is an error,
    as a guard's that raises (`firing.md` 22). The transition function
    is handed each arc's tokens oldest first.
20. Once the engine's arcs are chosen the function is asked; then each
    arc of all it does not decide takes what fits, each survey arc reads
    what is left, the firing is judged against its places' limits, and
    the guard parts that name an arc the engine does not pick are asked.
    Where one refuses, the search goes back to the engine's next choice,
    every choice tried in order. The function is asked once for what it
    is handed: where a later choice hands it the same, its answer is
    used again. The enabling degree asks it again for each further
    firing, and a priority function is handed the binding with its
    answer.
21. Refused when the net is built: a binding function on a batch
    transition (`firing.md` 34); one that asks for candidates of other
    than an input arc that takes, or for an arc of all other than as
    candidates; one that asks for an inhibitor arc, for a name that is
    no arc of its transition and no parameter of its net, or for a name
    that is both an input arc and an output arc into another place, or
    both an output arc and a parameter; one that decides an arc with a
    filter over all, an arc that "same key" pairs, or an arc of all
    whose number a reach entry follows; and one that asks for a survey
    arc on a place where an arc of all of its transition, or an arc it
    decides, takes.
22. The standard binding functions decide arcs of all alone and choose
    among their candidates, oldest first, each token for one arc. What
    fits an arc is what `places.md` 11 allows it beside the other arcs'
    takes, an arc it decides that has none yet counting at its least and
    an arc of all it leaves to the default at its `at least`. Nothing can
    move where an arc cannot have its least. "As much as fits" decides
    one arc: the most that fits, up to its most where one is given, its
    least the arc's `at least` or a larger one given. "Declaration order"
    and "even shares" decide the arcs of all they name, or every one of
    their transition's where they name none, in the order the transition
    declares them. In declaration order each takes as much as fits,
    leaving each later one its least of the room and of the candidates
    they share. In even shares each first gets its least, then each that
    can take more gets one token more in turn, until none can.
23. The least of "as much as fits", 0 or more, and its most, 1 or more,
    are whole numbers or net parameters. Refused when the net is built:
    a standard binding function that names what is no input arc of its
    transition that takes all, or names none where its transition has
    none; a parameter the net lacks or that holds no such number; and a
    least above the most. A parameter set later to such a value is the
    function's error.

Drawn: a row in the transition's box above the guard, `binding` and the
function: `binding heaviest_two` for a designer's so named,
`binding declaration order`, `binding even shares`, or
`binding parcels as much as fits, at least 1, up to <load>`, each bound
where given, a net parameter in angle brackets; and `chosen` at each arc
it decides (`arcs.md`).
