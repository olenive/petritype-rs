# Building the API model: what is left

What is to be built is in `API_MODEL.md` (its planned parts marked so),
`API_DEFINITION.md` and `API_OPERATIONS.md`; what is built is stated in
`rules/` and the code. This file says what comes next, in what order, and
what each part must settle when it is specified.

## How the work is done

- **Specify first, then build both libraries from the same rules.** A
  part's rules are written before any code, with the owner's word on whatever
  is a decision. Python lands first and records the shared transcripts,
  Rust replays them, and the viewer follows Rust. Where the two libraries
  differ, the rules say which is right.
- **A part is done when both libraries pass every gate** and the viewer
  compiles with its tests passing.
- **Refusals are named as they appear**, in the one list `PROTOCOL.md`
  keeps, so no part invents an error that a later one renames.
- **No aliases**: an old name goes when its new one lands.
- **Nothing is merged, pushed, tagged or published without the owner's word.**

## The order

| Part | What | Why here |
|---|---|---|
| The binding function | A transition's function that decides what a firing takes, seeing its input and output places (`API_MODEL.md`, "A transition's three functions"). One function for token places and quantitative places alike, in place of the amounts function first planned for quantitative places | Quantitative places rest on it. The firing benchmark (`BENCHMARK.md`) is taken before it, since it changes the path every firing takes |
| 5. Quantitative places | Places that hold a whole or real number in place of a bag of tokens; arcs that move an amount or read it without taking (read, inhibitor and survey arcs, which rates will need, `FUTURE.md`). With them (the owner): an example net in both libraries, a reaction whose gas dissolves or escapes according to the room left, written to teach how such a transition works; the viewer drawing a quantitative place as a level that fills; and user documentation saying plainly that the binding function holds the logic and only calculates, that the engine does the moving, and that a transition function is only for something extra | Definitions and Operations are then written once with these places in them |
| 6. Nets inside nets | A net's id as its address; events and order per net; autonomous and driven nets, a round of turns per level and the `quiescent` key in place of the four stepping rules; port directions | Rests on the firing, places and reach already built |
| Weighted turns | A designer gives the nets of a round unequal shares of its turns, as fixed numbers or by a function | Changes the round that part 6 builds |
| 7. Definitions | A definition derived from code, reported, and accepted as data; registered names; templates and net instances; the initial marking; whether a type travels, and its schema; the drawing document | Needs the final shape of arcs and places |
| 8. Operations | The rest of the wire: `create`, `replace`, `discard`, `list`; `subscribe`; `inject` and `remove`; `save`, `restore`, `duplicate`; the one list of refusals | Needs everything before it |
| 9. Release | The viewer brought fully into line, examples and notebooks rewritten, the documents shrunk to what the code does not say, the people who depend on the libraries told | Last |

The owner confirmed this order on 2026-12-30. Firing over time
(`FUTURE.md`, "Quantitative Petri nets") is not among these parts.
Whether it is built, and when, is decided again after part 8. Weighted
turns are planned after part 6 as a piece of their own (the owner,
2026-12-30); their place among the later parts is not decided.

## What each part must settle

- **Quantitative places (5).**
  - A number in the initial marking. What read, inhibit and survey mean
    for an amount, and whether a read holds its amount while in flight.
    `inject`, `remove` and the events in amounts; the token operations
    refused.
  - Amounts taken and room reserved by firings in flight are kept beside
    the place's number and never subtracted and added back, so that a
    failure or a save is exact in floating point.
  - Batch firing takes the same declaration: a fixed amount on an arc
    scales by `times` as a weight does.
