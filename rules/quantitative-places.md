# Quantitative places

What is not built yet, and what happens meanwhile, is rule 44.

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
   end, and only the figure is so cut: where a step of its reckoning, or
   of a sum of what firings hold (rule 5), passes the range of a real
   number, the same steps are made on halves of the numbers and the
   result doubled, then cut. So no figure is told smaller for a step
   that passed the range, and one whose steps all stay within it is
   unchanged. Only where a place's tolerances allow a difference of the
   size of the range itself may a figure or a landing at an end of the
   range still be off, by no more than that difference, or a comparison
   there answer otherwise than exact arithmetic would.
   `absolute_tolerance` and `relative_tolerance` are the
   place's, none at a place of whole numbers; no other figure is widened
   by them.
7. A real place has two tolerances, fixed in its definition and no net
   parameters. Its absolute tolerance is an amount in the place's own
   unit, 0 unless declared and never below 0. Its relative tolerance is
   a share, one part in a thousand million unless declared, never
   declared smaller, and less than 1. A place of whole numbers has
   neither and is always exact: money, and anything counted, belong
   there. A tolerance is for what is measured.
8. A comparison at a real place allows a difference: the absolute
   tolerance, plus the relative tolerance times the largest number the
   comparison uses, each without its sign. Those numbers are the amount
   asked, what is present, what firings hold there, and the limit
   compared with. Two numbers whose difference, one subtraction, is no
   more than that are the same amount, in every comparison made there: a
   take against what is available, a put against the room, a read, a
   survey's `at least`, and a write. An inhibitor enables only where
   what is present is less than its amount by more than that. The
   difference helps only an amount larger than it: an amount no more
   than the difference allowed, one time's amount on a batch transition,
   is compared exactly. A put at a place its firing also takes from,
   fixed or given, is judged by what it adds beyond that take, one
   time's on a batch transition, and 0 or less always fits. Such a put
   also fits where it is no more than the room that take leaves, the
   room a binding function is told (rule 27), on a batch transition
   the whole of its puts beside the whole of its takes; this second
   comparison is exact, and a put that fits by it alone may add too
   little to change the place's number, which then stays as it stood.
   Any other amount that would leave the place's number as it stood,
   too small for a float beside it, is nothing there (rule 9) while
   that is so. Such a fixed amount, and such an amount a binding
   function gives, does not fit there. Such an amount the transition
   function gives is judged by its arc's limits alone (rule 38), and
   may land with the number as it stood. The numbers a place declares
   are compared exactly. Where a capacity is declared above the minimum,
   the
   difference allowed at those two is less than half of the capacity
   less the minimum, so that no number is the same amount as both
   limits; a place that breaks this is refused as it is declared, with
   the advice to count from another origin.
9. Where the absolute tolerance is above 0, an amount no more than it is
   the same as 0, and so is nothing there. The relative tolerance has no
   part in this.
   - added or removed from outside, it is refused, `within_tolerance`,
     whatever stands at the place: told alone of the place's own limits
     and reads, and with every reason of another kind, that the place is
     no port or that a firing holds the net;
   - as the fixed amount of an arc, it is refused when the net is built,
     one time's amount on a batch transition;
   - a firing that moves only such amounts, each judged at its own
     place, moves nothing, and is no binding where one that moves 0
     would be none.

   A set says what is there and moves no amount, so one that is the same
   amount as what is present (rule 8) is done. Whether a set leaves less
   than was present is compared exactly, so that a place below its
   minimum is not set down a little at a time.
10. No sum is rounded, but for one that ends at the place's number, and
    a set. One that has passed a limit lands at it. One that is the
    same amount as the minimum or the capacity (rule 8) lands at that
    limit only where its firing's put less its take there moved the
    number towards that limit and is more than the difference allowed;
    one that is the same amount as both limits, at a place that stood
    far outside them, lands only at one it has passed. A set lands at a
    limit it is the same amount as. A firing that puts back what it took
    there leaves the number as it stood, unless the place was set
    meanwhile (rule 24). So a firing may be handed 0.1
    where 0.09999999999999998 stood, and the quantity is conserved only
    to within the difference allowed for each firing: amounts are kept
    well above the tolerances.
11. A place that a firing over time takes from or puts into declares an
    absolute tolerance above 0, or its net is refused when built. What
    solves a firing over time uses each place's absolute tolerance as
    its own there, has a relative accuracy of its own, no finer than the
    relative tolerance of any place it moves, and counts a level that is
    the same amount as a limit (rule 8) as at that limit. Not built:
    rule 44.

