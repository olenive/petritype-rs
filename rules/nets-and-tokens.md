# Nets and tokens

## A net

1. A net is made of places, transitions and the arcs between them. Its
   places, transitions, arcs, limits, keys and ports are fixed once it is
   built.
2. Within one net no two of the places it declares share a name, nor two
   transitions, parameters or controls, nor two keys of one place, nor two
   input arcs or two output arcs of one transition. No place, key,
   transition, arc, group, template, control or parameter has the empty
   name, nor does a designer's filter, guard, priority, selector, timing,
   deadline, wait between tries, placement function or binding function.
3. A net may carry named parameters. Its guards, priorities, selector,
   timings, deadlines, binding functions and transition functions are
   handed the ones they name, and a standard filter may compare a key
   with one. A designer's filter and a key are handed their token alone.
4. A group is a named set of places and transitions of one net. A node is
   in one group or in none, and groups change nothing about how a net
   runs.

Drawn: a dotted frame round the group's nodes, titled with its name.

## Places and tokens

5. A place holds tokens of one type, declared with it; no token of
   another type enters it.
6. A place is a bag: for an arc of a number, the order of its tokens has
   no say in whether a transition is enabled. It keeps them in order of
   arrival, and where several tokens would do, the engine takes the
   oldest, so a run that fires one firing at a time repeats. A filter
   over all is handed the tokens oldest first.
7. Every token has an id, unique within its net and never reused, and
   is in one place at a time, or held by one firing. A net a token
   carries, at any depth, is carried by that token alone: no put,
   build, load or restore gives a place a token whose net rests in a
   place already, that place included, or that a firing holds, one that
   took or reads it or whose abandoned function keeps it, and one call
   that gives a net twice is refused. A call that takes tokens out of a
   place may give their nets back to it. A program moves a net by taking
   it out of its place first; whoever wants the same data in two places
   makes a copy. A firing's landing moves a net it took: passed on
   (`arcs.md` 19), or carried by a new token its function returns.
8. No arc changes a token's value in place: a firing changes it by taking
   it and producing a new one, with a new id, along an output arc. The
   nets a token carries change in place, its id kept.

## Keys

9. A place may declare keys: named values worked out from each token as it
   lands, kept while it rests there or a firing holds it, and worked out
   again as the token is replaced or a net it carries changes, at any
   depth: once for one call, as it ends, however often it changed them, or
   by the first read before that. A run works them out before each launch
   that follows a change, since it launches nothing once a key has failed:
   once for each state it launches from. A token passed back to its place,
   its nets unchanged, keeps them. No key is worked out again of a token
   used up, in no place and held by no firing as the call ends, nor of any
   token inside it. A key is a string, a whole number, true or false, or a
   number with a fraction.
10. A key declared as one that may be absent may be missing from a token.
    A missing key equals nothing and has no order.
11. A key with a fraction is compared by order only, never for equality.
    A key that is true or false has no order.
12. A token with a key that is not finite is refused wherever it would
    enter a place, and a firing that would land it fails. A key that
    cannot be worked out again as a net its token carries changes, its
    function raising or answering a key that is not finite, fails there:
    the change stands, the token rests without keys until a later change
    gives it lawful ones, and whoever made the change meets the error,
    or, where a firing holds the token and that call has ended, the call
    that ends the firing: a call raises it, a run ends with it as with a
    failed firing, and the protocol runner answers the request
    `key_failed`.

## The functions a net is given

13. A guard, filter, key, priority, selector, timing, deadline, wait
    between tries, binding function or placement function must change
    nothing and give the same answer for the same inputs: the engine
    may keep its answer until what it reads changes.
14. A transition whose guard, filter, priority or binding function reads
    what the net does not hold, such as the time of day, declares that it
    reads external state, and may say how often to ask again. Its net
    then asks it again in each piece of work: a choice of what to fire, a
    step, a round of a run, a state told. The engine asks a function
    again only about other tokens, after a change in the net that reaches
    it, or in a new piece of work where it reads external state or where
    that call failed: never twice with the same inputs within one. A call
    that fails gives no answer and, in its piece of work, fails again
    without being asked, to whatever needs its answer; the answers other
    calls gave stand. One that fails while why a place's limit holds a
    transition back is worked out is told to whoever asks why, and ends
    no choice, which does not. Its one answer stands there: a transition
    whose guard says no is not enabled in that piece of work, and holds
    no lower priority back.
15. Within one net, one name stands for one function among its filters,
    guards, priorities, selector, timings, deadlines, waits between tries,
    placement functions and binding functions. No designer's function takes
    the name of a standard filter or guard, no designer's timing or
    deadline that of a standard timing, no designer's wait that of a
    standard wait, and no designer's binding function that of a standard
    binding function.

Drawn: a row in the transition's box, `reads external state`, followed by
`: the clock` where it says what it reads, and by `, rechecked every 1s`
where it says how often.
