# Where the two libraries differ

Found on 2026-12-12 while every rule in `rules/` was checked against both
libraries, and kept since; rows checked again on 2026-12-21 unless marked.
A behaviour listed here is left out of the rules until the two agree, or
is decided as a difference of language. Remove a row when it is settled.
Differences of language that `rules/in-python.md` and `rules/in-rust.md`
state are not repeated here. `nc` is Python's
`petritype/core/net_components.py`, `gv` its
`petritype/plotting/rustworkx_to_graphviz.py`.

## Behaviour

| Subject | Python | Rust | Rules |
|---|---|---|---|
| A reservation in a net whose token a cancelled firing's function still has | The deep cancel cancels it at once, the function still running (`NetOperations.cancel_in_flight`). | It stands until the function returns, since no net changes under a running function; a later deep cancel ends it (`Net::cancel_in_flight`). | `firing.md` 23 says every other firing is cancelled. |
| What refuses a change in a net a firing holds | `HeldByFiringError` naming the holding firing. | The scope's own refusal before the change is reached: `NoSuchToken` for a token taken, `BeingRead` for one read. The library has no refusal of its own for it. | `nets-inside-nets.md` 20 says it is refused; the wire answers `held_by_firing` in both. |
| What refuses the call that states the thread limit and launches nothing | `ThreadLimits.set` is refused as a launching call is before it states one: `ReadOnlyError` asked by a transition function on a net of its tree, `HeldByFiringError` on a net a firing holds. | `Net::set_thread_limit` is never refused: like a launching call it asks for the net itself, which a transition function is not lent (`rs/tests/ui/fail_carried_net_only_reads_and_writes_ports.rs`) and no scope lends while a firing holds it. A limit is a `NonZeroUsize`, so none is refused for its number. | `firing.md` 15 says one call states the limit and launches nothing; silent on what refuses it. |
| What a reserved firing holds of the tokens it will read (not checked again) | Its read token is held from the reservation, so a transition function's removal of it from a carried net is refused. | A read arc picks its token at launch, so a transition function may remove it meanwhile. | Silent. No recording reaches it. |
| The text of a failed function's error on the wire | The error's type and its words: `Streaky: Bowl needs another coat` (`NetEvents.error_words`). | The error's own words: `Bowl needs another coat`. | Silent. The recordings mask the text. |
| The id of a carried net after a transition function writes into it and passes it on (not checked again) | The state lists it under a new id, while the notifications of the same call used the old one. | One id throughout. | Silent. Not looked into. |
| The refusal a take of several tokens answers (not checked again) | Being read, asked of every token, comes before a busy carrier. | Each token is asked in turn, oldest first: being read, then busy. | Silent. Differs only when an older token is busy and a newer one is being read. |
| A guard, filter, key, priority, selector or timing that asks a change of a net | Refused, and it fails what asked. | Nothing checks: a closure may capture a net handle and change it. | `nets-and-tokens.md` 13 says they change nothing; silent on enforcement. |
| A function of a net keeping state between firings | Nothing stops it. Only a transition's constants are protected: plain data, a fresh copy per firing. | Functions cannot change what they capture (`rs/tests/ui/fail_a_timing_keeps_no_state.rs`), except through a lock or an atomic. | Decided as a difference of language: Rust enforces it through the function's type, Python states it (`API_MODEL.md`). |
| A transition's constants | Handed to the transition function by keyword; plain data, a fresh copy per firing. | No such declaration; a transition function's closure captures read-only. | Silent; `firing.md` 10 leaves constants out. Settled with definitions (`API_BUILD_PLAN.md`, P14). |
| What is logged of an abandoned function's late error | What it raised, which `function_returned` tells as its `error`, is logged at warning level as the function ends (`AbandonedFunctions._log_raised`), and so is what an async function raises as the library stops it (`Flights._log_stopped`). | Logged nowhere: a panic leaves only the panic hook's line. The library logs only an observer's failure. | Decided 2026-12-19 as a difference of language. |
| The net a runner names in `function_returned` (not checked again since the runner's texts came to name more nets, 2026-12-20) | That of a refusal the function raised itself, which may be one met once abandoned. | Only where its error quotes the write refused before the function was abandoned. | Silent; the recordings mask the text. |
| The words of an async function stopped at its limit | `its transition function was cancelled` (`TimedOutError.still`). | `its async function was stopped, and nothing runs on`. | The rules say "stopped". The wire's recordings will need one wording. |
| Which parameters a save holds (not checked again) | Every parameter; a save is refused if one will not encode (`py/petritype/core/serialisation.py`). | Only those declared to cross the wire; a duplicate keeps the rest (`rs/src/template.rs`). | Silent: `from-outside.md` 10 lists no parameters. |
| How a key that fails as a carried net changes reaches a program's call (2026-12-22) | Raised once the call is whole: `KeyFailedError` for a key function that raised, the check's `TypeError` or `ValueError` for an answer not of its kind or not finite; others noted on it, and on an error the call raises of its own. | A panic whose payload is `KeyRefused`, as a guard's failure goes on, for both; no answer of another kind compiles. Others go in `KeyRefused::also`; beside a call's own failure, a scope's panic, it is logged, Rust's errors having no notes. | `nets-and-tokens.md` 12, `in-rust.md` 21. |
| What an observer fails with as a failing step, fire or launch lands what it launched (2026-12-22) | Noted on the call's error, which goes on (`NetEvents.note_raised`). | Logged at error level and counted, as every observer's failure is (`Net::observer_failures`); the call's own error or panic goes on. | A difference of language: a Rust error or panic has no notes. `firing.md` 2 says what lands; silent on this. |
| The key of a carrier whose nets changed as a firing moved it to another place, by a cancel of what was reserved there or the transition function's write (2026-12-22) | The landing asks it before the change, and the call does not ask it again as it ends: the token keeps the earlier keys until a read, which works them out then and raises to the reader where they fail. | Asked again as the call ends; a failure is met by the call, the token resting without keys. | `nets-and-tokens.md` 9 and 12 say the second. |
| The keys of a token passed on back to its place, its nets unchanged (2026-12-22) | Worked out again as it lands. | Those it was taken with. | `nets-and-tokens.md` 9 speaks of a token as it lands; silent on one passed back. |
| The keys of a token a firing took after the call changed its nets, read while the firing holds it (2026-12-22) | Worked out at each read; a failure is raised to the reader. | Worked out at the first read and kept; a failure gives the reader no keys, and is met by the call that ends the firing. | `nets-and-tokens.md` 9 says they are kept while a firing holds it. |
| Keys a request to the runner has worked out (2026-12-22) | Once per carrier as the request ends, whatever library calls it makes. | Once per library call: a `launch` or `cancel` inside is two, its landings first. | Silent. |
| What else a load into a living net sets (not checked again) | Loading a saved form sets the parameters it lists, switches on every transition it does not list as off, sets the counts, and resets the cursors. A subnet's entry in a marking does the same for the subnet. | A marking import changes only the tokens of the net loaded. A subnet's entry sets the parameters it lists and throws only the switches it lists. It sets the counts; cursors are untouched. No test. | Silent: `from-outside.md` 13 keeps to the marking. |
| The order in which a round of a run lands (not checked again) | Its own net's returned firings first, in the order launched, then each net inside in walk order. A sequential round launches, then lands. | What it took over at its start first, numbered in walk order before its own launches. A sequential run lands, then fires. | Silent. Seen only when a firing taken over and one of the run's own come home in one round. |
| A try due at once after a concurrent round's last landing | The round lands after it launched the tries due, so a run at its instant on a clock that moves ends as a limit ends it, the try due (`test_a_run_at_its_instant_says_what_it_waits_for_alike_on_either_clock.py`, case 4). | The round launches the tries due once its land phase is over, and an inline try whose next is due at once is tried again at once: the try lands within the round, and the run is at rest. | `time.md` 21 holds for both. Found 2026-12-22. |
| The runner's turn of a running net (not checked again) | Lands what has returned before each turn, and launches nothing where a failure was told. | A turn is one fire, which lands and then launches: where a transition function returns after the input's own catch-up, one more firing may launch before the net stops. | No deterministic test tells them apart. |
| A transition function's write into a net inside the net its token carries | Always refused. | Refused through a direct handle. Allowed through a window, the carried net's place for a subnet port, when the carried net and the subnet are both exposed and the reach names the window (`rs/tests/encapsulated_nets.rs`, `a_window_through_a_held_net_reaches_no_encapsulated_subnet`). | Silent; looked at again in stage 6. |
| How a refusal passed on is recognised | By identity: what the function raised is the refusal, or was raised from it or while handling it, along the chain a traceback shows (`Flights._passes_on`). | By its words: the function's error, or one in its source chain, holds the refusal's message or its `Debug` form, as `?`, a wrapping error, `unwrap` and `expect` give it (`passes_on` in `rs/src/firing/mod.rs`). So a second refusal with the same words is one failure in Rust and two in Python. | Decided 2026-12-19 as a difference of language: `?` converts a Rust error and a panic carries only its text, so there is no identity to follow. |
| The order a listing asks in, where a timed transition reads external state | Every timed transition is noted first, so its guard is asked before the others' (`Ship`'s, then `Load`'s and `Scan`'s). | Each timed transition is noted as the listing comes to it, in declared order (`Load`'s, `Scan`'s, then `Ship`'s; `rs/tests/the_status_of_one_transition_asks_what_could_outrank_it.rs`). | `nets-and-tokens.md` 14 asks each function once, in no order. |
| A transition whose timing failed, in a status | Keeps its priority, and may name what outranks it. | Has no priority and no outranker, as in the choice, so its status asks nothing of the other transitions. | Silent. |
| What a function failed with, met again in its piece of work | The same exception object, raised again (`KeptAnswers.answer`). | A panic with the same words, a `String`: only the first panic carries the function's own payload (`Net::answer` in `rs/src/kept.rs`). | A difference of language: a panic's payload cannot be copied. `nets-and-tokens.md` 14 says a function is asked once in a piece of work. |
| When a binding function's answer is checked against the arcs it decides | Its `dict` is judged each time it answers: an arc it decides left out, or one named that it does not decide, is an error then (`enabling.md` 19). | Its answer's shape is its type, `gives` names the arcs, and a `gives` that is not the arcs it decides, each once and of their type, is refused when the net is built (`BindingFunctionRefusal::GivesUndecided`, `NotGiven`, `GivesTwice`, `GivesTypeMismatch`). | `in-rust.md` 21 gives the shape; silent on what is refused. Found 2026-12-22. |
| A binding function that asks for nothing, or for one name twice | Refused as it is made (`TypeError`); a Python function names each argument once. | Refused when the net is built (`HandedNothing`, `AskedTwice`). | A difference of language: Rust reads `asks` beside the function. |
| A binding function's argument of another type than its name hands | Not checked: a hint other than `Candidates` is read for nothing more (`in-python.md`). | Refused when the net is built (`BindingFunctionRefusal::TypeMismatch`), as a guard's is. | A difference of language: Rust reads every argument's type. |
| What a level made by hand is refused for (2026-12-22) | A figure below 0 or no whole number (`Level`). | A figure below 0, and figures that contradict each other, such as a room that is not what the capacity leaves (`Level::new`, `LevelRefusal`). | Silent. |
| When a standard binding function's own arguments are refused | As it is made: an empty name, an arc named twice, a bound that is no whole number, a most of 0, and a fixed least above a fixed most (`BindingFunctions.as_much_as_fits`). | When the net is built (`NamedTwice`, `NoSuchArc` for the empty name, `BoundOutOfRange`, `LeastAboveMost`); a bound that is no whole number does not compile. | A difference of language: a Rust builder method returns no error, and a bound's type is `u32`. Found 2026-12-22. |
| A net parameter a bound of `as_much_as_fits` reads | Any whole number it holds, judged as it is read. | One of type `u32`; another type is refused when the net is built (`BoundParameterType`). | A difference of language: a Rust parameter's type is fixed when the net is built. Found 2026-12-22. |
| A place for each port of a subnet (a window) | None. A port is named by the subnet place and the port's name. | A window is a place of the net around, and may share a name with one of the net's own places (`rs/tests/subnet.rs`, `a_port_is_named_by_its_subnet_place_and_its_name`). | Silent: `nets-and-tokens.md` 2 speaks of the places a net declares. |

Noted while building stage 3 and not checked since: Rust drops a note a
function sets after it returned, where Python tells one set before the
landing; a failed firing's duration in the log is measured on the wall
clock in Python and on a monotonic clock in Rust; Python hands a taken
token's value beside the firing's tokens, Rust through a reading of its
own.

## Sentences

What a net waits for and each refusal both libraries have were compared
on 2026-12-22. Where they still differ, the reason is one of language.

| Subject | Python | Rust | Reason |
|---|---|---|---|
| A name in a message | In single quotes, as `repr` writes it: `'Low'`. | In double quotes, a quote in it as `\"`, as `Debug` writes it: `"Low"`. | Each language's own form. |
| A place or transition named by a library refusal | By its name. | `Display` adds its id, `place "Inbox" (PlaceId(1))`; `NetError::message_naming`, which the runner tells, names it alone. | A Rust error carries the typed id a program matches on. |
| A fire of a transition the net does not have | Names the name given. | `no such transition: TransitionId(5)`; the runner names the name it was given. | A Rust program names a transition by its typed id. |
| The holder of a token a firing of the net around a subnet reads, at its port | Named, in a wait and a refusal. | `a firing of a net around this one reads …`; the runner names it. | A Rust net holds no reference to the net around it. |
| What settles a room two arcs of all would share by default | `declare a binding function that decides them: BindingFunctions.declaration_order() or BindingFunctions.even_shares(), or BindingFunctions.as_much_as_fits('a') to decide one and leave the other the rest`. | `...: BindingFunction::declaration_order(&[]) or BindingFunction::even_shares(&[]), or BindingFunction::as_much_as_fits("a") to decide one and leave the other the rest`. | Each names its own library's calls. |
| How a binding function's refusal says to write an argument | `Annotate it with the arc's own type`, `annotate it with the parameter's type`, `annotate it Candidates[T]`. | `Take it as a guard takes the arc`, `take it as &T, the parameter's type`, `take it as Candidates<'_, T>`. | Rust reads an argument's type, written in the signature, not an annotation. |
| Why no thread could be had | The exception's type and words: `(RuntimeError: can't start new thread)`. | The `io::Error`'s words alone. | The error is always an `io::Error`. |

## DOT drawings

| Subject | Python | Rust |
|---|---|---|
| The holding line `3 here, 1 out, 1 coming` | Always written: Python draws only the live net. | Only with tokens shown, never in a snapshot drawing. |
| Subnet place box title | Name, then `(template)`, then the subnet's caption (`gv`, `subnet_place`). | Name only. |
| Port cell in a subnet place | Name and count, always. | Name, `capacity`/`keeps` lines, and the count only with tokens shown. |
| Read or inhibitor arc with a filter | A dash-dot line, drawn with a colour list. | `style=dashed, color=dimgray`. |
| Transition box, order of rows | After the priority, the timing and `lands by`, then `binding`, the guard, `placement`, external state, `waits for launch`, the tries and `switched off when failed`, then the transition function's name in round brackets, `(load)` (`gv`, `transition_rows`). | After the priority, `binding`, the guard, `placement`, external state, the timing, `lands by`, the tries, `switched off when failed`, `waits for launch`, then the net parameters its transition function reads as `<a, b>`. |
| Switched-off transition | Not drawn. | Grey fill, dashed. |
| Timing and deadline tooltips (not checked again) | Worded differently. | |
| Priority number at the extremes (not checked again) | `1e+20`. | `100000000000000000000`. |
| Drawn by one library only (not checked again) | A place's type line, a filtered-token view, held-by marks, the filter's words in an arc's tooltip, above the `chosen` line where there is one, and tokens cut at 100 characters. | `… and N more` tokens, `rankdir` and font settings, `?` for an unknown kind, and a red outline for a failed firing. |
| Highlighting | The last landed transition and its places, magenta. Read arcs stay at width 1 and inhibitor arcs are never lit. | One event at a time; every lit arc gets width 2. |

The rules' Drawn lines give only what both libraries write.

## Suspected defects

| Defect | Confirmed in | The other library |
|---|---|---|
| A restored net is said to number its firings from 1. It counts on instead from any firings the template's factory made while building it (not checked again). | Python: restore is the factory plus a load, and neither resets the counter. | Rust the same. No test in either. `from-outside.md` 12 leaves the numbering out; 15 says a duplicate numbers from 1. |
