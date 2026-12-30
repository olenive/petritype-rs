# Time

## The clock

### 1. One clock for a tree of nets

A net and every net inside it use one clock: the clock of the outermost
net. The clock is simulated or real. It is real unless the net says
otherwise.

The outermost net can be given another clock only while no firing in
its tree is reserved, in flight or between tries (`firing.md` 26).
Every wait then starts over.

### 2. A simulated clock

A simulated clock has a starting instant and a rate. At a rate of 0 it
stands still. At a rate of 1 it runs at the speed of real time.

The rate can be changed while the net lives. The clock keeps its
reading when the rate changes.

### 3. Advancing a clock

A simulated clock can be advanced in three ways: to an instant, by a
length, or to the next instant at which anything is due. Advancing
never moves the clock back.

The real clock cannot be advanced, and cannot be given a rate.

### 4. Who moves a clock

Nothing inside a net moves its clock: no transition, and none of a
transition's functions.

Only the outermost net controls the clock of its tree. An advance, a
change of rate or another clock that is asked of a net inside is
refused.

A clock that stands still is moved by the program alone, in one of
these ways:

- it advances the clock at the outermost net (rule 3);
- it runs the outermost net until an instant (rule 20);
- it runs a net inside until an instant. That run moves the clock of
  the outermost net, within the horizon (rules 25 and 26).

### 5. Instants are whole milliseconds

Every instant that a net reports is an instant on its clock, in whole
milliseconds.

- The reading of a simulated clock is the exact sum of its starting
  instant, the lengths by which it was advanced, and what each rate
  gave. The sum is rounded down, once.
- For that sum, a rate is taken as an exact number: the fraction with a
  denominator of at most a million that the rate is the nearest float
  to, so that `1/3` is a third. If there is no such fraction, the rate
  is taken as the decimal that it is written as.
- A due instant, a deadline and a recheck are rounded up. So is the
  instant that a run is given to run until.
- A clock's reading never goes back, even if the machine's time of day
  is set back.

### 6. The real-time limit is counted in real time

A firing's real-time limit is counted in real time, whatever the net's
clock is. A transition function can be told how much of the limit is
left (`firing.md` 10).

### 7. A net that changes tree

- **A net that enters a tree with another clock** uses that clock, and
  its waits start over.
- **A net that is moved within its tree** keeps its waits.
- **A net with a firing reserved, in flight or between tries** is
  refused if it would enter another tree.
- **A net carried by a token that is taken out of its tree** is a tree
  of its own, together with every net inside it. It uses a copy of the
  clock it had, with the same reading, rate and source. It keeps its
  waits.

## Timed transitions

### 8. A timing

A transition can declare a timing. A timing is a function. It is handed
the instant at which the transition became enabled, which is called its
start, and it answers the instant at which the transition is due. The
transition is not firable before that instant.

- An answer that is before the start counts as the start.
- If a timing fails, or reads a parameter whose value it cannot use,
  that is an error of the choice, as a failing priority is
  (`firing.md` 22). The transition is not firable.
- A timing that failed is asked again as any function is
  (`nets-and-tokens.md` 14): in a new piece of work. It is handed the
  same start.

### 9. The standard timings

| Timing | Due |
| --- | --- |
| after a length of 0 or more | that length after the start |
| every length above 0 | at the first point after the start on a grid laid from an anchor, 1970-01-01T00:00:00Z unless given |
| daily at a time of day | the first time after the start that it is that time of day, at an offset from UTC that is always stated |

For example, a transition that becomes enabled at 09:02 is due at 09:07
with "after 5 minutes", and at 09:05 with "every 5 minutes" and no
anchor given.

- A designer's timing is a named function.
- A timing can take its arguments from net parameters.
- A time of day and an offset are written in the digits 0 to 9.

### 10. The start

The start of a transition is:

- set when the transition becomes enabled;
- set again each time the transition is chosen to fire, if it stays
  enabled;
- cleared when the transition stops being enabled.

So a delay counts only while its transition stays enabled, and it
starts over after each firing of the transition.

A transition that is outranked, or that is enabled with degree 0 and
waits for a free token (`enabling.md` 8), is still enabled. Its delay
goes on.

### 11. Enabling is noted once each change is complete

The library notes whether a transition is enabled once each change is
complete. So a token that is taken and put back within one change does
not start the transition's wait over.

### 12. Changing a parameter

When a parameter changes, the library works the due instant out again
from the same start. This applies to the timing of a transition, and to
a wait between tries that is in progress (rule 23). It does not apply
to a deadline, which does not move (rule 17).

### 13. Before the due instant

A fire by name before the due instant is refused, and the refusal says
when the transition is due. A transition that is waiting out its delay
holds nothing back.

### 14. Once due, a thing stays due

