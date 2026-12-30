# Firing

These rules say how firings start, run and end. Which transitions may
fire, and which one is chosen, is in `enabling.md`.

## Fire, step and run

### 1. Fire and step

**Fire.** A fire chooses one transition, either the one named or the
net's own choice, and launches a firing of it. If the transition
declares that its firings wait for their launch (rule 8), the fire only
reserves the firing: the transition function is not started.

**Step.** A step launches a maximal step. Of the transitions that are
firable when the step starts, it launches every firing that can start
now. A timed transition is launched once in a step.

- The net chooses again after each launch. It asks its selector again
  if the names on offer have changed.
- A launch lets nothing new into the step. A transition that becomes
  firable because of a launch is not part of the step.
- The step's inline firings land, fail or go between tries only after
  the step's last launch.

### 2. When a call answers, and what a call does first

**When a fire, a step or a launch answers.** A fire, a step and a
launch of a reserved firing answer at launch, unless the caller asks
them to wait for the end. This is the same for a firing of the net
itself and for a firing of any net inside it.

By the time the call answers, an inline firing has landed or failed,
or is between tries. A firing that is only reserved is not waited for:
the call answers with it reserved, even if the caller asked to wait
for the end.

**A net changes only inside a call or a run.** A net changes only
inside a call on a net of its tree, or inside a run.

**What a call does first.** A fire, step, launch, wait, catch-up or
cancel begins with these two actions:

1. It lands every firing whose function has returned, and fails every
   firing that is out of time. It does this in every net of its tree,
   from the outermost net down. It passes over a net whose token a
   firing has (`nets-inside-nets.md` 20).
2. It launches the tries that are due in those nets (rule 27). A call
   that cancels a net's firings does not do this (rule 23).

A landing judges once, as it begins, which functions have returned, in
every net of its tree. A function that returns while the landing goes
on is landed by the next landing.

- A firing that is out of time when the landing comes to it fails in
  that landing, whether or not its function has returned meanwhile.
- The return of an abandoned function is judged in the same way. A
  later look tells it, which can be the launching part of the same
  call.

A round of a run lands and fails in the same way before it does
anything else. It launches the tries due in every net of its tree once
it has taken its input.

A write, a load and a setting do none of this. They land nothing, fail
nothing and launch nothing.

**A call that itself fails.** If a fire, step, launch, wait, catch-up
or cancel itself fails, it launches nothing more, and it does not wait
for any function that is still running. What the call launched stays
launched, and what it reserved stays reserved. Before it gives its
error, it lands each firing it launched whose function had returned as
that landing began, later tries included. It reports the firings that
failed together with its own error. A run that fails reports them in
the same way.

### 3. Firing a transition by name

A fire that names its transition looks, among the other transitions,
only at those whose priority could be above the named transition's.

If the named transition cannot launch, the fire is refused with the
reason, and no firing of that transition is launched or reserved. The
refusal concerns the named transition only. By then the call has landed
what returned and launched the tries that were due, as every fire does
(rule 2).

### 4. A run

**At rest.** A net is at rest when nothing more will happen in it
without an input from outside.

**How a run fires.** A run fires one firing at a time. If it is asked
to, it instead fires concurrently, by rounds.

**A round of a concurrent run.** A round does the following in order:

1. It begins as rule 2 says: it lands, fails and launches the tries
   due.
2. It launches new firings.
3. It lands again.
4. It launches the tries due again.

**Where and how a round launches new firings.**

- It launches in the run's net, and in every net inside it where the
  run fires (`nets-inside-nets.md` 22).
- Each net launches a maximal step, by its own choices (rule 1).
- The nets take turns as the stepping rules order
  (`nets-inside-nets.md` 23). That rule puts the nets in three groups:
  the inner-first nets; the net itself and its take-turns nets; the
  outer-first nets. Within one group, the round goes from net to net
  until nothing more launches. A later group launches only in a round
  in which no earlier group launched anything.
- A timed transition is launched once in a round.

**When firings land in a round.** Between the round's first launch of
a new firing and its last, nothing lands and nothing fails. The result
of an inline firing, or its failure, is found only once every net has
launched. Firings land net by net, a net before the nets inside it.
Within a net they land by firing number, lowest first.

