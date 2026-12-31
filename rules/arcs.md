# Arcs

## Every arc

### 1. Arc names

Every arc has a name. The name is never empty. It is unique among the
input arcs of its transition, or among the output arcs of its
transition. No input arc may have the name of a net parameter.

### 2. Declarations are checked before the net runs

The library checks what an arc declares before the net runs. It also
checks the transition function's type, wherever that type shows how
many tokens an arc hands over or carries. A type that disagrees with
the arc is refused.

## Input arcs

### 3. What an input arc declares

An input arc that takes or reads declares:

- whether it takes or reads;
- how many tokens or, at a quantitative place, how much;
- which tokens: any, or those that its filter accepts.

A read arc can also name a whole subnet (`nets-inside-nets.md` 5).

An arc that takes can also declare that it cancels what is reserved in
the nets its tokens carry (`nets-inside-nets.md` 20). When the net is
built, the library refuses that declaration on any other kind of arc,
and on a place that is not declared to hold nets
(`nets-inside-nets.md` 1).

### 4. How many tokens

At a place of tokens, an input arc takes or reads one token unless it
declares a list (`list_of`). A list is declared in one of two ways:

- **A number.** This is the arc weight. It is 1 or more. An arc of a
  number declares no limits.
- **All.** An arc of all has an `at least`, which is 0 unless declared.
  An arc that takes all can also declare an `at most`. It has no
  `at most` unless one is declared.

These rules use the literature's names where it has them:

- an arc takes a number;
- a reset arc takes all and declares no `at most`;
- a read arc reads a number.

An arc that reads all is a survey arc. That name is Petritype's own.

Where only the number of tokens matters, the arc's weight is used. The
weight is 1 if the arc declares no list. At a quantitative place the
weight is the arc's amount (`quantitative-places.md` 20).

### 5. What an arc hands to the functions

- An arc that declares no list hands the transition function one token.
  At a place whose tokens are lists, that one token is itself a list.
- An arc that declares a list, even a list of 1, hands the transition
  function a list of tokens, oldest first.

A guard or a priority that asks for the arc is handed the same.

An arc of a number hands that many tokens that its filter accepts. The
tokens are picked by the search for a binding (`enabling.md`), or by
the transition's binding function (`enabling.md` 16). The transition
waits until there are that many.

In a batch firing, an arc that takes hands that many tokens for each
time, and an arc that reads reads once (`firing.md` 32).

### 6. An arc of all

An arc of all hands the function every token that its filter accepts,
within the limits of its place (`places.md`). If the transition's
binding function decides the arc, the arc hands the tokens that the
binding function chooses (`enabling.md` 16).

**`at least`.** With `at least` n, the transition waits until there
are n tokens for the arc. With no `at least`, the arc never prevents
its transition from being enabled. So a reset arc is enabled on an
empty place, and a survey arc needs no token.

**Tokens in use.**

- A survey arc leaves out a token that is in use.
- The transition of an arc that takes all, and that no binding
  function decides, cannot launch while a token that the arc would
  take is in use. The tokens it would take are the oldest tokens that
  its filter accepts, up to its `at most` and the limits of its place.
  A token in use beyond those does not stop it. With no `at most` and
  no limit from its place, the arc would take every token that its
  filter accepts, so any of them in use stops it.
- If such an arc has a filter over all (rule 11), its transition
  cannot launch while any token that the other arcs leave to the arc
  is in use, even a token that the filter would not return.

**`at most`.** With `at most` n, one firing moves at most n tokens
through an arc that takes all, and the rest stay in the place. The
tokens moved are the oldest, unless a binding function decides the arc.

**Limits that are net parameters.** Both limits of an arc that takes
all can be net parameters. Each is read at the parameter's current
value. An `at most` must be 1 or more.

The library refuses an `at least` above the `at most`, and a parameter
whose value is not a number these limits allow. It refuses them at two
times:

- when the net is built;
- when a parameter is set. The parameter then keeps its old value.

The refusal reports every reason.

