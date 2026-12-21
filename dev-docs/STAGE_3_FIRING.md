# Stage 3: firing

The specification for stage 3 of `API_BUILD_PLAN.md`, written 2026-12-06
from a reading of both engines and both runners. The model's rules are in
`API_MODEL.md` and `API_OPERATIONS.md` and are not repeated; this file
says how they are met, what the model left unsaid, and in what order the
work goes. Every rule here was decided by Oleg on 2026-12-06 unless
marked. It goes when the stage has landed and the code says it.

## A firing, its two moments and its id

- **Both libraries record both moments of every firing**, `launched`
  and then `landed` or `failed`; `fired` goes, and the runners predict
  and fold nothing.
- **A firing's id is never used twice in one net.** The count goes on
  through a reset, so a late landing or an old log line cannot be
  matched to another firing, and nothing pairs by id and generation
  together. The id is opaque and is not the launched count, which a
  reset returns to zero. A runner that rebuilds its net at a reset
  carries the count over. A restored or duplicated net is a new net and
  counts from 1; a save does not keep the count.
- **The three counts** are as `API_OPERATIONS.md` has them, kept per
  transition and summed for the net, as `counts` with `launched`,
  `landed` and `failed`:
  `"counts": {"launched": 5, "landed": 4, "failed": 1}` on the net and
  on each transition wherever `step_count` and `fired_counts` are told
  today, which go, as does Rust's `fired_count`. A net counts its own
  transitions only: a firing inside a net within it is counted there.
  The counts say what the net has done since it was built, so a reset,
  which builds it anew, returns them to zero unless its factory fires
  (Oleg, 2026-12-06). A save keeps landed and failed for each
  transition and a restored net has launched as their sum. The fuse,
  and stopping after a number of firings, count launches in every way
  of running, as Rust's drivers and Python's concurrent run do already.
- **A run's summary counts everything the run launched, landed and
  failed, at every depth** (Oleg, 2026-12-06): the same launches the
  fuse counts, so the summary and the limit that ended a run agree. It
  describes the run; a net's own counts describe the net. Its counts
  by transition are the outer net's own. Looked at again in stage 6.
  Not taken: the outer net only, where a run stopped by its limit could
  report no launch; and a fuse that counts the outer net only, which a
  run driving only inner nets would never trip.
- **`last_fired` stays, as `last_landed`** (Oleg, 2026-12-06): the
  transition of this net whose firing landed most recently, by the
  order of the net's own `landed` events, beside the time of the last
  progress, which stays too. It names the net's own transitions only. A
  failure does not move it, a reset clears it and a save does not keep
  it. Not taken: removing it, which made
  every reader work it out from the events.
- **The engine's words** "stage one, two, three" become launch, in
  flight and landing, in names and in prose.

## What ends a firing other than landing

- **A failed firing** is one whose transition function failed or whose
  result could not be placed. Its tokens go back where they were,
  `failed` is recorded, and a net that was started stops once the other
  firings have ended. Both engines do this already.
- **A cancelled or dropped firing is a failed firing too**, with the
  error `cancelled`, so launched is always landed, failed and in flight
  together. Rust notices a dropped firing at the next call that changes
  the net. Not taken: a fourth outcome with its own event and count.
- **A firing that runs out of time is a failed firing**, with the error
  `timed_out` (below).
- **An error before launch fails no firing.** A guard, filter, priority
  or selector that fails does so while the engine looks for a binding,
  before any token is taken: nothing changes, the error reaches the
  caller, and a net that was started stops. Both engines do this
  already; the wire gives it a refusal of its own in place of
  `internal`. A selector that declines, or picks what it was not
  offered, is such an error.

## The real-time limit

- **Every transition has a time limit on its firings**: configurable,
  finite, never zero and never unlimited, so that every firing ends in a
  known time and things can be proved of a net.
- **It is named `real_time_limit`** and counts real elapsed time from
  launch, whatever the net's clock. The name says which clock, since
  under a simulated clock a bare "time limit" reads as the net's time.
  The literature's "firing duration" is the time a firing takes, in the
  model's time; "firing time" means something else and is not used.
- **The default is five minutes**, the library's own. A net may declare
  its default for its transitions, and a transition its own limit, so a
  game sets half a millisecond once. Not taken: one minute, and no
  library default.
- **A deadline on the net's clock**, a duration or an instant, is the
  second measure and is built with timed transitions, which build that
  clock. Its name will say the net's time.
- **A firing that runs out of time fails, and its net refuses to launch
  while the abandoned function has not returned.** The tokens go back
  and the net stops as after any failure. Only an async transition
  function can be stopped; any other runs on, its late result and writes
  refused. Until it returns the net refuses `fire`, `step` and `start`,
  and a `reset` does not lift that; reads and `save` work, and the state
  names the firing. So runaway functions cannot pile up, and nothing in
  the net fires beside one still acting outside it. The same holds for a
  cancelled firing whose function has not returned. Effects outside the
  net carry no guarantee. Not taken: holding only the transition, which
  the rule can be loosened to later; and an ordinary failure, restarted
  at will.
- **The refusal covers the whole tree**: the net the program holds and
  every net inside it, wherever the transition sits, which is the reach
  of a failure's stop. Looked at again in stage 6.
- **Python's separate wait for firings when a run is ending goes.** A
  net that stops waits for each firing in flight to land or reach its
  own limit. A caller who wants out sooner cancels the run.

## How a transition function runs, and what it is handed

- **A transition function runs on another thread unless its transition
  declares it inline**, in both libraries, and the definition shows
  which. Only a function that something else can watch is failed on
  time. An inline one's limit is checked when it returns: a late result
  is refused and the firing fails; one that never returns hangs the
  program, so the finite-time guarantee holds for nets with no inline
  transition function, or whose inline ones are known to return. A
  Python async transition function runs on the event loop as today and
  cannot be declared inline. Not taken: no inline at all, and inline as
  the default, which Python has today. The builders measure the cost of
  the hand-over between threads and report it.
- **Where no thread can be had, the launch is refused**
  (`thread_unavailable`; Oleg, 2026-12-06), as an error before launch:
  no tokens taken, no firing, and a net that was started stops. So in
  a browser, which has no threads, a net fires only transitions
  declared inline, and the definition says so. Not taken: running the
  function inline, silently or with an event, since the same net would
  then keep its time guarantee in one place and lose it in another. Rust
  reads the browser's clock through `web-time` there.
- **A run launches a firing only when its transition function can start
  now** (Oleg, 2026-12-07). While every worker is busy, a transition
  whose function needs one is not launched: it stays firable with its
  tokens in their places, holds lower transitions back and is not
  offered to the selector, as one that waits for a free token, and when
  a function returns the next step chooses afresh by priority. So no
  firing waits in a queue with its tokens taken and its limit counting,
  and what becomes firable at a landing is weighed against all that has
  not started. Busy is a wait; no thread to be had at all is still the
  error above. Until now both libraries launched and queued, Rust by
  default and Python when given a full thread pool. Not taken: ordering
  the queue by priority, which leaves tokens taken by firings that do
  nothing; a designer who wants work lined up says so with the net's
  layout and priorities.
- **A transition declares how many calls of its transition function are
  counted for each of the run's threads**, each running on a thread of
  its own, 1 unless it says otherwise (Oleg, 2026-12-07). The run's thread
  limit counts threads and each call says how much of one it uses: with 10 to
  a thread and 2 threads free, 20 such calls may run, within the
  transition's auto-concurrency. For functions that mostly wait on the
  world outside. Not taken: a mark that takes a transition function out
  of the thread limit altogether, which leaves a case with no limit. A call that
  needs a whole thread can be kept waiting by small ones of its own
  priority; a higher priority is the remedy. The number is part of the
  definition, `per_thread`, a whole number of 1 or more, sent and drawn
  when it is not 1 as the row `10 per thread`, with the tooltip `10 per
  thread: 10 calls of its transition function count as one thread
  against the thread limit, each running on a thread of its own`. Not
  "weight", the name of the pattern elsewhere, which here is an arc's
  (Oleg, 2026-12-07).
- **A run's thread limit is 16 on every machine** unless the program
  states another, counted across the net and the nets inside it (Oleg,
  2026-12-15; until then the system's number, under which a program that
  launched two firings on a laptop had the second refused in a
  container of one processor: threads are not processors). An inline
  transition function and an async one use no thread and do not count.
  Reaching the limit is the wait above. Where the system refuses a thread
  while the run has functions running on threads, that is a wait too,
  tried again when one returns, which amends the stop decided on
  2026-12-06; with nothing in flight no landing can free a thread, and
  it stays the error. A single named `fire` that cannot get a thread is
  refused. Until now Rust limited a run this way and Python had no limit.
  The program states the limit as a number named `threads` in both
  libraries, where Rust said `workers`; Python's `thread_pool`, a pool
  of the program's own, goes, since a pool does not say how many of its
  threads are free (Oleg, 2026-12-07).
- **The state and the wire tell the thread limit** (Oleg, 2026-12-07):
  one pair for the run, the threads in use and the limit, and on each
  transition `waiting_for_thread`, true while it is enabled and would
  launch but for the limit, beside `waiting_for_free_token` and sent in
  the same `enabled` message when it changes. The enabling degree
  stays what the net allows. On the wire with step 7, when a runner
  can have several firings in flight; what is in use is sent in a
  form both libraries write alike, since it can be a fraction.
- **A run starts its next step at once while a transition function can
  start**, step after step until one launches nothing (Oleg,
  2026-12-07): a transition that a launch enables does not wait for an
  unrelated landing. On the wire one `step` stays one step.
