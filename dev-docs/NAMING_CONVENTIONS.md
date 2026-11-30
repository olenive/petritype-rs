# Naming conventions

Shared vocabulary for petritype-rs, and the rename backlog for Python
petritype, so that the two libraries converge. Decided 2026-09-19.

## Principle

Keep the Python name unless one of these holds:

1. **Rust forces a change** (no reflection, ownership, a tuple return is
   positional by nature).
2. **The Python name came from a library or implementation detail**, not from
   the concept (`Node` from the graph library, `List` from the container).
3. **The Rust name is agreed to be better**, in which case Python is renamed to
   match (aliases kept for a deprecation period).

"Edge", not "arc": users know graph vocabulary better than Petri net
vocabulary, and `Arc` is a Rust smart pointer. Edge types carry the `Edge`
suffix, as in Python, to read well where they are declared.

"Net", not "graph": it is a Petri net. Python's `ExecutableGraph` is on the
rename backlog.

## Vocabulary

| concept | Rust | Python today | Python backlog |
|---|---|---|---|
| the whole thing | `Net`, `NetBuilder` | `ExecutableGraph`, `construct_graph` | rename to `Net`, alias kept |
| typed container of tokens | place, `PlaceRef<T>`, `PlaceId` | `ListPlaceNode` | `Place` alias |
| executable node | transition, `TransitionId` | `FunctionTransitionNode` | `Transition` alias |
| connection | edge | edge | |
| consuming input, one token | `TakeEdge(place)` | `ArgumentEdgeToTransition` | |
| consuming input, all tokens | `TakeAllEdge(place)` | `ArgumentEdgeToTransition` + `list[T]` annotation | |
| non-consuming read, cloned | `SnapshotEdge(place)` | `SnapshotEdge` | |
| non-consuming read, live `&mut` | `MutateEdge(place)` | `MutateEdge` | |
| consuming input, the oldest token a filter accepts | `TakeWhereEdge(place, filter)` (the spec's `TakeWhere` with the `Edge` suffix), `EdgeKind::TakeWhere`, `"take_where"` | `TakeWhereEdge` | |
| non-consuming read, live `&mut` of the oldest token a filter accepts | `MutateWhereEdge(place, filter)`, `EdgeKind::MutateWhere`, `"mutate_where"` | `MutateWhereEdge` | |
| consuming input, every token, zero or more: never holds its transition back (a *reset arc*) | `DrainEdge(place)`, `EdgeKind::Drain`, `"drain"` (the `Vec::drain` idiom) | `DrainEdge`, argument annotated `list[T]` | |
| non-consuming read, clones of every token, zero or more: never holds its transition back | `SurveyEdge(place)`, `EdgeKind::Survey`, `"survey"` | `SurveyEdge` | |
| non-consuming read, the front token lent where it lies, `&T` | `ReadEdge(place)`, `EdgeKind::Read`, `"read"` | `ReadEdge` | |
| non-consuming read, the oldest token a filter accepts lent where it lies, `&T` | `ReadWhereEdge(place, filter)`, `EdgeKind::ReadWhere`, `"read_where"` | `ReadWhereEdge` | |
| non-consuming read, every token lent where it lies, `Vec<&T>`, zero or more: never holds its transition back | `ReadAllEdge(place)`, `EdgeKind::ReadAll`, `"read_all"` | `ReadAllEdge`, argument annotated `list[T]` | |
| whether an input edge needs a token in its place before its transition may fire | **presence**; `EdgeKind::requires_presence` (false exactly for drain, survey and read-all) | | |
| the input edges that leave their token in its place: snapshot, survey, mutate, mutate-where and the three read edges | **non-consuming edges**, `EdgeKind::consumes` false; "read edge" names only read, read-where and read-all (DESIGN §8.4) | `SnapshotEdge`, `MutateEdge`, `ReadEdge` and their subclasses | |
| output connection | output edge (positional in the builder tuple) | `ReturnedEdgeFromTransition` | |
| author-written router after the body | output distribution function; body method `body.output_distribution(f)` (extension trait `OutputDistribution`, wrapper `WithOutputDistribution`) | `output_distribution_function` field | rename `output_distribution` (alias kept); `guard` / `priority` already omit `_function` |
| value returned by an output distribution function | `Distribution` (`Distribution::new().to(place, token)`, chainable; `push` for loops; one constructor only) | the `{name: token}` dict | |
| a `Distribution` pair the net cannot apply | `DistributionError::{NotAnOutput, WrongType}` inside `FiringFailed` | `KeyError` / type check | |
| one execution of a transition | firing | firing | |
| number of completed firings | `fired_count` | `step_count` | rename |
| a firing's body raised / returned `Err` | `FiringFailed` | `TransitionFailedError` | rename |
| fuse spent | `DriverError::TooManyFirings { limit, transition, summary }` | `TooManyFiringsError` (summary attached) | |
| a run stopped on a failed firing | `DriverError::FiringFailed { summary, error }` | `TransitionFailedError` propagating out of `Runner.run` | |
| what a driver does about a failed firing | `OnFailure::{Stop, Disable, Continue}` | raise (the only behaviour) | |
| put consumed tokens back on failure | `restore_tokens_on_failure` | `restore_tokens_on_failure` | |
| a body panicked | `BodyPanicked` (inside `FiringFailed`) | the exception inside `TransitionFailedError` | |
| the tokens a failed firing took | `Event::Failed { consumed, restored }` (same word as `Fired`/`Launched`) | `TransitionFailedError(consumed, restored)` | |
| static check: no cycles | `assert_acyclic` → `BuildError::Cycle { path }` (first cycle, `" -> "`) | `assert_acyclic` (all cycles, `" → "`) | |
| one edge, as a diagram draws it | `EdgeInfo::{Input { place, transition, kind, filter, reaches }, Output { transition, place, slot }}`, `net.edges()` | plotting-layer edge structs (`return_index` = `slot`) | |
| DOT text of a net | `petritype_dot::{dot, dot_with, Style, RankDir, Highlight::from_event, DotSource}` | `RustworkxToGraphviz.activation_coloured_attr_functions`, `SimpleGraphvizVisualization` | |
| a named set of places and transitions of one net that only drawings read | **group** (DESIGN §6.8): `b.group(name) -> GroupRef`, `b.in_group(group, place)`, `.group(group)` on a transition, `net.groups()`, `PlaceInfo::group`, `TransitionInfo::group`; `groups` on the topology and `group` on a place or transition on the wire | `group=` on `ListPlaceNode`, `SubnetPlaceNode` and `FunctionTransitionNode`, `graph.groups` | |
| what a token looks like, derived from its value by its place: a colour for now | **style** (DESIGN §18, 2026-10-16): `b.style(place, f)`, or `b.styled(place)` for a `TokenStyle` type; `net.style(place, token)` → `Style { colour }`, an `Rgb`; the token's `color`, `"#rrggbb"`, on the wire | the token's `.color` attribute | |
| a place filled with the colour of the one token it holds | **place style**: `b.place_style(place, PlaceStyle::fill_token())`, `PlaceInfo::style`; `style: {"fill": "token"}` on a place on the wire | `PlaceStyle(fill="token")` in `@petri_net(place_styles=...)` | |
| a widget a net declares for a viewer, with the code a press runs | **control** (DESIGN §18): `Control::{button, toggle, slider, select, text}` and `Control::{inject, fire, enable}`, checked as made (`ControlError`); `b.control(c)`, `net.controls()`; `controls` on the topology on the wire | `ControlSpec` (`inject`, `fire`, `enable`), a control-map kept off the net, `@petri_net(controls=...)` | |
| running a control | **press**: `net.press(name, value)` → `Pressed::{Applied, Nothing}`, `PressError::{UnknownControl, WrongKind, Refused}`; the `press {control, value?}` method → `status` `"pressed"` or `"nothing"` (PROTOCOL.md §6.6) | `apply_control(ctx, spec, value)`; the runner's `press` | |
| static check: every transition consumes | `assert_no_source_transitions` → `BuildError::SourceTransition` (first offender) | `assert_no_source_transitions` (all offenders) | |
| lookup by name | `place_named`, `transition_named` | `place_named`, `transition_named` | |
| execution mode | `Mode::Sequential`, `Mode::Concurrent`, `Mode::ConcurrentWith { workers }` (a cap on the worker threads) | `ExecutionMode.SEQUENTIAL`, `.CONCURRENT` | |
| fire stage 1: consume inputs, take body | `launch` | `stage_1_extract_argument_tokens_from_places` | rename `launch` |
| fire stage 2: call the body | `run` | `stage_2_call_transition_function` | rename `run` |
| fire stage 3: place outputs | `distribute` | `add_tokens_to_places` | rename `distribute` |
| one firing, all stages inline | `step` | `Runner.step` | |
| run until quiescent or limit | `run` | `Runner.run`, `execute_graph`, `run_to_completion` | consolidate |
| run on a clock until stopped | `run_indefinitely` | `Runner.run_indefinitely` | |
| stop-without-error limit | `stop_after_n_firings` | `stop_after_n_firings` | |
| raise-past-this limit | `error_after_n_firings` | `error_after_n_firings` | |
| summary of a run | `RunSummary { quiesced, fired_count, failed_count }` | `RunSummary { quiesced, n_fired, fired }` | rename `n_fired`; add `failed_count` |
| run limits (per call, count launches) | `Limits { stop_after_n_firings, error_after_n_firings }` | `stop_after_n_firings` kwarg (per call), `RunContext.error_after_n_firings` (per context) | |
| per-tick hook for input | `each_tick: FnMut(&mut Net)` on `run_indefinitely` | `RunContext.inbox`, `drain_inbox` | |
| transitions whose bodies are running | `in_flight`, `is_in_flight` | `in_flight` | |
| stage-1 result, owns tokens + body | `Firing` (`transition`, `is_pending`, `run`) | the tuple `stage_1_…` returns | |
| stage-2 result, carries the body home | `Completed` (`transition`, `succeeded`) | | |
| no input that lends a token (mutate, mutate-where, read, read-where, read-all), so the body may run elsewhere | `detachable` | | |
| a `Completed` from another net / for a transition not in flight | `NetError::ForeignFiring`, `NetError::NotInFlight`, inside the `DistributeError` that `distribute` returns with the `Completed` | | |
| switch a transition off/on | `enable`, `disable`, `set_enabled`, `is_enabled` | `Enable`, `Disable` commands | |
| tokens a net's definition starts it with, which are inside the net | **seed**, `b.seed(place, tokens)` | `ListPlaceNode(name, type, tokens=[..])` | |
| append tokens | `extend` (many), `put` (one) | `Extend` | |
| replace all tokens | `set_tokens` | `SetTokens` | |
| erased input crossing a thread | `Command::{Extend, SetTokens, Remove, Replace, Enable, Disable}`, typed constructors `Command::{extend, put, set_tokens, remove, replace, enable, disable}` | `Extend`, `SetTokens`, `Enable`, `Disable` dataclasses (by name) | |
| carry out one command | `net.apply(cmd)` → `CommandError` (atomic) | `_apply_command` (checks all tokens first, returns bool) | |
| JSON form of a command | `JsonCommand` (`{"command": "extend", "place": "Inbox", "tokens": [..]}`), `Command::from_json`, `Command::to_json`, `net.apply_json` | | |
| remove one token by id | `remove` | no ids | |
| replace one token by id | `replace` | no ids | |
| change counters | `topology_counter`, `state_counter` | | add if useful |
| enabling predicate | `guard` | `guard` | |
| can fire now: switched on, inputs present, guard passes | `fireable`, `is_fireable` | | |
| selection hint | `priority` | `priority` | |
| custom chooser | `set_selector`, type `Selector`; `clear_selector` restores the default | `transition_selector` | |
| how the default selector breaks a tie of equal priority | **tie-break** (DESIGN §6.1): `TieBreak::{FirstDeclared, LastDeclared, RoundRobin}`, `b.tie_break(t)`, `net.set_tie_break(t)` | `construct_graph(..., tie_break="first_declared")`, `"last_declared"` or `"round_robin"`, `graph.tie_break` | |
| a choice the net cannot make: a `NaN` priority, or a selector's answer not among the fireable transitions | `SelectionFailed { why, path }`, `SelectionFault::{NanPriority, NotOffered}`, from `net.select()` and every step; `DriverError::SelectionFailed { summary, error }`; a `step` answered `internal` on the wire (DESIGN §6.1) | `ValueError` | |
| why a step fired nothing of what it chose | `StepError::{FiringFailed, SelectionFailed, HeldByBody}`, from every step and `choose`; `firing()`, `into_firing()` | the error, raised | |
| per-run value a transition declares it needs | `Param::<T>::new()` in the input tuple, `b.param(v)`, `net.set_param(v)`, `net.param::<T>()` | `kwargs`, `SetParam` | |
| parameter on the wire | `b.serializable_param::<T>("name")`, `JsonCommand::SetParam { param, value }`, `Command::set_param(v)` | `SetParam(transition, kwargs)` (by transition, merged) | |
| declared parameter without a value | `BuildError::MissingParam { transition, type_name }` | missing kwarg at call time | |
| owned copy of a net's state | `Snapshot`, `net.snapshot()` → `NetError::NoClonePlace { place }` | `dict(graph.fired_counts)` copies only | |
| a net carried by a token / the net holding that token | **inner net** / **outer net** (DESIGN §6.6) | same words | |
| a token type that owns nets | trait `Nested` (`nets`, `nets_mut`: each net with a name, `""` for a bare `Net`) | `__petritype_nets__` | |
| place whose tokens carry nets | **nested place**, `b.place_nested::<T>(name)`, `PlaceInfo::nested` | `ListPlaceNode(..., nested=True)` | |
| a place that holds one net for its net's whole life / the places of that net the net around it reaches | **subnet place**, `b.subnet_place(name, net) -> SubnetRef`, its **subnet** (`net.subnet(place)`, `net.subnet_scope(place, f)`, `Event::Subnet`, `DeepStep::Subnet`, `PlaceInfo::subnet`) / **port place**, `b.port(place)`, `PlaceInfo::port`; seen from outside by the pair through the outer net's **window** onto the port, `b.port_of::<T>(subnet, name)`, `net.port_ref::<T>(subnet, name)`, `PlaceInfo::port_of` | `SubnetPlaceNode(name, graph)`, `ListPlaceNode(..., port=True)`, `Port("Level 3", "Lobby")` | |
| how a nested place's inner nets take their turns beside the outer net | **stepping rule**, `Stepping::{InnerFirst, TakeTurns, OuterFirst, Passive}`, `b.stepping(place, rule)`, `net.set_stepping(place, rule)`, `net.stepping(place)`, `PlaceInfo::stepping` → `BuildError::NotNested` on a plain place | `stepping="inner_first"` and the rest, the same four names, on a nested `ListPlaceNode` or a `SubnetPlaceNode` | |
| the take-turns band of one net: the net and the nets of its take-turns places, round from the last to fire | **ring**, its **cursor** | | |
| one firing here or in an inner net, in the order the stepping rules give | **deep step**, `net.step_deep()` → `DeepStep::{Here, Inside}`; `net.is_quiescent_deep()` | | |
| moving an inner net's events into the outer log | **lift** (the net does it, at six fixed moments) | | |
| an inner net's event in the outer log | `Event::Nested { place, token, net, nested_id, event }` | the `Nested` record (`path`, `nested_id`, `event`), one wrapper at any depth | |
| the id that follows a token's inner net across moves | `nested_id`: the inner net's own `NetId` (`Display` and `Serialize` as a bare number) | | |
| where an inner failure happened | `FiringFailed::path`: one `PathStep` per level, outer to inner, `Token { place, token, net }` or `Subnet { place }` | | |
| mutable reach into a token's nets from outside a body | `net.nested_scope(place, token, f)` (lifts when `f` returns); read-only `net.nested(place, token)` | | |
| a net that takes tokens from outside only at its ports (above), the default / one that takes them at any place | **closed** / **open** net (DESIGN §6.9): `b.open()`, `net.is_open()`, `net.is_closed()`; on the wire `open: true` on the topology, absent when closed, and `port: true` on a port of any net | `construct_graph(..., open=True)`, `graph.open`, `graph.is_closed` | |
| the ports, in the nets its tokens carry, that an input edge's body may write | **reach** (DESIGN §8.5): `.reaching(["Orders In"])` on any edge kind → `Reaching<E>`, `EdgeInfo::Input::reaches`, `TransitionInfo::reaches` → `BuildError::{ReachIntoNoNets, EmptyReachName}`; `reaches` on an input edge on the wire | `reaches=("Orders In",)` on any input edge | |
| a write a closed net refuses | `NetError::ClosedNet { net, place, act, why }`, `why` one of `ClosedRefusal::NotAPort`, `Undeclared` (a port the reach leaves out), `Deeper` (a net inside the one the body holds) and `Around { net }` (the shield, below); `put`, `extend` and `set_tokens` panic with it, their `try_` forms return it; an `inject` answered `closed_net` | `ClosedNetError` (`undeclared`, `deeper`, `around`) | |
| a closed net keeping the program, its drivers and the runner out of every net inside it | **shield**: `ClosedRefusal::Around { net }`, the nearest closed net around; an `inject` by `path` or `nested_id` answered `closed_net` | `ClosedNetError` with `around` set | |
| a knob (parameter, switch, tie-break, stepping rule, selector), a firing by name, a press or an import, asked by a body of a net it holds | `NetError::HeldByBody { net, act }` (DESIGN §6.9); `StepError::HeldByBody` from a staged step, `step_inside` or `choose`, `DriverError::HeldByBody { net }` from a run with `OnFailure::Disable`, `PressError::Refused` from a press | `HeldByBodyError` (`net`, `act`, `holder`) | |
| a guard, priority, selector or key function asking to change a net (a question changes no net) | refused at compile time: each is given `&Net`, a key function `&T` (DESIGN §6.9) | `ReadOnlyError` | |
| every place's tokens as JSON, by place name, oldest first | `Marking` (`serde`; transparent over a name-ordered map) | `dict[str, list]` | |
| write / replace a whole marking | `net.export_marking()` → `NetError::NotSerializable`; `net.import_marking(&marking)` (wholesale, fresh token ids, atomic) | `graph.export_marking()`, `graph.import_marking(...)` (`NetJson`) | |
| the marking was replaced and cannot be told as events | `Event::Resynced` (no fields, one per import) | `Resynced(place)` (one per place) | |
| a function that builds a net, registered by name | **template**; registry `Templates` (`register`, `names`, `build` → `TemplateError`), `b.template(name, f)`, `b.templates(&registry)`, `net.templates()` | `Templates` (`register`, `template` decorator, `build`) | |
| what a factory is given | `Params` (`serde_json::Map<String, Value>`, the runner's type) | keyword arguments | |
| the mark a net built from a template carries | the **stamp** (template name, its `Params`, the factory); `net.template()` | `template=` on `construct_graph` | |
| the parameters a saved net's factory is given | its saved `params`, by wire name; there is no separate `template_params` (PROTOCOL §12.5) | same | |
| a registry in effect while nets are deserialised | `Templates::scope(f)` (thread-local stack, innermost first), `templates.restore(value)` | a process-wide registry | |
| a net's saved JSON form | `{"template", "marking", "params", "enabled"}`: `Serialize` / `Deserialize` for `Net`, `net.to_json()` | `NetJson.save`, `NetJson.restore` | |
| a copy of a net, built again from its template | `net.fork()` → `NetError::{NoTemplate, InFlight, RebuildFailed}`; per token type `Nested::fork` (default `NotForkable`); in a snapshot `NetError::CannotFork`, read with `snapshot.nested(place, token)` | `fork(token)` (a deep copy) | |
| an inner net's address on the wire | **path**: a list of **steps**, one per level from the loaded net down, `protocol::PathStep::{Token { place, token, net }, Subnet { place }}`, a bare net's `net` the empty string; `[]` is the loaded net (PROTOCOL.md §12.1, version 2) | `wire.PathStep` | |
| an inner net's stable name on the wire | **nested id**: its `NetId` as `Display` prints it, opaque to a reader | `net_id`, as a string | |
| an inner net's event on the wire | the `nested {path, nested_id, event}` notification, `protocol::Notification::Nested` | `NestedEvent` | |
| the nets a token holds, on a token entry | `nets: [{name, nested_id, path, template?, count}]`, `protocol::InnerNet` | `Tokens.nets` | |
| one inner firing, without asking this net's own selector | `net.step_inside()` (a deep step without this net's own turn) | `Owner._choose_among` in the runner | |
| the wire name behind a `ParamChanged` | `net.param_name(type_name)` | Python's events carry the name | |
| whether a body returns its outputs by position (and so what a `slot` is) | `TransitionInfo::positional`, `TopologyTransition::positional` | a return edge's `return_index` being set | |
| a named attribute a place derives from each of its tokens | **key** (DESIGN §8.3); the place's names `PlaceInfo::key_names`, `TopologyPlace::key_names`; `key_names` on the wire | key, `place.key_names` | |
| the value of one key: a string, an integer or a boolean, compared by kind | `KeyValue::{Str, Int, Bool}` (`1`, `"1"` and `true` differ) | `KeyValue` (a `Union`), `same_value` | |
| one token's keys, in declaration order | `Keys` (`get`, `iter`, `names`), `net.keys(place, token)` by value | `Keys.of(place, token)` (a `dict`) | |
| declaring a place's keys | `b.keys(place, names, extractor)`: names static, the extractor returning as many values → `BuildError::{DuplicateKeyName, KeysAlreadyDeclared}` | `ListPlaceNode(..., keys={name: fn})` or `keys=(attr, ..)` | |
| which tokens to keep | `Filter { clauses, places, prefix }`: `Filter::new().key_in(..).key_is_param(..).in_places(..).with_prefix(..)`, `filter.matches(&keys)`, `net.matches(&filter, place, token)` | `Filter(clauses, places, prefix)`, `Filter.where(class_=..)`, `in_places`, `with_prefix` | |
| one condition on one key | `Clause::In { key, values }` (OR within), `Clause::IsParam { key, param }` (a net parameter's current value, by wire name) | `Clause(key, values)`, `Clause(key, param=name)` | |
| a condition comparing a key with a key of the token another input of the same firing gets | **input clause**: `Clause::IsInput { key, input: InputKey { place, key } }`, `Filter::key_is_input(key, input, input_key)`; its edge is **bound**, the input its **source** (DESIGN §8.3); `{key, input: {place, port?, key}}` on the wire | `Clause(key, input=place, input_key=key)` | |
| every token a filter keeps, in place then token order | `net.query(&filter)` → `Vec<Match { place, token, keys, label, json }>` | `Query.matches(graph, filter)` → `Match` | |
| the same tokens as ids alone, nothing rendered | `net.query_ids(&filter)` → `Vec<(PlaceId, TokenId)>` (what the runner's projection counts and pages) | | |
| a key's values in order of first appearance | `net.distinct_values(key, places)` | `Query.distinct(graph, key)` | |
| per key, per value, the tokens holding it, kept by the net | the **index** (crate-private; never saved, rebuilt on import) | Python scans | |
| an input edge that chooses its token with a filter | **keyed edge**; `EdgeKind::is_keyed`, its filter in `TransitionInfo::filters` and on `EdgeInfo::Input` | keyed edge | |
| the token a keyed edge would choose now | `net.first_match(place, &filter)` (the first in queue order whose keys pass; places and prefix not consulted) | | |
| a keyed edge on a place that declares no keys | `BuildError::KeyedEdgeOnUnkeyedPlace { transition, place }` | | |
| the tokens a filter keeps, asked over the wire | the `query {filter?, token_limit?}` method → `{marking_version, count, matches: [{place, token, json?}]}`, `protocol::QueryResult` (PROTOCOL.md §13.3) | `query`, `wire.QueryResult` | |
| a key's values, asked over the wire | the `distinct {key, places?}` method → `{marking_version, key, values}`, `protocol::DistinctResult` | `distinct` | |
| a connection's filter, through which every read and notification of one net is projected | `set_filter {filter?}` (without `filter`: cleared); the runner's `Projection`, one per net (PROTOCOL.md §13.4) | `set_filter`, `_Net.filter` | |
| the line a connection gets in place of an `added`, `removed` or `mutated` about a token its filter hides | the `hidden {kind, place}` notification, `protocol::Notification::Hidden`, `HiddenKind` | `wire.Hidden` | |
| how many of a place's tokens the connection's filter lets through | `matching` beside `count`, written only while a filter is set; `PlaceMarking::matching`, `PlaceTokens::matching` | `matching` | |
| a token's keys on the wire / a `produced` entry with them | `protocol::Keys` (an object in declaration order) / `protocol::Produced` (`[place, id, label, color?]`, or five elements with keys, `null` for a missing colour) | `keys`, `Tokens.produced` | |

## Rust-specific conventions

- Getters are bare nouns (`enabled`, `count`), setters `set_` (`set_enabled`);
  `enable` and `disable` are sugar over `set_enabled`.
- Variants carry no `Error` suffix (`FiringFailed`, `TooManyFirings`);
  top-level error enums do (`BuildError`, `NetError`, `CommandError`).
- Ids: `PlaceId`, `TransitionId`, `TokenId`. Typed handle: `PlaceRef<T>`.
- A runtime error about an existing place or transition carries its id *and*
  a `name: String`: the name for the message, the id for a program to match
  on (`DistributionError` names both its transition and its place).
  Not-found errors carry the id only, `BuildError` names only, events ids
  only.
- Events are past tense: `Fired`, `Launched`, `Distributed`, `Failed`, `Added`,
  `Removed`, `Mutated`, `Toggled`.
- Output forms: *positional* (tuple), *routed* (by type), *named* (a struct
  deriving `Outputs`), *distribution* (explicit `Distribution` value).
- One constructor per type (`new()` plus chainable methods), and one spelling
  for each thing. Sugar, if ever wanted, is a macro (like `vec!`), not a
  second constructor.
