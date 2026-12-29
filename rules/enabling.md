# Enabling and choice

## Enabled and firable

### 1. A binding

A binding is a choice of tokens for one firing of a transition. In a
binding:

- each input arc that takes or reads has as many tokens as it needs;
- no token is given to two arcs;
- the filter of each arc accepts the arc's tokens, and the guard
  accepts the binding;
- each inhibitor arc finds fewer tokens than its count.

An arc that the binding function decides has the tokens that the
function answers (rule 16). Two such arcs on one place may be handed
the same candidates (rule 17). The binding still gives each token to
one arc only.

### 2. Enabled

A transition is enabled when all of these are true:

- it is switched on;
- a binding exists;
- its firing fits the limits of its places (`places.md`);
- its auto-concurrency allows one more firing (rule 6).

### 3. The search for a binding

The engine searches for a binding as follows:

- It goes through the arcs of a number that it picks for, in the order
  in which they are declared. Arcs of all and survey arcs choose after
  them, whatever the order declared (`arcs.md` 10).
- For each arc it tries the tokens oldest first. It passes over a token
  for as long as the token is in use.
- It asks a filter about a token only when the search comes to that
  token.
- It goes back to the next token of an earlier arc if a later arc or
  the guard finds nothing, or if a limit that depends on the tokens
  chosen refuses them (`places.md`).
- It takes the first binding it finds.

If the transition has a binding function, the engine searches only the
arcs that the function does not decide. It asks the function at each
choice (rule 20).

**A place that would be left below its minimum.** If the tokens that
the arcs of a number take would leave a place below its minimum, the
engine asks no function at all, not even the filter of an inhibitor
arc. If the transition has a binding function, this applies only when
the arcs of a number that the function does not decide are the only
arcs that take from the place.

### 4. A guard

A guard is a function. It is handed the net parameters it names and the
tokens of the input arcs it names. Each arc hands the guard what it
hands the transition function (`arcs.md` 5, 6). A guard is never handed
the net.

### 5. The standard guards

The standard guard "same key" pairs two input arcs by a key of each. It
accepts two tokens whose keys are equal.

- Each of the two arcs is an arc of one token, and neither declares a
  list. The two arcs may share a place.
- A token that lacks its key, or whose partner is not there, waits. It
  does not hold back the tokens behind it.
- On a batch transition (`firing.md` 29), "same key" pairs two arcs
  that each take a list of 1, or one such arc with a read arc of one
  token.

The standard guard "all of" joins several guards.

### 6. Auto-concurrency

The auto-concurrency of a transition is the largest number of its
firings that may be reserved, in flight or between tries at the same
time. It is a whole number of 1 or more, and it is 1 unless declared.
If it is above 1, no order is promised between those firings.

In the literature, auto-concurrency means that a transition may fire
concurrently with itself. Here it is the bound on how many of its
firings may do so.

### 7. The enabling degree

The enabling degree of a transition is the number of further firings
that its tokens, the limits of its places and its auto-concurrency
allow now. Its priority, its delay and the threads available are not
considered.

The engine counts the degree by repeating the search for a binding.
After each binding it finds, it sets aside the tokens that firing would
take, and it treats the tokens that firing would read as in use to an
arc that takes. Each search takes the first binding it finds, so the
degree can be lower than the largest number of firings that could run
at the same time. A batch firing counts as one.

**If a function fails.** If a guard, filter or binding function fails,
the transition's status marks the failure. The
transition is then enabled only if a binding was found before the
failure, and its degree is the number of firings counted before the
failure.

### 8. Waiting for a token in use

**Enabled with degree 0.** If every binding of a transition needs a
token that is in use, the transition is enabled with degree 0. It waits
for a free token.

There is one exception. If the arc that is short of free tokens is one
that a binding function decides, the transition is not enabled until
the token is free (rule 17).

A quantitative place has the same case. A transition waits in this way
if its fixed take of an amount would fit, except for what other firings
are reading there (`quantitative-places.md` 32).

**When a token is in use.**

| The token is in use to | While |
| --- | --- |
| an arc that takes | a firing that is reserved, in flight or between tries reads the token |
| every arc except an inhibitor arc | a net the token carries has a firing in flight, at any depth |
| an arc that takes | a net the token carries has a firing reserved or between tries, at any depth |

