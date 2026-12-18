# Where the two libraries differ

Found on 2026-12-12 while every rule in `rules/` was checked against both
libraries. A behaviour listed here is left out of the rules until the two
agree. Remove a row when it is settled.

Evidence is as of Python `25353f0` and Rust `6842dd9`: `py/` is the
Python repository, `nc` its `petritype/core/net_components.py`, `gv` its
`petritype/plotting/rustworkx_to_graphviz.py`; `rs/` is the `petritype`
crate, `dot/` is `petritype-dot`. "Model" is `API_MODEL.md`.

## Differences between the two libraries

### Behaviour

| Subject | Python | Rust | Model |
|---|---|---|---|
| When the tokens of a firing that ended before its body began come free | As the firing ends. | At the first call once the body's thread has let go of them. | firing 17 says the body never runs; arcs 7 and enabling 8 speak only of a function that was handed the tokens. Found 2026-12-13. |
| An output arc of exactly one, or of 0 to 1, into a place whose tokens are lists | A list is read only as the token: `[[1, 2]]` along `count=1` into a place of `list[int]` is refused. | The type decides: `Vec<u32>` is the token and `Vec<Vec<u32>>` a list of one. | Stated in `rules/in-python.md` 9 and `in-rust.md` 7. Several lists along an arc of any other number agree since 2026-12-13. |
| A reservation in a net whose token a cancelled firing's function still has | The deep cancel cancels it at once, the function still running. | It stands until the function returns, since no net changes under a running function; a later deep cancel ends it. A `reset` or `load` then tells the holder's `failed` and no nested `failed`. | firing 23 says every other firing is cancelled. Found 2026-12-13; meets the rule that a load is refused while anything is reserved inside. |
| What refuses a change in a net a firing holds | `HeldByBodyError` naming the holding firing. | The scope's own refusal before the change is reached: `NoSuchToken` for a token taken, `BeingRead` for one read. | nets-inside-nets 20 says it is refused; the wire answers `held_by_firing` in both. |
| What a reserved firing holds of the tokens it will read | Its read token is held from the reservation, so a body's removal of it from a carried net is refused. | A read arc picks its token at launch, so a body may remove it meanwhile. | Silent. No recording reaches it. Found 2026-12-14. |
| The text of a failed function's error on the wire | The error's type and its words: `Streaky: Bowl needs another coat`. | The error's own words: `Bowl needs another coat`. | Silent. The recordings mask the text. Found 2026-12-14. |
| The id of a carried net after a body writes into it and passes it on | The state lists it under a new id, while the notifications of the same call used the old one. | One id throughout. | Silent. Found 2026-12-14; not looked into. |
| When a net inside tells that an abandoned function returned | Every returned function in the tree is told before anything launches. | A net inside tells its own at its own next call, so a launch in the net around may be told first. | `rules/firing.md` 19 says nothing launches while it runs; silent on the order told. Found 2026-12-14. |
| The refusal a take of several tokens answers | Being read, asked of every token, comes before a busy carrier. | Each token is asked in turn, oldest first: being read, then busy. | Silent. Differs only when an older token is busy and a newer one is being read. |
| A guard, filter, key, priority, selector or timing that asks a change of a net | Refused, and it fails what asked (`nc:9237-9262, 9292-9312`). | Nothing checks. A closure may capture a net handle and change it (`rs/src/guard.rs:28-31, 101-104`; `rs/src/filter.rs:494-497`). No test. | Says what they read (:261-263); silent on enforcement. |
| A function of a net keeping state between firings | Nothing stops it. Only a transition's constants are protected: plain data, a fresh copy per firing (`nc:4554-4572`). | Functions cannot change what they capture (`rs/src/timing.rs:585`; `rs/tests/ui/fail_a_timing_keeps_no_state.rs`), except through a lock or an atomic (`rs/tests/kept_answers.rs:23-37`). | "Rust enforces it through the function's type, Python states it" (:299-305). Old rule nets-and-tokens 15 was removed for this. |
| Which change a body makes inside a token it was handed reaches the net | A frozen token, and a shared value, are handed as themselves. A change inside them, such as to a list in a frozen token, reaches the net. Other tokens are copied (`nc:2092-2095`; `py/petritype/core/shared.py:28-32`). | Tokens are lent read-only. Only a type with interior mutability (a lock, an atomic) can be changed (`rs/src/lent.rs:59-78`). | Both state the rule for what they cannot prevent (:157-162). |
| A transition's constants | Handed to the body by keyword; plain data, a fresh copy per firing (`nc:2691-2694, 4554-4572`). | No such declaration; a body's closure captures read-only. | Silent. Rule firing 10 leaves constants out. |
| Async functions, by language | A coroutine function, known from the function; a task on the loop running at its launch. Handed copies unless frozen. Stopped by a cancel with one turn of its loop, abandoned while its task runs on after it. Waits are awaited. | Declared by `transition_async`; a task of the `Spawner` the outermost net was given, refused without one. Handed owned loans: one moved out of the future keeps its token in use until dropped. Stopped by dropping its future, at once between steps, else as its step returns, abandoned only until then. The future is `Send`. Waits block, and are refused (`WaitWouldBlock`) where the executor runs on the calling thread. | Decided 2026-12-18 as differences by language. Rust has no Tokio spawner and no `runs` on the wire yet. |
| The words of an async function stopped at its limit | `its body was cancelled` (`nc:1401`). | `its async function was stopped, and nothing runs on`. | The rules say "stopped". Found 2026-12-18; the wire's recordings will need one wording. |
| Which parameters a save holds | Every parameter; a save is refused if one will not encode (`py/petritype/core/serialisation.py:438-441`). | Only those declared to cross the wire; a duplicate keeps the rest (`rs/src/template.rs:569-578, 653-662`). | Silent. "Its parameters" was dropped from rule from-outside 10. |
| What else a load into a living net sets | Loading a saved form sets the parameters it lists, switches on every transition it does not list as off, sets the counts, and resets the cursors (`serialisation.py:520-537`; `nc:8532-8535`). A subnet's entry in a marking does the same for the subnet (`serialisation.py:320-335, 376-395`). | A marking import changes only the tokens of the net loaded (`rs/src/marking.rs:205-213`). A subnet's entry sets the parameters it lists and throws only the switches it lists, leaving unlisted ones as they were (`rs/src/marking.rs:558-584`). It sets the counts (`rs/src/template.rs:621-635`). Cursors are untouched (`rs/src/marking.rs:436-500`). No test. | Silent. Rule from-outside 12 keeps to the marking. |
| The order in which a round of a run lands | Its own net's returned firings first, in the order launched, then each net inside in walk order. A sequential round launches, then lands. | What it took over at its start first, numbered in walk order before its own launches. A sequential run lands, then fires. | Silent. Seen only when a firing taken over and one of the run's own come home in one round. Rule firing 2 says a run lands in each round and no more. |
| The runner's turn of a running net | Lands what has returned before each turn, and launches nothing where a failure was told. | A turn is one fire, which lands and then launches: where a body returns after the input's own catch-up, one more firing may launch before the net stops. | No deterministic test tells them apart. |
| A body's write into a net inside the net its token carries | Always refused (`nc:9798`; tests `py/tests/test_a_token_that_carries_a_net.py:748`). | Refused through a direct handle (`rs/src/carried.rs:139-152`). Allowed through a window, the carried net's place for a subnet port, when the carried net and the subnet are both exposed and the reach names the window (test `rs/tests/encapsulated_nets.rs:1896-1974`). | Silent. |
| A place for each port of a subnet (a window) | None. A port is named by the subnet place and the port's name. | A window is a place of the net around. It may share a name with one of the net's own places (`rs/src/place.rs:212-228`; `rs/src/builder/validate.rs:142-151`; test `rs/tests/subnet.rs:1769-1800`). | Silent. Rule nets-and-tokens 2 now speaks of "the places it declares". |
| A place's group after the build | Can be reassigned (`nc:1513-1514, 1797-1808`; test `py/tests/test_direct_edits_are_refused.py:323-327`). | Fixed (`rs/src/builder/mod.rs:1062, 1092`; `rs/src/net.rs:383`). | Silent. In both, the program may change a stepping rule (now in rule nets-inside-nets 23). |

