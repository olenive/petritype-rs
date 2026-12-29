# Places

These rules are of places of tokens. A quantitative place's own are in
`quantitative-places.md`.

## Capacity and minimum

1. A place may declare a capacity, the most tokens it may hold, 1 or
   more, and a minimum, 0 unless declared. Both are fixed in its
   definition.
2. No firing takes a token from a place unless at least the minimum
   remain, and no write leaves fewer tokens than before and fewer than
   the minimum. A place may start below its minimum, or be left below it
   by a load; until it fills, nothing leaves it except by a load or by a
   write that does not lower its count.
3. Refused when the net is built: a capacity of 0, a minimum above the
   capacity, an initial marking above the capacity, and a limit on a
   subnet place. A port declares its limits in the net that owns it.

Drawn: under the place's name, each on a line of its own where declared,
`capacity 5` and `keeps 2`.

## What a place holds

4. Against its capacity a place holds three counts, added up:

   | Count | What it counts |
   | --- | --- |
   | present | the tokens in the place |
   | out | the tokens a firing reserved, in flight or between tries took from it |
   | coming | the room such a firing reserved for its output arcs into the place, or for its reach into a net a token carries, beyond its own tokens out of it |

   So a firing that takes from a place and may produce into it holds the
   larger of the two there, not the sum: one that takes 2 and may
   produce 3 has 2 out and 1 coming. A quantitative place counts the
   same three as amounts (`quantitative-places.md` 23).
5. A token being read is present and counts once. A port is one place,
   counted once for both nets.
6. The room in a place is its capacity less what it holds, so a place
   may refuse a token while it looks empty.
7. Against its minimum a place counts only the tokens present, every one
   of them, whatever any filter accepts.

Drawn: in a drawing of a living net that shows its tokens, a place with
a capacity where tokens are out or coming has a line
`3 here, 1 out, 1 coming`, any part that is 0 left out.

## A transition is enabled only if its firing fits

8. The output arcs of a firing into a place with a capacity need room
   there for the most that each may carry, added up, less what the
   firing takes from that place, "as many as X" read as what X takes in
   this firing.
9. After everything the firing takes from a place has left, at least the
   minimum must remain there. From a place at or below its minimum, an
   arc that takes all with no `at least` takes none, and does not hold
   its transition back.
10. An arc that takes a number waits while too few tokens may leave its
    place or the room is too small.
11. An arc that takes all, unless a binding function decides it, takes
    the oldest tokens its filter accepts that may leave, no more than
    its own `at most` (`arcs.md` 6) and each of these:
    - the tokens present less the minimum and less what the firing's
      arcs of a number take there;
    - for another place with a capacity into which output arcs carry a
      number that follows it: the room there, plus what the firing's
      arcs of a number take from that place, less what its other output
      arcs carry there, all this divided by how many output arcs follow
      it there, rounded down;
    - for a place of a carried net that a reach entry whose number
      follows it names: the room there plus the least that entry removes
      there.

    An output arc back into its own place sets no bound. With `at least`
    n its transition waits until n can be taken. What the arcs its
    binding function decides take counts as taken by arcs of a number
    (`enabling.md` 16).

    Refused when the net is built, since how the room is shared would
    not be settled: two arcs of one transition that take all, neither
    decided by a binding function, whose numbers output arcs into one
    place with a capacity follow, passing their tokens on or carrying as
    many.
12. Where a minimum or a room holds an arc of all to fewer tokens than
    its filter accepted and its own `at most` allows, the firing tells
    it at its first moment: the arc, how many it left behind for that,
    the place whose limit held it, and which limit. An arc a binding
    function decides is never held so.
13. A transition held back by a limit is not enabled, in every sense: it
    cannot be fired, its delay does not run, and it holds back nothing
    of lower priority. Its enabling degree counts room and the minimum
    as it counts tokens, and a refusal to fire it names the place and
    the limit.
14. Room is reserved, and the minimum judged, at the firing's first
    moment: its reservation, or else its launch. The room is held until
    the firing lands or fails, and what the landing does not use is free
    at once. So landing never waits, a failed firing's tokens always fit
    back, and no place goes over its capacity.
15. Refused when the net is built, since no firing could ever fit:
    - an output arc into a place with a capacity whose most is any;
    - the output arcs of one transition into such a place where the most
      that each may carry, added up, is above the capacity, each most
      being a fixed number, as many as an arc that takes a fixed number,
      or, following an arc that takes all, that arc's `at least`;
    - the arcs of one transition that take from such a place where n,
      the sum of their fixed numbers and of the `at least` of each one
      that takes all, plus the larger of the minimum and what its arcs
      read there, is above the capacity.

    An inhibitor arc is not judged, and an `at least` that is a net
    parameter counts as 0, since it may be set to one that fits.

## Writes from outside a firing

16. A caller's write that would take a place over its capacity, counted
    as rule 4 counts, is refused whole, with nothing changed.
17. A caller's write that would leave fewer tokens present than before,
    and fewer than the minimum, is refused whole, with nothing changed.
18. A load restores what was saved, below a minimum or not, but never
    over a capacity.
19. A transition function's write into a net its token carries that
    would take a place over its capacity, counting its earlier writes,
    is refused as it is made and fails the try, which another may
    follow (`nets-inside-nets.md` 15). Where all its writes into a place
    would leave fewer tokens than before and fewer than the minimum, the
    firing fails as it lands, whatever tries remain (`firing.md` 25).

## Batch firings

20. For a batch firing (`firing.md` 29), rules 8, 9 and 14 judge the
    whole firing: what its arcs that take and its output arcs carry,
    multiplied by its `times`. Rule 15 judges a batch transition with
    those numbers multiplied by its least. A read arc reads once and is
    judged as on any other transition.