**Limits in a round.** The thread limit and the limit on launches count
over the whole tree. They are checked before each launch, in the order
in which the nets are visited.

**Waiting and rest.** Firings in different nets, and several firings in
one net inside, can be in flight together.

- The run waits for a function only when nothing in its tree can launch
  or land.
- The run is at rest only when nothing is in flight in its tree. Only
  then does it advance a clock that stands still (`time.md`).

**A run that fires one firing at a time.** Such a run chooses its next
firing only when both of these hold:

- no firing of its own net is in flight;
- no firing that the run launched in a net inside is in flight.

A net started on a runner fires in the same way. It waits for the
firing it launched last, and for every later try of any firing, whoever
launched that firing. It does not wait for the first try of a firing
that a request launched: it may fire while that first try is in flight.

**When a run ends.** A run that was given no instant to run until
(`time.md`), and that is not meant to go on until stopped, ends when it
reaches a limit it was given, or when nothing remains that it can
launch or land.

- **Commands after the limit on launches is spent.** Once a run has
  spent its limit on launches, it takes no further command that is
  given to it. The command whose launch spent the limit is the last one
  it takes. Later commands wait, in the order given, for the next run
  (`from-outside.md` 7).
- **A run on a net inside another net.** Such a run can end while
  everything it would launch waits for a thread that a firing outside
  that net is using. Such a run is not at rest, and says so
  (rule 36).
- **No function is asked again.** A run that is about to end, or to
  sleep (`time.md` 21), asks no function again. It relies on the
  answers of its last round (`nets-and-tokens.md` 14).

**A number of launches past which a run fails.** A run can also be
given a number of launches past which it fails. This is a separate
setting from the limit on launches at which a run ends.

- It counts every launch made while the run goes, in the run's net and
  in every net inside it, whoever made the launch. The count starts
  from none at each run. A caller that wants a count across several
  runs keeps that count itself.
- A launch made while no run goes is counted by no run.
- The run fails by it only when it is about to launch one more firing,
  in its net or in a net inside. The failure names that transition and
  says where its net is.
- The run never fails by it for a firing that is reserved, nor for a
  transition that waits for a free token or a thread, is outranked, is
  held still, or is not due.

**A failure during a run.** A run lands every firing in flight in its
net and in every net inside it, whoever launched the firing. If a
firing fails there during the run, whoever launched or landed it, the
run ends: it launches nothing more, lands what is in flight, and ends
with the first such failure as its error.

Two kinds of failure do not end a run:

- a failure caused by a cancel that was asked for, or that an arc
  declares;
- a failure that switched its transition off (rule 28).

**A net that an abandoned function keeps.** A firing in flight in a net
that an abandoned function keeps (`nets-inside-nets.md` 20) cannot land
until that function returns.

- A run that ends before the return leaves the firing in flight. The
  first call that lands after the return lands it.
- A run that goes on waits for the return.

## The life of a firing

### 5. The life of a firing

- **First moment.** A firing takes its tokens at its first moment. Its
  first moment is its reservation or, if it is not reserved, its
  launch.
- **In flight.** A firing is in flight from its launch until it ends,
  except while it is between tries (rule 26).
- **End.** A firing ends by landing or by failing. It lands when its
  outputs are placed. A reserved firing can fail before its launch.

### 6. Firing ids

Every firing has an id, its firing number. The id is unique within its
net and is never reused. Everything the firing causes carries the id.

### 7. Counts of firings

**Totals for each transition.** Each transition keeps four running
totals of its firings: reserved, launched, landed and failed. A firing
is counted as reserved at its first moment. Each firing is counted once
in a total, however many tries it makes. A firing that does not wait
for its launch is counted as reserved and launched at the same time.

A net's counts are the sums over its own transitions.

**A net's summary.** A net's summary counts the firings that are
reserved, in flight and between tries in the net and in every net
inside it. It also counts the abandoned functions of its tree. Until a
firing ends, a net whose token the firing took is counted where the
token was taken from.

### 8. A transition whose firings wait for their launch

A transition can declare that its firings wait for their launch. A
firing chosen for such a transition is reserved.

