# Firing

Which transitions may fire, and which is chosen, is in `enabling.md`.

## Fire, step and run

1. Fire launches one transition: the one named, or the net's choice. A
   step launches a maximal step: of the transitions firable when it
   starts, every firing that can start now, a timed transition once, the
   selector asked again after each launch. A launch lets nothing new into
   the step.
2. Fire and step answer at launch unless asked to wait for the end; an
   inline firing, and a firing a fire launches in a net inside, have
   landed by then, or wait between tries. A fire, a step, a launch, a
   wait, a catch-up or a cancel that fails first lands what it launched,
   a later try among it, whose function has returned, waits for none
   still running and launches nothing more, and its error tells beside
   it each firing it launched so that failed. A net changes only inside
   a call on a net of its tree, or a run. A fire, a step, a launch, a
   wait, a catch-up and a cancel first land what has returned and fail
   what is out of time in every net of their tree, from the outermost
   down, but in a net whose token a firing has (`nets-inside-nets.md`
   20), then launch the tries due there (rule 27); a run's round lands
   and fails so before anything else. A write, a load and a setting
   land, fail and launch nothing.
3. A firing by name asks of the other transitions only those whose
   priority could be above its own. One that cannot launch is refused
   with the reason, and nothing is launched or reserved.
4. A net is at rest when nothing more will happen in it without an input
   from outside. A run that is not meant to go on until stopped, and has
   no instant to run until (`time.md`), ends at a limit it was given or
   once nothing it can launch or land remains. A run on a net inside
   another that ends while all it would launch waits for a thread that a
   firing outside that net has is not at rest, and says so (`time.md`
   20). Given a number of launches past which it fails, it fails only as
   it is about to launch one more, in its net or a net inside, naming
   that transition and where its net is: never for a transition that
   waits for a free token or a thread, is outranked, is held still or is
   not due, nor for a firing reserved. A run about to end or to sleep
   (`time.md` 21) asks nothing again: it rests on its round's answers
   (`nets-and-tokens.md` 14). A run lands every firing in flight in its
   net and in every net inside it, whoever launched it. While it goes, a
   firing that fails there ends it, whoever launched or landed the
   firing, unless a cancel that was asked for, or that an arc declares,
   failed it, or its failure switched its transition off (rule 28): the
   run launches nothing more, lands what is in flight, and ends with the
   first such failure as its error.

## The life of a firing

5. A firing takes its tokens at its first moment: its reservation, or
   else its launch. It is in flight from its launch until it ends, but
   for its waits between tries (rule 26), and ends by landing, when its
   outputs are placed, or by failing; a reserved firing may fail before
   its launch.
6. Every firing has an id, unique within its net and never reused,
   carried by everything the firing causes.
7. Each transition keeps running totals of its firings: reserved at
   their first moment, launched, landed and failed, each firing once
   however many tries it makes. A firing that does not wait for its
   launch counts as reserved and launched together. A net's counts are
   the sums over its own transitions. A net's summary counts the firings
   reserved, in flight and between tries in it and every net inside it,
   and the abandoned functions of its tree; a net whose token a firing
   took counts where the token was taken from until that firing ends.
8. A transition may declare that its firings wait for their launch. A
   firing chosen for it is then reserved: it has its id and holds its
   tokens, but takes no thread, runs no time limit and does not start its
   transition function. It is launched on request, the oldest or one
   named by id, and may be handed a value: nothing, true or false, a
   finite number or a text. The parameters the function names are read at
   the launch. While its transition is switched off it is not launched
   and stays reserved. A reservation named the same way may be cancelled,
   its transition switched on or off.
9. A reservation counts against auto-concurrency, holds back nothing of
   lower priority until its launch, and is never timed out or waited for:
   a net with only reservations left is at rest.
10. A transition's own function, its transition function, is handed what
    its arcs take and read, the parameters it names and, if it asks, its
    firing: its id, the instant of its first launch, its due instant and
    deadline if any, the real time it has left, whether it was abandoned,
    and its launch value.
11. A transition function reads the net only through what it is handed,
    and what it produces reaches the net only through its output arcs and
    its reach (`nets-inside-nets.md`). It must change nothing inside a
    token it was handed: a change that reaches the token in the net is
    not undone if the firing fails.
12. A transition function may hand back a note, a text saying what the
    firing meant. It is told only if the firing lands, and nothing in a
    net reads it.

Drawn: `waits for launch` in the transition's box.

## Threads, tasks and the real-time limit

