# Building the API model: the plan

Agreed with Oleg on 2026-12-01. What is to be built is in `API_MODEL.md`,
`API_DEFINITION.md` and `API_OPERATIONS.md`. This file says in what order,
and what the people who depend on the libraries are told. The decisions,
**P1** to **P11**, are listed at the end and all made. Two reviews by
another agent were checked against the code and the documents; their
corrections are written in, and the details they asked for are listed
under "For each stage's specification".

## How the work is done

- **One breaking release of all three repositories**, as decided: no
  aliases, and the protocol moves to version 3. It is built on a branch of
  the same name in each repository, and each `main` stays releasable until
  the branches land together (**P1**).
- **Specify first, then build Python and Rust at the same time** (**P2**).
  A stage's part of the specification is written before any code, with
  Oleg's word on whatever is a decision. One Python agent and one Rust
  agent then build from it together, so that what Rust cannot do shows
  while Python can still move; the viewer's agent follows the Rust one.
  Python records the transcripts and Rust replays them, and where the two
  differ the specification says which is right.
- **Three proofs in Rust come before stage 2**, since they test whether
  the design holds: read tokens shared between threads; a read token that
  carries a net; and a taken token lent to its body while the engine
  keeps it (P7). The third must show a token that carries a net moved
  from one place to another with its net's id kept, and put back when
  the body fails or panics, trying both a token that owns its net and one
  that holds a handle to a net the engine owns; the choice between those
  two is made on what the proof finds.
- **A stage is done when Python and Rust pass every gate on the
  branches** and the viewer compiles with its in-process tests passing
  (**P6**). The viewer's client for the wire moves once, at Operations,
  and its full gates run from there. Transcripts stay the parity check
  throughout, re-recorded only where a stage touches them. `PROTOCOL.md`
  is rewritten once, as protocol 3, at Operations; until then each stage
  writes its part of the wire, in its final shape, in `API_OPERATIONS.md`.
- **Work is split within one language only where the files are separate**
  (the Rust core and its sibling crates, the Python engine and the
  notebooks), and no wider than one checker can check.
- **Refusals are named as they appear.** The shared list is opened in
  stage 1 and each stage adds its own, so no stage invents an error that a
  later one renames.
- **All six Rust crates move in the stage that touches them**, not at the
  end: `just check` tests the whole workspace.
- **Building is handed to subagents** with a brief that names the
  repositories they may read; each result is checked before the next
  stage starts.
- **Nothing is merged, pushed, tagged or published without Oleg's word.**

## The stages

| Stage | What | Why here |
|---|---|---|
| 1. Names | The renames that last, mechanically, in the three repositories and the protocol text. No change of behaviour. Drain and path wait for stages 2 and 6, which replace what they name | Every later stage is then written in the final words |
| 2. Arcs | Input arcs by what they declare; every arc named; filters as functions with the standard set; no mutate and no snapshot; a place as a bag with the oldest binding that satisfies arcs and guard; inhibitor arcs and arc weights; keys that are numbers with a fraction; the standard "same key" guard; a waiting taker not overtaken by new readers; readers overlap in Rust | Rust cannot give every firing two moments while a body is lent a token inside the net |
| 3. Firing | Two moments recorded by both libraries for every firing; firing ids; the three counts; `fire` and `step`; enabled, enabling degree, switched on and off; auto-concurrency | Needs stage 2 in Rust |
| Timed transitions (unnumbered, to spare the references below) | A transition's timing function with the standard `after`, `every` and `daily_at`; enabled and firable; a net that is waiting; the clock, real or simulated, and `advance`; what a save keeps | After stage 3, on which it rests. Oleg's monitors and the parcel example cannot move without it |
| 4. Places | Capacity, minimum, room reserved at launch and kept until landing, an output arc's most | Needs firing ids and two moments |
| 5. Quantitative places | Places that hold a whole or real number in place of a bag of tokens; arcs that move an amount or read it without taking (read, inhibitor and survey arcs, which rates will need later, `FUTURE.md`); the amounts function. With them (Oleg): an example net in both libraries, a reaction whose gas dissolves or escapes according to the room left, written to teach how such a transition works; the viewer drawing a quantitative place as a level that fills; and the user documentation of quantitative places saying plainly that the amounts function holds the logic and only calculates, that the engine does the moving, and that a body is only for something extra | Rests on stages 2 to 4; Definitions and Operations are then written once with these places in them |
| 6. Nets inside nets | A net's id as its address; events and order per net; autonomous and driven; the one rotation; the `quiescent` key; port directions; encapsulated and exposed | Needs stages 2 to 4 |
| 7. Definitions | A definition derived from code, reported, and accepted as data; registered names; templates and net instances; the initial marking; whether a type travels, and its schema; the drawing document | Needs the final shape of arcs and places |
| 8. Operations | Protocol 3 in full: `create`, `replace`, `discard`, `list`; `fire` and `step` with `wait`; `subscribe`; `inject` and `remove`; `save`, `restore`, `duplicate`; the shared refusals | Needs everything before it |
| 9. Release | The viewer brought fully into line, examples and notebooks rewritten, the documents shrunk to what the code does not say, the notes below sent, then the release | Last |