Once a thing is due, it stays due until it has happened or until a
change undoes it. A change undoes it in two ways: its transition stops
being enabled, or a changed parameter moves its due instant later.

Changing the clock's rate, or advancing the clock, does not make a due
thing stop being due.

**Drawn:** a row in the transition's box:

- `after 30s`;
- `every 5min`, or `every 5min from 2026-12-12T09:00:00.000Z` with an
  anchor;
- `daily at 08:00 +01:00`;
- a designer's timing by its name.

A length is written in the largest unit in which it is whole, as `90s`
or `1500ms`. A net parameter is written in angle brackets, as in
`after <grace>`.

## Late

### 15. Advancing a clock that stands still

On a clock that stands still:

- an advance by more than nothing is refused while anything that is due
  has not happened;
- an advance past the next due instant is refused;
- advancing fires nothing.

The refusal reports everything due that the advance would pass, the
earliest first. Things that are due at one instant in one net are
reported in this order: a timed transition, then a recheck, then a
deadline, then a next try.

This is the order of the report only. It is not the order in which a
run does things that are due at one instant (rule 20).

### 16. A thing that is late

On a clock that moves, a due instant can pass before the thing that is
due has happened. Time goes on, and a simulated clock with a rate above
0 can also be advanced past the instant. A thing that is found after
its due instant is late.

- A late thing happens once.
- Among late things of one priority, the earliest due happens first.
- Its firing reports both when it was due and when it was launched.
- Its next wait starts afresh, as rule 10 says. Times that were missed
  are not made up.

## Deadlines and rechecks

### 17. A deadline

A transition can declare a deadline for its firings, on the net's
clock. A deadline uses the same timing functions as a timing. The
function is handed the instant of the firing's first launch, so one
deadline covers every try and the waits between tries (`firing.md` 24).

- A parameter that is changed later does not move the deadline.
- The deadline of a firing whose cancel was asked is not due at all.
  That firing ends as cancelled (`firing.md` 23).

**When the deadline passes.** A firing fails as past its deadline if,
when the clock reads the deadline:

- its transition function has not returned, or the placement function
  that runs after it has not returned (`arcs.md` 15); or
- the firing is between tries.

Its function is abandoned or stopped, as for the real-time limit
(`firing.md` 17 to 19).

A firing whose deadline the clock already reads at the launch fails at
once. Its function is never started.

**In time and late.** A result that is returned before the deadline is
in time, whenever a call lands it. A result that is returned at the
deadline is late. For example, with a deadline at 5 seconds on a clock
that moves, a result returned at 4 seconds is in time, even if the call
that lands it comes at 8 seconds.

**A deadline function that fails.** If a deadline function fails, or
reads a parameter whose value it cannot use, its firing fails as it
launches. This holds for a reserved firing too.

### 18. The deadline and the real-time limit together

A firing has two limits:

- its deadline, which has passed once the clock reads it;
- its real-time limit, which has passed once the real time since the
  launch of the try reaches it.

The net acts on the limit that it first finds passed. If one look finds
that both have passed, it acts on the real-time limit.

- A passed deadline fails the firing.
- A passed real-time limit fails only the try, if another try follows
  (`firing.md` 25). If the deadline has passed too, the firing then
  fails by its deadline.
- A passed real-time limit fails the firing if no other try follows.

### 19. A recheck

A transition that reads external state can say how often it is to be
asked again (`nets-and-tokens.md` 14). That length is counted on the
net's clock. Asking the transition again when the length has passed is
a recheck.

- On a clock that stands still, an advance and a run that was given an
  instant stop at a recheck, as they stop at a due instant.
- A recheck is scheduled from each asking until the transition is next
  asked, whatever changes in the net meanwhile.
- No recheck is scheduled while the transition is switched off, or
  while the transition has no room for another firing.
- An asking in which the guard, filter or binding function fails
  schedules no recheck.

A recheck alone does not make a net wait for the clock (rule 20). A run
that would otherwise end does not stay for a recheck. A run that
already waits for something else, or that goes on until stopped, does
wake for a recheck that comes sooner.

**Drawn:** a row in the transition's box, `lands by after 5min`. A net
parameter is written in angle brackets, as in
`lands by after <grace>`.

## Waiting

### 20. A net that waits for the clock

**When a net waits for the clock.** A net waits for the clock if both
of these are true:

- it has a timed transition that is enabled and not yet due, or a
  firing whose next try is not yet due;
- it has nothing firable, nothing reserved and nothing in flight.

It waits for the first thing that is due, or for a recheck that comes
sooner. Of things that are due at one instant, it waits for the one
that a run would do first.

A timed transition in a net of a passive place is not waited for,
because no run fires it. A try or a deadline there is waited for.

**On a clock that stands still.** A waiting net is at rest. A run that
is not meant to go on until stopped ends there.

