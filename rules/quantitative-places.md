# Quantitative places

These rules cover places that hold a number instead of tokens. Rule 44
says what is not built yet, and what happens until it is.

## The place

### 1. What a quantitative place is

A quantitative place holds one number in place of tokens. The name is
Petritype's own.

- The number is either whole or real. A whole number is a 64-bit signed
  integer. A real number is a finite 64-bit float, and is compared by
  order only.
- Minus zero is kept as zero.
- The place has no token type, no ids, no keys and no stepping rule. It
  holds no net and is not a subnet place.
- It can be a port, and it can be in a group.

### 2. Capacity and minimum

A quantitative place can declare a capacity and a minimum. Both are
numbers of the place's kind. Both are fixed in the place's definition,
and neither is ever a net parameter.

- The minimum is 0 unless declared.
- Either limit can be below 0.
- The minimum must be no more than the capacity.

### 3. The initial number

The place's initial number is 0 unless one is given. It must be within
the capacity. It may be below the minimum.

So a place with a capacity below 0 must be given an initial number.

### 4. A declaration that breaks these rules

The library refuses a declaration of a quantitative place that breaks
these rules, and reports every reason.

## The number and the level

### 5. The number, and what firings hold

A quantitative place keeps its number as landed work has left it.

What firings hold at the place is kept beside the number, for each
firing separately. Whenever a total of what firings hold is needed, it
is added up afresh from 0, in the order of the firings' ids. At a port,
the firings of the port's own net are added first, and then those of
the net around.

So an amount is not subtracted from the place's number at the moment a
firing takes it. It is kept beside the number, as out. The level's
`amount` (rule 6) is what is present, without what is out. Rules 16,
18, 24 and 25 say what a set, a save, a landing and a failure do with
the number and with what is out.

### 6. The level of a quantitative place

The level of a quantitative place has the same figures as the level of
a place of tokens (`enabling.md` 18). Each figure is a number of the
place's kind.

| Figure | What it is at a quantitative place |
| --- | --- |
| `amount` | what is present at the place. What firings have taken and not yet landed is not in it: that is `out` |
| `reading` | the most that is being read there, or none if nothing is being read |
| `available` | `amount` minus the minimum, or `amount` minus `reading` if `reading` is the larger of the two. It is 0 if that is below 0 |
| `room` | the capacity minus `amount`, minus `out`, minus `coming`, subtracted in that order. It is 0 if that is below 0 |
| `absolute_tolerance`, `relative_tolerance` | the place's tolerances (rule 7), or none at a place of whole numbers. They widen no other figure |

Only `amount`, `minimum` and `capacity` can be below 0.

**A figure past the range of a number.** A figure that is past the
range of the place's kind of number is handed as the end of the range.
Only the final figure is cut in this way.

An intermediate result can pass the range of a real number, either
while a figure is worked out or while what firings hold is added up
(rule 5). The library then makes the same calculation on halves of the
numbers, doubles the result, and cuts it only then. This guarantees
that:

- no figure is reported smaller because an intermediate result passed
  the range;
- a figure whose intermediate results all stay within the range is
  unchanged.

There is one exception. If a place's tolerances allow a difference as
large as the range itself, a figure or a landing at an end of the range
can still be off by up to that difference, and a comparison there can
give a different answer from exact arithmetic.

## Tolerances at a real place

### 7. The two tolerances

A real place has two tolerances. Both are fixed in the place's
definition, and neither is a net parameter.

- **The absolute tolerance** is an amount in the place's own unit. It
  is 0 unless declared, and is never below 0.
- **The relative tolerance** is a share. It is one part in a thousand
  million unless declared. It is never declared smaller than that, and
  it is less than 1.

A place of whole numbers has no tolerance and is always exact. Money,
and anything that is counted, belongs in a place of whole numbers. A
tolerance is for something that is measured.

### 8. Comparing amounts at a real place

