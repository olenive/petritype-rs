# The rules of a net's clock

For the stage Timed transitions (`TIMED_TRANSITIONS.md`). The rules are
collected and refined here with Oleg. What is marked **decided** is his,
each on a question put to him. What is marked **accepted** is a proposal
he took on 2026-12-12 with "go with your suggestions and see where it
takes us": it is built on, and brought back to him if building shows it
costly or wrong. The model the rules rest on is in
`API_MODEL.md`, "Timed transitions".

## The rules

1. **One clock for a net and every net inside it, moved only by its holder.**
   - Decided (2026-12-11): a clock is real or simulated. A simulated clock
     has a starting instant, a rate and `advance`. At rate 0 it stands
     still and moves only by `advance`; at rate 1 it runs at the speed of
     real time, at 60 an hour a minute. The rate may be changed while the
     net lives. `advance` is a jump forward at any rate, and a clock never
     goes back. No transition, nor any of its functions, moves it. The real
     clock is a kind of its own, since it follows the machine's time of day.
   - Accepted: the clock is chosen when the outermost net is made, and is
     the real clock unless said. The reading a net tells never goes back,
     also when the machine's time of day is set back. A clock reads real
     time from a source it is given, the machine's unless said, and a
     test gives it one that it moves by hand; the real-time limit and how
     long a transition function runs read the same source. A net that enters
     goes by the clock of the net it enters, and its waits start over, since
     an instant of another clock means nothing on this one. A net that
     leaves or is copied takes a copy of the clock it had.

2. **All of a net's time is on that clock.**
   - Decided (2026-12-11): every instant a net tells is on its clock. Real
     time bounds a firing through the real-time limit and measures how long
     its transition function ran, and does nothing else. On a clock that
     stands still many firings share an instant, so nothing orders by
     instant: firing ids do.
   - Accepted: the "rechecked every" interval of a transition that reads
     external state is counted on the net's clock. A transition function
     learns the instant of its launch from the firing information it already
     asks for.

3. **Every time is worked out forward from a start, by a function that
   never reads the clock.** Accepted. There are three starts:
   - a transition became enabled, which gives the instant it is due;
   - a firing was launched, which gives its deadline, declared with the
     same timing functions; it and the real-time limit both apply, and the
     first the net finds passed ends the firing;
   - a guard that reads external state gave an answer, which gives the
     instant it is asked again.

   The engine notes whether each timed transition is enabled after every
   event of its net. The start is set when the transition becomes enabled
   and each time it is chosen to fire, and cleared when it stops being
   enabled. A changed parameter works the time out again from the same
   start.

4. **A due time is the earliest instant a thing may happen, and once due it
   will happen.** Decided (2026-12-12).
   - `fire` before the due time is refused and says when it is due.
   - Once due, a thing stays due until it has happened or the net's own
     logic has undone it, as when a rival takes its token. Nothing done to
     a clock (its kind, its rate, a jump, a stop and start, a save) loses
     it.
   - Late things go in the order they came due, and a late firing tells
     when it was due beside when it launched.

5. **A clock that stands still keeps ideal time; a clock that moves by
   itself keeps real time.** Decided (2026-12-12).
   - Standing still, nothing is late. `advance` is refused while anything
     due has not happened, and past the next due time; with no instant
     given it goes to the next due time. `advance` fires nothing. A history
     then depends on the net alone, however the holder moved the clock.
   - Moving, a thing may be late: the machine is busy, or the net was
     stopped. Being late can change what follows, since a wait that starts
     late may lose a race. No rule can prevent that without knowing the
     future, so a net whose outcome must not depend on it settles its races
     with priorities or inhibitor arcs, and is proved on a clock that
     stands still.
   - Accepted: on a clock that moves, `advance` may jump past a due time,
     and the thing is then late. On a clock that stands still, a firing's
     deadline and a recheck hold `advance` as a due time does.
   - Decided (2026-12-12), how a late thing is reconciled. The aim is to
     stay as close to the ideal clock as the net can, to record what was
     in fact produced, and to be back on the ideal clock as soon as the
     net can keep up.
     - *Known* by comparing: no second, ideal clock is kept. A thing is
       late when the engine looks and the clock reads later than the due
       time of a thing that has not happened.
     - *Done*: it fires once, the earliest due first; its firing tells both
       instants; and its next wait starts from the real instant it was
       chosen, so a cadence is back on its grid and the times missed are
       not made up. A transition function is handed both instants, so a net
       that must make up missed work does so in its own logic. Not taken:
       starting the next wait from the ideal instant, which makes up every
       time missed in a burst and cannot be undone by a designer.
     - *When*: at the engine's first look after the due time. A running
       net looks when its timer for the earliest due time goes off, and at
       any event before that; a stopped net at its next `fire`, `step` or
       start, and never while stopped.

6. **A net is at rest when nothing will happen in it without an input from
   outside, and at rest it takes nothing.**
   - Decided (2026-12-11): a net that waits on a clock that stands still is
     at rest, as a net with only reservations is. A run that ends returns
     saying it waits for the clock and when the next due time is. It takes
     no timer, no thread and no polling, however long the instant is in
     coming. A run given `until`, an instant, jumps the clock to each due
     time itself and ends there.
   - From the model: on a clock that moves, a waiting net is not at rest. A
     run sleeps until the next due time, so a run of a net with a cadence
     does not end unless it is given a limit.
   - Accepted: such a run keeps one timer, for the earliest time in the
     whole tree of nets.

