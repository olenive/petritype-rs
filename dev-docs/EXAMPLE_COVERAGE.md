# Which net shows which mechanic

Every kind of case the libraries offer, against the Petri nets that contain
it: the shared conformance nets, the examples of both libraries and the
viewer's. Taken from the nets on the `api-model` branches on 2026-12-04 and
kept up to the end of stage 2 (2026-12-05). Removed since:

- as showing nothing another net does not: Python `02_move_unmatched`,
  `01_fill_place`, `01_distribute_by_types` and `realtime_sorter` (merged
  into `parcel_sorter`), `read_arc_scaler` in both libraries, and Python
  `fine_tune`, drawn and never run;
- folded into the one shop, the same in both libraries: Rust's `pricing`
  example and Python's `priced-shop`; what `pricing` showed beside its
  wiring is in `transit`, `wildlife` and `petritype/tests/wiring.rs`;
- folded into the one levels net (round 8b): each runner's own conformance
  `levels`, which both libraries' levels example now is;
- Rust's runner nets `parcel-fleet` and `parcel-intake`, with Rust's own
  four transcripts over them, whose checks are now in the shared
  transcripts and the runner's tests;
- as teaching what the model rules out: Python `net_in_a_transition`, a net
  built and run inside a body, where the drawing cannot show it;
- on Oleg's choice: the caching example in both libraries, whose Python net
  kept its cache between firings; `coloured_balls` in both, a
  single-mechanic net whose distribution function transit also shows; and
  Python's parcel toy, whose one mechanic of its own was a cadence kept by
  hand, which timed transitions replace;
- from the viewer: `oxygen`, whose two arcs for two alike tokens a weight
  now states, and whose fan of arcs `ballroom` shows.

**What it is for** (Oleg, 2026-12-04): to tidy the examples towards fewer
nets that each show several mechanics, without losing any mechanic. So:

- Before adding a net, look here for one the case fits into, or cases to
  show together in the new one. A net for a single mechanic is added only
  when nothing else can show it.
- When a net is added, changed or removed, change its rows here in the
  same commit.
- A mechanic with one net, or with unit tests alone, is in section 2; a net
  that shows nothing another does not is in section 4.

## How to read the matrix

- **Conformance column:**
  - `[n]` is a shared transcript (Python `tests/protocol/`) that exercises the mechanic over the wire. Rust replays all 24, from its verbatim copies in `petritype-runner/tests/protocol/` and from a sibling Python checkout.
  - "Py" or "Rs" after a net's name marks a net that exists in one library only.
- **Viewer column:**
  - A plain name is a viewer example.
  - *Italic* is a real runner or library net that a viewer test loads and checks this mechanic on.
  - `~name` is a simplified stand-in written in a viewer test.
- **`(?)`** marks an entry where the mechanic is declared but never reached in a run. The footnotes at the end say why.
- **Net short names** are listed in section 3.

## 1. The matrix

### 1.1 Input arcs

| Mechanic | Conformance nets (shared transcripts) | Python examples | Rust examples | Viewer |
|---|---|---|---|---|
| Arc that takes one token | all | all | all | all |
| Read arc (reads one token and holds it) | roll-call [17], transit [05], traffic-light [08] | transit, traffic-light | transit, traffic-light | *roll-call*, traffic-light |
| Read arc on a place of nets | roll-call [17] | | | *roll-call* |
| Reset arc (takes all, least 0) | traffic-light [08] (?1) | traffic-light (?1) | traffic-light (?1) | traffic-light, *traffic-light*, ~traffic-light |
| Reset arc with a least of 1 or more | parcel-distribution [04], kitchen [22], depot [23] | match-lengths | parcel-distribution, match-up | parcel-v, *kitchen* |
| Reset arc with a filter | kitchen [22], depot [23] | | | *kitchen*, *depot* |
| Survey arc (reads all, least 0) | roll-call [17], transit [05], shop [07] | transit, shop | transit, shop | *roll-call*, *shop* |
| Survey arc with a least of 1 or more | kitchen [22] | | | *kitchen* |
| Inhibitor arc | parcel-distribution [04], kitchen [22], depot [23], transit [05], roll-call [17] | hike, transit | hike, parcel-distribution, transit | parcel-v (?2), *kitchen*, *depot* |
| Inhibitor arc with a count above 1 | kitchen [22] | | | *kitchen* |
| Inhibitor arc with a filter | kitchen [22], depot [23] | | | *kitchen*, *depot* |
| Inhibitor arc sharing a place with another arc of its transition | kitchen [22] | | | *kitchen* |
| Weight (count above 1) on an arc that takes | kitchen [22], crew [24] | | | *kitchen* |
| Weight on a read arc | kitchen [22] | | | *kitchen* |
| Reach: the ports of a carried net an arc that takes names | trays [18], post-office [19], transit [05] | transit | transit | *trays* |
| Input arc from a subnet place's port | levels [09], workshop [12], cellar [13] | levels | levels | levels-v, *levels*, ~levels |
| A transition's arcs listed in declared order on the wire | every transcript that records a topology, all but [02–04]; ballroom [20, 21] for two arcs that take from one place | | | *ballroom* |

### 1.2 Output arcs

