# The Petritype API model

The model both libraries share, each decision with its reason, in the
order they build on each other. Decisions are the owner's, of 2026-12-01 unless
dated. What both libraries have built is stated as numbered rules in
`rules/` and is not repeated here: this file keeps why, and what was not
taken. What is not built is marked **Planned**, and `API_BUILD_PLAN.md`
says when. Later additions are in `FUTURE.md`; a net's definition as data
is in `API_DEFINITION.md`, the operations and events in
`API_OPERATIONS.md`.

## What the API is

- **One language-neutral model** of concepts, operations and events, with
  three bindings: the wire, which implements all of it and is where Rust
  and Python are tested as interchangeable, and each library's own
  interface, which uses the same names and behaves the same in its
  language's idiom. Reason: callers (viewers, controllers, agents) sit
  outside the process, and a wire that papers over two different libraries
  is how the runners came to differ.
- **A clean breaking design is preferred to an additive patch**, with no
  aliases, the protocol's version moving with it.
- **Code is one way of writing a definition.** Each library derives the
  neutral description from the language's types and annotations; that
  description is what a runner reports and what it accepts from outside.
  Writing a first net in a language needs no extra declarations.

## Creating and changing a net (planned, stages 7 and 8)

- **A caller creates a net by sending its definition as data**: places,
  transitions, arcs, groups, ports. Each transition names functions a
  programmer registered in that runner. Sending code is ruled out (not
  interchangeable, and it runs a caller's code in the net's process).
  Loading a registered net by name stays as the first stage.
- **A net's structure is fixed once built and changed by replacement**: a
  whole new definition is built, checked and swapped in, tokens carried
  over by place name. In-place editing may come later as a shorthand with
  the same meaning. That needs stable names for places and transitions, a
  structure version that moves at each replacement, and carry-over rules
  written once.

## Firing

- **A firing has two moments and three phases: launched, in flight,
  landed** (or failed), the literature's start, in progress and end. Both
  libraries record both moments themselves, for every firing; the runners
  predict and merge nothing.
- **Every firing has an id**, carried by everything the firing causes. It
  is never used twice in a net, the count going on through a reset, so a
  late landing or an old log line cannot be matched to another firing.
  Not taken: a cancelled or dropped firing as a fourth outcome with its
  own event and count; it is a failed firing, so launched is always
  landed, failed and in flight together.
