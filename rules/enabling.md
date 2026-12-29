# Enabling and choice

## Enabled and firable

1. A binding gives each input arc of a transition that takes or reads as
   many tokens as it needs, none to two arcs, that the arcs' filters and
   the guard accept, while each inhibitor arc finds fewer than its
   count. An arc the binding function decides has the tokens the
   function answers (rule 16).
2. A transition is enabled when it is switched on, a binding exists, its
   firing fits its places' limits (`places.md`), and its
   auto-concurrency allows one more firing (rule 6).
3. The engine searches for a binding with the arcs in declaration order
   and each arc's tokens oldest first, passing over a token for as long
   as it is in use. Where a later arc or the guard finds nothing, or a
   limit that depends on the tokens chosen refuses them (`places.md`),
   it goes back to an earlier arc's next token. It asks a filter about a
   token only once it has come to it. It takes the first binding it
   finds. With a binding function it searches the arcs the
   function does not decide, and asks the function at each choice (rule
   20).

   Where what the arcs of a number take would leave a place below its
   minimum, the engine asks nothing, not even an inhibitor arc's filter;
   with a binding function, only where arcs of a number the function
   does not decide are all that take from the place.
4. A guard is a function handed the net parameters it names and the
   tokens of the input arcs it names, as each hands the transition
   function (`arcs.md`), never the net.
5. The standard guard "same key" pairs two input arcs of one token each,
   neither declaring a list, by a key of each; they may share a place. A
   token that lacks its key, or whose partner is not there, waits
   without holding back the tokens behind it. On a batch transition
   (`firing.md` 29) it pairs two arcs that take a list of 1, or one such
   arc with a read arc of one token. "All of" joins guards.
6. Auto-concurrency is the most firings of a transition that may be
   reserved, in flight or between tries at once: a whole number of 1 or
   more, 1 unless declared. Above 1 no order is promised between them.
   In the literature the word says that a transition may fire
   concurrently with itself; here it is the bound on that.
7. The enabling degree is how many more firings its tokens, its places'
   limits and its auto-concurrency allow now, whatever its priority,
   delay or threads. The search is repeated with what each firing found
   would take set aside, and what it would read in use to an arc that
   takes. Each search takes the first binding it finds, so the count can
   fall short of the most firings that could go on at once. A batch
   firing counts as one.

   Where a guard, filter or binding function fails, the transition's
   status marks the failure, and the transition is enabled only if a
   binding was found before it, its degree then the firings counted
   before the failure.
8. A transition whose every binding needs a token in use is enabled with
   degree 0, waiting for a free token. Not so where the arc short of
   free tokens is one a binding function decides: that transition is
   not enabled until the token is free (rule 17). A token is in use:
   - to an arc that takes, while a firing reserved, in flight or between
     tries reads it;
   - to any arc except an inhibitor arc, while a net it carries has a
     firing in flight at any depth, unless the arc only passes its
     tokens on and its transition has one try and does not wait for its
     launch;
   - to an arc that takes, while a net it carries has a firing reserved
     or between tries at any depth, unless the arc cancels what is
     reserved (`arcs.md` 3) or every token it takes is passed on.

   So waits a transition whose fixed take of an amount fits but for what
   other firings read there (`quantitative-places.md` 32).

   A token put back while its function is abandoned is in use until that
   function returns. Every token an arc takes is passed on where an
   output arc passes the arc on and declares nothing else, or where a
   reach entry that declares nothing else passes it on into the net of a
   token of another arc whose own tokens are all passed on. An arc only
   passes its tokens on where every token it takes is passed on, and it
   declares no reach and cancels nothing reserved.

   So a token is moved while a function runs in a net it carries
   (`nets-inside-nets.md` 20), and stays where it is for an arc that
   consumes it, changes its nets, cancels in them or reads it, and for a
   transition that waits for its launch or has more tries than one. A
   transition that so waits tells the firing in flight it waits for.
9. An enabled transition is firable when any delay it declares has
   passed and no transition of higher priority holds it back (rule 13).