A reserved firing has its id, and holds its tokens and its room. It
uses no thread, no time limit runs for it, and its transition function
is not started.

**Launching a reserved firing.** A reserved firing is launched on
request.

- The request launches the transition's oldest reservation, or the one
  named by id.
- The request can hand the firing a launch value: nothing, true or
  false, a finite number, or a text.
- The parameters that the transition function names are read at the
  launch.
- While the transition is switched off, a reserved firing is not
  launched. It stays reserved.

**Cancelling a reserved firing.** A reserved firing can be cancelled,
named in the same way, whether its transition is switched on or off.

### 9. What a reservation counts for

A reservation counts against auto-concurrency. It holds back no
transition of lower priority until its launch. It is never timed out
and never waited for, so a net that has only reservations left is at
rest.

### 10. What a transition function is handed

A transition's own function is its transition function. A transition
can have none (`quantitative-places.md` 39). A transition function is
handed:

- the tokens that its arcs take and read;
- for an amount, the number and the level of the place
  (`quantitative-places.md` 27);
- the parameters it names;
- its firing, if it asks for it.

The firing gives the function:

- the firing's id;
- the instant of its first launch;
- its due instant and its deadline, if it has them;
- the real time left;
- whether it was abandoned;
- its launch value.

### 11. What a transition function may read and change

A transition function reads the net only through what it is handed.
What it produces reaches the net only through its output arcs and its
reach (`nets-inside-nets.md`).

A transition function must change nothing inside a token that it was
handed. If such a change reaches the token in the net, the library does
not undo it when the firing fails (`in-python.md` 5, `in-rust.md` 4).
Nothing that the function did outside the net is undone either.

A net that the token carries is the one exception. The function may
change it through its reach (`nets-inside-nets.md` 11), and that change
is not kept if the try fails (rule 25).

### 12. A note

A transition function can hand back a note: a text that says what the
firing meant. The note is reported only if the firing lands. Nothing in
a net reads it.

**Drawn:** `waits for launch` in the transition's box.

## Threads, tasks and the real-time limit

### 13. Where a transition function runs

A transition function runs on a thread of its own, unless it is async
(rule 14) or its transition declares it inline.

**Inline.** Each try of an inline function runs on the thread of the
call that launches it. The firing has landed, failed or gone between
tries before that call answers.

**No transition function.** A firing of a transition with no transition
function (`quantitative-places.md` 39) uses no thread. It lands as an
inline firing does: within the call that launches it and, in a step,
after the step's last launch.

**No thread available.** If a function needs a thread and the machine
gives none, the launch is refused before the firing takes anything. A
firing that was reserved earlier stays reserved and keeps its tokens.

### 14. An async transition function

A transition function can be async. A call of an async function does
not give a value. It gives work that an executor runs to its end
(`in-python.md` 21, `in-rust.md` 14).

- Each try runs as a new task of the executor that is in force when the
  try launches.
- Each try is handed its tokens afresh. The function may keep hold of
  them across its waits.
- The function begins at the task's first step. The task does nothing
  else with the function's result except hand it to the net.

**Refusals.**

- An async function declared inline is refused when the net is built.
- A launch is refused if there is no executor, or if the executor
  refuses the task. It is refused before the firing takes anything,
  and the refusal says why. A named fire is refused. An unnamed fire, a
  step and a run end with that error. A firing that was reserved
  earlier stays reserved and keeps its tokens.
- A reservation needs no executor until its launch.

### 15. The thread limit

**What counts.** Every call of a transition function on a thread of its
own counts against the thread limit of its tree. There is one count,
the threads in use, for the outermost net and every net inside it.

- A call counts from the launch of its try until the net records that
  its firing landed or failed, or that the try failed.
- The call of an abandoned function counts until its return is reported
  (rule 19).

So the count changes only at a moment that the net reports, and every
reading of the count, a runner's included, gives the same number.

An inline firing and an async firing use no thread of the library's.
They count only against the auto-concurrency of their transition.

**The limit.** The limit is a whole number of 1 or more.

- A limit that a call states is in force in the whole tree until
  another limit is stated. A limit below the threads in use stops
  nothing that is running.
- A call that states no limit uses the one in force. If no limit was
  ever stated, the limit is 16, on every machine.