| Mechanic | Conformance nets (shared transcripts) | Python examples | Rust examples | Viewer |
|---|---|---|---|---|
| One output | all | all | all | all |
| Several outputs, a result to the one place its type fits (Python), or a routed enum (Rust) | | web-scrape | web-scrape | |
| Results by output arc name (Python `Results`, a Rust struct of outputs), or by position (a Rust tuple) | parcel-distribution [04], shop [07] | shop | shop (by name); parcel-distribution, match-up (tuples) | parcel-v |
| One value named for two arcs, copied unless frozen | | stats-ema | | |
| Output back to a place the transition takes from or reads | parcel-distribution [04], traffic-light [08], levels [09], transit [05], post-office (?3) | traffic-light, transit, match-lengths, levels | traffic-light, transit, parcel-distribution, match-up, levels | parcel-v, traffic-light |
| Output distribution function by arc name (Python) or `Distribution` by place (Rust) | wildlife [06] (?10), transit [05] | wildlife, transit, match-lengths, rooms | wildlife, transit | |
| Several tokens along one arc (a list) | parcel-distribution [04], shop [07], trays [18], depot [23] | shop, traffic-light, empty-list, match-lengths | shop, traffic-light, parcel-distribution, match-up | parcel-v |
| A token passed on, its id kept and the newest in its place (Python from round 5b, at the same transitions) | traffic-light, stepping-rules, levels, groups, cellar, harbour, odd-names | | levels, parcel-distribution, transit, hike | |
| A token passed on back to its own place, its id and position kept | trays [18], post-office [19], transit [05] | transit | transit | |
| A token changed: taken, and a new one put back in its place | cellar [13], couriers [16], wildlife [06] | hike, wildlife | hike, wildlife | |
| Nothing produced (an empty list or `None`) | shop [07], parcel-distribution [04] | shop, empty-list | shop, parcel-distribution | |
| Output into a subnet place's port | levels [09], groups [11], harbour [14], odd-names [15] | levels | levels | levels-v, *levels* |
| Transition with no outputs (a sink) | cellar [13], harbour [14], trays [18], post-office [19], wildlife [06], transit [05] | wildlife, transit | wildlife, transit, slow-office | |
| Transition with no inputs (a source) | | traffic-monitor | | |

### 1.3 Filters (on an arc unless the row says otherwise)

| Mechanic | Conformance nets (shared transcripts) | Python examples | Rust examples | Viewer |
|---|---|---|---|---|
| `equal` | ballroom [20, 21], kitchen [22], wildlife [06], depot [23], crew [24] | wildlife | wildlife | *ballroom*, *kitchen*, ~wildlife |
| `not_equal` | depot [23] | | | |
| `less_than` | | | | |
| `at_most` | depot [23] | | | *depot* |
| `greater_than` | depot [23], wildlife [06] | wildlife | wildlife | *depot* |
| `at_least` (the filter) | | | | |
| `one_of` | depot [23] (on an inhibitor arc) | wildlife (query only) | wildlife (query only) | *depot* |
| `all_of` (filters) | depot [23], wildlife [06] | wildlife | wildlife | *depot* |
| `absent` | depot [23] | | | *depot* |
| `present` | depot [23] | | | *depot* |
| Comparison with a net parameter | depot [23], wildlife [06] | wildlife | wildlife | *depot*, ~wildlife |
| Designer's filter of one token | depot [23], levels [09] (in the level) | hike, levels | hike, levels | hike-v, *depot* |
| Designer's filter over all | depot [23] | | | *depot* |
| Standard filter in a query over the wire | wildlife [06], depot [23] | | | ~wildlife, *depot* |
| Query that compares with a net parameter, over the wire | wildlife [06], depot [23] | | | |
| A filter's form refused over the wire (value missing, both value and parameter, equality on a real key, over all, `equal_to_input`) | wildlife [06], depot [23], couriers [16] | | | |

### 1.4 Guards

| Mechanic | Conformance nets (shared transcripts) | Python examples | Rust examples | Viewer |
|---|---|---|---|---|
| Designer's guard naming two arcs | traffic-light [08], crew [24] | traffic-light, match-lengths | traffic-light, match-up | traffic-light, *traffic-light*, ~traffic-light |
| Designer's guard naming one arc | trays [18], transit [05] | transit | transit | ~traffic-light (a broken variant) |
| Guard asking a net parameter | wildlife [06], transit [05] | wildlife, transit, rooms | wildlife, transit | *wildlife* |
| Guard asking parameters only, no arc | wildlife [06] | wildlife, rooms | wildlife | *wildlife* |
| Guard on a transition with no inputs | | | | |
| `same_key` | couriers [16], roll-call [17], crew [24] | | | *couriers*, *roll-call* |
| `same_key` beside a read arc | roll-call [17] | | | *roll-call* |
| `all_of` (guards) | crew [24] | | | |
| Guard reading a net its token carries | trays [18], transit [05] | transit | transit | |
| Guard reading a carried net's parameters | transit [05] (`can_board`) | transit | transit | |

### 1.5 The search for a binding

| Mechanic | Conformance nets (shared transcripts) | Python examples | Rust examples | Viewer |
|---|---|---|---|---|
| Two arcs that choose tokens on one place, filters telling them apart | ballroom [20, 21] (`Dance`) | | | *ballroom* |
| Two or more plain arcs on one place | ballroom [20, 21] (`Form a Set`) | | | *ballroom* |
| The search going back (a later arc or the guard refuses, so an earlier arc tries its next token) | crew [24] | | | |
| A weight sharing a place with another arc | crew [24] | | | |
| A guard passes over the oldest candidate and a later binding fires | couriers [16], crew [24] | | | |
| A transition with no binding though each arc alone has a token it accepts | crew [24] | | | |
| A filter passes over older tokens | ballroom [20], wildlife [06], depot [23] | wildlife | wildlife | |