**The difference allowed.** A comparison at a real place allows a
difference. The difference allowed is the absolute tolerance, plus the
relative tolerance multiplied by the largest of the numbers that the
comparison uses, each taken without its sign. The numbers that a
comparison uses are:

- the amount asked;
- what is present;
- what firings hold there;
- the limit compared with.

**The same amount.** Two numbers are the same amount if their
difference, worked out by one subtraction, is no more than the
difference allowed. This holds in every comparison made at the place:

- a take against what is available;
- a put against the room;
- a read;
- a survey's `at least`;
- a write.

An inhibitor arc works the other way round. It enables its transition
only if what is present is less than its amount by more than the
difference allowed.

**A small amount is compared exactly.** The difference allowed helps
only an amount that is larger than the difference itself. An amount
that is no more than the difference allowed is compared exactly. On a
batch transition, the amount of one time is the one that counts here. A
set moves no amount, and is helped whatever its size (rule 9).

**A put at a place that the firing also takes from.** Such a put,
whether fixed or given, fits if either of these comparisons passes:

1. **By what it adds.** The put is checked by what it adds beyond the
   firing's take at that place. On a batch transition, this is what one
   time adds. A put that adds 0 or less always fits.
2. **By the room that the take leaves.** The put fits if it is no more
   than the room that the take leaves. This is the room that a binding
   function is told (rule 27). On a batch transition, the whole of the
   firing's puts is compared beside the whole of its takes. This
   comparison is exact. A put that fits by this comparison alone may
   add too little to change the place's number, and the number then
   stays as it stood.

**An amount too small to change the number.** Apart from such a put,
an amount can be so small, beside the place's number, that adding or
removing it would leave the number as it stood. While that is so, the
amount is nothing at that place (rule 9).

- A fixed amount of this kind does not fit at the place. Neither does
  such an amount that a binding function gives.
- Such an amount that the transition function gives is checked against
  its arc's limits only (rule 38). It can land and leave the number as
  it stood.

**The place's own declaration.** The numbers that a place declares are
compared exactly.

If a capacity is declared above the minimum, the difference allowed at
those two limits must be less than half the gap between them: less than
(capacity − minimum) / 2. This guarantees that no number is the same
amount as both limits. A place that breaks this is refused when it is
declared, and the refusal advises counting from another origin.

### 9. An amount that is nothing

If a place's absolute tolerance is above 0, an amount that is no more
than the absolute tolerance is the same as 0 at that place. It is
nothing there. The relative tolerance plays no part in this.

- **Added or removed from outside.** The write is refused with
  `within_tolerance`, whatever the place holds. `within_tolerance` is
  reported in place of any reason about the place's own limits and
  reads (rule 15). It is reported together with every reason of another
  kind: that the place is not a port, or that a firing holds the net.
- **As the fixed amount of an arc.** The arc is refused when the net is
  built. On a batch transition, the amount of one time is the one
  checked. This applies to the amount of a take, a put, a read and an
  inhibitor arc. It does not apply to the `at least` of a survey arc.
- **In a firing.** A firing that moves only such amounts, each checked
  at its own place, moves nothing. It is not a binding wherever a
  firing that moves 0 would not be one (rule 43).

**A set.** A set says what is at the place and moves no amount. So a
set to a number that is the same amount as what is present (rule 8) is
not refused with `within_tolerance`. The other checks of rule 15 still
apply to it.

Whether a set leaves less than was present is compared exactly. This
prevents a place that is below its minimum from being set down a little
at a time.

### 10. Rounding at a limit

The library rounds no sum, with two exceptions: a sum that ends at the
place's number, and a set.

**A sum that ends at the place's number.**

- A sum that has passed a limit lands at that limit.
- A sum that is the same amount as the minimum or the capacity (rule 8)
  lands at that limit only if both of these are true: the firing's put
  minus its take at the place moved the number towards that limit, and
  that movement is more than the difference allowed.
