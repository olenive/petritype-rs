# Nets and tokens

## A net

1. A net is made of places, transitions and the arcs between them.
   These, its limits, its keys and its ports are fixed once it is built.
   Its marking is the tokens in its places and the numbers in its
   quantitative places.
2. Within one net no two of the places it declares, quantitative places
   among them, share a name, nor two transitions, parameters or
   controls, nor two keys of one place, nor two input arcs or two output
   arcs of one transition. None of these has the empty name, nor does a
   group, a template or a designer's function of a kind rule 13 lists.
   No name and no parameter's value holds half a character, which could
   not be written as UTF-8.

   A net refused as it is built, or as its topology is read, tells
   every fault it has in one refusal: the first as it is told alone,
   and of its kind, then each other once. They come in the order
   declared:
   - the net's own settings, its parameters first;
   - its places, each with its name, type, capacity, minimum, keys,
     stepping rule and group, and then the tokens it is built with;
   - its transitions, each with its settings in the order these rules
     first name them, then its input arcs, then its output arcs, an
     arc's own in this order: its name, its place, whether it takes,
     reads or inhibits there, how many, which ones, whether it cancels
     what is reserved, what it reaches, what it shares with another arc
     on its place, and what a function gives it or asks of it;
   - a cycle, where the net is declared to have none.

   A topology's faults come in the order of its lists, its arcs after
   its transitions. A part of a topology that is not of its shape tells
   each field it lacks and each of another type, and nothing of what it
   would mean as a whole.

   A fault of two parts is told at the later: a name given twice at the
   second. A fault refused for itself judges no other, and one that
   follows from a fault told is left out. Of more than three tokens
   that one place cannot hold for one reason, three are told and how
   many more.
3. A net may carry named parameters. Its guards, priorities, selector,
   timings, deadlines, waits between tries, binding functions and
   transition functions are handed the ones they name, and a standard
   filter may compare a key with one. A designer's filter is handed its
   token alone, or its tokens alone where it is over all, and a key its
   token alone. Whoever is handed a parameter is handed its value as it
   stands, and what they do to it changes nothing in the net.
4. A group is a named set of places and transitions of one net. A node
   is in at most one group, and groups change nothing about how a net
   runs.

Drawn: a dotted frame round the group's nodes, titled with its name.

## Places and tokens

5. A place of tokens accepts only tokens of the one type declared with
   it. A quantitative place holds a number and no tokens
   (`quantitative-places.md`).
6. A place is a bag: for an arc of a number, the order of its tokens has
   no say in whether a transition is enabled. It keeps them in order of
   arrival, and where several tokens would do, the engine takes the
   oldest, so a run that fires one firing at a time repeats. A filter
   over all is handed the tokens oldest first.
7. Every token has an id, unique within its net and never reused, and is
   in one place at a time, or held by one firing. A net a token carries,
   at any depth, is carried by that token alone:
   - No put, build, load or restore gives a place a token whose net
     rests in a place already, that place included, or that a firing
     holds: one that took or reads it, or whose abandoned function keeps
     it.
   - One call that gives a net twice is refused.
   - A call that takes tokens out of a place may give their nets back to
     it.
   - A program moves a net by taking it out of its place first; whoever
     wants the same data in two places makes a copy.
   - A firing's landing moves a net it took: passed on (`arcs.md` 19),
     or carried by a new token its function returns.
8. No arc changes a token's value in place: a firing changes it by
   taking it and producing a new one, with a new id, along an output
   arc. The nets a token carries change in place, its id kept.

   A real that is a token, or within one, may be a NaN or an infinity:
   a broken sensor stops no net. JSON has no number for these, so in a
   save and on the wire they are the texts `"NaN"`, `"Infinity"` and
   `"-Infinity"`, read as the number where a real is asked for. Where a
   text may be meant too they stay texts, and a save of the number
   there is refused. A NaN equals nothing, itself included, so no
   comparison finds a token by it. Amounts, limits, keys, parameters
   and clock readings stay finite.

## Keys