### DOT drawings

| Subject | Python | Rust |
|---|---|---|
| The holding line `3 here, 1 out, 1 coming` | Always written: Python draws only the live net (`gv:116-120`). | Only with tokens shown, never in a snapshot drawing (`dot/src/lib.rs:885-893, 246-249`). |
| Subnet place box title | Name, then `(template)`, then the subnet's caption (`gv:298-301`). | Name only (`dot/src/lib.rs:786-789`). |
| Port cell in a subnet place | Name and count, always (`gv:302-304`). | Name, `capacity`/`keeps` lines, and the count only with tokens shown (`dot/src/lib.rs:950-960`). |
| Reach on an input arc | Being rebuilt to rule 13 of `reachrules.md` (2026-12-14); compare once built. | No diamond and no words on the arc; the place that holds the nets is an `Mrecord` with a cell per place reached (`reach<k>`), arrows to it (`headport`, number as `headlabel`) and from it (`tailport`, number as `taillabel`). |
| Read or inhibitor arc with a filter | A dash-dot line, drawn with a colour list (`gv:416-417, 495-506`). | `style=dashed, color=dimgray` (`dot/src/lib.rs:1136-1145`). |
| Transition box, order of rows | Priority, timing, `lands by`, guard, external state, `waits for launch`, then `(body name)` (`gv:144-185`). | Priority, guard, external state, timing, `lands by`, `waits for launch`, then the body's parameters as `<a, b>` (`dot/src/lib.rs:1026-1100`). |
| Switched-off transition | Not drawn. | Grey fill, dashed (`dot/src/lib.rs:829-832`). |
| A timing or deadline that takes a net parameter | Bare name: `after grace`, `lands by after grace` (`py/petritype/core/timings.py:197-207`). | Angle brackets: `after <wait>`, `lands by after <grace>` (`rs/src/timing.rs:483, 489, 501`). |
| Timing and deadline tooltips | Worded differently (`gv:161-169`). | (`dot/src/lib.rs:1076-1087`). |
| Priority number at the extremes | `1e+20`. | `100000000000000000000` (`dot/src/lib.rs:1039-1049`). |
| Drawn by one library only | A place's type line, a filtered-token view, held-by marks, the filter's words in an arc's tooltip, and tokens cut at 100 characters (`gv:38-101, 438-439`). | `… and N more` tokens, `rankdir` and font settings, `?` for an unknown kind, and a red outline for a failed firing (`dot/src/lib.rs:611-613, 894-903`). |
| Highlighting | The last landed transition and its places. Read arcs stay at width 1 and inhibitor arcs are never lit (`gv:424, 664-669`). | One event at a time; every lit arc gets width 2 (`dot/src/lib.rs:420-464, 1304-1321`). |