- A sum can be the same amount as both limits, at a place whose number
  stood far outside them. Such a sum lands at a limit only if it has
  passed that limit.

**A set.** A set lands at a limit if it is the same amount as that
limit.

**Putting back what was taken.** A firing that puts back what it took
at a place leaves the number as it stood, unless the place was set
meanwhile (rule 24).

**What this means for a designer.** A firing may be handed 0.1 where
0.09999999999999998 stood. The quantity is conserved only to within the
difference allowed for each firing. So the amounts that a net moves
should be kept well above its tolerances.

### 11. Firing over time

Firing over time is not built yet (rule 44). These rules will apply to
it.

A place that a firing over time takes from or puts into must declare an
absolute tolerance above 0. Otherwise its net is refused when it is
built.

The solver of a firing over time:

- uses each place's absolute tolerance as its own tolerance at that
  place;
- has a relative accuracy of its own, which is no finer than the
  relative tolerance of any place it moves;
- treats a level that is the same amount as a limit (rule 8) as being
  at that limit.

**Drawn:** `absolute tolerance 0.01` and `relative tolerance 1e-06`,
each on a line among the place's limits, if it differs from its
default.

## Reading and writing from outside

### 12. A level made by hand

A program can make a level by hand.

- The level states what is present, and any other figure it needs.
- A figure that is left out has the value it would have at a place that
  declares nothing and that no firing touches. `available` and `room`
  are then worked out as in rule 6.
- The library refuses the level unless its figures agree, and reports
  every reason. A figure that is refused for a fault of its own is not
  used to check any other figure, and a reason that only follows from
  one already reported is left out.

One kind of level serves both kinds of place. So a level made by hand
is not held to what only a place of tokens requires: a capacity of 1 or
more, and no figure below 0.

Three things are allowed:

- In reals, what is present and what is out may add up to the next
  float above the capacity.
- If what is out or coming is the upper end of the range, the room may
  be less than the figures leave.
- If what is present at a real place is the lower end of the range, the
  room may be more than the figures leave.

Minus zero is kept as zero.

### 13. A level read from outside

A level that is read from outside counts the arcs of no transition. A
port has one level, whichever net asks for it.

### 14. Operations on tokens are refused

An operation on tokens at a quantitative place is refused with
`quantitative_place`. That reason is reported alone, and nothing
changes. An operation that names no place passes over quantitative
places.

### 15. Adding, removing and setting an amount

From outside, a caller can add or remove an amount above 0, or set the
number, wherever a token could be put (`from-outside.md` 1). A write is
made as a whole or refused as a whole. It is refused for these reasons:

| Reason | When |
| --- | --- |
| `place_full` | an added amount is more than the room; or a number set, plus what is out, plus what is coming, added in that order, passes the capacity. That sum is compared before it is cut (rule 6), so a sum past the range never fits |
| `below_minimum` | the write would leave less than before and less than the minimum |
| `amount_being_read` | a removal would leave less than a firing reads; or the write is a set while a firing reads there |
| `within_tolerance` | the amount is nothing at the place (rule 9). This is reported in place of the other three |

### 16. A set

After a set, what is present is the number that was set. What firings
had taken before the set stays out, beside the new number. If such a
firing fails, what it took comes back and is added to the number.

### 17. Events for writes

An add and a remove are each reported by an event of their own, with
the place, the amount and the level of the place as the write left it.

A set is reported as two events, once both changes are made: what was
present, removed; and the number set, added. Each carries the level
that the set left.

### 18. Saving and loading the number

- A save writes the place's number exactly. It adds what firings took
  before a set (rule 16).
- A load restores the number as written, even if it is below the
  minimum. It never restores a number over the capacity. This is
  compared exactly.
- A saved form that leaves out the number of a quantitative place is
  refused.
- A duplicate has the number that a save would write.

## Nets carried by tokens

### 19. Amounts in a carried net

A transition function cannot change an amount in a net carried by a
token that it took or reads.