- **A transition may declare that its firings wait to be launched.** Its
  firing is then reserved when chosen, its tokens held from rivals (the
  reserved tokens of the literature's T-timed nets), and launched when a
  control, the program or a request asks, which may hand its function a
  value. Reason: a firing that waits for someone is declared and drawn in
  one transition, its tokens kept from rivals. While a firing is reserved,
  no limit runs and it holds nothing lower back. It is still outstanding
  work, so its net is not quiescent ("Nets inside nets"). It is not
  withdrawn on its own: a launch's value can make the function hand the
  tokens back along a drawn arc. A designer who wants the rest of a net to
  wait for the launch draws it, with a token both transitions need.
- **`fire` fires one transition; `step` launches a maximal step**, every
  firing that can start now, so the wire can advance a net concurrently.
  Both answer at launch. The literature's step is a set of firings that
  happen together, so one firing is not a step.
- **A place is a bag**: arrival order only makes the choice
  deterministic. The engine searches for the oldest binding whether or not
  there is a guard (the owner, 2026-12-03), in place of the greedy choice of
  2026-11-28, which could leave a transition waiting though a binding
  existed, where two filtered arcs share a place. The fixed choice makes
  runs repeat and leaves nothing waiting for ever behind newer tokens.
- **Auto-concurrency is always a number**, 1 unless declared. There is no
  "no limit" (the owner, 2026-12-06): a transition that takes no token could
  then start firings without end, and one that does would start a firing
  for every token; it can be added later without breaking a net.
- **Enabled is the transition's own conditions; firable adds its delay
  and priority**, the pair of the literature on time Petri nets. With no
  delay and no priorities the two are one. The literature on priorities
  has a third word, "has concession", for a transition whose own
  conditions hold; folding priority into firable spares it.
- **Readers share, takers are alone.** A taker passes over a token being
  read and takes the oldest free one (the owner, 2026-12-02), as a bag
  requires; a token being read is still in its place, so such a taker
  stays firable and launches when one is free, and one that must not be
  overtaken by readers is given a higher priority, which holds them back
  (the owner, 2026-12-05). A firable transition that waits for a token whose
  own net is firing holds that net still until it has been offered to the
  selector, so a net that never rests cannot keep its token for good
  (the owner, 2026-12-07). A reset arc waits while any token its filter accepts
  is being read, so that once it fires its place holds none of them, as
  the literature's reset arc means. Not taken: waiting for the oldest,
  which lets one long read of the front token stop every taker; and
  barring new readers from a token a taker waits for, which overrode the
  selector, made a concurrent run differ from one firing at a time, and
  had no clear meaning beside a guard.
- **An input arc declares three things**, in place of a list of kinds:
  what it does with tokens, how many, and which. Two stretches of the
  literature, said once: a reset arc given a least holds its transition
  back (it equals the literature's ordinary arc and reset arc on one
  place), and a survey arc is not a read arc, since it needs no token
  present.
- **No arc changes a token in place**, as in the literature. So a token at
  rest never changes: a place changes only at a launch or a landing, a
  transition function's work shows only when its firing lands, a failed
  firing leaves nothing behind, and a token's keys, worked out when it
  lands, stay true. The one exception is a token that carries a net, whose
  net runs. The costs accepted: a changed token is a new token with a new
  id, so a long-lived thing is identified by a key; and its place is one
  token short while the transition function runs, which an inhibitor arc or
  a survey from another transition sees.
- **A transition function is lent what it takes; the engine keeps it**
  (the owner, 2026-12-01). So taking and reading are one thing until landing,
  a failed firing always has its tokens to put back, a save in mid-flight
  has them to write, and a taken token keeps its room because it is still
  there. Passing on is said outright, and the engine moves the token it
  kept, so the token keeps its id (the owner, 2026-12-02) and, passed back to
  its place, its position (the owner, 2026-12-04). Python cannot prevent a
  change, so it copies a token unless its type is frozen; Rust cannot
  refuse a type that holds a lock or an atomic, so for those the rule is
  stated, as in Python. A token that carries a net is no exception (the owner,
  2026-12-04, where a transition function could fire the net and what a
  failed firing did to it stayed): its function's writes land with its
  firing, and the net fires on its own turn. Not taken: handing the token
  over and keeping a copy made at launch, a copy on every firing; and
  losing tokens whose type cannot be copied.
- **The read arc holds its token until the firing lands**, so what a
  firing read is still true when it lands. The snapshot is no longer a
  kind: its copy freed the token at once, so a firing could land on a
  value the net had since replaced. A value to be read without holding
  anything is a net parameter. A "not held" option can be added later
  without breaking a net. In Rust readers overlap, each holding a share of
  the token; no transition function of a net's own runs inside a launch,
  so the Rust runner is not silent for the length of such a call.
- **A priority holds lower transitions back**, the literature's meaning
  (the owner, 2026-12-01). So "apply changes before anything else" is one
  number, and "end the phase when nothing else can fire" is the lowest
  priority in the net, where the model's first meaning (a priority only
  ranks the enabled transitions for the selector) let a `step` launch
  both. A higher transition holds others back until its firings have
  landed: in the literature a firing is instant, so its effect is complete
  before anything lower is considered, and a firing that takes time must be
  treated the same, or "End phase" would launch while "Apply change" was
  still in flight. Its scope is one net; work in a net inside is waited for
  by reading that net's `quiescent` key (planned, stage 6). A priority is a
  number or a function, since it may need to change with the tokens or a
  setting.
- **The selector is handed only what can launch now**, by name, and the
  parameters it names: no places, no tokens. A net has one selector, its
  own (the owner, 2026-12-07): a selector for one call let a run disagree with
  its net's definition.