- **A run goes by rounds, and waits on events, never on a fixed time**
  (Oleg, 2026-12-07). A round takes the input that has arrived,
  launches step after step on what the launches leave, lands what has
  returned in the order it was launched, and runs the program's own
  per-round code. An inline transition function runs as it launches and
  lands with the others, so what it puts out is not seen by later steps
  of its round: a net that can always fire makes one move a round. If a
  round changed anything the next starts at once; otherwise the run
  blocks until a transition function returns, input arrives, a real-time
  limit passes or it is stopped, and a run that ends stops there when
  nothing is in flight. A round does not wait for all its own firings.
  The tick goes; `pace`, a least time between rounds, none by default,
  is an option that slows the rounds and never changes their order.
  Reason: the order of events is to follow the net's logic and not time,
  and a net must be able to run as fast as the machine allows, as a game
  needs. Building the step at once had shown the libraries apart on a
  clock: Rust landed between steps, so a net of inline transition
  functions that can always fire never finished a tick. `fire` and
  `step` asked from outside are untouched: one transition, and one
  maximal step, when the caller says. Not taken for now: a round that
  waits for every firing it launched, which fixes the order whatever the
  functions' timing and lets one slow function hold the net.
- **An observer is called at every change, not once a round** (Oleg,
  2026-12-07, amending the round's last part): in order, each input
  applied, each launch, each landing or failure, in the net and in the
  nets inside it, each call with the event and the live net. Reason:
  an observer is there to show every step a net takes, and between two
  rounds several steps launch and several firings land. It only reads,
  and nothing lands while a round launches, so the calls cannot change
  what the round does. Winding back and forward comes from the record
  of events. Not taken: once a round with that round's events, which
  leaves the in-between markings to be rebuilt; and a second call once
  a round. To build in both libraries.
- **An observer that fails never disturbs the net** (Oleg,
  2026-12-07): the change it was told of is finished whole and the
  other observers are still called. By default the net carries on, and
  the failure is logged as an error every time, in words that say an
  observer failed and what it shows may be wrong; the net keeps a
  count of such failures for a viewer to show. An observer attached
  with the option to stop has its failure handed to the caller once
  the change is whole, and a run ends with it. A failing observer
  stays attached. The Rust core, which had no way of logging, takes
  the `log` facade for this (Oleg, 2026-12-07); nothing is written
  unless the program installs a logger, and the count stays for the
  viewer. Reason: an observer only observes, so a fault in
  drawing code must not bring down a game, and must not go unseen
  either. Found: Python let the failure out at once, which could leave
  a command half applied and failed a firing whose launch it was told
  of; Rust finished the change and then let it out. Not taken:
  stopping always, and carrying on in silence.
- **A net that nothing observes pays nothing for observation** (Oleg,
  2026-12-07): no event is built, no text is made for a token and
  nothing is sent. Single numbers stay: a net's version and its
  counts. Observation is asked for per net, by attaching an observer
  or a subscriber or by asking the net to keep its record, with no
  switch for the whole program, and it is off unless asked in both
  libraries. Opening a net that was not observed shows it as it is
  and every change from then on; the past is there only where the
  program asked that net to keep its record, which is capped in
  length. Reason: a game of many nets must be traceable in every
  movement of a token while it is built, debugged or shown, and must
  not pay for that when nobody looks. Found: Python built events only
  when switched on, Rust always, into a list that grew until emptied.
  On a runner every connection is a subscriber until stage 8's
  `subscribe`, so a runner's nets stay observed until then. Not
  taken: a record always kept, and none at all.
- **A firing a Rust program launches and runs itself keeps both rules**
  (Oleg, 2026-12-06): its limit counts from launch until the transition
  function returns, whatever the program does in between, and `run` puts
  the function on another thread unless its transition is inline, so the
  program chooses when and the library where. A result that waits to be
  landed is not late. So the viewer starts the function at launch and
  animates while it runs. Not taken: counting the function's own time
  only, and leaving the thread to the program. Whether this way of
  firing stays is step 7's question.
- **A transition function may ask for its firing**, as it asks for a
  token or a parameter, through its own signature: a read-only value
  with the firing's id, the time left and whether the engine has
  abandoned it. So a function can give its own calls a shorter timeout,
  end itself once abandoned, and mark its outside effects with the id. A
  function that does not ask is written and called as before, and no
  transition function sees the net.
- **What a transition hands its transition function beside these is a
  constant** (P14, 2026-12-04): plain data that JSON can hold, fixed
  when the net is built; anything else is refused at build. So Python's
  `SetParam` and the `transition` of the wire's `set_param` and
  `param_changed` go (Oleg, 2026-12-06): a value that changes on a
  running net is a net parameter, or travels in a token.

## Enabled, firable and how many

- **Auto-concurrency is always a number**, 1 by default, declared on the
  transition and drawn. "No limit" left the model. Above 1, two firings
  of one transition may be in flight at once and may read one token.
- **Enabled, the enabling degree and firable** are worked out as the
  model defines them, by both libraries, and `enabled` is sent after any
  change that moves a degree, a launch included.
- **The enabling degree counts what a `step` would start**: the engine's
  own search repeated, oldest tokens first, setting aside what each
  firing would take, up to what auto-concurrency still allows. So the
  number never promises a firing the transition's own tokens, guard and
  room would not allow, and costs nothing extra at 1. A refusal of the
  whole net, as while an abandoned function runs, is told by the net's
  state and leaves the degrees as they are (Oleg, 2026-12-07). Where guards link tokens a cleverer pairing could
  rarely start one more (Oleg, 2026-12-07).
- **Only tokens free at that instant count**, so a transition whose
  arcs are satisfied only by tokens in use is enabled with degree 0, the
  one case where an enabled transition has it, and the state and
  `enabled` say so as `waiting_for_free_token`. A token is in use while
  a firing in flight reads it, while its own net, at any depth, has a
  firing in flight, or, put back after a time-out, until the abandoned
  function that was handed it returns. The literature, which has no firing in flight that
  reads, gives an enabled transition 1 or more (Oleg, 2026-12-07).
- **`enabled` carries only what changed**: each transition whose degree
  or waiting changed, as `{name: {enabling_degree,
  waiting_for_free_token}}`; one that stops being enabled is sent with
  degree 0, not waiting. A transition's state carries both under the
  same names, from which a reader starts (Oleg, 2026-12-07). From
  step 6 an entry also carries `firable` and is sent when that
  changes, so one message tells whether a transition can go and a
  reader learns at once what is held back. Whether the model's own
  `firable` notification is still needed is settled with timed
  transitions (Oleg, 2026-12-07).
- **Auto-concurrency above 1 is drawn as a line in the transition's
  box**, `×3`, straight after the name, and 1 draws nothing, as an
  arc's weight of 1 does. A tooltip says what each row the box has is:
  the name, the auto-concurrency ("up to 3 firings in flight at once"),
  the guard ("must pass for the transition to be enabled") and the
  parameters the transition function reads. The Graphviz drawings carry
  it as the node's `tooltip`; the viewer adds the lines to what it shows
  on hover (Oleg, 2026-12-07).
- **A transition whose tokens are all being read** is still enabled and
  firable, as the model says, so that its priority holds readers back.
  The state says that it is waiting for a free token.
- **Python has one set of switches**, the net's own, which the wire and
  the runner change and a save keeps, as Rust has.

## Priority and the selector

- **A priority is a number or a registered function**, since a priority
  may need to change with the tokens, the rest of the net or a setting.
  The function is handed what its transition's arcs offer, by arc name,
  and the net's parameters, never the net; a place elsewhere reaches it
  through a read or survey arc, so the dependency is drawn.
  - A transition with no binding has no priority: it holds nothing back,
    and the state reports none.
  - A firing keeps the priority worked out from its own tokens at
    launch, and that value holds lower transitions back while it is in
    flight.
  - A priority function that fails, or answers what is not a number, is
    an error before launch.
  - It is asked of the binding the engine would use, the oldest.
    Choosing among tokens is a filter's job. A transition that waits
    for a free token is asked of the oldest binding counting tokens in
    use, the one that makes it enabled.
  - A transition that declares none has priority 0. One whose firings
    in flight fill its auto-concurrency has no binding, so none; each
    firing keeps its own.
  - It answers a finite number. A boolean, a string, an infinity and
    `NaN` are refused, a declared number at build.
  - A function priority has a name, under the one-name rule of guards
    and filters.
  - While a state is worked out, a priority that fails is left out and
    its transition told as not firable, holding nothing back in that
    reading, as a guard that fails tells its transition not enabled. A
    launch that meets it is the error.
  - Firable is worked out as usual while the net refuses every launch.
- **A priority holds back** as the model says, in every way of running.
  So from step 6 a named `fire` or a press of an outranked transition
  is refused, as `outranked`, and the state and the wire tell `firable`
  and the priority from this step, as step 5 did for the degree.
- **A transition that waits for a token whose net is firing holds
  that net still**: while the transition is firable, the nets of the
  tokens its oldest binding would use launch nothing new, at any depth,
  until it has been offered to the selector, chosen or not. So what is
  in flight lands, the token comes free, and a run with several firings
  in flight agrees with one firing at a time; a selector that never
  picks it slows those nets and does not stop them. A designer who
  wants the inner net to finish first filters on `quiescent`. This is
  the rule of 2026-11-28 for a reset arc in Rust's concurrent driver,
  made the model's, after Oleg raised that a net which never rests
  would otherwise keep its token for good, and from step 6 hold back
  every lower transition with it (Oleg, 2026-12-07). It is for every
  arc that needs the token free, a read and a survey as much as a
  take, since a net does not run while a reader holds its token
  (Oleg, 2026-12-07, where step 6 had built it for takes alone).
- **A priority is drawn** as a row in words in the transition's box,
  `priority 5`, or `priority urgency` for a function, after the
  auto-concurrency row and before the guard; the default, 0, draws
  nothing; the tooltip explains the row. The topology carries it as the
  definition does, a number or a function's name (Oleg, 2026-12-07).
- **The selector keeps its form**: handed the firable transitions, which
  share one priority, it picks one, and never sees the net. A `fire`
  asks once; a `step` asks again after each launch, among the
  transitions that were firable when it started, at the priority level
  fixed then, until none of them can launch. So a step is the
  literature's maximal step, judged on the marking before it, and a
  launch never lets something else into the same step (Oleg,
  2026-12-07, where this file had said "until nothing is firable").
  The tie-breaks stay. Not taken: asking once per step for an order.
- **The selector is handed the transitions, by name and in declared
  order, and the net parameters it asks for by name**, as a guard and a
  priority are: no places, no tokens, and not the priority they share
  (Oleg, 2026-12-07).
- **A net has one selector, its own.** Python's selector for one
  call goes, an early convenience that let a run disagree with its
  net's definition; its named fire, built on such a selector that
  declines, launches the named transition directly (Oleg, 2026-12-07).
- **The selector is handed only what can launch now.** A transition
  that waits for a free token is firable and holds lower ones back, but
  is not offered. Where the top level holds only such transitions,
  nothing launches and the lower ones wait (Oleg, 2026-12-07).
- **How a net settles a conflict is drawn and sent.** The topology
  always carries the tie-break, and the selector's name where the net
  has one, so a selector has a name as a guard does. A drawing has one
  caption line under the net, `ties: round robin` or
  `selector: prefer_reject`, whichever is in force; first declared with
  no selector draws nothing. Reason: two nets that differ only here ran
  differently and drew the same (Oleg, 2026-12-07). The tie-break is
  fixed when the net is built, as the selector is, so what was sent
  and drawn stays right: Rust's `Net::set_tie_break` goes and Python
  refuses the assignment (Oleg, 2026-12-07). Built in step 6's second
  round.

## What a net keeps between calls

Decided by Oleg on 2026-12-08, for both libraries. The purpose: no
work at a round that decides nothing, and in a large net or a deep
tree of nets only what a change can reach is looked at again.

- **A net keeps, per transition, what it last worked out**: its binding,
  its priority, whether it can launch, its enabling degree and whether
  it waits for a free token. The hold, the thread limit and the refusal
  while an abandoned function runs are not kept: they are read at each
  choice. A function that fails leaves its transition marked, so it is
  asked, and fails, again. A change marks only the transitions it can
  reach, and only those are worked out again, when next needed. Before
  this the engines kept nothing: every call searched every transition,
  an observed net several times per change, and every net inside was
  walked whether it had changed or not.
- **What a change reaches**:
  - a token arriving in, leaving or changing in a place, by whatever
    means (a launch, a landing, an inject, a removal, the other side of
    a port, a transition function's write into a carried net): the
    transitions with an arc of any kind on that place;
  - a token taken or read by a firing, or free again: the transitions
    with an arc on its place;
  - a parameter set: the transitions whose guard, filter, priority or
    arc names it;
  - a switch, or a firing of its own launching or ending: that
    transition;
  - any change in a net a token carries, at any depth: in each net
    around, the transitions with an arc on that token's place, since a
    guard, a filter or a key may read into the carried net;
  - a token crossing a port, or read or freed on either side of one:
    the transitions on that place in both nets;
  - an abandoned function's return, when the net notices it: the
    transitions on the places of the tokens it held. Until then those
    tokens stay in use, where before they were free the moment the
    function returned on its own thread;
  - a save loaded, a restore, a copy: everything;
  - nothing: nothing. A net inside that has not changed is not walked
    into: the net around keeps, per net inside, what it needs of it
    (whether anything there can launch, its firings in flight, its
    functions running on threads, its abandoned functions, its earliest
    time), brought up to date when a change passes through.
- **The top priority and what outranks** are read from what is kept,
  with no search of their own. The selector is still asked at every
  choice, since it keeps a turn.
- **The rule this puts on a designer**: a guard, a filter and a
  priority depend only on the tokens they are handed and the parameters
  they name, unless the transition is marked as below. Where outside
  state can be made a parameter or a token, that is the better way: the
  dependency is then drawn and followed exactly.
- **`reads_external_state`** marks a transition one of whose functions
  reads something the net does not hold, a clock for one. It holds an
  `ExternalState`; absent, the transition is unmarked. A marked
  transition's answer is never kept: it is asked again each time its
  net chooses. `ExternalState` has two optional parts: `recheck_every`,
  an interval after which an idle run wakes to ask again, for state
  nobody signals; and `what`, a short text saying what is read, shown
  on the drawing. Without `recheck_every` the program wakes the run
  when the outside thing changes. Being a structure, an interval cannot
  be stated without the mark, and it can gain parts later. The mark is
  drawn, and the topology on the wire carries it.
- **A kept answer may carry a time until which it holds**, and an idle
  run wakes at the earliest such time as it does for the earliest
  real-time limit. `recheck_every` uses this now; timed transitions, in
  their later stage, take the time from the binding by the same means,
  so a deadline needs no rechecking before it.
- **A key function depends only on its token.** A place has no mark;
  both engines index keys on that. A lock inside a token, changed
  without the net knowing, is external state.
- **The run that ends does not wait for a `recheck_every`**: it ends
  when nothing can fire and nothing is in flight. The run that never
  ends and a hosted net wake for it.
- **Python closes direct edits now** (Oleg, 2026-12-08), a piece of
  stage 7 built early: a place's tokens, the parameters and the
  switches are read-only to a program, and every change goes through
  the library's calls. Reason: a kept answer goes stale when the net
  is edited behind the library's back, and because of that hole Python
  checked every token of the net at every `fire` and `step`. That
  check and the resync after a direct edit go.
  As built: a write raises and names the library call to use; a token
  is checked where it enters the net and never again by walking the
  marking; a copy of a net is a new net with its own places. Following
  by the same rule, with the next round: what the engine relies on is
  fixed at build (a place's type and keys, a subnet place's net, the
  lists of places and transitions), a place belongs to one net, the
  engine's internals lose their public names, and Python gains Rust's
  calls to remove and to replace one token by its id.
- **A check for tests**, asked per net and off unless asked: at every
  choice the net works everything out afresh, compares it with what it
  kept, and fails naming the transition where they differ. It finds a
  function that reads external state without the mark. Off, it costs
  nothing.
- **Order**: built as the first part of step 8, before the wire's
  changes, so `enabled` and the outranker are written once on it.

## `fire` and `step`

- **The wire takes its final shape in this stage**: `fire` and `step`
  answer at launch with the ids of the firings they started, `wait`
  answers when those have landed or failed, and both runners hold
  several firings in flight. Stage 8 keeps what is its own: the net's
  id on every operation, many nets, `subscribe`, `PROTOCOL.md`.
- **In a program that holds a net itself, the net changes only inside a
  call the program makes on it**, in both libraries. `fire` and `step`
  return at launch with the firings; a finished transition function's
  result waits and is landed by the next call that changes the net:
  `wait`, another `fire` or `step`, or a run of the net. `fire` and
  `step` take `wait` as on the wire. A timeout is noticed at such a call
  too, though a transition function that asked for its firing reads
  "abandoned" from the clock, on time. Not taken: a thread of the
  library's own that lands firings as they finish, which puts every net
  behind a lock.
- **`fire` of a named transition that cannot launch now is refused with
  the reason**: which transition outranks it, which firing reads the
  tokens it would take, or why it is not enabled. Nothing changes and
  the caller may ask again. `wait` means one thing, waiting for a
  landing. Not taken: a named `fire` that overrides priority, and a
  request that waits.
- **A control's press that fires a transition is a `fire`**: it answers
  at launch with the firing's id, the transition function runs like any
  other, a failure is told by `failed`, and a press that cannot launch
  is refused with the reason. Rust no longer runs the transition
  function within the press, and Python no longer answers `pressed` for
  a failure.
- **The thread limit applies to every way of launching**: a run, a
  `step`, a `fire` and a press (Oleg, 2026-12-07). A net never has
  more than the limit's worth of functions running on threads, whoever
  launched them: what is in use is a fact about the net, its firings in
  flight, and the caller states `threads` or leaves it at the default. A
  `step` launches what fits; a `fire` of a transition that does not fit
  is refused with the reason, waiting for a thread. Step 6 had built the
  limit for a run alone, so one `step` of a transition with
  auto-concurrency 50 started 50 threads. Not taken: a `fire` that
  always gets a thread.
- **A `fire` or `step` in a net held still is refused with the
  reason**: that it is held, and which transition in the net around
  waits for its token. The hold is the nets' own state, whoever drives
  them, and lasts until the net around next makes a choice, at which
  that transition is offered or is no longer firable (Oleg,
  2026-12-07). Not taken: a request that overrides the hold, and a
  hold that only a run keeps, either of which lets a net driven by
  hand keep its token for good.
- **A program gets the same calls in both libraries** (Oleg,
  2026-12-07): `fire` naming a transition, which launches it or
  refuses with the reason and hands back the firing; `fire` naming
  none, which launches the net's choice and hands back the firing or
  that nothing could fire; `step`, which hands back the firings of a
  maximal step; `wait`, which blocks until the firings it is given
  have landed or failed and hands back each outcome; `catch_up`, which
  lands whatever has returned without blocking, for a program that
  draws frames; and the runs. `fire` and `step` take `wait` as an
  option. What goes, with nothing kept for old code: Python's
  `fire_one_transition`, `execute_net` and `Runner.step`; Rust's
  `step` and `fire` that waited for the transition function, and the
  public pieces `launch`, `land`, `choose` and the deep-step calls. In
  Python the calls stay coroutines; a transition function on a thread
  hands its result to the net and not to the event loop, and an async
  one whose loop closes first is cancelled, its tokens back.
- **Until stage 6 a `step` launches the net's own transitions only**
  (Oleg, 2026-12-07): a maximal step of the net it is asked of, and
  nothing in the nets inside. Those are reached by `fire` with no name,
  which is today's one-at-a-time step under its new name and takes turns
  across the tree as now, the inner firing run within the call. So a net
  whose own transitions wait for a net inside answers a `step` with
  nothing launched. Reason: the two libraries' runs treat nets inside
  differently today, and stage 6 gives the final rule (a `step` has no
  turns: it launches in the net and in every autonomous net inside), so
  a shared rule built now would be built twice. Not taken: one firing
  inside within the call, and the final meaning now.
- **Until stage 6 a net started on a runner fires one transition at a
  time**, as now: the next is launched when the last has landed (Oleg,
  2026-12-07). A client that wants several at once sends `step`, and a
  program in process has the library's run by rounds. Reasons: running
  by maximal steps needs the rule for nets inside that stage 6 gives,
  and a run that lands firings as their functions return has an order no
  recording can hold exchange by exchange. Not taken: `start` by maximal
  steps now, always or on request.
- **A `fire`, `step` or press that arrives while the net runs is
  judged at once like any other** (Oleg, 2026-12-07): it launches
  beside the run's firings if it can launch now, and is otherwise
  refused with the reason. Priority, the hold and the thread limit apply
  as ever. A refusal changes nothing, so it never stops the run, which
  stops only for what it meets itself. In a program's own run a fire
  handed in as input is launched at the start of the next round and
  lands with that round's firings. Reason: a press is how a player
  acts on a running game, and it must not wait behind an unrelated
  firing. Found: both runners queued such a request until the firing in
  flight landed, and Python's run fired a handed-in fire to its end
  within the input step. Not taken: the queue, and a refusal because the
  net runs. With it, no request waits for a landing: `inject`,
  `set_param` and the switches are applied at once too.
- **A `reset` or `load` is done at once, whatever is in flight** (Oleg,
  2026-12-07): the firings in flight are cancelled and told as
  `failed`, kind `cancelled`, and the net that replaces the old one
  launches nothing until the functions those firings abandoned have
  returned, as a net does after a time-out. Reason: a reset is most
  wanted when something is stuck, and both rules exist already. Found:
  both runners made it wait for the landing, for good behind a stuck
  transition function with no limit. Until an abandoned function can be
  killed (`FUTURE.md`), the way out of a function that never returns is
  to shut the runner down. Not taken: the wait, and a refusal while
  anything is in flight.
- **On a runner the thread limit is stated when the net is loaded**
  (Oleg, 2026-12-07): `load` takes `threads` beside `params`, one number
  for that net until the next load, and the one the state shows beside
  what is in use. Left out, it is the default. Not taken:
  a number on each request, which lets the limit shift while functions are
  running on threads, and one for the whole process alone, which a
  client cannot set. Wanted as well, and designed in stage 8 where a
  runner comes to hold many nets: a total across a runner's nets, so
  that no net takes too much and the whole stays within what the machine
  has; a program that holds many nets needs the same total, as a value
  handed to each run.
- **Where several reasons apply, a refusal gives the first of**: an
  abandoned function that has not returned; held still; not enabled;
  outranked; waiting for a free token; waiting for a thread. What
  stops the whole net comes before what stops the transition.
  A transition that does not exist is refused before any of them. The
  two new refusals are named `net_held` and `waiting_for_thread`;
  `not_enabled` says why where one reason is plain (switched off, its
  auto-concurrency reached, no binding). An unnamed `fire`, a `step`
  and a run are refused only for what stops the whole net.
- **Settled from the model and the decisions above, without a
  question** (reported to Oleg, 2026-12-07):
  - What `fire` hands back is a small value for the firing, which
    carries its outcome once it has ended; the net keeps nothing for
    an ended firing.
  - A firing of an inline transition launched by `fire` lands before the
    call returns; in a `step` nothing lands while it launches, and the
    inline results land in launch order before it returns.
  - A hold is set and ended only at a choice in the net around: an
    unnamed `fire`, a `step`, a step of a run. A named `fire` there
    does not end it. A run asked of a held net is refused as a `fire`
    is, and a held net with a firing in flight is not quiescent.
  - Where a choice was made and then refused a thread, the round-robin
    cursor and the turn among the nets inside are put back.
  - A `step` that the system refuses a thread part-way keeps and
    hands back what it launched.
  - A fire handed to a run as input is launched in the input step and
    lands with the round; a refusal is handed back or logged, never
    dropped.
  - On the wire `wait` is an option of `fire` and `step`, as the model
    says, not a request of its own.
- **Step 7 is built in two parts**: the libraries' calls first, with
  the wire and every recording unchanged as the check; then the
  runners and the wire; the viewer after each library part.
- **Two calls join the set, in both libraries** (Oleg, 2026-12-08). A
  wake at a transition function's return: the program is told that one
  has returned and then calls `catch_up`; the wake lands nothing, so a
  net still changes only inside the program's own calls (Rust
  `wake_on_return`, the net calling the program's function; Python an
  awaitable of the same meaning). And cancelling what is in flight
  (`cancel_in_flight`): each firing fails as `cancelled`, its tokens put
  back, and a function still running becomes an abandoned function.
  Reason: a program that is not a run needs the first to land without a
  poll and the second to reset at once, and a runner is such a program.
- **The viewer draws a failure in, then back** (Oleg, 2026-12-08): where
  a firing fails while its token is still on its way into the
  transition, the token reaches the transition and then travels back,
  for a net in process and on a runner alike. Reason: a landing already
  waits for its input to arrive, and every step is shown. The failure is
  drawn up to one move late. As built: the token did already go in
  before it came back, except from a port or a place hidden in a closed
  group; what was wrong was that the failure was marked at once and the
  move restarted. Now the marks (the flash, the inspector, a press's
  note, Repeat Fire stopping) wait until the token is in. Activate still
  stops at once at a failure, so that it launches nothing more
  meanwhile.
- **The viewer has a button for each**: `Fire`, one transition, the one
  the net chooses, and `Step`, every firing that can start now, each
  with a tooltip that says so for a reader who does not know the
  literature; today's Repeat Step, which repeats the one-at-a-time
  action, becomes Repeat Fire (Oleg, 2026-12-07). Reason: once `step`
  means a maximal step, a Step button that fired one transition would
  mislead. Built in step 7 with the wire's change.
- **A read of a net that a firing holds is answered at once**: the net
  is unchanged while held, since it does not run and the transition
  function's writes land with the firing.

## What the wire tells

```json
{"method": "launched", "params": {"firing": 7, "transition": "Sort",
  "tokens": [{"arc": "parcel", "place": "Receiving", "id": "r1", "does": "take"},
             {"arc": "rates", "place": "Rates", "id": "t3", "does": "read"}]}}
{"method": "landed", "params": {"firing": 7, "transition": "Sort",
  "produced": [{"arc": "sorted", "place": "Sorting", "id": "r1", "label": "..."}],
  "duration_ms": 12.5}}
{"method": "failed", "params": {"firing": 8, "transition": "Glaze",
  "kind": "transition_function", "error": "...",
  "put_back": [{"arc": "cup", "place": "Bench", "id": "c2"}]}}
```

The shape was agreed by Oleg on 2026-12-06. A firing's id is a whole
number on the wire, 1 for a net's first firing, so the transcripts hold
it as it is and both runtimes must count alike; a caller still treats it
as opaque. The library's own events carry the same fields under the
same names. From step 2 `enabled` follows any notification that changes
the enabled set, a `launched` included; its content changes in step 5.

A token is an object in all three, where today it is a list by position;
`fill` and `keys` sit beside `label` when present, and a transition
function's note is `note` on `landed`. Every notification keeps
`marking_version` and `running`. Until step 7 the `step` request keeps
its form and adds `firing` to its answer.

- **`launched`** carries the firing's id, the transition, and each token
  taken or read with its arc; **`landed`** and **`failed`** carry the
  id. `failed` says what kind of failure it was (the function that failed,
  `transition_function`, `placement_function` or `net_function`; `result`,
  a result that could not be placed; `timed_out`; `cancelled`) and which
  tokens went back, as `put_back` in place of `consumed`.
- **A write a transition function makes into a net its token carries**
  is told with the firing's id.
- **A token a firing holds** says who holds it wherever tokens are
  listed, so a viewer never draws it as free: each holder with its
  firing's id and transition, and its net when that is not the loaded
  one. A token at a port names the holders of both nets. A token put
  back by a failure stays held while its abandoned function runs. A
  token taken is in no place: it is listed with its firing.
- **A net a firing holds** (a token that carries it is taken or read)
  is read at once, by its nested id, and its state says who holds it.
  A command that would change it is refused as `held_by_firing`.
- **A transition's state** adds its enabling degree, whether it is
  firable, the firings it has in flight (each with its id, its tokens
  and when it launched), and `waiting_for_free_token`; its
  priority is absent when it has no binding. Its definition adds
  `inline` and `real_time_limit`. A `launched` carries the same time.
- **What outranks is the library's answer** (Oleg, 2026-12-08): an
  outranked transition's entry, in the state and in `enabled`, names
  the transition that outranks it and its priority, as the `outranked`
  refusal does, and says when its own priority function failed. A
  reader does not work it out from numbers, so the drawing and the
  code cannot disagree.
- **A net's state** adds the three counts and `abandoned`, the firings
  whose abandoned functions still run, each with why (`timed_out` or
  `cancelled`) and since when. A `failed` says when its function still
  runs. `function_returned` is the event when one returns.
- **The heartbeat gives two counts and the longest firing** (Oleg,
  2026-12-08): how many firings are in flight in the whole tree, how
  many abandoned functions still run, and the firing in flight that
  launched earliest, in place of the one transition it named. It is
  fixed in size, and it comes from the readings the state uses, so a
  reader can check its own picture against the counts and read the
  state again when they differ.
- **The refusals added** (`API_OPERATIONS.md`), each an error of that
  name in both libraries: `not_enabled`, `outranked`,
  `tokens_being_read` and `carrier_busy` for a named `fire` or a press;
  `function_still_running` while a net refuses to launch;
  `thread_unavailable`; and
  `net_function_failed` for an error before launch. Python gets its
  error for each of the six in step 7, the three it folds into an older
  error today among them (Oleg, 2026-12-06, in place of waiting for
  stage 8, which still settles the whole list).

## A firing reserved, then launched on request

Decided by Oleg on 2026-12-10; what is open below is decided before it
is built.

- **A transition may declare that its firings wait to be launched.** When it is enabled and chosen its firing is reserved: it
  has its id, and its tokens are reserved for it, so no rival uses them
  (the reserved tokens of the literature's T-timed nets). Its function
  has not started.
- **The launch is asked for**, by a control's press or the program's
  call. The function starts then, and the launch may hand it a value.
- **A firing's moments are reserve, launch and land.** For every other
  transition the reservation and the launch are one moment, as built.
- **The real-time limit counts from launch**, as for every firing. A
  reservation has no limit.
- Reason: a firing that waits for someone is declared and drawn in one
  transition, with its tokens kept from rivals, and the recordings get
  a firing held open by a means the drawing shows. Not taken: a gate in
  a transition function's code that a control opens, a link the drawing
  does not show; "complete" for the press, which reads as if the
  function had run; "release", which a cancelled firing does with its
  tokens.
- Unchanged beside it: a fire button, whose tokens stay in their places
  until the press, and two transitions with a place between them.
- **It is declared on the transition, as `waits_for_launch`.** The
  property is part of the net's definition, so the drawing and the wire
  carry it, and it holds whether or not a control exists. Not taken: a
  transition that waits because a launch control is attached, since
  controls are kept apart from the net. The name does not say "from
  outside": a control's press acts from inside its net.
- **Three things launch**, as for `fire`: a control whose action is
  `launch`, the program's call, and a request on the wire. A control's
  press hands over the value its kind carries, a button none.
- **A reserved firing counts against its transition's
  auto-concurrency**, so by default one is reserved at a time. Where
  more are, a press launches the oldest and the program may name one.
- **A reservation cannot be withdrawn on its own.** To decline, the
  launch carries a value and the function hands the tokens back along
  an arc, so the way back is drawn. A `reset` or a `load` gives the
  tokens back, as for any firing. Not taken: a `withdraw` call, by
  which tokens would return on a path the drawing does not show; it
  can be added later without breaking a net.
- **A reservation is a state of rest, not work in progress** (the
  function has not started and no limit runs):
  - a run with only reservations left returns, saying it waits for a
    launch, and a wait for firings to end does not wait on one;
  - a net carried by a token may be taken and moved with a reservation
    inside, which travels with it; while a firing holds that net a
    launch in it is refused as any change is;
  - it holds lower priorities back only from its launch;
  - the heartbeat's longest firing is among the launched, and
    reservations are counted beside them;
  - a save must keep it (stage 8, with the tokens a firing took).
  A designer who wants the rest of a net to wait for the launch draws
  it, with a token both transitions need.
- Settled with it: the function is handed the net's parameters as they
  are at launch (Rust copies them at the take today); a button hands
  over no value (Python's hands `True` today); every other transition
  keeps its one `launched`, tokens and all, so no recording changes
  for it; a control acts on the loaded net only, so a reservation in a
  net inside is launched by the program or the wire.
- From the survey (2026-12-10): both engines already take the tokens and
  start the transition function in two steps, Rust's `launch_seated` and
  `start`, Python's `Flights._launch` and `start`. To move to the
  launch: the clock, the thread and its seat, and the `launched` record.
  Rust's net must keep the reserved firing, which its caller owns today,
  and its deep step needs a way to reserve only. Python's room for
  auto-concurrency is worked out from the counts and must come from the
  firings it holds.
- **The value reaches the function as a field of its firing,
  `launch_value`**, read from the `firing` a transition function already
  asks for. It is a boolean, a number, a text or none, what a control's
  kinds carry and the wire can send; the program's call is held to the
  same, so a net behaves alike whoever launches it. Every other firing
  has none. Not taken: a second reserved argument name, which fits
  Rust's tuple of inputs poorly.
- **The counts are four**: `reserved`, `launched`, `landed` and
  `failed`, on every net and transition, one for each moment of a
  firing. Every firing is reserved once and ends once, so `reserved`
  is the landed, the failed, the still reserved and those in flight
  together, and `launched` is never more than `reserved`; for a
  transition that does not wait the two are equal. A reservation that
  a reset or a load ends is told as `failed`, kind `cancelled`, its
  tokens back, as a cancelled firing whose function had not started
  already is, and counted there. Not taken: three counts with a line
  of its own for an ended reservation, which leaves the first moment
  uncounted and adds an event.
- **The wire**:
  - topology, per transition: `"waits_for_launch"`, written for every
    transition as `inline` is;
  - state, per transition: `"reserved": [{"firing", "reserved_at",
    "tokens"}]` beside `in_flight`, which lists the launched only;
    a token's `held_by` as for any firing;
  - events: `reserved {firing, transition, reserved_at, tokens}`, then
    `launched {firing, transition, launched_at, launch_value?}`, which
    tells no tokens again;
  - request: `launch {transition | firing, value?}`, addressed to a
    net inside as other requests are, answered at launch as `fire` is.
    Refused when nothing is reserved, when the value is of no allowed
    kind, when no thread is free, and when a firing holds the net;
  - a `fire` or `step` that chooses such a transition reserves it, and
    its answer says so.
- **Drawn**: a reserved token stays drawn in its place, marked as
  held, and travels into the transition at the launch, as the
  literature's reserved tokens stay in their places. The transition's
  box has a row saying it waits for its launch; a transition with a
  reservation has a look of its own, apart from a running one's; a
  launch control is lit while a reservation waits. The viewer and the
  Graphviz drawings alike. Not taken: tokens drawn into the transition
  at the reservation, which leaves the place looking empty for as long
  as a person takes; tokens parked on the box.
- **A net carried by a reserved token is held from the reservation**,
  as from a launch: nothing fires in it and nothing is put into it
  until the firing ends. One rule for every token a firing holds. Not
  taken: a net that runs on until the launch, whose state at the
  launch would depend on when the button was pressed. A designer who
  wants the net to run on uses a fire control, whose tokens stay free.
  So a held net read at once, an inject refused and a token held
  across a port can be recorded with a reservation.
- Settled with the rules for the builds: the engine's cancelling of
  every firing, which a reset and a load use, ends reservations too; a
  launch names a transition, for its oldest reservation, or a firing;
  a launch of nothing reserved is refused, `not_reserved` on the wire;
  a launch refused for a thread or an abandoned function leaves the
  reservation standing; a launch control's node is a transition that
  waits for its launch, checked where a control's node is.
- As both libraries built it, and aligned:
  - The number in flight cannot be worked out from four counts, since
    a reservation a cancel ends is failed and was never launched. Both
    read it from the firings, and the counts offer `unended`, the
    reserved less the landed and the failed.
  - A launch reaches a net inside: on the wire it takes the address
    `inject` takes; in the library the program launches there as it
    fires by name there. On an encapsulated net too, under the rule
    that switches and firing by name stay with the program and the
    runner.
  - The limits of a run count launches. A marking is not loaded into a
    net with a reservation until the program cancels. A copy has a
    reservation's tokens in their places and nothing reserved. A wait
    handed a reserved firing hands it back as it is.
  - On the wire a launch in a net inside is held to the threads of
    the whole loaded tree, as a `fire` is.
  - A run's summary counts every reservation, launch, landing and
    failure made while the run goes on, whoever made it, in both
    libraries.
  - Recorded: recordings 08, 13, 14 and 19 show the reserved firing.
    They show reservations, which are at rest, and keep no function
    running across requests, so no device the drawing does not show
    was needed; a launched firing in flight in the state and the
    heartbeat stay with each runner's own tests.
  - A transition function's note, which this stage specified and no step
    built, is the last piece of step 9. A function hands it back by
    calling `note` with a text on the firing it already asks for (Oleg,
    2026-12-11), as it reads its launch value there: what a transition
    function returns does not change, and Rust's transition functions
    return a fixed tuple. One note for a firing, a later text replacing
    an earlier one; told with the landing and never for a failed firing.
    Not taken: a wrapper round what a transition function returns. Built
    in both libraries: an empty text clears it; a note an abandoned
    function sets is dropped with no error; a copy's marking holds none,
    though a landing still in a copied record of events keeps its note.
    One difference left: Rust drops a note set after the function
    returned, Python tells one set before the landing.
  - The viewer shows a landing's note and counts the held tokens
    beside a place. Left for stage 8: its history shows a reserved
    token leaving at the reservation, since the activity crate has no
    public reading of the reservations it keeps. Left for stage 9: the
    inspector's own count row for a place still gives the library's
    count. For the note to the app at the handover: the relay has no
    route for `launch`, and a page test assumes a net that answers
    nothing while a transition function runs.
  - Tests still tied to time: those of the real-time limit, which can
    now read a `ManualTime` instead of sleeping; and those needing what
    the library does not have: a way to ask whether a run is waiting, a
    hook for a listener waiting for room, a way to hold an inline
    transition function open in a process test. For the timed
    transitions stage.
  - Left: where a net is both held by a waiting transition and short
    of a thread, the Rust runner's refusal names the thread and the
    library's would name the hold; matching needs a public reading
    the library does not have.
  - Stage 8: the Rust Graphviz drawing marks a held token once a
    snapshot keeps what a firing holds; a saved net loaded back counts
    a cancelled reservation as launched; the activity crate can only
    estimate firings in flight from a snapshot with a reservation.
- **The count beside a place counts what is drawn there and says how
  many are held**, `2 (1 held)`, for a reserved token and for one a
  running firing reads, so the number and the discs agree. The library
  and the wire go on counting the free tokens, which decide enabling.
- **A token a firing holds has one mark on the canvas**, for a
  reserved token and for one a read arc holds while its firing runs: a
  ring round it in the colour of its holder's state, the reservation's
  or a running firing's. Hovering the token lights the transition that
  holds it, and a small number says how many firings hold it when more
  than one does. Not taken: a line from the token to its holder, which
  crowds a busy net; a corner dot, which does not say who. The colours
  are shown to Oleg in the viewer before they are fixed.

## The order of work

1. The engine's words "stage one, two, three" become launch, in flight,
   landing, in prose and in private and test names. Public names that
   carry them wait for step 7, which replaces those functions.
2. Firing ids, and both moments recorded by the library for every firing.
   `fired` goes; the runners stop predicting and folding. Nearly every
   transcript is recorded again.
3. The three counts; a cancelled or dropped firing has its tokens back.
4. Transition functions on another thread unless declared inline;
   `real_time_limit`; a net that refuses to launch while an abandoned
   function runs; a transition function that asks for its firing;
   constants checked at build; Python's separate wait removed.
5. Auto-concurrency declared and drawn; enabled as the model defines it;
   the enabling degree; Python's one set of switches.
6. A priority that holds back, asked of the binding; firable; the
   selector in its new form.
7. `fire` and `step` in their new meaning in the libraries and on the
   wire, several firings in flight in both runners, a control's press
   as a `fire`, the refusals of a named `fire`.
8. In two parts. First, what a net keeps between calls. Then what the
   wire tells of a firing, and a held net read at once.
9. In two parts. First, a firing reserved and then launched on
   request (the section above). Then the last recordings, which need
   it, and the documents.

## Left for later stages

- Timed transitions: the deadline on the net's clock, and how it is
  declared beside the real-time limit.
- Stage 6: how far the refusal to launch reaches; and a failure on the
  other side of a port, logged there as a removal and an addition.
- Stage 7: how a Rust transition function's name is stated (P12), with
  the registry of names it feeds.

## Found while building

- An abandoned function cannot be killed, so one that never returns
  keeps its net from launching until the process ends. The whole-net
  refusal stands, and killing one is designed after stage 3
  (`FUTURE.md`; Oleg, 2026-12-07).
- The viewer says plainly that a function was abandoned and that the
  net launches nothing until it returns (Oleg, 2026-12-07), for as long
  as that lasts: a standing mark on the transition, a standing line on
  the status line with the limit and the time so far, the controls that
  would launch dim with the reason, and a word when it returns.
- Rust's `Net::press_with`, added in step 2 so that the runner can tell
  `enabled` after a launch while a press still runs its transition
  function within the call, goes in step 7 with that way of pressing.
  The observer of the deep step, which serves the same end for a firing
  inside a net within the net, goes in stage 6.
- Rust's failure kind for a result that could not be placed is
  `FailureKind::Unplaced`, `"result"` on the wire and in Python: a
  variant named `Result` makes the compiler print Rust's own `Result`
  in full in a user's errors.
- A firing made by a control's command or by a hosting program,
  and tokens entering or leaving a filter's view at a launch, still have
  `enabled` told once, after the call; no transcript covers them. Step
  7 looks at them.
- The Rust transcript harness stops at the first capture left unbound
  by a mismatch, hiding later ones, though it promises not to. Mended
  in step 9.

- Python refuses a write by a transition function whose firing has ended
  with its read-only error. Step 4 settles the error's name with the
  abandoned function's.
- Python's saved form holds `"counts": {"<transition>": {"landed": n,
  "failed": n}}`, listing transitions with a count above zero, and a
  save without it loads with every count at zero. Rust's matches.
- In Rust a firing dropped inside a net within the net is noticed at
  that inner net's own next call, so until then the outer net sees its
  token held, and a run can stop a step early. Stage 6 settles who
  looks, with the reach of the refusal to launch.
- The viewer shows the landed count under its old labels, "fired" and
  "times fired", and for a net on a runner the inspector's count of a
  transition is of the landings the viewer has seen, not the runner's
  count. Stage 9 settles what the viewer shows of the three counts and
  of `last_landed`, which it keeps and does not draw.
- Open, to put to Oleg before step 4 is built in Rust (surveyed
  2026-12-06):
  - Decided since: no thread, no launch. Rust's concurrent driver and
    runner, which run such a transition function inline today, and
    Python, which fails the firing after its launch, change in step 4.
  - Rust has no constant of a transition: a transition function is a
    closure and what it captures cannot be checked at build. Decided
    since (Oleg, 2026-12-06): Rust's rule is settled in stage 7 with the
    names of its transition functions; step 4 builds none.
- Rust's `reset` builds a new net, so the refusal to launch is kept by
  whatever holds the net across a reset, the runner and the viewer.
- Step 4 in Rust (2026-12-06):
  - The hand-over, measured for a trivial transition function: 0.8 µs a
    firing inline, 13 µs with a thread started for it, 6 µs on a reused
    worker of the concurrent driver. All fit a limit of half a
    millisecond.
  - `launch` starts the transition function's thread, waiting, before it
    takes anything, so it can refuse. `Firing::start` starts the
    function and returns; `Net::catch_up` notices what has timed out or
    returned, since a net changes only inside a call.
  - A token put back after a time-out is still read by the abandoned
    function, which holds its share, so a `remove` or `replace` of it is
    refused until the function returns. Since made the rule in both
    libraries (Oleg, 2026-12-07).
  - The runner looks every 50 ms while a function is abandoned.
  - An abandoned function inside a net within the net is told as
    returned at that inner net's next call, and those carried over a
    reset block launches without being listed. Stage 6.
  - In a browser the drivers' waits still use the standard clock and
    sleep, which fail there; only single firings of inline transitions
    are served.
- Left by step 4 for step 7, which settles the refusals: in Rust a
  failing choice or `function_still_running` met by a `step` or a press
  does not stop a running net, as it does in Python; and a run's
  choice refused for want of a thread has already moved the
  round-robin cursor.
- Rust's `Net::set_thread_starter`, added so the refusal can be
  tested, leaves the public interface and stays for the library's own
  tests: `threads` and `per_thread` are the one way to shape a run's
  threads (Oleg, 2026-12-07). To build.
- Python's `Transition` is frozen once built: an assignment to any
  field is refused, and a change means a new transition and a new net,
  as in Rust. Unfrozen, an assignment skipped the transition's own
  checks and the net's (Oleg, 2026-12-07).
  - A transition's constants, a dict a program or a transition function
    could still change in place, are read-only to the program, and a
    transition function is handed its own copy at each firing, as it is
    for tokens (Oleg, 2026-12-07). Not taken: handing the one object
    made unchangeable, which gives a function a tuple for a list. With
    it, `model_copy(update=...)` goes through the checks. To build.
  - Left for stage 7 (Oleg, 2026-12-07): in Python `Place`,
    `SubnetPlace` and `Key` take assignments unchecked (a renamed
    place is lost to the net's lookup; a changed type fails the next
    landing), and `Net` mixes structure with running state. Stage 7,
    where a definition becomes data, weighs splitting the two against
    refusing named fields. Not taken: refusing the fields now.
- Step 4 in Python (2026-12-06):
  - The hand-over, measured for a trivial transition function: 47 µs a
    firing inline, 115 µs on a thread of its own, 95 µs on a worker kept
    for reuse.
  - A transition function asks for its firing by an argument named
    `firing`, a name then refused for an arc, a constant and a
    parameter. `real_time_limit` is a number of seconds.
  - No request on the wire cancels a firing, so no transcript holds a
    `cancelled` failure.
  - A replay waits for an abandoned function only while an exchange is
    short of lines (`PROTOCOL.md` §11); Rust's harness must do the same.
  - After a reset an abandoned function of a net inside the old net is
    told as returned by the outer net, under the old firing's id.
    Stage 6.
  - The drawings do not yet show `inline` or the limit. Open: whether
    and when they are drawn.
- Step 4 in the viewer (2026-12-07):
  - A firing's transition function starts at its launch and its result
    is held until the tokens arrive, so the limit does not count the
    animation.
  - No notification says whether a timed-out firing's function was
    abandoned, so the viewer reads the state again after every
    `timed_out`. Step 8, which settles what the wire tells of a firing,
    weighs saying it on `failed`.
  - A reset while a firing is in flight and within its limit leaves its
    transition function running with no refusal in the new net; a runner
    answers a reset only after the landing. Open.
  - Open: the viewer's `Executor::Inline`, which means "the frame waits
    for the transition function", now clashes with the library's
    `inline`.
  - Read but not drawn: `inline`, the limit, the time a firing has left,
    abandoned functions, whether a failure was a time-out. A refused
    remote step goes to the log only.
- Step 5 (2026-12-07):
  - Neither library had another limit on a transition's concurrent
    firings than its concurrent driver's one launch a sweep, which now
    follows auto-concurrency. Neither saves a transition's definition,
    so auto-concurrency, like `inline` and the limit, is in the code
    and the topology alone.
  - Python had two records of the switches, the net's and the run
    context's, and the runner told their union. The context's is gone,
    and with it the refusal of a run whose context held switches.
  - Python counted a token as in use only for a firing in the net it
    carries directly; now at any depth, as Rust did.
  - For a transition that cannot launch, the runners search twice: for
    a launch, then for whether it is enabled.
  - The activity crate pairs by firing id, so a second launch no longer
    stands for a landing a host missed. A host that knows only the
    state's `in_flight` and counts can tell one firing a transition;
    step 8 adds the firings in flight to the state.
  - The boxes differ: Rust's has a row for the parameters the transition
    function reads, Python's one for the function's name. Each row has
    its tooltip line.
  - Open, Python: a firing cancelled or dropped while its function runs
    on frees its tokens at once, where a timed-out one's are in use.
  - Open, for stage 6: a token whose net holds an abandoned function
    is free once the firing inside has failed; a token an outer firing
    took at a subnet's port and that timed out is in use in the outer
    net alone, not for the subnet's own transitions.
- Step 5 in the viewer (2026-12-07):
  - Its bundled font has no multiplication sign, so the row reads
    `x3`, as the font's other stand-ins do. That stays: the viewer
    uses the nearest sign its font has, and no font is added (Oleg,
    2026-12-07, taking back a first choice of a new font).
  - Its box has no row for a transition function's parameters, and its
    hover gives no line for the name, which the hover already opens
    with.
  - For a net in process every summary of a transition now runs the
    search for a binding, each frame while one is hovered.
  - An auto-concurrency of 0 on the wire is read as not given, with a
    warning, where a malformed guard refuses the topology. Open.
  - Read but not shown: the degree, waiting for a free token, and how
    many firings are in flight; the status line's count of what is in
    flight counts transitions.
- The viewer's display of an abandoned function (2026-12-07):
  - `still running` stands under the box, not in it, since a row would
    resize every box of the net at each time-out and return.
  - On a runner a function abandoned inside an inner net is known only
    while that net is open in the viewer; otherwise only a refused step
    says so. Step 8, with what the state tells of nets inside.
  - Open: the library's own words for a refused step show beside the
    standing line for a moment; the legend's fire rows dim without a
    hover to say why; a net drawn in a pane gets no mark; a dim button
    still sends its step, which is refused.
- Step 6 (2026-12-07):
  - A firing in flight holds back a lower binding of its own
    transition, as it does any other transition's: with jobs 8 and 3
    under auto-concurrency 2 and priority by size, 3 waits for 8 to
    land. One rule, whichever transition the firing belongs to (Oleg,
    2026-12-07, confirming what both libraries built).
  - Within a step, a binding whose priority differs from the step's
    level waits for the next step, so every firing of a step has the
    one priority judged when it began: with jobs 3 and 8, the step at
    level 3 launches 3, and the next launches 8 (Oleg, 2026-12-07,
    confirming what both libraries built).
  - Rule 14's hold was built for arcs that take, as first written; a
    reader waited for good. Decided since, above; to build.
  - Python's step 6 made its concurrent drivers start the next step
    at once, where `Runner.run` waited for a landing, as Rust's
    driver still does. Decided since, above: at once; Rust to build.
  - In Python the hold lasts until the outer net's next choice; a net
    held when its outer net's run ends stays held, and a named fire
    inside a held net is not refused. Open.
  - A reader refuses a message that lacks a field the protocol always
    sends, naming the field, in every reader and for every such field
    (Oleg, 2026-12-07). Until now Rust read a missing `priority` as 0
    and a missing `auto_concurrency` as 1 while refusing a missing
    `inline`, Python kept a missing `priority` absent, and the viewer
    read a missing `firable` as false. Fields that may be left out
    are untouched. Built in both libraries; the viewer follows.
  - A field a reader does not know is ignored, in every reader, as
    PROTOCOL.md says, so a version can grow without a bump; Python,
    which refused one in most messages, changes (Oleg, 2026-12-07).
    Not taken: refusing them, which makes every addition a new
    version. With it: a request's `params` is marked optional in the
    contract, as both runners read it; Rust accepts the two fields it
    required that the contract marks optional (a transition's
    `detail.params`, a described net's `mode`); and the contract's
    examples gain the fields a strict reader needs. To build.
  - The hold lasts until its transition has been offered, so it goes
    on while the transition, its tokens now free, waits for a thread;
    Rust's second round ended it when the tokens came free, which
    lets the net inside take the freed thread and busy the token
    again. To build, and to check in Python.
  - Off the wire the libraries differ in which transition an
    `outranked` refusal names where one of the top priority is in
    flight and another firable (Rust the first declared, Python the
    firable one) and in its wording. A topology without `priority` is
    read as 0 by Rust and kept absent by Python. Open.
  - Both refuse a press with `function_still_running` before
    `outranked`, then waiting for a free token; PROTOCOL.md gives no
    order for the first pair.
  - No shared transcript holds `outranked`, since a press waits for a
    firing in flight to land. Step 7 can add a control to `roll-call`.
  - Python's nested-nets test that chose at random at each step now
    draws a tie-break per net, a selector being pure and given at
    build, so it explores fewer orders.
  - `petritype::Standing` shares its name with `petritype_activity`'s.
- Step 6 in the viewer (2026-12-07):
  - The viewer gets one look between idle and lit for a transition
    that is enabled and not launching, whatever the reason, with the
    reason on hover and in the inspector: `outranked by Dismiss
    (priority 1)`, `waiting for a free token`, `waiting for a thread`
    (Oleg, 2026-12-07). As built, an outranked one was drawn idle and
    one waiting for a free token lit. Not taken: a look for each
    reason, which would need a legend. Built: an idle box with a
    band in the lit colour inside its edge.
  - Activate chooses again after each launch, since the library keeps
    what fixes a step's members private, so a transition a launch
    enables at the same priority can enter the same step. Open: a
    public maximal step, which step 7's `step` may be.
  - A missing `firable` is read as false, so a runner from before
    step 6 shows every transition idle.
  - On a runner the inspector's priority is that of the last state
    read, `enabled` not carrying it.
  - Over a runner the transition that outranks cannot always be
    named: a firing's launch priority is not sent, and a priority that
    failed is left out of the state exactly as one not yet read is.
    For step 8.
  - `Executor::Inline`, the viewer's name for a frame that waits for the
    transition function, shows in the inspector beside the library's
    unrelated inline transition. To rename when step 7 rebuilds the
    viewer's launching.
- The rounds (2026-12-07):
  - A run whose firing timed out ends with that failure. Launching
    before landing would otherwise have met "function still running"
    first, so a round with such a firing launches nothing.
  - A call's share of the thread limit is free once the net records its
    end: its firing landed or failed, its try's failure, an abandoned
    function's return (2026-12-20; it was free at the return, which let a
    launch exceed what the wire had told).
  - The stop is looked at when a round starts, and wakes a waiting
    run and a pace being waited out.
  - Python wakes a waiting run through its inbox and its stop; Rust
    had only a flag that was read, so it gains a handle that wakes
    (built as `Bell`; to be `RunSignal`, with `wake` and `stop`,
    Oleg, 2026-12-07). A change the program's own per-round code
    makes counts as input without being woken.
  - Python's runner no longer looks at an idle started net every 30
    seconds. Rust's still does, and polls for an abandoned function's
    return; both go in step 7, which rebuilds the runners.
  - The docs called the limit on the number of firings "pacing". It
    is a limit; `pace` is the least time between rounds.
  - A save file still refuses a field it does not know. Left: a save
    is not the wire, and dropping part of a saved net unseen is worse
    than refusing it. For the stage that puts saving on the wire.
- Observation (2026-12-07):
  - A net that arrives inside an observed net is told as it is: one
    event per token it holds, at every depth, after the event that
    announces its token. Before, Rust told its whole history, which an
    unobserved net no longer keeps. One number per net, the version up
    to which it has been told, decides it, so a net that only moved is
    not told twice; a net told before and changed unseen since says
    that it must be read again (`Resynced`). To check in Python.
  - What a transition function writes into a net its token carries is
    told at the landing, after the outputs and before the landing's own
    event.
  - Rust: 31 tests had stopped checking anything once events were no
    longer always built; they ask for the record and check again.
  - Python: an inner net's `record_events` is overwritten by the outer
    net's at each deep step, so an inner net asked by itself loses its
    record. In Rust it keeps its own. To fix in Python.
  - Python refuses an async observer, since an observer is called
    within the change.
  - A transition function that changes a net it does not hold, or writes
    to places directly, is misuse in Python and not guarded; Rust cannot
    express it.
  - Left for step 7, which replaces what they hang on: Rust's hooks on
    the deep step and the press, called before a transition function
    runs; Python's handed-in `Fire` run on a helper thread; the
    last-firing histories Python's drawing reads.
- Step 7, part one, the libraries' calls (2026-12-07):
  - A call that refuses still lands first what had returned: landing
    is not the refusal changing anything.
  - A run takes over what is in flight on its net when it starts. To
    align in part two: those firings count as landed or failed and not
    as launched by the run, and a failure among them ends it.
  - The value `fire` hands back was named `Firing` in Rust and
    `FiringHandle` in Python, where `Firing` was the transition
    function's view. One name in both in part two: `Firing` for the
    value, `FiringInfo` for the function's view.
  - A firing asked directly of a net inside is judged against that net's
    own functions running on threads, so the tree around it can pass a
    thread limit stated for the outer net. For stage 8's total.
  - A `step` whose selector fails after some launches is an error; the
    firings it launched stay in flight and come back from `catch_up`.
  - Python checks the whole marking at every `fire` and `step`, a cost
    in proportion to the tokens, because a place can still be edited
    directly. For stage 7, which closes that.
  - Python: with its `strict` option a refused handed-in `Fire` is
    raised and ends the run, as the program asked; otherwise logged.
  - Rust's pipe test for the recordings waited 2 seconds for the lines
    after an answer and failed once under load. To fix in part two.
  - Rust's runner was left on items the library builds only inside its
    own workspace, so it did not build as another crate's dependency:
    the viewer's tests that need it could not run, and a published
    runner would not build. Part two: the runner uses the public
    interface only, checked by a build from outside the workspace.
  - The viewer on the new calls: a firing lands as soon as its
    transition function returns, and its output waits for its input to
    arrive before it is drawn leaving. Activate launches a maximal step
    each frame and is held to the thread limit. A press answers
    at launch.
- Step 7, part two, the runners and the wire, as Python built it
  (2026-12-07):
  - The protocol's version stays 3: it is unreleased, and this is one
    more of its differences.
  - Every recording's `load` states `threads: 4`, because the default
    differs between machines. The default is covered in runner tests.
  - On the wire a call's share is in use from its `launched` line to the
    line that ends it, which since 2026-12-20 is the library's own count,
    read by the runner.
  - `threads` rides on the loaded net's `enabled` only. A launch in a
    net inside writes a loaded-net `enabled` for it.
  - To record a `step` of several firings exactly, roll-call's `Check
    the Front` became inline.
  - At a `reset` or `load`, a firing whose function had already failed
    and not yet landed is told of that failure's kind, not `cancelled`.
  - A read of a token a read arc handed to a transition function no
    longer waits; only a read addressed into a net a firing holds does
    (step 8).
  - A run stopped by a refused or failing choice says
    `execution_stopped`, reason `transition_failed`, as before.
  - Python's runner serves requests while a transition function in a net
    inside runs. For that, to wait for a firing without landing it, and
    to cancel a firing, it uses private pieces of the library: no public
    call does these. Stage 6 makes a firing in a net inside an ordinary
    firing in flight.
  - Python kept three fields named as histories that held the last
    firing only, set by a `fire` and not by a `step`. They are removed
    (Oleg, 2026-12-08): the net keeps the name of the transition whose
    firing landed last, set at every landing, and Python's drawing
    colours from that and the transition's arcs. Reason: one fact kept
    once under a true name, and nothing written for a net nobody
    draws.
- Step 7, part two, as Rust built it (2026-12-08):
  - Rust's runner is a crate of its own, so it can use the public
    interface only. Four things it needed were not public and now are:
    a wake at a transition function's return (`wake_on_return`: the net
    calls the program's function, the program then calls `catch_up`);
    cancelling what is in flight (`cancel_in_flight`), for `reset` and
    `load`; a press that states its thread limit (`press_with`); and a hook
    on the unnamed `fire`, called once a firing in a net inside has
    launched, so the runner can tell the loaded net as that launch left
    it. The first two are confirmed (above) and need twins in Python,
    whose runner does both through private pieces. The hook stands only
    until stage 6.
  - A net that replaces another also waits for the functions of
    firings the old net still had in flight, cancelled or not.
  - Until stage 6 the Rust runner answers nothing while a transition
    function in a net inside runs (it runs within the call); the
    heartbeat is still written. Python's runner answers meanwhile.
  - To align in Python: a `reset` or `load` first lands what has
    returned, as every call does, then cancels the rest. Python cancels
    a firing whose function had returned well and not yet landed.
  - For step 8: after a `load` of a different net, a function still
    running whose transition the new net lacks is neither listed as
    abandoned nor told as returned in Rust, though it keeps the net
    from launching. The library's refusal texts carry ids, which the
    runner strips; a wording by name in the library would be cleaner.
  - Test debt left in Rust: the process tests rely on sleeping
    transition functions in the example binary, and two library tests
    retry a thread-start race.
- Step 7, Python's twins of the two calls (2026-12-08):
  - Python's wake is an awaitable, `until_returned`, and also ends at
    the earliest real-time limit. Rust's is a function the net calls,
    and a Rust program times the limit itself: the library has no
    thread of its own to do it.
  - To align in Rust: `cancel_in_flight` first lands what has
    returned, as every other call does and as Python's now does.
    Rust's lands nothing and its runner calls `catch_up` first.
  - To align in Python: an abandoned function's return is told by the
    next call on the net, as in Rust. Python's library tells it by
    itself when the function returns, outside any call of the
    program's.
  - For stage 6: `catch_up` lands the net's own firings only, though
    the wake, the cancel and the thread limit cover the nets inside; and
    the way down on a firing launched by a call on a net inside
    differs between the libraries.
- Step 8, part one, what a net keeps, as Rust built it (2026-12-08):
  - Counted in tests: one token arriving in a net of 100 independent
    transitions asks 1 guard where it asked 100; a round of choices
    and readings with nothing changed asks nothing where it made 17
    calls; a run enters 1 net of a tree of 50 for one change where it
    entered 50.
  - A marked transition is asked again at every choice and every
    reading; `recheck_every` only bounds how long its answer holds and
    sets when a waiting run wakes.
  - Only a guard's, a priority's and a filter's parameters mark; a
    parameter only the transition function takes reaches no answer.
  - A net inside with firings in flight or an abandoned function is
    still entered at each step, to land or end them; an idle one is
    not.
  - The check panics in Rust, naming the net, the transition and what
    differed; readings hand back no error there. The whole suite runs
    a third time with it on, through a build feature.
  - A share of a read token could drop on another thread before the
    net saw it. Each firing now keeps its own share, so a token is in
    use until the net itself ends the firing or notices the function's
    return.
  - A marked transition that cannot launch costs two searches per
    need, and a net's first choice one more search per transition that
    cannot launch; after that the answer is kept.
  - A host program that fires its own net reads `recheck_in` itself;
    the runner wakes only for a net it runs.
- Step 8, part one, as Python built it (2026-12-08):
  - Counted against the code before: one token into a net of 100
    independent transitions and one reading ask 2 guard calls where
    they asked 101; a tree of 50 nets with one change is entered in 1
    net where it was entered in 50, and in none when nothing changed;
    a runner's started net of 10 makes 1 search for an inject where it
    made 20, and none for a read that changes nothing.
  - Closing direct edits went further than first listed, by the same
    rule: a place's name and port, a subnet place's name, and a net's
    real-time limit, `exposed` and template are fixed at build too; a
    subnet that rests in another net is refused; a place stays its
    net's even after that net is gone, and a copy is the way to reuse
    it.
  - Python's abandoned functions already freed their tokens only when
    the net was told, so nothing changed there.
  - Output arcs reach no answer: neither library has place capacities.
  - The functions running on threads and the earliest limit are not kept
    as numbers, since a function's return changes them unseen; they are
    found by walking only the nets whose summary says a firing is in
    flight.
  - A transition function on a thread could write at once into an
    exposed net of the same tree that its token does not carry; Rust
    cannot express this. Refused (Oleg, 2026-12-08): a transition
    function writes only into a net its token carries, and that write
    lands with its firing; a write into any other net of the tree fails
    the firing. Reason: a net changes only inside the program's own
    calls, the order of events must not depend on timing, and the
    drawing shows every way a transition can reach a net. A transition
    function hands a result elsewhere through an arc or a port.
  - To fix with part two: `until_returned` returns at once while a
    kept answer's time has passed, so a program that loops on it
    around a held net can spin.
- Step 7, the viewer on the new wire (2026-12-08):
  - Built: `Fire`, `Step` and `Repeat Fire`; a transition waiting for
    a thread drawn as waiting; a firing cancelled by a `reset` or
    `load` drawn as its tokens going back, with no failure flash.
  - A relay over HTTP needs a route for `fire`, and its route for
    `step` now means a maximal step. The page contract in the viewer's
    `web/EMBEDDING.md` still says step for one firing. Both go with
    the handover to the app.
  - For step 8: the state does not say why a function was abandoned,
    so after a reset the viewer says it ran past its limit when its
    firing was cancelled. The thumbnail (`petritype-activity`) still
    glows a cancelled firing as a failure.
- A transition function changes no net of its own tree, as Python built
  it (2026-12-08):
  - The tree is every net with the same outermost net. A net a
    transition function built, a net no place holds and a net of an
    unrelated tree are outside it and stay the function's to change. A
    firing launched from inside another transition function's call is
    held to that function's tree too.
  - Refused with the existing `ReadOnlyError`, which names the
    transition, before the rules of encapsulation and of holds judge
    the act. It covers every act that changes a net, not only a put: a
    parameter, a switch, a `fire`, a `step`, a turn, a load. The firing
    fails with it, also when the transition function caught it.
  - Python's limit: a thread a transition function starts itself carries
    no context, so its write is not recognised as the function's.
  - A transition function reads no net of its tree that it does not
    carry either (Oleg, 2026-12-10): the read is refused with
    `NotCarriedError` and the firing fails, as for a write. Reason: a
    transition function is handed its tokens by its arcs, its parameters
    by name and its firing; a read from a thread could see a change half
    made; and Rust cannot express such a read. Python judges the
    readings the library offers as functions, by whether the caller is
    outside the library; a plain attribute of a net cannot be judged.
    The count that guards what is kept stays, for a program on two
    threads and a transition function reading a net of another tree.
  - To check in Rust: that a firing whose transition function met two
    refusals fails with the first, as Python now does.
  - Left as it was: a transition function that holds no net, and catches
    a refusal on a net of another tree, is not failed for it; it acts
    there as that net's program.
  - Three engine steps still carry public names in Python
    (`NestedNets.drain`, `took_turn`, `took_own_turn`) and are not
    refused to a transition function. For stage 7, with what is public.
- Step 8, part two, what the wire tells, as both built it
  (2026-12-08):
  - Settled while building, each the same in both: one shape for who
    holds a token and who holds a net; a held net is held also while
    an abandoned function keeps its token; the heartbeat counts an
    abandoned function until its return is told; a connection's filter
    covers the tokens listed with a firing; the earliest recheck is
    taken over the nets a step enters; a `launched` carries its time
    and the log takes its start from it; a command into a held net is
    `held_by_firing`.
  - Deferred to stage 6: after a `reset` or `load`, a function still
    running in a net inside the old tree refuses launches and is
    counted by the heartbeat, but is listed nowhere. Python listed it
    before, where an outer and an inner firing could share an id.
  - Deferred to stage 8: the words of `held_by_firing` differ between
    the runtimes, and so does its place among the refusals of an
    `inject` (Python gives it last, after `encapsulated_net`; Rust
    before the place and the token are judged). Rust's library has no
    refusal of its own for it.
  - A difference left: a failed firing's duration in the log is
    measured on the wall clock in Python and on a monotonic clock in
    Rust; `failed` carries no duration of the library's.
  - Python closed a hole Rust did not have: a net carried by a token
    at a subnet's port was not held while a firing of the net around
    read that token.
  - For step 9: no recording shows a firing in flight, a held net or a
    heartbeat, since the conformance harness plays every firing out
    within its exchange. The harness needs a transition function it can
    hold open.
  - For step 9: Rust's test debt (a retry around a thread start in the
    real-time limit tests; sleeping transition functions in the process
    tests).
  - A difference left: Python hands a taken token's value beside the
    firing's tokens, Rust through a reading of its own.
  - A reader that follows the notifications can keep the holds itself,
    except one that joins mid-flight (one read of the state) and a
    token that comes into view under a filter while held.
- Step 8, the viewer on what the wire tells (2026-12-08):
  - It no longer works out what outranks, who holds a token or a net,
    why a function was abandoned, the firings in flight for a reader
    that joins mid-flight, or which firing wrote into a carried net.
  - A held token is said in the inspector and the tooltip only; its
    look on the canvas is to decide.
  - It checks its picture against a heartbeat's counts only for a net
    with no nets inside: the state lists a net's own firings and the
    heartbeat counts the tree. With stage 6.
  - One probe at a landing remains, for a token that goes where the
    viewer cannot see: the wire does not say a token was consumed.
  - The wire does not say where a token taken before a reader joined
    stood in its place, nor which firing changed a parameter.
  - The library's time type is now public (`SystemTime`), after the
    runner stopped compiling for the browser target; the Rust gate
    builds the runner for that target.
  - Open: the runner's monotonic clock is the standard one, which
    fails at run time in a browser. No page drives the runner today.
  - The mirror cannot build the library's `FunctionReturned` event,
    whose net id has no public constructor; nothing draws it.

## To verify while building

- The order of events in a run should follow the net's logic and not
  time. Rounds wait on events, and for transition functions on threads
  which returns first can still differ between runs. Revisit, with a
  round that waits for all its firings as the alternative, if any case
  turns up where that timing changes what a net does in a way a designer
  could not foresee (Oleg, 2026-12-07). First case, found building the
  rounds in Python: with transition functions on threads the turn order
  between a net and its take-turns nets inside is fixed only at the
  start, and then follows which function returns first. With inline ones
  it is exact. Second, found in Rust: the hold is set at the end of the
  outer net's own step, so a ring can launch once more in a net inside
  first. For stage 6.
- A write a function tries after its firing has ended is refused in both
  libraries, never taken for the program's own.
- Where an arrival stands among tokens a reader has not seen, and where
  a held token stands when a page leaves it out, which the viewer found
  the wire does not tell.