- So a net is refused as it arrives at a place, if an arc that takes
  from that place reaches a quantitative place in the net
  (`nets-inside-nets.md` 19).
- The function can read the levels of a carried net, as it reads the
  net's places.
- A key that is worked out from a carried net is worked out again when
  an amount in that net changes.

## Arcs that move a fixed amount

### 20. An arc that moves a fixed amount

An arc that takes from a quantitative place, or puts into one, carries
a fixed amount. That amount is the arc's weight. Two kinds of arc are
exceptions: an output arc that leaves its amount to the transition
function (rule 36), and an arc that names its amount (rule 40).

- The fixed amount is a number of the place's kind, above 0. It is
  never a net parameter.
- The arc declares no limits, because it always moves exactly its
  amount.
- The arc declares nothing that belongs to tokens.
- One transition has at most one arc of each kind at one quantitative
  place. The kinds are take, read, survey, inhibitor and output. An
  input arc and an output arc with the same name can share the place.
- A number of tokens cannot follow an amount, and an amount cannot
  follow a number of tokens.

### 21. Arcs of amounts refused when the net is built

When the net is built, the library refuses the following, and reports
every reason:

- an arc that breaks rule 20;
- an amount on an arc at a place of tokens;
- an amount that the absolute tolerance covers (rule 9);
- a take or a put above the capacity minus the minimum, compared
  exactly;
- an amount past the range of its place's kind of number (rule 1). This
  is refused at any place, whatever its limits, because no firing could
  move it;
- the standard guard "same key" on an arc of an amount;
- a read above the capacity, or a survey's `at least` above the
  capacity. The minimum plays no part in this;
- arcs of one transition that together take, read and survey more at
  one place than its capacity;
- an arc that breaks rule 36.

### 22. A transition is enabled only while its amounts fit

A transition is enabled only while its amounts fit:

- a take must be no more than `available`;
- a put, minus the firing's own take at that place, must be no more
  than `room`.

Both are compared as in rule 8.

Fixed amounts are checked before any designer's function is asked. A
function that names an amount that does not fit is not asked.

There is one exception. A fixed put at a place from which the firing
takes a named amount (rule 40) is checked together with the binding
function's answer, because that take may make the room for the put
(rule 42).

### 23. What a firing holds from its first moment

From a firing's first moment, its takes are out, and room is kept for
its puts.

- For a put that is left to the transition function, room is kept for
  its most (rule 37).
- In each place, the room kept is the put minus the firing's take
  there. It is never below 0.

This stays the same through a reservation, a wait between tries and
every try, whatever changes meanwhile.

When the enabling degree is counted, each earlier firing in the count
is treated in the same way.

### 24. Landing

A landing changes a place's number once. It subtracts the take and then
adds the put. If the take and the put are equal, it does not change the
number at all.

**After a set.** A take made before a set is no longer in the number
(rule 16). The landing of that firing therefore adds the put alone.
This holds even if the put equals the take.

**Rounding at a limit.** If rounding alone would carry the number past
a limit, the number lands at the limit. Only a place that the firing
took from is raised to its minimum in this way.

### 25. Failure

A failed firing leaves the number as it was. The exception is an amount
taken before a set, which comes back and is added (rule 16).

What the firing took is free at once. This holds even while its
abandoned function is still running, because a function is handed
numbers, and numbers are copies.

### 26. What is reported when an amount holds a transition back

When an amount holds a transition back, the transition's status and the
refusal to fire it report:

- the place;
- the arc;
- the limit;
- the amount asked;
- the figure that the amount was compared with.

If there are several reasons, about tokens or about amounts, a reason
about a minimum is reported before a reason about room. Within each
kind, reasons come in the order in which the arcs are declared.

If reads forbid a take as well as the minimum, every reason is
reported, in this order: the minimum; the read of the transition's own
arc; the most that other firings read.

### 27. What the functions are handed

