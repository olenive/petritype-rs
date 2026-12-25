# Quantitative places

Built so far: the place itself. Its arcs, firings, writes, saving and
wire forms are not built, and rule 10 says what happens meanwhile.

1. A quantitative place, our own name, holds one number in place of
   tokens. The number is whole, a 64-bit signed integer, or real, a
   finite 64-bit float compared by order only. Minus zero is kept as
   zero. The place has no token type, ids, keys or stepping rule, holds
   no net and is no subnet place. It may be a port and in a group.
2. It may declare a capacity and a minimum, numbers of its kind, fixed
   in its definition and never net parameters. The minimum is 0 unless
   declared. Either may be below 0, and the minimum is no more than the
   capacity.
3. Its initial number, 0 unless given, is within its capacity and may be
   below its minimum. So a capacity below 0 needs a number given.
4. A declaration that breaks these is refused, telling every reason.
5. It keeps its number as landed work. What firings hold there is kept
   beside it, per firing, and added up afresh from 0 in the order of the
   firings' ids, at a port those of its own net first and then those of
   the net around.
6. Its level has the figures of a token place's (`enabling.md` 18), each
   a number of its kind, and `reading`, the most that is being read
   there, none where nothing is. `available` is `amount` less the
   minimum, or less `reading` where that is larger; `room` is the
   capacity less `amount`, less `out`, less `coming`, in that order;
   each 0 where that is below 0. `amount`, `minimum` and `capacity` may
   be below 0, no other figure. A figure past the range is handed as its
   end.
7. A level made by hand is refused unless its figures agree. One kind of
   level serves both kinds of place, so a hand-made level is not held to
   what only a token place requires: a capacity of 1 or more, and no
   figure below 0. In reals what is present and out may add up to a
   step more than the capacity.
8. Read from outside, a level counts no transition's arcs. A port has
   one level, whichever net asks.
9. An act on tokens at a quantitative place is refused,
   `quantitative_place`, told alone, and changes nothing. What names no
   place passes it by.
10. Until they are built: an arc on a quantitative place is refused when
    the net is built; and a net that holds one is not saved, loaded,
    copied or served by the protocol runner. Each is refused in one
    sentence that names the place, and nothing is left out in silence.
