# Which net shows which mechanic

Every kind of case the libraries offer, against the Petri nets that contain
it: the shared conformance nets, the examples of both libraries and the
viewer's. Nets that showed nothing another net did not, or taught what the
model rules out, were removed; this file's history names them.

**What it is for** (the owner, 2026-12-04): to tidy the examples towards fewer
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
  - `[n]` is a shared transcript (Python `tests/protocol/`) that exercises the mechanic over the wire. Rust replays all 38, from its verbatim copies in `petritype-runner/tests/protocol/` and from a sibling Python checkout.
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
| Read arc (reads one token and holds it) | roll-call [17], transit [05], traffic-light [08], cellar [13] (`Inspect`, at a port) | transit, traffic-light | transit, traffic-light | *roll-call*, traffic-light |
| Read arc on a place of nets | roll-call [17] | | | *roll-call* |
| Reset arc (takes all, least 0) | traffic-light [08] (?1) | traffic-light (?1) | traffic-light (?1) | traffic-light, *traffic-light*, ~traffic-light |
| Reset arc with a least of 1 or more | parcel-distribution [04], kitchen [22], depot [23], kiln [28] | match-lengths | parcel-distribution, match-up | parcel-v, *kitchen* |
| Reset arc with a filter | kitchen [22, 30], depot [23] | | | *kitchen*, *depot* |
| Survey arc (reads all, least 0) | roll-call [17], transit [05], shop [07] | transit, shop | transit, shop | *roll-call*, *shop* |
| Survey arc with a least of 1 or more | kitchen [22, 30] | | | *kitchen* |
| Inhibitor arc | parcel-distribution [04], kitchen [22], depot [23], transit [05], roll-call [17] | hike, transit | hike, parcel-distribution, transit | parcel-v (?2), *kitchen*, *depot* |
| Inhibitor arc with a count above 1 | kitchen [22] | | | *kitchen* |
| Inhibitor arc with a filter | kitchen [22], depot [23] | | | *kitchen*, *depot* |
| Inhibitor arc sharing a place with another arc of its transition | kitchen [22] | | | *kitchen* |
| A list of more than 1 (`list_of`) on an arc that takes | kitchen [22], crew [24], kiln [28] | | | *kitchen* |
| A list of 1 (`list_of=1`), told from no list | kiln [28] (`Pack`'s `pot`), kitchen [30] (`Clear Pass`'s `plates`) | | | |
| A list on a read arc | kitchen [22] | | | *kitchen* |
| Reach: the ports of a carried net an arc that takes names | trays [18], post-office [19], transit [05] | transit | transit | *trays* |
| A reach entry that passes on, and one that states a removal alone | trays [18], transit [05]; passes on also post-office [19], kiln [28] | transit | transit | |
| A reach entry that removes and puts, swapping the token of a full place; a token with nothing to remove passed over | trays [18] (`Change Order`) | | | |
| Input arc from a subnet place's port | levels [09], workshop [12], cellar [13] | levels | levels | levels-v, *levels*, ~levels |
| A transition's arcs listed in declared order on the wire | every transcript that records a topology, all but [02–04]; ballroom [20, 21] for two arcs that take from one place | | | *ballroom* |

### 1.2 Output arcs

