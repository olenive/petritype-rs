# Quantitative places

Built so far: the place itself and the arithmetic of its tolerance. Its
arcs, firings, writes, saving and wire forms are not built: rule 15 says
what happens meanwhile, and what rules 8 to 10 say of them comes true as
they are built.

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
   end. `tolerance` is the place's, none where it declares none; no
   other figure is widened by it.
7. A real place may declare a tolerance: a number above 0 in the place's
   own unit, fixed in its definition and no net parameter. It is less
   than half of the capacity less the minimum, where a capacity is
   declared, so that no number is within it of both limits. None is
   declared by default, and every comparison is then exact. A place of
   whole numbers has none: money, and anything counted, belong there. A
   tolerance is for what is measured.
8. Two numbers whose difference, one subtraction, is no more than the
   tolerance are the same amount, in every comparison made there: a take
   against what is available, a put against the room, a read, a survey's
   `at least`, and a write. An inhibitor enables only where what is
   present is less than its amount by more than the tolerance. The
   numbers a place declares are compared exactly.
9. An amount no more than the tolerance is the same as 0, and so is
   nothing there:
   - added or removed from outside, it is refused, `within_tolerance`,
     told alone, whatever stands at the place;
   - as the fixed amount of an arc, it is refused when the net is built,
     one time's amount on a batch transition;
   - a firing that moves only such amounts, each judged at its own
     place, moves nothing, and is no binding where one that moves 0
     would be none.

   A set says what is there and moves no amount, so one within the
   tolerance of what is present is done.
10. No sum is rounded, but for one that ends at the place's number, and
    a set: within the tolerance of the minimum or the capacity, on
    either side, it lands at that limit. A firing that moves nothing
    there leaves the number as it is. So a firing may be handed 0.1
    where 0.09999999999999998 stood, and the quantity is conserved only
    to within the tolerance for each firing.
11. Where no tolerance is declared and an amount does not fit though it
    is as close to the figure as rounding leaves two numbers, a relative
    1e-09, the reason says so. An inhibitor's never does.

Drawn: `tolerance 0.01`, a line among the place's limits.

12. A level made by hand states what is present, and whatever else it
    needs: a figure left out is as at a place that declares nothing and
    that no firing touches, and `available` and `room` are then worked
    out (rule 6). It is refused unless its figures agree, telling every
    reason. A figure refused for itself judges no other, and a reason
    that follows from one told is left out. One kind of level serves
    both kinds of place, so a hand-made level is not held to what only
    a token place requires: a capacity of 1 or more, and no figure
    below 0. In reals what is present and out may add up to a step more
    than the capacity.
13. Read from outside, a level counts no transition's arcs. A port has
    one level, whichever net asks.
14. An act on tokens at a quantitative place is refused,
    `quantitative_place`, told alone, and changes nothing. What names no
    place passes it by.
15. Until they are built: an arc on a quantitative place is refused when
    the net is built; and a net that holds one is not saved, loaded,
    copied or served by the protocol runner. Each is refused in one
    sentence that names the place, and nothing is left out in silence.