**Which arcs a function may name.**

- A guard, a priority function, the binding function and the
  transition function may name an input arc on a quantitative place
  that takes, reads or surveys.
- The binding function may also name an output arc there.
- The guard of a batch transition may name no arc of an amount
  (`firing.md` 34).

**What the function is handed for an arc it names.**

- The amount that the arc takes, reads, surveys or puts.
- The arc's `at least` and `at most`. An undeclared `at least` is
  handed as 0, and an undeclared `at most` as none. A limit that is a
  net parameter is handed as its value.
- The level of the arc's place.

**The level.** The level is the one that the transition's own arcs
leave at the place: its take is gone from `amount`, its put is counted
in `coming`, and its read is counted in `reading`. The transition
function is handed the level as it stood at the firing's first moment,
on every try.

**Amounts that have no number yet.** When the binding function is
asked, an amount that it gives itself has no number yet. Neither has an
amount that is left to the transition function. The level that the
binding function is handed leaves out an amount that it gives.

**A named amount.** A guard, a priority function and the transition
function may name an amount that the binding function gave. They are
handed the number. `in-rust.md` 28 says how a Rust transition function
asks for it.

### 28. What a firing reports about amounts

What a firing moves or reads is reported when the firing is reserved or
launched, and again when it lands or fails. Each amount taken, read or
put is reported with:

- its arc;
- its place;
- whether it was taken, read or put;
- the level of the place as that moment left it.

What a survey arc hands is not reported.

For an amount that is left to the transition function, the most is
reported until the firing lands. Nothing is reported if the most is
any. When the firing lands, what the function gave is reported.

### 29. The order of landing and real numbers

The order in which firings land can change a real number by the
smallest difference that a float can show at that size. For example,
one order gives 0.6 and the other gives 0.6000000000000001.

**Drawn:** the amount at the place end of the arc. Nothing is drawn for
an amount of 1.

## Arcs that read, survey and inhibit

### 30. A read arc

A read arc at a quantitative place carries a fixed amount, as rule 20
describes.

- It enables its transition only while at least that amount is present.
  The minimum plays no part.
- It hands that amount to the functions.
- Its firing holds the amount from the firing's first moment until the
  firing ends. No take and no write may leave less than that amount at
  the place.
- The amount is free as soon as the firing fails.

### 31. Reads are shared

If several firings read at one place, the largest of their reads is
held, not the sum.

A take and a read of one transition at one place add up. The take must
leave at the place the read or the minimum, whichever is larger.

### 32. A take that waits for a read

**A fixed take.** If a fixed take would fit except for what other
firings are reading, its transition waits. The transition is enabled
with degree 0, as a transition that waits for a free token is
(`enabling.md` 8).

A fire of that transition by name is refused with `amount_being_read`.
The refusal names the firing that reads the most. If several firings
read that much, it names the one with the lowest id. At a port, a
firing of the port's own net is named first.

**A named take.** A take of a named amount (rule 40) never waits in
this way. If a read forbids it, its transition is not enabled, and a
fire of the transition by name is refused as not enabled (rule 42).

### 33. A survey arc

A survey arc at a quantitative place is an arc of all. It holds
nothing, and it causes no write to be refused.

- It hands the amount that is present at the firing's first moment,
  minus the firing's own take and read at that place.
- It can declare an `at least`: a number of the place's kind, which may
  be below 0. Its transition is then enabled only while the arc hands
  at least that much.
- With no `at least`, it never holds its transition back.

### 34. An inhibitor arc

An inhibitor arc at a quantitative place enables its transition only
while less than its amount is present before the firing.

- An amount that is being read, or that the firing would take, counts
  as present. An amount that is out does not count.
- The arc hands nothing and holds nothing.
- At a place of whole numbers, its amount is 1 unless declared. At a
  real place, the amount must always be declared, because a real place
  has no unit.
- When the net is built, its amount is not checked against the capacity
  and the minimum.

