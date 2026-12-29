# Firing

Which transitions may fire, and which is chosen, is in `enabling.md`.

## Fire, step and run

1. Fire launches one transition: the one named, or the net's choice. A
   step launches a maximal step: of the transitions firable when it
   starts, every firing that can start now, a timed transition once. The
   net chooses again after each launch, and asks its selector again
   where the names it offers have changed. A launch lets nothing new
   into the step. Its inline firings land, fail or go between tries only
   after its last launch.
2. Fire and step answer at launch unless asked to wait for the end; an
   inline firing, and a firing a fire launches in a net inside, have
   landed by then, or wait between tries.

   A net changes only inside a call on a net of its tree, or a run. A
   fire, step, launch, wait, catch-up or cancel first lands what has
   returned and fails what is out of time in every net of its tree, from
   the outermost down, except in a net whose token a firing has
   (`nets-inside-nets.md` 20). It then launches the tries due there
   (rule 27), unless it cancels a net's firings (rule 23). A run's round
   lands and fails so before anything else, and launches the tries due
   in every net of its tree once it has taken its input. A write, a
   load and a setting land, fail and launch nothing.

   A fire, step, launch, wait, catch-up or cancel that itself fails
   launches nothing more and waits for no function still running. It
   first lands each firing it launched, a later try included, whose
   function has returned, and tells those that failed beside its own
   error.
3. A firing by name asks of the other transitions only those whose
   priority could be above its own. One that cannot launch is refused
   with the reason, and no firing of it is launched or reserved. The
   call has by then landed what returned and launched the tries due, as
   every fire does (rule 2).
4. A net is at rest when nothing more will happen in it without an input
   from outside.

   A run fires one firing at a time or, where it is asked to,
   concurrently, by rounds. A round begins as rule 2 says, then launches
   new firings, lands again and launches the tries due again. It
   launches in the run's net and in every net inside it where the run
   fires (`nets-inside-nets.md` 22), each net a maximal step by its own
   choices (rule 1), in the turns of the stepping rules
   (`nets-inside-nets.md` 23), net after net until nothing more
   launches, a timed transition once a round. Between a round's first
   launch of a new firing and its last, nothing lands and nothing fails:
   an inline firing's result, or its failure, is found once every net
   has launched. Firings land net by net, a net before the nets inside
   it, and each net's by firing number, lowest first. The thread limit
   and the limit on launches count over the whole tree and are asked
   before each launch, in the order the nets are visited. Firings in
   different nets, and several in one net inside, may be in flight
   together: the run
   waits for a function only when nothing in its tree can launch or
   land, and it is at rest only when nothing is in flight in its tree,
   advancing a clock that stands still (`time.md`) only then.

   A run that fires one firing at a time chooses a new one only once no
   firing of its net is in flight. A runner's started net waits so for
   its own last firing and for every later try, whoever launched its
   firing, and fires beside the first try of a firing that a request
   launched.

   A run with no instant to run until (`time.md`), and not meant to go
   on until stopped, ends at a limit it was given or once nothing it can
   launch or land remains. Once its limit on launches is spent it takes
   no command given to it, the one whose launch spent it being the
   last: they wait, in the order given, for the next run
   (`from-outside.md` 7). A run on a net inside another that ends while
   all it would launch waits for a thread that a firing outside that net
   has is not at rest, and says so (`time.md` 20). A run about to end or
   to sleep (`time.md` 21) asks nothing again: it rests on its round's
   answers (`nets-and-tokens.md` 14).

   A run may also be given a number of launches past which it fails,
   another setting than the limit at which it ends. It counts the run's
   own launches alone, from none at each run: a count kept across runs
   is the caller's to keep. The run fails so only as it is about to
   launch one more, in its net or a net inside, naming that transition
   and where its net is. It never fails so for a firing
   reserved, nor for a transition that waits for a free token or a
   thread, is outranked, is held still or is not due.

   A run lands every firing in flight in its net and in every net inside
   it, whoever launched it. One that fails there during the run, whoever
   launched or landed it, ends the run: it launches nothing more, lands
   what is in flight, and ends with the first such failure as its error.
   Excepted are a failure by a cancel that was asked for or that an arc
   declares, and one that switched its transition off (rule 28).

   A firing in flight in a net that an abandoned function keeps
   (`nets-inside-nets.md` 20) cannot land until that function returns: a
   run that ends meanwhile leaves it in flight for the first call that
   lands after the return, and a run that goes on waits for the return.

