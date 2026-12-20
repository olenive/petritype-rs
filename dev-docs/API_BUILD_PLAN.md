# Building the API model: the plan

Agreed with Oleg on 2026-12-01. What is to be built is in `API_MODEL.md`,
`API_DEFINITION.md` and `API_OPERATIONS.md`. This file says in what order,
and what the people who depend on the libraries are told. The decisions,
**P1** to **P14**, are listed at the end and all made. Two reviews by
another agent were checked against the code and the documents; their
corrections are written in, and the details they asked for are listed,
with what stage 2 left open, under "For each stage's specification".

**Where it stands.** Stages 1 to 3 and timed transitions are built in
all three repositories. The specification files of finished work are
removed from `dev-docs` (Oleg, 2026-12-05), what they left open is
listed below, and five wait for stage 9. `STAGE_3_FIRING.md` and
`TIMED_TRANSITIONS.md` go when their stages land, what they leave for
later stages moved here; `clockrules.md` stays while it holds questions
put to Oleg.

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
- **Three proofs in Rust came before stage 2** and the design held
  (2026-12-01): read tokens shared between threads; a read token that
  carries a net; and a taken token lent to its transition function while the
  engine keeps it (P7). On them Oleg chose that a token owns the net it
  carries, over a handle to a net the engine owns (`DESIGN.md` §6.6 has the
  reasons). What they left open is listed below; their branch and worktree
  were deleted on 2026-12-05.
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
| 2. Arcs | Input arcs by what they declare; every arc named; filters as functions with the standard set; no mutate and no snapshot; a place as a bag with the oldest binding that satisfies arcs and guard; inhibitor arcs and arc weights; keys that are numbers with a fraction; the standard "same key" guard; a waiting taker not overtaken by new readers; readers overlap in Rust | Rust cannot give every firing two moments while a transition function is lent a token inside the net |
| 3. Firing | Two moments recorded by both libraries for every firing; firing ids; the four counts; a real-time limit on every firing, and transition functions on another thread; `fire` and `step`, on the wire too; enabled, enabling degree, switched on and off; auto-concurrency; priority that holds back; what a net keeps between calls; a firing reserved, then launched on request | Needs stage 2 in Rust |
| Timed transitions (unnumbered, to spare the references below) | A transition's timing function with the standard `after`, `every` and `daily_at`; enabled and firable; a net that is waiting; the clock, real or simulated, and `advance`; what a save keeps | After stage 3, on which it rests. Oleg's monitors and the parcel example cannot move without it |
| 4. Places | Capacity, minimum, room reserved at launch and kept until landing, an output arc's most | Needs firing ids and two moments |
| 5. Quantitative places | Places that hold a whole or real number in place of a bag of tokens; arcs that move an amount or read it without taking (read, inhibitor and survey arcs, which rates will need later, `FUTURE.md`); the amounts function. With them (Oleg): an example net in both libraries, a reaction whose gas dissolves or escapes according to the room left, written to teach how such a transition works; the viewer drawing a quantitative place as a level that fills; and the user documentation of quantitative places saying plainly that the amounts function holds the logic and only calculates, that the engine does the moving, and that a transition function is only for something extra | Rests on stages 2 to 4; Definitions and Operations are then written once with these places in them |
| 6. Nets inside nets | A net's id as its address; events and order per net; autonomous and driven; the one rotation; the `quiescent` key; port directions; encapsulated and exposed | Needs stages 2 to 4 |
| 7. Definitions | A definition derived from code, reported, and accepted as data; registered names; templates and net instances; the initial marking; whether a type travels, and its schema; the drawing document | Needs the final shape of arcs and places |
| 8. Operations | Protocol 3 in full: `create`, `replace`, `discard`, `list`; `subscribe`; `inject` and `remove`; `save`, `restore`, `duplicate`; the shared refusals | Needs everything before it |
| 9. Release | The viewer brought fully into line, examples and notebooks rewritten, the documents shrunk to what the code does not say, the notes below sent, then the release | Last |

**P3** is this order, decided.

## For each stage's specification

Details the second review asked for, and what building stage 2 left
open. Each is settled when its stage is specified, with Oleg's word where
it is a decision.