A token that is put back in its place while a function that was handed
it is abandoned is also in use, until that function returns.

The second and third rows of the table have exceptions. They use two
definitions:

- *Every token an arc takes is passed on* if one of these is true:
  - an output arc passes the arc's tokens on and declares nothing else;
  - a reach entry that declares nothing else passes the arc's tokens on
    into the net carried by a token of another arc, and every token
    that the other arc takes is itself passed on.
- *An arc only passes its tokens on* if every token it takes is passed
  on, and the arc declares no reach and cancels nothing that is
  reserved.

The exceptions are:

- **Second row, a firing in flight in a carried net.** The token is not
  in use to an arc that only passes its tokens on, provided that the
  arc's transition has one try and does not wait for its launch.
- **Third row, a firing reserved or between tries in a carried net.**
  The token is not in use to an arc that cancels what is reserved
  (`arcs.md` 3), nor to an arc for which every token it takes is passed
  on.

**What follows.** A token can be moved while a function runs in a net
it carries (`nets-inside-nets.md` 20). The token stays where it is:

- for an arc that consumes it, changes its nets, cancels what is
  reserved in them, or reads it;
- for a transition that waits for its launch, or that has more than
  one try.

A transition that waits for this reason reports the firing in flight
that it waits for.

### 9. Firable

An enabled transition is firable when any delay it declares has passed
and no transition of higher priority holds it back (rule 13).

**Drawn:** in the transition's box, `×3` under the name if the
auto-concurrency is above 1. The guard is one bracketed line, such as
`[parcel.zone = van.zone and fits]`. A designer's guard is shown by its
name.

## Readers and takers

### 10. Readers share, a taker needs the token alone

Any number of firings can read one token at the same time. A firing
that takes a token needs it alone: no other firing may be reading it or
taking it.

### 11. Arcs that take, and tokens in use

An arc that takes passes over a token that is in use, and chooses among
the free tokens as the search does (rule 3).

An arc that takes all waits while a token it would take is in use
(`arcs.md` 6), unless the transition's binding function decides the arc
(rule 17).

## Priority and choice

### 12. Priority

A priority is a finite number, 0 unless declared, or a function. A
priority function is handed what a guard is handed (rule 4). An answer
that is not finite is an error.

A priority function is asked about the binding that a launch would
take. For a transition that waits for a free token, it is asked about
the transition's oldest binding, counting the tokens in use as well.

A transition with no binding has no priority and holds nothing back. A
firing keeps the priority at which it was chosen.

### 13. Higher priority holds lower priority back

A transition that is firable, or that has a firing in flight, holds
back the transitions of lower priority in its own net: they are not
firable.

Within one step, every transition that was firable when the step began
may launch, even after a launch has made a transition of higher
priority firable.

### 14. The selector and the tie-break

When a net chooses what to fire, the library draws up the transitions
on offer in three stages:

1. It starts with the firable transitions. They share one priority
   (rule 13).
2. Of the timed ones, it keeps only those that are due earliest.
   Transitions that are not timed stay on offer beside them.
3. It leaves out every transition that cannot launch now (rule 15).

Because the stages come in this order, a timed transition that is due
earliest and cannot launch now keeps those that are due later off the
offer.

**With a selector.** The selector is handed the names of the
transitions on offer, and the parameters it names. It answers one of
those names. Declining, or answering a name that was not offered, is an
error.

**Without a selector.** The net uses its tie-break, which is one of:

- the first declared (the default);
- the last declared;
- round robin: the first declared after the one that the tie-break
  chose last, wrapping around. A restored net starts the round robin
  afresh.

### 15. A firable transition that cannot launch now

A firable transition cannot launch now if it waits for a token in use
or for a thread (`firing.md` 15). It is not offered to the selector. It
still holds back the transitions of lower priority.

**Drawn:** `priority 5` in the transition's box, or `priority urgency`
for a function of that name, if the priority is not 0. One line under
the net shows how it chooses: `selector: prefer_urgent`,
`ties: last declared` or `ties: round robin`. Nothing is drawn for the
default.

## The binding function

### 16. What a binding function does

A transition can have a binding function. The function says what a
firing takes, before the firing starts and within the limits that the
arcs declare.