**P3** is this order, decided.

## For each stage's specification

Details the second review asked for. Each is settled when its stage is
specified, with Oleg's word where it is a decision.

- **Arcs.** What a body does to pass a taken token on unchanged, in each
  language. A Python token whose type allows changes and cannot be
  copied: the launch fails and the tokens stay.
- **Firing.** A priority given by a function is asked of the binding the
  engine would use, the oldest.
- **Timed transitions.** One firing each time a transition comes due,
  whatever its auto-concurrency, since the delay starts over. The grid of
  `every`: anchored at the Unix epoch unless an anchor is given, and due
  strictly after the instant of enabling. `firable` is sent when a
  running net's clock reaches the time or `advance` passes it, never by a
  timer on a stopped net. A changed parameter works the due time out
  again from the instant of enabling. `advance` to the next due time
  looks across the net and the nets inside it. `get_state` reports
  firable, the due time, waiting and the clock.
- **Quantitative places.** A number in the initial marking. What read,
  inhibit and survey mean for an amount, and whether a read holds its
  amount while in flight. `inject`, `remove` and the events in amounts;
  the token operations refused. Amounts taken and room reserved by
  firings in flight are kept beside the place's number and never
  subtracted and added back, so that a failure or a save is exact in
  floating point.
- **Nets inside nets.** The event that tells a viewer a token's keys
  changed because the net it carries did.
- **Definitions.** How Rust produces the JSON Schema of a type that
  travels: a library behind a feature, or the derive crate itself.

## What breaks for a net written today

| Today | Becomes | Stage |
|---|---|---|
| edge, closed and open, fireable, distributed, fork, `color`, plan | arc, encapsulated and exposed, enabled, landed, duplicate, `fill`, binding | 1 |
| The `enabled` switch, `enable` and `disable`, the event `toggled` | `switched_on`, `switch_on` and `switch_off`, `switched`; all in one stage, and with care, since `enabled` changes hands in the same stage | 1 |
| A drain edge | A reset arc: an arc that takes all | 2 |
| A body or guard that keeps state between firings | State in a token (P8) | 2 |
| A mutate edge | An arc that takes the token and an output arc that returns it; the token gets a new id | 2 |
| A snapshot edge | A read arc; the token is held until the firing lands | 2 |
| Take-where, read-where and their filters | An arc with a filter function; the standard ones cover today's clauses | 2 |
| A guard that reads the whole net | A guard that reads its transition's inputs and the net's parameters; inhibitor arcs, weights and limits for the rest | 2 |
| A guard or selector that reads the clock, for a cadence | A timed transition, which declares its delay or its schedule (P9) | Timed transitions |
| A priority that only ranks transitions for the selector | A priority that holds lower transitions back while a higher one could fire | 3 |
| `step` (fire one) | `fire`; `step` now launches everything that can start | 3 |
| Counts of finished firings | Launched, landed, failed | 3 |
| The events `fired`, `mutated` | `launched` and `landed`; none | 3 |
| A body that owns the tokens it takes; a failed firing that loses them unless told to restore them | A body is lent them and builds a new token to change one; a failed firing always puts them back (P7) | 2 |
| An output that may produce any number into a place with capacity | Refused when the net is built, unless the arc declares its most | 4 |
| The four stepping rules | Autonomous or driven, and an arc that filters on `quiescent` | 6 |
| A path or a nested id as an address | The net's id; a path only describes, as a location | 6 |
| `load` | `create` |8 |
| `set_param`, `get_place_tokens` | `set_parameter`, `get_tokens` |8 |
| `get_state` carrying structure and drawing | `get_definition`, `get_drawing`, and `get_state` for what changes |8 |
| One stream of every event, inner ones wrapped | A subscription per net |8 |

## Who is told, and when

- **Before stage 1:** the platform's agent and the games' agents get one
  short note saying that a breaking release is being built, what it is
  for, and that the present release stays supported until it lands
  (**P4**).