Drawn: `absolute tolerance 0.01` and `relative tolerance 1e-06`, each a
line among the place's limits where it is other than its default.

12. A level made by hand states what is present, and whatever else it
    needs: a figure left out is as at a place that declares nothing and
    that no firing touches, and `available` and `room` are then worked
    out (rule 6). It is refused unless its figures agree, telling every
    reason. A figure refused for itself judges no other, and a reason
    that follows from one told is left out. One kind of level serves
    both kinds of place, so a hand-made level is not held to what only
    a token place requires: a capacity of 1 or more, and no figure
    below 0. In reals what is present and out may add up to a step more
    than the capacity. Where what is out or coming is the upper end of
    the range, the room may be less than the figures leave, and where
    what is present at a real place is the lower end, more. Minus zero
    is kept as zero.
13. Read from outside, a level counts no transition's arcs. A port has
    one level, whichever net asks.
14. An act on tokens at a quantitative place is refused,
    `quantitative_place`, told alone, and changes nothing. What names no
    place passes it by.
15. From outside, an amount above 0 is added or removed, or the number
    is set, where a token could be put (`from-outside.md` 1). A write is
    done whole or refused whole:
    - `place_full`, an amount more than the room, or a number that, plus
      what is out, plus what is coming, added in that order, passes the
      capacity; that sum is compared before it is cut (rule 6), so one
      past the range never fits;
    - `below_minimum`, what would leave less than before and than the
      minimum;
    - `amount_being_read`, a removal that would leave less than a firing
      reads, and any set while one reads;
    - `within_tolerance` (rule 9), told in place of these three.
16. A set makes what is present the number set. What firings had taken
    stays out beside it and comes back, added, if its firing fails.
17. An amount added or removed is told by an event of its own, with the
    place, the amount and the place's level as the write left it. A set
    is told as what was present removed and the number set added, once
    both are done, each with the level the set left.
18. A save writes the number, exactly, with what was taken before a set
    added. A load restores it as written, below a minimum or not, never
    over the capacity, compared exactly. A save that leaves a number out
    is refused. A duplicate has the number a save writes.
19. No transition function changes an amount in a net it took or reads.
    So a net is refused as it arrives where an arc that takes it reaches
    a quantitative place in it (`nets-inside-nets.md` 19). The function
    reads its levels as it reads its places, and a key worked out from
    the net is worked out again as an amount in it changes.
20. An arc that takes from a quantitative place or puts into one carries
    a fixed amount, its weight, but for an output arc of rule 36 and an
    arc of rule 40: a number of the place's kind, above 0, and no net
    parameter. It declares no limits, since it always moves exactly
    that. It declares nothing of what goes with tokens. One transition
    has at most one arc of each kind (take, read, survey, inhibitor,
    output) at one such place, and an input arc and an output arc of one
    name share it. No number of tokens follows an amount, nor the
    reverse.
21. Refused when the net is built, telling every reason: an arc that
    breaks rule 20, an amount at a place of tokens, one the absolute
    tolerance covers (rule 9), one above the capacity less the minimum,
    compared exactly, one past the range of its place's kind of number
    (rule 1), at any place, since no firing could move it, and a same
    key on such an arc; also a read, or a
    survey's `at least`, above the capacity, and arcs of one transition
    that take, read and survey more there in all than the capacity; and
    an arc that breaks rule 36.
22. A transition is enabled only while its amounts fit: a take is no
    more than `available`, and a put, less the firing's own take there,
    no more than `room` (rule 8). Fixed amounts are judged before a
    designer's function is asked, and a function that names an amount
    that does not fit is not asked. A fixed put at a place where the
    firing takes a named amount (rule 40) is judged with the binding
    function's answer instead, since that take may make its room
    (rule 42).
23. From its first moment a firing's takes are out and room is kept for
    its puts, the most of one left to the transition function, in each
    place the put less its take there, never below 0. So it stays
    through a reservation, a wait between tries and every try, whatever
    changes meanwhile. The enabling degree counts each earlier firing
    so.
24. A landing changes the number once, less the take and then plus the
    put, and not at all where the two are equal. A take made before a
    set is no longer in the number (rule 16): that landing adds the put
    alone, also where the put equals the take. What rounding alone
    would carry past a limit is at the limit; only a place the firing
    took from is lifted to its minimum.
