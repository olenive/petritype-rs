# The Petritype API model: decisions so far

Oleg's decisions of 2026-12-01, in the order they build on each other, each
with its reason. Nothing here is built yet. Open questions are at the end.
Later additions he wants are in `FUTURE.md`.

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
- **Auto-concurrency** is declared per transition: the most of its firings
  that may be in flight at once. 1 by default, n, or no limit. It is part
  of the definition and is drawn. Above 1, no order is promised between
  firings of the transition. A transition whose body is lent a token in
  place stays at 1.
- **Enabled** means the transition can fire now: switched on, its arcs
  satisfied, its guard passing, and fewer firings in flight than its
  auto-concurrency. The **enabling degree** is how many more it could
  start. The manual switch is **switched on / switched off**.
- **Readers share, takers are alone.** Any number of firings may read one
  token at once; a firing that takes or changes a token needs it alone; a
  waiting taker is not overtaken indefinitely by new readers.
- **Conflict** is the situation where firing one enabled transition
  disables another. A net resolves it with its selector and tie-break.
- **A dead marking** is one in which no transition is enabled. A running
  net is **quiescent** at a dead marking with nothing in flight, at every
  depth.

## What a net's own code may read

- **A guard and a priority read only the tokens their transition's own
  arcs offer, plus the net's parameters.** A selector reads no places: it
  is handed the transitions that can fire and their priorities. Reason: a
  guard that reads the whole net is a dependency the drawing does not
  show, and could reach into a net hosted elsewhere. Viewers, saving and
  the engine keep full read access.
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

## Names

Established Petri net terms are used wherever they exist, and no term of
ours may mean something else in the literature (the rule is in each
repository's `AGENTS.md`).

| Was | Becomes | Why |
|---|---|---|
| edge | arc (never a bare `Arc` type in Rust) | The literature's word, and its compounds: inhibitor arc, read arc, arc weight |
| read edge | read arc | Same thing |
| drain edge | reset arc | Same effect; ours also hands the tokens to the body |
| closed / open net | encapsulated / exposed net | "Open net" in the literature is a net with interface places |
| enabled (the switch) | switched on / off | "Enabled" is the literature's word for can-fire |
| fireable | enabled | As above |
| distributed | landed | "Distributed" will be read as spread over machines |
| a token's `color` | `fill` | In coloured Petri nets a token's colour is its value |
| plan | binding | The literature's word |

Kept: launched and in flight; value and type (the literature's colour and
colour set, to be said once; "colour" is never used without saying which
sense); nets as tokens (the literature's nets within nets); selector and
tie-break; quiescent; template.

## Open

- **Template and net instance**, or module and module instance, for a net
  built from a template.
- Further clashes the review reported, not yet verified: subnet (and
  group), path, fork, step.
- Whether a guard only tests the binding its arcs chose, or the engine
  looks for a binding that passes. An arc keyed to another input already
  looks for a matching pair.
- A firing that lands at a full place: reserve room at launch, or wait.
- Whether the model needs both a snapshot and a read arc; read-all and
  take-all have no literature name.
- May two bodies read one token at once in Rust, which runs a lending body
  inside one call.
- The definition format itself, including an identity for arcs, and
  whether it should map cleanly to the standard exchange format (PNML).
- How the three counts appear: launched, landed, failed.