- One call states the limit and launches nothing.
- A net that is taken out of its tree with its token forms a tree of
  its own. No limit has been stated in that tree.

**A function that does not fit.** A firing launches only when its
function fits within the limit. If it does not fit:

- a fire that names the transition is refused;
- in a step or a run, the transition waits. It stays firable, and its
  tokens stay in their places.

**When the machine gives no thread.** If the machine gives no thread
while a function on a thread counts against the limit, no function that
needs a thread fits in the tree until the net next records how a try on
a thread ended.

### 16. Several calls counted as one thread

A transition can declare how many calls of its transition function
count as one thread. The number is a whole number of 1 or more, and it
is 1 unless declared. Each call still runs on a thread of its own, so
more threads can run than are counted.

A number above 1 for an inline or an async function is refused when the
net is built.

### 17. The real-time limit

Every firing has a real-time limit. It is the limit that its transition
declares; otherwise the limit that its net declares; otherwise five
minutes. The limit is counted afresh from the launch of each try.

**When the limit is reached.** If the transition function of a try has
not returned when the limit is reached, the try fails as timed out. If
the firing has tries left, it tries again. If no try remains, the
firing fails with the try (rule 25).

- A function on a thread is abandoned. The library refuses its result,
  and every change it asks of its tree.
- An async function is stopped (rule 18).

**What an abandoned function can still do.**

- A net that an abandoned function built belongs to a tree of its own.
  The function can change it, fire it and read it, because nothing the
  function returns lands. No net of the function's old tree can move
  into it (`nets-and-tokens.md` 7).
- Nothing stops a function on a thread that touches no net. Such a
  function can ask its firing whether it was abandoned (rule 10).

**A change asked after the limit has passed.** Once the real-time
limit, or the deadline (`time.md` 17), has passed, a change that the
function asks of its tree is refused at once, as an abandoned
function's change is. This holds even if no call has yet noticed that
the limit passed. The firing fails by that limit. The refusal itself is
not reported, because the function carried on after it.

**A function that its thread has not yet called.** A function on a
thread counts as begun as soon as its firing launches. If the firing
ends before the thread has called the function, the function never
runs. It counts as abandoned until its thread lets go of it, and that
counts as its return.

**Functions that cannot be cut off.** An inline function cannot be cut
off. Nor can an async function that blocks the thread the net is called
on. When such a function returns late, its try fails as timed out and
its result is refused.

Any function that fails late also fails as timed out. Its own failure
is reported after the timeout (rule 20).

### 18. Stopping an async function

A firing can end while its async transition function is unfinished: by
its real-time limit, by its deadline (`time.md` 17) or by a cancel. The
call that notices this stops the function. No timer of the library's
own stops it (`in-python.md` 22, `in-rust.md` 17).

- While any code of a stopped function can still run, the function is
  abandoned.
- Once none of its code can run, nothing is abandoned, and the firing's
  failure says that nothing runs on.
- The tokens that the function was handed stay in use until its task
  has let go of them. This holds between tries too. They become free at
  a call on the net.

**A function stopped by something other than the library.** An async
function can be stopped from outside the library: the program cancels
its task, its executor shuts down or lets go of it, or its loop is
closed.

- The firing fails as cancelled at the next call that lands. No further
  tries are made, even if some remain.
- No cancel was asked for, so this failure ends a run (rule 4).
- If the firing's real-time limit or deadline had passed before the
  function was stopped, the firing fails by that limit instead, as for
  any late ending (rule 20). This holds even if tries remain, and
  whether or not the task has had a turn since. The cancellation is
  reported after the limit, and the transition is switched off if it
  declares that a failure switches it off (rule 28).

### 19. While a function is abandoned

While a function is abandoned, no firing launches in any net of its
tree, not even a try that is due. A fire, a step or a launch in that
tree is refused, and the refusal names the function.

**A run.** A run that would launch in that tree ends with the same
error. The error names each abandoned function whose transition does
not declare that a failure switches it off (rule 28).

If every abandoned function's transition does declare that, the run
does not end. It waits for the functions to return, as it waits for a
firing in flight, and then carries on. On a clock that moves, it ends
at the instant it was given, if that comes first (`time.md` 21).

