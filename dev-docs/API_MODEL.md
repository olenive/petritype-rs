# The Petritype API model: decisions so far

Oleg's decisions of 2026-12-01, in the order they build on each other, each
with its reason. The names, the arcs and firing, stages 1 to 3 of
`API_BUILD_PLAN.md`, are built; the rest is not, and that file says
what comes when. Open questions are at the end.
Later additions he wants are in `FUTURE.md`; the format of a net's
definition as data is in `API_DEFINITION.md` and the operations and events
in `API_OPERATIONS.md`.

## What the API is

- **One language-neutral model** of concepts, operations and events, with
  three bindings: the wire, which implements all of it and is where Rust
  and Python are tested as interchangeable, and each library's own
  interface, which uses the same names and behaves the same in its
  language's idiom. Reason: callers (viewers, controllers, agents) sit
  outside the process, and a wire that papers over two different libraries
  is how the runners came to differ.
- **A clean breaking design is preferred to an additive patch.** The
  renames and changes below land in one breaking pass, with no aliases, and
  the protocol's version moves with it.
- **Code is one way of writing a definition.** Each library derives the
  neutral description from the language's types and annotations; that
  description is what a runner reports and what it accepts from outside.
  Writing a first net in a language needs no extra declarations.

## Creating and changing a net

