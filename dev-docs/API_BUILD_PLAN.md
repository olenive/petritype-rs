# Building the API model: the plan

Agreed with Oleg on 2026-12-01, except the points marked open. What is to
be built is in `API_MODEL.md`, `API_DEFINITION.md` and `API_OPERATIONS.md`.
This file says in what order, and what the people who depend on the
libraries are told. The decisions are **P1** to **P8**, listed at the end:
P1 to P5 are made, P6 to P8 are open. A review by another agent was
checked against the code and its corrections are written in.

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
  the design holds: read tokens shared between threads, a read token that
  carries a net, and the answer to P7.
- **A stage is done when the gates are green on the branches** (which
  gates, for the viewer, is **P6**).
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
| 4. Places | Capacity, minimum, room reserved at launch and kept until landing, an output arc's most | Needs firing ids and two moments |
| 5. Quantitative places | Places that hold a whole or real number in place of a bag of tokens, and arcs that move an amount or read it without taking (read, inhibitor and survey arcs, which rates will need later, `FUTURE.md`) | Rests on stages 2 to 4; Definitions and Operations are then written once with these places in them |
| 6. Nets inside nets | A net's id as its address; events and order per net; autonomous and driven; the one rotation; the `quiescent` key; port directions; encapsulated and exposed | Needs stages 2 to 4 |
| 7. Definitions | A definition derived from code, reported, and accepted as data; registered names; templates and net instances; the initial marking; whether a type travels, and its schema; the drawing document | Needs the final shape of arcs and places |
| 8. Operations | Protocol 3 in full: `create`, `replace`, `discard`, `list`; `fire` and `step` with `wait`; `subscribe`; `inject` and `remove`; `save`, `restore`, `duplicate`; the shared refusals | Needs everything before it |
| 9. Release | The viewer brought fully into line, examples and notebooks rewritten, the documents shrunk to what the code does not say, the notes below sent, then the release | Last |

**P3** is this order, decided.

## What breaks for a net written today

| Today | Becomes | Stage |
|---|---|---|
| edge, closed and open, fireable, distributed, fork, `color`, plan, the `enabled` switch | arc, encapsulated and exposed, enabled, landed, duplicate, `fill`, binding, `switched_on` | 1 |
| A drain edge | A reset arc: an arc that takes all | 2 |
| A Rust body that keeps state between firings | State in a token; see P8 | 2 |
| A mutate edge | An arc that takes the token and an output arc that returns it; the token gets a new id | 2 |
| A snapshot edge | A read arc; the token is held until the firing lands | 2 |
| Take-where, read-where and their filters | An arc with a filter function; the standard ones cover today's clauses | 2 |
| A guard that reads the whole net | A guard that reads its transition's inputs and the net's parameters; inhibitor arcs, weights and limits for the rest | 2 |
| `step` (fire one) | `fire`; `step` now launches everything that can start | 3 |
| Counts of finished firings | Launched, landed, failed | 3 |
| The events `fired`, `mutated`, `toggled` | `launched` and `landed`; none; `switched` | 3 |
| A failed firing loses its tokens unless told to restore them | It always puts them back; see P7 | 3 |
| An output that may produce any number into a place with capacity | Refused when the net is built, unless the arc declares its most | 4 |
| The four stepping rules | Autonomous or driven, and an arc that filters on `quiescent` | 6 |
| A path or a nested id as an address | The net's id; a path only describes, as a location | 6 |
| `load` | `create` |8 |
| `enable` and `disable`, `set_param`, `get_place_tokens` | `switch_on` and `switch_off`, `set_parameter`, `get_tokens` |8 |
| `get_state` carrying structure and drawing | `get_definition`, `get_drawing`, and `get_state` for what changes |8 |
| One stream of every event, inner ones wrapped | A subscription per net |8 |

## Who is told, and when

- **Before stage 1:** the platform's agent and the games' agents get one
  short note saying that a breaking release is being built, what it is
  for, and that the present release stays supported until it lands
  (**P4**).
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
  protocol 3, definition format 1.** Not 1.0 yet: timed transitions may
  change the model again.
- **P6.** What is checked at each stage. The draft says every gate in all
  three repositories, and also that the viewer comes fully into line in
  stage 9; both cannot hold. Proposed: Python and Rust pass every gate at
  each stage, re-recording only the transcripts the stage touches; the
  viewer, which builds against the Rust library by path, is kept compiling
  with its in-process tests passing; its client for the wire moves once,
  at Operations, and its full gates run from there. `PROTOCOL.md` is
  rewritten once, as protocol 3, at Operations; until then each stage
  writes its part in its final shape in `API_OPERATIONS.md`.
- **P7. A question of the model, to settle before stage 2:** where the
  engine gets a taken token from when its firing fails, or when a save is
  asked while the body runs. Today both libraries hand the token to the
  body and lose it on failure unless the transition asked for a copy.
- **P8. A question of the Rust binding, to settle before stage 2:** a
  Rust body may keep state between firings today, which cannot hold for a
  transition whose firings overlap.