## The life of a firing

5. A firing takes its tokens at its first moment: its reservation, or
   else its launch. It is in flight from its launch until it ends,
   except between tries (rule 26). It ends by landing, when its outputs
   are placed, or by failing, which a reserved firing may do before its
   launch.
6. Every firing has an id, unique within its net and never reused,
   carried by everything the firing causes.
7. Each transition keeps running totals of its firings: reserved at
   their first moment, launched, landed and failed, each firing once
   however many tries it makes. A firing that does not wait for its
   launch counts as reserved and launched together. A net's counts are
   the sums over its own transitions.

   A net's summary counts the firings reserved, in flight and between
   tries in it and every net inside it, and the abandoned functions of
   its tree. Until a firing ends, a net whose token it took counts where
   the token was taken from.
8. A transition may declare that its firings wait for their launch. A
   firing chosen for it is then reserved: it has its id and holds its
   tokens and room, but takes no thread, runs no time limit and does not
   start its transition function.

   It is launched on request, the oldest or one named by id, and may be
   handed a value: nothing, true or false, a finite number or a text.
   The parameters the function names are read at the launch. While its
   transition is switched off it is not launched and stays reserved. It
   may be cancelled, named the same way, its transition switched on or
   off.
9. A reservation counts against auto-concurrency, holds back nothing of
   lower priority until its launch, and is never timed out or waited
   for: a net with only reservations left is at rest.
10. Where a transition has one, its own function, its transition
    function, is handed what its arcs take and read, of an amount the
    number and the place's level (`quantitative-places.md` 27), the
    parameters it names and, if it asks, its firing: its id, the instant
    of its first launch, its due instant and deadline if any, the real
    time left, whether it was abandoned, and its launch value.
11. A transition function reads the net only through what it is handed,
    and what it produces reaches the net only through its output arcs
    and its reach (`nets-inside-nets.md`). It must change nothing inside
    a token it was handed: if the firing fails, a change that reaches
    the token in the net is not undone, nor is anything done outside the
    net.
12. A transition function may hand back a note, a text saying what the
    firing meant. It is told only if the firing lands, and nothing in a
    net reads it.

Drawn: `waits for launch` in the transition's box.

## Threads, tasks and the real-time limit

13. A transition function runs on a thread of its own unless it is async
    or its transition declares it inline. Each try of an inline one runs
    on the thread of the call that launches it, and the firing has
    landed, failed or gone between tries before that call answers. A
    firing of a transition with no transition function
    (`quantitative-places.md` 39) takes no thread and lands as an inline
    one does: within the call that launches it, in a step after the
    step's last launch. Where a function needs a thread and the machine
    gives none, the launch is refused before anything is taken.
14. A transition function may be async: its call gives work for an
    executor to run to its end, rather than a value (`in-python.md` 21,
    `in-rust.md` 14). Each try runs as a new task of the executor in
    force at its launch, handed its tokens afresh, which it may hold
    across its waits. The function begins at the task's first step, and
    the task only hands its result to the net.

    An async function declared inline is refused when the net is built.
    A launch with no executor, or whose executor refuses the task, is
    refused before anything is taken, saying why: a named fire is
    refused, and an unnamed fire, a step and a run end with that error.
    A reservation needs no executor until its launch.
15. Every call of a transition function on a thread of its own counts
    against the thread limit of its tree, in one count, the threads in
    use, over the outermost net and every net inside it. It counts from
    the launch of its try until the net records that its firing landed
    or failed, or that the try failed; an abandoned function's counts
    until its return is told (rule 19). So the count changes only at a
    moment the net tells, and every reading of it, a runner's included,
    says the same. An inline or async firing takes no thread of the
    library's and counts only against its transition's auto-concurrency.

    The limit is a whole number of 1 or more. The one a call states is
    in force in the whole tree until another is stated; one below the
    threads in use stops nothing that runs. A call that states none goes
    by the one in force or, where none was ever stated, by 16 on every
    machine. One call states the limit and launches nothing. A net taken
    out of its tree with its token forms a tree of its own, in which
    none has been stated.

    A firing launches only when its function fits within the limit.
    Otherwise a fire that names its transition is refused, and in a step
    or a run the transition waits, firable, its tokens in their places.
    Where the machine gives no thread while a function on a thread
    counts against the limit, no function
    that needs one fits in the tree until the net next records how a try
    on a thread ended.