### 35. An arc that is not met leaves no binding

There is no binding in these cases:

- a read, a survey's `at least` or an inhibitor arc is not met;
- a take is forbidden by the read of its own transition, and not by the
  minimum.

In these cases no limit is reported as holding the transition back.

**Drawn:** the amount of a read arc and of an inhibitor arc is drawn as
a take's amount is. A survey arc has a square at the place: hollow, or
filled with its `at least` beside it.

## An amount left to the transition function

### 36. An output arc that leaves its amount to the transition function

An output arc can leave its amount to the transition function.

- Such an arc always declares a most. The most is a number, or `any` if
  the place has no capacity.
- It can declare a least, which is 0 unless given.
- Each limit is a number of the place's kind, or a net parameter that
  holds such a number.

The limits must meet these conditions:

- the least is 0 or more, and no more than the most;
- the most is above 0, is more than the absolute tolerance, and is no
  more than the capacity minus the minimum.

A set or a load of a parameter that would break these conditions is
refused.

A transition with such an arc declares no placement function.

### 37. Room for the most

Until the firing lands, the arc's most counts as its put. Room is kept
for the most as it stood at the firing's first moment. No room is kept
if the most is any.

The room that the function does not use is free as soon as the firing
lands.

### 38. The amount that the transition function gives

The transition function gives the amount by the arc's name, never by
type.

- **An arc left out of the result puts nothing.** This counts as an
  amount of 0, which is checked against the arc's limits like any other
  amount. So leaving out an arc whose least is above 0 fails the
  firing.
- **An amount that is not allowed fails the firing as it lands.** This
  is an amount of another kind than the place's, an amount below 0, or
  an amount outside the arc's limits. If the most is any, it is also an
  amount that would take the number past the range. No further tries
  are made, even if some remain (`arcs.md` 23).
- The limits are compared as in rule 8.

**The limits are recorded when the firing begins.** When a firing
begins, at the moment it takes its tokens (`firing.md` 5), it records
the current least and most. These limits determine how much room is
reserved and whether the amount returned by the transition function is
valid. Unless the arc has the option below, changes to either limit
during a firing apply only to subsequent firings.

**The option to check the limits again when the firing lands.** An
output arc may optionally require its limits to be checked again when
the firing lands. In this case, the amount must satisfy both the limits
in effect when the firing began and the limits in effect when the
firing lands. If the amount falls outside either set of limits, the
firing fails.

This option is available only if at least one of the limits is defined
by a net parameter. Otherwise, building the net fails. An arc whose
amount a binding function gives (rule 40) has no such option.

### 39. A transition with no transition function

A transition can have no transition function if all of these are true:

- it takes or puts an amount;
- it has no output arc of tokens;
- it leaves no amount to the transition function (rule 36);
- it declares no reach.

Amounts that a binding function gives (rule 40) need no transition
function. A transition with no transition function can take and read
tokens.

**Refused when the net is built,** because there is nothing to run:

- a real-time limit;
- a deadline;
- tries;
- a wait between tries;
- a switch-off when failed;
- a share of a thread;
- inline or async;
- a placement function;
- a constant.

What the net sets for these settings does not apply to such a
transition, because it has no function that could fail.

The transition can wait for its launch. The launch then hands no value.

Its firing can fail in one way only: it is reserved and then cancelled
(`firing.md` 23).

**Drawn:**

- At the place end of an arc of rule 36: its least and its most, as
  `0..2` or `0..any`.
- The option of rule 38 is shown on the arc in drawings, and is
  included in the arc's wire representation.
- The box of a transition with no transition function names no
  function.

## A named amount

### 40. An arc that names its amount

An arc that takes or puts can name its amount. The transition's one
binding function then gives that amount at each firing (`enabling.md`
16 to 23). Arcs of one transition that name the same amount move the
same amount.

**The name.** The name must not be the name of an input arc or of a
constant of the transition, nor the name of a net parameter. It must
not be `all`, `any` or `firing`.