- It decides each input arc that takes (an arc of a number or an arc of
  all) for which it asks for candidates.
- It gives each amount that an arc of its transition names
  (`quantitative-places.md` 40).

The engine's search picks the tokens of every other arc. An arc of all
that the function does not decide takes after the function has answered
(`places.md` 11).

### 17. Candidates

The candidates of an arc are the free tokens that its filter accepts
and that no arc the engine picks for has chosen, oldest first. These
tokens are not candidates:

- a token in use;
- a token set aside for an earlier firing, when the enabling degree is
  counted (rule 7);
- on an arc that reaches, a token whose net lacks the room
  (`nets-inside-nets.md` 18).

**Two arcs on one place.** Two arcs that the function decides on one
place may be handed the same token. Each arc is handed every token that
is free to it and that its own filter and reach accept.

**No waiting for a token in use.** An arc that the function decides
never waits for a token in use. If an arc of a number has fewer
candidates than its number, the function is not asked, and that choice
has no binding. This holds even if the tokens in use would make up the
number.

### 18. What the binding function is handed

The function is handed:

- for the arcs that the engine picks for, what a guard is handed
  (rule 4);
- for each arc it decides: the arc's candidates, the level of the arc's
  place, and the arc's `at least` and `at most`. An undeclared
  `at least` is handed as 0, and an undeclared `at most` as none. A
  limit that is a net parameter is handed as its current value;
- for each survey arc it names: the tokens the survey arc reads of
  those that the engine's picks leave. If these are fewer than the
  survey arc's `at least`, that choice has no binding;
- for each output arc it names: the level of the arc's place;
- for each arc it names at a quantitative place: the arc's amount, its
  limits and the level of its place (`quantitative-places.md` 27);
- the parameters it names.

**A level.** A level describes a place as the engine's picks for this
firing leave it. Its figures are whole numbers of tokens, and none is
below 0 (`places.md` 4).

| Figure | What it is |
| --- | --- |
| `amount` | the tokens present, minus those that the engine's arcs take for this firing. A token that the engine picks for a read is still counted |
| `out` | the tokens that firings reserved, in flight or between tries have taken. The tokens that the engine picked for this firing are not among them |
| `coming` | the room coming. It includes the room that the transition's own output arcs of a fixed number reserve there. A fixed number is a number, or as many as an arc of a number takes. It is 0 at a place without a capacity |
| `minimum` | the place's minimum |
| `available` | the tokens present above the minimum |
| `capacity` | the place's capacity, or none if it declares no capacity |
| `room` | the capacity minus `amount`, `out` and `coming`, or none if the place declares no capacity |
| `reading` | none. At a quantitative place it is the most being read there (`quantitative-places.md` 6) |
| `absolute_tolerance`, `relative_tolerance` | none. At a real quantitative place they are the place's tolerances (`quantitative-places.md` 7) |

So the function can send to a place as many tokens as `room`, plus as
many as it takes from that place itself.

When the enabling degree is counted, each earlier firing in the count
has its tokens in `out` and its room in `coming`.

### 19. What the binding function answers

The function gives one answer. The answer says which tokens each arc it
decides takes, chosen from the candidates it was handed for that arc,
and each amount it gives. Or the answer says that nothing can move.

The engine checks the answer as it stands. It never cuts an answer
down.

| The answer | What happens |
| --- | --- |
| gives an arc fewer tokens, or a smaller amount, than its `at least` | that choice has no binding |
| gives an arc more than its `at most` | the transition is held back by that limit. The net's state reports the limit with the arc |
| goes past a place's minimum or room | the transition is held back by that limit (`places.md` 13) |
| is wrong in one of the ways listed below | an error, treated as a guard that raises (`firing.md` 22) |

An answer is wrong if it does any of these:

- leaves out an arc that the function decides, or names an arc that it
  does not decide;
- gives a token that the function was not handed for that arc;
- gives one token twice, or to two arcs;
- gives an arc of a number more or fewer tokens than that number;
- leaves out an amount;
- gives an amount below 0, or one that is not a number of the kind its
  places hold.

If an arc of all that the function decides has fewer candidates than
its `at least`, the function is not asked, and that choice has no
binding.

The transition function is handed the tokens of each arc oldest first.