### 1.6 Keys

| Mechanic | Conformance nets (shared transcripts) | Python examples | Rust examples | Viewer |
|---|---|---|---|---|
| Text key | wildlife [06], couriers [16], roll-call [17], ballroom [20], kitchen [22], depot [23], crew [24] | wildlife | wildlife | *wildlife*, *depot*, ~wildlife |
| Whole-number key | cellar [13], wildlife [06], depot [23] | wildlife | wildlife | *wildlife*, *depot* |
| Real-number key | depot [23] | | | *depot* |
| True/false key | crew [24] | | | |
| Key that may be absent | depot [23] | | | *depot* |
| Computed key (a function, not a field) | wildlife [06], roll-call [17] | wildlife | wildlife (every Rust key is a function) | ~levels (`parity`) |
| Key worked out from a carried net | roll-call [17] | | | |
| Query in code | | wildlife | wildlife | |
| Query over the wire | wildlife [06], levels [09], cellar [13], roll-call [17], trays [18], depot [23] | | | *wildlife*, *depot*, ~wildlife |
| Query or `distinct` addressed to a subnet's port by its pair | cellar [13] | | | ~levels |
| `distinct` | wildlife [06], cellar [13], depot [23] | wildlife | wildlife | *wildlife*, ~wildlife |
| A connection's filter (`set_filter`), and `hidden` events under it | wildlife [06], cellar [13] (an inner net, by path), depot [23] | wildlife (a drawing filter in the notebook) | | *wildlife*, *depot*, ~wildlife (filter bar) |

### 1.7 Net parameters