| Mechanic | Conformance nets (shared transcripts) | Python examples | Rust examples | Viewer |
|---|---|---|---|---|
| One output | all | all | all | all |
| Several outputs, a result along the one output arc its type fits (Python), or a routed enum (Rust) | | web-scrape | web-scrape | |
| Results by output arc name (Python `Results`, a Rust struct of outputs), or by position (a Rust tuple) | parcel-distribution [04], shop [07], kitchen [30] | shop | shop (by name); parcel-distribution, match-up (tuples) | parcel-v |
| One value named for two arcs, copied unless frozen | | stats-ema | | |
| Output back to a place the transition takes from or reads | parcel-distribution [04], traffic-light [08], levels [09], transit [05], post-office (?3) | traffic-light, transit, match-lengths, levels | traffic-light, transit, parcel-distribution, match-up, levels | parcel-v, traffic-light |
| Placement function, naming arcs by name (Python) or by handle (Rust), listed on the wire and drawn | wildlife [06] (?10), transit [05], kitchen [31] (`Line Up`, and a placement an arc's number refuses) | wildlife, transit, match-lengths, rooms | wildlife, transit | |
| Several tokens along one arc (a list) | parcel-distribution [04], shop [07], trays [18], depot [23], kiln [28] | shop, traffic-light, empty-list, match-lengths | shop, traffic-light, parcel-distribution, match-up | parcel-v |
| A token passed on, its id kept and the newest in its place (Python from round 5b, at the same transitions) | traffic-light, turns, levels, groups, cellar, harbour, odd-names | | levels, parcel-distribution, transit, hike | |
| A token passed on back to its own place, its id and position kept | trays [18], post-office [19], transit [05], kiln [28] (its id; the crate is last either way), kitchen [30] (`Taste`, two at once) | transit | transit | |
| Output arcs of one transition sharing a place, each carrying something else, their tokens arriving in the order declared or interleaved in a placement's | kitchen [30] (`Plate Up`: a token passed on, then a new one; `Taste`: two passed back), [31] (`Line Up`: soup, salad, soup) | | | |
| A token changed: taken, and a new one put back in its place | cellar [13], couriers [16], wildlife [06] | hike, wildlife | hike, wildlife | |
| Nothing produced (an empty list or `None`) | shop [07], parcel-distribution [04] | shop, empty-list | shop, parcel-distribution | |
| Output into a subnet place's port | levels [09], groups [11], harbour [14], odd-names [15] | levels | levels | levels-v, *levels* |
| Transition with no outputs (a sink) | cellar [13], harbour [14], trays [18], post-office [19], wildlife [06], transit [05], scrapyard [38] | wildlife, transit | wildlife, transit, slow-office | |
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
| Filter on `quiescent`, the key of a net a token carries: false while work is left in it, while a function of it runs and while a reservation stands there | scrapyard [38] (`Crush`) | | | |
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
| `same_key` beside a read arc | roll-call [17], kitchen [30] (`Cover`, both arcs on one place) | | | *roll-call* |
| `all_of` (guards) | crew [24] | | | |
| Guard reading a net its token carries | trays [18], transit [05] | transit | transit | |
| Guard reading a carried net's parameters | transit [05] (`can_board`) | transit | transit | |

### 1.5 The search for a binding

| Mechanic | Conformance nets (shared transcripts) | Python examples | Rust examples | Viewer |
|---|---|---|---|---|
| Two arcs that choose tokens on one place, filters telling them apart | ballroom [20, 21] (`Dance`) | | | *ballroom* |
| Two or more plain arcs on one place | ballroom [20, 21] (`Form a Set`) | | | *ballroom* |
| The search going back (a later arc or the guard refuses, so an earlier arc tries its next token) | crew [24], kitchen [30] (`Sort Fridge`, for its survey's least) | | | |
| Arcs of every kind on one place: the arcs of a number choose first whatever the order declared, a reset takes what they leave and a survey reads the rest | kitchen [30] (`Sort Fridge`: survey, reset, take; `Cover`: take and read; `Clear Pass`: take and survey) | | | |
| A weight sharing a place with another arc | crew [24] | | | |
| A guard passes over the oldest candidate and a later binding fires | couriers [16], crew [24] | | | |
| A transition with no binding though each arc alone has a token it accepts | crew [24] | | | |
| A filter passes over older tokens | ballroom [20], wildlife [06], depot [23] | wildlife | wildlife | |
| A designer's binding function deciding an arc of a number beside an arc the engine picks; `binding_function` and `chosen_by` on the wire | depot [32] (`pick`, `heaviest_pair`) | | | |
| A standard binding function, `even_shares` naming no arc, sharing a place's room between two arcs of all | depot [32] (`consolidate` into `Trailer`, capacity 4) | | | |
| A token being read left out of a binding function's candidates, the transition not waiting for it | depot [32] (`scan` reads `p1`) | | | |
| A guard after the binding function refuses, and the search goes on to the next pallet, the function asked again | depot [32] (`pick`, `C` then `D`) | | | |

### 1.6 Keys

| Mechanic | Conformance nets (shared transcripts) | Python examples | Rust examples | Viewer |
|---|---|---|---|---|
| Text key | wildlife [06], couriers [16], roll-call [17], ballroom [20], kitchen [22], depot [23], crew [24] | wildlife | wildlife | *wildlife*, *depot*, ~wildlife |
| Whole-number key | cellar [13], wildlife [06], depot [23] | wildlife | wildlife | *wildlife*, *depot* |
| Real-number key | depot [23] | | | *depot* |
| True/false key | crew [24], kitchen [30] | | | |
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
| Read by a transition function | transit [05], levels [09] | transit, levels, rooms | transit, levels | |
| Read by a filter | wildlife [06], depot [23] | wildlife | wildlife | ~wildlife |
| Read by a guard | wildlife [06], transit [05] | wildlife, transit, rooms | wildlife, transit | *wildlife* |
| Read by a priority | wildlife [06] | wildlife | wildlife | |
| Read by a selector | | | | |
| Changed while loaded (`set_param`, `SetNetParam`) | wildlife [06], transit [05], depot [23] | wildlife, rooms | wildlife (?7) | *wildlife* |
| An unknown or ill-typed parameter refused | transit [05] | | | |
| A transition's keyword arguments (Python `kwargs`) | | stats-ema | | |
| Load parameters of a registered factory | transit [05] (declared, with its default, in `describe`); given at `load`: slow-function Py, slow-office Rs | transit | | |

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
| `per_thread` other than 1 (declared and sent; the thread limit is unit tests only) | workshop [12] | | | |
| Switched off and on | parcel-distribution [03], workshop [12], odd-names [15] | parcel-sorter | | *transit* |
| Switching an inner net's transition over the wire (refused) | transit [05] | | | |
| A transition function that fails | workshop [12], couriers [16], post-office [19], ballroom [20, 21], kitchen [30] | | wildlife (?10), transit (?11) | *post-office* |
| A placement function that fails, `placement_function` | kitchen [31] (`Line Up`, a dropped salad) | | | |
| A failure that stops a running net | ballroom [21] | | | |
| Declared tries: a try that fails and the next that lands, on the default doubling wait; a due try launched by a step before anything new, and by a running net once the clock reads it | workshop [12] (`Polish`, inline, 2 tries) | | | |
| A failure that switches its transition off, the running net carrying on | workshop [12] (`Polish`) | | | |
| Batch firing: one firing that does its transition several times, refused below its least, held by its most and by the room where its tokens go; `times` told with the launch and in the log | kiln [29] (`Throw`, weights 2 and 1, a read arc that reads once, batches of 2 to 3); kitchen [30] (`Clear Pass`, a survey of the place it takes from, which limits `times`) | | | |
| Batch firing with a guard or a filter asked of each time, a minimum, tries, waiting for launch, auto-concurrency above 1, a token in use; `times` in the state of a firing reserved, in flight or between tries (unit tests only) | | | | |
| A designer's wait, a wait on a simulated clock, tries with a real-time limit or a deadline, tries in a net inside (unit tests only) | | | | |
| A failed firing's token back where it stood | workshop [12], couriers [16], post-office [19] (a token that carries a net), kitchen [30] (from three arcs on one place), [31] (a placement refused as it lands) | | | *post-office* |
| An async function: a launch with no change of `threads`, a landing, and one stopped at its limit, `failed` with no `abandoned` | workshop [12] (`Ship`, `runs` `"async"`) | two-branch | | |
| An inline transition function (any other runs on a thread, or as a task where it is async) | roll-call [17] | | | |
| Waits for its launch: reserved, then launched on request | traffic-light [08] (`Hold`), cellar [13] (`Inspect`), harbour [14] (`Settle`), post-office [19] (`Audit`), depot [32] (`scan`) | traffic-light | traffic-light | |
| A launch value read by the transition function | traffic-light [08] | traffic-light | traffic-light | |
| A transition function's note, told with its landing | traffic-light [08] (`Hold`) | traffic-light | traffic-light | |
| A reservation holding a read token, a taker waiting for it | traffic-light [08] | | | |
| A reservation counting against the auto-concurrency | traffic-light [08], post-office [19] | | | |
| A reservation of a switched-off transition: not launched, refused `not_enabled` by transition, by firing id and by a press, and standing with its room | kiln [28] (`Load`) | | | |
| One reservation cancelled, switched on or off: by `cancel` and by a cancel control | kiln [28] (`Load`) | | | |
| A long transition function watched while it runs | slow-function Py, slow-office Rs (process tests only) | | | *slow-function* |
| Controls declared on the net (`press`) | traffic-light [08], with a fire control that reserves and a `select` launch control; kiln [28], two buttons with functions of their own and a node but no action, which remove and replace a pot, and a switch, a launch and a cancel control on `Load` | traffic-light (?9), parcel-sorter (a `ControlSpec` map in marimo) | traffic-light | traffic-light, *traffic-light* |
| Auto-concurrency above 1, and an enabling degree above 1 | roll-call [17] (`Check the Front`), kitchen [30] (`Cover`, a take and a read on one place) | | | |
| Enabled with degree 0, waiting for a free token: one being read | roll-call [17] (`Dismiss`), traffic-light [08] (also a reservation's read), transit [05] | | | |
| Waiting for a free token: one whose own net has a firing in flight | transit [05], harbour [14] (a subnet of the carried net) | | | |
| Waiting for a free token: one an abandoned function still holds | workshop [12] (`Dry`) | | | |
| A transition function that keeps state between firings (to be forbidden) | | two-branch | | |

### 1.9 Places

| Mechanic | Conformance nets (shared transcripts) | Python examples | Rust examples | Viewer |
|---|---|---|---|---|
| Seeds (initial marking) | all but shop, workshop, depot (empty at load) | most | most | all |
| Port places | all but turns, ballroom, slow-function | shop, traffic-light, levels, wildlife, transit, traffic-monitor | shop, traffic-light, wildlife, transit, levels | levels-v, traffic-light |
| Exposed net | workshop [12], cellar [13], post-office [19] (also a carried net) | | | *post-office* |
| A write refused by an encapsulated net | levels [09], transit [05], post-office [19] | | traffic-light (tests only) | *post-office* |
| Subnet places | levels [09], groups [11], workshop [12], cellar [13], harbour [14], odd-names [15] | levels | levels | levels-v, *levels*, ~levels |
| Place style and token fill | traffic-light [08] | traffic-light (?9) | traffic-light | traffic-light, *traffic-light* |
| A place with no JSON form (`not_serializable`) | | | | |
| A place of two classes with the same field, told apart in JSON by the class's name | post-office [36] (a post's `Shelf`) | | | |
| Names that hold `/`, `#`, `"` and spaces | odd-names [15] | | | |
| A net declared resettable (Rust) | | | traffic-light, hike, parcel-distribution, levels | hike-v, levels-v, parcel-v, traffic-light |
| A place's capacity in the topology; `out` and `coming` in the marking | depot [23] (`Crane`), trays [18] (`Orders`, a unit's `Orders In`), kiln [28] (`Greenware`, `Kiln`, a crate's `Slots`), kitchen [30] (`Pass`) | | | |
| A place's minimum in the topology, filled by a firing | kiln [28] (`Shelf`) | | | |
| An arc of every token that leaves the rest (`left_behind`) | by room: depot [23] (`lift`); by a minimum: kiln [28] (`Sell`) | | | |
| Held back by a limit (`held_back` in the state and `enabled`), a named `fire` `not_enabled` | by room: depot [23], trays [18] in a carried net, kiln [28] (`Load` by its own reservation's room, `Pack` in a crate), kitchen [30] (`Plate Up`, two output arcs into `Pass`); by a minimum: kiln [28] (`Pack`, `Sell`) | | | |
| Room reserved by a reservation (`room_reserved` in `reserved` and the state), counted as `coming` and `out` | kiln [28] (`Load`) | | | |
| Room reserved in a carried net (`room_reserved` with `nested_id`); a token passed over for want of it | trays [18] (`Hand Over`); kiln [28] (`Pack`, a full crate passed over) | | | |
| An `inject` refused `place_full` | trays [18] (`Orders`); kiln [28] (`Greenware`, also while a reservation holds pots out) | | | |

### 1.10 Nets inside nets

| Mechanic | Conformance nets (shared transcripts) | Python examples | Rust examples | Viewer |
|---|---|---|---|---|
| A token that carries a net | turns [10], harbour [14], roll-call [17], trays [18], post-office [19], transit [05], scrapyard [38] | transit | transit, two-branch (`Yard`), slow-office | *transit*, *harbour*, *trays*, *post-office*, ~transit |
| A token of the designer's type with a net in it | transit [05] | transit | transit | |
| Templates registered by name | turns, levels, harbour, roll-call, trays, post-office, transit, kiln, scrapyard | transit, levels | transit, levels | |
| Net stamped with a template name, not registered | groups, workshop, cellar, odd-names | | | |
| One template, instances with different parameters | levels [09] | levels | levels | |
| A net instance injected as JSON (its template's saved form) | transit [05], post-office [36] | | | |
| Save and restore in mid-run | | | levels, transit | |
| Nested ids and paths over the wire | transit [05], levels [09], workshop [12], cellar [13], harbour [14], odd-names [15], post-office [19], scrapyard [38] | levels, transit (paths in the log) | levels, transit | *transit*, *levels*, *harbour* |
| A transition function writes or takes at a carried net's ports | trays [18], post-office [19], transit [05] | transit | transit | *trays*, *post-office* |
| A transition function writing a carried net's private place fails | post-office [19] | | | *post-office* |
| A transition function moves a token its firing took into a carried net's port | trays [18], post-office [19], transit [05] | transit | transit | |
| A carrier's data changed by a new token that carries its net on | transit [05] (`Depart`, `Arrive`) | transit | transit | |
| A token passed on back to its own place keeps its position | | | | |
| Turns, and a place whose nets are driven | turns [10], transit [05] (turns), levels [09] (turns) | transit (turns) | transit (turns) | |
| Two levels of nesting | turns [10], harbour [14] | | | *harbour* |
| A subnet inside a carried net | harbour [14] | | | *harbour* |
| A reservation in a carried net's subnet, launched by nested id | harbour [14] | | | |
| A carrier moved with a reservation standing in its nets (`Sail`), then consumed by an arc that cancels what is reserved (`Scrap`), the cancel told before the landing | harbour [14] | | | |
| A net a reservation took: read at once with its holder, an inject refused until the launch lands | post-office [19] | | | |
| An outer net with no transitions whose carried nets fire | | | two-branch (`Yard`) | |

### 1.11 Execution

| Mechanic | Conformance nets (shared transcripts) | Python examples | Rust examples | Viewer |
|---|---|---|---|---|
| One firing (`fire`) | all | most | most | all |
| Run until nothing is enabled | parcel-distribution [04], turns [10], ballroom [21] | quickstart, two-branch, hike, levels, transit | quickstart, two-branch, parcel-distribution, match-up, web-scrape, wildlife, transit, levels | *parcel-distribution* |
| Concurrent mode | | two-branch (`02_concurrent`) | two-branch | |
| Stop after n firings or a budget | | most notebooks, levels, transit | transit, levels | |
| A net that never comes to rest | traffic-light [08] | traffic-light, traffic-monitor | traffic-light | traffic-light |
| A run that stops waiting for a launch | traffic-light [08] | | | |
| Run from a notebook's refresh, each tick a run to an instant on the net's clock | | traffic-monitor | | |
| Hosted 24/7: `start`, `idle`, an `inject` while running, `stop` | shop [07] | | | |
| Events drained in code | | levels, transit | levels | |
| Fire a transition by name in code | | | wildlife | |
| Interactive run with an inbox (`RunContext`) | | shop (`shop_day`), parcel-sorter, wildlife, rooms | | |

### 1.12 The runner and the protocol (wire only)

| Mechanic | Conformance nets (shared transcripts) | Python examples | Rust examples | Viewer |
|---|---|---|---|---|
| `describe` | all but [02]–[04], [21], [26], [27], [29], [31], [33]–[38] | | | remote |
| `load`, with factory parameters | slow-function Py, slow-office Rs (process tests only) | | | remote |
| `get_state` and `get_place_tokens` (paged) | parcel-distribution [01, 02, 04], wildlife [06], and most others | | | all remote tests |
| `get_token` | [02], [04]–[09], [13], [15], [22], [24], [30], [36] | | | |
| `start` and `execution_stopped` | parcel-distribution [04], levels [09], turns [10], ballroom [21], traffic-light [08] and bakery [27] (`waiting`); `start` alone, hosted 24/7: shop [07]; `transition_failed` for a host's `launch` that fails while the net runs, after a host's `cancel` of the run's reservation that stopped nothing: workshop [12] (`Pack`, 24/7) | | | test-server |
| `stop` | shop [07], workshop [12] | | | test-server |
| `reset`, `reloaded` | [03], [05], [09]–[12], [14], [19], [31] | | | remote |
| `shutdown` | parcel-distribution [03], scrapyard [38] | | | |
| `fire` with no name, answered at its end (`wait`) | every net with a firing | | | |
| `fire` with no name, its landing told after the answer | parcel-distribution [02]; in the exchange of a later request, scrapyard [38] (`Remove radio`) | | | |
| `fire` naming a transition | parcel-distribution [02]; refused in [02], roll-call [17] | | | |
| `step`: a maximal step of several firings; with `wait`, an inline transition function beside one on a thread; a reservation beside a launch | roll-call [17]; traffic-light [08] (a reservation) | | | |
| `load` with `threads`; `threads` and `waiting_for_thread` in the state and in `enabled` | every load states 4; the state in [02] | | | |
| A token that says who holds it; a `failed` whose function, abandoned, has not returned; why and since when a function is abandoned; the error an abandoned function ends with, as `function_returned`'s `error` | workshop [12] (`Dry`, and a cracked pot whose function panics once abandoned) | | | |
| What outranks, an enabled transition or a firing in flight, in the state and in `enabled` | [06], roll-call [17] | | | |
| A priority function that failed | roll-call [17] (`Muster`) | | | |
| A binding function that failed, `binding_failed`, and a `fire` meeting it answered `net_function_failed`; a guard that failed, `enabling_failed` | depot [32] (`pick`, `send_back`) | | | |
| A transition function's write into a carried net told with its firing's id | [05], [18], [19] | | | |
| A `launched` with its time | every recording with a firing | | | |
| A firing reserved in the state; a token's `held_by` with `reserved` | traffic-light [08], cellar [13] | | | |
| A held net read at once, and who holds it; `held_by_firing` | post-office [19] | | | |
| A token held from the other side of a port | cellar [13] | | | |
| A firing in flight in the state; requests answered while a transition function runs | scrapyard [38] (`Remove radio`, in the car) | | | |
| `reserved`; a `fire`, `step` or `press` answer listing `reserved` | [08], [13], [14], [19], [38] | | | |
| `launch` by transition; `launched` with no tokens, and with `launch_value` for a value | [08] (with a value), [13], [19], [28] (also by firing id) | | | |
| `cancel` by firing id; its answer, the firing with its end | kiln [28] | | | |
| `launch` by `nested_id`; by path | harbour [14]; scrapyard [38] | | | |
| `inject` at a place | [02], [06]–[08], [12], [15]–[18], [22]–[26], [28]–[32], [38] | | | test-server |
| `inject` by a port pair, by path, by nested id | cellar [13] (pair), workshop [12] and scrapyard [38] (path), post-office [19, 36] (path and id), levels [09] and transit [05] (refused) | | | *post-office* |
| `switch_on`, `switch_off`, `switched` | [02], [03], [05], [08], [12], [15], [28] (also by a switch control) | | | |
| `set_param`, `param_changed` | [05], [06], [23], [25], [26] | | | |
| `press`, answered at launch; one that reserves; a launch control; refused when it cannot launch | traffic-light [08]; kiln [28] (a launch control refused `not_enabled`, a cancel control) | | | *traffic-light* |
| `get_log` | [02], [03], [05], [09], [12], [14], [15], [25], [26], [29] | | | |
| `query`, `distinct`, `set_filter` | [06], [09], [13], [16]–[18], [23] | | | *wildlife*, *depot* |
| `launched`/`failed` | [12], [14], [16], [19] (also a cancelled reservation), [20], [21], [26], [28] (reservations cancelled), [30], [31] | | | *post-office* |
| `mutated` (a replacement; no firing sends it) | kiln [28] (a control's replace) | | | |
| `removed` | transit [05], trays [18], kiln [28] | | | |
| `hidden` | wildlife [06], cellar [13] | | | |
| `nested` (inner events) | [05], [09], [10], [12], [14], [15], [17]–[19], [28], [38] | | | *transit*, *levels* |
| `idle` | shop [07], workshop [12] | | | |
| `enabled` telling only the degrees that changed | all with a firing; a degree above 1 in [17] | | | |
| `heartbeat` | | | | *slow-function* |
| Refusals | `not_loaded`, `unknown_net`, `unknown_place`, `unknown_method` [01]; `unknown_token`, `invalid_token` [02]; `unknown_transition` [02, 03, 07]; `not_enabled` [02, 08, 18, 23, 28–30]; `not_due` [25]; `due_first` [12, 25]; `outranked` [17, 25]; `function_still_running` [12]; `encapsulated_net` [05, 09, 19]; `invalid_params` [05–09, 15, 16, 23, 27]; `unknown_control` [08]; `not_reserved` [08, 28]; `held_by_firing` [19, 33]; `place_full` [18, 28]; `below_minimum` [28]; `tokens_being_read` [28]; several reasons in one refusal (`data.also`) [28, 33]; `net_function_failed` [32]; `overtaken` [07]; in no recording, each runtime's own tests: `load_failed`, `not_serializable`, `carrier_busy`, `net_held`, `waiting_for_thread`, `thread_unavailable`, `no_spawner`, `wait_would_block`, `clock_not_simulated`, `unsupported`, `internal`, a launched firing cancelled by `reset` or `load`, a request beside a running net's firing | | | |

### 1.13 Drawing (Graphviz/dot and the viewer)

| Mechanic | Conformance nets (shared transcripts) | Python examples | Rust examples | Viewer |
|---|---|---|---|---|
| The net drawn | (topology only) | most notebooks | most (`dot`) | all |
| Groups drawn as frames or boxes | groups [11] (topology) | hike (`hike_day`) | hike (tests) | hike-v, *groups* |
| Arcs drawn by symbol: circle for an inhibitor, square for all, number for a weight, diamond for a reach | | hike, traffic-light, transit, match-lengths, shop | shop, traffic-light, wildlife, transit; parcel-distribution, match-up (tests) | *kitchen*, *depot*, *shop* |
| Guard line under a transition | | traffic-light, wildlife, transit, match-lengths, rooms | traffic-light, wildlife, transit | |
| The net parameters a transition function reads, as `<name>` | | | transit | |
| Auto-concurrency above 1 as a `×n` row, and a tooltip for each row of a transition's box | | (unit tests only) | (unit tests only) | |
| Subnets and carried nets drawn | | levels (`levels_journey`), transit (`transit_journey`) | | levels-v, *levels*, *transit*, *harbour* |
| Several arcs on one place drawn as a fan | | | | *ballroom* |
| Graphs that are not Petri nets (relationship graph) | | stats-ema | | |
| History, replay, thumbnails | | most notebooks (Back and Forward) | | *transit*, *levels*, *harbour* |

### 1.14 Time

| Mechanic | Conformance nets (shared transcripts) | Python examples | Rust examples | Viewer |
|---|---|---|---|---|
| A simulated clock that stands still, named at `load` or given as the net is built; `advance` told by `clock`, then `enabled` | bakery [25]–[27] (at `load`) | traffic-monitor (built so) | web-scrape (built so) | bakery (Advance), *bakery* |
| Timings `after`, `every` with an anchor, `daily_at` at an offset, a designer's; `enabled_since`, `due`, `next_due` | bakery [25] | | | bakery, *bakery* |
| A cadence: `every` with no anchor, on the grid from the epoch | | traffic-monitor (`AutoSample`, a source, every 5 min) | web-scrape (`Scrape`, every 2 s) | |
| A timing drawn as a row of its transition's box (`every 5min`), a deadline as `lands by` | bakery [25] (its topology) | traffic-monitor | web-scrape | bakery, *bakery* |
| A length parameter in a timing, changed while loaded, moving `due` from the same start | bakery [25] (`rising`) | | | |
| `not_due`; `advance` refused `due_first`; a timed transition outranked before it is due | bakery [25] | | | bakery (a refused Advance told in words) |
| Due order in a `step`; `due_at` in `reserved`, `launched` and the log | bakery [25], [27] (`Open` waits for its launch) | | | bakery (the inspector), *bakery* |
| A transition function that reads its firing's `due_at` | | traffic-monitor (each reading stamped with it) | web-scrape (each scrape stamped with it) | |
| A net-time deadline: `deadline_at`; a firing failed `deadline_passed`, its token put back; a deadline no clock keeps failing its firing at the launch, `net_function` | bakery [26] (`Proof`) | | | bakery |
| A transition function held open until another lets it go, in one step | bakery [26] (`Proof`, `Ring`) | | | |
| A run to `until` through several due instants on a clock that stands still; `start {until}` refused, `until_reached`, `waiting` for the clock with `next_due` | bakery [27] | traffic-monitor | web-scrape | |
| The real clock read from a source of its own (`ManualTime`), which a transition function moves past its firing's real-time limit | workshop [12] (`Dry`) | | | |
| A recheck of external state due on the clock, not while its transition is switched off | bakery [35] (`Look`) | | | |
| A clock that moves, `set_clock_rate`, a run woken when something is due | none: each runtime's own tests | | | bakery (a clock rate control; Activate sleeps until due) |
| A deadline reached while a transition function is held open across requests; its abandonment and its return | none: each runtime's own tests | | | |

### 1.15 Planned in later stages, not built, no example yet

- **Stage 8:** what a save keeps of time and of reservations.
- **Stage 4, places:** the viewer's drawing of limits; which further limit mechanics get a recording.
- **The binding function and stage 5:** quantitative places, with the planned example of a reaction.
- **Stage 6, nets inside nets:**
  - keys declared from a carried net, as a place's declaration;
  - port directions.
- **Stage 7, definitions:** definitions as data, registered names, templates and instances as data, the JSON Schema of a type.
- **Stage 8, operations:** `create`, `replace`, `discard`, `list`, `subscribe`, `remove`, `save`, `restore`, `duplicate` on the wire.
- **In `FUTURE.md`:** invocation transitions, fusion places, rates and continuous flows, hosting across machines.

## 2. Mechanics with thin cover

**Shown by exactly one net** (counting twins across libraries as one):

- **kitchen:** survey arc with a least; inhibitor arc with a count above 1; inhibitor arc sharing a place; weight on a read; arcs of every kind on one place; output arcs sharing a place; a batch whose survey limits `times`; a placement interleaving two arcs into one place.
- **depot:** `not_equal`, `at_most`, `absent`, `present`, a filter over all and `one_of` on an arc; a real-number key; a key that may be absent; an arc of every token that fills a place with a capacity and leaves the rest; a designer's binding function and `even_shares`; a binding function and a guard that fail.
- **trays:** room reserved and `held_back` at a port of a carried net.
- **kiln:** a minimum, filled by a firing, holding arcs back and leaving tokens behind; a second firing held back by a reservation's room; a token passed over for want of room in its net; `place_full` while a reservation holds tokens out; a control's remove, refused by a minimum, and replace; a reservation a switched-off transition does not launch, and one cancelled by `cancel` and by a press.
- **crew:** a weight sharing a place; an `all_of` guard; a transition with no binding though each arc has a token.
- **bakery:** everything in 1.14 that a recording shows.
- **roll-call:** a read arc on a place of nets; a key worked out from a carried net; a number priority, and a transition firable while it waits for a free token; a `step` of several firings; an inline transition function.
- **harbour:** a subnet inside a carried net; `launch` by `nested_id`.
- **scrapyard:** requests answered while a transition function runs, and its firing in flight in the state; the key `quiescent`; `launch` by path.
- **groups:** a group inside a subnet.
- **turns:** the turns of a place's tokens, and a driven net.
- **odd-names:** names that hold odd characters.
- **cellar:** a filter on an inner net by path; a query by port pair; a token held from the other side of a port.
- **ballroom:** a failure stopping a running net.
- **transit:** a reach on an arc that takes; a net instance injected as JSON; a guard reading a carried net's parameters; an inner switch refused.
- **traffic-light:** a reset arc with no least; controls and `press`; place style and fill; a launch value and a launch control; a transition function's note; `not_reserved`; a run stopping `waiting_for_launch`; a step that reserves beside a launch.
- **post-office:** a held net read, and `held_by_firing`; a reservation cancelled by `reset`; a place of two classes with the same field.
- **traffic-monitor:** a source transition; three number priorities.
- **two-branch:** the concurrent mode.
- **stats-ema:** one value named for two arcs; a transition's keyword arguments; the relationship graph.
- **web-scrape:** a result routed by its type.
- **shop:** Rust wiring by struct fields (`#[derive(Inputs)]`, `#[derive(Outputs)]`); hosting 24/7, `idle` and `stop` over the wire.
- **slow-function (Py) and slow-office (Rs), one net in each library, process tests only:** `load` with factory parameters given (also the Rust runner's `owner.rs`, nets `pipeline` and `picky`); slow-office: a transition function's `println!` on stderr over real pipes (`process.rs` `a_session_over_real_pipes`).

**Covered by unit tests alone** (by no net above):

- Filters: `less_than`; `at_least`.
- Guards: a guard on a transition with no inputs.
- The order in which a weight's sets of tokens are tried.
- A selector reading parameters, round robin, a run's thread limit: unit tests only (`test_priority_and_the_selector.py`, Rust `tests/priority.rs`).
- A tie-break other than first declared (also the Rust transit example's own tests).
- A net moved into a carried net's port (Rust `carried_nets.rs`, `passing_on.rs`).
- A read arc that reads a whole subnet (Rust `a_read_arc_names_a_whole_subnet.rs`, and over the wire `a_read_arc_names_a_whole_subnet_on_the_wire.rs`).
- An inhibitor arc that counts a token its own firing takes.
- Takers that pass over a token being read (Rust `readers_and_takers.rs`, `reset_and_survey_arcs.rs`, `deep_concurrent.rs`): a taker that cannot launch, a reset arc waiting for a reader, what a survey holds, the program refused on a token being read, a net a reader holds passed over. Roll-call [17] has two readers of one token in flight at once; no net has a reader in flight beside a taker.
- A whole list passed on at once (Rust `PassOnAll`), and a loan compared as its token (Rust `passing_on.rs`).
- A placement's order into one place against results by position and by name (Rust `output_arcs_sharing_a_place.rs`, the search property `place_limits_reset_arc_truncation`).
- Large data shared and never copied: Python's `Shared[...]` field (`test_shared.py`). The time-series net, whose tokens hold an array, would be the place to show it.
- `heartbeat` (Python `test_runner_slow_function.py`, viewer `remote_process.rs`).
- Wiring beyond the shop's (`petritype/tests/wiring.rs`): a field filled by a net parameter (`Param`), a struct of arcs as one input position beside a plain arc and a parameter, one wiring reused by two transitions, an `Option` output field (zero or one token).
- Over the wire, in the Rust runner's tests: `not_serializable` (`owner.rs` `inject_adds_a_token_and_answers_with_its_id`, `net_names.rs` `an_inject_s_answer_names_the_place_alone`); `get_token` of a token with no JSON form, `kind: "text"` (`owner.rs`).

**A runner net in one library only, with no transcript:** `slow-function` (Python), and `slow-office` (Rust runner example `slow_functions.rs`, process tests only).

Every other conformance net exists in both libraries, the twins agreeing (section 3).

## 3. The nets

Size is places/transitions, with inner nets and templates after a semicolon. "Only net for" names the mechanics no other net shows.

| Net (short name) | Where | Size | Mechanics shown | Only net for |
|---|---|---|---|---|
| **Conformance nets** | | | | |
| parcel-distribution | Py `tests/protocol_nets/parcel_distribution.py` + Rs `examples/parcel_distribution/net.rs`, which the example, the runner and the viewer include | 4/4 | reset arcs with leasts 2 and 1, two inhibitor arcs that hold the last truck back, two outputs by name, output back to its place, list and empty list, a port, seeds; [01]–[04] | — |
| transit (?5) | Py `examples/tokens_as_nets/transit.py` (+ `transit_journey`) + Rs `examples/transit/net.rs` | 10/17; Cabin 7/6, Deck 7/6, Pod 6/4 | read, survey, many inhibitors, take with reach, passed on to its own place, a placement function, sinks, guards on the carried net and its parameters, a transition function reads a parameter, load parameter, templates, turns, with a "go on" token that a transition of the lowest priority puts into a cabin, ports in the cabin; [05] | reach on a take; net injected as JSON; guard on a carried net's parameters |
| wildlife | Py `examples/token_view_filtering/wildlife.py` (+ `wildlife_filter`) + Rs `examples/wildlife/net.rs` | 6/6 | filtered takes putting a species back changed, `equal`, `greater_than`, `all_of`, a parameter in a filter, a guard asking a parameter only, a placement function (?10), text and whole keys as functions, a function priority asking a token and a parameter, query and `distinct` in code, sinks, ports; [06] | query in code (with its Rust twin) |
| shop | Py `examples/arcs_on_empty_places/shop.py` (+ `shop_day`, with an inbox) + Rs `examples/shop.rs` with `examples/shop/net.rs`, which the runner's example includes | 4/1 | a survey of all with least 0 on a place usually empty, two outputs by name (Rs: wiring structs `Pricing` and `Priced` round a library function that names no place and no arc), a list along one arc and nothing along it, ports, no seed, hosted 24/7 with `start`, `idle`, an `inject` while running and `stop`; [07] | Rust wiring by struct fields; `idle`, `stop`, 24/7 hosting |
| traffic-light | Py `examples/arcs_on_empty_places/traffic_light.py` (+ `traffic_light_junction`) + Rs `examples/traffic_light/net.rs`; also viewer `traffic_light.rs` | 4/3 | reset arc with no least (?1), a read arc of one, a guard on two arcs, a self-loop, controls, fill, never comes to rest, a read that waits for its launch, a launch value, a launch control, `not_reserved`, a run stopping `waiting_for_launch`, a step that reserves beside a launch; [08] | reset arc with no least; `press`; fill; a launch value; a launch control; `not_reserved`; a run stopping for a launch; a step reserving beside a launch |
| turns | Py `tests/protocol_nets/turns.py` + Rs runner | 5/1; Worker 2/1, Team 3/1 | turns of two nets in one place, of two levels, a driven place, registered templates; [10] | the turns of a place's tokens; a driven net |
| levels | Py `examples/subnet_places/levels.py` (+ `levels_journey`), which `tests/protocol_nets/levels.py` imports, + Rs `examples/levels.rs` with `examples/levels/net.rs`, which the runner's example and the viewer's `levels.rs` include | 4/3; Level 4/3 | subnet places, arcs from and into ports, a registered template building two levels with different `reward` parameters, a transition function reading `reward`, a token passed on into a port (`Enter`) and a new one (`Climb`), designer's filters, a self-loop, a token at a port (`Gate`) that says who waits, an inhibitor arc and a read arc on a port (`Climb`), injects refused by pair and by path, a stated run in each library; Rs: saved part of the way and loaded; [09] | template instances with different parameters |
| groups | Py + Rs runner | 3/2; Box 2/1 | groups in the net and in a subnet, output into a port; [11] | a group in a subnet |
| workshop | Py + Rs runner | 8/7; Kiln 1/0 | failing transition functions whose tokens come back, a failure from a port place, an exposed net, inject by path, switch off, the real clock on a source of its own, `Dry`'s function abandoned past its limit and, for a cracked pot, panicking once abandoned, told as `function_returned`'s `error`, a firing tried again and a failure that switches its transition off; `Ship`, an async function (`runs` `"async"`): a launch with no change of `threads`, a landing, and a lost pot stopped at its limit, `failed` with no `abandoned`; [12] | declared tries; a failure that switches a transition off; an async function; an abandoned function's late error |
| cellar | Py + Rs runner | 2/2; Cellar 1/0 | a take and a new token back on a subnet port, a read arc at a port that waits for its launch, a sink, a whole key, exposed, filter and query on an inner port; [13] | a filter on an inner net by path; a token held from the other side of a port |
| harbour | Py + Rs runner | 2/2; Ship 2/1, Hold 2/1 | carried net holding a subnet, two levels, a sink, paths that end, a deep step launching `Stow` in the carried net and one reserving `Settle` in its subnet, launched by nested id, and a second voyage that moves the ship with `Settle` reserved and scraps it through an arc that `cancels_reserved`; [14]. Deep steps that launch are also in [05], [09], [10], [15], [18], none into a subnet inside a carried net | a subnet inside a carried net; `launch` by `nested_id` |
| odd-names | Py + Rs runner | 2/1; Cabinet 2/1 | odd names, a subnet, switch, inject at a port; [15] | odd names |
| couriers | Py + Rs runner | 5/2 | `same_key` beside two takes, a new courier back in its place, a guard passing over the oldest, a failure whose token goes back where it stood, text keys; [16] | — |
| roll-call | Py + Rs runner | 6/4; Squad 1/0 | read arc and survey on a place of nets, a key from a carried net, `same_key` with a read arc, auto-concurrency 2 on `Check the Front`, `Dismiss`, of priority 1 with an inhibitor arc on `Calls`, taking a squad and waiting, firable, while the roll call reads them all; [17] | key from a carried net; read arcs on nets |
| trays | Py + Rs runner | 3/2; Unit 2/1 | take with reach, passed on to its own place, a guard reading the carried net, a transition function passing an order into one of the carried net's ports and taking from the other, a sink, a list, capacity 1 on its port and the unit's, room reserved and held back in the carried net, `place_full`; [18] | room at a port of a carried net |
| post-office | Py + Rs runner; also served by the viewer's test server | 3/3; Post 3/0, Exposed Post 3/0 | exposed and encapsulated carried nets, a transition function's refused write failing its firing, inject by nested id landing, take with reach, passed on to its own place, a held net read, `held_by_firing`, a reservation cancelled by `reset`, a port of two classes with the same field; [19], [33], [36] | an exposed carried net; inject by nested id that lands; a held net read; `held_by_firing`; a reservation cancelled by `reset`; a refused write that tells its token, the net's definition and the firing that holds the net, in that order |
| ballroom | Py + Rs runner | 3/2 | two takes on one place (filtered, and plain), arcs in declared order, failure, run stopped by failure; [20], [21] | arcs listed in declared order; a failure stopping a run |
| kitchen | Py + Rs runner | 17/13 | weights on take and read, inhibitors (count 2, filter, sharing a place), leasts 1 and 2, reset arcs with a filter, surveys with a least; a survey, a reset and a take on one place, the search going back for the survey, a failure putting them back; a take and a read on one place paired by `same_key`, auto-concurrency 3; a token passed on and a new one into `Pass`, capacity 3, held back for room; two passed back; a batch of 1 to 3 whose survey limits `times`; true/false keys; two soups and a salad passed on into `Counter` by a placement function, interleaved, one refused for a soup left out, and one failing as the placement function's for a dropped salad; [22], [30], [31] | weight on a read; inhibitor count and sharing; survey with a least; arcs of every kind on one place; output arcs sharing a place; a survey limiting a batch; a placement interleaving two arcs into one place |
| depot | Py + Rs runner | 16/11 | eight standard filter forms, a parameter in a filter (changed while loaded), a designer's filter, a filter over all, real and optional keys, reset arcs with a filter, an inhibitor with `one_of`, a capacity of 5 on `Crane` that `lift` fills, leaving the rest, then is held back by; `pick`'s binding function and guard, a parcel `scan` reads left out, `consolidate`'s even shares into `Trailer`, capacity 4, a binding function and a guard that fail; [23], [32] | real key, optional key, `not_equal`, `at_most`, `absent`, `present`, over all; a take-all limited by room; binding functions; a binding function and a guard that fail |
| crew | Py + Rs runner | 4/2 | a weight and a take on one place with filters, the search going back, an `all_of` guard of `same_key` and a designer's guard, a guard passing over the oldest, true/false and text keys, a port; [24] | a weight sharing a place; `all_of` guard |
| bakery | Py + Rs runner; also the viewer's example `bakery`, in process, and its stand-in server | 12/7 | the four timings, two length parameters, a guard that reads external state, asked again every 12 hours, a priority over timed transitions, a timed transition that waits for its launch, a net-time deadline, a transition function on a thread held until an inline one lets it go, exposed; [25]–[27], [35] | timed transitions; a net-time deadline; runs by the clock; a recheck |
| kiln | Py + Rs runner | 9/8; crate 1/0 | capacities 6 and 3, a minimum of 2 that a firing fills, a crate's capacity of 2, a weight of 2 that waits for its launch with auto-concurrency 2, reset arcs with a least of 1, a take with a reach that passes on, passed on to its own place, a full crate passed over, held back by its own reservation's room, by room in a crate and by a minimum, `left_behind` by a minimum, `place_full` while pots are out, a port, two button controls with functions of their own on `Shelf`, which remove and replace a pot, and a switch, a launch and a cancel control on `Load`, a batch transition `Throw` that takes two lumps a time, reads the wheel once and throws a pot a time, 2 to 3 times, and `Inspect`, which takes an inspector from a port, reads a pot of the shelf and waits for its launch, four firings at most at a time; a quantitative place `Glaze`, and `Thin` and `Thin Rechecked`, whose output arc leaves its amount to the function with its most read from the parameter `load`, once with `recheck_limits_when_landing`; [28], [29] | batch firing; a minimum; a second firing held back by a reservation's room; a token passed over for want of room in its net; a control's remove and replace; a switched-off reservation not launched; one reservation cancelled; a refused write that tells a place's limit and then each firing that reads the token |
| scrapyard | Py + Rs runner | 2/2; Car 2/2 | a car, a net that a token carries, whose `Remove radio` runs on a thread until `Open the gate` of the net around lets it go, and whose `Drain oil` waits for its launch; `Crush`, which takes a car by the key `quiescent`; a registered template, a port in the car and one beside it, exposed, sinks; [38] | requests answered while a transition function runs; the key `quiescent`; `launch` by path |
| **Runner nets in one library** | | | | |
| slow-function | Py `tests/protocol_nets/slow_function.py` only | 2/1 | a sleeping transition function, a load parameter | heartbeat while a Python transition function runs (viewer test) |
| slow-office | Rs `petritype-runner/examples/slow_functions.rs` only | 4/1; clerk 2/1 | a carried net, a read arc whose transition function runs off the owner's thread beside an inner one run inline, load parameters, slow transition functions, a `println!` on stderr | — |
| **Examples** | | | | |
| quickstart | Py `examples/quickstart.py` + Rs `quickstart.rs` (differ: arc names, a stop after 3, Rust prints dot) | 2/1 | take, output, run | — |
| hike | Py `groups/hike.py` (+ `hike_day`), Rs `hike.rs` with `hike/net.rs`, one net, which the viewer's `hike.rs` includes | 7/3 | groups, takes with designer's filters, an inhibitor arc in `Rest`, a stated run in each library | — |
| two-branch | Py `execution_modes/shared_net.py` + `01_sequential`, `02_concurrent`; Rs `execution_modes.rs` (+ `Yard` 1/0 holding two 4/3 nets) | 8/6 | sequential and concurrent, async transition functions (Py), worker threads (Rs) | concurrent mode |
| web-scrape | Py `illustrations/hypothetical_web_scrape.py` + Rs `web_scrape.rs` | 5/3 | routing by type or enum; two transitions feed one place; Rs: `Scrape` every 2 s on a clock that stands still, a run to `until`, each scrape stamped with its `due_at` | a result routed by its type |
| parcel-sorter | Py `interactive/parcel_sorter.py` | 2/1 | switch, a declared control map with a fire control, an inbox, ports, a refresh clock | a declared control map in a notebook |
| empty-list | Py `special_cases/returning_empty_list.py` | 3/2 | list into a place of its element type, empty list, a list kept as one token in a place of lists | a list kept as one token |
| stats-ema | Py `time_series_stats/stats_net.py` | 7/5 | kwargs, one value named for two arcs, relationship graph | one value named for two arcs; `kwargs`; the relationship graph |
| traffic-monitor | Py `toy/interactive_traffic_monitor.py` (+ notebook, a half-hour watch in the gallery) | 3/3 | a source every 5 min on a clock that stands still, runs to `until`, each reading stamped with its `due_at`, three number priorities, a refresh | source transition |
| match-lengths | Py `toy/match_up_tokens/01_match_lengths.py` + Rs `match_up_tokens.rs` | 3/1 | two reset arcs with a least, a guard on both, outputs back, a placement function (Py) or a tuple (Rs) | — |
| rooms | Py `toy/state_machines/01_rooms.py` | 3/3 | guards asking a parameter only, a placement function, `SetNetParam` | — |

**Twins that differ:**
- **shop, traffic-light, wildlife, transit, and the runner conformance twins:** the same net. The differences are idiom only:
  - Rust marks places serializable, and returns a tuple (the shop a struct of outputs) where Python gives `Results`.
  - Rust's `Settle` and `Arrive` return what their placement functions are handed, the habitat or the destination beside the token, where Python's transition functions return the token and its placement function reads its destination.
  - Rust's `Line Up` hands each dish on beside its name, since a `PassOn` holds nothing of its token for the placement function to read.
  - Rust's traffic light declares `resettable`.
- **hike** and **levels:** one net in both libraries, held to one stated run by a test in each; Rust's levels declares `resettable`.
- **match-lengths:** Python uses a placement function; Rust returns a tuple.
- **web-scrape:** Rust's `Scrape` is timed, on a simulated clock; Python's is not.

## 4. Facts for tidying

- **Nets that show a single mechanic:**
  - quickstart (take and output);
  - odd-names (names);
  - slow-function and slow-office (a slow transition function).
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
- **The viewer's tests use real runner nets for most checks.** They never load turns, workshop, cellar or odd-names.

- **Leftovers in example code**, found while the stale text was corrected on 2026-12-04 and left for the tidy:
  - Rust `wildlife` (`Settle`) and `transit` (`Board`, `Alight`, `Arrive`) return errors that cannot happen; removing them removes their error types, and the runner includes both files.
  - Rust `transit.rs` names the front vehicle at a stop as the one that boarded or alighted, which holds in its journey only.
  - Python `01_match_lengths` types its matched pair as optional though it is never missing; changing it changes the drawing.

## Footnotes to `?`

- **?1** The reset arc's empty case never fires: `Go`'s guard needs a car. Only the viewer test `empty_places.rs` `build_light(false)`, a broken variant, fires it on an empty place.
- **?2** Unused: since the net is seeded with seven parcels, `Dispatch Last Truck` fires.
- **?3** In post-office, `Forge`'s output back to `Posts` never lands: the firing fails by design.
- **?5** transit's own run never instantiates `Pod`, though [05] injects one, and never fires `Board Airport`, `Alight Depot`, `Depart Airport` or the Deck's `Go To Door`.
- **?7** Rust wildlife's `main` sets `season` on a fresh net before running it, not while it runs.
- **?9** The Python traffic light declares its controls and place style on the factory for the runner. The example's own scripts never use them.
- **?10** wildlife's `Settle` only ever routes to `Wetland`, so four of its five outputs are unused. The `Err` results of the Rust `Settle` are unreachable.
- **?11** The `Err` results of Rust transit's transition functions are unreachable.