## Threads and the real-time limit

- **Every firing has a real-time limit, finite and never zero**, so that
  every firing ends in a known time and things can be proved of a net. Its
  name says which clock, since under a simulated clock a bare "time limit"
  reads as the net's time; the literature's "firing duration" is the time
  a firing takes in the model's time. Five minutes unless declared, the
  library's own; a game sets half a millisecond once on its net. Not
  taken: one minute, and no library default.
- **A firing out of time fails, and its tree launches nothing while the
  function it abandoned has not returned.** So runaway functions cannot
  pile up, and nothing fires beside one still acting outside the net.
  Neither language can safely stop a function on a thread (`FUTURE.md`). A
  transition function can end itself by asking its firing whether it was
  abandoned. Not taken: holding only the transition, to which the rule can
  be loosened later; and an ordinary failure, restarted at will.
- **A transition function runs on a thread of its own unless declared
  inline or async**, since only a function something else can watch is
  failed on time. An inline one's limit is checked when it returns. Not
  taken: no inline at all, and inline as the default.
- **Where no thread can be had, the launch is refused**, nothing taken
  (the owner, 2026-12-06), so a browser, which has no threads, fires only
  inline and async transition functions. Not taken: running the function
  inline instead, which keeps the time guarantee in one place and loses it
  in another.
- **A run launches a firing only when its function can start now** (the owner,
  2026-12-07). So no firing waits in a queue with its tokens taken and its
  limit counting, and what becomes firable at a landing is weighed against
  all that has not started. Not taken: a queue ordered by priority, which
  leaves tokens taken by firings that do nothing.
