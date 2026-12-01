# The Petritype API model: decisions so far

Oleg's decisions of 2026-12-01, in the order they build on each other, each
with its reason. Nothing here is built yet. Open questions are at the end.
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
  transitions, arcs, groups, ports. Each transition names a body a
  programmer registered in that runner; guards, priorities and selectors
  are registered by name too. Sending code is ruled out (not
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
  landed** (or failed). The literature's start, in progress, end. Both
  libraries record both moments themselves, for every firing; the runners
  predict and merge nothing. A net's version moves once at each moment.
- **Every firing has an id**, given when its tokens are taken, counted per
  net, opaque to callers, and carried by everything the firing causes: its
  launch, its landing or failure, tokens it changes, its log entry, the
  answer to the step that caused it. A produced token is a new token,
  linked to what was consumed by the firing's id.
- **A binding** is the choice of tokens for one firing (the code's "plan").
- **`fire` fires one transition**: the one named, or the selector's choice
  when none is named (today's `step` and fire-by-name, merged). **`step`
  launches a maximal step**: every firing that can start now, within each
  transition's auto-concurrency, conflicts settled by the selector. So the
  wire can advance a net concurrently, which it cannot today. What each
  answers, and when, is for the design of the operations.
- **A place is a multiset** (a bag): the order of its tokens has no say in
  whether a transition can fire. The libraries keep arrival order only to
  choose deterministically.
- **A transition is enabled if some binding satisfies its arcs and its
  guard**, the literature's rule. No token blocks a transition by being
  present unless an inhibitor arc or a limit says so. When several
  bindings would do, the engine takes the one with the oldest tokens, arcs
  in declaration order: a fixed choice, so that runs repeat and nothing
  waits forever behind newer tokens. Without a guard this is the greedy
  choice decided on 2026-11-28.
- **Auto-concurrency** is declared per transition: the most of its firings
  that may be in flight at once. 1 by default, n, or no limit. It is part
  of the definition and is drawn. Above 1, no order is promised between
  firings of the transition.
- **Enabled** means the transition can fire now: switched on, its arcs
  satisfied, its guard passing, and fewer firings in flight than its
  auto-concurrency. The **enabling degree** is how many more it could
  start. The manual switch is **switched on / switched off**.
- **Readers share, takers are alone.** Any number of firings may read one
  token at once; a firing that takes a token needs it alone; a waiting
  taker is not overtaken indefinitely by new readers.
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
  landing, a body's work shows only when it lands, a failed body leaves
  nothing behind, and a token's keys, worked out when it lands, stay true.
  The one exception is a token that carries a net, whose net runs. The
  costs accepted: a changed token is a new token with a new id, so a
  long-lived thing is identified by a key; and its place is one token
  short while the body runs, which an inhibitor arc or a survey from
  another transition sees (a capacity does not).
- **One kind of arc leaves a token and looks at it: the read arc.** The
  token is held, shared, until the firing lands, so what a firing read is
  still true when it lands. Whether the body gets the token on loan or a
  copy of it is how each language hands it over, and is drawn the same.
  The snapshot is no longer a kind: its copy freed the token at once, so a
  firing could land on a value the net had since replaced. A value to be
  read without holding anything is a net parameter. A "not held" option
  can be added later without breaking a net.
- **Readers overlap in both libraries.** Two firings that read one token
  may be in flight at once, and the rest of the net carries on. In Rust a
  place that is read keeps each token behind a shared pointer, a reading
  body holds a share while in flight, and a taker waits until the shares
  are back; a read token's type must be safe to share between threads,
  checked at build. With no arc changing a token in place, Rust then has
  no body that runs inside one call, so the runner is never silent for the
  length of a body. To design with care: a token that carries a net, whose
  net must not run while a reader holds it.
- **Conflict** is the situation where firing one enabled transition
  disables another. A net resolves it with its selector and tie-break.
- **A dead marking** is one in which no transition is enabled. A running
  net is **quiescent** at a dead marking with nothing in flight, at every
  depth.

## Nets inside nets

- **A place that holds nets declares one thing: its nets are autonomous
  (the default) or driven.** An autonomous net fires on its own, the
  literature's word for a net inside a token that does so; a driven net
  fires only when a body or a caller fires it. The four stepping rules
  go: between nets only cause before effect is promised, a `step` has no
  turns, a net hosted elsewhere cannot be held to an order, and "inner
  first" let a net that never rests starve the net around it.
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
  one. The other way, for a turn with no outside input: a body fires the
  net it took until a dead marking, the whole turn one outer firing (later
  the invocation transition). This key is how the one exception to "a
  token at rest never changes" shows.

## What a net's own code may read

- **A guard and a priority read only the tokens their transition's own
  arcs offer, plus the net's parameters.** A selector reads no places: it
  is handed the transitions that can fire and their priorities. Reason: a
  guard that reads the whole net is a dependency the drawing does not
  show, and could reach into a net hosted elsewhere. Viewers, saving and
  the engine keep full read access.
- **A guard is a registered function**, named in the definition as a body
  is and shown by name on its transition. It gives the same answer for the
  same inputs: no clock, no outside state (a rule stated, not enforced).
  The guard is for conditions that relate tokens from several arcs, whose
  cost grows as the sizes of those places multiplied together; a condition
  on one arc's tokens is that arc's filter.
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
  than, at least, over a key and a fixed value or a net parameter. Every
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
  channels**: an outer body writes into an inner net's port, two firings
  linked as cause and effect, which also suits separate machines.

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
- **Every output arc has a most**: the most tokens one firing may produce
  along it, 1 unless declared. That is what a launch reserves; what is
  unused is given back at landing; a body that produces more fails the
  firing. An arc that produces a batch of any size may declare its most
  ("at most 12"), which is drawn, and without one it may not point at a
  place with a capacity (refused at build). This is not the literature's
  arc weight, which is an exact count, and is not called one.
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
  - An arc says where its amount comes from: a fixed number (the arc
    weight), a net parameter, a key of another input's token, or all of
    it; an output's amount may also be decided by the body up to the arc's
    most. An input's amount is always known at launch. So ordinary and
    quantitative places work in one net: "Sell" takes an order and takes
    `order.quantity` from "Stock".
  - A date and time is not a quantity: it is one value that changes, a
    place holding one token replaced by an arc out and an arc back.
  - Transitions fire as single events. Flows at a rate, the literature's
    continuous transitions, wait for timed transitions (`FUTURE.md`).

## Names

Established Petri net terms are used wherever they exist, and no term of
ours may mean something else in the literature (the rule is in each
repository's `AGENTS.md`).

| Was | Becomes | Why |
|---|---|---|
| edge | arc (never a bare `Arc` type in Rust) | The literature's word, and its compounds: inhibitor arc, read arc, arc weight |
| read edge | read arc | Same thing |
| drain edge | reset arc | Same effect; ours also hands the tokens to the body |
| take-all edge | reset arc, at least 1 | The literature's ordinary arc and reset arc on one place |
| read-all and survey edges | survey arc | Needs no token present, so it is not a read arc |
| snapshot edge | read arc | The copy is how a language hands the token over |
| take-where, read-where edges | an arc or a read arc with a filter | A filter may sit on any input arc |
| mutate, mutate-where edges | removed | An arc out and an output arc back; a token at rest never changes |
| closed / open net | encapsulated / exposed net | "Open net" in the literature is a net with interface places |
| enabled (the switch) | switched on / off | "Enabled" is the literature's word for can-fire |
| fireable | enabled | As above |
| distributed | landed | "Distributed" will be read as spread over machines |
| a token's `color` | `fill` | In coloured Petri nets a token's colour is its value |
| plan | binding | The literature's word |
| fork | duplicate | A fork in the literature is a split into parallel branches |
| step (fire one transition) | fire | In the literature a step is a set of firings that happen together |
| the concurrent sweep (unnamed) | step | A maximal step: every firing that can start now |
| stepping rule: inner first, take turns, outer first | removed | One fair rotation; an arc filters on the `quiescent` key |
| stepping rule: passive | driven (the default is autonomous) | "Autonomous" is the literature's word for a net in a token firing on its own |
| path (where an inner net sits) | location | "Path" keeps the literature's meaning, a route along arcs; a location describes where a net sits now and is never its address |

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

- The full specification: what each operation takes and answers field by
  field, and the shared list of refusals (`API_OPERATIONS.md`).
- Timed transitions, held as their own topic (`FUTURE.md`).