The rules' Drawn lines give only what both libraries write.

## Suspected defects

| # | Defect | Confirmed in | The other library |
|---|---|---|---|
| B5 | **A body's change to a token it was handed reaches the net, and survives a failed firing.** | Python: `nc:2092-2095`; `shared.py:28-32` ("A failed firing puts the token back with its shared value as the body left it"). | **Rust has it too**, for types with a lock or an atomic (`rs/src/lent.rs:75-77`). No test in either. The model accepts it as a stated rule in both (:157-162), so this is a limit by design rather than a defect. Rule firing 11 now states the requirement. |
| B7 | A token whose key reads its carried nets can come to hold a key that is **not finite** as those nets change, and it is not refused. | Rust: `rs/src/index.rs:147-164`; `rs/src/nested.rs:851-857`. Finiteness is checked only on entry (`rs/src/net.rs:2064-2115`), against the claim at `rs/src/keys.rs:59-61`. No test. | Python accepts the change too: nothing is kept for that token, and every read of its keys works them out and fails, a fire included, the wire sending `{}` (test `py/tests/test_a_token_s_keys_are_worked_out_as_it_lands.py`). Python works a carrier's keys out again at the next read, Rust when the change is made, so a refusal of the change would need Python to do it then too. |
| B10 | A restored net is said to number its firings from 1. It counts on instead from any firings the template's factory made while building it. | Python: restore is the factory plus a load, and neither resets the counter (`serialisation.py:283-288, 540-551`). | **Rust the same** (`rs/src/template.rs:268-281, 595-597`). No test in either. The numbering clause was dropped from rule from-outside 11. |