16. A transition may declare how many calls of its transition function
    count as one thread, a whole number of 1 or more, 1 unless declared.
    Each still runs on a thread of its own, so more threads may run than
    are counted. A number above 1 for an inline or async function is
    refused when the net is built.
17. Every firing has a real-time limit, its transition's, else its
    net's, else five minutes, counted afresh from the launch of each
    try. A try whose transition function has not returned when the limit
    is reached fails as timed out, and its firing with it where no try
    remains (rule 25): a function on a thread is abandoned, its result
    and every change it asks of its tree refused, and an async one is
    stopped (rule 18).

    A net an abandoned function built is of a tree of its own, to
    change, fire and read, since nothing the function returns lands, and
    no net of its tree moves into it (`nets-and-tokens.md` 7). Nothing
    stops a function on a thread that touches no net: it asks its firing
    whether it was abandoned (rule 10).

    A change to its tree a function asks once the limit, or its deadline
    (`time.md` 17), has passed is refused at once, as an abandoned
    function's is, though no call has noticed. The firing fails by that
    limit, and the refusal, which the function went on from, is not
    told.

    A function on a thread has begun once its firing launches. One whose
    thread has not yet called it when its firing ends never runs, and is
    abandoned until its thread lets go of it, which counts as its
    return.

    An inline function, and an async one that blocks the thread the net
    is called on, cannot be cut off: each fails as timed out when it
    returns late, its result refused. Any function that fails late fails
    as timed out too, its own failure told after it (rule 20).
18. When a firing ends with its async transition function unfinished, by
    its real-time limit, its deadline (`time.md` 17) or a cancel, the
    call that notices stops the function; no timer of the library's own
    does (`in-python.md` 22, `in-rust.md` 17). While a stopped
    function's code may still run it is abandoned; once it cannot,
    nothing is, and its failure says nothing runs on. The tokens it was
    handed stay in use until its task has let go of them, also between
    tries, and come free at a call on the net.

    An async function stopped by anything other than the library, its
    task cancelled by the program, its executor shut down or letting go
    of it, or its loop closed, fails its firing as cancelled at the next
    call that lands, whatever tries remain; no cancel was asked for, so
    it ends a run (rule 4). Where the firing's real-time limit or
    deadline had passed before that stop, the firing fails by it
    instead, as for any late ending (rule 20), whatever tries remain and
    whether or not its task has had a turn since. The cancellation is
    told after it, and its transition is switched off where declared
    (rule 28).
19. While a function is abandoned, no firing launches in any net of its
    tree, a due try included, and a fire, a step or a launch there is
    refused, naming the function.

    A run that would launch there ends with that error, naming each such
    function whose transition does not declare that a failure switches
    it off (rule 28). Where every one does, the run waits for their
    return, as for a firing in flight, and carries on, or ends at the
    instant it was given on a clock that moves (`time.md` 21). A wait
    for a firing whose try is due there, and a fire that waits for its
    end, do as a run does.

    Where an abandoned function's return is told, it tells what the
    function failed with once abandoned. A write refused only because it
    was abandoned, which it went on from, is not told again, nor is one
    refused for its own fault once its firing had ended, the write of an
    ended firing.

Drawn: `10 per thread` in the transition's box, where not 1.

## Failure

20. A firing fails when:

    - its transition function fails, or its real-time limit is reached,
      on its last try (rule 25);
    - its result cannot be placed;
    - it is cancelled;
    - it passes its deadline on the net's clock;
    - its wait between tries fails (`time.md` 23);
    - what a later try is handed cannot be copied as that try launches
      (`in-python.md` 5, `in-rust.md` 1).

    Where a firing or a try fails twice, as when a change its transition
    function made is refused and the function then fails, the first is
    its failure and the second is told after it. Its real-time limit,
    its deadline and a cancel go first, whenever a call looks, and the
    earlier of the function's failures follows. A failing wait between
    tries goes first too (`time.md` 23), and so does a copy that fails
    as a later try launches, the try that failed before it told after
    it.
21. A failed firing lands nothing. Every token it took goes back to its
    place with its id, where it stood in order of arrival.
22. A failure is the firing's outcome, not an error of a fire, step,
    launch or wait; a run it ends (rule 4) ends with it as its error. A
    guard, filter, priority, selector or binding function that fails
    does so before the firing it was choosing takes any token: that
    firing is not recorded, and the caller gets the error once what the
    call launched before it has landed or is left in flight (rule 2).
