# Places

These rules cover places that hold tokens. The rules for quantitative
places are in `quantitative-places.md`.

## Capacity and minimum

### 1. Declaring limits

A place can declare a capacity: the largest number of tokens it can
hold, which must be 1 or more. A place can also declare a minimum,
which is 0 unless declared. Both limits are fixed in the place's
definition.

### 2. What the minimum protects

A firing can take a token from a place only if at least the minimum
number of tokens remain there afterwards. The library refuses a write
that would leave fewer tokens than before and fewer than the minimum.

A place can start below its minimum, and a load can leave it below its
minimum. Until the place fills, tokens can leave it only through a
load, or through a write that does not lower its count.

### 3. Limits refused when the net is built

When the net is built, the library refuses:

- a capacity of 0;
- a minimum above the capacity;
- an initial marking above the capacity;
- a limit declared on a subnet place.

A port declares its limits in the net that owns it.

**Drawn:** each declared limit appears under the place's name on a line
of its own, as `capacity 5` and `keeps 2`.

## What a place holds

### 4. The three counts against the capacity

A place counts three things against its capacity and adds them up:

| Count | What it counts |
| --- | --- |
| present | the tokens in the place |
| out | the tokens taken from the place by a firing that is reserved, in flight or between tries |
| coming | the room that such a firing has reserved for its output arcs into the place, or for its reach into a net carried by a token, beyond the tokens it took from the place |

A firing that takes from a place and may also produce into it holds the
larger of the two numbers there, not their sum. For example, a firing
that takes 2 and may produce 3 has 2 out and 1 coming.

A quantitative place counts the same three things as amounts
(`quantitative-places.md` 23).

### 5. Readers and ports

A token that is being read is present and counts once. A port is one
place and is counted once for both nets.

### 6. Room

The room in a place is its capacity minus the three counts of rule 4.
A place can therefore refuse a token even though it looks empty.

### 7. What counts against the minimum

Only the tokens present count against the minimum. Every present token
counts, whether or not a filter would accept it.

**Drawn:** in a drawing of a net that lives, showing its tokens, a place
with a capacity shows a line such as `3 here, 1 out, 1 coming` when
tokens are out or coming. A count of 0 is left out.

## A transition is enabled only if its firing fits

### 8. Room for what a firing puts

The output arcs of a firing into a place with a capacity need room
there. The room needed is the largest number each arc may carry, added
up, minus the number the firing takes from that place. An output arc
declared as "as many as X" counts as the number X takes in this firing.

### 9. The minimum after a firing takes

After a firing has taken its tokens from a place, at least the minimum
must remain there.

An arc that takes all and declares no `at least` is a special case.
From a place that is at or below its minimum, it takes no tokens, and
it does not hold its transition back.

### 10. An arc that takes a number

If too few tokens can leave the place, or the room is too small, an arc
that takes a number holds its transition back (rule 13).

### 11. An arc that takes all

An arc that takes all, and that no binding function decides, takes the
oldest tokens that its filter accepts and that can leave the place.

The arc takes no more than its own `at most` (`arcs.md` 6). It also
takes no more than each of these bounds:

- **Its own place.** The number of tokens present, minus the minimum,
  minus the number that the firing's arcs of a number take there.
- **Another place with a capacity**, when output arcs carry into it a
  number that follows this arc. Start with the room there. Add the
  number that the firing's arcs of a number take from that place.
  Subtract the number that the firing's other output arcs carry there.
  Divide the result by the number of output arcs into that place that
  follow this arc, and round down.
- **A place in a carried net**, when a reach entry names it with a
  number that follows this arc. The room there, plus the smallest
  number that the entry removes there.

An output arc back into the arc's own place adds no bound. The whole
firing must still fit in that place (rule 8). If it does not fit, the
arc is not reduced to fewer tokens: the transition is not enabled.

If the arc declares `at least` n, it holds its transition back until n
tokens can be taken.

Tokens taken by arcs that the transition's binding function decides
count as taken by arcs of a number (`enabling.md` 16).

**Refused when the net is built:** two arcs of one transition that both
take all, neither decided by a binding function, when output arcs into
one place with a capacity follow the numbers of both. It makes no
difference whether those output arcs pass the tokens on or carry as
many. The library refuses this because it could not settle how the two
arcs share the room.

### 12. Reporting what a place's limit left behind

A minimum or a lack of room can limit an arc that takes all to fewer
tokens than its filter accepted and its own `at most` allows. When this
happens, the firing reports it at its first moment (its reservation or,
if it was not reserved, its launch):

- the arc;
- the number of tokens that the place's limit left behind, not counting
  tokens that the arc's own `at most` left;
- the place whose limit applied;
- which limit it was.

An arc that a binding function decides is never limited in this way.

### 13. A transition held back by a limit

A transition that a limit holds back is not enabled, in every sense. It
cannot be fired, its delay does not run, and it does not hold back any
transition of lower priority.

Its enabling degree counts room and the minimum in the same way as it
counts tokens. A refusal to fire it names the place and the limit.

### 14. When room is reserved

The library reserves room and checks the minimum when a firing is
reserved. If the firing is launched without a prior reservation, both
happen at launch.

The room remains reserved until the firing lands or fails. When the
firing lands, any unused room is released immediately.

This guarantees that a firing never has to wait for room to land, that
the tokens of a failed firing can always be returned, and that no place
ever exceeds its capacity.

### 15. Arcs refused when the net is built

When the net is built, the library refuses the following, because no
firing could ever fit:

- an output arc into a place with a capacity, if the arc's most is
  any;
- the output arcs of one transition into a place with a capacity, when
  the largest numbers they may carry add up to more than the capacity.
  The largest number of an arc is its fixed number. For an arc whose
  number follows an input arc X, it is the fixed number that X takes
  or, if X takes all, the `at least` of X;
- the arcs of one transition that take from a place with a capacity,
  when n, plus the larger of the minimum and the number the
  transition's arcs read there, is more than the capacity. Here n is
  the sum of the fixed numbers of those arcs and the `at least` of each
  one that takes all.

An inhibitor arc is not checked. An `at least` that is a net parameter
counts as 0, because the parameter can later be set to a value that
fits.

## Writes from outside a firing

### 16. A write over the capacity

A caller's write that would take a place over its capacity, counted as
in rule 4, is refused as a whole and changes nothing.

### 17. A write below the minimum

A caller's write that would leave fewer tokens present than before, and
fewer than the minimum, is refused as a whole and changes nothing.

### 18. A load

A load restores what was saved, even if that leaves a place below its
minimum. A load never takes a place over its capacity.

### 19. Writing to a net carried by a token

A transition function may write to a net carried by a token it takes
(`nets-inside-nets.md` 11). The capacity and minimum of each place in
the carried net are enforced at different times.

- **Capacity is checked as each write is made.** If a write would
  exceed the place's capacity, taking all earlier writes by the
  function into account, the library refuses the write and the try
  fails. If the firing has tries left, it tries again
  (`nets-inside-nets.md` 15).

- **The minimum is checked when the firing lands.** If the combined
  effect of the function's writes would leave the place with fewer
  tokens than it originally held and fewer than its minimum, the firing
  fails. No further tries are made, even if some remain
  (`firing.md` 25).

## Batch firings

### 20. Limits for a batch firing

For a batch firing (`firing.md` 29), rules 8, 9 and 14 apply to the
whole firing: the numbers its taking arcs and its output arcs carry are
multiplied by its `times`.

When the net is built, rule 15 is applied to a batch transition with
those numbers multiplied by the least of the batch.

A read arc reads once, and is checked as on any other transition.