- **Timed transitions.** A firing's deadline on the net's clock, a
  duration or an instant written with the standard timing functions,
  beside the real-time limit (Oleg, 2026-12-06). Its name says the net's time, as
  `net_time_deadline` would, never "simulated": one definition runs on
  a real clock in production and a simulated one in a test. How the two
  limits are declared together, and which ends a firing when a deadline
  on a real clock is further off than the real-time default. One firing each time a transition comes due,
  whatever its auto-concurrency, since the delay starts over. The grid of
  `every`: anchored at the Unix epoch unless an anchor is given, and due
  strictly after the instant of enabling. `firable` is sent when a
  running net's clock reaches the time or `advance` passes it, never by a
  timer on a stopped net. A changed parameter works the due time out
  again from the instant of enabling. `advance` to the next due time
  looks across the net and the nets inside it. `get_state` reports
  firable, the due time, waiting and the clock.
- **Places (4).**
  - The rules being settled with Oleg before the stage is built are in
    `placerules.md`.
  - An output arc's most and least, and the room it reserves.
  - Whether an output arc declares that it passes on the token of a
    named input arc, so that a token passed back to its place and a new
    token put there, drawn alike since mutate arcs went, can be told
    apart and the declaration enforced (Oleg, 2026-12-05). For want of
    it, every arc of the levels net does one thing.
- **Quantitative places (5).** A number in the initial marking. What read,
  inhibit and survey mean for an amount, and whether a read holds its
  amount while in flight. `inject`, `remove` and the events in amounts;
  the token operations refused. Amounts taken and room reserved by
  firings in flight are kept beside the place's number and never
  subtracted and added back, so that a failure or a save is exact in
  floating point.