### 7. A token that a firing takes

A token that a firing takes is out of its place from the firing's first
moment. A firing's first moment is its reservation or, if it was not
reserved, its launch (`firing.md` 5).

- **If the firing lands,** the token is consumed, unless it is passed
  on.
- **If the firing fails,** the token is returned to the position it had
  in its place. It remains in use until every function that was handed
  it has returned.

### 8. A token that a firing reads

A token that a firing reads stays in its place. From the firing's first
moment the firing holds the token and shares it: other firings can read
it too, and none can take it (`enabling.md` 8, 10). This lasts until
the firing ends, or until the firing's function returns if that is
later.

This guarantees that what a firing read is still true when the firing
lands.

### 9. An inhibitor arc

An inhibitor arc declares a count, which is 1 unless declared. Its
transition is enabled only while its place holds fewer than that count
of the tokens that the arc's filter accepts.

- It counts a token that is being read, and a token that its own
  transition would take or read.
- It does not count a token that a firing has taken out of the place.
- It hands nothing to any function, and it holds nothing.

The plain inhibitor arc of the literature, which tests for an empty
place, is an inhibitor arc with a count of 1 and no filter.

At a quantitative place an inhibitor arc counts the amount
(`quantitative-places.md` 34).

### 10. Input arcs that share a place

Input arcs of one transition can share a place. Each arc gets tokens of
its own (`enabling.md` 1). The arcs choose their tokens in this order,
whatever the order in which they are declared:

1. **The arcs of a number that the engine picks for.** The search for a
   binding chooses their tokens.
2. **The arcs that the transition's binding function decides,** if any.
   Its answer chooses their tokens (`enabling.md` 20).
3. **An arc that takes all and that the binding function does not
   decide.** It takes the tokens that its filter accepts, that no
   earlier arc chose and that can leave the place (`places.md` 11), up
   to its `at most`.
4. **A survey arc.** It reads every token that is left and that its own
   filter accepts.

An arc's `at least` counts the tokens that the arc itself gets.

**Refused when the net is built,** for one transition on one place: two
survey arcs; and two arcs that take all, unless the binding function
decides both.

**Drawn:**

- **At the transition:** an arrowhead for an arc that takes or reads,
  and a small circle for an inhibitor arc.
- **At the place:**
  - nothing for an arc of one token;
  - the number wherever a list is declared, even a list of 1, so that a
    number always shows that the transition function gets a list;
  - the count of an inhibitor arc, if it is above 1;
  - a square for all: hollow for a least of 0, and filled for a larger
    least. A least above 1 is written in or beside the square. With an
    `at most`, both limits are written, as `0..5` or `2..<load>`. A net
    parameter is written in angle brackets.
- **Lines at the place, above any number:** an arc that cancels what
  is reserved writes `cancels reserved`, and an arc that the binding
  function decides writes `chosen`. Each is on a line of its own,
  `cancels reserved` first. The filter of rule 12 that asks about no
  key is written as `nothing in flight inside`, on a line after those
  two.
- **The line of the arc:** an arc that takes is a solid line, or a
  dashed line if it has a filter. A read arc or an inhibitor arc with
  no filter is dotted grey.
- **The name:** an arc that takes or reads has its name written at it
  if another arc of its transition takes or reads at the same place. An
  inhibitor arc is not named, and is not counted as such another arc.

## Filters

### 11. Filters

A filter is a function. It is asked about one token and answers yes or
no.

An arc of all that no binding function decides can instead have a
filter over all. No other arc can.

- A filter over all is handed every token that is free to the arc,
  oldest first. It is handed no token that is in use.
- It returns the tokens to use, each once, in any order.
- If it returns a token twice, or a token it was not handed, that is an
  error. The error is treated as a guard that raises (`firing.md` 22).
- If a launch finds no binding, the filter is handed the tokens in use
  as well. The library uses its answer to tell whether the transition
  waits for a token in use (`enabling.md` 8) or is held back by a
  place's limit (`places.md` 13).