9. A place may declare keys: named values worked out from each token as
   it lands, or once as a write that brings it in is checked, whether
   the write is then made or refused (`from-outside.md` 2), and kept
   while it rests there or a firing holds it. A key
   is a string, a whole number, true or false, or a number with a
   fraction. Keys are worked out again as the token is replaced or a net
   it carries changes, at any depth:
   - Once for one call, as it ends, however often it changed them, or by
     the first read before that.
   - In a run, before each launch that follows a change, once for each
     state it launches from, since it launches nothing once a key has
     failed.
   - Not for a token passed back to its place, its nets unchanged, which
     keeps the keys it has. One that rests without keys (rule 12) has
     them worked out as it lands, as any token that enters a place has.
   - Not for a token used up, in no place and held by no firing as the
     call ends, nor for any token inside it.
10. A key declared as one that may be absent may be missing from a
    token. A missing key equals nothing and has no order.
11. A key with a fraction is compared by order only, never for equality.
    A key that is true or false has no order.
12. A token with a key that is not finite, or that holds half a
    character, is refused wherever it would enter a place, and a firing
    that would land it fails; one a transition function puts into a net
    it took is refused as it is put, and fails the try
    (`nets-inside-nets.md` 15). A key that cannot be worked out again as
    a net its token carries changes, its function raising or answering
    such a key, fails there:
    - The change stands.
    - The token rests without keys until a later change, or its landing
      in a place, gives it lawful ones.
    - Whoever made the change meets the error, or, where a firing holds
      the token and that call has ended, the call that ends the firing.
      A call raises it, a run ends with it as with a failed firing, and
      the protocol runner answers the request `key_failed`.

## The functions a net is given

13. A guard, filter, key, priority, selector, timing, deadline, wait
    between tries, binding function or placement function must change
    nothing and give the same answer for the same inputs: the engine
    may keep its answer until what it reads changes. Only a guard,
    filter, priority or binding function whose transition declares that
    it reads external state may answer otherwise, in a new piece of work
    (rule 14).
14. A transition whose guard, filter, priority or binding function reads
    what the net does not hold, such as the time of day, declares that
    it reads external state, and may say how often to ask again. Its net
    then asks it again in each piece of work: a choice of what to fire,
    a step, a round of a run, a state told.

    The engine asks a function again only about other tokens, after a
    change in the net that reaches it, or in a new piece of work where
    it reads external state or where that call failed: never twice with
    the same inputs within one. A function given to several transitions
    is asked once for all of them. Inputs are the same where the tokens
    are the same tokens, handed alike, and the parameters and the
    figures of each level are the same.

    A call that fails gives no answer and, in its piece of work, fails
    again without being asked, to whatever needs its answer; the answers
    other calls gave stand. One that fails while why a place's limit
    holds a transition back is worked out is told to whoever asks why,
    and ends no choice, which does not. Its one answer stands there: a
    transition whose guard says no is not enabled in that piece of work,
    and holds no lower priority back.
15. Within one net, one name stands for one function among those of the
    kinds rule 13 lists, keys apart. A function given as functions of
    two kinds is two functions, a filter of one token and one over all
    included; a deadline and a wait between tries are timings. No
    designer's function takes the name of a standard filter or guard, no
    designer's timing or deadline that of a standard timing, no
    designer's wait that of a standard wait, and no designer's binding
    function that of a standard one.

Drawn: a row in the transition's box, `reads external state`, followed
by `: the clock` where it says what it reads, and by
`, rechecked every 1s` where it says how often.

## When parts of a net are validated

16. Every library validates the entire net when it is built. It checks
    each part individually and checks the parts against one another.

    If validation fails, the library refuses to build the net and
    reports all faults together, in the order specified in rule 2.

    A part that can be constructed independently of the net is also
    validated when it is created. If validation fails, the library
    refuses to create the part and reports all faults in that part.

    Which parts can be constructed independently depends on the
    language.
    - In Python and TypeScript, places, arcs, reaches, timings,
      transitions and controls are constructed independently.
    - In Rust, only a control is constructed independently. Places,
      arcs, reaches, timings and transitions are declared incrementally
      through the net builder and are complete only when the net is
      built.

    For example, an oven with a capacity of zero trays is refused as
    soon as it is constructed in Python or TypeScript, and when the net
    is built in Rust.

    The same validation rules apply to a part whether it is checked
    independently or as part of the complete net.