A run that was given an instant to run until moves the clock to each
due instant on the way. It ends at the instant it was given. It ends
earlier if something is due that it cannot launch: it then ends at the
first such due instant. Rule 26 says what a run cannot launch, and how
a run that is asked of a net inside moves the clock.

**On either clock.**

- A run can end at its instant while a timed transition or a try that
  was due by then has not launched. Such a run waits for the clock: for
  the first such thing, whose instant is at or before the clock's
  reading. This holds whether or not one more round would launch it.
- If a guard, filter, priority, timing or binding function raises an
  error as a run reaches its instant, the run raises that error.
- If the net also has a firing reserved, a run treats what is due as it
  does in a waiting net, and leaves the firing reserved.

**Things that are due in a net that a firing holds.**

- A timed transition or a try that is due in a held net waits until
  the firing that holds the net lets go (`nets-inside-nets.md` 5, 20).
- A deadline waits in the same way, if the firing holds the token that
  carries the net (`nets-inside-nets.md` 20). In a subnet that is held
  only at a port, a passed deadline fails its firing at the next call
  that lands.
- If something that is due waits for a firing to let go, a net that is
  asked what it waits for on the clock answers with the earliest such
  thing: the thing, its due instant, and the firing that holds its net.
  This is the answer for the held net itself too, and it is the answer
  whatever is in flight.
- A held net that is asked about itself gives that answer only if
  nothing in it is enabled and nothing in it waits for a launch.
  Otherwise it answers that it is held, which is the first item of the
  list below.

**What a net waits for.** A net reports what it waits for when one more
round of a run would launch nothing. This is counted as rule 21 counts
it, except for the threads that firings outside the net are using.

The report is one answer. It says where the thing is, starting from the
net that was asked and going down. It is the first of the following
that applies, in this order. A run's summary names everything that the
run waits for, not only the first (`firing.md` 36).

1. **The net asked is itself held by a firing**
   (`nets-inside-nets.md` 5, 20), and it has something enabled, or a
   firing reserved whose cancel was not asked. The answer names the
   firing that holds the net. If several firings hold it, the answer
   names the first that took hold. This item comes first because
   nothing launches in a held net.
2. **A firing reserved whose cancel was not asked** (`firing.md` 9,
   23), with the clock beside it.
3. **Something that was due by a run's instant,** or that is due in a
   held net.
4. **In a net inside another net:** a due try, or a transition, that
   waits for a thread, together with the firing outside that net that
   is using the thread.
5. **The clock.**
6. **A firing between tries whose transition is switched off.**
7. **A transition that waits for a token in use,** or for an amount
   that is being read, together with what holds the token or the
   amount.
8. **A net that has something enabled,** and that is carried by a token
   that a firing reads or that an abandoned function keeps.

Items 7 and 8 do not look in the nets of passive places. Work that is
due in a net of a passive place is still reported under the earlier
items.

### 21. A run on a clock that moves

On a clock that moves, a waiting net is not at rest.

**When a run sleeps and wakes.** A run sleeps until whichever of these
comes first in a net that it fires in:

- the next due instant;
- the deadline of a firing between tries;
- a recheck.

The following count as well:

- the tries, and the deadlines of firings between tries, in the nets of
  passive places. The run launches and fails them there
  (`nets-inside-nets.md` 22);
- the next try and the deadline of a firing around that holds the run's
  net.

A run that waits for a firing in flight wakes for those tries and
deadlines too.

A sleeping run looks again in two cases:

- when a firing around comes to hold its net, whether that firing is
  reserved or launched, and whether it holds the net by its token or at
  a port;
- when anything changes in its tree, if it is a run that could choose
  something.

**The last round of a run that was given an instant.** A run that was
given an instant to run until has a last round. The last round is the
round that begins once the clock reads the instant, whatever is in
flight and however late the round begins.

- The last round proceeds as a round at any wake does. It launches what
  was due by the instant, tries that were due included.
- A timed transition or a try that is due after the instant is not
  launched and is not named.
- After the last round the run launches nothing. It names what was due
  by the instant and did not launch (rule 20), whether or not its limit
  on launches is spent.

There is no last round in two cases:

- the instant passes while a firing holds the run, with the run's
  round waiting for the function;
- a function that was in flight when the instant passed has returned
  before the last round would begin.

In both cases the run launches nothing once the instant has passed.

**How the run ends.** With or without a last round, the run then lands
what is in flight. It does not wait for any abandoned function to
return (`firing.md` 19). It ends in the first of these ways that
applies:

1. Something that was due by its instant did not launch. The net waits
   for the clock (rule 20).
2. One more round would launch something. The run ends as a run that
   has reached its limit on launches ends (`firing.md` 4). This is
   judged as if no abandoned function were running, and as if a hold
   that the next step would end (`nets-inside-nets.md` 21) had ended.
3. Otherwise the run ends as rule 20 says.

