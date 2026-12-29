# Time

## The clock

1. A net and every net inside it go by one clock, the outermost net's,
   simulated or real, and real unless said. The outermost net may be
   given another clock only while no firing in its tree is reserved, in
   flight or between tries (`firing.md` 26), and every wait then starts
   over.
2. A simulated clock has a starting instant and a rate: at 0 it stands
   still, at 1 it runs at the speed of real time. Its rate may be
   changed while the net lives, keeping its reading.
3. A simulated clock may be advanced to an instant, by a length, or to
   the next instant anything is due; advancing never moves it back. The
   real clock is neither advanced nor given a rate.
4. Nothing inside a net moves its clock: no transition, nor any of its
   functions. A clock is moved at its outermost net.
5. Every instant a net tells is on its clock, a whole millisecond: a
   reading is the exact sum of what the clock was advanced and what each
   rate gave, rounded down once, and a due instant, a deadline or a
   recheck is rounded up. A clock's reading never goes back, even when
   the machine's time of day is set back.
6. A firing's real-time limit is counted in real time, whatever the
   net's clock, and a transition function may be told how much of it is
   left.
7. A net that enters a tree with another clock goes by that clock, and
   its waits start over; a net moved within its tree keeps them. A net
   with a firing reserved, in flight or between tries is refused where
   it would enter another tree. A net carried by a token taken out of
   its tree is a tree of its own, with every net inside it: it goes by
   a copy of the clock it had, at the same reading, rate and source,
   and keeps its waits.

## Timed transitions

8. A transition may declare a timing: a function handed the instant the
   transition became enabled, its start, which answers the instant it is
   due. It is firable no sooner than that. An answer before the start is
   the start. A timing that fails, or reads a parameter whose value it
   cannot use, is an error of the choice, as a failing priority is
   (`firing.md` 22), and its transition is not firable.
9. The standard timings are:

   | Timing | Due |
   | --- | --- |
   | after a length of 0 or more | that length after the start |
   | every length above 0 | at the first point after the start on a grid laid from an anchor, 1970-01-01T00:00:00Z unless given |
   | daily at a time of day | the first time after the start that it is that time of day, at an offset from UTC that is always stated |

   So a transition enabled at 09:02 is due at 09:07 with after 5
   minutes, and at 09:05 with every 5 minutes and no anchor given. A
   designer's timing is a named function. A timing may take its
   arguments from net parameters. A time of day and an offset are
   written in the digits 0 to 9.
10. The start is set when the transition becomes enabled, set again each
    time it is chosen to fire while it stays enabled, and cleared when
    it stops being enabled. So a delay counts only while its transition
    stays enabled, and starts over after each of its firings. Being
    outranked, or enabled with degree 0, waiting for a free token
    (`enabling.md` 8), does not stop it.
11. Whether a transition is enabled is noted once each change is whole,
    so a token taken and put back within one change does not start its
    wait over.
12. Changing a parameter works the due instant out again from the same
    start.
13. A fire by name before the due instant is refused, saying when it is
    due. A transition waiting out its delay holds nothing back.
14. Once due, a thing stays due until it has happened or a change undoes
    it: its transition stops being enabled, or a changed parameter moves
    its due instant later. Changing the clock's rate or advancing it
    does not lose it.

Drawn: a row in the transition's box, `after 30s`, `every 5min`,
`every 5min from 2026-12-12T09:00:00.000Z` for an anchor,
`daily at 08:00 +01:00`, or a designer's timing by its name; a length in
the largest unit it is whole in, as `90s` or `1500ms`; a net parameter
in angle brackets: `after <grace>`.

## Late

15. On a clock that stands still, advancing it by more than nothing is
    refused while anything due has not happened, and past the next due
    instant; advancing fires nothing. The refusal tells everything due
    that the advance would pass, the earliest first; of things due at
    one instant in one net a timed transition comes first, then a
    recheck, a deadline and a next try.
16. On a clock that moves, advancing may pass a due instant, and a thing
    found after its due instant is late. It happens once, the earliest
    due first among those of one priority; its firing tells both when it
    was due and when it was launched; and its next wait starts afresh as
    rule 10 says, so times missed are not made up.

## Deadlines and rechecks

17. A transition may declare a deadline on the net's clock for its
    firings, with the same timing functions handed the instant of the
    first launch, so that one deadline covers every try and the waits
    between them (`firing.md` 24). A parameter changed later does not
    move it. The deadline of a firing whose cancel was asked is due
    nowhere: it ends as cancelled (`firing.md` 23).

    A firing whose transition function, or the placement function after
    it (`arcs.md` 15), has not returned when the clock reads the
    deadline, or that waits between tries then, fails as past its
    deadline, its function abandoned or stopped as for the real-time
    limit (`firing.md` 17 to 19). One whose deadline the clock already
    reads at the launch fails at once, its function never started. A
    result returned before the deadline is in time, whenever a call
    lands it, and one returned at the deadline is late: with a deadline
    at 5 seconds, on a clock that moves, one returned at 4 is in time
    though the call that lands it comes at 8.

    A deadline function that fails, or reads a parameter whose value it
    cannot use, fails its firing as it launches, a reserved one too.
18. A firing has both its deadline, passed once the clock reads it, and
    its real-time limit, passed once the real time since the launch, or
    the try's, reaches it. The net acts on the one it first finds
    passed, and on the real-time limit where one look finds both. A
    passed deadline fails the firing. A passed real-time limit fails
    only the try where another follows (`firing.md` 25), the firing then
    failing by its deadline where that has passed too, and else fails
    the firing.