### 12. The standard filters

The standard filters do the following:

- compare a key with a fixed value or with a net parameter: equal, not
  equal, less than, at most, greater than, at least;
- ask whether a key is one of a set of values;
- ask whether a key is absent, or present;
- join several filters, so that a token must pass all of them
  (all of).

**Nothing in flight inside.** One standard filter asks about no key.
It accepts a token if none of the nets the token carries, at any depth,
has a firing in flight. A firing that is reserved or between tries is
not counted.

- It can be used only as the filter of an arc. When the net is built,
  the library refuses it at a place that is not declared to hold nets.
- In a join, it is asked last.
- A token it refuses is passed over, like any token that a filter
  refuses.
- It does not hold any net still (`nets-inside-nets.md` 21). So a net
  in which some function is always running can keep the transition
  waiting.

**What the status says.** While this filter has accepted no token and
its transition has no binding, the transition's status says that the
transition waits for work inside a token to end. The status names the
firing in flight in the first token that the filter refused. The status
says this only if all of these are true:

- the arc takes or reads, and needs a token;
- the search for a binding came to this arc, or every part of the
  arc's filter is a standard filter;
- the transition is switched on and may have one more firing
  (`enabling.md` 6).

A net can be made to wait for a net inside in other ways too: through
its own places and arcs, or through a guard on what the net inside
holds.

### 13. A token that lacks a key

A token that lacks a key passes "not equal" and "absent" on that key.
It fails every other standard filter on that key.

### 14. Standard filters refused when the net is built

When the net is built, the library refuses:

- a standard filter on a key that its place does not have;
- a test for equality on a key with a fraction;
- a test of order on a key that is true or false;
- a fixed value, or a parameter's value, of another kind than the key.
  A whole number is accepted for a key with a fraction, unless it is
  too large for a number with a fraction;
- a parameter that the net lacks.

A set or a load that would give a parameter such a value is refused in
the same words.

## Output arcs

### 15. How a transition function's results reach the output arcs

A transition function's results reach the output arcs in one of three
ways:

- **By output arc name.**
- **By type.** Each value goes along the one output arc whose place it
  fits. A value that fits two output arcs is refused: when the net is
  built if the function's type shows it, and otherwise when the firing
  lands.
- **Through a placement function,** which says what goes along which
  output arc, and in what order.

A transition function returns nothing if its transition has no output
arc. It also returns nothing if every output arc of its transition puts
an amount that is fixed or that the binding function gives
(`quantitative-places.md` 40).

**A placement function.**

- It is handed only what the transition function returned. It reads no
  net and changes no net.
- It answers an ordered list of pairs, each an output arc and a token.
  Tokens passed on can be among them. Only a placement function may
  answer such a list. A transition function needs no placement
  function to pass tokens on (rule 18).
- It runs immediately after the transition function, in the thread or
  task where the transition function ran, and it counts as one with
  the transition function:
  - its time counts under the real-time limit and the deadline
    (`time.md` 17);
  - a note that the transition function handed back is kept
    (`firing.md` 12);
  - if it fails, the failure is treated as the transition function's
    own. The firing tries again if it has tries left (`firing.md` 17,
    20, 25).
- Its answer is checked when the firing lands. If the answer cannot be
  placed, the firing fails. No further tries are made, even if some
  remain.

### 16. One new token unless declared otherwise

An output arc carries exactly one new token for each firing, unless it
declares otherwise. In a batch firing, the numbers an output arc
declares are for one time (`firing.md` 33).

### 17. What an output arc can declare

An output arc can declare one of these:

- **An exact count:** a number of 1 or more (the arc weight), or as
  many as a named input arc took.
- **A range:** a least, which is 0 unless given, and a most. The most
  is a number, any, or as many as a named input arc took. At a
  quantitative place, a range is a range of the amount
  (`quantitative-places.md` 36).

### 18. Passing tokens on

An output arc can declare that it passes on the tokens that one named
input arc took. By default it passes on all of them. It can instead
declare:

- a least alone. Its most is then as many as that input arc took;
- a count or a range of its own.

### 19. What can be passed on

A token is passed on only along an output arc or a reach entry that
declares it. Every token passed on is one that its input arc took, and
it is passed on once.

The value of a token passed on is unchanged. The only exception is a
net it carries, which the transition function may have changed through
its reach.

### 20. Ids and positions of tokens passed on

- A token passed on within its net keeps its id.
  - Passed back to the place it came from, it takes its old position.
  - Passed to any other place in its net, it is the newest token there.
- A token passed on through a port into another net takes an id of
  that net.
- Every other token that an output arc carries is new, and has a new
  id.

### 21. Output arcs that share a place

Output arcs of one transition can share a place if each carries
something different. At most one of them carries new tokens, and at
most one passes on the tokens of each input arc.

A firing's tokens arrive arc by arc, in the order in which the output
arcs are declared. The tokens of one arc arrive in the order given.
With a placement function, the tokens arrive in the order of its list
instead. A token passed back to its own place keeps its old position
(rule 20).

### 22. Output arcs refused when the net is built

When the net is built, the library refuses:

- a count or a most below 1;
- a least above a most, if the most is a number or follows an arc that
  takes a number;
- a least or a count above the `at most` of the arc of all that the
  output arc follows. If that `at most` is a net parameter, the library
  checks this again whenever the parameter is set or loaded, and
  refuses a value that breaks it;
- a count together with a range;
- a least with no most, on an arc that does not pass on;
- a name that is not an input arc of the same transition that takes;
- on an arc that passes on: a fixed number above the number its input
  arc takes, or a number that follows another input arc;
- two output arcs of one transition into one place that both carry new
  tokens, or that both pass on the tokens of one input arc.

### 23. A result that the output arcs do not allow

A firing fails as it lands if the transition function's result has any
of these:

- a number of tokens that an output arc does not allow;
- a new token along an arc that passes on;
- a passed-on token along an arc that does not pass on.

When a firing fails in this way, nothing is produced and the tokens it
took are returned.

The failure reports every reason, in this order:

1. a name that is not an output arc;
2. the first fault of each output arc, in the order in which the output
   arcs are declared;
3. what the function did wrongly in the nets it reached: each token it
   moved there that the firing may not pass on, and then the first
   fault of each place reached.

The combined effect of the function's writes is checked against the
capacity and the minimum of a place reached only if nothing else is
wrong.

### 24. Lists and absent values in a result

**A list.** A list that a transition function gives along an output arc
is one token for each element, and no token if the list is empty. At a
place whose tokens are lists, the list can instead be a single token,
even when it is empty. Which it is depends on how each language reads
the value (`in-python.md` 9, `in-rust.md` 7).

**An absent value (`None`).**

- Along an arc that may carry no token, an absent value means no token.
- Along an arc that must carry a token, an absent value is the token,
  if the place's type admits it. If the type does not admit it, the net
  is refused when it is built, or the firing fails.

### 25. What the transition function's type requires of an arc

Where the transition function's type shows how many tokens an arc gets,
the arc must match it:

| The type shows | The arc must be |
| --- | --- |
| one token | an arc of exactly 1 |
| none or one | an arc of 0 to 1 |
| a list of the place's elements | an arc that declares how many |
| tokens passed on | an arc that passes on |
| new tokens | an arc that does not pass on |

How each language's types are read is in `in-python.md` and
`in-rust.md`.

**Drawn:**

- **At the head of the arc:** nothing for one new token. Otherwise the
  number: `3`, `as many as parcels`, `0..1`, `2..12`, `1..any` or
  `0..as many as parcels`.
- **An arc that passes on** writes `passes on parcels` on a line above.
  It leaves the number out if the number is the default: as many as
  the input arc took, or 1 if the input arc takes a fixed 1.
- **The name:** an arc that shares its place with another output arc of
  its transition has its name written at it.
- **A placement function** is a row in its transition's box:
  `placement` and its name, after any guard.