25. A failure leaves the number as it was, but for what was taken before
    a set (rule 16). What the firing took is free at once, also while
    its abandoned function runs on: a function is handed numbers, which
    are copies.
26. Where an amount holds a transition back, its status and the refusal
    to fire it tell the place, the arc, the limit, the amount asked and
    the figure it was compared with. Of several reasons, on tokens or
    amounts, a minimum is told before room, each in the order declared.
    A take that reads forbid beside the minimum is told every reason:
    the minimum, its own transition's read, then the most that other
    firings read.
27. A guard, a priority function, the binding function and the
    transition function may name an input arc on a quantitative place
    that takes, reads or surveys, and the binding function an output arc
    there too; but not the guard of a batch transition (`firing.md` 34).
    They are then handed what it takes, reads, surveys or
    puts, its `at least` and `at most`, 0 and none where it declares
    none, a net parameter as its value, and the level of the place: as
    the transition's own arcs there leave it, its take gone from
    `amount`, its put counted in `coming`, its read counted in
    `reading`. The transition function is handed it as it stood at the
    firing's first moment, for every try. For the binding function an
    amount it gives, or one left to the transition function, has no
    number yet, and the level leaves out one it gives. The other three
    may name an amount the binding function gave, and are handed the
    number.
28. What a firing moves or reads is told when it is reserved, or
    launched, and when it lands or fails: each amount taken, read or put
    with its arc, its place, which of these, and the level as that
    moment left it. What a survey hands is not told. Of an amount left
    to the transition function the most is told until the firing lands,
    and nothing where that is any; then what the function gave.
29. The order in which firings land can change a real number by a step.

Drawn: at the arc's place end the amount, nothing for 1.

30. A read arc carries a fixed amount as rule 20 has it. It enables only
    while at least that much is present, whatever the minimum, and hands
    it. Its firing holds it from its first moment until it ends: no take
    and no write leaves less. It is free as soon as the firing fails.
31. Reads are shared: of several the largest is held, not the sum. A
    take and a read of one transition at one place add up: the take
    leaves the read or the minimum, whichever is larger.
32. A fixed take that fits but for what other firings read waits: its
    transition is enabled with degree 0, waiting for a free token
    (`enabling.md` 8). A fire of it by name is refused,
    `amount_being_read`, naming the firing that reads the most, the
    lowest id of several, at a port one of the port's own net first. A
    named take (rule 40) never waits so: where a read forbids it, its
    transition is not enabled, and a fire of it by name is refused as
    not enabled (rule 42).
33. A survey arc, of all, holds nothing and refuses no write. It hands
    what is present at the firing's first moment less the firing's own
    take and read there. It may declare an `at least`, a number of the
    place's kind, below 0 too, and then enables only while it hands that
    much; with none it never holds its transition back.
34. An inhibitor arc enables only while less than its amount is present
    before the firing: what is read or would be taken counts, what is
    out does not. It hands and holds nothing. Its amount is 1 unless
    declared at a whole place, and always declared at a real one, which
    has no unit. It is not judged against the limits when the net is
    built.
35. A read, a survey or an inhibitor that is not met leaves no binding,
    and so does a take that its own transition's read forbids and the
    minimum does not. No limit is then said to hold the transition back.

Drawn: a read's and an inhibitor's amount as a take's; a survey's square
at the place, hollow, or filled with its `at least` beside it.

36. An output arc may leave its amount to the transition function. It
    then always declares a most, a number, or any where the place has no
    capacity, and may declare a least, 0 unless given. Each number is of
    the place's kind or a net parameter that holds one. The least is 0
    or more and no more than the most; the most is above 0, more than
    the absolute tolerance, and no more than the capacity less the
    minimum; a parameter set or loaded that would break this is refused.
    Beside such an arc a transition declares no placement function.
37. The most counts as the arc's put until the firing lands: room is
    kept for it, as it stands at the firing's first moment, none for
    any. What the function does not use is free as the firing lands.