13. A transition function runs on a thread of its own unless it is
    inline or async. A transition may declare its function inline: each
    try then runs on the thread of the call that launches it, and the
    firing has landed, failed or gone between tries before that call
    answers. Where a function needs a thread and the machine gives none,
    the launch is refused before anything is taken.
14. A transition function may be async: its call gives work for an
    executor to run to its end, rather than a value (`in-python.md` 21,
    `in-rust.md` 14). Each try runs as a new task of the executor in force
    at its launch, handed its tokens afresh, which it may hold across its
    waits; the function begins at the task's first step, and the task
    only hands its result to the net. An async function declared inline
    is refused when the net is built. A launch with no executor, or whose
    executor refuses the task, is refused before anything is taken,
    saying why: a named fire is refused, and an unnamed fire, a step and
    a run end with that error. A reservation needs none until its launch.
15. Every call of a transition function on a thread counts against the
    thread limit of its tree, in one count, its threads in use, over the
    outermost net and every net inside it: from the launch of its try
    until the net records how the try ended, its firing landed or failed
    or the try failed, and an abandoned function's until its return is
    told (rule 19). So the count changes only at a moment the net tells,
    and every reading of it, a runner's included, says the same. The
    limit a call states is in force in the whole tree until another is
    stated; a call that states none judges by it, and by 16 on every
    machine where none ever was. One call states the limit and launches
    nothing. A net taken out of its tree with its token forms a tree of
    its own, in which none has been stated. A firing launches only when
    its function fits within the limit; otherwise a fire that names its
    transition is refused, and in a step or a run the transition waits,
    firable, its tokens in their places. Where the machine gives no thread
    while a call counts, no function that needs one fits in the tree until
    the net next records how a try on a thread ended. An async firing
    takes no thread of the library's and counts against nothing but its
    transition's auto-concurrency.
16. A transition may count each call of its transition function as a
    share of a thread, so that several run for each thread counted; each
    still runs on a thread of its own. A share declared for an async
    function is refused when the net is built.
17. Every firing has a real-time limit, its transition's, else its
    net's, else five minutes, counted from its launch and afresh from
    each later try's. One whose transition function has not returned
    when that real time reaches the limit fails as timed out: a function
    on a thread is abandoned, its result and every change it asks of its
    tree refused, and an async one is stopped (rule 18). A net it built
    is of a tree of its own, to change, fire and read, since nothing it
    returns lands, and no net of its tree moves into it
    (`nets-and-tokens.md` 7). Nothing stops a function on a thread that
    touches no net: it asks its firing whether it was abandoned
    (rule 10). A change to its tree a function asks once the limit,
    or its deadline (`time.md` 17), has passed is refused at once, as an
    abandoned function's is, though no call has noticed; the firing
    fails by that limit, and the refusal, which the function went on
    from, is not told. A function on a thread has begun once its firing
    launches: one whose thread has not yet called it when its firing ends
    never runs, and is abandoned until its thread lets go of it, which
    counts as its return. An inline function, and an async one that
    blocks the thread the net is called on, cannot be cut off: each fails
    as timed out when it returns late, its result refused. A function that
    fails late fails as timed out too, a failure of its own told after it
    (rule 20).
18. When a firing ends with its async transition function unfinished, by
    its real-time limit, its deadline (`time.md` 17) or a cancel, the
    call that notices stops the function; no timer of the library's own
    does (`in-python.md` 22, `in-rust.md` 17). While a stopped
    function's code may still run it is abandoned; once it cannot,
    nothing is, and its failure says nothing runs on. The tokens it was
    handed stay in use until its task has let go of them, also where its
    try has gone between tries, and come free at a call on the net. An
    async function stopped by anything but the library, its task
    cancelled by the program, its executor shut down or letting go of
    it, or its loop closed, fails its firing as cancelled at the next
    call that lands, whatever tries remain; no cancel was asked for, so
    it ends a run (rule 4). Where the firing's real-time limit or its
    deadline had passed before the function was stopped so, that goes
    first, as for any late ending (rule 20): the firing fails by it,
    whatever tries remain, the cancellation told after it, whether or
    not its task has had a turn since, and its transition is switched
    off where declared (rule 28).
19. While a function is abandoned, no firing launches in its net, the
    nets around it or the nets inside any of them, a due try included,
    and a fire, a step or a launch there is refused, naming the function.
    A run that would launch there ends with that error, naming each such
    function whose transition does not declare that a failure switches it
    off (rule 28); where every one does, the run waits for their return,
    as for a firing in flight, and carries on, or ends at the instant it
    was given on a clock that moves (`time.md` 21). A wait for a firing whose
    try is due there, and a fire that waits for its end, do as a run
    does. Where an abandoned function's return is told, it tells what the
    function failed with once abandoned; a write refused only because it
    was abandoned, which it went on from, is not told again, nor is one
    refused for its own fault once its firing had ended, the write of an
    ended firing.