- **A caller creates a net by sending its definition as data**: places,
  transitions, arcs, groups, ports. Each transition names a transition
  function a programmer registered in that runner; placement functions,
  guards, priorities and selectors are registered by name too. Sending
  code is ruled out (not interchangeable, and it runs a caller's code in
  the net's process). Loading a registered net by name stays as the first
  stage.
- **A net's structure is fixed once built and changed by replacement**: a
  whole new definition is built, checked and swapped in, tokens carried
  over by place name. In-place editing may come later as a shorthand with
  the same meaning. That needs stable names for places and transitions, a
  structure version that moves at each replacement, and carry-over rules
  written once.

## Firing

- **A firing has two moments and three phases: launched, in flight,
  landed** (or failed). The literature's start, in progress, end. Both
  libraries record both moments themselves, for every firing; the runners
  predict and merge nothing. A net's version moves once at each moment.
- **Every firing has an id**, given when its tokens are taken, counted per
  net, opaque to callers, and carried by everything the firing causes: its
  launch, its landing or failure, tokens it changes, its log entry, the
  answer to the step that caused it. A produced token is a new token,
  linked to what was consumed by the firing's id.
- **A transition may declare that its firings wait to be launched**
  (`waits_for_launch`). Its firing then has three moments: reserved when
  chosen, with its id and its tokens held from rivals (the reserved
  tokens of the literature's T-timed nets); launched when a control, the
  program or a request asks, which may hand its function a value; then
  landed. Reason: a firing that waits for someone is declared and drawn
  in one transition, its tokens kept from rivals. A reservation is a
  state of rest: no limit runs, it holds nothing lower back until its
  launch, and a run with only reservations left returns. It is not
  withdrawn on its own: a launch's value can make the function hand the
  tokens back along a drawn arc. For every other transition the
  reservation and the launch are one moment. Four counts follow the
  moments: reserved, launched, landed and failed.
- **Every firing has a real-time limit**, its transition's or its net's,
  five minutes unless declared, counted from its launch. One that runs
  out fails, and its net launches nothing while the function it let go
  of has not returned. A transition function runs on another thread, so
  that its time can be watched, unless its transition declares it inline
  or it is async, and a run launches a firing only when its function can
  start at once.
- **A binding** is the choice of tokens for one firing (the code's "plan").
- **`fire` fires one transition**: the one named, or the selector's choice
  when none is named. **`step` launches a maximal step**: every firing
  that can start now, within each transition's auto-concurrency,
  conflicts settled by the selector, so the wire can advance a net
  concurrently. Both answer at launch (`API_OPERATIONS.md`).
- **A place is a multiset** (a bag): the order of its tokens has no say in
  whether a transition can fire. The libraries keep arrival order only to
  choose deterministically.
- **A transition is enabled if some binding satisfies its arcs and its
  guard**, the literature's rule. No token blocks a transition by being
  present unless an inhibitor arc or a limit says so. When several
  bindings would do, the engine takes the one with the oldest tokens, arcs
  in declaration order: a fixed choice, so that runs repeat and nothing
  waits forever behind newer tokens. The engine searches whether or not
  there is a guard (Oleg, 2026-12-03, in place of the greedy choice of
  2026-11-28, which could leave a transition waiting though a binding
  existed, where two filtered arcs share a place).
- **Auto-concurrency** is declared per transition: the most of its firings
  that may be in flight at once: a number, 1 by default. There is no
  "no limit" (Oleg, 2026-12-06): a transition that takes no token could
  then start firings without end, and one that does would start a firing
  for every token; it can be added later without breaking a net. It is
  part of the definition and is drawn. Above 1, no order is promised
  between firings of the transition.
- **Enabled** means the transition's conditions hold: switched on, its
  arcs satisfied, its guard passing, and fewer firings in flight than its
  auto-concurrency. It is **firable** when it is enabled, any delay it
  declares has passed, and no transition of higher priority in its net is
  firable or in flight (the pair of the literature on time Petri nets); with no delay
  and no priorities the two are one. The **enabling degree** is how many more it could
  start. The manual switch is **switched on / switched off**.
- **Readers share, takers are alone.** Any number of firings may read one
  token at once; a firing that takes a token needs it alone. A taker
  passes over a token that is being read and takes the oldest free one
  (Oleg, 2026-12-02), as a bag requires. A token being read is still in
  its place, so a taker that fits only such tokens stays enabled and
  firable and launches when one is free; a taker that must not be
  overtaken by readers is given a higher priority, which holds them
  back (Oleg, 2026-12-05). A token whose own net has a firing in flight
  is in use too, and a firable transition that waits for it holds that
  net still, which launches nothing new until the transition has been
  offered to the selector, so that a net which never rests cannot keep
  its token for good (Oleg, 2026-12-07). A reset arc waits while any token its filter
  accepts is being read, so that once it fires its place holds none of
  them, as the literature's reset arc means. Not taken: waiting for the
  oldest, which lets one long read of the front token stop every taker;
  and barring new readers from a token a taker waits for, which overrode
  the selector, made a concurrent run differ from one firing at a time,
  and had no clear meaning beside a guard.
- **An input arc declares three things**, in place of a list of kinds:
  what it does with tokens (take them or read them), how many (a number,
  the literature's arc weight, 1 unless declared; or all of them, with "at
  least n", 0 unless declared), and which (any token, or those a filter
  accepts). Four names cover it: **arc** (takes a number), **reset arc**
  (takes all), **read arc** (reads a number), **survey arc** (reads all).
  A filter may sit on any of them, so "take every expired ticket" is a
  reset arc with a filter. Two stretches of the literature, said once: a
  reset arc given a least holds its transition back (it equals the
  literature's ordinary arc and reset arc on one place), and a survey arc
  is not a read arc, since it needs no token present.
- **No arc changes a token in place.** A token is changed by an arc that
  takes it and an output arc that returns it, as in the literature. So a
  token at rest never changes: a place changes only at a launch or a
  landing, a transition function's work shows only when its firing lands,
  a failed firing leaves nothing behind, and a token's keys, worked out
  when it lands, stay true. The one exception is a token that carries a
  net, whose net runs. The costs accepted: a changed token is a new token
  with a new id, so a long-lived thing is identified by a key; and its
  place is one token short while the transition function runs, which an
  inhibitor arc or a survey from another transition sees (a capacity does
  not).
- **A transition function is lent what it takes; the engine keeps it**
  (Oleg, 2026-12-01). At launch a taken token is marked as taken and stays
  with the engine; if the firing fails the mark is removed, and if it
  lands the token is removed. So taking and reading are one thing until
  landing, a failed firing always has its tokens to put back, a save in
  mid-flight has them to write, and a taken token keeps its room because
  it is still there. The function cannot change what it was lent: to hand
  on a changed token it builds a new one, and it may pass a token it took
  on to an output arc as it is. Passing on is said outright, and the
  engine moves the token it kept, so the token keeps its id (Oleg,
  2026-12-02) and, passed on to the place it came from, the position it
  had there (Oleg, 2026-12-04); in any other place it is the newest. A
  token keeps its id for as long as its value is the same, and a changed
  token is a new token. This is how a token that carries a net moves
  between places. Python cannot prevent a change, so it copies a token at
  launch unless its type is frozen. In Rust every token type must be safe
  to share between threads, checked at build; Rust cannot refuse a type
  that holds a lock or an atomic, which a transition function could change
  through a loan, so for those the rule is stated, as in Python. A token
  that carries a net is no exception (Oleg, 2026-12-04, where a transition
  function could fire the net and what a failed firing did to it stayed):
  the function reads the net and writes at the ports its arc reaches, its
  writes land with its firing, and the net fires on its own turn, so a
  failed firing leaves the net as it was. So in Rust a carrier is lent
  like any token and stays in its place, and a save in mid-flight writes
  it where it stood. Not taken: giving the transition function the token
  and keeping a copy made at launch, a copy on every firing; and losing
  tokens whose type cannot be copied.
- **One kind of arc leaves a token and looks at it: the read arc.** The
  token is held, shared, until the firing lands, so what a firing read is
  still true when it lands. Whether the transition function gets the token
  on loan or a copy of it is how each language hands it over, and is drawn
  the same. The snapshot is no longer a kind: its copy freed the token at
  once, so a firing could land on a value the net had since replaced. A
  value to be read without holding anything is a net parameter. A "not
  held" option can be added later without breaking a net.
- **Readers overlap in both libraries.** Two firings that read one token
  may be in flight at once, and the rest of the net carries on. In Rust a
  firing that reads holds a share of the token while in flight and a taker
  waits until the shares are back; every token type must be safe to share
  between threads, as lending requires (above). With no arc changing a
  token in place, no transition function of a net's own runs inside a
  launch, so the Rust runner is not silent for the length of such a call.
  It still is for a firing inside a net within the net, which a deep step
  runs within the call; that goes with nets inside nets (stage 6). A net a
  token carries does not run while a reader holds the token.
- **A priority holds lower transitions back**, the literature's meaning
  (Oleg, 2026-12-01): a transition may fire only while no transition of
  higher priority in its net could fire now or is in flight. So "apply changes before
  anything else" is one number, and "end the phase when nothing else can
  fire" is the lowest priority in the net, where the model's first
  meaning (a priority only ranks the enabled transitions for the
  selector) let a `step` launch both. Its scope is one net; work in a net inside is waited for
  by reading that net's `quiescent` key. A higher transition holds others
  back while it is firable and until its firings have landed: in the
  literature a firing is instant, so its effect is complete before
  anything lower is considered, and a firing that takes time must be
  treated the same, or "End phase" would launch while "Apply change" was
  still in flight. A long firing of high priority therefore holds up
  what is below it. One waiting out its delay holds nothing back. A `step`
  launches only the highest priority level that is firable when it
  starts. Being outranked does not stop a delay
  counting, since the transition is still enabled. The literature on
  priorities has a third word, "has concession", for a transition whose
  own conditions hold; folding priority into firable spares it.
- **Conflict** is the situation where firing one enabled transition
  disables another. A net resolves it with its selector and tie-break.
- **A dead marking** is one in which no transition is enabled. A running
  net is **quiescent** at a dead marking with nothing in flight, at every
  depth.

## Nets inside nets

- **A place that holds nets declares one thing: its nets are autonomous
  (the default) or driven.** An autonomous net fires on its own, the
  literature's word for a net inside a token that does so; a driven net
  fires only when a transition function or a caller fires it. The four
  stepping rules go: between nets only cause before effect is promised, a
  `step` has no turns, a net hosted elsewhere cannot be held to an order,
  and "inner first" let a net that never rests starve the net around it.
- **Firing one at a time, nets take turns in one fair rotation**, the same
  in both libraries: the net itself and each autonomous net inside it, in
  a fixed order, one firing a turn, starting after whoever fired last and
  skipping a member with nothing enabled. It is fixed so that a run
  repeats; a net may not lean on it.
- **"Finish the inner net first" is a condition on an arc, not an order.**
  Every place that holds nets gives each token a built-in key,
  `quiescent`: its nets are at a dead marking with nothing in flight, at
  every depth. An arc filters on it like any key, so it holds in every way
  of firing, is drawn where it matters, shows on the wire and can be
  queried. A turn-based game: characters wait in a driven place, act in an
  autonomous place of capacity 1, and "End turn" takes only a quiescent
  one. The other way, for a turn with no outside input: a transition
  function fires the net it took until a dead marking, the whole turn one
  outer firing (later the invocation transition). This key is how the one
  exception to "a token at rest never changes" shows.
- **A read arc may point at a subnet place itself**, not only at one of
  its ports (Oleg, 2026-12-01, asked by a game whose turn waits for its
  map). For reading, a subnet place is a place that always holds exactly
  one net, with the same built-in `quiescent` key, so "End phase" reads
  "Map" with a filter on it and the wait is drawn. Only reading: the net
  is never taken, since structure is fixed. Not taken: a separate
  declared condition on the transition.
- **A place that holds nets may declare keys worked out from the carried
  net** (Oleg, 2026-12-01): the key function reads the net and never
  changes it, and the engine works the key out again whenever that net
  changes, as it does `quiescent`, which is the same mechanism built in.
  Filters and guards use such a key like any other, and it shows on the
  token, on the wire and in queries: a soldier's stance, read from his
  net, lets "Set off" wait until none stands still. A net hosted
  elsewhere can work out its own keys and send them. Not taken: any
  filter or guard reading a carried net directly, a dependency shown
  nowhere; and reading nothing inside, so that a net must report its
  state out through a port by hand.

## What a net's own code may read

- **A guard and a priority read only the tokens their transition's own
  arcs offer, plus the net's parameters.** A selector reads no places: it
  is handed the firable transitions, which share one priority. Reason: a
  guard that reads the whole net is a dependency the drawing does not
  show, and could reach into a net hosted elsewhere. Viewers, saving and
  the engine keep full read access.
- **Functions that decide are pure; a transition function acts, and only
  outside the net** (Oleg, 2026-12-01). A guard, filter, key, priority,
  selector or timing function gives the same answer for the same inputs,
  and the engine may call it any number of times, or keep its answer
  between calls until what it reads changes. A transition whose guard,
  filter or priority reads what the net does not hold, a clock for one, is
  marked `reads_external_state`, drawn, and asked again each time its net
  chooses. A transition function is where a net touches the world (it
  pings a host, sends a message), so it is not pure, but towards the net
  it is: all it knows of the net arrives by its arcs, all it changes in
  the net leaves by its arcs, and it runs once per firing. What follows:
  - A transition function that needs the time asks to be handed the
    instant of its launch on the net's clock, as it may ask for a net
    parameter, so it works under a simulated clock.
  - Randomness is a token: a transition function takes the generator's
    state, draws, and returns the advanced state, so the same tokens give
    the same run.
  - An effect on the world can happen twice: a failed firing puts its
    tokens back, and a firing in flight at a save runs again after a
    restore. Guarding against that is the designer's.
  - None of it can be fully enforced; it is stated, and the engine relies
    on it.
- **A transition function may hand back a note beside its tokens** (Oleg,
  2026-12-01): what the firing meant, such as "a casualty at hub 2". It is
  carried on the firing's landing event and in the answer of `fire` and
  `step`, tied to the firing's and the net's ids, so a host, a viewer and
  a remote caller all see it. It is data, not control: nothing in a net or
  the engine reads it, and it is no part of the marking, so a save holds
  none. A transition function may still write to something its host owns,
  which is an effect on the world; the note is the form the library can
  show. Not taken: a journal place in every net.
- **No function of a net keeps state between firings** (Oleg,
  2026-12-01): not a transition function, a placement function, a guard, a
  filter or a timing function. What must be remembered is a token.
  Reasons: a save, a restore and a duplicate hold tokens and would lose or
  share anything hidden; hidden state is a dependency the drawing does not
  show; and two firings of one transition could not overlap. Rust enforces
  it through the function's type, Python states it. A transition function
  may still hold what is not the net's state, such as a connection or a
  cache.
- **A guard is a registered function**, named in the definition as a
  transition function is and shown by name on its transition. It gives the
  same answer for the same inputs: no clock, no outside state (a rule
  stated, not enforced). The guard is for conditions that relate tokens
  from several arcs, whose cost grows as the sizes of those places
  multiplied together; a condition on one arc's tokens is that arc's
  filter.
- **A filter, on an arc, is a function** (Oleg, 2026-12-01, changing his
  answer of the same day that it be declared data: no bespoke rules where
  the designer can supply a function, and arcs that narrow their places
  first leave less for guards and compose better). On an arc that takes or
  reads a number of tokens it is asked of one token and says yes or no;
  the engine takes the oldest that pass and tries others if the guard
  refuses. On an arc that takes or reads all it may instead be given all
  the tokens and return the subset to use. That second form is allowed
  only there: on an arc that takes one token it would let a newer token
  block an older one. A filter follows the guard's rule, the same answer
  for the same inputs.
- **The library ships standard filter functions that take their arguments
  from the definition**: equal, not equal, less than, at most, greater
  than, at least, over a key and a fixed value or a net parameter; `one_of`
  for a set of values; and `all_of`, which joins several filters or
  several guards (the last two added on 2026-12-02, so that a caller
  with no registered code can still say all that the declared clauses
  did; "any of" and "not" were not added, since nothing in use needs
  them); and `absent` and `present`, for a key that may be absent. A key
  may be absent only where its declaration says so, and a missing key is
  equal to nothing and has no order (Oleg, 2026-12-02): "not equal"
  accepts the token, every other comparison rejects it, and "same key"
  never pairs it. Not taken: a stand-in value, which shows as if it
  were real. Every
  runner has them, so a caller who sends a definition, a caller's query
  and a viewer need no registered code for the common cases, and the
  engine may recognise them and look tokens up directly, which changes no
  result. The standard "same key" guard across two inputs is what the
  engine pairs by. A filter's answer for each token may be shown on the
  token, so that "why is it not firing" can be read off.
- **The model gains inhibitor arcs and arc weights**, beside place
  capacity and minimum, so that conditions now written as whole-net guards
  become drawn. Nearly every guard in the examples is "place empty", "at
  least n tokens", "not full", "a token elsewhere has a value" or "a
  setting".

## Identity and order

- **A net gets its id where it is created and keeps it wherever it goes.**
  The id is the net's address; a path only describes where the net
  currently sits. Places and transitions are identified by name within
  their net. A token's id is unique within its net and never reused.
- **Order is per net.** Every event belongs to one net and carries that
  net's sequence number; between nets only cause before effect is
  promised; the log is per net; times are information, not order. A runner
  hosting several nets may deliver their events on one stream as a correct
  merge.
- **Every change to a net's places is an event in that net's own
  sequence**, whoever caused it. A change through a port is two events,
  one in each net, linked by the firing's id.

## Token types

- **Token types are the language's own types.** Local is the default and
  needs nothing. A type travels when the language can convert it exactly
  both ways (automatic in Python, a one-word opt-in in Rust); each place's
  description says which. Showing a token to a viewer is best effort and
  never fails. Anything that needs an exact conversion (inject, save,
  restore, another machine) is refused for a local type, known when the
  net is built. A travelling type's data form is described by a JSON
  Schema generated from the type. Large data travels as a small reference
  token.

## Ports and hosting

- **Hosting parts of a net on separate machines must stay possible**, and
  is not built in the library. Hosting is a separate, optional document
  laid over a definition.
- **A port may declare a direction: In, Out or I/O** (the default, and
  today's behaviour). A subnet can be hosted apart when all its ports are
  In or Out, the net around it only produces into In ports and consumes
  from Out ports, and the ports' token types travel. That is worked out at
  build and shown in the description.
- **No sockets**: an arc names a subnet's port directly. **No synchronous
  channels**: an outer transition function writes into an inner net's
  port, two firings linked as cause and effect, which also suits separate
  machines.

## Places

- **Capacity** is the most tokens a place may hold. A **minimum** follows:
  a transition may not withdraw below it.
- **Room is reserved at launch.** A transition is enabled only if each
  output place has room for what the firing may produce, counting room
  already reserved by firings in flight; the room is held until the firing
  lands or fails. This is the literature's capacity rule carried over to a
  firing with two moments. So landing never waits, no firing is reversed
  and no place goes over its capacity. A caller's inject into a full place
  is refused.
- **Every output arc has a count**: how many tokens one firing produces
  along it, the literature's arc weight, exact as on an input arc and
  drawn as the number (Oleg, 2026-12-12). Where the transition function
  decides the number the arc declares a range, also drawn. A launch
  reserves the count or the range's most; what is unused is given back at
  landing; a firing that produces a number the arc does not allow fails. A
  range with no most may not point at a place with a capacity (refused at
  build). An arc that declares nothing carries exactly 1, so a transition
  that answers along one of two arcs declares 0 to 1 on each. An output
  arc may take its number from a named input arc, which is what every list
  output in the nets does; its room is then reserved from what was taken.
- **A minimum limits withdrawing** (Oleg, 2026-12-12): a token leaves a
  place only if at least the minimum remain, whoever takes it. A place
  may start below its minimum and fill.
- **"All" on an arc takes every token that may leave and that its firing
  has room for** (Oleg, 2026-12-12): all above the place's minimum, and
  no more than the output arcs that follow it have room for.
- **A token is passed on only along an output arc that declares it**,
  naming the input arc (Oleg, 2026-12-12), so the drawing tells a token
  that keeps its identity from a new one.
- **A taken token keeps its room until its firing lands.** So a failed
  firing's tokens always fit back, and firing again retries with them. One
  rule: a capacity bounds a place's tokens in every outcome of the firings
  in flight, the tokens present, those coming and those out with a firing.
  A place can therefore refuse a token while it looks empty, which a viewer
  shows ("0 of 2 here, 2 out"); a net that wants a producer and a consumer
  to overlap adds one to the capacity. A firing that takes from a place and
  produces into it holds the larger of the two there, not the sum, since
  its outcomes exclude each other. Considered and not taken: a failed
  firing that keeps its tokens until a caller retries, puts back or
  discards, which changes every failure in every net.

- **A quantitative place holds a number in place of a bag of tokens.**
  The name is ours, in plain words. The literature has a name for each
  kind and none for both: holding a whole number it is the place of a
  place/transition net, a discrete place in a hybrid net, and holding a
  real number a continuous place. ("Quantitative Petri net" is used in
  systems biology for a net with rates, which this is not.) It has no
  token ids and no keys, and an arc moves an amount. Decided 2026-12-01:
  - The place declares whole or real. A real quantity must be finite and
    is tested by order only, never for equality.
  - Its lower limit is the place minimum, 0 unless declared, and may be
    below zero (an overdraft, a balance, a temperature); its upper limit
    is the capacity. A transition is enabled only if the quantity stays
    within both. The literature's nearest are lending Petri nets and
    differential Petri nets.
  - An arc carries a fixed number, the arc weight, or a named amount. A
    transition's named amounts are all given at launch by its one
    **amounts function**, which computes the binding for its amounts (the
    literature's arc expressions, and arc weights that depend on the
    marking). It is handed, for each place the transition's arcs touch,
    the amount, what is available and the room, and any tokens the
    transition takes; so "Sell" takes an order and `order.quantity` from
    "Stock". It is pure, as a guard is, and may answer that nothing can
    move, which leaves the transition not enabled. Standard ones cover
    the common cases, such as "as much as fits, up to a most".
  - The engine checks the answer against every limit and never adjusts
    it; an answer that breaks one leaves the transition not enabled.
    Capping one arc would break what the function relates: a reaction
    whose gas is split between a dissolved and an emitted place, more
    dissolving as the container fills, needs the two to add up.
  - How the functions of a transition relate: filters say which tokens
    an arc may use, and have no part on a quantitative place; the amounts
    function says how much moves; the guard, seeing both, says yes or no;
    the timing says when; the transition function does the work after
    launch and is handed what was taken and moved; the placement
    function, handed its result alone, says which token goes along which
    output arc and in what order. A transition that only moves amounts
    needs no transition function. One that brings a number in from
    outside (it reads a meter) may still decide an output's amount within
    the arc's declared most.
  - Decided on the way (Oleg): a limit never refers to a net parameter.
    A limit that changes is another quantitative place the transition
    reads, or a new definition. Not taken: a list of sources for an
    amount; a bound per arc with the engine taking the largest that fits,
    which cannot say that two amounts add up; and leaving the split to
    the transition function, which runs after room has been reserved.
  - A date and time is not a quantity: it is one value that changes, a
    place holding one token replaced by an arc out and an arc back.
  - Transitions fire as single events. Flows at a rate, the literature's
    continuous transitions, are a later addition (`FUTURE.md`).

## Timed transitions

Decided 2026-12-01 and built in both libraries and the viewer
(`TIMED_TRANSITIONS.md`); the rules of a net's clock, with what is decided
and what building settled, are in `clockrules.md`.

- **Time lives on the transition**, which declares how long it must have
  been enabled before it fires. Reasons: stochastic nets define their
  delays there, a quantitative place has no tokens to carry a time, and a
  cadence is read off the transition in a drawing. Not taken: a time on
  each token from which it may be used, the way of the coloured Petri net
  tools; its use, a time per token, can come later as a delay on an
  output arc.
- **Each net has one clock, real or simulated**, chosen when the net is
  created and not part of its definition, so one definition serves
  production, tests and simulation; the time is one of a net's inputs,
  and nothing inside a net moves it. A simulated clock starts at an
  instant the caller gives and has a rate: at 0 it stands still, at 1 it
  runs at the speed of real time. A caller may advance it to a given time
  or to the next time anything is due, and it never goes back (Oleg,
  2026-12-11; `clockrules.md`). Every instant a net tells is on
  its clock. A net and the nets inside it share one clock.
- **A net with something enabled, nothing firable and nothing in flight is
  waiting**, in plain words. It is not at a dead marking, so it is not
  quiescent and does not stop; a running net sleeps until the next time
  anything is due, which a viewer can show. `fire` on a transition that
  is enabled and not yet firable is refused, and the refusal says when it
  is due.
- **A delay counts only while its transition stays enabled.** It starts
  over when the transition stops being enabled and after each of its own
  firings (time Petri nets; "enabling memory"). Tokens stay in their
  places meanwhile, so a rival may take them, and a transition that stays
  enabled fires at a steady cadence. The limit accepted: the delay
  belongs to the transition and not to each token, so two alerts 30
  seconds apart do not each get their own countdown; that is the later
  delay on an output arc.
- **A transition's timing is a function**, registered and named in the
  definition as a filter is: handed the instant the transition became
  enabled, it answers the instant it is due. Standard ones take their
  arguments from the definition: `after` (a fixed delay), `every` (the
  next point on a fixed grid, so a cadence does not drift by the length
  of each firing) and `daily_at` (a time of day). It never reads the
  clock itself, so it follows the guard's rule; it may read the net's
  parameters, so a cadence can be changed on a running net; and
  `daily_at` is given its offset from UTC, never the machine's zone: the
  libraries carry no time zone data, and a named zone is a designer's
  function. Not taken: a field per kind of timing. A random delay is later a timing function that
  draws from the engine's seeded randomness.
- **A firing may have a deadline on the net's clock**, declared with the
  same timing functions and handed the instant of its launch, beside the
  real-time limit every firing has; the limit the net first finds passed
  ends the firing. One definition so runs to a deadline in production
  and in a test on a simulated clock.
- **A clock that stands still keeps ideal time; a clock that moves keeps
  real time.** Standing still, nothing is late: `advance` goes no
  further than the next due time, and a net's history depends on the net
  alone. Moving, a thing may be found late; it then happens once, tells
  both when it was due and when it happened, and its next wait starts
  from when it happened, so nothing piles up (Oleg, 2026-12-12).
- **A save keeps the instant each waiting transition became enabled**
  (to be built with saves, stage 8; until then a restored net starts
  every wait over),
  and the clock's reading if the clock is simulated. A save holds facts,
  and "enabled since 10:00" is one where "180 seconds left" is true only
  for a moment. On the real clock time has passed, so whatever came due
  while the net was saved or stopped is firable at once, and fires once,
  not once per missed cycle; on a simulated clock the net goes on exactly
  where it was. Not taken: starting every wait over, and keeping the
  time remaining.

## Names

Established Petri net terms are used wherever they exist, and no term of
ours may mean something else in the literature (the rule is in each
repository's `AGENTS.md`).

| Was | Becomes | Why |
|---|---|---|
| edge | arc (never a bare `Arc` type in Rust) | The literature's word, and its compounds: inhibitor arc, read arc, arc weight |
| read edge | read arc | Same thing |
| drain edge | reset arc | Same effect; ours also hands the tokens to the transition function |
| take-all edge | reset arc, at least 1 | The literature's ordinary arc and reset arc on one place |
| read-all and survey edges | survey arc | Needs no token present, so it is not a read arc |
| snapshot edge | read arc | The copy is how a language hands the token over |
| take-where, read-where edges | an arc or a read arc with a filter | A filter may sit on any input arc |
| mutate, mutate-where edges | removed | An arc out and an output arc back; a token at rest never changes |
| closed / open net | encapsulated / exposed net | "Open net" in the literature is a net with interface places |
| enabled (the switch) | switched on / off | "Enabled" is the literature's word for can-fire |
| fireable | enabled; firable for an enabled transition whose delay has passed and which no higher priority holds back | As above |
| distributed | landed | "Distributed" will be read as spread over machines |
| a token's `color` | `fill` | In coloured Petri nets a token's colour is its value |
| plan | binding | The literature's word |
| binding (Rust: a struct's fields tied to arcs) | wiring | "Binding" keeps the literature's sense alone |
| Python's `FunctionTransitionNode`, `ListPlaceNode`, `SubnetPlaceNode`, `ExecutableGraph` | `Transition`, `Place`, `SubnetPlace`, `Net` | The Petri net's words, shared with Rust, in place of the graph library's |
| fork | duplicate | A fork in the literature is a split into parallel branches |
| step (fire one transition) | fire | In the literature a step is a set of firings that happen together |
| the concurrent sweep (unnamed) | step | A maximal step: every firing that can start now |
| stepping rule: inner first, take turns, outer first | removed | One fair rotation; an arc filters on the `quiescent` key |
| stepping rule: passive | driven (the default is autonomous) | "Autonomous" is the literature's word for a net in a token firing on its own |
| path (where an inner net sits) | location | "Path" keeps the literature's meaning, a route along arcs; a location describes where a net sits now and is never its address |
| body | transition function (`TransitionFn` in Rust); a transition's optional second function is its placement function | Named as its peers, the guard and the placement function, are; a body is the code inside a function |

Kept: launched and in flight; value and type (the literature's colour and
colour set, to be said once; "colour" is never used without saying which
sense); nets as tokens (the literature's nets within nets); selector and
tie-break; quiescent; template, with **net instance** for a net built from
one ("a Cabin instance"), the words of the nets-within-nets literature,
chosen over module and module instance; **subnet**, **subnet place** and
**group**.

A subnet is used here as hierarchical nets use the word: a contained net
that supplies part of the net above it. A group is what theory calls the
subnet generated by a set of nodes: places and transitions of one net.
Our subnet place stands where coloured Petri nets have a substitution
transition: there the node that stands for the contained net is a
transition, here it is a place, and in both the boundary is made of
places, so tokens cross it. A place suits nets that live long and keep
their tokens, and transitions that are code. It is not the only way to
put one net in another: a net carried by a token is the second, and a net
called by a transition for the length of one firing, the literature's
invocation transition, is a third, wanted later (`FUTURE.md`).

## Open

- What each operation stage 8 builds takes and answers, field by field
  (`API_OPERATIONS.md`); `PROTOCOL.md` specifies the ones built.