Drawn: in the transition's box, `×3` under the name where the
auto-concurrency is above 1, and the guard as one bracketed line,
`[parcel.zone = van.zone and fits]`, a designer's guard by its name.

## Readers and takers

10. Any number of firings may read one token at once; a firing that
    takes it needs it alone.
11. An arc that takes passes over a token in use and chooses among the
    free ones as the search does. An arc that takes all waits while a
    token it would take is in use, unless its binding function decides it
    (rule 17).

## Priority and choice

12. A priority is a finite number, 0 unless declared, or a function
    handed what a guard is handed; an answer that is not finite is an
    error. It is asked of the binding a launch would take, or, for a
    transition waiting for a free token, of its oldest binding counting
    the tokens in use. A transition with no binding has none and holds
    nothing back. A firing keeps the priority it was chosen at.
13. A transition that is firable or has a firing in flight holds back
    those of lower priority in its own net: they are not firable. Within
    one step, the transitions firable when it began may all launch, even
    after a launch makes a higher one firable.
14. When a net chooses, its selector is handed the names of the firable
    transitions that can launch now, which share one priority, of the
    timed ones only those due earliest, and the parameters it names. It
    answers one of them; a decline or a name not offered is an error. A
    net without a selector goes by its tie-break:
    - the first declared, the default;
    - the last declared; or
    - round robin, the first declared after the one the tie-break chose
      last, wrapping round. A restored net starts it afresh.
15. A firable transition that cannot launch now, waiting for a token in
    use or a thread (`firing.md` 15), is not offered to the selector and
    still holds lower ones back.

Drawn: `priority 5` in the transition's box, or `priority urgency` for a
function so named, where not 0; one line under the net,
`selector: prefer_urgent`, `ties: last declared` or `ties: round robin`,
and nothing for the default.

## The binding function

16. A transition may have a binding function, which says what a firing
    takes before it starts, within the limits the arcs declare. It
    decides each input arc that takes, of a number or of all, that it
    asks for as candidates, and gives each amount that an arc of its
    transition names (`quantitative-places.md` 40). The engine's search
    picks the tokens of every other arc, and an arc of all the function
    does not decide takes after its answer (`places.md` 11).
17. An arc's candidates are the free tokens its filter accepts that no
    arc the engine picks chose, oldest first: none in use, none set
    aside for an earlier firing in the enabling degree, and on an arc
    that reaches none whose net lacks the room (`nets-inside-nets.md`
    18). Two arcs the function decides on one place may be handed the
    same token: each is handed all that are free to it and that its own
    filter and reach accept. No arc it decides waits for a token in use:
    where one of a number has fewer candidates than its number, the
    function is not asked and that choice has no binding, even if tokens
    in use would make up the number.
18. The function is handed:
    - what a guard is handed of the arcs the engine picks (rule 4);
    - the candidates of each arc it decides, with the level of its
      place and the arc's `at least` and `at most`, 0 and none where it
      declares none, a net parameter as its value;
    - what a survey arc it names reads of what the engine's picks leave,
      no binding where that is short of its `at least`;
    - the level of the place of each output arc it names;
    - of each arc it names at a quantitative place, its amount, its
      limits and that level (`quantitative-places.md` 27);
    - the parameters it names.

    A level is the one the engine's picks leave, in whole numbers of
    tokens, none below 0 (`places.md` 4):
    - `amount`, the tokens present, those picked gone;
    - `out`, the tokens firings reserved, in flight or between tries
      took, those picked not among them;
    - `coming`, the room coming, that which the transition's output arcs
      of a fixed number (a number, or as many as an arc of a number
      takes) reserve there included; 0 at a place without a capacity;
    - `minimum`, and `available`, the tokens present above it;
    - `capacity`, and `room`, the capacity less `amount`, `out` and
      `coming`, both none where no capacity is declared;
    - `reading`, none: at a quantitative place it is the most being
      read there (`quantitative-places.md` 6).
    - `absolute_tolerance` and `relative_tolerance`, none: at a real
      quantitative place they are the place's
      (`quantitative-places.md` 7).

    So the function may send to the place `room` and as many more as it
    takes from there itself. An earlier firing in the enabling degree
    has its tokens out and its room coming.