Drawn: `10 per thread` in the transition's box, where not 1.

## Failure

20. A firing fails when its transition function fails, or its real-time
    limit is reached, on its last try (rule 25), when its result cannot be
    placed, when it is cancelled, when it passes its deadline on the net's
    clock, when its wait between tries fails (`time.md` 23), or when what
    a later try is handed cannot be copied as that try launches
    (`in-python.md` 5, `in-rust.md` 1). Where a firing or a try fails
    twice, as when a change its transition function made is refused and
    the function then fails, the first is its failure and the second is
    told after it. Its real-time limit, its deadline and a cancel go
    first, whenever a call looks, and the earlier of the function's
    failures follows; a failing wait between tries goes first too
    (`time.md` 23), and so does a copy that fails as a later try launches,
    the try that failed before it told after it.
21. A failed firing lands nothing. Every token it took goes back to its
    place with its id, where it stood in order of arrival.
22. A failure is the firing's outcome, not an error of a fire, step,
    launch or wait; a run it ends (rule 4) ends with it as its error. A
    guard, filter, priority, selector or binding function that fails
    does so before the firing it was choosing takes any token: that
    firing is not recorded, and the caller gets the error once what the
    call launched before it has landed or is left in flight (rule 2).
23. Cancelling a net's firings, and those of every net inside it, lands
    what has returned and fails what is out of time and each firing
    whose wait between tries has failed (`time.md` 23), in a net a
    firing holds once the cancel has ended that firing. It then asks the
    cancel of every other firing reserved, between tries or in flight
    there, before it ends any, and ends those as cancelled and no
    others: a firing another call launches after that is not the
    cancel's, in whichever net it is, and stays. A function still
    running on a thread is abandoned, and an async one stopped (rule
    18). In a net such a function keeps, or a firing launched since
    holds, the cancel ends nothing: what it asked there never launches,
    and ends as cancelled once the net is let go (`nets-inside-nets.md`
    20). It launches no try, in the nets it cancels or in the nets
    around them; the tries due there wait for the next call that lands.
    It hands back each firing it ended or whose cancel it asked, but one
    that another cancel or a catch-up ended and hands back: first those
    that landed or failed before the cancel, then the others, each net's
    in the order launched. Cancelling a run lands nothing first: a
    firing whose function had failed fails with that failure, and one
    out of time by its limit. Once a firing's cancel is asked, whichever
    call lands it ends it as the cancel would and launches no try of it:
    its result refused, its tokens back, and its function's own failure
    told after the cancel.

## Tries

24. A transition may declare its tries, how many times a firing's
    transition function may be started, a whole number of 1 or more; the
    wait between them (`time.md` 23); and that a failure switches it off
    (rule 28). Each is its own, else its net's, else 1 try, a wait that
    doubles from 1 second, and no switch-off. Refused when the net is
    built: tries that are not a whole number of 1 or more, and a wait
    declared on a transition of 1 try or on a net none of whose
    transitions has more.
25. A transition function that fails, or whose real-time limit is
    reached, while tries remain fails only its try: the same firing tries
    again, with its id, tokens, binding and launch value. A failed try leaves
    nothing behind: nothing it produced is placed, what it wrote into a
    carried net is not kept, and the next try is handed its tokens as the
    first was. A cancel, a passed deadline and a result that cannot be
    placed fail the firing whatever tries remain, also where told after
    another failure of the try (rule 20); and where its last try fails,
    that failure is the firing's. A failed try that another follows is
    told, and so is each later try's launch.
26. Between tries the firing is as a firing reserved (rules 8, 9): it
    holds its tokens and room, takes no thread, runs no transition
    function and no real-time limit, counts against auto-concurrency,
    holds back nothing of lower priority, is cancelled by its id, and
    whatever is refused while a firing is reserved is refused. It differs
    from a reservation in three ways: its next try is due at an instant
    (`time.md` 24); its deadline still holds (`time.md` 17); and it is not
    launched on request: a launch that names it is refused, and a launch
    or a cancel of a transition's oldest reservation passes it by.