A wait for a firing whose try is due in that tree, and a fire that
waits for the end of such a firing, behave as a run does.

**When the return is reported.** The report of an abandoned function's
return says what the function failed with after it was abandoned. Two
kinds of refused write are not reported again:

- a write that was refused only because the function was abandoned,
  and after which the function carried on;
- the write of an ended firing: a write that was refused for a fault of
  its own after its firing had ended.

**Drawn:** `10 per thread` in the transition's box, if the number of
rule 16 is not 1.

## Failure

### 20. When a firing fails

A firing fails when:

- its transition function fails, or its real-time limit is reached, on
  its last try (rule 25);
- its result cannot be placed;
- it is cancelled;
- it passes its deadline on the net's clock;
- its wait between tries fails (`time.md` 23);
- what a later try is handed cannot be copied as that try launches
  (`in-python.md` 5, `in-rust.md` 1).

**Two failures.** A firing or a try can fail twice. For example, a
change that its transition function made is refused, and the function
then fails. The first failure is the failure of the firing or the try,
and the second is reported after it.

Some failures go first:

- the real-time limit, the deadline and a cancel, however late a call
  looks. The earlier of the function's own failures follows;
- a wait between tries that fails (`time.md` 23);
- a copy that fails as a later try launches. The failure of the try
  before it is reported after it.

### 21. What a failed firing leaves

A failed firing lands nothing. Every token it took is returned to its
place, with its id, at the position it had in the order of arrival.

### 22. A failure is an outcome, not an error of the call

A firing's failure is the outcome of the firing. It is not an error of
the fire, step, launch or wait. A run is the exception: a run that the
failure ends (rule 4) ends with the failure as its error.

A failure of a guard, filter, priority, selector or binding function is
different. Such a function fails before the firing that was being
chosen has taken any token. That firing is not recorded. The caller
gets the error once the firings that the call launched earlier have
landed or have been left in flight (rule 2).

### 23. Cancelling

A cancel of a net's firings also cancels the firings of every net
inside it. It proceeds in this order:

1. **It lands and fails.** It lands every firing whose function has
   returned. It fails every firing that is out of time, and every
   firing whose wait between tries has failed (`time.md` 23). In a net
   that a firing holds, it does this once the cancel has ended that
   firing. A function that returns while this goes on has not returned
   for the cancel: step 2 asks the cancel of its firing.
2. **It asks.** It asks the cancel of every other firing that is
   reserved, between tries or in flight in those nets. It asks all of
   them before it ends any.
3. **It ends.** It ends those firings as cancelled, and no others. A
   firing that another call launches after the asking stays, in
   whichever net it is. A function still running on a thread is
   abandoned, and an async function is stopped (rule 18).

**Nets in which the cancel ends nothing.** The cancel ends nothing in
a net that a function abandoned or stopped in step 3 keeps, or that a
firing launched since the asking holds. The firings whose cancel it
asked there never launch. They end as cancelled once the net is let go
(`nets-inside-nets.md` 20).

**No try is launched.** The cancel launches no try, neither in the nets
it cancels nor in the nets around them. The tries due there wait for
the next call that lands.

**What the cancel hands back.** The cancel hands back each firing that
it ended or whose cancel it asked. It leaves out a firing that another
cancel or a catch-up ended and hands back. The firings come in this
order: first those that landed or failed before the cancel, then the
others. Within each group, each net's firings come in the order in
which they were launched.

**Cancelling a run.** Cancelling a run lands nothing first. A firing
whose function had failed fails with that failure, and a firing that is
out of time fails by its limit.

**After a firing's cancel has been asked.** Whichever call lands the
firing ends it as the cancel would, and launches no further try of it.
Its result is refused and its tokens are returned. If its function
failed, that failure is reported after the cancel. Until the firing
ends, it is shown as having its cancel asked wherever it is listed.

## Tries

### 24. What a transition declares about tries

A transition can declare:

- its tries: how many times the transition function of one firing may
  be started. The default is 1;
- the wait between tries (`time.md` 23). The default is a wait that
  doubles from 1 second;
- that a failure switches the transition off (rule 28). The default is
  that it does not.

Each of the three is the transition's own value; otherwise its net's;
otherwise the default.