7. **What the engine knows about time, it tells and draws.** Accepted. The
   clock's kind, reading and rate; for each timed transition its timing,
   since when it has been enabled and when it is due. The `enabled`
   notification carries firable and the due time, so there is no `firable`
   notification of its own.

8. **The standard timing functions are `after`, `every` and `daily_at`, and
   they need no time zone data.** Accepted. `daily_at` takes a time of day
   and an offset from UTC, always stated. A schedule that follows a named
   zone and its summer time is a timing function the designer writes.

## Not taken

- A tick at every event: time would become an effect of a net's activity,
  where the model has it as an input.
- A simulated clock that only runs at a rate: a test would have to sleep.
- A run that always jumps a clock that stands still: it never returns for
  a cadence and leaves a test no instant to look at.
- Firing instants on the wall clock: a record would hold two kinds of time.

## Tests the rules must pass

Both libraries have each, in the same words and with no sleeps (agreed
by Oleg, 2026-12-12). To make a clock move without sleeping, a clock is
given a source of real time that the test moves by hand (rule 1), and
each `step` is one look.

**A net that never catches up.**
- Given `Ping`, timed every 10 seconds, and `Tick`, timed every 60 seconds
  from 7 seconds past, so the two are never due together; transition
  functions that return at once; a clock starting at 09:00:00.
- When, 100 times, the test moves time on by 25 seconds and steps.
- Then:
  1. each step launches `Ping` once: 100 firings, where the ideal clock
     would have had 250;
  2. every firing of `Ping` is late, by less than 25 seconds, and the
     worst at the end is no worse than the worst at the start (it
     alternates between 15 and 20 seconds);
  3. each tells a due time on the 10-second grid, the first after its
     previous launch;
  4. where `Ping` and `Tick` are both late, the earlier due launches
     first, and `Tick` is never passed over;
  5. the net holds no more at the end than after the first step: one due
     time for each transition, nothing in flight, nothing waiting to be
     made up.
- And when the test then moves time on 10 seconds at a time for 10 steps,
  every `Ping` is on time from the first: the net is back on the ideal
  clock, and nothing is made up.

**A transition function slower than its cadence.**
- Given `Ping`, timed every 10 seconds, auto-concurrency 1, its transition
  function held open by a gate.
- When, repeatedly, time moves to the due time, the net steps, time moves
  on 25 seconds, and the gate opens.
- Then each firing launches at its own due time, 30 seconds after the
  last. Two grid points in three pass while it is in flight and were never
  due, since the transition was not enabled; nothing is called late and
  nothing piles up. With auto-concurrency 3 the same net keeps every grid
  point.

## Questions to settle

Put to Oleg, one at a time; each answer is written into its rule. Each
is built as its first reading meanwhile.

1. **Due order when the earliest cannot launch** (rule 4). Built: of the
   timed transitions due at one priority only the earliest due are
   offered, also when that one cannot launch for a token in use or a
   thread, so a later one waits behind it. The other reading: the order
   holds among those that can launch now, as for takers and readers.
2. **A parameter set from outside can make a firing late on a clock that
   stands still** (rule 5), by moving a due time to before the reading.
   Built: told honestly as late, since the clock did not make it late.
   The other readings: refuse the change, or clamp the due time to the
   reading.
3. **Which limit ended a firing** (rule 3, under "Settled while
   building"): the wording accepted was "the first reached"; built is
   "the first the net finds passed", for the cost named there.

## Settled while building

- **A net's clock counts whole milliseconds.** Every instant a net tells
  and every due time is a whole millisecond, as the wire has always
  written them; a time worked out between two is taken as the next one,
  never the one before, so nothing is early.
- **Names**, the same in both libraries: `Clock` (real, or simulated with
  a start and a rate), `advance`, `set_clock_rate`, `now`; `RealTime` for
  the source of real time and `ManualTime` for the one moved by hand.
  `timing`, `enabled_since`, `due`, `next_due`, `due_at` for a timed
  transition; `net_time_deadline`, `deadline_at` and the kind of failure
  `deadline_passed` for a firing's deadline.
- **A net's clock keeps no instant after 9999-12-31T23:59:59.999Z**,
  since an instant on the wire has a year of four digits.
- **Which limit ended a firing.** The one the net first finds passed.
  Where one look finds both the deadline and the real-time limit passed,
  the real-time limit is told: knowing which was reached first would
  mean noting every firing each time a clock is moved, which a net moved
  every frame cannot afford.
- **A deadline the clock already reads at the launch** makes the firing
  late at once, and its transition function is never started.

- **On the wire** the names are the libraries' own and a length is a
  number of seconds; nothing is sent when a transition comes due on a
  clock that moves, since a state tells `due`; after every change of the
  clock a runner looks at the net once, then tells the clock and what
  changed.
- **In the viewer** a waiting timed transition keeps the look of every
  waiting transition, with its due instant under its box; a simulated
  clock's reading, rate and the next due instant are on the status line;
  a simulated clock has an advance control and a rate control. Looks to
  be judged live.