27. Its next try launches in a call that lands (rule 2) and finds it
    due, before anything new is chosen: the earliest due first, then
    from the outermost net down, then the lower firing id. It launches
    as a reservation does (rule 8), the parameters its function names
    read then, and waits, due, while its transition is switched off,
    while its function does not fit (rule 15), while nothing may launch
    in its net (rule 19, `nets-inside-nets.md` 5 and 21), and in a run
    past its instant (`time.md` 21). Where the machine gives no thread
    for it while no call counts (rule 15), the call or run that would
    launch it ends with that error, and the firing stays between tries,
    its try due. The tries due after it wait behind it, one that needs
    no thread included: that call or run launches none. A fire, a step,
    a launch, a catch-up and a cancel look for tries due once, before
    anything of their own: a try that comes due, or free to launch,
    after that waits for the next call that lands; a wait and a run look
    again as they go on. But where a try of an inline firing fails and
    its next is due at that instant, no wait between them, the call that
    ran it runs the next straight away, before any other, whether it
    launched the firing or found its try due; a step first lands every
    inline firing it launched. A wait for the firing's end, and a fire
    that waits for it, wait through its tries on a clock that moves; on
    one that stands still they answer with it between tries, unless its
    try is due and waits for a thread or an abandoned function (rule
    19).
28. A transition may declare that a failure switches it off. A firing of
    it that fails, a cancel excepted, then switches it off in the same
    change, once the failure is told; that failure counts as failed but
    ends no run (rule 4). The transition stays off until switched on from
    outside (`from-outside.md` 6, 7). Its other firings in flight carry
    on; those reserved or between tries wait until it is switched on.

Drawn: in the transition's box, where it has more than one try, a row
`tries 3,` and the wait: `at once` for after 0, `waits 30s`,
`waits 1s doubling`, `waits until every 5min`,
`waits until daily at 08:00 +01:00`, or `waits` and a designer's wait by
its name, a net parameter in angle brackets: `waits <pause>`; and a row
`switched off when failed` where a failure switches it off.

## Batch firing

29. A transition may declare that it fires in batches: `batch`, a least
    `batch_at_least`, 1 unless declared, and a most `batch_at_most`, any
    unless declared, each a whole number of 1 or more and never a net
    parameter. Either bound alone declares it. A batch firing does its
    transition several times as one firing: it takes what that many
    single firings would take and puts what they would put, with one id,
    one call of the function, one result, one landing or failure and one
    real-time limit, and it counts once against auto-concurrency and in
    the totals (rule 7). A try that fails tries the whole again, with
    the same tokens and the same number of times.
30. `times`, how many times, is how often the search finds a binding
    (`enabling.md` 3), each made with what the earlier times take set
    aside and their room reserved, stopping at the most. A guard and a
    filter are asked of each time on its own, handed what a single
    firing would hand them; a priority that is a function is asked of
    the first time's binding, an arc that reads all as the firing reads
    it. It is reckoned at the firing's first moment and fixed from then.
31. A batch transition whose `times` would be below its least is not
    enabled, in every sense (`places.md` 13). Where a limit holds it
    there, a refusal to fire it names the place and the limit, with the
    numbers of a firing of the least. One whose least fits only with
    tokens in use is enabled and waits for a free token (`enabling.md`
    8).
32. An arc that takes a number hands the function a list of `times`
    times its weight, in the order of the times: the first time's
    tokens, then the second's. A read arc reads once for the firing: its
    tokens are those of the first time, which no later time takes, every
    later time is a binding with those same tokens, and the function is
    handed what a single firing reads. An arc that reads all reads once,
    what is left after every time has taken, and its `at least` holds
    then. An inhibitor arc is judged once, at the firing's first moment.
33. An output arc's numbers are for one time, and the firing carries
    `times` of them: an exact count c carries `times` times c, a range
    `times` times its least to `times` times its most, and "as many as
    X" or an arc that passes on, what X took in the whole firing. The
    function gives a list along every output arc.
34. Refused when the net is built, on a batch transition: a bound that
    is not a whole number of 1 or more, and a least above the most; an
    arc that takes all; a reach entry; a binding function; an arc that
    takes a number and declares no list; no arc that takes a number; and
    the standard guard "same key" on any arcs but two that take a list of
    1, or one such with a read arc of one token that declares no list.
35. `times` is told with the firing's first moment, wherever a firing
    reserved, between tries or in flight is listed, in the log, and to
    the function where it asks for its firing (rule 10). A firing of any
    other transition has none.

Drawn: a row in the transition's box, `batch`, or with a bound
`batch 5..any`, `batch 1..10`, `batch 5..10`. Its arcs draw their numbers
for one time.