**Refused when the net is built:**

- tries that are not a whole number of 1 or more;
- a wait declared on a transition of 1 try;
- a wait declared on a net, if none of the net's transitions has more
  than 1 try.

### 25. A try that fails

If a transition function fails, or its real-time limit is reached,
while the firing has tries left, only the try fails. The same firing
tries again, with the same id, tokens, binding and launch value.

A failed try leaves nothing behind:

- nothing it produced is placed;
- what it wrote into a carried net is not kept;
- the next try is handed its tokens as the first try was.

A failed try that another try follows is reported, and so is the launch
of each later try.

**Failures that end the firing at once.** A cancel, a passed deadline
and a result that cannot be placed fail the firing. No further tries
are made, even if some remain. This holds also when such a failure is
reported after another failure of the same try (rule 20).

If the last try fails, its failure is the firing's failure.

### 26. Between tries

Between tries, a firing is treated as a reserved firing is (rules 8
and 9):

- it holds its tokens and its room;
- it uses no thread, its transition function does not run, and no
  real-time limit runs for it;
- it counts against auto-concurrency;
- it holds back no transition of lower priority;
- it is cancelled by its id;
- whatever is refused while a firing is reserved is refused while a
  firing is between tries, and the refusal says that the firing is
  between tries.

It holds what it took until it lands, fails for good or is cancelled.
If the abandoned function of its last try has not returned, a refusal
names both: the function, until it returns, and the firing. What a net
waits for says the same, and gives the function's hold as the state of
the holder. It is one firing, and is named once. A token that the
firing took is held by the firing alone.

It differs from a reservation in three ways:

- its next try is due at an instant (`time.md` 24);
- its deadline still applies (`time.md` 17);
- it is not launched on request. A launch that names it is refused. A
  launch or a cancel of a transition's oldest reservation passes it by.

### 27. When the next try launches

A firing's next try launches in a call that lands (rule 2) and that
finds the try due. Tries that are due launch before anything new is
chosen, in this order:

1. the earliest due first;
2. then from the outermost net down;
3. then the lower firing id.

A try launches as a reservation does (rule 8): the parameters that its
function names are read at that launch.

A try is its firing carrying on, not a new launch. So a run that has
reached its limit on launches (rule 4) still launches each try that is
due in its tree, until no try is due that can launch.

**When a due try waits.** A try that is due waits:

- while its transition is switched off;
- while its function does not fit within the thread limit (rule 15);
- while nothing may launch in its net (rule 19,
  `nets-inside-nets.md` 5 and 21);
- in a run that has passed the instant it was given (`time.md` 21).

**When the machine gives no thread for it.** If the machine gives no
thread for a due try while no function on a thread counts against the
limit (rule 15), the call or run that would launch the try ends with
that error. The firing stays between tries, with its try due. That call
or run launches none of the tries that are due after it, not even a try
that needs no thread.

**How often a call looks for tries that are due.**

- A fire, a step, a launch, a catch-up and a cancel of one firing each
  look once, before they do anything of their own. A try that becomes
  due, or becomes free to launch, after that look waits for the next
  call that lands.
- A wait and a run look again as they go on. A run that fires one
  firing at a time launches tries until none is due, before it chooses
  each new firing. A concurrent run looks as its round orders (rule 4).

**An inline try that fails with its next try due at once.** If a try of
an inline firing fails, and its next try is due at that same instant
because there is no wait between them, the call that ran the failed try
runs the next try immediately, before any other try. This holds whether
that call launched the firing or found its try due.

A step does this only after every inline firing that it launched has
ended its first try.

**Waiting for a firing's end.** A wait for a firing's end, and a fire,
a step or a launch that waits for the end, behave as follows:

- On a clock that moves, they wait through the firing's tries.
- On a clock that stands still, they answer while the firing is between
  tries. The exception is a try that is due and waits for a thread or
  for an abandoned function (rule 19): they wait for that try.
- A wait names a firing by its net and its id (rule 6). A wait that is
  asked of a net may name a firing of any net in that net's tree,
  wherever in the tree the firing's net now is.
- A wait for a firing that has already ended answers at once with what
  the firing came to. This holds also if the firing's net has since
  left the tree.