- **The thread limit** (the owner, 2026-12-20; never "capacity", which is a
  place's) is 16 on every machine unless the program states another
  (2026-12-15): with the system's number the same program launched two
  firings on a laptop and had the second refused in a container of one
  processor, and threads are not processors. It belongs to the whole tree
  of nets, kept by the outermost. A transition may count each call as a
  share of a thread (`per_thread`), for functions that mostly wait on the
  world outside. Not taken: a mark that takes a function out of the thread
  limit altogether, which leaves a case with no limit; and the word
  "weight", which here is an arc's.

## Runs and observers

- **A run goes by rounds and waits on events, never on a fixed time**
  (the owner, 2026-12-07): the order of events is to follow the net's logic
  and not time, and a net must be able to run as fast as the machine
  allows, as a game needs. `pace` only slows the rounds. Not taken for
  now: a round that waits for every firing it launched, which fixes the
  order whatever the functions' timing and lets one slow function hold the
  net.
- **A request that arrives while a net runs is judged at once** (the owner,
  2026-12-07): a press is how a player acts on a running game, and must
  not wait behind an unrelated firing. A `reset` or `load` is done at
  once, whatever is in flight, since a reset is most wanted when something
  is stuck.
- **An observer is called at every change**, since it is there to show
  every step a net takes; **one that fails never disturbs the net**, since
  a fault in drawing code must not bring down a game, and is logged and
  counted, since it must not go unseen either.
- **A net that nothing observes pays nothing for observation**: a game of
  many nets must be traceable in every movement of a token while it is
  built or shown, and must not pay for that when nobody looks.

## A transition's three functions

Agreed with the owner on 2026-12-19. A transition has three functions of the
designer's: the **binding function** (planned) decides what a firing
takes, seeing its input and output places; the **transition function**
does the work, after launch, handed what was taken; the **placement
function** says which output arc each result goes along, and in what
order they land. The first and the third are left undeclared in simple
cases. What a firing takes must be settled before it starts, and results
can be placed only after its function has run, so one function cannot do
both. The binding function is one function for token places and
quantitative places alike, in place of the amounts function first planned
for quantitative places. Names: binding is the literature's term for what
a firing takes; placement was chosen because allocation, routing,
distribution and output function each carry another sense in the
literature.

## Nets inside nets

Why a subnet is held by a place, and why groups, is in
`subnet-place-concept.md`.

- **Planned (stage 6): a place that holds nets declares one thing, that
  its nets are autonomous (the default) or driven**, in place of today's
  four stepping rules. An autonomous net fires on its own, the
  literature's word for a net inside a token that does so; a driven net
  fires only when the program fires it, and no transition function may
  (the owner, 2026-12-04). The four rules go: between nets only cause
  before effect is promised, a `step` has no turns, a net hosted elsewhere
  cannot be held to an order, and "inner first" let a net that never rests
  starve the net around it.
- **Planned: firing one at a time, nets take turns in one round per level**
  (the owner, 2026-12-30). Each net shares turns with the autonomous nets
  directly inside it, and a net inside that receives a turn uses its own
  round to pass the turn on. So a net's share of the turns around it does
  not shrink when more nets are put inside it. The order is fixed so that a
  run repeats; a net may not lean on it. Not taken: one flat round over
  every depth, in which each net inside a group takes turns from the nets
  outside the group. Turns in unequal shares are a later piece
  (`API_BUILD_PLAN.md`, "Weighted turns").
- **Planned: "finish the inner net first" is a condition on an arc, not an
  order.** Every place that holds nets gives each token a built-in key,
  `quiescent`. An arc filters on it like any key, so it holds in every way
  of firing, is drawn where it matters, shows on the wire and can be
  queried. A turn-based game: characters wait in a driven place, act in an
  autonomous place of capacity 1, and "End turn" takes only a quiescent
  one. A whole turn as one outer firing waits for invocation transitions
  (`FUTURE.md`).
- **Planned: quiescent means that no work is outstanding** (the owner,
  2026-12-30). In the net and in every net inside it, no transition is
  enabled and no firing is under way. A firing is under way while it is in
  flight, reserved or between tries, and while a function that it abandoned
  is still running. A timed transition that is not yet due is enabled, so
  its net is not quiescent. In a driven place an enabled transition does
  not count, since only the program fires it; a firing under way there
  does.
- **Quiescent does not mean finished** (the owner, 2026-12-30). A net that
  is stuck short of its goal is quiescent too. Successful completion is to
  be told separately, in a way that is still to be designed. Until then a
  designer can declare a key of their own that is worked out from the
  carried net.
- **Planned: a read arc may point at a subnet place itself** (the owner,
  2026-12-01, asked by a game whose turn waits for its map). For reading, a
  subnet place is a place that always holds exactly one net, with the same
  `quiescent` key, so "End phase" reads "Map" with a filter on it and the
  wait is drawn. Only reading: the net is never taken, since structure is
  fixed. Not taken: a separate declared condition on the transition.
- **A key may be worked out from the net a token carries** (the owner,
  2026-12-01): a soldier's stance, read from his net, lets "Set off" wait
  until none stands still. Not taken: any filter or guard reading a carried
  net directly, a dependency shown nowhere; and reading nothing inside, so
  that a net must report its state out through a port by hand. Planned: a
  net hosted elsewhere that works out its own keys and sends them.
- **A transition function reaches a carried net only at the places its
  arc's reach names** (the owner, 2026-12-12), exposed or encapsulated, a
  removal as a write, so the drawing shows every way a transition can reach
  a net. Why a reach states what it removes is in `reachrules.md`.
- **A net arriving in a place is refused when an arc there reaches a
  place of it with a capacity and declares no most** (the owner, 2026-12-12),
  so the fault shows when the first net of that kind arrives, and never as
  late as a rare firing's write. Always at build needs the place to say
  which templates its nets are built from (planned, stage 7).
- **A transition function changes no net of its tree but the nets its
  tokens carry, and reads none either** (the owner, 2026-12-08 and 2026-12-10):
  a net changes only inside the program's own calls, the order of events
  must not depend on timing, a read from a thread could see a change half
  made, and Rust cannot express such a read or write. A net the function
  built itself stays its own, since nothing of that net can reach the tree.

## What a net's own code may read

- **A guard and a priority read only the tokens their transition's own
  arcs offer, plus the net's parameters.** Reason: a guard that reads the
  whole net is a dependency the drawing does not show, and could reach
  into a net hosted elsewhere. Viewers, saving and the engine keep full
  read access. Nearly every whole-net guard in the examples was "place
  empty", "at least n tokens", "not full", "a token elsewhere has a value"
  or "a setting", which inhibitor arcs, arc weights, place limits and net
  parameters now say in the drawing.
- **Functions that decide are pure; a transition function acts, and only
  outside the net** (the owner, 2026-12-01). A transition function is where a
  net touches the world, so it is not pure, but towards the net it is: all
  it knows of the net arrives by its arcs, all it changes leaves by its
  arcs, and it runs once per firing. What follows:
  - a transition function that needs the time asks for its firing, which
    tells the instant of its launch on the net's clock, so it works under a
    simulated clock;
  - randomness is a token: a transition function takes the generator's
    state, draws, and returns the advanced state, so the same tokens give
    the same run;
  - an effect on the world can happen twice, since a failed firing puts its
    tokens back and a firing in flight at a save runs again after a
    restore; guarding against that is the designer's;
  - none of it can be fully enforced; it is stated, and the engine relies
    on it.
- **A transition function may hand back a note**, what the firing meant,
  such as "a casualty at hub 2", so a host, a viewer and a remote caller
  all see it. It is data, not control, and no part of the marking. It is
  set on the firing the function asks for (the owner, 2026-12-11), so what a
  function returns does not change. Not taken: a journal place in every
  net; a wrapper round what a transition function returns.
- **No function of a net keeps state between firings**: a save, a restore
  and a duplicate hold tokens and would lose or share anything hidden;
  hidden state is a dependency the drawing does not show; and two firings
  of one transition could not overlap. Rust enforces it through the
  function's type, Python states it. A transition function may still hold
  what is not the net's state, such as a connection or a cache. Not taken:
  allowing it where auto-concurrency is 1.
- **A filter is a function** (the owner, 2026-12-01, changing his answer of the
  same day that it be declared data): no bespoke rules where the designer
  can supply a function, and arcs that narrow their places first leave
  less for guards and compose better. The form handed all the tokens is
  allowed only on an arc of all: on an arc of one token it would let a
  newer token block an older one. A guard is for conditions that relate
  tokens from several arcs, whose cost grows as the sizes of those places
  multiplied together; a condition on one arc's tokens is that arc's filter.
- **Standard filters take their arguments from the definition**, so a
  caller with no registered code, a query and a viewer can say the common
  conditions, and the engine may look tokens up directly. `all_of` was
  added on 2026-12-02 so that a caller with no registered code can still
  say all the declared clauses did; "any of" and "not" were not, since
  nothing in use needs them. A missing key equals nothing and has no order
  (the owner, 2026-12-02). Not taken: a stand-in value, which shows as if it
  were real.

## Identity and order (planned, stages 6 and 8)

- **A net gets its id where it is created and keeps it wherever it goes.**
  The id is the net's address; a path only describes where the net
  currently sits.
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
  both ways (automatic in Python, a one-word opt-in in Rust). Showing a
  token to a viewer is best effort and never fails. Anything that needs an
  exact conversion (inject, save, restore, another machine) is refused for
  a local type. Large data travels as a small reference token. Planned
  (stage 7): each place's description says whether its type travels, with
  a JSON Schema generated from the type.

## Ports and hosting

- **Hosting parts of a net on separate machines must stay possible**, and
  is not built in the library. Hosting is a separate, optional document
  laid over a definition.
- **Planned (stage 6): a port may declare a direction, In, Out or I/O**
  (the default, and today's behaviour). A subnet can be hosted apart when
  all its ports are In or Out, the net around it only produces into In
  ports and consumes from Out ports, and the ports' token types travel.
- **No sockets**: an arc names a subnet's port directly. **No synchronous
  channels**: an outer transition function writes into an inner net's
  port, two firings linked as cause and effect, which also suits separate
  machines.

## Places

- **Room is reserved at a firing's first moment and held until it ends**,
  the literature's capacity rule carried over to a firing with two
  moments: landing never waits, no firing is reversed, and no place goes
  over its capacity. A taken token keeps its room, so a failed firing's
  tokens always fit back. So a place can refuse a token while it looks
  empty, which a drawing shows (`2 out`); a net that wants a producer and a consumer
  to overlap adds one to the capacity. Not taken: a failed firing that
  keeps its tokens until a caller retries, puts back or discards, which
  changes every failure in every net.
- **A minimum is a limit on withdrawing, not a promise of what the place
  holds** (the owner, 2026-12-12): a place may start below it and fill.
- **"All" takes every token that may leave and that its firing has room
  for** (the owner, 2026-12-12), so a take-all that feeds a place with a
  capacity fills it and does not jam as its input grows.
- **Every output arc has a count**, the literature's arc weight, exact as
  on an input arc and drawn (the owner, 2026-12-12), or a range where the
  transition function decides, so that a launch can reserve room. An output
  arc may take its number from a named input arc, which is what every list
  output in the nets did. This replaced the model's first "a most, not a
  weight".
- **A token is passed on only along an output arc that declares it**,
  naming the input arc (the owner, 2026-12-12), so the drawing tells a token
  that keeps its identity from a new one, as the code does.
- **A limit is a whole number fixed in the definition, never a net
  parameter.** A limit that changes is another quantitative place the
  transition reads, or a new definition.
- **A net without limits pays nothing**: the engine looks at the output
  side only for places that declare a capacity.

## Quantitative places (planned, stage 5)

- **A quantitative place holds a number in place of a bag of tokens.** The
  name is ours, in plain words. The literature has a name for each kind and
  none for both: holding a whole number it is the place of a
  place/transition net, a discrete place in a hybrid net, and holding a
  real number a continuous place. ("Quantitative Petri net" is used in
  systems biology for a net with rates, which this is not.) It has no
  token ids and no keys, and an arc moves an amount. Decided 2026-12-01:
  - The place declares whole or real. A real quantity must be finite and
    is tested by order only, never for equality. Exact counts and money
    belong in a place of whole numbers; one of real numbers is exact only
    to rounding.
  - Its lower limit is the place minimum, 0 unless declared, and may be
    below zero (an overdraft, a balance, a temperature); its upper limit
    is the capacity. A transition is enabled only if the quantity stays
    within both. The literature's nearest are lending Petri nets and
    differential Petri nets.
  - An arc carries a fixed number, the arc weight, or a named amount,
    which the transition's binding function gives at launch (the
    literature's arc expressions, and arc weights that depend on the
    marking). It is handed, for each place the transition's arcs touch,
    the amount, what is available and the room, and any tokens the
    transition takes; so "Sell" takes an order and `order.quantity` from
    "Stock". It is pure, as a guard is, and may answer that nothing can
    move, which leaves the transition not enabled. Standard ones cover the
    common cases, such as "as much as fits, up to a most". What it is
    handed of a level is the level as the transition's own fixed amounts
    leave it, as a survey sees it (the owner, 2026-12-19): handed the raw level,
    its natural answer of everything available gave a transition that
    quietly never became enabled.
  - The engine checks the answer against every limit and never adjusts it;
    an answer that breaks one leaves the transition not enabled. Capping
    one arc would break what the function relates: a reaction whose gas is
    split between a dissolved and an emitted place, more dissolving as the
    container fills, needs the two to add up. The one exception (the owner,
    2026-12-18): a landing that rounding alone carries past a limit lands
    at the limit, so a place of real numbers always keeps its limits.
  - How the functions of a transition relate: filters say which tokens an
    arc may use, and have no part on a quantitative place; the binding
    function says how much moves; the guard, seeing both, says yes or no;
    the timing says when; the transition function does the work after
    launch and is handed what was taken and moved; the placement function,
    handed its result alone, says which token goes along which output arc.
    A transition that only moves amounts needs no transition function. One
    that brings a number in from outside (it reads a meter) may still
    decide an output's amount within the arc's declared most.
  - Not taken: a list of sources for an amount; a bound per arc with the
    engine taking the largest that fits, which cannot say that two amounts
    add up; and leaving the split to the transition function, which runs
    after room has been reserved.
  - A date and time is not a quantity: it is one value that changes, a
    place holding one token replaced by an arc out and an arc back.
  - Transitions fire as single events. Flows at a rate, the literature's
    continuous transitions, are a later addition (`FUTURE.md`).

## Timed transitions

Decided with the owner on 2026-12-11 and 2026-12-12. His two requirements: the
rules account for things in the real world not happening on time, and
what is due must still happen, with the way the clock is counted never
deciding whether it does.

- **Time lives on the transition.** Reasons: stochastic nets define their
  delays there, a quantitative place has no tokens to carry a time, and a
  cadence is read off the transition in a drawing. Not taken: a time on
  each token from which it may be used, the way of the coloured Petri net
  tools; its use, a time per token, can come later as a delay on an
  output arc.
- **Each net has one clock, real or simulated, chosen when the net is
  created and not part of its definition**, so one definition serves
  production, tests and simulation; the time is one of a net's inputs, and
  nothing inside a net moves it. Every instant a net tells is on its clock
  (2026-12-11), so a simulated run reads as one story, the same test gives
  the same record, and order comes from the net's logic: on a clock that
  stands still many firings share an instant, so firing ids order them.
  Real time bounds a firing through the real-time limit and measures how
  long its function ran, and does nothing else.
- **A delay counts only while its transition stays enabled**, starting
  over after each of its firings (time Petri nets' "enabling memory").
  Tokens stay in their places meanwhile, so a rival may take them. The
  limit accepted: two alerts 30 seconds apart do not each get their own
  countdown; that is the later delay on an output arc.
- **A timing is a function** handed the instant its start, answering the
  instant it is due, and never reading the clock, so it follows the
  guard's rule. `every` keeps a fixed grid so a cadence does not drift by
  the length of each firing. `daily_at` is given its offset from UTC: the
  libraries carry no time zone data, and a named zone is a designer's
  function. Not taken: a field per kind of timing. A random delay is later
  a timing function that draws from the engine's seeded randomness.
- **A firing may have a deadline on the net's clock**, beside its
  real-time limit, so one definition runs to a deadline in production and
  in a test. The limit the net first finds passed ends the firing, the
  real-time limit where one look finds both: knowing which was reached
  first would mean noting every firing each time a clock is moved, which a
  net moved every frame cannot afford.
- **A clock that stands still keeps ideal time; a clock that moves keeps
  real time** (2026-12-12). Standing still, nothing is late and a net's
  history depends on the net alone. Moving, a thing may be late: the
  machine is busy, or the net was stopped. Being late can change what
  follows, and no rule can prevent that without knowing the future, so a
  net whose outcome must not depend on it settles its races with
  priorities or inhibitor arcs, and is proved on a clock that stands
  still. A late thing is known by comparing, with no second, ideal clock
  kept; it fires once, tells both instants, and its next wait starts from
  when it happened, so a cadence is back on its grid and times missed are
  not made up; a net that must make up missed work does so in its own
  logic. Not taken: starting the next wait from the ideal instant, which
  makes up every time missed in a burst.
- **A net at rest takes nothing**: a net waiting on a clock that stands
  still takes no timer, no thread and no polling, however long the instant
  is in coming.
- **The clock counts whole milliseconds**, as the wire writes instants, a
  time between two taken as the later so nothing is early, and keeps no
  instant after the end of the year 9999, since an instant on the wire has
  a year of four digits.
- Not taken: a tick at every event, which makes time an effect of a net's
  activity where the model has it as an input; a simulated clock that only
  runs at a rate, which makes a test sleep; a run that always jumps a clock
  that stands still, which never returns for a cadence; and firing instants
  on the wall clock, which puts two kinds of time in one record.
- **Planned (stage 8): a save keeps the instant each waiting transition
  became enabled, and a simulated clock's reading.** A save holds facts,
  and "enabled since 10:00" is one where "180 seconds left" is true only
  for a moment. On the real clock whatever came due while the net was
  saved or stopped is firable at once, and fires once; on a simulated clock
  the net goes on exactly where it was. Not taken: starting every wait
  over, which is what a restored net does until then, and keeping the time
  remaining.

## Names

Established Petri net terms are used wherever they exist, and no term of
ours may mean something else in the literature. The words in use, and the
Rust conventions, are in `NAMING_CONVENTIONS.md`.

| Was | Becomes | Why |
|---|---|---|
| edge | arc (never a bare `Arc` type in Rust) | The literature's word, and its compounds: inhibitor arc, read arc, arc weight |
| drain edge | reset arc | Same effect; ours also hands the tokens to the transition function |
| take-all edge | reset arc, at least 1 | The literature's ordinary arc and reset arc on one place |
| read-all and survey edges | survey arc | Needs no token present, so it is not a read arc |
| snapshot edge | read arc | The copy is how a language hands the token over |
| take-where, read-where edges | an arc or a read arc with a filter | A filter may sit on any input arc |
| mutate, mutate-where edges | removed | An arc out and an output arc back; a token at rest never changes |
| closed / open net | encapsulated / exposed net | "Open net" in the literature is a net with interface places |
| enabled (the switch) | switched on / off | "Enabled" is the literature's word for can-fire |
| fireable | enabled; firable once its delay has passed and no higher priority holds it back | As above |
| distributed | landed | "Distributed" will be read as spread over machines |
| a token's `color` | `fill` | In coloured Petri nets a token's colour is its value |
| plan | binding | The literature's word |
| binding (Rust: a struct's fields tied to arcs) | wiring | "Binding" keeps the literature's sense alone |
| Python's `FunctionTransitionNode`, `ListPlaceNode`, `SubnetPlaceNode`, `ExecutableGraph` | `Transition`, `Place`, `SubnetPlace`, `Net` | The Petri net's words, shared with Rust, in place of the graph library's |
| fork | duplicate | A fork in the literature is a split into parallel branches |
| step (fire one transition) | fire | In the literature a step is a set of firings that happen together |
| the concurrent sweep | step | A maximal step: every firing that can start now |
| body | transition function | Named as its peers are; a body is the code inside a function |
| capacity, of threads | thread limit | Capacity is a place's, as in the literature |
| amounts function (planned) | binding function (planned) | Binding is the literature's term for what a firing takes |
| stepping rule: inner first, take turns, outer first (planned, stage 6) | removed | One round per level; an arc filters on the `quiescent` key |
| stepping rule: passive (planned, stage 6) | driven (the default is autonomous) | "Autonomous" is the literature's word for a net in a token firing on its own |
| path, where an inner net sits (planned, stage 6) | location | "Path" keeps the literature's meaning, a route along arcs; a location describes where a net sits now and is never its address |

Kept: launched and in flight; value and type (the literature's colour and
colour set, to be said once; "colour" is never used without saying which
sense); nets as tokens (the literature's nets within nets); selector and
tie-break; quiescent; template, with **net instance** for a net built from
one ("a Cabin instance"), the words of the nets-within-nets literature,
chosen over module and module instance; **subnet**, **subnet place** and
**group**.

## Open

- Three questions from timed transitions, each built as its first reading
  meanwhile (2026-12-12): whether due order stays strict when the
  earliest due transition cannot launch, so that it holds up every later
  one of its priority, or holds only among those that can launch now, as
  for takers and readers; whether a parameter set from outside that moves
  a due instant before the reading of a clock that stands still tells the
  firing as late (built), refuses the change, or clamps the due instant;
  and the reworded rule that the limit the net first finds passed ends a
  firing.
- What each operation stage 8 builds takes and answers, field by field
  (`API_OPERATIONS.md`); `PROTOCOL.md` specifies the ones built.