| Mechanic | Conformance nets (shared transcripts) | Python examples | Rust examples | Viewer |
|---|---|---|---|---|
| Declared | wildlife [06], transit [05], depot [23], levels [09] | wildlife, transit, levels, rooms | wildlife, transit, levels | *wildlife* |
| Parameters of a subnet or a carried net | transit [05] (the cabin's `seats` and `capacity`), levels [09] (`reward` per instance) | transit, levels (`reward` per instance) | transit, levels (`reward` per instance) | |
| Read by a body | transit [05], levels [09] | transit, levels, rooms | transit, levels | |
| Read by a filter | wildlife [06], depot [23] | wildlife | wildlife | ~wildlife |
| Read by a guard | wildlife [06], transit [05] | wildlife, transit, rooms | wildlife, transit | *wildlife* |
| Read by a priority | wildlife [06] | wildlife | wildlife | |
| Read by a selector | | | | |
| Changed while loaded (`set_param`, `SetNetParam`) | wildlife [06], transit [05], depot [23] | wildlife, rooms | wildlife (?7) | *wildlife* |
| An unknown or ill-typed parameter refused | transit [05] | | | |
| A transition's keyword arguments (Python `kwargs`) | | stats-ema | | |
| Load parameters of a registered factory | transit [05] (declared, with its default, in `describe`); given at `load`: slow-body Py, slow-office Rs | transit | | |

### 1.8 Transitions

| Mechanic | Conformance nets (shared transcripts) | Python examples | Rust examples | Viewer |
|---|---|---|---|---|
| Groups | groups [11] (one inside a subnet) | hike | hike | hike-v, *groups* |
| Custom selector | kitchen [22] | | | |
| Priority as a number, holding lower transitions back | roll-call [17] | traffic-monitor | | |
| Priority as a function of a token and a parameter | wildlife [06] | wildlife | wildlife | |
| Firable while waiting for a free token | roll-call [17] | | | |
| A named fire or a press refused as outranked | | | wildlife | |
| A tie-break other than first declared | depot [23] | | | |
| `per_thread` other than 1 (declared and sent; the cap is unit tests only) | workshop [12] | | | |
| Switched off and on | parcel-distribution [03], workshop [12], odd-names [15] | parcel-sorter | | *transit* |
| Switching an inner net's transition over the wire (refused) | transit [05] | | | |
| A body that fails | workshop [12], couriers [16], post-office [19], ballroom [20, 21] | | wildlife (?10), transit (?11) | *post-office* |
| A failure that stops a running net | ballroom [21] | | | |
| A failed firing's token back where it stood | workshop [12], couriers [16], post-office [19] (a token that carries a net) | | | *post-office* |
| Async body (Python) | | two-branch | | |
| Body run on a thread (Python `execution="thread"`; Rust's concurrent driver) | | | two-branch | |
| A long body watched while it runs | slow-body Py, slow-office Rs (process tests only) | | | *slow-body* |
| Controls declared on the net (`press`) | traffic-light [08] | traffic-light (?9), parcel-sorter (a `ControlSpec` map in marimo) | traffic-light | traffic-light, *traffic-light* |
| Auto-concurrency above 1, and an enabling degree above 1 | roll-call [17] (`Check the Front`) | | | |
| Enabled with degree 0, waiting for a free token: one being read | roll-call [17] (`Dismiss`), traffic-light [08], transit [05] | | | |
| Waiting for a free token: one whose own net has a firing in flight | transit [05], harbour [14] (a subnet of the carried net) | | | |
| Waiting for a free token: one an abandoned function still holds | workshop [12] (`Dry`) | | | |
| Body that keeps state between firings (to be forbidden) | | two-branch, traffic-monitor | | |

### 1.9 Places

| Mechanic | Conformance nets (shared transcripts) | Python examples | Rust examples | Viewer |
|---|---|---|---|---|
| Seeds (initial marking) | all but shop, workshop, depot (empty at load) | most | most | all |
| Port places | all but stepping-rules, ballroom, slow-body | shop, traffic-light, levels, wildlife, transit, traffic-monitor | shop, traffic-light, wildlife, transit, levels | levels-v, traffic-light |
| Exposed net | workshop [12], cellar [13], post-office [19] (also a carried net) | | | *post-office* |
| A write refused by an encapsulated net | levels [09], transit [05], post-office [19] | | traffic-light (tests only) | *post-office* |
| Subnet places | levels [09], groups [11], workshop [12], cellar [13], harbour [14], odd-names [15] | levels | levels | levels-v, *levels*, ~levels |
| Place style and token fill | traffic-light [08] | traffic-light (?9) | traffic-light | traffic-light, *traffic-light* |
| A place with no JSON form (`not_serializable`) | | | | |
| Names that hold `/`, `#`, `"` and spaces | odd-names [15] | | | |
| A net declared resettable (Rust) | | | traffic-light, hike, parcel-distribution, levels | hike-v, levels-v, parcel-v, traffic-light |

### 1.10 Nets inside nets

| Mechanic | Conformance nets (shared transcripts) | Python examples | Rust examples | Viewer |
|---|---|---|---|---|
| A token that carries a net | stepping-rules [10], harbour [14], roll-call [17], trays [18], post-office [19], transit [05] | transit | transit, two-branch (`Yard`), slow-office | *transit*, *harbour*, *trays*, *post-office*, ~transit |
| A token of the designer's type with a net in it | transit [05] | transit | transit | |
| Templates registered by name | stepping-rules, levels, roll-call, trays, post-office, transit | transit, levels | transit, levels | |
| Net stamped with a template name, not registered | groups, workshop, cellar, harbour, odd-names | | | |
| One template, instances with different parameters | levels [09] | levels | levels | |
| A net instance injected as JSON (its template's saved form) | transit [05] | | | |
| Save and restore in mid-run | | | levels, transit | |
| Nested ids and paths over the wire | transit [05], levels [09], workshop [12], cellar [13], harbour [14], odd-names [15], post-office [19] | levels, transit (paths in the log) | levels, transit | *transit*, *levels*, *harbour* |
| Body writes or takes at a carried net's ports | trays [18], post-office [19], transit [05] | transit | transit | *trays*, *post-office* |
| Body writing a carried net's private place fails | post-office [19] | | | *post-office* |
| Body moves a token it took into a carried net's port | | | | |
| A carrier's data changed by a new token that carries its net on | transit [05] (`Depart`, `Arrive`) | transit | transit | |
| A token passed on back to its own place keeps its position | | | | |
| Stepping rules (to be removed) | stepping-rules [10] (all four), transit [05] (outer first) | transit (outer first) | transit (outer first) | |
| Two levels of nesting | stepping-rules [10], harbour [14] | | | *harbour* |
| A subnet inside a carried net | harbour [14] | | | *harbour* |
| An outer net with no transitions whose carried nets fire | | | two-branch (`Yard`) | |

### 1.11 Execution

| Mechanic | Conformance nets (shared transcripts) | Python examples | Rust examples | Viewer |
|---|---|---|---|---|
| One firing (`step`) | all | most | most | all |
| Run until nothing is enabled | parcel-distribution [04], stepping-rules [10], ballroom [21] | quickstart, two-branch, hike, levels, transit | quickstart, two-branch, parcel-distribution, match-up, web-scrape, wildlife, transit, levels | *parcel-distribution* |
| Concurrent mode | | two-branch (`02_concurrent`) | two-branch | |
| Stop after n firings or a budget | | most notebooks, levels, transit, traffic-monitor | transit, levels | |
| A net that never quiesces | traffic-light [08] | traffic-light, traffic-monitor | traffic-light | traffic-light |
| Paced by a clock or a refresh | | traffic-monitor | | |
| Hosted 24/7: `start`, `idle`, an `inject` while running, `stop` | shop [07] | | | |
| Events drained in code | | levels, transit | levels | |
| Fire a transition by name in code | | | wildlife | |
| Interactive run with an inbox (`RunContext`) | | shop (`shop_day`), parcel-sorter, wildlife, rooms | | |

### 1.12 The runner and the protocol (wire only)

| Mechanic | Conformance nets (shared transcripts) | Python examples | Rust examples | Viewer |
|---|---|---|---|---|
| `describe` | all but [02]–[04], [21] | | | remote |
| `load`, with factory parameters | slow-body Py, slow-office Rs (process tests only) | | | remote |
| `get_state` and `get_place_tokens` (paged) | parcel-distribution [01, 02, 04], wildlife [06], and most others | | | all remote tests |
| `get_token` | [02], [04]–[09], [13], [15], [22], [24] | | | |
| `start` and `execution_stopped` | parcel-distribution [04], stepping-rules [10], ballroom [21]; `start` alone, hosted 24/7: shop [07] | | | test-server |
| `stop` | shop [07] | | | test-server |
| `reset`, `reloaded` | [03], [05], [09]–[11] | | | remote |
| `shutdown` | parcel-distribution [03] | | | |
| `fire` with no name, answered at its end (`wait`) | every net with a firing | | | |
| `fire` with no name, its landing told after the answer | parcel-distribution [02] | | | |
| `fire` naming a transition | parcel-distribution [02]; refused in [02], roll-call [17] | | | |
| `step`: a maximal step of several firings; with `wait`, an inline body beside one on a thread | roll-call [17] | | | |
| `load` with `threads`; `capacity` and `waiting_for_thread` in the state and in `enabled` | every load states 4; the state in [02] | | | |
| A token that says who holds it; a `failed` whose function still runs; why and since when a function is abandoned | workshop [12] (`Dry`) | | | |
| What outranks, an enabled transition or a firing in flight, in the state and in `enabled` | [06], roll-call [17] | | | |
| A priority function that failed | roll-call [17] (`Muster`) | | | |
| A body's write into a carried net told with its firing's id | [05], [18], [19] | | | |
| A `launched` with its time | every recording with a firing | | | |
| A firing in flight in the state; a held net read at once, and who holds it; a token held from the other side of a port; `held_by_firing`; the heartbeat | none: each runtime's own tests, until the harness can hold a body open (stage 3, step 9) | | | |
| `inject` at a place | [02], [06]–[08], [12], [16], [17], [18], [22]–[24] | | | test-server |
| `inject` by a port pair, by path, by nested id | cellar [13] (pair), workshop [12] (path), post-office [19] (path and id), levels [09] and transit [05] (refused) | | | *post-office* |
| `switch_on`, `switch_off`, `switched` | [03], [12], [15] | | | |
| `set_param`, `param_changed` | [05], [06], [23] | | | |
| `press`, answered at launch; refused when it cannot launch | traffic-light [08] | | | *traffic-light* |
| `get_log` | [02], [03], [05], [09], [12], [14], [15] | | | |
| `query`, `distinct`, `set_filter` | [06], [09], [13], [16]–[18], [23] | | | *wildlife*, *depot* |
| `launched`/`failed` | [12], [16], [19]–[21] | | | *post-office* |
| `mutated` (a caller's replace; no firing sends it) | | | | |
| `removed` | cellar [13] | | | |
| `hidden` | wildlife [06], cellar [13] | | | |
| `nested` (inner events) | [05], [09], [10], [12], [14], [15], [18], [19] | | | *transit*, *levels* |
| `idle` | shop [07] | | | |
| `enabled` telling only the degrees that changed | all with a firing; a degree above 1 in [17] | | | |
| `heartbeat` | | | | *slow-body* |
| Refusals | `not_loaded`, `unknown_net`, `unknown_place`, `unknown_method` [01]; `unknown_token`, `invalid_token` [02]; `unknown_transition` [02, 03]; `not_enabled` [02, 08]; `outranked` [17]; `encapsulated_net` [05, 09, 19]; `invalid_params` [05, 06, 08, 09, 15, 16, 23]; `unknown_control` [08]; in runner tests only: `not_serializable`, `waiting_for_thread`, a firing cancelled by `reset` or `load`, a request beside a running net's firing | | | |

### 1.13 Drawing (Graphviz/dot and the viewer)

| Mechanic | Conformance nets (shared transcripts) | Python examples | Rust examples | Viewer |
|---|---|---|---|---|
| The net drawn | (topology only) | most notebooks | most (`dot`) | all |
| Groups drawn as frames or boxes | groups [11] (topology) | hike (`hike_day`) | hike (tests) | hike-v, *groups* |
| Arcs drawn by symbol: circle for an inhibitor, square for all, number for a weight, diamond for a reach | | hike, traffic-light, transit, match-lengths, shop | shop, traffic-light, wildlife, transit; parcel-distribution, match-up (tests) | *kitchen*, *depot*, *shop* |
| Guard line under a transition | | traffic-light, wildlife, transit, match-lengths, rooms | traffic-light, wildlife, transit | |
| A body's parameters as `<name>` | | | transit | |
| Auto-concurrency above 1 as a `×n` row, and a tooltip for each row of a transition's box | | (unit tests only) | (unit tests only) | |
| Subnets and carried nets drawn | | levels (`levels_journey`), transit (`transit_journey`) | | levels-v, *levels*, *transit*, *harbour* |
| Several arcs on one place drawn as a fan | | | | *ballroom* |
| Graphs that are not Petri nets (relationship graph) | | stats-ema | | |
| History, replay, thumbnails | | most notebooks (Back and Forward) | | *transit*, *levels*, *harbour* |

### 1.14 Planned in later stages, not built, no example yet

- **Stage 3, firing:**
  - `fire` against `step` (a maximal step);
  - a body's note.
- **Timed transitions:** `after`, `every`, `daily_at`; a real or simulated clock and `advance`; a net that is waiting; what a save keeps. Their example is to be written then, most naturally on the parcel net, whose toy version kept this cadence by hand.
- **Stage 4, places:** capacity and minimum of a place; room reserved at launch; an output arc's most.
- **Stage 5:** quantitative places and the amounts function, with the planned example of a reaction.
- **Stage 6, nets inside nets:**
  - autonomous and driven nets, the one fair rotation;
  - the `quiescent` key;
  - a read arc on a subnet place;
  - keys declared from a carried net, as a place's declaration;
  - port directions.
- **Stage 7, definitions:** definitions as data, registered names, templates and instances as data, the JSON Schema of a type.
- **Stage 8, operations:** protocol 3 (`create`, `replace`, `discard`, `list`, `subscribe`, `remove`, `save`, `restore`, `duplicate`).
- **In `FUTURE.md`:** invocation transitions, fusion places, rates and continuous flows, hosting across machines.

## 2. Mechanics with thin cover

**Shown by exactly one net** (counting twins across libraries as one):

- **kitchen:** survey arc with a least; inhibitor arc with a count above 1; inhibitor arc sharing a place; weight on a read.
- **depot:** `not_equal`, `at_most`, `absent`, `present`, a filter over all and `one_of` on an arc; a real-number key; a key that may be absent.
- **crew:** the search going back; a weight sharing a place; an `all_of` guard; a true/false key; a transition with no binding though each arc has a token.
- **roll-call:** a read arc on a place of nets; a key worked out from a carried net; `same_key` beside a read arc; auto-concurrency above 1 and a degree above 1; a number priority, and a transition firable while it waits for a free token.
- **harbour:** a subnet inside a carried net.
- **groups:** a group inside a subnet.
- **stepping-rules:** the stepping rules take-turns and passive.
- **odd-names:** names that hold odd characters.
- **cellar:** `removed`; a filter on an inner net by path; a query by port pair.
- **ballroom:** a failure stopping a running net.
- **transit:** a reach on an arc that takes; a net instance injected as JSON; a guard reading a carried net's parameters; an inner switch refused.
- **traffic-light:** a reset arc with no least; controls and `press`; place style and fill.
- **traffic-monitor:** a source transition; three number priorities.
- **two-branch:** the concurrent mode.
- **stats-ema:** one value named for two arcs; a transition's keyword arguments; the relationship graph.
- **web-scrape:** a result routed by its type.
- **shop:** Rust wiring by struct fields (`#[derive(Inputs)]`, `#[derive(Outputs)]`); hosting 24/7, `idle` and `stop` over the wire.
- **slow-body (Py) and slow-office (Rs), one net in each library, process tests only:** `load` with factory parameters given (also the Rust runner's `owner.rs`, nets `pipeline` and `picky`); slow-office: a body's `println!` on stderr over real pipes (`process.rs` `a_session_over_real_pipes`).

**Covered by unit tests alone** (by no net above):

- Filters: `less_than`; `at_least`.
- Guards: a guard on a transition with no inputs.
- The order in which a weight's sets of tokens are tried.
- A selector reading parameters, round robin, a run's capacity in threads, and the `outranked` refusal on the wire: unit tests only (`test_priority_and_the_selector.py`, Rust `tests/priority.rs`).
- A tie-break other than first declared (also the Rust transit example's own tests).
- Python `execution="thread"`.
- The cancellation timeout.
- A token moved into a carried net's port, a net among them (Rust `carried_nets.rs`, `passing_on.rs`).
- An inhibitor arc that counts a token its own firing takes.
- Readers that overlap and takers that pass over a token being read (round 7a; Rust `readers_and_takers.rs`, `reset_and_survey_arcs.rs`, `deep_concurrent.rs`): a taker that cannot launch, a reset arc waiting for a reader, what a survey holds, the program refused on a token being read, a net a reader holds passed over. No net shows a reader in flight beside a taker: the runner fires one at a time, and the concurrent driver's examples read nothing a taker wants.
- A whole list passed on at once (Rust `PassOnAll`), and a loan compared as its token (Rust `passing_on.rs`).
- Large data shared and never copied: Python's `Shared[...]` field (`test_shared.py`). The time-series net, whose tokens hold an array, would be the place to show it.
- `heartbeat` (Python `test_runner_slow_body.py`, viewer `remote_process.rs`).
- Wiring beyond the shop's (`petritype/tests/wiring.rs`): a field filled by a net parameter (`Param`), a struct of arcs as one input position beside a plain arc and a parameter, one wiring reused by two transitions, an `Option` output field (zero or one token).
- Over the wire, in the Rust runner's tests: `not_serializable` (`owner.rs` `inject_adds_a_token_and_answers_with_its_id`, `net_names.rs` `an_inject_s_answer_names_the_place_alone`); `get_token` of a token with no JSON form, `kind: "text"` (`owner.rs`).

**A runner net in one library only, with no transcript:** `slow-body` (Python), and `slow-office` (Rust runner example `slow_bodies.rs`, process tests only).

Every other conformance net exists in both libraries, the twins agreeing (section 3).

## 3. The nets

Size is places/transitions, with inner nets and templates after a semicolon. "Only net for" names the mechanics no other net shows.

| Net (short name) | Where | Size | Mechanics shown | Only net for |
|---|---|---|---|---|
| **Conformance nets** | | | | |
| parcel-distribution | Py `tests/protocol_nets/parcel_distribution.py` + Rs `examples/parcel_distribution/net.rs`, which the example, the runner and the viewer include | 4/4 | reset arcs with leasts 2 and 1, two inhibitor arcs that hold the last truck back, two outputs by name, output back to its place, list and empty list, a port, seeds; [01]–[04] | — |
| transit (?5) | Py `examples/tokens_as_nets/transit.py` (+ `transit_journey`) + Rs `examples/transit/net.rs` | 10/13; Cabin 6/6, Deck 6/6, Pod 5/4 | read, survey, many inhibitors, take with reach, passed on to its own place, distribution, sinks, guards on the carried net and its parameters, body reads a parameter, load parameter, templates, outer-first stepping, ports in the cabin; [05] | reach on a take; net injected as JSON; guard on a carried net's parameters |
| wildlife | Py `examples/token_view_filtering/wildlife.py` (+ `wildlife_filter`) + Rs `examples/wildlife/net.rs` | 6/6 | filtered takes putting a species back changed, `equal`, `greater_than`, `all_of`, a parameter in a filter, a guard asking a parameter only, distribution (?10), text and whole keys as functions, a function priority asking a token and a parameter, query and `distinct` in code, sinks, ports; [06] | query in code (with its Rust twin) |
| shop | Py `examples/arcs_on_empty_places/shop.py` (+ `shop_day`, with an inbox) + Rs `examples/shop.rs` with `examples/shop/net.rs`, which the runner's example includes | 4/1 | a survey of all with least 0 on a place usually empty, two outputs by name (Rs: wiring structs `Pricing` and `Priced` round a library function that names no place and no arc), a list along one arc and nothing along it, ports, no seed, hosted 24/7 with `start`, `idle`, an `inject` while running and `stop`; [07] | Rust wiring by struct fields; `idle`, `stop`, 24/7 hosting |
| traffic-light | Py `examples/arcs_on_empty_places/traffic_light.py` (+ `traffic_light_junction`) + Rs `examples/traffic_light/net.rs`; also viewer `traffic_light.rs` | 3/2 | reset arc with no least (?1), a read arc of one, a guard on two arcs, a self-loop, controls, fill, never quiesces; [08] | reset arc with no least; `press`; fill |
| stepping-rules | Py `tests/protocol_nets/stepping_rules.py` + Rs runner | 6/1; Worker 2/1, Team 3/1 | all four stepping rules, two levels, registered templates; [10] | take-turns and passive stepping |
| levels | Py `examples/subnet_places/levels.py` (+ `levels_journey`), which `tests/protocol_nets/levels.py` imports, + Rs `examples/levels.rs` with `examples/levels/net.rs`, which the runner's example and the viewer's `levels.rs` include | 4/3; Level 3/3 | subnet places, arcs from and into ports, a registered template building two levels with different `reward` parameters, a body reading `reward`, a token passed on into a port (`Enter`) and a new one (`Climb`), designer's filters, a self-loop, injects refused by pair and by path, a stated run in each library; Rs: saved part of the way and loaded; [09] | template instances with different parameters |
| groups | Py + Rs runner | 3/2; Box 2/1 | groups in the net and in a subnet, output into a port; [11] | a group in a subnet |
| workshop | Py + Rs runner | 3/2; Kiln 1/0 | failing bodies whose tokens come back, a failure from a port place, an exposed net, inject by path, switch off; [12] | — |
| cellar | Py + Rs runner | 2/1; Cellar 1/0 | a take and a new token back on a subnet port, a sink, a whole key, exposed, filter and query on an inner port; [13] | `removed`; a filter on an inner net by path |
| harbour | Py + Rs runner | 2/2; Ship 2/1, Hold 2/1 | carried net holding a subnet, two levels, a sink, paths that end; [14] | a subnet inside a carried net |
| odd-names | Py + Rs runner | 2/1; Cabinet 2/1 | odd names, a subnet, switch, inject at a port; [15] | odd names |
| couriers | Py + Rs runner | 5/2 | `same_key` beside two takes, a new courier back in its place, a guard passing over the oldest, a failure whose token goes back where it stood, text keys; [16] | — |
| roll-call | Py + Rs runner | 6/4; Squad 1/0 | read arc and survey on a place of nets, a key from a carried net, `same_key` with a read arc, auto-concurrency 2 on `Check the Front`, `Dismiss`, of priority 1 with an inhibitor arc on `Calls`, taking a squad and waiting, firable, while the roll call reads them all; [17] | key from a carried net; read arcs on nets |
| trays | Py + Rs runner | 3/2; Unit 2/1 | take with reach, passed on to its own place, a guard reading the carried net, a body taking and putting at the carried net's two ports, a sink, a list; [18] | — |
| post-office | Py + Rs runner; also served by the viewer's test server | 3/2; Post 2/0, Exposed Post 2/0 | exposed and encapsulated carried nets, a body's refused write failing its firing, inject by nested id landing, take with reach, passed on to its own place; [19] | an exposed carried net; inject by nested id that lands |
| ballroom | Py + Rs runner | 3/2 | two takes on one place (filtered, and plain), arcs in declared order, failure, run stopped by failure; [20], [21] | arcs listed in declared order; a failure stopping a run |
| kitchen | Py + Rs runner | 9/7 | weights on take and read, inhibitors (count 2, filter, sharing a place), leasts 1 and 2, a reset arc with a filter, a survey with a least; [22] | weight on a read; inhibitor count and sharing; survey with a least |
| depot | Py + Rs runner | 8/7 | eight standard filter forms, a parameter in a filter (changed while loaded), a designer's filter, a filter over all, real and optional keys, reset arcs with a filter, an inhibitor with `one_of`; [23] | real key, optional key, `not_equal`, `at_most`, `absent`, `present`, over all |
| crew | Py + Rs runner | 4/2 | a weight and a take on one place with filters, the search going back, an `all_of` guard of `same_key` and a designer's guard, a guard passing over the oldest, true/false and text keys, a port; [24] | the search going back; a weight sharing a place; `all_of` guard; true/false key |
| **Runner nets in one library** | | | | |
| slow-body | Py `tests/protocol_nets/slow_body.py` only | 2/1 | a sleeping body, a load parameter | heartbeat while a Python body runs (viewer test) |
| slow-office | Rs `petritype-runner/examples/slow_bodies.rs` only | 4/1; clerk 2/1 | a carried net, a read arc whose body runs off the owner's thread beside an inner body run inline, load parameters, slow bodies, a body's `println!` on stderr | — |
| **Examples** | | | | |
| quickstart | Py `examples/quickstart.py` + Rs `quickstart.rs` (differ: arc names, a stop after 3, Rust prints dot) | 2/1 | take, output, run | — |
| hike | Py `groups/hike.py` (+ `hike_day`), Rs `hike.rs` with `hike/net.rs`, one net, which the viewer's `hike.rs` includes | 7/3 | groups, takes with designer's filters, an inhibitor arc in `Rest`, a stated run in each library | — |
| two-branch | Py `execution_modes/shared_net.py` + `01_sequential`, `02_concurrent`; Rs `execution_modes.rs` (+ `Yard` 1/0 holding two 4/3 nets) | 8/6 | sequential and concurrent, async bodies (Py), worker threads (Rs) | concurrent mode |
| web-scrape | Py `illustrations/hypothetical_web_scrape.py` + Rs `web_scrape.rs` | 5/3 | routing by type or enum; two transitions feed one place | a result routed by its type |
| parcel-sorter | Py `interactive/parcel_sorter.py` | 2/1 | switch, a declared control map with a fire control, an inbox, ports, a refresh clock | a declared control map in a notebook |
| empty-list | Py `special_cases/returning_empty_list.py` | 3/2 | list into a place of its element type, empty list, a list kept as one token in a place of lists | a list kept as one token |
| stats-ema | Py `time_series_stats/stats_net.py` | 7/5 | kwargs, one value named for two arcs, relationship graph | one value named for two arcs; `kwargs`; the relationship graph |
| traffic-monitor | Py `toy/interactive_traffic_monitor.py` (+ notebook) | 3/3 | a source, three number priorities, global state in a body, a refresh | source transition |
| match-lengths | Py `toy/match_up_tokens/01_match_lengths.py` + Rs `match_up_tokens.rs` | 3/1 | two reset arcs with a least, a guard on both, outputs back, distribution (Py) or a tuple (Rs) | — |
| rooms | Py `toy/state_machines/01_rooms.py` | 3/3 | guards asking a parameter only, distribution, `SetNetParam` | — |

**Twins that differ:**
- **shop, traffic-light, wildlife, transit, and the 14 runner conformance twins:** the same net. The differences are idiom only:
  - Rust marks places serializable, and returns a tuple (the shop a struct of outputs) where Python gives `Results`.
  - Rust's `Settle` and `Arrive` return a `Distribution` where Python uses a distribution function.
  - Rust's traffic light declares `resettable`.
- **hike** and **levels:** one net in both libraries, held to one stated run by a test in each; Rust's levels declares `resettable`.
- **match-lengths:** Python uses a distribution function; Rust returns a tuple.

## 4. Facts for tidying

- **Nets that show a single mechanic:**
  - quickstart (take and output);
  - odd-names (names);
  - slow-body and slow-office (a slow body).
- **Nets whose every mechanic another net also shows:** quickstart.
- **Clusters that overlap heavily:**
  - Levels: one net; the viewer keeps hand-made subnet nets only where a test needs a shape it lacks.
  - The one-to-many toys: empty-list.
- **Mechanics found in conformance nets only, never in an example:**
  - `same_key`;
  - weights;
  - inhibitor counts and filters;
  - most standard filters;
  - real and optional keys;
  - exposed nets;
  - subnets inside carried nets;
  - a key from a carried net.
- **The viewer's tests use real runner nets for most checks.** They never load stepping-rules, workshop, cellar or odd-names. Stepping rules are compared there only on a hand-made net.

- **Leftovers in example code**, found while the stale text was corrected on 2026-12-04 and left for the tidy:
  - Rust `wildlife` (`Settle`) and `transit` (`Board`, `Alight`, `Arrive`) return errors that cannot happen; removing them removes their error types, and the runner includes both files.
  - Rust `transit.rs` names the front vehicle at a stop as the one that boarded or alighted, which holds in its journey only.
  - Python `01_match_lengths` types its matched pair as optional though it is never missing; changing it changes the drawing.
  - Python `interactive_traffic_monitor` keeps a random generator at module level, which every net built in one process shares.

## Footnotes to `?`

1. The reset arc's empty case never fires: `Go`'s guard needs a car. Only the viewer test `empty_places.rs` `build_light(false)`, a broken variant, fires it on an empty place.
2. Unused: since the net is seeded with seven parcels, `Dispatch Last Truck` fires.
3. In post-office, `Forge`'s output back to `Posts` never lands: the firing fails by design.
4. Unused: `fine_tune` was removed.
5. transit:
   - The example's own run never instantiates `Pod`, though [05] injects one.
   - It never fires `Board Airport`, `Alight Depot`, `Depart Airport` or the Deck's `Go To Door`.
6. Unused: the wholesaler was removed.
7. Rust wildlife's `main` sets `season` on a fresh net before running it, not while it runs.
8. Unused: the unreachable error in match-lengths' body was removed.
9. The Python traffic light declares its controls and place style on the factory for the runner. The example's own scripts never use them.
10. wildlife's `Settle` only ever routes to `Wetland`, so four of its five outputs are unused. The `Err` results of the Rust `Settle` are unreachable.
11. The `Err` results of Rust transit's bodies are unreachable.
12. Unused: the viewer's `oxygen` example was removed.
13. No Python unit test was found in which a body fires its carried net. One may exist under another name.