### 20. The order of a choice with a binding function

Once the engine has chosen the tokens of its own arcs, the following
happen in this order:

1. The binding function is asked.
2. Each arc of all that the function does not decide takes what fits.
3. Each survey arc reads what is left.
4. The firing is checked against the limits of its arcs and of its
   places.
5. The parts of the guard that name an arc the engine does not pick
   for, or that depend on an amount the function gives, are asked.

If any of these refuses, the search goes on to the engine's next
choice. It tries every choice in order.

The function is asked once for each set of inputs. If a later choice
hands it the same inputs, its earlier answer is used again. The count
of the enabling degree asks it again for each further firing. A
priority function is handed the binding with the function's answer in
it.

### 21. Binding functions refused when the net is built

When the net is built, the library refuses a binding function that:

- is on a batch transition (`firing.md` 34);
- asks for candidates of anything other than an input arc that takes;
- asks for an arc that takes all in any way other than as candidates;
- asks for an inhibitor arc;
- asks for a name that is neither an arc of its transition nor a
  parameter of its net;
- asks for a name shared by an output arc and a parameter, or by an
  input arc and an output arc into another place;
- decides an arc with a filter over all, an arc that "same key" pairs,
  or an arc of all whose number a reach entry follows;
- asks for a survey arc on a place from which any of these takes: an
  arc of all of its transition, an arc the function decides, or an
  amount the function gives;
- asks for an amount that it gives itself;
- asks for candidates at a quantitative place.

### 22. The standard binding functions for arcs of all

Three standard binding functions decide arcs of all only. They choose
among the candidates oldest first, and give each token to one arc.

**What fits an arc.** The number of tokens that fits an arc is what its
`at most` and `places.md` 11 allow it, beside what the other arcs take.
For this, the other arcs count as follows:

- an arc that the function decides, and to which it has given no tokens
  yet, counts at its least;
- an arc of all that the function leaves to the default counts at its
  `at least`.

If an arc cannot have its least, the function answers that nothing can
move.

**The three functions.**

- **"As much as fits"** decides one arc, and gives it the most that
  fits. Alternatively it gives the one amount that the arcs of its
  transition name: the largest amount that fits at every such arc,
  within their limits. Whether that amount is no less than an
  `at least` is checked with the tolerances of the place that bounds
  the amount. If two places bound it equally, the first is used. The
  answer is then checked like any other answer (rule 19).
- **"Declaration order"** gives each arc in turn as much as fits. It
  leaves each later arc its least of the room and of the candidates
  that the arcs share.
- **"Even shares"** gives each arc its least. It then gives one more
  token in turn to each arc that can take more, until none can.

"Declaration order" and "even shares" decide the arcs of all that they
name. If they name none, they decide every arc of all of their
transition. In both cases they take the arcs in the order in which the
transition declares them, whatever the order in which they are named.

None of the three functions has limits of its own.

**Refused when the net is built:**

- any of the three that names, as an arc, something that is not an
  input arc of its transition that takes all;
- any of the three that names no arc, on a transition that has no arc
  that takes all;
- "declaration order" or "even shares" on a transition with a named
  amount;
- "as much as fits" for an amount, if the transition has another named
  amount beside it;
- "as much as fits" for an amount that nothing bounds: no arc takes
  it, no arc declares an `at most` for it, and no arc puts it into a
  place with a capacity.

### 23. The standard binding function "cut to limits"

"Cut to limits" wraps a designer's binding function. It asks that
function once, and then:

1. The whole answer is checked for the errors of rule 19. An error in a
   part of the answer that would be cut away is still an error.
2. For each arc, the answer is cut down to the arc's `at most`. The
   first tokens of the answer are kept, in the order in which the
   function gave them.
3. An amount is cut down to the smallest `at most` of the arcs that
   share it.

An arc that is given fewer than its `at least` is still no binding
(rule 19).

**Drawn:** a row in the transition's box, above the guard: `binding`
and the function. Examples:

- `binding heaviest_two` for a designer's function of that name;
- `binding heaviest_two cut to limits`;
- `binding declaration order`;
- `binding even shares`;
- `binding parcels as much as fits`, with the name of the arc or of the
  amount.

Each arc that the function decides has `chosen` written at it
(`arcs.md` 10).