### 22. Saving, restoring and loading

A save holds no clock.

- A restored net and a duplicated net start every wait over, at the
  reading that their clock has at that moment.
- A load into a net that lives is one change. A transition that is
  enabled before the load and after it keeps its wait (rule 11).

## Waits between tries

### 23. A wait between tries

A transition's wait between tries (`firing.md` 24) is a timing. It is
handed two things: as its start, the instant at which a try was found
failed; and the number of that try, which is 1 for the first try. It
answers the instant at which the next try is due.

- **A standard timing.** Any standard timing can be a wait. It ignores
  the number of the try.
- **Doubling.** Doubling starts from a length above 0, and can be used
  only as a wait. The first wait is the length, and each later wait is
  twice the wait before it. After try n the wait is
  `length × 2^(n - 1)`: 1s, 2s, 4s and so on. The formula has no upper
  bound.
- **A designer's wait.** This is a named function. It is handed the
  start, the number of the try and the net parameters that it names.

**Refused when the net is built:**

- doubling, or a designer's wait, as the timing or the deadline of a
  transition;
- a designer's timing as a wait.

**A wait that fails.** A wait fails the firing with its error if the
wait function fails, or if it answers no instant that the clock keeps.
A doubling wait ends in this way once its instant is past the last
instant that the clock keeps.

If the wait was asked when its try was found failed, the failure of
that try is reported after the wait's failure, as the try would have
reported it (`firing.md` 20).

### 24. When a next try is due

A next try is due at its instant as a timed transition is (rules 3, 12,
14, 15, 20 and 21).

- A try whose transition is switched off is not due at all until the
  transition is switched on.
- Neither the next try nor the deadline of a firing whose cancel was
  asked is due at all (`firing.md` 23).

## Runs and the clock of a tree

### 25. The horizon for runs of nets inside

The outermost net sets how far a run that is asked of a net inside it
may move the clock. This is the horizon. It has three settings:

- to any instant;
- up to a given instant;
- not at all.

Unless the net says otherwise, the setting is: to any instant.

- The horizon can be changed while the net lives. A run reads it each
  time it is about to move the clock, so a change to a later or to an
  earlier instant counts from then on.
- A horizon at or before the clock's reading means "not at all". Such
  a run still does what is due at the clock's reading.
- No horizon moves the clock back, and none lets a run pass the
  instant it was given.
- The horizon limits only runs that are asked of nets inside. An
  advance, or a run asked of the outermost net, may pass it.
- The instant of a horizon is taken down to a whole millisecond.
- The horizon is the outermost net's, not its clock's. The net keeps
  it when it is given another clock. A net that leaves its tree
  (rule 7) is an outermost net with the setting "to any instant".
- A save does not hold the horizon (rule 22): a restored net has the
  horizon that its template declares. A duplicate of an outermost net
  has the horizon of that net.

### 26. A run until an instant on a clock that stands still

**Where the run fires.** The net that a run is asked of decides where
the run fires. There is no setting for this.

- A run asked of the outermost net fires throughout the tree.
- A run asked of a net inside fires in that net and in the nets
  inside it.

In both, the four exceptions of `nets-inside-nets.md` 22 hold, and
the run lands, fails what is out of time and launches the tries due
as that rule and `firing.md` 2 say.

**How far the run moves the clock.** The run moves the clock to each
due instant on its way. It moves the clock only while nothing is in
flight anywhere in the clock's tree (`firing.md` 4). It never moves
the clock past the earliest of:

- the instant it was given;
- the horizon, if it was asked of a net inside (rule 25);
- an instant at which something is due that it cannot do, the clock's
  present reading included.

**What a run cannot do.**

- A timed transition or a recheck that is due in a net where the run
  does not fire. For a run asked of a net inside, the nets around it
  are such nets. For every run, so are the nets of the four
  exceptions.
- A timed transition that is due where the run fires and still does
  not launch: it is outranked, or it waits for a token in use, an
  amount that is being read, or a thread.
- A try, or the deadline of a firing between tries, that is due in a
  net around the run's net and still does not happen, where no
  running function keeps it back.

**At that instant.** The run does everything that is due where it
fires, in the usual order and within its limits. Then it ends and
says why (`firing.md` 36).

**A firing around that holds the run's net.** If that firing is
between tries, the run moves the clock to its next try as to any due
instant, and launches the try. If the run may not move the clock so
far, or was given no instant, it ends and says that its net is held.
If several firings hold the net, this holds where every one of them
is between tries. While one of them is reserved or in flight, the run
waits for it.

**On a clock that moves** the run is as rule 21 says. Nothing that is
due elsewhere ends it, and the horizon does not count.

If the clock is brought to a stand while the run goes, a run that
sleeps wakes, and this rule holds from then on. A run that was given
no instant then ends as rule 20 says.