- **Nets inside nets (6).**
  - The final meaning of `step` (it has no turns: it launches in the net
    and in every autonomous net inside), and a started net on a runner
    run by maximal steps. Until then a `step` launches the net's own
    transitions only and a runner's started net fires one transition at a
    time (the owner, 2026-12-07), since the libraries' runs treated nets inside
    differently and a rule built then would be built twice.
  - A firing in a net inside is an ordinary firing in flight (the
    owner, 2026-12-30; `rules/nets-inside-nets.md` 22, `rules/firing.md`
    2, 4 and 27). A fire that leaves the choice to the net answers at
    launch, in the library and through a runner, and a wait asked of a
    net serves a firing of any net of its tree. This is being built
    first.
  - The `quiescent` key, whose meaning is decided (`API_MODEL.md`, "Nets
    inside nets"). Still to settle: a transition whose enabling depends on
    state outside the net. The key is worked out only where something reads
    it, and again when a place changes between driven and autonomous. A key
    of the designer's own named `quiescent` is refused when the net is
    built. Rust's `is_quiescent_deep` comes to mean the same, or goes.
  - How a net tells successful completion, apart from `quiescent` (the
    owner, 2026-12-30). The literature's final marking is the starting
    point.
  - What a run's summary counts at every depth, and what it counts while
    a firing holds a token that carries a net.
  - How far a net's refusal to launch reaches while an abandoned function
    runs: the whole tree for now (`rules/firing.md` 19), looked at again
    here (the owner, 2026-12-06). After a `reset` or `load`, a function still
    running in a net inside the old tree refuses launches and is counted
    by the heartbeat but listed nowhere.
  - The event that tells a viewer a token's keys changed because the net
    it carries did; Rust works such keys out before a transition
    function's writes land and again after, where a failure of the second
    reading cannot undo the firing.
  - A read arc on a subnet place (P11 below). The Rust proofs found that
    it holds the subnet's ports too, so every outer arc on them waits for
    the reader, unless the ports are kept outside the share.
  - A subnet that keeps running while an outer firing holds a token of its
    port.
  - Whether Rust refuses a token whose two listings of its nets disagree,
    such as one that keeps a net behind a lock, which a transition function
    can then change unseen; until then the documentation of `Nested` states
    the contract (the owner, 2026-12-05).
  - A transition function writes only in the net its own token carries,
    never in one inside it: decided for now (the owner, 2026-12-05) and looked
    at again here (the owner, 2026-12-06). Meanwhile what goes deeper is put at
    a port and moved on by the carried net's own transitions. A window of a
    carried net is not found by name by a reach.
  - A failure on the other side of a port, logged there as a removal and
    an addition, so that net's history shows the token at the back.
  - A launch that fails before taking anything, in a net inside a net,
    after that net's turn in the round has moved on (found in Python).
  - Finding the net an event names. Python has it by path
    (`NestedNets.resolve`, which goes stale once the carrying token
    moves) and by id (`NestedNets.find`); a Rust program walks one level
    at a time. Rust gets both here, once the shape of a path step is
    settled (the owner, 2026-12-06).
  - A run of the outermost net, with no instant, that moves a clock
    that stands still as far as anything is due anywhere in its tree.
    In a net with a recurring timed transition it never ends by itself;
    the designer may bound it by a limit on launches or an instant, and
    need not (the owner, 2026-12-30). Until then a clock that stands
    still is moved as `rules/time.md` 4 says.
  - With transition functions on threads the turn order between a net and
    its take-turns nets is fixed only at the start, then follows which
    function returns first (the owner asked that the order of events follow
    the net's logic, not time, 2026-12-07).
- **Weighted turns (after 6).** Every member of a round has an equal share
  unless the designer says otherwise, and the default costs nothing more.
  - The name. "Weight" is an arc's word here; `turns` is proposed.
  - Where shares are declared: for the nets inside, on the place that holds
    them, as a number or a function of the token; for the net itself, on
    the net.
  - A member of a round is one net, so many nets in one place still shrink
    the share of the others in that round.
  - What a function may read. A count of the nets inside should count only
    those that have work.
  - A share is a positive whole number, worked out when a round begins and
    kept until it ends. Turns are spread evenly through the round by one
    exact method, the same in every library. A member that is passed over
    saves up no turns.
  - A net that arrives or leaves during a round, and what a save keeps of
    the round.
  - What a share means in a concurrent run and in a step.
  - How a drawing shows the shares.
- **Definitions (7).**
  - P11 (the owner, 2026-12-01, asked by a game): a read arc may point at a
    subnet place itself and filter on `quiescent`; a place that holds nets
    may declare keys worked out from the carried net.
  - P12 (the owner, 2026-12-04): a Rust transition function's name is stated
    by the designer, never read from the function's type, whose text Rust
    does not promise to keep; both drawings then show it by name. How it is
    written (a macro that takes the name from the function as written; one
    function, one name, checked at build; whether filters and guards take
    their names the same way) is specified here with the registry it feeds.
  - P13 (the owner, 2026-12-04): only the controls a net declares are its own.
    A control map an application or a notebook writes beside a net is an
    outside writer, held to the net's ports like any other; Python trusts
    both alike today.
  - P14 (the owner, 2026-12-04): what a transition hands its transition function
    beside tokens and parameters is a constant. Python's constants stay,
    plain data JSON can hold, fixed when the net is built, so one function
    can serve two transitions with two values. Rust has none: what a
    closure captures cannot be checked at build. To weigh: a transition
    function that captures nothing, with declared constants.
  - A timing known by its name alone, for a reader of a definition: the
    viewer makes one with a function that is never asked, to write a
    designer's timing read off the wire.
  - How Rust produces the JSON Schema of a type that travels: a library
    behind a feature, or the derive crate itself.
  - One name for `Param` and `Parameter`.
  - No singletons (the owner, 2026-12-06): what a definition names is
    registered in a value the program makes and hands to whatever needs
    it, as Rust's `Templates` is. Python's templates are a table shared by
    the whole program, so two nets cannot give one name to two templates, a
    load depends on what else was imported, and the tests need
    `Templates.forget`; and its counter of net ids is program-wide. Both go
    when this part builds one registry for transition functions, guards,
    key functions, token types and templates.
  - A place that holds nets declares which templates its nets are built
    from (the owner, 2026-12-12, in principle; this part's survey says what it
    costs). Then an arc that reaches a port of those nets is checked when
    the net around them is built, the port's capacity included, and a net
    of another kind is refused on arrival as a token of the wrong type is.
    To survey: carried nets built by code with no template, a place of
    several kinds, and Python's template name, which can be set without
    registering and can cover different nets when the factory takes
    arguments.
  - Python's parameters, which have no declared type: Python accepts a
    parameter set to a value of another kind, after which a filter naming
    it treats it as a missing key, where its runner and Rust refuse the
    change; and it refuses at build a parameter holding `None` that a
    standard filter names, where Rust allows one that may be absent. With
    it: a parameter declared as an input in Python, and whether a
    parameter a standard filter names may be an enum, which a fixed value
    may be in Rust and neither may be in Python.
  - Three engine steps still public in Python (`NestedNets.drain`,
    `took_turn`, `took_own_turn`) and not refused to a transition function.
  - Whether Python's drawing lists the parameters a transition function is
    handed by name, `<paused>`, as Rust's does.
- **Operations (8).**
  - What a save keeps: the clock's kind, reading and rate, the instant
    each waiting transition became enabled (`API_MODEL.md`, "Timed
    transitions") and the firings reserved. Built so far: none of these; a
    restored net starts every wait over, its reservations gone. A saved net
    loaded back counts a cancelled reservation as launched.
  - Whether a caller may replace a token where it lies, keeping its id, as
    an operation of its own: both libraries do (`rules/from-outside.md` 1,
    3), and a control's command does on the wire (`mutated`), where the
    model's operations on tokens are `inject` and `remove` alone.
  - Changing a net's structure is a step of its own: replacing the
    definition, the structure version, the `replaced` event and the
    carry-over of tokens are specified and built together, never a function
    at a time (the owner, 2026-12-06).
  - Editing a net's structure in place, a place or a transition added
    to a net that lives, as a shorthand for replacement: a program
    whose user builds the net while it runs needs it, and such a net
    has no template written beforehand (the owner, 2026-12-29).
  - A thread limit across a runner's nets, so that no net takes too much
    and the whole stays within the machine, and the same for a program that
    holds many nets, as a value handed to each run (the owner, 2026-12-07).
  - The words of `held_by_firing`, and its place among an `inject`'s
    refusals, which differ between the runtimes; Rust's library has no
    refusal of its own for it.
  - Whether `stop` and `start` are told to every reader; today a reader
    that did not send them learns of them from the next heartbeat.
  - The heartbeat line for a host that runs a runner's owner in process:
    the owner hands out the period only, so the viewer's stand-in server
    writes the line by hand.
  - Recording a transition function held open across requests (a deadline
    reached by `advance`, with its abandonment and return), which the
    replay harnesses cannot hold today.
  - Telling a view of a net from a save of it, where Python uses one JSON
    form for both; and whether a save file still refuses a field it does
    not know, as it does today.
  - The one list of refusals for both libraries; it may still rename the
    refusals of a named `fire` (the owner, 2026-12-06).
- **Release (9).**
  - The viewer and time: running until an instant; the clock over a
    relay, which has no route for it, and the page contract with it;
    loading a remote net on a simulated clock.
  - The dated notes in doc comments.
  - Worked examples of finding a thing by a key or by its net's id, and of
    a queue whose front is changed without losing its turn, which the
    people who depend on the libraries asked for.

## What breaks for a net written today

Told, with the versions, to the people who depend on the libraries at
the release that carries it.

| Today | Becomes | Part |
|---|---|---|
| The four stepping rules | Autonomous or driven, and an arc that filters on `quiescent` | 6 |
| A path or a nested id as an address | The net's id; a path only describes, as a location | 6 |
| A fire that leaves the choice to the net waits until a firing that it launched in a net inside has ended | It answers at launch unless it is asked to wait, as for a firing of the net itself. "Inner first" orders launches only: the net around may fire while a function of a net inside is still running | 6 |
| A fire that finds nothing to fire shows that the nets inside have finished their work | It shows only that nothing can launch now: a function of a net inside may still be running | 6 |
| The firing that such a fire hands back shows a failure inside | The firing is handed back in flight, and a later call that lands tells the failure | 6 |
| Rust's `Net::fire_choice_with` | Gone: a fire answers at launch, so nothing is left for its function to watch | 6 |
| `load` | `create` | 8 |
| `set_param`, `get_place_tokens` | `set_parameter`, `get_tokens` | 8 |
| `get_state` carrying structure and drawing | `get_definition`, `get_drawing`, and `get_state` for what changes | 8 |
| One stream of every event, inner ones wrapped | A subscription per net | 8 |

The release notes show the three rows on a fire with one example. A
scrapyard has one car and two operators. Removing the car's radio
takes a while, `Crush` takes the car and an operator, and `Lunch`
takes an operator who does not come back. Five fires in a row crush
the car today. After the change the third fire sends an operator to
lunch, because the radio is still being removed, and the car is never
crushed. A program that needs today's order asks each fire to wait
for the end.