- **Heard back from the platform, 2026-12-01:** its server reads one
  protocol version, so protocol 3 needs either a day on which it moves or
  a while in which it reads both, to be decided with the list of changes;
  its web view draws mutate edges and names the stepping rules.
- **Heard back from the three games, 2026-12-01:** none reads the clock.
  What they need most is the inhibitor arc ("fire only when that place is
  empty" is their commonest guard), then guards that see what a survey
  arc hands them, and `quiescent` at every depth; all three are in the
  model. One game has 153 guards that take the whole net and 162 mutate
  edges, so its move is large though mechanical. All ask whether a token
  taken and returned keeps its id and its position: it does not, which is
  the cost of removing the mutate edge that was not measured before. The
  worked examples must show finding a thing by a key or by its net's id,
  and a queue whose front is changed without losing its turn.
- **At stage 9:** each gets the table above with the versions, and the
  games get worked examples of the two changes that touch them most, the
  mutate edge and the stepping rules.

## Versions

Python 0.6.0 and Rust 0.4.0 today. Proposed for the release: Python 0.7.0,
Rust 0.5.0 for all six crates, protocol 3, definition format 1 (**P5**,
decided).

## Decisions to mark up

- **P1. Decided 2026-12-01: a branch in each repository, landing together
  at the end.** `main` stays as released, so a fix can still go out. CI
  runs only on `main` or a pull request, so every gate is run locally at
  each stage.
- **P2. Decided 2026-12-01: specify first, then Python and Rust in
  parallel**, the specification settling a difference. Python first was
  the draft; it would have shown Rust's limits only after Python was
  finished. Stage 1 is three agents at once, one per repository.
- **P3. Decided 2026-12-01: the order above, with quantitative places
  straight after Places**, so that Definitions and Operations are written
  once with them in. They were drafted last; the other way considered was
  a later release.
- **P4. Decided 2026-12-01: a note goes to the platform's and the games'
  agents before the work starts**, with three lines on writing a net today
  that will need no rewrite. Oleg sends it.
- **P5. Decided 2026-12-01: Python 0.7.0, Rust 0.5.0 for all six crates,
  protocol 3, definition format 1.** Not 1.0 yet: continuous flows and
  invocation transitions are still to come, and protocol 3 has not been
  used in earnest.
- **P6. Decided 2026-12-01: what is checked at each stage**, as written
  under "How the work is done". Not taken: every gate of the viewer at
  every stage, which rewrites its wire client for formats that never
  ship; and leaving the viewer until the end, which breaks its build at
  stage 1, since it builds against the Rust library by path.
- **P7. Decided 2026-12-01: a body is lent what it takes and the engine
  keeps it** (`API_MODEL.md`), so a failed firing and a save in mid-flight
  always have the token. Built with Arcs; one of the three Rust proofs.
- **P8. Decided 2026-12-01: no private state between firings**, in a
  body, guard, filter or timing function; what must be remembered goes in
  a token (`API_MODEL.md`). Rust enforces it through the function's type,
  Python states it. Not taken: allowing it where auto-concurrency is 1,
  or running such firings one at a time.
- **P9. Decided 2026-12-01: timed transitions are built in this release.**
  The platform's agent found that Oleg's reachability and anomalies
  monitors and the parcel example keep their cadences (0.1 s, 8 s, 300 s)
  with guards that read the clock. Such a guard still runs, since the
  guard's rule is stated and not enforced, but the engine may take a net
  with nothing enabled as quiescent and stop it, and a guard waiting only
  on the clock is never asked again. A clock guard is a timed transition
  written by hand, so the answer is the real thing: delays, and (Oleg)
  transitions that follow the wall clock or a set cycle. Random delays,
  rates and continuous flows stay in `FUTURE.md`. The rest of what those
  guards do carries over: remembered state becomes a token, "that place
  must be empty" an inhibitor arc, and "this one first" a priority.
- **P10. Decided 2026-12-01: a priority takes the literature's meaning**,
  holding lower transitions back while a higher one could fire or is in
  flight (`API_MODEL.md`; "or is in flight" added after the second
  review traced the first wording). Raised by two games: one holds 76 transitions back
  behind those that apply changes, another ends a phase only when nothing
  else can fire. Built with Firing.
- **P11. Decided 2026-12-01, both asked by a game:** a read arc may point
  at a subnet place itself and filter on `quiescent`; and a place that
  holds nets may declare keys worked out from the carried net
  (`API_MODEL.md`).