- A wait for a firing that has not ended is refused if the call cannot
  reach the firing's net: the net is in another tree, or the call is
  made on a net that a scope lends and the firing's net is around it
  (`in-rust.md` 19). The refusal says why.

### 28. A failure that switches its transition off

A transition can declare that a failure switches it off.

When a firing of such a transition fails for any reason except a
cancel, the transition is switched off in the same change, as soon as
the failure is reported. The failure counts in the failed total, but it
does not end a run (rule 4).

The transition stays off until it is switched on from outside
(`from-outside.md` 6, 7). Its other firings in flight carry on. Its
firings that are reserved or between tries wait until it is switched on
again.

**Drawn:** in the transition's box, if the transition has more than one
try, a row `tries 3,` followed by the wait:

- `at once`, for a wait of "after 0";
- `waits 30s`;
- `waits 1s doubling`;
- `waits until every 5min`;
- `waits until daily at 08:00 +01:00`;
- `waits` and the name of a designer's wait.

A net parameter is written in angle brackets, as in `waits <pause>`.

A transition that a failure switches off also has a row
`switched off when failed`.

## Batch firing

### 29. A transition that fires in batches

A transition can declare that it fires in batches, with `batch`. It can
declare a least, `batch_at_least`, which is 1 unless declared, and a
most, `batch_at_most`, which is any unless declared.

- Each bound is a whole number from 1 to 2^63 - 1. No firing can be
  more times than 2^63 - 1 (`quantitative-places.md` 45).
- A bound is never a net parameter.
- Declaring either bound alone declares batch firing.

**What a batch firing is.** A batch firing does its transition several
times as one firing. It takes and puts what that many single firings
would. It has one id, one call of the transition function, one result,
one landing or failure, and one real-time limit. It counts once against
auto-concurrency and once in the totals (rule 7).

If a try fails, the whole batch is tried again, with the same tokens
and the same number of times.

### 30. `times`

`times` is the number of times that a batch firing does its transition.
It is the smaller of two numbers (`quantitative-places.md` 45):

- **For tokens:** the number of times that the search finds a binding
  (`enabling.md` 3). Each search is made with the tokens of the earlier
  times set aside and their room reserved. The search stops at the
  batch's most. A time that would leave an arc that reads all with
  fewer tokens than its `at least` is not a binding.
- **For amounts:** the number of times that the amounts fit. This is
  worked out from the limits of the places, not time by time.

`times` is worked out at the firing's first moment, and is fixed from
then on.

**What the functions are asked.**

- A guard and a filter are asked about each time on its own. They are
  handed what a single firing would hand them. For an arc that reads
  all, a guard is handed what that time would leave for the arc to
  read.
- A priority function is asked about the binding of the first time,
  with the amounts of one time. For an arc that reads all, or that
  surveys an amount, it is handed what the firing reads (rule 32).

### 31. A batch that is too small

A batch transition whose `times` would be below its least is not
enabled, in every sense (`places.md` 13).

- If a limit of a place is what keeps `times` below the least, a
  refusal to fire the transition names the place and the limit. It
  gives the numbers of a firing of the least.
- If the least fits only with tokens that are in use, the transition is
  enabled and waits for a free token (`enabling.md` 8).

### 32. The input arcs of a batch firing

| The arc | What it does in a batch firing |
| --- | --- |
| takes a fixed amount | hands the function the whole amount: `times` times the arc's own amount |
| takes a number of tokens | hands the function a list of `times` times its weight, in the order of the times: the tokens of the first time, then those of the second, and so on |
| reads a number of tokens (a read arc) | reads once for the whole firing. Its tokens are those of the first time, and no later time takes them. Every later time is a binding with those same tokens. The function is handed what a single firing reads |
| reads a fixed amount | reads that amount once |
| reads all, or surveys an amount | reads once: what is left after every time has taken. Its `at least` is checked against that |
| inhibits | is checked once, at the firing's first moment |

### 33. The output arcs of a batch firing

The numbers that an output arc declares are for one time. The firing
carries `times` of them:

| The arc declares | The firing carries |
| --- | --- |
| an exact count c | `times` times c |
| a range (also on an arc that passes on) | from `times` times its least to `times` times its most, for each bound that is a fixed number |
| "as many as X", as a count or as a most | what X took in the whole firing |
| nothing for its count or its most, on an arc that passes on X | what X took in the whole firing |

The transition function gives a list along every output arc of tokens.
It gives no result along an arc that puts a fixed amount
(`arcs.md` 15).

### 34. Refused on a batch transition when the net is built

When the net is built, the library refuses these on a batch transition:

- a bound that is not a whole number from 1 to 2^63 - 1;
- a least above the most;
- an arc that takes all;
- a reach entry;
- a binding function;
- an amount that an arc names, or that an arc leaves to the transition
  function;
- a guard that names an arc of an amount;
- an arc that takes a number of tokens and declares no list;
- a transition with no arc that takes a number of tokens or a fixed
  amount;
- the standard guard "same key" on any arcs other than two arcs that
  each take a list of 1, or one such arc with a read arc of one token
  that declares no list.

### 35. Where `times` is reported

`times` is reported with the firing's first moment. It is also reported
wherever a firing that is reserved, between tries or in flight is
listed, and in the log. The transition function is given it if it asks
for its firing (rule 10).

A firing of a transition that does not fire in batches has no `times`.

**Drawn:** a row in the transition's box: `batch`, or with a bound
`batch 5..any`, `batch 1..10` or `batch 5..10`. The arcs of a batch
transition are drawn with their numbers for one time.

## The end of a run

### 36. Why a run ended

A run's summary says why the run ended. It tells every reason that
the run knows to hold. One of them is the primary reason: the first
that holds in this order.

1. Its instant was reached: the clock reads the instant, or has
   passed it.
2. It was stopped.
3. Its limit on launches was reached.
4. It waits for something that it cannot bring about itself.
5. The horizon was reached (`time.md` 25): the clock reads it, or the
   horizon keeps the run from moving the clock at all.
6. Nothing is left for it to do, and it waits for nothing.

A run ends only for one of these reasons, or with an error. A run that
fails or is cancelled gives its error.

The summary says that the nets are at rest only under reason 6. A net
that waits for the clock (`time.md` 20), or that has only reservations
left (rule 9), is told under reason 4, with what it waits for.

**What reason 4 covers.** Everything of the kinds that `time.md` 20
lists, and two more:

- an abandoned function that has not returned (rule 19);
- a firing in flight in a net that an abandoned function keeps
  (rule 4).

A thing that is due later than the clock's reading counts under
reason 4 only for a run that was given no instant. A run that was
given an instant moves the clock itself, so its reason is then 1 or 5.

**Everything is named.** For reason 4 the summary names every thing
that the run waits for, and for each what holds it back, where the
run knows it:

- the firing that holds its net, or that uses its token, its amount
  or its thread;
- that it is in a net where the run does not fire, and why;
- that it is outranked;
- the abandoned function.

A run can reach its instant while something that was due by then has
not launched. The primary reason is then 1, and the summary names
everything that is outstanding in the same way.

A thing is named once. A thing that has an instant is named with its
instant, and what it waits for besides stands with what holds it
back. A recheck that is due later is named only if it comes sooner
than everything else that is due later.

**The order of the names.**

1. Things that have an instant come first, the earliest first. At one
   instant they come net by net. In one net they come in the order
   that a refused advance uses (`time.md` 15), transitions as declared
   and firings by id.
2. Things that have no instant follow, net by net. In one net: first
   that the net itself is held; then transition by transition as
   declared; for one transition in the order of the list of `time.md`
   20, then an abandoned function, then a firing in flight; then by
   firing id.

Net by net means: the outermost net first; then its places as
declared, their tokens oldest first, and each token's nets in their
order, every net together with all that is inside it before the next
net. A net whose token a firing took comes after the tokens that are
still in its place.

**What the summary rests on.** The summary rests on the answers of
the run's last round (rule 4).

A run that ends at its limit on launches, or because it was stopped,
asks no function to say why it ended. It tells that reason and names
what it knows without asking. It does not say that the nets are at
rest. What rests on whether a transition is enabled is not named
then.

A run of a net inside that waited for a thread goes on, if the thread
has been given back by the time the run would end.