**Limits.** Such an arc can declare an `at least`, which is 0 unless
declared, and an `at most`, which is none unless declared. They are the
least and the most that one firing may move through the arc. Each is a
number of the place's kind, or a net parameter. A net parameter is read
at the value it has at the firing's first moment.

### 41. Named amounts refused when the net is built

When the net is built, the library refuses the following, and reports
every reason:

1. A named amount that no binding function gives, and a named amount at
   places of two kinds.
2. A limit that is out of range:
   - an `at least` below 0;
   - an `at most` of 0 or less, or one that the absolute tolerance
     covers;
   - an `at most` above the capacity minus the minimum;
   - an `at least` given as a number that is above the capacity minus
     the minimum.
3. Limits of the arcs that share an amount, if they cannot all be met
   together.

A set or a load of a parameter that would cause a fault of kind 2 or 3
is refused at once.

An `at least` that is a net parameter is the exception. It is never
compared with the capacity minus the minimum, neither when the net is
built nor when the parameter is set.

### 42. Checking an amount that the binding function gives

An amount that the binding function gives is checked against every
limit. It is never adjusted.

| The amount is | What happens |
| --- | --- |
| below the `at least` of an arc that moves it | nothing can move |
| above an `at most`, or past what its place allows | the transition is held back. The net's state reports what rule 26 lists, an arc's limit before a place's limit |

What a place allows:

- A take must be no more than `available`. `available` already leaves
  out what is being read (rule 6), so a named take never waits for a
  read (rule 32).
- A put, minus a take at that place that is also given, must be no more
  than `room`.

Each is compared as in rule 8.

### 43. A firing that would move nothing

A firing of a transition that takes or puts an amount is not a binding
if it would move nothing. A firing would move nothing if all of these
are true:

- it takes no token;
- every amount that it takes or puts is nothing at its place (rule 9);
- its transition has no output arc of tokens, and no output arc that
  leaves its amount to the transition function (rule 36).

This rule does not apply to a transition that only reads or surveys
amounts.

**Drawn:** at the place end of an arc of rule 40, the name of the
amount. If the arc has an `at least` above 0 or an `at most`, both
limits follow, as `extent 0..5` or `extent 2..any`. A net parameter is
written in angle brackets, there and at an arc of rule 36.

## Not built yet, batches and ports

### 44. Continuous transitions are not built

A `continuous` transition would fire a fraction of a time at places of
reals. This is not built yet. Until it is, the library refuses a
transition that is declared `continuous`.

### 45. Amounts on a batch transition

On a batch transition (`firing.md` 29 to 35), every arc of an amount
moves a fixed amount, which is the amount for one time.

- A firing of `times` times moves that amount multiplied by `times`.
  There is one multiplication for each arc. The result is checked,
  held, reported and landed as one take or one put.
- A read arc and an inhibitor arc act once. A survey arc hands what is
  left after every time.
- `times` is the largest number for which the whole firing fits,
  compared as in rule 8, together with what the tokens allow. It is
  never more than 2^63 - 1. Rule 46 gives a case in which `times` can
  be lower than the largest number that fits.
- When the net is built, rule 21 is applied with the takes and the puts
  multiplied by the least of the batch.

### 46. A batch at a real place that it takes from and puts into

At a real place that a batch firing both takes from and puts into,
rounding can let a larger number of times fit where a smaller number
does not.

The library then finds a number of times that fits by halving the range
of numbers to try. So `times` can be lower than the largest number that
fits at that place. It is at least the least of the batch, if that
least fits.

### 47. A quantitative place that is a port

A quantitative place that is a port has one number. The firings of its
own net and the firings of the net around act on that same number.

An arc of the net around acts on the port as it would on a place of its
own net. A firing through such an arc holds the net inside still
(`nets-inside-nets.md` 5). This includes an arc that surveys. It does
not include an inhibitor arc.