19. The function answers the tokens each arc it decides takes, of those
    it was handed for that arc, and each amount it gives, in one answer,
    or that nothing can move. The answer is judged, never cut:
    - an arc given fewer, or less, than its `at least` is no binding;
    - an arc given more than its `at most` holds the transition back by
      that limit, which the net's state tells with the arc;
    - an answer past a place's minimum or room holds the transition back
      by that limit (`places.md` 13);
    - an answer that leaves out an arc it decides, names one it does
      not, gives a token it was not handed for that arc, one token twice
      or for two arcs, or an arc of a number more or fewer tokens than
      that number, that leaves out an amount, or gives one below 0 or
      that is no number of its places' kind, is an error, as a guard's
      that raises (`firing.md` 22).

    Where an arc of all it decides has fewer candidates than its
    `at least`, it is not asked and that choice has no binding. The
    transition function is handed each arc's tokens oldest first.
20. Once the engine's arcs are chosen, in this order:
    - the function is asked;
    - each arc of all it does not decide takes what fits;
    - each survey arc reads what is left;
    - the firing is judged against its arcs' and its places' limits;
    - the guard parts that name an arc the engine does not pick, or that
      depend on an amount the function gives, are asked.

    Where one refuses, the search goes on to the engine's next choice,
    trying every one in order. The function is asked once for what it is
    handed, its answer used again where a later choice hands it the
    same. The enabling degree asks it again for each further firing, and
    a priority function is handed the binding with its answer.
21. Refused when the net is built is a binding function:
    - on a batch transition (`firing.md` 34);
    - that asks for candidates of anything except an input arc that
      takes, or for an arc that takes all except as candidates;
    - that asks for an inhibitor arc, or a name that is no arc of its
      transition and no parameter of its net;
    - that asks for a name shared by an output arc and a parameter, or
      by an input arc and an output arc into another place;
    - that decides an arc with a filter over all, one that "same key"
      pairs, or an arc of all whose number a reach entry follows;
    - that asks for a survey arc on a place where an arc of all of its
      transition, or one it decides, or an amount it gives, takes;
    - that asks for an amount it gives itself, or for candidates at a
      quantitative place.
22. Three standard binding functions decide arcs of all alone, and
    choose among their candidates oldest first, each token for one arc.
    What fits an arc is what its `at most` and `places.md` 11 allow it
    beside the other arcs' takes, an arc the function decides that has
    none yet counting at its least and an arc of all it leaves to the
    default at its `at least`. Nothing can move where an arc cannot have
    its least.
    - "As much as fits" decides one arc: the most that fits. Or it gives
      the one amount its transition's arcs name: the largest that fits
      at every such arc, within their limits. That it is no less than an
      `at least` is judged with the tolerances of the place that bounds
      it, the first where two bound it alike, and then as any answer is.
    - "Declaration order" gives each arc as much as fits, leaving each
      later one its least of the room and the candidates they share.
    - "Even shares" gives each arc its least, then one token more in
      turn to each that can take more, until none can.

    The last two decide the arcs of all they name, or every one of their
    transition's where they name none, in the order it declares them.
    None has limits of its own. Refused when the net is built is one
    that names as an arc what is no input arc of its transition that
    takes all, or names none where there is none; either of the last two
    on a transition with a named amount; and "as much as fits" of an
    amount beside another, or that nothing bounds: no arc takes it,
    declares an `at most` or puts it into a place with a capacity.
23. The standard binding function "cut to limits" wraps a designer's: it
    asks that function, once, and cuts its answer down to each arc's
    `at most`, keeping the first tokens of the answer in the order the
    function gave them, and an amount to the smallest `at most` of the
    arcs that share it. An arc given fewer than its `at least` is still
    no binding (rule 19).

Drawn: a row in the transition's box above the guard, `binding` and the
function: `binding heaviest_two` for a designer's so named,
`binding heaviest_two cut to limits`, `binding declaration order`,
`binding even shares`, or `binding parcels as much as fits`, with the
name of the arc or of the amount; and `chosen` at each arc it decides
(`arcs.md`).