23. Cancelling a net's firings, and those of every net inside it, goes
    in this order:

    - It lands what has returned and fails what is out of time and each
      firing whose wait between tries has failed (`time.md` 23), in a
      net a firing holds once the cancel has ended that firing.
    - It asks the cancel of every other firing reserved, between tries
      or in flight there, before it ends any.
    - It ends those as cancelled and no others: a firing another call
      launches after the asking stays, in whichever net it is. A
      function still running on a thread is abandoned, and an async one
      stopped (rule 18).

    In a net such a function keeps, or a firing launched since holds,
    the cancel ends nothing: what it asked there never launches, and
    ends as cancelled once the net is let go (`nets-inside-nets.md` 20).
    The cancel launches no try, in the nets it cancels or in the nets
    around them; the tries due there wait for the next call that lands.

    It hands back each firing it ended or whose cancel it asked, except
    one that another cancel or a catch-up ended and hands back: first
    those that landed or failed before the cancel, then the others, each
    net's in the order launched.

    Cancelling a run lands nothing first: a firing whose function had
    failed fails with that failure, and one out of time by its limit.
    Once a firing's cancel is asked, whichever call lands it ends it as
    the cancel would and launches no try of it: its result refused, its
    tokens back, and its function's own failure told after the cancel.
    Until then it says so wherever it is listed.

## Tries

24. A transition may declare:

    - its tries, how many times a firing's transition function may be
      started, 1 by default;
    - the wait between them (`time.md` 23), by default one that doubles
      from 1 second;
    - that a failure switches it off (rule 28), by default not.

    Each is its own, else its net's, else the default. Refused when the
    net is built: tries that are not a whole number of 1 or more, and a
    wait declared on a transition of 1 try or on a net none of whose
    transitions has more.
25. A transition function that fails, or whose real-time limit is
    reached, while tries remain fails only its try: the same firing
    tries again, with its id, tokens, binding and launch value. A failed
    try leaves nothing behind: nothing it produced is placed, what it
    wrote into a carried net is not kept, and the next try is handed its
    tokens as the first was. A failed try that another follows is told,
    and so is each later try's launch.

    A cancel, a passed deadline and a result that cannot be placed fail
    the firing whatever tries remain, also where told after another
    failure of the try (rule 20). Where its last try fails, that failure
    is the firing's.
26. Between tries the firing is as a firing reserved (rules 8, 9): it
    holds its tokens and room, takes no thread, runs no transition
    function and no real-time limit, counts against auto-concurrency,
    holds back nothing of lower priority, is cancelled by its id, and
    whatever is refused while a firing is reserved is refused, the
    refusal saying that the firing is between tries. It holds what it
    took until it lands, fails for good or is cancelled. It differs from
    a reservation in three ways:

    - its next try is due at an instant (`time.md` 24);
    - its deadline still holds (`time.md` 17);
    - it is not launched on request: a launch that names it is refused,
      and a launch or a cancel of a transition's oldest reservation
      passes it by.
27. A firing's next try launches in a call that lands (rule 2) and finds
    it due, before anything new is chosen: the earliest due first, then
    from the outermost net down, then the lower firing id. It launches
    as a reservation does (rule 8), the parameters its function names
    read then. It is its firing carrying on, not a new launch: a run at
    its limit on launches (rule 4) still launches each try due in its
    tree, until none is due that can launch. It waits, due:

    - while its transition is switched off;
    - while its function does not fit (rule 15);
    - while nothing may launch in its net (rule 19,
      `nets-inside-nets.md` 5 and 21);
    - in a run past its instant (`time.md` 21).

    Where the machine gives no thread for it while no function on a
    thread counts against the limit (rule 15), the call or run that
    would launch it ends with that error, and
    the firing stays between tries, its try due. That call or run
    launches none of the tries due after it, even one that needs no
    thread.

    A fire, step, launch, catch-up or cancel of one firing looks once
    for tries due, before anything of its own: a try that comes due, or
    free to launch, after that waits for the next call that lands. A
    wait and a run look again as they go on: a run that fires one firing
    at a time until none is due, before it chooses each new firing, and
    a concurrent run as its round orders (rule 4). But where a try of an
    inline firing fails and its next is due at that instant, no wait
    between them, the call that ran it runs the next straight away,
    before any other, whether it launched the firing or found its try
    due. A step does so once each inline firing it launched has ended
    its first try.

    A wait for the firing's end, and a fire that waits for it, wait
    through its tries on a clock that moves. On one that stands still
    they answer with it between tries, unless its try is due and waits
    for a thread or an abandoned function (rule 19).