38. The transition function gives the amount by the arc's name, never by
    type. An arc left out puts nothing: an amount of 0, judged by the
    arc's limits as any other. An amount of another kind, below
    0, or outside the arc's limits fails the firing as it lands,
    whatever tries remain (`arcs.md` 23), and so does one that would
    pass the range where the most is any. The limits are compared as
    rule 8 has it.

    When a firing begins, at the moment it takes its tokens
    (`firing.md` 5), it records the current least and most. These
    limits determine how much room is reserved and whether the amount
    returned by the transition function is valid. Unless the arc has
    the option below, changes to either limit during a firing apply
    only to subsequent firings.

    An output arc may optionally require its limits to be checked again
    when the firing lands. In this case, the amount must satisfy both
    the limits in effect when the firing began and the limits in effect
    when the firing lands. If the amount falls outside either set of
    limits, the firing fails. This option is available only if at least
    one of the limits is defined by a net parameter. Otherwise, building
    the net fails. An arc whose amount a binding function gives (rule
    40) has no such option.
39. A transition may have no transition function where it takes or puts
    an amount, has no output arc of tokens, leaves no amount to the
    transition function (rule 36) and declares no reach. Amounts a
    binding function gives (rule 40) need none. It may take and read
    tokens. Refused
    when the net is built, there being nothing to run: a real-time
    limit, a deadline, tries, a wait between tries, a switch-off when
    failed, a share of a thread, inline or async, a placement function
    and a constant. It may wait for its launch, which then hands no
    value. What its net sets of these says nothing of it, since it has
    no function to fail. Its firing fails only where it is reserved and
    then cancelled (`firing.md` 23).

Drawn: at the place end of an arc of rule 36 its least and its most,
`0..2` or `0..any`. The option of rule 38 is shown on the arc in
drawings and included in the arc's wire representation. The box of a
transition with no transition function names none.

40. An arc that takes or puts may name its amount. Its transition's one
    binding function then gives that amount at each firing
    (`enabling.md` 16 to 23), and arcs of one transition that name one
    amount move the same. The name is that of no input arc or constant
    of the transition and of no net parameter, and not `all`, `any` or
    `firing`. Such an arc may declare an `at least`, 0 unless declared,
    and an `at most`, none unless declared, the least and the most that
    one firing may move through it: each a number of the place's kind or
    a net parameter, read as it stands at the firing's first moment.
41. Refused when the net is built, telling every reason:
    - a named amount no binding function gives, and one at places of two
      kinds;
    - an `at least` below 0; an `at most` of 0 or less, or that the
      absolute tolerance covers; an `at most`, or an `at least` given as
      a number, above the capacity less the minimum;
    - limits of the arcs that share an amount that cannot all be met.

    A parameter set or loaded that would cause one of the last two is
    refused at once. An `at least` that is a net parameter is never
    compared with the capacity less the minimum, as the net is built or
    as the parameter is set.
42. An amount given is judged against every limit and never adjusted.
    Below the `at least` of an arc that moves it, nothing can move.
    Above an `at most`, or past what its place allows, it holds the
    transition back, and the state tells what rule 26 lists, an arc's
    limit before a place's. A take is no more than `available`, and so
    never waits for a read; a put, less a take there that is given too,
    is no more than `room`, each compared as rule 8 has it.
43. A firing of a transition that takes or puts an amount, and that
    would move nothing, is no binding: one that takes no token, whose
    every amount taken or put is nothing at its place (rule 9), and that
    has no output arc of tokens and none of rule 36. A transition that
    only reads or surveys is not judged so.

Drawn: at the place end of an arc of rule 40 the amount's name, and with
an `at least` above 0 or an `at most` both limits, `extent 0..5`,
`extent 2..any`; a net parameter in angle brackets, there and at an arc
of rule 36.

44. Until it is built, no transition may be declared `continuous`, to fire
    a fraction of a time at places of reals.
45. On a batch transition (`firing.md` 29 to 35) every arc of an amount
    moves a fixed one, for one time. A firing of `times` times moves
    that much multiplied by `times`, one multiplication for each arc,
    judged, held, told and landed as one take or one put; a read and an
    inhibitor act once, and a survey hands what every time leaves.
    `times` is the most for which this whole firing fits, compared as
    rule 8 has it, together with what the tokens allow, and no more than
    2^63 - 1. When the net is built, rule 21 is judged with takes and
    puts multiplied by the least of the batch.
46. At a real place that a batch firing both takes from and puts into,
    rounding may let more times fit where fewer do not. What fits is
    then found by halving the range, so `times` may be less than the
    most there, but is at least the least of the batch where that fits.
47. A quantitative place that is a port has one number, for the firings
    of its own net and of the net around alike. An arc of the net around
    acts on it as on a place of its own net, and holds the net inside
    still, one that surveys included and an inhibitor arc not
    (`nets-inside-nets.md` 5).