- **Nets inside nets (6).**
  - The event that tells a viewer a token's keys changed because the net
    it carries did.
  - Keys from a carried net (P11), which Rust reads before a transition
    function's writes land and again after, where a failure of the second
    reading cannot undo the firing.
  - A read arc on a subnet place (P11). The Rust proofs found that it
    holds the subnet's ports too, so every outer arc on them waits for
    the reader, unless the ports are kept outside the share.
  - A subnet that keeps running while an outer firing holds a token of
    its port.
  - A firing inside a net within the net, which Rust's deep step runs
    within the call, so that its runner answers only its heartbeat
    meanwhile (Oleg, 2026-12-05).
  - Whether Rust refuses a token whose two listings of its nets disagree,
    such as one that keeps a net behind a lock, which a transition function
    can then change unseen; until then the documentation of `Nested` states
    the contract (Oleg, 2026-12-05).
  - A transition function writes only in the net its own token carries,
    never in one inside it: decided for now (Oleg, 2026-12-05) and looked at
    again in this stage (Oleg, 2026-12-06). Meanwhile what goes deeper is
    put at a port and moved on by the carried net's own transitions.
  - A failure on the other side of a port, logged there as a removal
    and an addition, so that net's history shows the token at the back
    (found by the viewer; it goes with the events of a net inside a
    net).
  - How far a net's refusal to launch reaches while an abandoned
    function runs: the whole tree for now, looked at again here (Oleg,
    2026-12-06).
  - A launch that fails before taking anything, in a net inside a net,
    after that net's turn in the rotation has already moved on (found in
    Python).
  - Which firings a run minds. A Rust run waits for and lands every
    firing in flight in its tree; a Python run leaves one in a net no
    step enters, and may end quiesced beside it, which the model's
    "nothing in flight, at every depth" does not allow (found with a
    firing's deadline).
  - Finding the net an event names. Python has it by path
    (`NestedNets.resolve`, which goes stale once the carrying token
    moves) and by id (`NestedNets.find`); a Rust program walks one level
    at a time. Python keeps both, and Rust gets them here, once the shape
    of a path step is settled (Oleg, 2026-12-06).
- **Definitions (7).**
  - A timing known by its name alone, for a reader of a definition: the
    viewer makes one with a function that is never asked, to write a
    designer's timing read off the wire.
  - How Rust produces the JSON Schema of a type that travels: a library
    behind a feature, or the derive crate itself.
  - One name for `Param` and `Parameter`.
  - How a Rust transition function's name is stated (P12), here so that the
    macro and the registry it feeds are designed together (Oleg,
    2026-12-06).
  - What a Rust transition function may carry beside its inputs (P14's Rust
    part), with it (Oleg, 2026-12-06): a closure's captures cannot be
    checked at build. To weigh: a transition function that captures nothing,
    with declared constants.
  - No singletons (Oleg, 2026-12-06): what a definition names is
    registered in a value the program makes and hands to whatever needs
    it, as Rust's `Templates` is, never in a table shared by the whole
    program. Python's templates are such a table today, so two nets
    cannot give one name to two templates, a load depends on what else
    was imported, and the tests need `Templates.forget` to clean up. It
    goes when this stage builds one registry for transition functions,
    guards, key functions, token types and templates. Python's counter of
    net ids is program-wide too, and is looked at with it.
  - A place that holds nets declares which templates its nets are built
    from (Oleg, 2026-12-12, in principle; this stage's survey says what
    it costs before it is built). Then an arc that reaches a port of
    those nets is checked when the net around them is built, the port's
    capacity included (`placerules.md`, rule 5), and a net of another
    kind is refused on arrival as a token of the wrong type is. To
    survey: carried nets built by code with no template (one in Python's
    nets, two in Rust's examples; every conformance net uses templates),
    a place of several kinds, and Python's template name, which can be
    set without registering and can cover different nets when the
    factory takes arguments.
  - A parameter declared as an input in Python.
  - Whether a parameter a standard filter names may be one of a set of
    named values, an enum, which a fixed value may be in Rust and neither
    may be in Python (Oleg, 2026-12-04: decided with the definition's
    parameter types).
  - Python's parameters, which have no declared type yet: Python accepts
    a parameter set to a value of another kind, after which a filter
    naming it treats it as a missing key, where its runner and Rust
    refuse the change; and it refuses at build a parameter holding `None`
    that a standard filter names, where Rust allows one that may be
    absent, an `Option` of a key type.
  - Whether Python's drawing lists the parameters a transition function is
    handed by name, `<paused>`, as Rust's does.
- **Operations (8).**
  - What a save keeps of time: the clock's kind, reading and rate, and
    the instant each waiting transition became enabled (the model's
    rule). Built with timed transitions: neither; a restored net starts
    every wait over.
  - Whether `stop` and `start` are told to every reader. Today a reader
    that did not send them learns of them from the next heartbeat.
  - The heartbeat line for a host that runs a runner's owner in process:
    the owner hands out the period only, so the viewer's stand-in server
    writes the line by hand.
  - Recording what the replay harnesses cannot hold today: a transition
    function held open across requests (a deadline reached by `advance`,
    with its abandonment and return).
  - A Python save that writes a firing's taken tokens back, as Rust's
    does (Oleg, 2026-12-05); and telling a view of a net from a save of
    it, where Python uses one JSON form for both.
  - The one list of refusals for both libraries; it may still rename
    the refusals of a named `fire`, built at stage 3 (Oleg, 2026-12-06).
  - Whether a caller may replace a token where it lies, keeping its id.
    Rust has it (`Net::replace`, told as `mutated`); Python has no such
    function and only describes the message; the model's operations on
    tokens are `inject` and `remove` alone and list `mutated` as gone.
    The function, its name and the message are settled together here, in
    all three repositories at once (Oleg, 2026-12-06).
  - Changing a net's structure is a step of its own in this stage:
    replacing the definition, the structure version, the `replaced`
    event and the carry-over of tokens are specified together and built
    together, never a function at a time beside other work. Python's
    `structure_changed`, which let a built net be edited in place
    unchecked, was removed for that reason (Oleg, 2026-12-06).
- **Release (9).**
  - The viewer and time: running until an instant; the clock over a
    relay, whose server has no route for it, and the page contract with
    it; loading a remote net on a simulated clock. In the libraries, the
    instant a firing in flight was reserved, so that a net in process can
    say by how much a reserved firing was late.
  - The dated notes in doc comments.
  - Five specification files of built work stay in `dev-docs` until
    then: `group-spec.md`, `subnet-place-spec.md`,
    `subnet-place-concept.md`, `net-controls-spec.md` and
    `activity-thumbnail-spec.md`. Rust's and the viewer's `DESIGN.md`,
    and Python's `PROPOSED_DESIGN_GOALS.md`, cite them by section and
    step, and those sections are rewritten in this stage (Oleg,
    2026-12-05).

## What breaks for a net written today

| Today | Becomes | Stage |
|---|---|---|
| edge, closed and open, fireable, distributed, fork, `color`, plan | arc, encapsulated and exposed, enabled, landed, duplicate, `fill`, binding | 1 |
| The `enabled` switch, `enable` and `disable`, the event `toggled` | `switched_on`, `switch_on` and `switch_off`, `switched`; all in one stage, and with care, since `enabled` changes hands in the same stage | 1 |
| A drain edge | A reset arc: an arc that takes all | 2 |
| A transition function or guard that keeps state between firings | State in a token (P8) | 2 |
| A mutate edge | An arc that takes the token and an output arc that returns it; the token gets a new id | 2 |
| A snapshot edge | A read arc; the token is held until the firing lands | 2 |
| Take-where, read-where and their filters | An arc with a filter function; the standard ones cover today's clauses | 2 |
| A guard that reads the whole net | A guard that reads its transition's inputs and the net's parameters; inhibitor arcs, weights and limits for the rest | 2 |
| A guard or selector that reads the clock, for a cadence | A timed transition, which declares its delay or its schedule (P9) | Timed transitions |
| A priority that only ranks transitions for the selector | A priority that holds lower transitions back while a higher one could fire | 3 |
| `step` (fire one) | `fire`; `step` now launches everything that can start | 3 |
| Counts of finished firings | Reserved, launched, landed, failed | 3 |
| The events `fired`, `mutated` | `launched` and `landed`; none | 3 |
| A transition function that may run for ever | Every firing has a `real_time_limit`, five minutes unless declared; one that runs out fails, and its net refuses to launch until the function returns | 3 |
| A Python transition function that runs on the engine's thread | On another thread unless the transition declares it inline | 3 |
| A selector that may decline, and reads the net | It picks one of the firable transitions it is handed | 3 |
| A transition function that owns the tokens it takes; a failed firing that loses them unless told to restore them | A transition function is lent them and builds a new token to change one; a failed firing always puts them back (P7) | 2 |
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
  taken and returned keeps its id and its position: a changed one keeps
  neither and one passed on unchanged keeps its id only, which is the
  cost of removing the mutate edge that was not measured before. The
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
- **P7. Decided 2026-12-01: a transition function is lent what it takes and
  the engine keeps it** (`API_MODEL.md`), so a failed firing and a save in
  mid-flight always have the token. Built with Arcs; one of the three Rust
  proofs.
- **P8. Decided 2026-12-01: no private state between firings**, in a
  transition function, guard, filter or timing function; what must be
  remembered goes in a token (`API_MODEL.md`). Rust enforces it through the
  function's type, Python states it. Not taken: allowing it where
  auto-concurrency is 1, or running such firings one at a time.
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
- **P12. Decided 2026-12-04: a Rust transition function's name is stated by
  the designer, never read from the function's type**, whose text Rust does
  not promise to keep. Both drawings then show a transition's function by
  name. How it is written (a macro that takes the name from the function as
  it is written, so the two cannot differ; one function, one name, checked
  at build; whether filters and guards take their names the same way) is
  specified with Definitions (moved from Firing, Oleg, 2026-12-06).
- **P13. Decided 2026-12-04: only the controls a net declares are the
  net's own.** A control map that an application or a notebook writes
  beside a net is an outside writer, held to the net's ports like any
  other. Today the Python library trusts both alike, so an encapsulated
  net can be written anywhere through an application's own map. Specified
  with Definitions, where what a net declares is settled.
- **P14. Decided 2026-12-04: what a transition hands its transition function
  beside tokens and parameters is a constant.** Python's `kwargs` stay, as
  plain data that JSON can hold, fixed when the net is built; anything else
  is refused at build. So one function can serve two transitions with two
  values, and no dictionary or handle reaches a transition function to be
  changed between firings, as the removed caching notebook's did. Not taken:
  removing them, since a Python transition function asks for a parameter by
  its argument's name and would need a wrapper function per value. Specified
  with Firing, beside P12: a Rust closure that captures a value raises the
  same question.
- **Python, decided in stage 2 (Oleg, 2026-12-04 and 2026-12-05).** A
  transition function gives its result by arc name as
  `Results(priced=order)`, which the library makes and no token can be
  mistaken for. Not taken: a plain dict, which a place of dicts makes
  ambiguous; a class of the designer's own per transition, as Rust's struct
  is, can be added later. A bare value goes by type only where exactly one
  output arc fits, so nothing is copied unasked and a second output arc of
  one type cannot change where results go. Large data is shared by the
  token's type, a `Shared[...]` field, as a Rust token holds an `Arc`. Not
  taken: a place declaring how its tokens are handed over, said again on
  every place of the type; and Python's own copy hook, which is obscure and
  changes what a copy means everywhere. A save made while a firing is in
  flight leaves its taken tokens out until stage 8. Not taken: refusing such
  a save meanwhile, since a net's JSON form is also what views read, so a
  query lost a working carrier's content.