28. A transition may declare that a failure switches it off. A firing of
    it that fails, a cancel excepted, then switches it off in the same
    change, once the failure is told; that failure counts as failed but
    ends no run (rule 4). The transition stays off until switched on
    from outside (`from-outside.md` 6, 7). Its other firings in flight
    carry on; those reserved or between tries wait until then.

Drawn: in the transition's box, where it has more than one try, a row
`tries 3,` and the wait: `at once` for after 0, `waits 30s`,
`waits 1s doubling`, `waits until every 5min`,
`waits until daily at 08:00 +01:00`, or `waits` and a designer's wait by
its name, a net parameter in angle brackets: `waits <pause>`; and a row
`switched off when failed` where a failure switches it off.

## Batch firing

29. A transition may declare that it fires in batches: `batch`, a least
    `batch_at_least`, 1 unless declared, and a most `batch_at_most`, any
    unless declared. Each bound is a whole number from 1 to 2^63 - 1,
    the most times a firing may be (`quantitative-places.md` 45), and
    never a net parameter. Either bound alone declares batch firing.

    A batch firing does its transition several times as one firing: it
    takes and puts what that many single firings would, with one id, one
    call of the function, one result, one landing or failure and one
    real-time limit. It counts once against auto-concurrency and in the
    totals (rule 7). A try that fails tries the whole again, with the
    same tokens and the same number of times.
30. `times`, how many times, is how often the search finds a binding
    (`enabling.md` 3), each made with what the earlier times take set
    aside and their room reserved, stopping at the most. A time that
    would leave an arc that reads all fewer than its `at least` is no
    binding. How many times its amounts fit is worked out from the
    places' limits and not time by time, and the fewer of the two counts
    (`quantitative-places.md` 45). `times` is reckoned at the firing's
    first moment and fixed from then.

    A guard and a filter are asked of each time on its own, handed what
    a single firing would hand them. A priority that is a function is
    asked of the first time's binding, with the amounts of one time, an
    arc that reads all or surveys an amount as the firing reads it.
31. A batch transition whose `times` would be below its least is not
    enabled, in every sense (`places.md` 13). Where a limit holds it
    there, a refusal to fire it names the place and the limit, with the
    numbers of a firing of the least. One whose least fits only with
    tokens in use is enabled and waits for a free token (`enabling.md`
    8).
32. The input arcs of a batch firing:

    - An arc that takes a fixed amount hands the function the whole of
      it, `times` times its own.
    - An arc that takes a number hands the function a list of `times`
      times its weight, in the order of the times: the first time's
      tokens, then the second's.
    - A read arc reads once for the firing: its tokens are those of the
      first time, which no later time takes. Every later time is a
      binding with those same tokens, and the function is handed what a
      single firing reads. One of a fixed amount reads that once.
    - An arc that reads all, or surveys an amount, reads once, what is
      left after every time has taken, and its `at least` holds then.
    - An inhibitor arc is judged once, at the firing's first moment.
33. An output arc's numbers are for one time, and the firing carries
    `times` of them:

    - an exact count c: `times` times c;
    - a range, along an arc that passes on too: `times` times its least
      to `times` times its most, each where it is a fixed number;
    - "as many as X", as a count or as a most, and the count or the most
      that an arc that passes on X leaves undeclared: what X took in the
      whole firing.

    The function gives a list along every output arc.
34. Refused when the net is built, on a batch transition:

    - a bound that is not a whole number from 1 to 2^63 - 1, and a least
      above the most;
    - an arc that takes all;
    - a reach entry;
    - a binding function;
    - an amount that an arc names or leaves to the transition function,
      and a guard that names an arc of an amount;
    - an arc that takes a number of tokens and declares no list;
    - no arc that takes a number of tokens or a fixed amount;
    - the standard guard "same key" on any arcs except two that take a
      list of 1, or one such with a read arc of one token that declares
      no list.
35. `times` is told with the firing's first moment, wherever a firing
    reserved, between tries or in flight is listed, in the log, and to
    the function where it asks for its firing (rule 10). A firing of any
    other transition has none.

Drawn: a row in the transition's box, `batch`, or with a bound
`batch 5..any`, `batch 1..10`, `batch 5..10`. Its arcs draw their
numbers for one time.