19. How often a transition that reads external state is asked again is
    counted on the net's clock. On a clock that stands still, an advance
    and a run given an instant stop at a recheck as at a due instant. A
    recheck is due from the asking until the transition is next asked,
    whatever changes in the net meanwhile, but not while the transition
    is switched off or has no room for another firing; an asking whose
    guard, filter or binding function fails ends it. A recheck makes no
    net waiting (rule 20).

Drawn: a row in the transition's box, `lands by after 5min`, a net
parameter in angle brackets: `lands by after <grace>`.

## Waiting

20. A net with a timed transition enabled and not yet due, or a firing
    whose next try is not yet due, and with nothing firable, nothing
    reserved and nothing in flight, waits for the clock: for the first
    thing due, or a recheck that comes sooner, and of things due at one
    instant the one a run does first.

    On a clock that stands still it is at rest, and a run not meant to
    go on until stopped ends there. A run given an instant to run until
    moves the clock to each due instant on the way and ends at that
    instant, or at the first instant due of something it cannot launch
    there.

    On either clock:
    - A run that ends at its instant with a timed transition or a try
      due by then that did not launch waits for the clock: for the first
      such thing, its instant at or before the clock's reading, whether
      or not a round more would launch it.
    - An error a guard, filter, priority, timing or binding function
      raises as a run reaches its instant is raised by the run.
    - Beside a firing reserved, a run does with what is due as with a
      waiting net's, and leaves the firing reserved.

    A timed transition or a try due in a net a firing holds waits until
    that firing lets go (`nets-inside-nets.md` 5, 20). So does a
    deadline where the firing holds the token that carries the net
    (`nets-inside-nets.md` 20); in a subnet held only at a port it fails
    its firing at the next call that lands. Where something waits so
    for a firing to let go, what a net waits for on the clock, the held
    net itself included and whatever is in flight, is the first thing
    that does, its instant and that firing. A held net asked itself
    answers so only where nothing in it is enabled or waits for a
    launch; else it answers that it is held, the first of the list
    below.

    What a net waits for is told where one more round of a run would
    launch nothing, counted as rule 21 counts it except for the threads
    that firings outside the net have. It is one answer, saying where
    from the net asked down: the first that holds of these, in this
    order:
    - the net asked itself, where a firing holds it
      (`nets-inside-nets.md` 5, 20) and it has something enabled, or a
      firing reserved whose cancel was not asked: that firing, of
      several the first to take hold, since nothing there launches;
    - a firing reserved whose cancel was not asked (`firing.md` 9, 23),
      with the clock beside it;
    - what was due by a run's instant, or is due in a net held;
    - in a net inside another, a due try or a transition that waits for
      a thread, and the firing outside that net that has it;
    - the clock;
    - a firing between tries whose transition is switched off;
    - a transition that waits for a token in use or an amount being
      read, and what holds it;
    - a net with something enabled, carried by a token that a firing
      reads or its abandoned function keeps, a net of a passive place
      left out.
21. On a clock that moves, a waiting net is not at rest: a run sleeps
    until the next instant due in a net it fires in, the deadline of a
    firing between tries there, or a recheck there, whichever is first.
    The tries and those deadlines in the nets of passive places count
    too, since it launches and fails them there (`nets-inside-nets.md`
    22), and so do the next try and the deadline of a firing around that
    holds the run's net. A run that waits for a firing in flight wakes
    for those tries and deadlines too. A run asleep as a firing around
    comes to hold its net, reserved or launched, by its token or at a
    port, looks again then, and so does one that could choose something
    as anything changes in its tree.

    Given an instant to run until, a run has a last round: the one that
    begins once the clock reads the instant, whatever is in flight and
    however late it begins. It goes as at any wake and launches what
    was due by the instant, a due try included; a timed transition or a
    try due after the instant neither launches nor is named. After that
    round the run launches nothing, and names what was due by the
    instant and did not launch (rule 20), its limit on launches spent or
    not. There is no such round where the instant passes while a firing
    holds the run, its round waiting for the function, or where a
    function in flight as it passed has returned before that round
    begins: the run then launches nothing once the instant has passed.

    Either way the run then lands what is in flight and waits for no
    abandoned function's return (`firing.md` 19). How it ends is the
    first that holds of these:
    - something due by its instant did not launch: it waits for the
      clock (rule 20);
    - one more round would launch something, judged as if no abandoned
      function ran and as if a hold that the next step ends
      (`nets-inside-nets.md` 21) had ended: it ends as a limit on
      launches ends it (`firing.md` 4);
    - else it ends as rule 20 says.
22. A save holds no clock. A restored or duplicated net starts every
    wait over at its clock's reading then. A load is one change: a
    transition enabled before it and after it keeps its wait (rule 11).

## Waits between tries

23. A transition's wait between tries (`firing.md` 24) is a timing
    handed, as its start, the instant a try was found failed, and the
    number of that try, 1 for the first; it answers the instant the next
    try is due.
    - Any standard timing may be a wait, and ignores the number.
    - Doubling, from a length above 0, serves only as a wait. The
      first wait is the length and each later one twice the one before:
      after try n, `length × 2^(n - 1)`, so 1s, 2s, 4s and on, without
      bound.
    - A designer's wait is a named function handed the start, the number
      and the net parameters it names.

    Refused when the net is built: doubling or a designer's wait as a
    transition's timing or deadline, and a designer's timing as a wait.

    A wait that fails, or answers no instant the clock keeps, fails the
    firing with its error; where it was asked as its try was found
    failed, that try's failure is told after it, as the try would have
    told it (`firing.md` 20).
24. A next try is due at its instant as a timed transition is (rules 3,
    14, 15, 20, 21). One whose transition is switched off is due nowhere
    until it is switched on, and neither the next try nor the deadline
    of a firing whose cancel was asked is due anywhere (`firing.md` 23).
