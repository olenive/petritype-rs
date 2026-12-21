# petritype-rs: Design

Typed, executable, observable Petri nets in Rust. A port of the Python
[petritype](https://github.com/olenive/petritype) library, redesigned around ownership instead of
runtime reflection.

Status: design settled 2026-09-19 and built since, with 0.1.0 the first release, 0.2.0 the first to speak version 2 of the net protocol and 0.5.0 the first to speak version 3 (§19.3.24). This document is the reference
for the first implementation. Vocabulary is fixed in
`dev-docs/NAMING_CONVENTIONS.md`. Open questions are listed at the end.

---

## 1. Goals

- **Easy to adopt.** Turning existing functions and types into an executable
  net should need derives, not rewrites. Few decisions per transition; the
  compiler catches wiring mistakes.
- **Typed.** Every place holds tokens of one Rust type. Wiring mistakes are
  compile errors, not runtime errors.
- **Executable.** Transitions are ordinary Rust closures. The net *is* the
  program.
- **Observable.** Every token has a stable identity. Every change is an
  event. Any visualiser (Bevy, egui, Graphviz, a web page) can mirror the
  net's state cheaply and inspect individual tokens.
- **Runtime-agnostic core.** No async runtime, no game engine, no I/O. A
  firing returns at launch and lands at a later call of the program's
  (`wait`, `catch_up`, the next `fire` or `step`), so any driver (a `for`
  loop, a Bevy system, tokio) decides when the net changes.
- **Public crate.** Stable API on its own semver; Bevy churn is isolated in an
  adapter crate.
- **Lightweight** in API surface and dependencies (core: `thiserror` only).

Non-goals for v1: persistence of markings (beyond a marking's JSON form,
export and import, which nets as tokens needed: §9, slice 16), distributed
nets, arc weights beyond one/all, timed Petri net semantics, topology
editing at runtime (designed for, not built).

## 2. Relationship to Python petritype

Kept, with the same meaning:

| Python | Rust |
|---|---|
| FIFO token extraction | `VecDeque::pop_front` |
| `list[T]` argument = take all tokens | a reset arc with a least of one (§4.4) |
| read and survey arcs | same, the transition function lent `&T` (§4.4) |
| presence required on an input arc, but for the arcs of every token, zero or more (2026-10-14) | same: a reset arc with no least and a survey arc (§4.4) |
| results per output arc by name, `Results(arc=value)` | a tuple by arc order, or a wiring struct by field |
| a result by type, along the one output arc it fits | routed output form, resolved at build time |
| a named placement function answering a `Placement` of arc names and tokens | `function.placement_function("name", f)` answering a `Placement`, by a typed handle of each arc |
| a firing launched in one call and landed in a later one | `fire` or `step`, then `wait` or `catch_up` |
| a firing reserved, then launched on request | same: `waits_for_launch`, `Net::launch` (§6.2) |
| concurrent mode: consume synchronously, land later | same |
| auto-concurrency, 1 unless declared; the enabling degree | same (§6.1) |
| a transition function on another thread unless its transition is inline | same |
| guard, priority, selector | same |
| Switch on / Switch off | same, stored in the net |
| a failed firing puts back what it took | same, always; `Failed` names the tokens |
| `assert_acyclic`, `assert_no_source_transitions` | build-time opt-in checks |
| fuse (`error_after_n_firings`), `RunSummary.quiesced` | driver features |
| `step`, `run`, `run_indefinitely` | same |
| tokens in places are the single source of truth; UI never mutates directly | enforced by `&mut Net` |
| `kwargs`, net parameters | `Param::<T>::named(name)` on the transition, `b.param(name, value)`, `net.set_param(name, value)` (§10) |
| `Place(keys={..})`, `Filter`, `Query.matches`, `Query.distinct` | `b.key(place, name, f)` per key, `Filter`, `net.query`, `net.distinct_values` (§8.3; with an index, which Python does without) |
| arcs that choose their token by a filter | a filter on the arc, `.filter(f)` (§8.3) |

Dropped, and why:

| Python | Reason |
|---|---|
| `isinstance` routing, subclass matching | no subtyping; enums replace unions |
| list-at-scalar-place "batch" heuristic, empty-list-matches-everything | `Vec<T>` and `T` are distinct types; `Vec::new()` knows its `T` |
| `allow_token_copying`, deepcopy, `id(token)` bookkeeping | ownership: no aliasing unless the author writes `Arc` |
| `Optional[...]` place types to make `None` routable | a return position of type `Option<T>`; place type stays `T` |
| `RunContext.observers` | observers belong to the net: `Net::observe` (§8.1) |
| `transition_history`, place histories, `token_history` | event log |
| `fired_since` | derivable from the event log; a transition's firings are its four counts (§4.1), and `last_fired` is the runner's `last_landed` (§19.3) |
| AST extraction, relationship graph, `@petri_net` registry | out of scope |
| pydantic validation | the compiler |
| `strict` flag | `Result` |

A transition function runs on a thread, inline, or, declared with
`transition_async`, as a task of the executor the program gives its net
(`Spawner`); how async functions differ by language is in
`dev-docs/LIBRARY_DIFFERENCES.md`.


## 3. Vocabulary

- **Place**: a typed bag of tokens, kept in order of arrival; the engine
  takes the oldest that would do.
- **Token**: one owned value of the place's type, with a `TokenId`.
- **Transition**: its transition function (a closure), the function it
  runs at each firing, plus input arcs, output arcs, an optional placement
  function, guard and priority, and a switched-on flag.
- **Arc**: a named, directed connection, known by its transition, its
  direction and its name. An input arc declares what it does with tokens
  (take or read them), how many (a number, the arc weight, or all) and
  which (any, or those a filter accepts); an output arc is a place with
  its name (§4.4).
- **Marking**: the set of all tokens in all places.
- **Switched on**: the author's on/off switch on a transition (`switch_on`,
  `switch_off`, `Switched`).
- **Enabled**: a transition that is switched on, has fewer firings in
  flight than its **auto-concurrency**, and has a binding, tokens its arcs
  accept that its guard passes. Its **enabling degree** is how many more
  firings it could start now. **Firable**: enabled, and **outranked** by no
  transition of higher priority firable or in flight in its net (§6.1).
- **Firing**: launch (take or read the inputs, start the transition
  function), then land the outputs or fail. A transition that **waits for
  its launch** first reserves: its tokens are held and its function waits
  for a launch (§6.2).
- **Quiescent**: nothing enabled and nothing in flight.
- **Inner net**: a net carried by a token, in a *nested* place; the net
  holding the token is the **outer net** (§6.6, slice 15). *Quiescent deep*:
  quiescent here and in every inner net that is not in a passive place.
- **Subnet place**: a place that holds one net of its own, its **subnet**,
  for the outer net's whole life, and no tokens; a **port place**, or
  *port*, is a place of the subnet that its definition marks, which the net
  around it reaches by the pair of the subnet place and the port's name
  (§6.7). A subnet is an inner net too.
- **Stepping rule**: how the nets in one place that holds nets, a nested
  place or a subnet place, take their turns beside the outer net, one of
  inner first (the default), take turns, outer first or passive (§6.6).
- **Group**: a named set of places and transitions of one net, stated in
  its definition, that only drawings read; a node is in one group or in
  none, and a net runs the same with or without them (§6.8). A group is a
  label on parts of one net, where a subnet place holds a separate net.
- **Key**: a named attribute of a token, a string, a whole number, a
  boolean or a number with a fraction, that its place derives from the
  token's value with a function the author declared, and which a token may
  lack where the function returns an `Option` (§8.3). A **filter** is a
  function of one token that says yes or no; a **query** asks a net for
  the tokens a filter keeps; an arc with a filter takes or reads the
  oldest token its filter accepts instead of the front one.
- **Presence**: what an input arc asks of its place before its transition
  may fire. A **reset arc** with no least and a **survey arc** ask none:
  they take or read every token there is, zero or more (§4.4).
- **Template**: a function registered by name that builds a net; a net
  built through one is **stamped** with it, and can then be saved, restored
  and **duplicated** (copied by building it again), §6.6, slice 16.

In the literature's terms this is a *coloured Petri net*: a token's value is
its colour and a place's type its colour set, with a transition function
where the textbook has arc expressions. A place is a multiset, as in the
textbook, kept in order of arrival. An inner net is the literature's *nets
within nets* (object nets). A subnet place is nearest to the *substitution
place* of the hierarchical coloured nets, joined to the net around it
through port places as there, with the difference that the inside is a net
of its own with its own stepping (§6.7). A token's display colour, given
by its place's `style`, is its fill.

## 4. Representation

### 4.1 Identifiers and counters

```rust
pub struct PlaceId(u32);        // erased; used in events and the read API
pub struct TransitionId(u32);
pub struct TokenId(u64);        // monotonic per Net
pub struct FiringId(u64);       // one firing in its net, counted from 1 (§8.1)

pub struct NetId(u64);          // process-unique, minted per NetBuilder; also names an inner net (§6.6); u32 until 0.4.0

pub struct PlaceRef<T> { place: PlaceId, net: NetId, _t: PhantomData<fn() -> T> }  // typed handle, 16 bytes
```

- Ids are **never reused**. A token passed on keeps its id in its net; a
  token removed or used up retires it. Ids do not give a place's order,
  arrival does. Removed places or transitions (future) leave tombstone
  slots so other indices don't shift.
- `PlaceRef<T>` is `Copy`, `Send`, `Sync` regardless of `T` (the `fn() -> T`
  phantom is deliberate). `.id()` gives the erased `PlaceId`.
- The three erased ids have explicit constructors (`PlaceId::new(index)`,
  `TransitionId::new(index)`, `TokenId::new(number)`), accessors
  (`index()`, `get()`) and `FromStr` as the inverse of `Display`, added
  2026-10-03 for a mirror of a remote net (§19) that numbers places in
  topology order and reads token ids off the wire. A hand-made id the net
  never issued is answered with `None` or `false`; it cannot become a
  `PlaceRef`.
- `Net` carries two change counters, plain `u64`s that increment by one:
  - `topology_counter`: connectivity changes only (place, transition, arc
    added or removed). v1 never bumps it.
  - `state_counter`: everything else (token added, removed, mutated,
    transition switched, a change inside a net inside it). The net's
    version, kept whether or not anything observes the net, not a firing
    count: a freshly built net is at 0 however it was seeded.
  - Not a counter of changes: each transition's four counts, `Counts
    {reserved, launched, landed, failed}`, one for each moment of a
    firing, a cancelled reservation and a dropped firing failing; for a
    transition that does not wait for its launch the first two move
    together, and what has not ended is what is left, worked out.
    `Net::counts` sums the net's own transitions', and a net inside counts
    its own. A save keeps landed and failed per transition (`"counts":
    {"Sit": {"landed": 2, "failed": 0}}`, only those above zero, `{}` for
    none); a restored or duplicated net has reserved and launched their
    sum, and a form without it loads zero. A net rebuilt at a reset starts
    from zero.
  - `emit` bumps `state_counter` once per event: a firing once per
    moment (`Reserved` when it waits for its launch, `Launched`, then
    `Landed` or `Failed`), a `Switched` once.
- `PlaceRef` is stamped with its net's `NetId` (an `AtomicU64` counter, one
  per process, an `AtomicU32` until 0.4.0, so that a process that builds
  nets for years cannot wrap it; not stable across runs). Every method that
  takes a `PlaceRef` compares the stamp first, so a handle from another net
  cannot index this one: infallible methods (`put`, `seed`, `transition`, ..)
  panic with both net ids in the message; fallible ones return
  `NetError::NoSuchPlace`. Needed because composition (§6.6) puts two nets'
  handles in one scope. `PlaceId` and `TransitionId` stay unstamped.
- **Changed 2026-10-09 (slice 15).** `NetId` was never serialised; it now
  is, one way. It is the stable id of an inner net in `Event::Nested`
  (§6.6), which a consumer follows a token by while its `TokenId` changes,
  so it has `get()`, prints as its bare number and, with `serde`, is
  `Serialize` (not `Deserialize`) as that number: an opaque, process-local
  id, not something to store and read back. A JSON reader that keeps
  numbers as doubles, JavaScript's, reads it exactly below 2^53; the runner
  spells it as a decimal string (`nested_id`), exact at any size, and reads
  one back as a `u64` in that spelling alone.

### 4.2 Places and tokens

Typed at the API boundary, erased inside:

```rust
struct PlaceSlot {
    meta: PlaceMeta,
    tokens: VecDeque<(TokenId, Arc<dyn Any + Send + Sync>)>,
}

struct PlaceMeta {
    name: String,
    type_name: &'static str,
    type_id: TypeId,
    debug: fn(&dyn Any) -> String,
    clone: Option<fn(&dyn Any) -> Arc<dyn Any + Send + Sync>>,   // None only for no_clone places
    #[cfg(feature = "serde")]
    to_json: Option<fn(&dyn Any) -> Result<serde_json::Value, _>>, // Some iff marked serializable
    #[cfg(feature = "serde")]
    from_json: Option<fn(serde_json::Value) -> Result<Box<dyn Any + Send + Sync>, _>>,
    nested: Option<NestedVtable>,   // Some iff place_nested (§6.6)
    stepping: Stepping,             // how its inner nets take their turns (§6.6); read only where nested
    keys: Option<Arc<KeysVtable>>,  // Some iff b.key was called (§8.3, slice 18)
}

struct KeysVtable {                 // one entry per b.key call, in order
    names: Vec<&'static str>,
    declared: Vec<KeyInfo>,         // each kind and whether it may be absent, read off its function's return type
    extract: Vec<Arc<dyn Fn(&dyn Any) -> Option<KeyValue> + Send + Sync>>,   // closures, so not fn pointers
}

struct NestedVtable {               // slice 15: T::nets and T::nets_mut of the token's Nested impl
    nets: fn(&dyn Any) -> Vec<(&str, &Net)>,
    nets_mut: fn(&mut dyn Any) -> Vec<(&str, &mut Net)>,
    #[cfg(feature = "serde")]
    duplicate: fn(&dyn Any) -> Result<Arc<dyn Any + Send + Sync>, NetError>,  // slice 16: T::duplicate
}
```

A token is stored behind an `Arc`, so that a firing holds a share of each
token it took while its place keeps another, until it lands (§6.6,
§7). Every path that changes a token where it
lies (the nets in a token stepped, marked or drained in place, a caller's
replace) or moves its value out takes exclusive access through
`place::exclusive`, `overwrite` or `into_value`, which panic if refused;
none of them reaches a taken token, so none is refused. A token on its way
in (a `Command`'s, a decoder's) is a `Box` until it is stored.

`to_json` became fallible in slice 16: a `Serialize` impl may refuse (a token
holding a net no template built), and a save must hear it. `Net::json` and
`Command::to_json` keep their old behaviour and show the refusal as a string;
`export_marking` returns it as an error. `duplicate` is the nested place's cloner,
fallible because it rebuilds nets: `Net::snapshot` calls it where an
ordinary place's `clone` would be (§4.3, §6.6).

`PlaceMeta` is a hand-rolled vtable: monomorphised generic functions
(`debug_of::<T>`, `clone_of::<T>`) coerced to plain `fn` pointers when the
builder knows `T`. Zero per-token overhead, no trait bound on the token beyond
what the builder method requires. The one entry that is not a `fn` pointer
are the key functions (slice 18): the author's closures, each wrapped where
`T` and its key type are known to take an erased token, and kept in an
`Arc`, so that `PlaceMeta` stays `Clone` and a snapshot shares them.

### 4.3 Token bounds

Universal bound: `T: Debug + Clone + Send + Sync + 'static`.

- `Debug`: labels for visualisers.
- `Clone`: `Net::snapshot()` alone. A transition function is lent the
  tokens its arcs take or read (§7), so nothing else clones one.
- `Send + Sync`: transition functions may run on other threads; the net
  lives inside a Bevy `Resource`, which requires both. Rejects `Rc`,
  `RefCell`, `Cell`.
- `'static`: tokens are owned data, not borrows.

Escape hatch: `place_no_clone::<T>()` drops the `Clone` bound (for `File`,
sockets, handles). Every arc works on such a place; it makes
`Net::snapshot()` return `Err`.

`place_nested::<T>()` (slice 15, §6.6) is the second: `T: Nested + Debug +
Send + Sync + 'static`, no `Clone`, because a `Net` cannot be cloned. It is a
no-clone place with all of the above, except, since slice 16 and with the
`serde` feature, `Net::snapshot()`: a snapshot copies each of its tokens with
`Nested::duplicate`, which rebuilds the token's inner nets from their templates
(§6.6).

Big data idiom: put heavy fields in `Arc`. Moves are free (a `Vec` is 24
bytes to move); `Arc::clone` is a counter bump; `Arc::make_mut` is
copy-on-write. Shared *mutation* requires `Arc<Mutex<_>>`, which is visible
in the place's type.

### 4.4 Transitions and arcs

```rust
struct TransitionSlot {
    name: String,
    inputs: Vec<(PlaceId, ArcKind)>,      // ArcKind { does: Does, count: Count }: what each arc declares
    input_names: Vec<String>,              // beside inputs: each arc's name
    filters: Vec<Option<Filter>>,          // beside inputs: Some exactly for an arc with a filter (§8.3)
    outputs: Vec<PlaceId>,                 // declared order: the index every output form tags a result with
    output_names: Vec<String>,             // beside outputs: each output arc's name
    // no routing field: a routed transition function's TypeId -> output index table is resolved from
    // types when it is wrapped (transition()) and captured by the erased closure; problems surface at build()
    function: Function,                    // erased: called on a thread or inline, or async; stays while a firing runs
    flights: Vec<Flight>,                  // its firings reserved or in flight, oldest first: id, tokens taken and read
    auto_concurrency: u32,                 // the most of those at once, 1 unless declared
    per_thread: u32,                       // how many calls of its transition function count for each of a run's threads
    counts: Counts,                        // reserved, launched, landed, failed (§4.1)
    guard: Option<GuardInfo>,              // same_key and designer's functions (guard.rs)
    priority: PriorityInfo,                // a finite number, or a function of the binding (priority.rs)
    switched_on: bool,
    inline: bool,                          // its transition function runs on the thread that launches it
    waits_for_launch: bool,                // a firing chosen is reserved until a launch (§6.2)
    real_time_limit: Option<Duration>,     // its own, or its net's once built
    external: Option<ExternalState>,       // reads_external_state: its answers are never kept (§6.1)
}
```

**Arcs as declared, 2026-12-02** (stage 2 of `dev-docs/API_BUILD_PLAN.md`). An
input arc declares what it does with tokens, how many and which. Five arcs
cover it, each made from its place by `new(place)`, given the rest by
chainable methods, and named last by `.named(name)`, which makes a
`NamedArc` (a struct of inputs names its arcs by its fields instead):

| arc | does | how many | function parameter | holds its transition back until its place has |
|---|---|---|---|---|
| `TakeArc::new(orders).named("order")` | takes | one, the oldest | `Lent<T>` | a token |
| `TakeArc::new(eggs).list_of(3).named("eggs")` | takes | 3, the oldest | `Vec<Lent<T>>`, oldest first | 3 tokens |
| `ResetArc::new(waiting).named("cars")` | takes | all, oldest first | `Vec<Lent<T>>` | nothing; with `.at_least(n)`, n tokens |
| `ReadArc::new(limit).named("limit")` | lends it to look at, where it lies | one, the oldest | `&T` | a token |
| `ReadArc::new(recipes).list_of(2).named("recipes")` | lends them, where they lie | 2, the oldest | `Vec<&T>`, oldest first | 2 tokens |
| `SurveyArc::new(promos).named("promos")` | lends them, where they lie | all, oldest first | `Vec<&T>`, possibly empty | nothing; with `.at_least(n)`, n tokens |
| `InhibitorArc::new(closed).named("closed")` | nothing; hands the function nothing | counts them | none | fewer than 1, or its `.count(n)` |

- **The rest.** `.filter(f)` on any arc chooses, or for an inhibitor arc
  counts, only the tokens a `Filter` accepts, wherever they stand (§8.3);
  a reset or a survey arc takes or lends every token its filter accepts,
  and its least counts those, or carries a filter over all its tokens
  instead, `.filter_all(name, f)`. `.reaching([..])`, on an arc that
  takes, names the ports of its tokens' nets that the transition function
  writes (§8.5).
- **Lists.** `.list_of(n)` on a take or a read arc makes a `ListOf<A>`,
  whose function parameter is `Vec<Lent<T>>` or `Vec<&T>`: the n oldest
  tokens its filter accepts, the arc weight. The number is a value, so
  data may set it; 0 is `BuildError::InvalidCount`. A list of 1 hands a
  list, to the transition function and to a guard, a priority or a
  selector, is refused by `same_key`, and is told from the arc without one
  (`Count::Number(1)` against `Count::One`), on the wire and drawn;
  whatever only counts tokens reads its number, 1, as for the arc without
  one. `.count` on a take or a read arc is a compile error pointing at
  `list_of`. Not taken: the number in the type, `[T; N]`, which data
  cannot set.
- **Inhibitor arcs, round 3a.** `InhibitorArc<T>` hands the transition
  function nothing, so it is no input of a tuple or a wiring (neither
  compiles): it is added on the transition,
  `.inhibitor(InhibitorArc::new(p).named("none"))`, and stands after the
  function's inputs among the transition's input arcs, `Does::Inhibit`
  with `Count::Number(n)`. Placing it in the tuple would need the
  function's arity to skip a position, which the typed layer cannot do
  without a parameter of type `()`. It enables its transition only while
  its place holds fewer than its count of tokens its filter accepts,
  counting every token in the place as the marking stands before the
  firing, one another arc of the same firing would take or read included;
  a token a firing in flight took is out of its place and not counted. It
  holds and takes nothing, may share its place with any arc, is never
  named by a `same_key`, and on a port does not hold the subnet still
  while its firing is in flight. In the concurrent driver a reset arc with
  a filter waits only for the busy tokens it would take. Refused at build:
  a count of 0 (`InvalidCount`). The type offers no least and no reach,
  and `list_of` on a reset or survey arc, or `reaching` on an arc that
  does not take, is a compile error with its own message.
- **Output arcs.** An output arc is a place with its name,
  `invoices.named("invoice")`, an `OutputArc<T>`, and carries exactly one
  new token each firing unless it declares otherwise after its name:
  `count(n)`, `as_many_as("arc")`, a range (`at_least`, with `at_most`,
  `at_most_any` or `at_most_as_many_as`), and `passing_on("arc")` for the
  tokens that input arc took, passed on (stage 4, step 1;
  `dev-docs/placerules.md`, rules 3 and 6). A transition's outputs
  are a tuple of them, `(priced.named("priced"), notes.named("notes"))`,
  or the struct of outputs `#[derive(Outputs)]` generates (§4.5), whose
  field is a place or `OutputArc::new(place)` with what it declares. A
  declaration no firing can keep to, or a transition function's type that
  does not fit its arc, is refused at build; a result that breaks its arc
  fails its firing as it lands (`OutputRefused`).
- **Names.** Every arc is named. A name is unique among a transition's
  inputs and among its outputs, and an input and an output may share one:
  a repeat is `BuildError::DuplicateArcName { transition, direction, name }`,
  an empty name `BuildError::EmptyName { what: Named::Arc { transition } }`.
  `TransitionInfo::input_names` and `output_names`, `ArcInfo::Input { name,
  .. }`, `ArcInfo::Output { name, .. }`, the `Topology` and the wire
  (§19.1) report them.
- **What the net stores.** `ArcKind { does, count }`: `Does::Take`,
  `Does::Read` or `Does::Inhibit`, and `Count::One` (a take or a read arc
  that declares no list), `Count::Number(n)` (a list, or an inhibitor
  arc's count) or `Count::All { at_least }`; `Count::weight` is the number
  for what only counts tokens. The filter stays beside it
  (`TransitionInfo::filters`), so the kind is `Copy`, and an arc chooses
  by a filter exactly when it has one. The engine asks it `consumes()` (a
  take or a reset arc) and `requires_presence()` (false for an arc of every
  token with no least, and an inhibitor arc). With `serde` the core's own
  form of an arc, not the wire's, is
  `{"arc":"input","name":"order","place":0,"transition":1,"does":"take"}`,
  with `"list_of":2` for a list, `"list_of":"all","at_least":0` for every
  token, `"count":1` for an inhibitor arc, and
  `{"arc":"output","name":"invoice","transition":1,"place":2}`.

The enabling rule is "every input place holds what its arc needs": its
count, or its least, of tokens its filter accepts (nothing at all for a
reset or a survey arc with no least), and fewer than its count for an
inhibitor arc. Arcs that share a place need enough there together.

**Arcs that share a place** (take arcs in 0.4.0, every kind since
2026-12-18, `rules/arcs.md` 10). Input arcs of one transition may share a
place, each with tokens of its own (`enabling.md` 1): two take arcs take
two oxygen radicals for one molecule; a take and a survey take one order
from a queue and read the rest.

- **Which tokens.** The search chooses (`search.rs`): the arcs of a number
  in declaration order, each its candidates oldest first, a token an
  earlier arc chose no candidate for a later one, going back where a later
  arc, the guard or a limit that depends on the tokens chosen finds
  nothing. Then a reset arc takes what they leave and a survey arc reads
  what is left, whatever the order declared. It replaced a greedy choice
  (2026-12-03) that left a transition waiting though a binding existed; the
  conformance net `crew` (`24_the_search_for_a_binding.json`) shows both
  runners going back. No cap: a cap would make "enabled" depend on a
  number.
- **The enabling check and the launch** ask the same search of the same
  marking. `binding` chooses every token before anything moves, so a key
  function or a `Clone` that panics leaves every token where it was;
  `take` counts past the tokens taken ahead of a position from the same
  place. No token serves two arcs, which landing relies on (`UNSHARED`).
- **Failure.** A failed firing puts each token back where it stood, by
  when it arrived, with its id.
- **Refused at build.** Two reset arcs, or two survey arcs, on one place
  (`ArcCannotSharePlace`): they would split what both accept by the order
  declared. Arcs that never fit their place's capacity together
  (`InvalidCount`, `InvalidAtLeast`).
- **Outputs** (2026-12-18, `rules/arcs.md` 21). Output arcs of one
  transition may share a place where each carries something else: at most
  one of new tokens, and at most one passing on each input arc. Two that
  carry the same are `DuplicateOutputPlace`, checked before routing. Their
  tokens arrive in declaration order, one passed back to its own place
  where it stood. A firing reserves room for the sum of their mosts less
  what it takes there; a reset arc feeding the place shares what the others
  leave among the arcs that follow it (`places.md` 8, 11).
- **Drawn.** Each arc is drawn: `petritype-dot` writes two `p -> t` lines,
  which Graphviz draws apart, and `petritype-layout` fans them
  (`Layout::fan`). `petritype-dot` writes an arc's name at it where it
  shares its place with another arc of its transition in the same
  direction, an inhibitor arc neither counted nor named. The wire names
  each arc, and each token a firing lists names its arc.

**Arcs on empty places, 2026-10-14** (slice 22, shared with the Python
track). An arc that holds its transition back until its
place has a token is right for a token the transition works *on*, and wrong
for a place it only needs to *look at*, or to empty, when something is
there: "every promotion running", "every subscriber to notify", where none
is a good answer. The workaround was an *empty twin*, a second transition
guarded on the place being empty, so *k* such places read by one
transition needed 2^*k* transitions. (A single token holding a list stays
right for an aggregate; these arcs are for members that must be individual
tokens.) A reset arc with no least and a survey arc require no presence
(`requires_presence()` is false).

- **Enabled** whatever the place holds, nothing included: the scan (§6.1)
  skips the presence check for such an arc. The transition's other arcs
  and its guard still apply. A reset arc, in the literature, empties its
  place and leaves the enabling rule alone; a survey arc is a pure data
  dependency with no effect on enabling at all.
- **Firing.** A reset arc takes every token, oldest first, into a `Vec`
  that is empty for an empty place; `Launched.tokens` names each, which
  may be none; the index forgets them as for any take. A survey arc lends
  every token where it lies (§8.4): it moves nothing, and
  `Launched.tokens` names each token as read.
- **Checks.** Neither shares its place with another arc of its transition
  (`ArcCannotSharePlace`). Both work on a place that cannot clone, a
  nested place among them. `assert_no_source_transitions` and `assert_acyclic` count only the arcs
  that *always* take a token (consuming and requiring presence), so a
  transition whose only input is a reset arc with no least is a source,
  and fires for ever on an empty place, and a loop closed only by such an
  arc is not a cycle of the proof's. The termination proof holds over the
  arcs it counts (§12): each transition still has one, fed from upstream
  of it, however many tokens such an arc carries round meanwhile.
- **Drawn** by `petritype-dot` with a hollow square at the tail
  (`arrowtail=obox`), a filled one for a least (`petritype-dot`'s table
  has the rest of the drawing). On the wire both say `"list_of": "all"`
  with `"at_least": 0` (PROTOCOL.md §5.1).
- **Not here:** returning a token to the front of a place from a
  transition function, a separate feature.
- **The examples**, each a conformance net of the protocol (PROTOCOL.md
  §11) with its net in a file of its own that a runner can include. The
  shop (`examples/shop.rs`, the net in `examples/shop/net.rs`) surveys:
  `Price Order` takes an order and surveys every promotion running, none
  included, and leaves them running (its wiring is quoted below). The
  traffic light (`examples/traffic_light.rs`,
  `examples/traffic_light/net.rs`) has one place, `Light`, whose one token
  is its colour, and three transitions: `Go`, guarded on green and someone
  waiting, takes every car waiting through a reset arc with no least and
  reads the light through a read arc; `Change`, unguarded, takes the light and writes the next colour
  back, so the light cycles for ever; `Hold` reads the light and waits for
  its launch, its reservation holding the light until a launch lets it go. Without "someone waiting" `Go`,
  declared first, would fire at every green taking nothing and the light
  would stick there; `Go` is what `assert_no_source_transitions` flags,
  its guard being what makes it safe, so the example does not ask for that
  check. `07_shop.json` and `08_traffic_light.json` drive them
  over the wire, and `tests/reset_and_survey_arcs.rs` holds both.

**Wiring by name, 2026-10-15** (slice 23). Tying a struct's fields to
arcs is called *wiring*; "binding" keeps the literature's sense, the
tokens chosen for one firing. A function is wired to a net in one of
three ways, on either side: **by position** (a tuple of inputs is the
parameter list, a returned tuple fills the outputs in order), **by name**
(a struct's fields, below) and **by type** (routed outputs, §4.5). Inputs
and outputs are both arcs: the input side has the arcs above, with
`Param<T>` beside them; the output side has one kind today, *put*, which
appends what a field is worth (§4.5), and a new one (replace, put at the
front, upsert by key) would be added as a type with an impl of its own.

Wiring by position goes wrong at the sizes a game reaches, twelve to
sixteen positions each way: an insertion shifts every later
parameter, two parameters of one type swap silently, and a struct of
*arcs* in the function's signature would tie a library function to one way
of reading its inputs. Wiring by name keeps the function's struct free of
places and arcs, so one function serves nets that read it differently:

```rust
#[derive(Inputs)]
pub struct Pricing<'a> { pub order: Lent<'a, Order>, pub promotions: Vec<&'a Promotion> }

// The shop: the front order taken, every promotion running surveyed.
PricingArcs { order: TakeArc::new(orders), promotions: SurveyArc::new(promotions) }
```

Another net fills the same fields with arcs of its own, a filtered take for
`order` or a read of two for `promotions` (`ReadArc::new(p).list_of(2)`), and
`price_order` does not change.

- **The derive.** `#[derive(Inputs)]` on a struct with named fields
  generates `<Name>Arcs<F0, ..>`: the same field names, one type parameter
  per field bounded by `Reads<field type>`, as visible as the struct,
  `Clone`/`Copy`/`Debug` where its inputs are (`#[wiring(arcs = "..")]`,
  or `inputs = ".."`, renames it). It refuses enums, unions, tuple and
  empty structs, type and const parameters, a second lifetime and a `where`
  clause, each with a message saying what to write instead. Each field is
  filled with an arc without a name, `TakeArc::new(orders)`, and the field
  names it: a named arc does not compile there, as an unnamed one does not
  in a tuple.
- **Hygiene (since 0.4.0).** The three derives write every path in full,
  `::core::clone::Clone` and the like for the wiring's derives and
  `::petritype` for the rest, and mark their impls
  `#[automatically_derived]`, so they compile in a `#[no_implicit_prelude]`
  module and beside a caller's own `Clone` or `Debug`.
  `#[wiring(crate = "path")]` and `#[routed(crate = "path")]` name the
  crate by another path, a renamed dependency or a re-export. The type
  parameters avoid every name the expansion writes beside them, the
  struct's and the wiring's included, so a struct called `F0` keeps its
  name, and the lifetime avoids every lifetime in the field types, so a
  `for<'a>` inside one is not shadowed. A key given twice in
  `#[wiring(..)]` or `#[routed(..)]` is a compile error. A field that
  `#[cfg]` leaves out needs nothing of the derive: the compiler removes it
  before the derive reads the struct.
- **`Reads<V>`**, implemented in the core one line per arc: `TakeArc`
  reads `Lent<'a, T>`, `ResetArc` and a take with a list `Vec<Lent<'a, T>>`,
  `ReadArc` `&'a T`, `SurveyArc` and a read with a list `Vec<&'a T>`, for any
  `'a`; `Param` reads `T`. A struct with a borrowed field has that one
  lifetime and the transition function takes `Pricing<'_>`; a field a read
  or survey arc fills borrows the firing's share of its token, as the arc
  does alone. The derive asks for the hidden engine half,
  `Extract<'a, V>`, `for<'a>`, which ties the field's lifetime to the
  cursor's (§16).
- **One position, several arcs.** The struct of arcs is one input
  position: it stands in the input tuple like an arc or a parameter,
  `(TakeArc::new(stamps).named("stamps"), TransferArcs { .. },
  Param::<Rate>::named("rate"))`, and the transition function takes the
  struct there. Underneath, `ArcSealed` describes into a vec and extracts
  from a cursor over the erased inputs, one per arc the position
  described; the builder, launch, restore, the index, the shared-place
  check, `TransitionInfo::inputs`, the topology and the wire see the flat
  list, the fields' arcs in field order, whatever order a literal writes
  them in, and nothing of the struct. `assert_no_source_transitions`
  counts the arcs inside a struct that always take a token, as anywhere
  else.
- **Errors.** A field wired to the wrong arc is an error at that field of
  the literal, "`TakeArc<Promotion>` cannot fill a field of type
  `Vec<&'a Promotion>`", with the struct's own field as the bound it
  broke; a missing field is rustc's own "missing field `promotions`".
  `Extract` is written out per arc rather than as one blanket impl over
  `ArcSealed`, which compiled too but gave a wrong arc a second error
  (E0271) naming the hidden trait. The derive implements the engine
  traits for each wiring itself: with a blanket impl in the core over a
  hidden wiring trait, rustc explained the plainest mistake, a place
  handle in the tuple, as that hidden trait not being satisfied.
- **Not here.** A struct of arcs is not accepted without the tuple around
  it: the blanket impl that would allow it puts two impls in reach of
  every input tuple, and the compiler then reports a place handle in a
  tuple as "not a tuple" and every mismatch of the outputs as a
  mismatch of the inputs; the tuple it is, and the message for a lone
  struct says so. Nested tuples of arcs, `Group`, and arrays of arcs as a
  position are not public API.
- **The example** is the shop (`examples/shop/net.rs`), wired by name on
  both sides. `tests/wiring.rs` holds the rest: a struct of arcs beside a
  plain arc and a parameter (`a_struct_of_arcs_is_one_position_among_others`),
  one wiring reused by two transitions
  (`a_wiring_is_a_value_that_can_be_reused`), a `Param` field, an
  `Option<T>` output field, and a till, one transition with fourteen
  inputs and thirteen outputs through one struct each.

Transition functions are `Fn`: no function of a net keeps state between
firings, so what must be remembered is a token, which a save holds and a
drawing shows. What a transition function captures must be `Send + Sync`:
`Arc`, `Mutex` or atomics for what it shares with its host. So is a
placement function.

A guard, a filter, a key function and a priority are handed the tokens
themselves, by reference, never copies (the owner, 2026-12-04): they are
asked far more often than a transition function runs, and the designer is
trusted not to change a token in one. A guard names the input arcs and
parameters it reads and is handed only those (§5). The first form, handed
every input of the transition function and checked by the compiler, was
dropped on the same day: a transition function then had to take what only
its guard needed, and the search could not pass over the arcs a guard does
not read.

### 4.5 Outputs

Output places are declared in the builder (topology needs the list), as a
tuple of output arcs, each a place with its name (`count.named("count")`),
or as the struct of outputs `#[derive(Outputs)]` generates, filled with
bare place handles, each output arc named by its field. Outputs are of one
kind today, *put*, which appends the tokens a value is worth to its place.
The transition function's **return type**, and the outputs it meets,
select one of three forms, whose tokens land arc by arc in the order the
arcs are declared; or a placement function composed after the transition
function answers the outputs itself:

**Positional**: the return type is a tuple. Position *i* goes along output
arc *i* and is `T`, `Option<T>` or `Vec<T>` for its place's `T` (trait
`IntoTokens<T>`), checked at compile time: a wrong order between
*different* types does not compile, and between *same* types the order
alone tells them apart.

```rust
(heavy.named("heavy").at_most_any(), light.named("light").at_most_any(), count.named("count").at_most(1))  ⇐  |ps: Vec<Parcel>| -> (Vec<Parcel>, Vec<Parcel>, Option<u32>)
```

**Named** (slice 23, §4.4): the return type is a struct that derives
`Outputs`, and the outputs are the struct of outputs generated for it,
`<Name>Arcs`, whole: each field goes to the place wired to its name,
whatever order the literal writes them in, and is `T`, `Option<T>` or
`Vec<T>` for that place's `T` (trait `Accepts<V>`, implemented for
`PlaceRef<T>` through `IntoTokens`, where a future output kind adds its
own impl). The struct names no place, so one library function's result
goes to different places in different nets, and the order a tuple would
make the author keep is replaced by the field names.

```rust
#[derive(Outputs)]
pub struct Priced { pub priced: Receipt, pub savings: Vec<Saving> }

PricedArcs { priced, savings }  ⇐  fn price_order(p: Pricing<'_>) -> Priced   // the shop
```

The struct of outputs is never a position inside a tuple of outputs; its
fields are the output arcs, named for them, field *i* to output *i*. A
struct that derives both `Routed` and `Outputs` is unambiguous: the routed form asks for
a tuple of outputs, so the struct is routed whole where the outputs are a
tuple and wired by name where they are its own struct of outputs.

**Routed**: the return type is not a tuple, and the outputs are a tuple.
Each emitted payload goes along the one output arc its type fits. Order of
output arcs is irrelevant.
Trait `RoutedOutput` (`petritype::routing`) lists the payload types
(`describe`) and emits them (`emit`); implemented by `#[derive(Routed)]` on
an **enum** (each single-field tuple variant `V(P)` sends `P` along the arc
`P` fits; a unit variant emits nothing) or on a **struct** (a leaf, routed
whole by its own type), by `Either<A, B>` (our own
enum), and by `Option<T>` / `Vec<T>` whose `T: RoutedOutput` (`None` emits
nothing; a `Vec` is always a batch). Payloads are leaves: `Batch(Vec<Job>)`
is one token at a `Vec<Job>` place. There is deliberately **no impl for a
bare `T`**: it would overlap `Option<T>` / `Vec<T>` under coherence and make
`Option<u32>` ambiguous at the call site (E0283). A bare std value uses the
positional 1-tuple `(value,)`; a bare user type derives `Routed`.

```rust
(successes.named("successes").at_most(1), uncertain.named("uncertain").at_most(1))  ⇐  |d: ScrapedData| -> Outcome   // enum Outcome { Ok(SuccessfulScrape), Unsure(UncertainScrapeResult) }
```

Build-time checks for routed transition functions (`BuildError` naming
transition and type):
- every payload type fits exactly one output arc, its place of that type
  (`UnroutableOutput` / `AmbiguousOutput`: use positional or a newtype);
- every output arc is reachable by some payload type (`UnreachableOutput`:
  the diagram must not lie).
- The `TypeId -> output index` table is resolved from types alone when the
  transition function is wrapped, so `transition()` stays infallible; the
  first problem per transition is kept by the builder and reported by
  `build()`.

**Placement function**: a named function composed onto the **transition
function**, `function.placement_function("name", f)`, before
`transition()` erases the function's return type. It is handed the
function's result alone, of any type, runs with it while the firing is in
flight, and answers a `Placement`: an ordered list of typed
`(output arc, token)` pairs, and nothing else. A transition function never
returns a `Placement`: without a placement function it does not compile,
and with one the net is refused when built
(`TransitionFunctionGivesPlacement`; no bound refuses one type alone, so
the type is compared). Its tokens land in the order of the list, so two
arcs into one place may be interleaved; a token passed back to its own
place keeps its position. It is for data-dependent routing among arcs into
same-typed places, dynamic fan-out, or an order of arrival, and keeps
**domain functions unchanged**: `make_a_ball` knows nothing about the net.
If the transition function returns `Result<R, E>`, `f` takes `R` and an
`Err` fails the firing without calling it.

Each arc is named by a handle, `OutputArcRef<T>`, taken from the arc as
declared (`arc.arc_ref()`, or from a struct of outputs by the field,
`arcs.heavy_arc_ref()`), never by a place, since output arcs of one
transition may share one. The handle carries the place's type, so a token of
another type does not compile; it is used by reference, so nothing is copied
per firing.

```rust
let balls = (red.named("red").at_most(1), blue.named("blue").at_most(1), other.named("other").at_most(1));
let (to_red, to_blue, to_other) = (balls.0.arc_ref(), balls.1.arc_ref(), balls.2.arc_ref());
b.transition("Make a Ball", (TakeArc::new(paint).named("paint"),), balls,
    make_a_ball.placement_function("by_colour", move |ball: Ball| {
        let arc = match ball.color.as_str() { "red" => &to_red, "blue" => &to_blue, _ => &to_other };
        Placement::new().along(arc, ball)        // along(&OutputArcRef<Ball>, Ball): type-checked; chainable
    }));
```

A handle cannot know its transition, which does not exist yet when the arc is
declared: it names its arc by name and place, with its net. As the firing
lands, before anything is written, the arc is found among the transition's
output arcs; one of another net or none of them fails the whole firing
(`PlacementError` inside `FiringFailed`), as in any failure (§7). There is
no build-time reachability check: a `Placement` may never name some declared
output arc. The name is one of the net's function names, refused empty or
taken as a guard's is, and is drawn (`placement by_colour`) and listed on
the wire.

Rules common to all forms:
- `Result<Outputs, E>` always means failure (§7), never routing. Two-way
  routing uses `Either<A, B>` or a derived enum.
- Zero output places ⇒ the transition function must return `()`. A
  non-unit return with no outputs is a build error, not a silent discard.
- A token a transition function makes gets a fresh `TokenId`, one passed
  on keeps its id in its net, and a used-up token's id retires (§4.1).
  Lineage is implicit in a firing's `Launched` and `Landed`, which share
  its `FiringId`.
- Fan-out of one value to two places is an explicit `.clone()`. A
  `Broadcast(value)` helper (clone into every output place of that type) is
  deferred until asked for.
- **The form is not read back** (since stage 2, round 5c): every form
  gives its result per output arc by name, so the read API and the
  topology list an output arc by its name, its ends and what it declares,
  and the wire by its name and its ends. A tuple's
  positions and a wiring struct's fields are the arcs in listed order. A
  placement function is listed by its name alone.

## 5. Builder API (the author's view)

```rust
use petritype::{Guard, Lent, NetBuilder, ReadArc, ResetArc};

#[derive(Debug, Clone)]
struct Parcel { id: u32, weight: f32 }

#[derive(Debug, Clone)]
struct Config { max_weight: f32 }

let mut b = NetBuilder::new();

let inbox  = b.place::<Parcel>("Inbox");            // PlaceRef<Parcel>
let heavy  = b.place::<Parcel>("Heavy");
let light  = b.place::<Parcel>("Light");
let count  = b.place::<u32>("Count");
let config = b.place::<Config>("Config");
b.seed(inbox,  [Parcel { id: 1, weight: 3.0 }, Parcel { id: 2, weight: 30.0 }]);
b.seed(config, [Config { max_weight: 10.0 }]);

let weigh = b.transition(
    "Weigh",
    (ResetArc::new(inbox).at_least(1).named("parcels"), ReadArc::new(config).named("config")),
    (
        heavy.named("heavy").passing_on("parcels").at_least(0),  // part of what `parcels` took
        light.named("light").passing_on("parcels").at_least(0),
        count.named("count").at_most(1),                         // an Option: none or one
    ),
    |parcels: Vec<Lent<Parcel>>, config: &Config| {   // a take lends `Lent<T>`, a read `&T`; a list for more than one
        let n = parcels.len() as u32;
        let (h, l): (Vec<_>, Vec<_>) = parcels.into_iter().partition(|p| p.weight > config.max_weight);
        let on = |v: Vec<Lent<Parcel>>| v.into_iter().map(Lent::pass_on).collect::<Vec<_>>();
        (on(h), on(l), Some(n))                          // positional: passed on as they are
    },
)
.guard(Guard::function("any_heavy", ("parcels", "config"), |parcels: &[&Parcel], config: &Config| {
    parcels.iter().any(|p| p.weight > config.max_weight) // handed what it names, by reference
}))
.priority(1.0)                                           // or Priority::function(name, asks, f)
.auto_concurrency(2)                                     // up to two firings in flight at once; 1 unless declared
.real_time_limit(Duration::from_secs(60))                // the net's, five minutes by default, unless declared
// also .inline(), .per_thread(n), .waits_for_launch(), .reads_external_state(ExternalState::new())
.id();                                                   // TransitionId, only if needed later

let net = b.build()?;   // Result<Net, BuildError>
```

The same transition may wire its transition function by name instead
(§4.4, §4.5): a library function takes and returns structs that name no
place and no arc kind, and the net wires their fields through the structs
`#[derive(Inputs)]` and `#[derive(Outputs)]` generate. The struct of
inputs is one input position, so it goes in the input tuple beside any
other inputs; the struct of outputs is the whole of the outputs.

```rust
#[derive(Inputs)]  struct Batch<'a> { parcels: Vec<Lent<'a, Parcel>>, config: &'a Config }
#[derive(Outputs)] struct Weighed   { heavy: Vec<PassOn<Parcel>>, light: Vec<PassOn<Parcel>>, count: Option<u32> }

fn weigh(batch: Batch<'_>) -> Weighed { /* .. */ }  // knows nothing about the net

b.transition(
    "Weigh",
    (BatchArcs { parcels: ResetArc::new(inbox).at_least(1), config: ReadArc::new(config) },),
    WeighedArcs {
        heavy: OutputArc::new(heavy).passing_on("parcels").at_least(0),
        light: OutputArc::new(light).passing_on("parcels").at_least(0),
        count: OutputArc::new(count).at_most(1),
    },
    weigh,
);
```

Builder ergonomics:
- **Transitions chain.** `transition()` inserts the transition and returns a
  `TransitionBuilder<'_>` (holds `&mut NetBuilder` + the id); `.guard`
  and `.priority` mutate in place and return the handle
  (`.placement_function` is on the transition function, see §4.5); `.id()`
  yields the `TransitionId` when needed. Id-taking methods on `NetBuilder`
  exist underneath but are not the documented way.
- **Places don't chain.** `b.place::<T>(name)` returns `PlaceRef<T>` directly;
  most places have no options. The few options are `b.seed(p, ..)`,
  `b.serializable(p)`, and the `place_no_clone::<T>(name)` variant.
- Net-level options: `b.label_limit(n)` (default 100 chars, as Python).
- While a `TransitionBuilder` is alive, `b` is borrowed: declare places first.

Conventions:
- Annotate closure parameter types. Inference through the arity trait is not
  reliable, and the annotation doubles as documentation.
- Transition functions, guards and priorities are `'static`: capture place
  handles with `move` (`PlaceRef` is `Copy`, so it costs nothing). A guard
  names the input arcs and parameters it asks for and is handed those by
  reference (`&T`, `&[&T]` for a list), never the net; the names and the
  types are checked at build (`GuardRefused`, `guard.rs`).
- Input arity is capped at 16, where Bevy's `IntoSystem` and axum's handlers
  stop (12 until 2026-10-15; `src/arity.rs` says why). Output arity
  likewise. Inputs and outputs are always tuples: a single one needs the
  trailing comma, `(TakeArc::new(p).named("n"),)` and `(count.named("count"),)`, and the empty tuple `()`
  means none.
- Transition functions may return `Outputs` or `Result<Outputs, E>` where
  `E: Error + Send + Sync + 'static` (trait `IntoOutcome`).
- Beside the tuples, inputs and outputs may be wired by name: a struct of
  arcs is one position of the input tuple (alone, `(BatchArcs { .. },)`),
  and a struct of outputs is all of the outputs, never inside a tuple. A
  struct has no cap of its own, so a transition function with more inputs
  or outputs than the tuple cap allows takes them as one struct each; the
  net still sees every arc, in field order. Prefer it for a library
  function that more than one net wires, or wherever two parameters of one
  type could swap.
- Mismatch errors use `#[diagnostic::on_unimplemented]` so the compiler says
  "transition function parameters do not match its input arcs", not a
  trait soup.
- Prefer routed outputs when types are distinct: no order to keep track of.

## 6. Firing semantics

### 6.1 Enabled transitions and selection

A transition is **enabled** iff its `switched_on` switch is on, it has
fewer firings reserved or in flight than its auto-concurrency
(`TransitionBuilder::auto_concurrency`, 1 unless declared), and a binding
exists: a choice of tokens for every input arc that the arcs' filters and
its guard accept (`search.rs`). A guard is asked once the arcs it names
have chosen; arcs nothing ties together choose apart, and one no guard
asks of through the index alone. `Net::enabled()` lists the enabled
transitions in declaration order; `Net::is_enabled(t)` asks about one.
The author's on/off switch is a separate question: `switch_on`,
`switch_off`, `is_switched_on`.

Its **enabling degree** (`Net::enabling_degree`) is how many firings a
`step` would start: the search repeated, oldest tokens first, setting
aside what each firing would take, up to what auto-concurrency still
allows. Only free tokens count, so a transition whose arcs are met only by
tokens in use (read by a firing, carrying a net with a firing in flight,
or kept by an abandoned function) is enabled with degree 0, *waiting for a
free token* (`Net::is_waiting_for_free_token`).

**What a net keeps** (`kept.rs`): per transition, the answer it last
worked out (whether it can launch and with which binding, that binding's
priority, the enabling degree), worked out again only once a change that
can reach it marks it: a token arriving, leaving, taken, read or freed in
a place it has an arc on, or a change in a net such a token carries; a
parameter its guard, filter or priority names; its own switch, launch or
landing. So those functions may depend only on what they are handed. A
transition one of whose functions reads what the net does not hold is
marked `reads_external_state`, with an `ExternalState`: it is asked again
at each choice and reading, the mark is drawn and sent, and its
`recheck_every`, an interval on the net's clock (§6.5), asks a waiting run
to ask again after that long. The hold
on a net, the thread limit, the refusal while an abandoned function runs
and the selector's turn are read at every choice.

The presence condition is asked only of an
arc whose kind `requires_presence()`: a reset arc with no least or a survey
arc takes or reads every token its place holds, zero or more, and is
satisfied by an empty place, so it never holds its transition back (§4.4).
Such a transition is enabled when its other arcs and its guard say so; one
whose only inputs are such arcs is enabled whenever it is switched on and
home, and is a source (§12).

Selection: a priority, a finite number (0 unless declared) or a named
function of the binding's tokens and the parameters it asks for, holds
lower transitions back. A transition is **firable** when enabled, due if
it is timed (§6.5), and nothing of higher priority in its net is firable
or in flight (`Net::is_firable`; what holds it back, `Net::outranked_by`);
a firing keeps its launch priority, a reserved one holds nothing back
until its launch, and a timed one not yet due holds nothing back. The
net's one selector,
given at build (`NetBuilder::selector`), is handed the firable transitions
that can launch now, by id and name, and the parameters it names, of the
timed ones only those due earliest; without
one the tie-break picks. A choice that cannot be made is an error,
`SelectionFailed`: a priority that is not finite, a timing that failed, a
selector that declines or answers what it was not offered. Nothing fires
and the cursor stays. A named `fire` or a press of a transition not yet
due is refused, `NotDue`, and of an outranked one, `Outranked`.

The tie-break is part of the definition, `TieBreak::FirstDeclared`
(default, the Python rule), `LastDeclared` or `RoundRobin`, given with
`NetBuilder::tie_break` and fixed once the net is built, so that what the
topology sends and a drawing shows stays true. With FIFO places the first
drains a pipeline in batches and the second lets each token flow through
before the next enters; a selector ignores it. `NetBuilder::resettable()` /
`Net::is_resettable()` record the author's promise that rebuilding the net is
a true reset.

`TieBreak::RoundRobin` is Python petritype's `tie_break="round_robin"`.
Among the transitions it is offered, in declaration order, the
default selector picks the first one declared *after* the transition it
chose last, the *cursor*, wrapping to the first when none follows; with no
cursor yet it picks the first declared. The cursor is the declaration index
of the default selector's last choice taken to be fired, one per net, inner
nets included; it moves under any tie-break and only round robin reads it.
An unnamed `fire`, each launch of a `step`, the drivers and the runner take
the choice.
A custom selector neither reads nor moves the cursor, nor does a named
`fire`; a switched-off transition is not enabled, so never a candidate. Each
launch of a concurrent sweep is a choice taken to be fired, and moves it
(§6.4). The cursor lives in memory only: a fresh net, a net restored
from JSON or duplicated, and a reset (a rebuild) start their round afresh.
A FIFO pipeline alternates its stages under it, and transitions competing
for one place take turns. No wire change: PROTOCOL.md §5 carries no
tie-break.

### 6.2 Launched, in flight, landed

```rust
let firing = net.fire(t)?.expect("named");  // launch: take what each arc takes, share what it reads; Launched; the transition function starts
firing.id(); firing.transition(); firing.path();  // id: the FiringId its events carry (§8.1)
let outcomes = net.wait(&[firing])?;        // land what returns until it has ended: Outcome::Landed or Outcome::Failed
net.catch_up() -> Vec<Firing>               // land what has returned, fail what is out of time; never blocks
net.fire_with(t, Launch::WAIT)?;            // launch and wait in one call; Launch::threads sets the thread limit (§6.4)
net.launch(t, value)?;                      // launch the oldest reservation of t, or a reserved firing by id
net.in_flight() -> Vec<TransitionId>; net.firings_in_flight(); net.firings_reserved()
```

- **A `Firing` is a small value**: its id, its transition, the way down to
  its net (`path`, `nested_ids`) and, once it has ended, its `Outcome`,
  `Landed { produced }` or `Failed(FiringFailed)`. Clones are the same
  firing, and one dropped leaves its firing to land all the same. The net
  keeps the firing's share of each token it took, which the place keeps
  marked taken (§7), and of the transition function; nothing borrows
  `Net`.
- **A firing reserved.** A transition declared `waits_for_launch`
  reserves the firing a `fire`, `step`, run or press chooses: its tokens
  are taken or read and held as at a launch, it has its id, `Reserved` is
  told and counted, and its transition function waits. It takes no thread,
  runs no real-time limit, holds nothing lower back and counts against its
  auto-concurrency. `Net::launch`, a control whose action is launch, or
  the wire's `launch` starts it, handing the transition function a `Value`
  it reads as `FiringInfo::launch_value`; from there it is in flight like
  any other, its `Launched` carrying the value and no tokens. A refused
  launch, one while its transition is switched off (`NotEnabled`)
  included, leaves the reservation standing. A reset, a load or
  `cancel_in_flight` ends it as `Failed`, kind `Cancelled`, its tokens
  back; `Net::cancel`, a cancel control or the wire's `cancel` ends one
  so, switched on or off. A net carried by a reserved token is held from
  the reservation, and a run with only reservations left returns, saying
  it waits for a launch. A token whose net has a firing reserved, at any
  depth, is not consumed with it: an arc that takes passes it over
  (`CarrierBusy`) unless its declarations pass on every token it takes, or
  it declares `cancels_reserved`, which cancels those reservations as its
  firing lands; and a transition function's removal of it fails its
  firing, so a reservation lands in the tree it was made in or is
  cancelled.
- **The net changes only inside a call.** A transition function's result
  waits with the net once it has returned, until the next `wait`,
  `catch_up`, `fire` or `step`, each of which lands what has returned
  before anything else, or a run (§13). `wait` refuses a firing in flight
  in another net (`ForeignFiring`).
- A read or survey arc leaves its tokens in their place, and the firing
  holds a share of each until it lands, so no transition function runs
  inside the launch. Any number of firings read one token; an arc that
  takes passes over a token being read for the oldest free one, and a
  reset arc waits until none it would take is being read. A transition
  that fits only tokens being read is enabled and cannot launch: a named
  `fire` refuses it with `TokensBeingRead`, naming the reader, and the
  selector is offered only what can launch. Removing, replacing or setting
  a token being read, or reaching into one that carries a net, is refused
  with `BeingRead`; a deep step and the concurrent driver pass over a net
  a reader holds. Being read is the token's own share count
  (`place::is_read`), so a firing that ends frees what it read.
- Landing is atomic: every target place is checked before any token is
  written.
- A failed firing puts its tokens back, emits `Failed` and ends with
  `Outcome::Failed`: a transition function's failure is its firing's
  outcome, not an error of the call that launched or waited.

### 6.3 Sequential

```rust
net.fire(None) -> Result<Option<Firing>, NetError>   // the net's choice, in this net or a net inside; Ok(None): nothing could fire
net.fire(t)    -> Result<Option<Firing>, NetError>   // named: launched, or refused
net.step()     -> Result<Vec<Firing>, NetError>      // a maximal step of this net's own transitions (§6.4)
```

Each returns at launch, or at the reservation for a transition that waits
for its launch (§6.2). An unnamed `fire` is one firing, of this net's
choice or inside a net it holds, in the order the stepping rules of the nested places give (§6.6),
an inner one launched, run and landed within the call. Deterministic given
the selectors: the basis for tests and replay. A named `fire` ignores the
selector and is refused, nothing changed, for the first of
`UnknownTransition`, `FunctionStillRunning`, `NetHeld`, `NotEnabled` (with
its `reason`), `Outranked`, `TokensBeingRead` or `CarrierBusy`, and
`WaitingForThread`. A press of a fire control is a named `fire`
(`Pressed::Fired`, or refused as `PressError::Fire`). A transition
function's failure is its firing's `Outcome`, never an error of these
calls.

Every launch, `fire` and `step` included, is judged against the thread
limit (§6.4). A net a waiting transition of a net around holds still
(`rules/nets-inside-nets.md` 21) refuses a `fire` or `step` (`NetHeld`)
and a run (`DriverError::NetHeld`). A call waits for the firings it
launched only when asked: `Launch::WAIT`, `wait`, and the sequential
driver. A transition function runs on another thread unless its transition
is inline or it is async (§6.5).

### 6.4 Concurrent

```
loop:
    while t = the net's choice among those firable as the sweep began whose transition function can start now:
        launch t, or reserve it         // tokens leave the place now; peers cannot take them
        start its transition function on a thread of the run, or inline
    land what has come back
    if the sweep launched nothing: wait for a landing
    stop when nothing enabled and nothing in flight
```

- A tree has one thread limit and one count, its threads in use, both kept
  with the clock the tree shares, so that every net of it, lent by a scope
  or read alone, reads and judges by them (`Net::threads`,
  `Net::threads_in_use`). The number a run, `fire`, `step` or `launch` on
  any of its nets states (`threads` of `Mode::ConcurrentWith` or `Launch`)
  is in force in the whole tree until another is stated; a call that states
  none is judged by it, 16 on every machine before any. A net that leaves or
  enters the tree with its token takes its own calls out or brings them in.
  `Net::step` is one sweep of the loop above, a maximal step of the net's
  own transitions at the priority level fixed as it begins, each launched as
  often as its auto-concurrency, its tokens and the limit allow, returning
  at launch. A call of a transition function on a thread uses
  `1 / per_thread` of it (`TransitionBuilder::per_thread`), summed exactly in
  whole numbers (`thread_limit.rs`), from its launch until the net records
  how it ended, an abandoned one until its return is told, so the count
  changes only at a call on a net; an inline or async one uses none. A
  firing launches only when its function can start: one whose share does not
  fit is *waiting for a thread*, firable, holding lower ones back and not
  offered, its tokens in their places. A thread the system refuses while a
  function runs on a thread is the same wait; with none in flight it is
  `ThreadUnavailable`. A sweep that launched is followed at once by the
  next, so a transition a launch enables does not wait for an unrelated
  landing. No firing waits in a queue with its tokens taken and its limit
  counting.

- Consuming synchronously in the launch sweep is the conflict resolver. No
  locks.
- Each launch of a sweep is the net's own choice, made as an unnamed
  `fire` makes it (§6.1): the custom selector, else the tie-break, the
  round robin's cursor moving with each launch. It is offered those that
  can launch now, in declaration order, and after each launch the choice
  is made afresh until nothing is offered or the selector declines. A net
  with no selector, no priority and the default tie-break launches in
  declaration order. A choice that cannot be made stops the run after the
  firings in flight have landed. Python's `step` asks its selector the
  same way.
- The nets inside the net, at any depth, launch beside it in the same
  way, each by its own choice, within the same thread limit, as the
  stepping rules let them go, and a token whose nets have a firing in
  flight is passed over by every arc that takes until it lands (§13).
- `Net::in_flight()` lists the transitions with a firing in flight, and
  `Net::firings_in_flight()` and `firings_reserved()` the firings, for
  visualisers.
- A guard is handed tokens that are in their places; one a firing in
  flight took is not there.
- Completion order is wall-clock dependent; no deterministic replay in this
  mode.

### 6.5 Time

A net goes by a clock so that a cadence, a delay or a deadline is part of
the net, drawn and enforced, where a transition function or a guard
reading the time kept it out of sight; and so that a simulation or a test
goes through a day of it in no real time, the same every time.
`dev-docs/clockrules.md` holds the rules and their reasons; the modules
`clock` and `timing` say how.

- **One clock for a tree of nets** (`Clock`), chosen when the outermost
  net is built: real, the time of day, or simulated, from a start,
  standing still until advanced or moving at a rate. Every instant a net
  tells is on it, a whole millisecond from 1970 to the wire's last,
  9999-12-31T23:59:59.999Z. The nets of a tree share it rather than have
  it handed down, because a net inside is also read and stamped by itself,
  lent to a scope or a transition function, with no way up. A net with a
  firing reserved or in flight comes under no other clock, since that
  firing's instants are of the clock it went by. A duplicate has a copy; a
  save keeps none yet.
- **Real time is read from the clock's source** (`RealTime`): the
  real-time limit, a firing's time left, `wait`, and the drivers' waits
  and pace. A test gives it a `ManualTime`, whose every move wakes a wait
  on it, so that no test sleeps. A browser's frame loop asks `recheck_in`
  or `next_due`, neither of which blocks.
- **A cadence or a delay is a timed transition** (`timing`): firable once
  due, the due instant worked out from the instant it became enabled by
  `after`, `every`, `daily_at` at a fixed offset, or a designer's `Fn`,
  which keeps nothing. A guard or a selector that read the time for a
  cadence becomes one; a guard that reads anything else outside is marked
  `reads_external_state`, and its `recheck_every` counts on the net's
  clock. Enabled is noted once each change is whole, so a token taken and
  put back within one does not start a wait over, and only the timed
  transitions a change reached are asked, so an untimed net pays nothing.
  A late one fires once, in due order, and nothing is made up. A net whose
  only work waits for the clock is not quiescent: a run ends there on a
  clock that stands still, or advances it to each due instant up to its
  `until`, and sleeps until the next on a clock that moves. A run about to
  end or sleep goes on at once where what it asks again of external state
  can launch, once until a round does something, so that it never spins.
  `petritype/examples/web_scrape.rs` paces its fetches so.
- **A firing may have a net-time deadline**, worked out once at its
  launch: a second limit beside the real-time one, ended the same way
  (`FunctionWatch`), by the one first found passed, the real-time one
  where one look finds both, since nothing keeps which came first. A run
  never advances to a deadline, since a firing in flight is not at rest.
  What is due at one instant in one net comes timed transitions first,
  then rechecks, then deadlines.

Decided 2026-12-06 for the limits below, and 2026-12-12 for the clock; the
code says how.

- **A transition function runs on another thread unless its transition is
  inline or it is async**, so that something can watch it against its
  limit. The launch starts that thread and the function on it, so where no
  thread can be had it is refused before it takes anything (§6.4: a wait,
  or `ThreadUnavailable` with none on a thread), and in a browser only an
  inline transition launches, or an async one on an executor of the
  calling thread. The concurrent driver hands such functions to its own
  reused workers instead.
- **The limit counts from the launch until the transition function
  returns**, a firing held before it runs included; a result waiting to
  land is not late, and a reservation has no limit. A function on a thread
  has begun once its firing launches: one whose firing ends before its
  thread calls it is abandoned, as one called is, until its thread lets go
  of it, and is never called. The net notices a firing out of time at its
  next call that launches, lands, waits or cancels, `catch_up` included,
  and `wait` and the drivers notice it on time; a write, a load or a
  setting notices nothing, as in Python. An inline one is checked when it
  returns.
- **An abandoned function keeps the tree from launching.** A firing out of
  time fails; its transition function on a thread runs on, abandoned, its
  result and its writes into a lent net refused. The net lists it
  (`abandoned`) and refuses every launch until it returns, here and in
  every net inside, by a walk of the tree, and in a net a scope lends, by
  the list the scope lends it with. A runner that rebuilds its net at a
  reset carries the list over (`continue_abandoned`).
- **Measured** on an Apple M4 Max (2026-12-06), a firing of a trivial
  transition function costs 0.8 µs inline, 13 µs on a thread started for
  it, and 6 µs on the concurrent driver's reused worker against 1.3 µs
  inline there.

### 6.6 Composition: nets as tokens

**Built 2026-10-09, slice 15.** A token may carry Petri nets of its own,
*inner nets*; the net holding the token is the *outer net*. The engine runs,
reads and reports on inner nets through the token. Asked for by a consumer
whose entities (a vehicle, a body, a building) move between the places of a
larger process and have life cycles of their own, of differing shapes.
The example is `petritype/examples/transit.rs`: a city whose
vehicles carry a cabin, a deck or a pod, and whose journey runs on the
net's own choice, fired deep (until 2026-10-10 it ran the proposal's
acceptance script instead; §18 says why that changed).

**A token owns the nets it carries**, chosen on 2026-12-01 from the proofs
made before stage 2, over a token that holds a handle into a store of nets
the engine keeps: authors write nothing new (`Nested` stays), there is no
handle to police, a net is dropped with its token, and in the proofs'
model a firing cost 30 ns against 73 ns. What would change it: addressing
nets by id at a scale where an index beside the tokens proves fragile; a
wish to keep carried nets and subnet places in one store, which a handle
is close to; or transition functions that often change a carrier's own
data, if building it round a stand-in net (`carry_on`, §7) proves awkward.

```rust
pub trait Nested: Send + Sync + 'static {
    fn nets(&self) -> Vec<(&str, &Net)>;              // each inner net with a name, in a fixed order
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)>;  // the same, mutably
}
impl Nested for Net { .. }                            // one inner net, itself, named ""

b.place_nested::<T: Nested + Debug + Send + Sync + 'static>(name) -> PlaceRef<T>
b.stepping(place, Stepping)                           // 2026-11-21; BuildError::NotNested on a place that holds no nets
net.nested(place, token) -> Option<Vec<(&str, &Net)>>
net.nested_scope(place, token, f: impl FnOnce(&mut [(&str, &mut Net)]) -> R) -> Result<R, NetError>
net.fire(None) -> Result<Option<Firing>, NetError>   // one firing in the whole tree
net.set_stepping(place, Stepping) -> Result<(), NetError>;  net.stepping(place) -> Option<Stepping>   // 2026-11-21
net.is_quiescent_deep() -> bool
net.place_ref::<T>(name) -> Option<PlaceRef<T>>       // a typed handle by name, checked by TypeId

#[non_exhaustive] pub enum Stepping { #[default] InnerFirst, TakeTurns, OuterFirst, Passive }   // 2026-11-21
firing.path() -> &[PathStep];  firing.nested_ids() -> &[NetId]   // where an inner firing is, outer to inner (§7)
```

The other way to nest, a place that holds one net for the outer net's whole
life and shares its port places with it, is the subnet place, §6.7. What
this section says of stepping, lifting and saving holds for it as for a
token's nets, except where §6.7 says otherwise.

- **Declaring.** A token type says which nets it owns; one without
  `Nested` is a compile error (`#[diagnostic::on_unimplemented]`).
  `place_nested` records `T::nets` and `T::nets_mut` in the place's vtable
  (§4.2). The place is no-clone (§4.3); phase 2 lets a snapshot duplicate it.
- **Running.** `step()` launches this net's own transitions only. An
  unnamed `fire`, a *deep step*, fires at most one transition, in this
  net or anywhere below it, in the order the stepping rules of this net's
  nested places give (below); called in a loop, each firing waited for, it runs the net
  and everything in it until all of it is at rest. Deterministic given the
  selectors. `is_quiescent_deep()` is §3's quiescence here plus every
  inner net in a place that is not passive quiescent deep; `enabled()`
  stays shallow. The drivers step deep (§13). The protocol runner
  (§19.3.11, §19.3.13) and the concurrent driver (§13) take the three
  parts below in order.
- **The stepping rule** (2026-11-21; `dev-docs/subnet-place-spec.md` §1.3,
  the one definition for both runtimes). It replaces slice 21's deep policy
  (`DeepPolicy::{OuterFirst, Interleaved}`, set per net) and slice 15's
  passive places (`b.passive(place)`), both removed. Each nested place has
  one rule, `Stepping`, set with `NetBuilder::stepping` or
  `Net::set_stepping` and read with `Net::stepping` and
  `PlaceInfo::stepping`; the default is `InnerFirst`. One deep step of a net
  `N` tries, in this order, and stops at the first firing or failure:
  1. every net in a place of `N` whose rule is inner first, in walk order:
     a deep step of that net;
  2. the *ring* of `N`: `N` itself and every net in a place of `N` whose
     rule is take turns, in walk order, starting after the member that
     fired last and going round once. `N`'s turn is one firing chosen by
     its own selector; another member's turn is a deep step of that net;
  3. every net in a place of `N` whose rule is outer first, in walk order:
     a deep step of that net, while nothing of `N` is in flight.

  A passive place is in no band. Walk order is places in declaration
  order, a place's tokens oldest first, a token's nets in `nets()` order. A
  member's turn is its own deep step, so each level follows the rules of
  its own places, and one deep step fires at most one transition in the
  whole tree. Inner first means that whenever the outer net fires, the
  inside is at rest; a net there that never comes to rest stops the net
  around it, and its place takes turns or is passive instead (a net driven
  by time is given time as tokens, and rests between them). Take turns
  means that no live member waits longer than one round, however busy the
  others are. Outer first is the order every deep step had before slice
  21, and the default until 2026-11-21: an outer net that can always fire
  starves its inner nets, so a net meant to run this way gives its outer
  transitions guards that wait on what is inside, as the transit example's
  city waits on its vehicles' doors, and that city states outer first on
  every place that holds vehicles. Its condition on what is in flight is
  what "nothing to fire" means for a driver with firings in flight, whose
  landing may give the outer net more to fire; the sequential driver steps
  between firings, and never meets it. The concurrent driver keeps each
  rule's meaning and lets the nets a band lets go launch together (§13,
  since 0.4.0).

  The ring's *cursor* is the member that took the last turn in it, `N`'s
  own `NetId` or a take-turns net's nested id, kept per net in memory only:
  never saved, never duplicated, and a member whose token was consumed or moved
  to a place with another rule is gone, so the round starts at `N` again.
  A turn in the ring moves it, a failed firing as well as one that landed;
  a firing in the other two bands leaves it alone, and so does
  `set_stepping`. `duplicate` copies the rules, as it does the tie-break; a
  saved net does not carry them, since they are part of the definition.
  Quiescence does not depend on the rules, passive aside.

  What changed: the rule is per place and applies at every level, where
  the policy of the outermost net governed the whole tree and every level
  below fired its own transitions before the nets inside it; inner first is
  new, and the default; the ring holds one level, where the interleaved
  cycle held every net of the tree. Two pieces of evidence tie the change
  to what was there. With outer first on every place, the transit city
  fires exactly what the old default walk fired, in the same order (a test
  beside the example compares the two over 200 firings under each
  tie-break, and `05_nested_nets.json` replays unchanged). One level of
  take turns steps as the interleaved policy did (slice 21's tests, kept
  and moved to the rule).

  As built, a deep step is the three parts: the turns ahead
  (`Part::Ahead`, inside the crate), this net's choice (which makes `N`
  the cursor), and the turns behind (`Part::Behind`). An unnamed `fire`
  launches this net's choice and returns, and makes an inner firing within
  the call. Both parts are worked out from the cursor and
  one walk, taken once per step (`members`, each net with its place,
  token, position and rule; since 2026-11-28, where each part walked
  afresh): a turn that fires nothing changes nothing, and nor does an own
  turn that chose nothing, so the part behind sees what the part ahead
  saw. A net none of whose own places holds nets, which is fixed at build,
  walks nothing. On the wire the rule is
  `stepping`, which the runner writes on every place that holds nets since
  protocol version 2 (§19.3.16); version 1 had `passive`, which the runner
  wrote for a place whose rule is `Passive`.
- **Watching a deep step.** An inner firing runs its transition function
  within the unnamed `fire`, so a program that tells what runs (the
  protocol runner's heartbeat and its lines) cannot see that firing's
  launch from outside. `Net::fire_choice_with(launch, at_inner_launch)`
  calls the function once that firing has launched and before its
  transition function runs, with the firing, whose path says where it is,
  and the net as the launch left it. It stands until stage 6 makes an
  inner firing one in flight like any other.
- **Passive places.** A deep step never enters a place whose rule is
  `Passive`, and its inner nets do not count against `is_quiescent_deep`.
  Only the program steps them, through `nested_scope`.
- **Going inside.** A transition function that takes a token reads its
  nets through `CarriedNet` and writes at the ports its arc reaches (§7);
  a guard that names the arc is handed the token and reads its nets; the
  program uses `nested_scope`. A transition function knows the inner
  places by name, so `place_ref::<T>(name)` turns a name into the handle
  the inner net's typed API wants (stamped with that net's id), rather
  than every token type storing handles beside its net.
- **An outer firing is one unit** (the proposal's default 4): a transition
  function's writes into the nets it reaches land with its firing, so a
  failure puts back the tokens it took and leaves every net it reached as
  it was (§7).
- **Observability.** An inner net's events come out in the outer record
  wrapped (the proposal's default 3), so consumers that know nothing of
  nesting are untouched: `Event::Nested { place, token, net, nested_id,
  event: Box<Event> }`, a `Nested` inside a `Nested` one level further down.
  The *net* lifts them, not the driver, so every driver and every caller of
  `fire` or `put` gets the same record; `drain_events` does not sweep tokens.
  An observer of the outer net with `Inside::Yes` is told each as it happens
  (§8.1); a transition function's writes into a net it carried are applied
  as its firing lands, and told with rule 2, once the token has its place.
  An inner net builds events only while the net around reaches into it and
  is observed. A net that arrives (rules 2 and 3) holding changes the nets
  around were never told, a single number says (the version they were told
  up to), is told as it is: one `Added` per token it holds, at every
  depth, in order, as its own events; one they were told of before and
  that changed unseen says `Resynced`. Neither moves a version; its
  changes count in `state_counter` as they are lifted. An observer or a
  record that starts reads the net as it is, so the nets inside are taken
  as told then. The rules, each under the place and token id the token has
  at that moment:
  1. an inner firing made by a deep step: straight after it, where the token
     sits;
  2. a token produced into a nested place: before `Landed`, under the
     destination and the id that event announces for it, as the wire
     tells it;
  3. external input: `put`, `extend`, `set_tokens`, `replace` into a nested
     place after the `Added` or `Mutated`;
  4. `nested_scope`: when the closure returns.
  5. a firing the concurrent driver launches inside (§13): its `Launched`,
     once that net's part of the pass is over; its `Landed` or `Failed` as
     it lands, through every level on the way down to it.

  Each rule lifts before the call that made the events returns, a panic
  included, so no inner log holds anything between calls, and a token that
  leaves, taken or removed, has nothing left to tell. Every change lifted moves
  `state_counter` by one, observed or not. Seeds are setup:
  `build()` drops what a seeded token's inner
  nets logged while they were being made.
- **The stable id.** `nested_id` is the inner net's own `NetId`, which does
  not change when the outer token is taken and put back under a new
  `TokenId`; a consumer follows a vehicle by it from station to station.
  Hence `NetId`'s new `Display` and `Serialize` (§4.1).
- **Failures say where.** A failure inside is the inner net's
  `FiringFailed`, its `path` filled in level by level on the way up (§7),
  and since 0.4.0 its `nested_ids` beside it, the id of the net each step
  leads to, which tells apart two nets of one name in one token.
- **Limits** (the proposal's R10). No shared places: the outer net reaches
  in only through the token, and no inner guard or transition function
  sees the outer net. (A subnet place's ports are the one kind of shared
  place, §6.7.) Depth is unbounded; the tests go two deep (a passenger
  carrying luggage). Adding a vehicle is adding a token, never a place.
- **On the wire** (phase 3, slice 17): the protocol runner addresses inner
  nets by path or nested id, reports their events wrapped in `nested`
  notifications with versions of their own, and fires them by an unnamed
  `fire` (PROTOCOL.md §12; §19.3.11), in the order of the stepping rules.
  `petritype-dot` draws the outer net only.

**Phase 2, 2026-10-09: saving and duplicating** (slice 16; the proposal's R5a,
R5b, R5, R6 and step 6 of its script). Everything here is behind the `serde`
feature; without it the crate is as phase 1 left it.

```rust
pub struct Marking;                                    // place name -> tokens as JSON, oldest first; BTreeMap, transparent
net.export_marking() -> Result<Marking, NetError>      // every place serializable, or NotSerializable (first offender)
net.import_marking(&Marking) -> Result<(), CommandError>  // wholesale; one Event::Resynced

pub type Params = serde_json::Map<String, serde_json::Value>;   // the runner's Params, same definition
pub struct Templates;                                  // name -> Arc<dyn Fn(&Params) -> Result<Net, Box<dyn Error + Send + Sync>> + Send + Sync>
Templates::new(); templates.register(name, factory) -> &mut Self; templates.names()
templates.build(name, &Params) -> Result<Net, TemplateError>    // stamps the net
templates.scope(|| ..) -> R;  templates.restore(serde_json::Value) -> Result<Net, serde_json::Error>
b.template(name, factory); b.templates(&Templates);    // the registry the net decodes nested tokens with
net.template() -> Option<&str>;  net.templates() -> &Templates
impl Serialize for Net; impl<'de> Deserialize<'de> for Net;  net.to_json()
net.duplicate() -> Result<Net, NetError>
trait Nested { .., fn duplicate(&self) -> Result<Self, NetError> where Self: Sized { Err(NotDuplicable) } }
snapshot.nested(place, token) -> Option<Vec<(&str, &Net)>>
```

- **The JSON form of a net** (PROTOCOL.md §12.5, which fixes it for both
  runtimes) is exactly `{"template", "marking", "params", "switched_on"}`: the
  template that built it; its marking as `export_marking` writes it; the
  current value of every parameter given with `serializable_param`, by
  name (one given with plain `param` is not saved); and every
  transition's switch, by name. A token type with a `Net` field derives
  `Serialize` and `Deserialize` and gets its net in this form under the
  field's name, so a vehicle is `{"name", "kind", "destination", "cabin"}`.
  Serialising a net that could not be restored is an error, not a quiet
  loss: one with no template stamp, one with a place that is not
  serializable, one with a transition in flight.
- **Templates and the stamp.** A template is a factory of the runner's
  shape (§19.3.1) registered by name. `Templates::build` calls it and
  *stamps* the net with the template's name, the `Params` it was given and
  an `Arc` of the factory, so that `Serialize` and `duplicate` need no registry.
  Restoring calls the factory with the saved `params` object, imports the
  marking, sets every saved parameter again through the JSON parameter route
  (so a value changed at run time wins over what the factory baked in; an
  unknown name or a bad value is an error naming it), throws every saved
  switch, and empties the log: a restored net starts at zero, as a built one
  does. A factory therefore reads what it needs from its net's own wire
  parameters, with defaults.
- **The scope rule.** `Deserialize` for a type with a `Net` field cannot be
  handed a registry, so `Net`'s reads one from a stack kept per thread
  (`thread_local!` over a `RefCell<Vec<Templates>>`; no `unsafe`).
  `Templates::scope(f)` pushes a registry for the duration of `f`, and pops
  it on return or unwind. A template is looked for innermost scope first,
  then outwards. A net opens a scope of its own registry wherever it decodes
  tokens (`import_marking`, `Command::from_json` and so `apply_json`, and
  around the duplicates of `snapshot`), so a caller that goes through the net
  never sees the stack. Depth two works either way: a cabin that carries
  the `Luggage` template itself finds it in its own scope, and one that does
  not finds it in the city's, one level out. Deserialising a `Net` with no
  scope open is a serde error saying so.
- **Import is a resync.** `import_marking` checks everything first: every
  name in the marking is a place (`NoSuchPlaceName`), every place of the net
  is serializable (`NotSerializable`, mentioned or not, since emptying a
  place that cannot be filled would lose what it holds), every token decodes
  (`InvalidToken`). Only then does it empty every place and fill it, with
  fresh token ids. A place the marking does not mention loads empty. It
  emits one `Event::Resynced` and no `Removed` or `Added`: it is a
  replacement, not a sequence of changes (§8.1). Incoming nested tokens are
  setup, their inner logs forgotten as a seed's are, so no stale `Nested`
  is lifted later. A rejected import changes nothing and emits nothing.
- **Duplicate.** `Net::duplicate` builds the net again from its stamp (the factory
  given the stamp's `Params` with every wire parameter's current value over
  them), imports this net's exported marking, clones every parameter value
  across (all of them: a duplicate never leaves the process, so it keeps what a
  save cannot), copies every switch, the label limit and the tie-break, and
  empties the log. The selector is a closure and is not copied. A net with
  no stamp is `NoTemplate`; one with a transition in flight is `InFlight`,
  since the tokens that firing took are in no place; a factory that fails
  this time, or a marking that does not load back, is `RebuildFailed`.
  `Nested` gains `duplicate` with a default that refuses (`NotDuplicable`), so
  phase 1's implementors compile unchanged and a type that wants snapshots
  writes three lines; `Net`'s own is `Net::duplicate`.
- **What a snapshot does with a nested place.** An ordinary place is cloned
  as before; a nested place has each token duplicated through the vtable's
  `duplicate` (§4.2) under the net's templates, keeping its live token id, and
  the first failure is `CannotDuplicate { place, name, token, source }`; a place
  with neither is `NoClonePlace` as before. `Snapshot::nested` reads the
  duplicates. A clone of a snapshot shares its duplicated places through an `Arc`
  instead of duplicating again, since `Clone` cannot fail and nothing writes to
  a snapshot; ordinary places are still cloned token by token.
- **Deviations from the proposal, and why.**
  1. The proposal names four JSON fields and the first brief for this phase
     a fifth, `template_params`, for what the factory was given as distinct
     from the live parameters. PROTOCOL.md §12.5, settled with the Python
     track, has the four: the factory is given the saved `params`. What a
     factory was given beyond its net's wire parameters is kept on the stamp
     and used by `duplicate`, but not saved.
  2. The proposal wanted the builder to refuse a snapshot of a nested place
     without a template. The builder cannot know what template a future
     token's net will carry, so the refusal is a run-time error of
     `snapshot()` naming the place, the token and the reason.
  3. The proposal wanted a templated nested place to become an ordinary,
     cloneable place, so that snapshot arcs work. It stays a no-clone
     place: no arc clones a token (§4.3), so every arc works on it.
  4. An import emits `Event::Resynced`, Python petritype's event of the same
     name for a change that is not told as events, rather than a `Removed`
     and an `Added` per token; one for the whole import, with no fields,
     where Python records one per place with its name.
  5. The registry for `Deserialize` comes from a thread-local scope, the one
     way a derived `Deserialize` can be given context; the net opens it
     itself wherever it decodes.
- **The example** became the protocol's conformance net `transit`
  (PROTOCOL.md §11): the net lives in `petritype/examples/transit/net.rs`,
  which depends on `petritype`, `serde` and `serde_json` only so that the
  runner's example can include it in phase 3, and `transit.rs` steps it and
  holds its tests; the example needs the `serde` feature. Its inner net is
  called `cabin` whatever the template (`Cabin`, `Deck`, `Pod`), its
  parameters are `stopped` (starting true), `seats` and `capacity`, the
  city's is `destination`, and every transition is built switched on.
  **Since 2026-10-10 it runs on its own** (§18 has why): every template
  has two control places, `Doors Open` and `Doors Closed`, holding one
  token per door, the door's name (`Front` in a `Cabin` or a `Pod`, `Bow`
  and `Stern` in a `Deck`), every door open as built. With the
  announcement they are the vehicle's phase: a door open and no
  announcement standing is boarding, a door open and an announcement
  standing alighting, every door closed under way. The city's guards count
  them (`Board` wants a door open and no announcement, `Alight` an
  announcement, `Depart` no door open); inside, `Close Doors` moves one
  door from open to closed once nobody is at the `Door` and no
  announcement stands, so a ferry fires it twice, and `Clear Announcement`
  takes the announcement down once nobody is aboard; outside, `Arrive`
  opens every door, in order, as it puts the announcement up. Alighted
  passengers go to `Arrived`; vehicles follow a fixed loop, `destination`
  (`null` as built) an override. `main` fires the net's choice until all seven
  passengers have arrived (45 firings from the seed) and prints each firing
  under its path; nothing is switched off and nothing fired by name. The
  two guards the protocol had changed from the proposal are said with the doors and
  the announcement now: nobody sits or stands unless the vehicle is
  boarding, and the announcement comes down only once nobody is aboard. Of
  the script's steps, step 6 survives as a save the first time a vehicle
  is between stations, loaded into a freshly built city and stepped to the
  end, the two cities' exported markings, which reach inside the vehicles,
  compared; the others are what the journey does, and its tests check it.

The plan this section held before (a net as a transition's function, run
to completion by a stateful closure, with `inner.as_transition(..)` sugar)
is superseded rather than forbidden: a transition function may still own a
net, but the engine sees nothing of it. A token is where an inner net
lives when the outer net should see it.

### 6.7 Subnet places and port places

**Built 2026-11-21** (`dev-docs/subnet-place-spec.md`, the one definition
for both runtimes; `dev-docs/subnet-place-concept.md` has the reasons). A
*subnet place* holds one net, its *subnet*, for the outer net's whole life,
and holds no tokens. The subnet is separate and isolated: the outer net
reaches it only through its *port places*, ordinary places of the subnet
that its definition marks as ports, and an arc of the outer net on a port
is an ordinary arc. A game's levels are the example:
`petritype/examples/levels/net.rs` is a world whose `Level 1` and `Level 2`
are built from one template, heroes entering each by its `Lobby` and leaving
by its `Exit Hall`.

```rust
// The subnet's definition.
let lobby = b.place::<Hero>("Lobby");
b.port(lobby);                                          // BuildError::PortIsSubnetPlace for a port of a subnet place
// key, style, styled, place_style and serializable on a port of a subnet place: BuildError::PortOption (since 0.4.0; a panic until then)
// The outer net.
let level = b.subnet_place("Level 1", net) -> SubnetRef // not a PlaceRef: an arc on it does not compile (ArcOnSubnetPlace behind that)
let lobby = b.port_of::<Hero>(level, "Lobby") -> PlaceRef<Hero>   // NoSuchPort, PortTypeMismatch
b.stepping(level, Stepping)                             // a SubnetRef or a PlaceRef: trait PlaceHandle
net.subnet(place) -> Option<&Net>;  net.subnet_scope(place, f) -> Result<R, NetError>
net.port_ref::<T>(subnet: PlaceId, name) -> Option<PlaceRef<T>>
PlaceInfo { .., subnet: bool, port: bool, port_of: Option<PlaceId> }   // and TopologyPlace
Event::Subnet { place, nested_id, event: Box<Event> }
pub enum PathStep { Token { place, token, net }, Subnet { place } }    // FiringFailed::path, Firing::path
snapshot.subnet(place) -> Option<&Snapshot>
```

- **How a port is resolved.** The outer net has a real place for each port
  of each of its subnet places, a *window*: its own `PlaceId`, the port's
  name and a copy of the port's metadata, pushed right after the subnet
  place in the subnet's declaration order, so that arcs, guards, the read
  API and external input name it as any place. Its own queue stays empty.
  Every function that touches a place's tokens finds a window's port in the
  subnet and works on the port's queue, the subnet's key index and the
  subnet's token counter: `slot_of` for readers, `holder_mut` for writers,
  and `resolve_mut` and the lending in `firing/launch.rs` for a firing. The queue
  never moves. A window is kept out of the duplicate-name check and out of
  `place_named`: it is named by its subnet place and the port's name, and
  `port_ref` finds it so. What a port is beyond its tokens (its keys, style,
  serialiser and stepping rule) is the subnet's to declare, so the per-place
  options of the builder refuse a window: `key`, `style`, `styled`,
  `place_style` and `serializable` with `BuildError::PortOption` from
  `build` (since 0.4.0; they panicked until then), `port` with
  `PortIsSubnetPlace`, `in_group` with `PortInGroup` and `stepping` with
  `NotNested`, all recorded and returned by `build`.
- **Ids and keys.** A port has one queue and one set of token ids, minted by
  the subnet, whichever net puts a token there, so every id minted into a
  port is larger than those already in the subnet. A port's tokens are
  indexed by the subnet alone; a query of the outer net asks the subnet's
  index about the port and answers under the window's id. A token crosses
  the border only by a firing of an outer transition, and takes an id of
  the net it enters, since ids are per net.
- **Events.** A change is told once, by the net whose transition made it.
  An outer firing on a port reports it in its own `Launched` and `Landed`
  or `Failed`, under the window's id; a firing of the subnet is in the
  subnet's log, lifted into the outer one as `Event::Subnet` right after it
  fires in a deep step, or when `subnet_scope`'s closure returns.
- **Stepping.** In a deep step a subnet is one net at its place's position
  in walk order, under its place's rule (§6.6), and a `PathStep::Subnet`
  in the `Firing`'s path says a firing was in there. A port's tokens that carry nets are the subnet's to
  step, under the rule the subnet gives the port, so a window has no rule.
- **The in-flight rule.** While a transition of the outer net with an arc
  on one of a subnet's ports is in flight, launched and not yet landed, that
  subnet takes no turn (it keeps its place in the ring), and `subnet_scope`
  refuses it with `NetError::InFlight`. The builder records, per subnet,
  which transitions reach it. One firing happens at a time across the tree
  in a deep step, except that an outer transition function may still run
  on its own thread. The concurrent driver runs the subnet's own firings
  beside the outer net's since 0.4.0 (§13) and keeps this rule: a firing
  of the outer net on a port holds the subnet still until it lands, and a
  firing of the subnet's own lands whatever is in flight out here.
- **Failure.** A failed outer firing puts back what it took from a port as
  from any place, into the port. A failure inside a subnet comes up with
  `PathStep::Subnet { place }` at that level of `FiringFailed::path`, so a
  path names every level, a subnet's or a token's. A run's
  `RunSummary::counts` count a subnet's firings, as they do a token's net's.
- **Reading.** `PlaceInfo` (and so `TopologyPlace`, with `serde` written
  only when set) says `subnet` for a subnet place, `port_of` for a window,
  naming its subnet place, and `port` for a place its own net marked a port,
  which is how the subnet's own topology shows it. A subnet place's
  `type_name` is `"<subnet>"`; its template, with `serde`, is
  `net.subnet(place)?.template()`. That is every fact the protocol's
  topology needs (PROTOCOL.md §12.7): a subnet place with its ports in
  declaration order, `port: true` inside, an arc naming a port by its
  window.
- **Saving.** A subnet built through a template is stamped, and is saved,
  restored and duplicated with the outer net. In a marking, a subnet place's
  entry is a list of one, the subnet in its saved form (`template`,
  `marking`, `params`, `switched_on`), and a port's tokens are written once, in
  the subnet's marking, so the outer net writes nothing for a window. An
  import puts an entry into the subnet the net already holds, which keeps
  its id, after checking that the entry was saved from the template that
  built it; everything at every level is decoded before anything changes,
  and each subnet lifts a `Resynced` of its own before the outer net's. A
  restore rebuilds the subnets as the outer template's factory builds them,
  from the saved parameters, and fills them so. A duplicate copies each subnet as
  it copies the net, everything a save cannot carry included, and a
  snapshot holds a snapshot of each subnet, with the port's tokens copied
  into the outer snapshot's window too, under the same live ids. A subnet
  built without a template runs, and the outer net then has no saved form:
  `NetError::CannotSaveSubnet` and `CommandError::CannotLoadSubnet` name the
  place and carry why, `NoTemplate` for that case, the same error again for
  a deeper level. The stepping rules and the ring's cursor are not saved. A
  net without subnet places saves to the bytes it always did
  (`tests/subnet_saving.rs` checks one against what the commit before wrote).
- **Drawing.** `petritype-layout` is told each place's `PlaceKind`
  (`Ordinary`, `Subnet`, or `Port` of a subnet place), read off the net by
  `Layout::compute` and given with each `LayoutPlace` by a renderer that
  lays a net out by name. A subnet place is one node of the layout, so an
  arc on a port ranks and orders as an arc on the box; a port is no node
  of its own and has no `placement`. The box is sized for its port circles
  (of `Layout::port_radius`, a ghost's 14 by default, each with its count
  beside it), its title and the count inside, and its neighbours keep the
  room a place gives them, across its rank and to the ranks beside it. Each
  port's circle goes on the side of the box that faces most of the
  transitions it joins, the side with more ports when that is a tie, and
  on each side the circles follow where their transitions ended up.
  `Layout::subnet_box` answers with the box, the room for its title and
  count, and each circle; `position_of_place` answers for a port with its
  circle's centre, and `radius_of_place` with its radius. A net with no
  subnet places lays out to the same numbers as before (the crate's tests
  pin seven layouts to what the commit before computed). `petritype-dot`
  draws a subnet place as the Python renderer does: one `Mrecord` box,
  lightskyblue, titled with the place's name, with a cell per port in the
  subnet's order showing the port's name and count. The cells are named
  `port0`, `port1`, ... by position, so no character of a name reaches the
  syntax, and an arc on a port ends at its cell (`tailport` from it,
  `headport` into it). The windows are not drawn as nodes, so the other
  places keep their `p<i>` ids, and the box is outlined when a firing
  touched one of its ports. In a subnet's own drawing a port is one dotted
  ring (`style="filled,dotted"`; a second ring, `peripheries=2`, until
  0.4.0, §6.9 says why). The title is the place's name alone, as a
  place's label here is its name and tokens, so a net and its snapshot
  draw the same text; the Python renderer adds the template under it. A
  net with no subnet places draws to the same text as before.
- **Considered and set aside: moving the queue.** The spec first had a
  firing borrow a port's queue into the window for the length of the firing.
  A spike showed it does not hold: the two nets' counts differ while a
  firing is in flight, ids collide, and two firings in flight on one port
  lose a token. The window that resolves to the port was built instead.

### 6.8 Groups

**Built 2026-11-21** (`dev-docs/group-spec.md`, the one definition for both
runtimes). A *group* is a named set of places and transitions of one net,
stated in the net's definition, that only drawings read. The engine never
does: firing, stepping, ids, saving and the events are those of the same net
with no groups. A net whose rules all read and change one shared place
cannot be split into subnets without moving those rules to the outer net,
which leaves the first view no simpler, so such a net stays flat and is read
by gathering its parts under names. `petritype/examples/hike.rs`, Python's
net, is one: walking, eating and resting each take the hiker's `Energy`
and put a new level back, each concern is a group, and the energy is in
none.

```rust
let walk = b.group("Walk") -> GroupRef                  // DuplicateGroupName
b.in_group(walk, trail);                                // a PlaceRef or a SubnetRef (PlaceHandle); PlaceInTwoGroups, PortInGroup
b.transition("Walk", ..).group(walk);                   // TransitionInTwoGroups
net.groups() -> impl Iterator<Item = &str>              // declared order; snapshot.groups() too
PlaceInfo { .., group: Option<&str> };  TransitionInfo { .., group: Option<&str> }
Topology { .., groups: Vec<String> };  TopologyPlace, TopologyTransition { .., group: Option<String> }
```

| | Group | Subnet place |
|---|---|---|
| What it is | a label on parts of one net | a separate net held by a place |
| Token logic | the flat net's, unchanged | its own net, its own ids and turns |
| Shared places | yes, freely | no, only ports |
| What it is for | reading a large flat net | a part that is really separate |

- **The rules.** A place or a transition is in one group or in none, and
  groups are flat. A group has a name, unique among its net's groups, and
  nothing else; names may hold any characters, and none of them means
  anything. Groups are in declared order, which drawings follow, and
  declaring one or putting a node in one changes no node's id and not the
  order the nodes are declared in. A subnet place may be in a group. A
  subnet, or a net carried by a token, has groups of its own, from its own
  definition, and the place a net has for a port is in none: a port is
  drawn in its subnet place's box and goes where the box goes.
- **Storage.** The net keeps the names in declared order, and a place's
  metadata and a transition's slot keep the position of its group, which
  the read API turns into the name. A window is in none, whatever group its
  port is in inside the subnet. A snapshot carries the names, so it reads
  and draws as its net does.
- **Misuse.** Two groups of one name, a node put in a second group and a
  port's handle put in a group are build errors (`DuplicateGroupName`,
  `PlaceInTwoGroups`, `TransitionInTwoGroups`, `PortInGroup`), reported
  after the controls' names, because `in_group` and `TransitionBuilder::group`
  are infallible, as the other per-node options are. The same group again
  changes nothing. A group handle from another builder panics, naming the
  node, as a place handle from another net does.
- **Saving.** Groups are part of the definition. A marking and a saved net
  never mention them, and a template's net has them each time it is built,
  so a restore and a duplicate have them too. A net saves to the same bytes with
  and without groups, and a net with no groups writes its topology to the
  bytes it always did: `tests/groups.rs` runs one net with and without
  groups under each tie-break and compares the deep steps, the events, the
  markings and the saved form, and pins the plain net's topology and saved
  form to what the commit before wrote.
- **Drawing.** `petritype-dot` draws a group as a Graphviz cluster,
  `subgraph cluster_<n>` with `n` its position in declared order, the
  group's name as its label and a dotted outline (dashed until 0.4.0,
  when an exposed net's places took the dashes), holding its places, a
  subnet place with its box, and then its transitions. The nodes in no
  group come first, at the top level, so a net with no groups draws to the
  text it drew before, and every node keeps its `p<i>` or `t<i>` id.
  Closing a group is the viewer's, and is not drawn here. The runner writes
  groups in each net's topology (§19.3.18).
- **Layout.** `petritype-layout` takes the groups in place of the clusters
  by name prefix it had, which are removed (`Clustering`, `prefix_of`,
  `Layout::display_name`): no name is split or shortened, and a node is
  laid out under its whole name. Each `LayoutPlace` and the new
  `LayoutTransition` carry the node's group, `compute` reads them and the
  declared order off the net, and
  `compute_named` and `compute_subgraph` take the order as a list of names,
  a group no node names coming after the listed ones in the order of its
  first node. An open group is laid out on its own, by the passes over its
  own arcs, in a frame with room for its title, as a cluster was. The nodes
  in no group are one block with no frame, packed first, before the groups
  in declared order, as Graphviz draws them first. A group named in
  `Layout::closed` is one box among the nodes in no group, sized from its
  name as a subnet place's box is and with no ports, which ranks and orders
  as a node: an arc between a member and a node of the block is an arc of
  the box, an arc inside the group is not drawn, and the arcs in one
  direction between the box and one node, or two boxes, are one merged
  arrow; one into an open group crosses its frame and takes no part. Its
  members have no position while it is closed, and `hidden_in` names the
  box that stands for them. A ghosted place gets one ghost beside a closed
  box on each side it needs, whatever the number of members it joins, and
  a ghosted place hidden in a box has no home and no ghosts, its arcs out
  being the box's arrows. A part of a net keeps its meaning with group names
  in its focus, a focused group drawn open whatever is closed. A net with no
  groups lays out to the same numbers as before, and open groups to the
  numbers of the clusters they replace (`tests/groups.rs` pins both against
  what the commit before computed).

### 6.9 Encapsulated nets

**Decided and built 2026-11-23, stage one** (with the Python track),
**stage two built 2026-11-28**, with the reach enforced and the shield
(rules 2, 3 and 8 of the Python track's note of 2026-11-27). The owner's
words: "in
general, we don't want to be injecting tokens arbitrarily into places in
the Petri net... definitely the bodies should not be doing that. I'd say
unless a net has been specifically flagged as one where we expect to
inject tokens, that should also throw an error if your program does it.
But if the user wants to override that by specifying that in the net
definition, I think that's fine. I would rather err on the side of being
too strict here." Not taken: encapsulation only where a net or an arc
asks for it, which protects only what asks and adds a second word beside
"port" for one idea.

Every net is **encapsulated** unless its definition declares it **exposed**: from
outside it, tokens are put, taken, removed, replaced or set only at its
ports (`NetBuilder::port`), and a net that marks no port takes no token
from outside at all. A net declared exposed lets anyone outside write to any
of its places. Stage one (2026-11-23) encapsulated only a net that marked a
port, and left a net with none exposed as every net had been.

**Why every net (stage two).** The owner, 2026-11-27, on learning that an
arc's `reaches` was an unchecked label: it "goes against the most
fundamental principle of this library - that code and visual
representation can not disagree". Measured on the Python suite and
notebooks, about nine in ten writes by a transition function into a net
went into nets that marked no port, where `reaches` has nothing to name,
so he approved stage two the same day. What a drawing now means: a place
marked as a port is where tokens can enter a net from outside, the
`reaches` on an arc is where its transition function goes inside a token's
net, and a net declared `exposed` is the stated exception, which its
topology shows and `petritype-dot` draws with a dashed outline on every
place but a port and a subnet place (since 0.4.0, as the Python renderer).
So a transition function is held to its arc's `reaches`, writes no
encapsulated net inside the one it holds, and an encapsulated net shields
the nets inside it from the program and the runner (the owner, on rule 8:
"unexpected skipping sounds bad"): until then a token put into a subnet's
port by addressing the subnet skipped whatever route the outer net draws
to that port.

```rust
b.port(inbox);                       // where tokens enter from outside
b.exposed() -> &mut Self                // the override: exposed, ports or not
net.is_exposed() -> bool                // the declaration
net.is_encapsulated() -> bool              // the rule's answer: not declared exposed
net.try_put(place, token) -> Result<TokenId, NetError>      // and try_extend, try_set_tokens
NetError::EncapsulatedNet { net: String, place: Option<String>, act: &'static str, why: EncapsulatedRefusal }
EncapsulatedRefusal::{NotAPort, Undeclared, Deeper, Around { net: String }}
```

**How a way in is drawn** (the owner, 2026-11-28, for both renderers). In
the drawing of the net that marks it, a port is one dotted ring,
`style="filled,dotted"`, and a port of an exposed net is dotted too, never
dashed as well; an exposed net's other places are dashed, and a group's frame
is dotted. Until then a port had a second ring (`peripheries=2`), which
looked like a place nested inside a place, and only a nested net is to
look nested. The marks stay light so that a firing and tokens moving are
what catch the eye. Making ports stand out more is to be an option of a
visualiser, not built yet; the default drawing keeps the one dotted ring.

**Who is outside.** A transition function, guard or key function of a
transition of the net around it, by any arc; the program and its drivers;
a runner's requests. **Inside:** the functions, guards and keys of its own
transitions; the commands of its own controls while
`Net::press` applies them; the tokens its definition starts it with
(seeds, and a template's tokens); and the engine's own moves, a firing's
outputs, a failed firing's restore and a deep step's inner firings.

**Tokens.** The check is on the net itself, in every public method that
writes a token: `put`, `extend`, `set_tokens`, their `try_` forms,
`remove`, `replace`, and `apply` of an erased `Command` (and so
`apply_json`). It holds whoever calls: the program, a closure of
`nested_scope` or `subnet_scope`, and a transition function writing
through the `CarriedNet` its take or reset arc lends it (§7), which asks
the same check. A read or survey arc lends the token to look at and gives
nothing to write with. The internal paths go round it: seeds
(`insert_erased` in `build`), outputs (`push_produced`), restores
(`restore_consumed`), imports (`load_marking`), duplicates and restores
from a saved form (both through `import_marking` on a new net), and deep
steps. The check, in `Net::admit`, in this order:

1. A command of the net's own control, while `press` applies it, writes
   anywhere.
2. A transition function that holds the net *by an arc* writes an
   encapsulated net only at the ports that arc names (`Undeclared` at
   another port, `NotAPort` elsewhere), and an exposed net anywhere but at
   a window onto an encapsulated subnet (`Deeper`). Nothing around the net
   counts: the function is on its side of it.
3. A transition function that writes a place of a net inside the net it
   took, whose `PlaceRef` it read off that net, is refused there
   (`Deeper`) whether the inner net is exposed or not: its writes land
   only in the net it took (`CarriedNet::admit`, since 2026-12-05). No
   transition function opens a scope inside a net it holds, since it holds
   one only as `&Net`, and the mark a scope lent *deeper* went in round 6c
   of stage 2.
4. Anyone else writes an encapsulated net at its ports only (`NotAPort`) and an
   exposed one anywhere, unless the net is *shielded*, when nothing lands
   (`Around`, naming the nearest encapsulated net around).

The net's own rule is judged before the shield, as in Python: a private
place of a net inside an encapsulated net is `NotAPort`, its port `Around`.

**Windows.** A window, the place a net has for a port of one of its subnet
places (`port_of`), is a place of the net that holds it, and can never be
one of that net's own ports (`PortIsSubnetPlace`). A write at it from
outside is judged by the holding net's rule first: refused when the
holding net is encapsulated, landing when it is exposed, the subnet's port taking
it. A write at the window made inside the holding net (its seeds, the
outputs of its own transitions) lands as before. This is the strict,
literal reading the owner asked for; a program that deals tokens onto a
map's windows, as graph-tactics' `GameNet::deal` does, declares the map
exposed.

**Knobs and firing by name.** Setting a parameter, a switch or a stepping
rule, firing (`fire`, `step`, `launch`, `wait`, `catch_up`), pressing a
control and importing a marking
stay with the program, its drivers and the runner, whatever the net, and
so do draining its events (the net around lifts them as the firing ends)
and driving it (the Python track's rows 32, 33 and 42, 2026-11-28). None
is a transition function's on a net it holds, encapsulated or declared
exposed: the override exposes the places, not the controls. A transition
function holds a carried net only as `CarriedNet`, a `&Net` (§7), so the
compiler refuses it all of them; a setting it wants goes to a transition
of the net's own, which is inside it, or is left to the program. Until
2026-12-05 it held `&mut Net` and a run-time check refused them with an
error of its own; the check and the error went once nothing could meet
them.

**The mark.** A transition function is told apart from the program by a
mark on the nets it holds, `Net::held`, an `encapsulated::Mark`: a `Weak`
to a `Hold` the firing owns (its `hold`) and the index of the arc that
took the token. The hold keeps the transition's `reaches` (an `Arc`,
shared with `TransitionSlot::reaches`) and the writes the transition
function made through `CarriedNet`. The launch (`mark_taken`) marks the
nets of each token a consuming arc takes from a place of nets, through
`Nested::nets_mut`, with that arc. The `Arc` is dropped, and every `Weak`
lapses by itself, as landing begins, after the transition function's
writes are taken out, or when what holds the firing's shares is dropped,
its `hold` declared before its tokens: in each case before any token the
firing took is dropped, so a token used up is held by nothing and its
`Drop` may work its nets as the program does (2026-12-05; until then it
was refused their knobs). A read arc lends `&T`, so it marks nothing. The
program never holds a marked net: a token's nets are marked only while the
firing that took it is under way. A transition function that resets a
carried net puts out a new token round a net it built, the old token not
passed on (a game that resets a character, which the owner kept on
2026-11-28 as a swap in place): a new net with its own `NetId`, on the
wire a new `nested_id`, the old one answering `unknown_net`. No global
state, no unsafe code: the mark is per firing, and `Hold` is
`Send + Sync`, so it travels with a transition function to a worker
thread.

**The shield.** The program reaches a net inside another only through
`nested_scope` and `subnet_scope` (so do the drivers and the runner's
`descend_mut`), so the chain of nets is in hand at each level and no net
needs to know where it rests, as Python's notes do. A scope opened on an
encapsulated net, or on a shielded one, lends its nets with `Net::shield`, a
`Weak<str>` to the name of the nearest encapsulated net around, which the scope
owns (`encapsulated::Lending`). Opened through a window, the subnet behind it
counts first. The scope restores what each net had after the closure,
under a `catch_unwind` that resumes the panic afterwards, and drops the
name, so a shield lapses when its scope ends however it ends and no duplicate,
save or copy carries one. The looking stops at a net a transition function
holds by an arc. Imports (`admit_import`) are refused into a shielded net
too, with no place. The knobs of a shielded net stay the program's: the
drivers' `switch_off_at` reaches an inner transition through the same
scopes.

**A refusal.** `NetError::EncapsulatedNet` names the net (by its template, or
its id, `NetId(7)`, when no template built it), the place (none for an
import) and the act (`"put a token into"`), and its `why` which refusal
it was; the message says how to put each right: for `NotAPort` mark the
place as a port, start the net with the token in its definition, or
declare the net exposed; for `Undeclared` name the port in the arc's
`reaching`; for `Deeper` go through a port of the held net; for `Around`
give the encapsulated net a port and a transition that carries the token in, or
declare it exposed.

- **For the program**, the methods that return a `Result` return it, the
  net unchanged and silent. `put`, `extend` and `set_tokens` keep their
  signatures and panic with the refusal's message, as they already panic
  on another net's handle, so a program in the right changes nothing; the
  `try_` forms return it.
- **For a transition function**, an ordinary failed firing with the named
  error as its error, not `Panicked`. A net that refuses its write keeps
  the first refusal on the hold, and the firing fails with it once the
  function returns, whether the function passed it on or dropped the
  `Err`. A function that went on and then failed, or whose placement
  function or result did, is told after it (`FiringFailed::later`): a
  limit or a cancel that ends the firing sets the kind, else the first
  failure, and none is lost (decided 2026-12-19). The firing's tokens are
  back, as after any failure, and every net it reached is as it was: its
  writes land with the firing or not at all (§7).
- **For the runner**, `inject` refused this way answers `encapsulated_net`, at
  the top level and by path or nested id, at a window as at any place
  (§19.3.23), after `unknown_place` and `invalid_token`: `Net::apply`
  checks the place and the tokens' type before the rule.
- **Rust cannot hold everything the same way.** A transition function that
  writes a net no arc handed it (one it built, or reached through a
  captured `Arc<Mutex<Net>>`) and meets a shield has no hold to record the
  refusal on, there being no global state: it fails its firing only if it
  passes the error on, as the program would.

**A question changes no net** (the Python track's rule 7). A priority and
a selector are given the net as `&Net`, a guard what it names and a key
function the token by reference, and `enabled` and `firable` take
`&self`, so the compiler refuses them every change through the library
(a guard is handed `&T` and nothing else, `tests/ui/fail_guard_types.rs`).
It cannot close interior
mutability inside a token (a `Mutex` or an atomic reached through `&T`),
state a closure captured (an `Arc<Mutex<Net>>` of another net), or a net
the closure builds and writes itself, which Python refuses. A placement
function is given the transition function's result by value and runs
inside its call, so it can change a net the transition function built into
that result; Python refuses it that.

**Whole-state acts** stay allowed for the program: importing a marking
(`import_marking`, refused on a shielded net), restoring from a saved form, duplicating,
rebuilding as a reset, and saving. They replace the state as a whole, and
are how a save is loaded.

**What Rust enforces.** Every write to a place goes through a `Net`
method, or for a transition function a `CarriedNet` one, so the rule holds
in full in this runtime: there is no queue a program or a transition
function can reach round it. (Python can enforce it only through its
library's own functions and the runner, plus a before-and-after check for
a transition function; its documents say so.)

**What broke in this repository.** Stage one broke one test: the runner's
`a_subnet_place_s_entry_holds_its_subnet_and_its_ports_under_the_token_limit`
injected into a level's `Arena`, which the level does not mark a port; its
fourth hero now walks in from the lobby by a step. The conformance nets
and the eighteen shared recorded fixtures replay unchanged, and the
`post-office` net with the nineteenth, `19_encapsulated_nets.json`, shows the
rule on the wire. Stage two broke 166 tests, doc tests and example tests
in the core crate, nearly all of them the program putting a token into a
net that marked no port. Most now mark that place a port, which is what
their story said it was; a few seed the net, and the tests about writing
anywhere from outside, or at a window, declare their net exposed. The tests
of stage one that said a net with no port was exposed, and that a
transition function kept its knobs on one, now say the opposite. The reach
and the shield broke 33 more: transition functions whose arcs now name the
port they write, and tests that reach into a net inside an encapsulated
one from outside, whose outer nets are now declared exposed (one seeds the
net instead, one uses the exposed `levels`). The conformance nets were
changed as the Python track's note lists, and the shared transcripts
re-recorded there replay.

#### Encapsulated nets: what a program changes

How to tell that a net is encapsulated: it does not declare itself exposed. On the
wire its topology shows no `exposed`; in Rust, `Net::is_encapsulated()`; in Python,
`graph.is_encapsulated`.

A write from outside at a place that is not one of its ports is refused
(Rust `NetError::EncapsulatedNet`, Python `EncapsulatedNetError`, the runner's
`encapsulated_net`). There are three ways to make it land:

1. mark the place as a port (`b.port(place)`);
2. start the net with the token in its definition, as a seed or a
   template's token, which is inside the net;
3. or declare the net exposed (`b.exposed()`, Python `exposed=True`), which lets
   anyone outside write to any of its places.

A transition function's write at a port its arc does not name is put right
by naming the port in the `reaching` of the arc that takes the token; its
write into a net inside the one it holds goes to a port of the held net
instead, for a transition of that net to carry further in. A write or an
import from outside into a net inside an encapsulated net is put right by
declaring every net around exposed, or by giving the encapsulated net a
port and a transition that carries the token in.

Knobs (a parameter, a switch, the stepping rule, a control) and firing
and launching by name stay with the program and the
runner, on any net, a net inside an encapsulated net included. A
transition function of the net around has none of them on a net it holds,
exposed or encapsulated: give such a setting to a transition of the net's
own, or leave it to the program. Nor does it drain a net's events, fire,
step or drive it: it reads the marking instead. Whole-state acts
(importing a marking, restoring, duplicating, resetting, saving) stay
allowed for the program, except an import into a net inside an
encapsulated net.

## 7. Failure semantics

- **Expected outcomes are data.** Route a token to an error place via a
  routed enum or a positional `Option` return.
- **Unexpected failures return `Err`** from the transition function,
  erased to `Arc<dyn Error + Send + Sync>` in `FiringFailed::error`, so
  that `FiringFailed` is `Clone`.
- **Panics are caught** (`catch_unwind` with `AssertUnwindSafe`) in the
  one place a transition function is called, in flight, and converted to a
  failure whose error is `Panicked { message }` (`Display`
  `"panicked: {message}"`; message = the `&str`/`String` payload, else
  `"panic payload of unknown type"`). The firing lands as a failure.
  Under `panic = "abort"` the process dies, as the user chose.
- **A take lends** (stage 2, rounds 5a and 5b; 2026-12-04). The engine
  keeps a taken token in its place's keeping, with when it arrived there:
  not counted, listed, queried or bound again while its firing is in
  flight, written back by a save where it stood, and put back there by a
  failure. The transition function is handed `Lent<T>` for a take arc, and
  a `Vec` of them for a count above 1 or a reset arc; it reads the token
  through `Deref`, never `&mut T`. To send a token on as it is, it returns
  `lent.pass_on()`, a `PassOn<T>`, or a whole list with `cars.pass_on()`
  (`PassOnAll`), along an output arc that declares `passing_on` that input
  arc; a passed-on token along any other arc, or a new one along such an
  arc, fails the firing. Back to the place it was taken from the token
  keeps its position; to another place of its net it is the newest, with
  the id it had; through a port into another net it takes an id of that
  net. So a place keeps its order of arrival apart from ids: each token in
  a place's queue has an arrival number, which the key index orders its
  postings by. A loan is passed on once, which the compiler checks; a
  `PassOn` of another firing's token fails the firing. A loan compares as
  its token does (`colour == "red"`).
- **A token that carries nets is lent as any other** (2026-12-05): its
  place keeps a share, so a save writes it as it was and its nets take no
  turn while it is lent. The transition function reads each net through a
  `CarriedNet` (`nets()`, `net()`), which derefs to `&Net` and so cannot
  fire, step, set or swap it, and changes the places its arc reaches:
  `put`, `remove`, and `put_lent`, which passes a token the firing took on
  into a port. The writes are kept on the firing's `Hold` and applied as
  it lands. `carry_on(token)`, a `CarryOn<T>`, lands `token`, built round
  `Net::stand_in()`s, under a new id, the real nets swapped in once every
  check has passed: a new token, along an arc that does not pass on.
- **Every arc that changes a token takes it** (round 6b, 2026-12-05).
  `MutateArc` is gone. A transition function that changes a token's data
  takes it and puts a new token back (a new id, the newest in its place;
  for a carrier, `carry_on`); one that only writes into the nets a token
  carries, or changes nothing, takes it with its reach and passes it on to
  its place, where it keeps its id and position. No transition function
  holds `&mut` to anything in a place, and no firing sends `Mutated` (a
  caller's `replace` still does).
- **A failed firing always has its tokens.** At launch, in its transition
  function (`Err` or panic) or at landing, every token it took is back
  where it was among the others of its place, with its id, and every net
  it reached as it was, before the `Failed` event and without events of
  its own; nothing is cloned for it. `Failed.put_back` names them, and
  `kind` says which function failed (`TransitionFunction`,
  `PlacementFunction`, or `NetFunction` for a deadline or a wait), that a
  parameter's copy for a later try panicked (`ParameterCopy`), or that its
  result could not be placed (`Unplaced`).
- **Landing is all or nothing.** Every output and every write into a net
  the transition function reaches is checked, a `Placement`'s arc, a token
  passed on or moved, stand-ins and every key, before any token lands; a
  key function that panics fails the firing, and refuses a token put in
  from outside (`NetError::KeyRefused`).
- **Guards, filters, key functions and priorities are handed `&T`.**
  Changing a token through interior mutability there is bad practice and
  at the designer's own risk: nothing undoes it.
- **The net stays consistent** after any failure: transition not in
  flight, nothing landed.
- A driver stops on the first `FiringFailed` (`DriverError::FiringFailed`).
- **A dropped firing is a failed firing**, for the
  crate's own `Launched` and `Completed`: one dropped without landing holds
  an `Arc` mark the net keeps a `Weak` to, as for a hold (§6.9). The net's next call that
  launches, lands, waits or cancels puts the tokens back as a failure does, logs `Failed` of kind
  `Cancelled` and counts it failed; until then reads show it in flight. A
  `Completed` whose firing the net has ended is refused `NotInFlight`. A
  public `Firing` dropped changes nothing: its firing lands all the same
  (§6.2).

Error types (`thiserror`, all `#[non_exhaustive]`):
- `BuildError`: from `NetBuilder::build`.
- `NetError`: API misuse: `NoSuchPlace`, `NoSuchToken`, `TypeMismatch`,
  `UnknownTransition`, `NotEnabled` (with its `reason`), `ForeignFiring`,
  `NotInFlight`,
  `NoSuchParam` (a `set_param` of a type no transition declared),
  `NoClonePlace` (a snapshot of a net with a `no_clone` place), and the
  refusals of a launch (§6.3). Wraps `FiringFailed` transparently, so `?`
  on `Outcome::into_result` gives a `NetError`. With `serde`, since slice
  16 (§6.6): `NotSerializable { place, name }` (an export of a net with a
  place not marked), `CannotSerialize { place, name, token, source }` (a
  token's own `Serialize` refused), `NoTemplate` (a duplicate of a net no
  template built), `InFlight { transition, name }` (a duplicate or a save while a
  firing is airborne), `NotDuplicable { type_name }` (the default
  `Nested::duplicate`), `CannotDuplicate { place, name, token, source: Box<NetError> }`
  (a snapshot that could not duplicate a nested token), `RebuildFailed {
  template, source }` (a duplicate whose factory failed or whose marking did not
  load back) and, since subnet places (§6.7), `CannotSaveSubnet { place,
  name, source }` (an export, a save or a duplicate of a net whose subnet has no
  saved form, `source` saying why: `NoTemplate` for one no template built).
  Also `NotSubnet` (a `subnet_scope` of a place that holds no subnet), and
  `InFlight` without the feature too, for a `subnet_scope` while a firing on
  one of the subnet's ports is airborne.
- `TemplateError` (`serde`, slice 16): from `Templates::build`:
  `NoSuchTemplate { name }`, `Factory { name, source }`.
- `FiringFailed`: a transition function returned `Err` or panicked, or the
  firing could not land; carries the transition, its `kind` and the shared
  error, and is `Clone`. Since slice 15 also `path`: where the transition
  is when it is in a net below the one that was stepped, one step per
  level, outer to inner, empty for the net's own. Each step is a
  `PathStep` (§6.7): `Token { place, token, net }` for a token's inner
  net, `Subnet { place }` for a subnet place's subnet, which names no
  token. A deep step fills it in on the way up, and the message names it
  (`transition "Sit" (TransitionId(0)) inside PlaceId(1) / PlaceId(0) #5
  "cabin" failed: ..`). It was a `(place, token, net name)` per level
  until subnet places, which a level with no token could not use. Since
  0.4.0 `nested_ids` holds, beside each step, the nested id of the net it
  leads to.
- `CommandError`: external input rejected. Wraps `NetError` transparently
  (unknown place, transition or token; type mismatch); with `serde`, also
  `NotSerializable`, `InvalidToken`, `NoSuchPlaceName`,
  `NoSuchTransitionName`, `NoSuchParamName`, `InvalidParam` and
  `ParamNotSerializable` from the JSON route, and `CannotLoadSubnet { place,
  name, source }` for a subnet place's entry in an imported marking that
  does not load into its subnet (§6.7). A rejected command changes nothing
  and emits nothing.
- `TooManyFirings`: the driver fuse, carrying a `RunSummary`.

**Names in errors (decided 2026-09-20).** An error escapes the scope where
the net lives: a `?` in `main` prints the message and exits, and by then an
id is useless to the person reading the log. So a runtime error about a
thing that *exists* carries both its id and its `name`; the name goes in
the `Display` message (`place "Uploads" (PlaceId(3)) cannot clone its
tokens`), the id stays as the field a program matches on. A not-found
error (`NoSuchPlace`, `UnknownTransition`, `ForeignFiring`, the by-name
`CommandError`s) carries the id alone, since there is no name; an error
naming several things (`PlacementError`: the transition, the arc and its
place) carries each one's name, and a place of another net is not named.
`BuildError` carries names only, as before. Events carry ids only: they are for
programs, and the net is alive when they are read.

## 8. Observation

Two channels with different jobs.

A firing reserved or in flight is kept on its transition, with its id, its
tokens and the time it was reserved or launched, from its first moment
until it lands or fails (a dropped one at the net's next call that
launches, lands, waits or cancels, §7), and every reader reads it there (`firings_in_flight`,
`firings_reserved`): a fact that has a home on the net goes there, not
into a channel per reader, so a heartbeat can say which transition has
run for fifteen minutes. A transition function that runs out of its
real-time limit fails its firing and runs on, abandoned (§6.5), since a
function on a thread cannot be stopped.

### 8.1 Events and observation

An event is one change to a net. Updates for a visualiser are O(changes),
never O(state). A net builds an event only while something observes it,
and never makes text for one otherwise; its `state_counter` and its
counts move either way.

- **An observer** (`net.observe(f)`, `net.observe_with(f, Inside::No)`,
  `net.unobserve(id)`) is called once per event, in order, within the call
  that makes the change and on its thread, never on a transition
  function's: with the event, the way down (`&[PathStep]`, empty for the
  net's own) and the net it happened in, `&Net`, as the event left it.
  With `Inside::Yes`, the default, it hears every net inside too. It must
  be `Send`; a panic goes on to the caller once the change is made, a
  firing the library launched having run and landed first.
- **The record** (`net.record_events(true)`) keeps the net's events, and
  those of the nets inside it wrapped as `Nested` or `Subnet`, until
  `drain_events` reads them. Off unless asked; `drain_events` gives nothing
  for a net never asked.
- A net inside another is reached only through the net around it, which
  lends it its observers with `Inside::Yes` and whether a record wants its
  events for as long as it reaches in (`observe.rs`). Nothing global is
  kept, and a net lent nothing pays nothing.

```rust
#[non_exhaustive]
pub enum Event {
    Reserved    { firing: FiringId, transition: TransitionId, reserved_at: SystemTime, tokens: Vec<InputToken> },  // a transition that waits for its launch
    Launched    { firing: FiringId, transition: TransitionId, launched_at: SystemTime, tokens: Option<Vec<InputToken>>, launch_value: Value },  // no tokens after a Reserved
    Landed      { firing: FiringId, transition: TransitionId, produced: Vec<PlacedToken> },  // at landing
    Failed      { firing: FiringId, transition: TransitionId, kind: FailureKind, error: String, put_back: Vec<PlacedToken>, abandoned: bool },
    FunctionReturned { firing: FiringId, transition: TransitionId, net: NetId, error: Option<String> },  // an abandoned function returned, and what went wrong as it ended
    Added       { place: PlaceId, token: TokenId },      // external extend / put (not seeds: builder seeding is setup, emits nothing)
    Removed     { place: PlaceId, token: TokenId },      // external remove / set_tokens
    Mutated     { place: PlaceId, token: TokenId },      // a caller's replace(), never a firing
    Switched     { transition: TransitionId, switched_on: bool },
    ParamChanged { name: String },
    Nested      { place: PlaceId, token: TokenId, net: String, nested_id: NetId, event: Box<Event> },  // slice 15
    Subnet      { place: PlaceId, nested_id: NetId, event: Box<Event> },  // §6.7
    Resynced,                                            // slice 16: the marking was replaced wholesale (import_marking)
}
pub struct InputToken  { arc: usize, place: PlaceId, id: TokenId, does: Does }  // arc: position among the input arcs
pub struct PlacedToken { arc: usize, place: PlaceId, id: TokenId }              // output arc, or the input arc for put_back
pub enum FailureKind { TransitionFunction, PlacementFunction, NetFunction, TokenCopy, ParameterCopy, Unplaced, Cancelled, TimedOut, DeadlinePassed } // transition function: Err, panic, a write a lent net refused; placement function: its panic; net function: a deadline at the launch or a wait between tries that failed; token copy: a token's copy failed as a later try launched, told only by a Python net; parameter copy: a parameter's Clone panicked as a later try launched, told only by a Rust net; unplaced ("result"): the result could not be placed; cancelled: cancelled or dropped before it landed (§7); timed out: past its real-time limit; deadline passed: past its net-time deadline (§6.5)
```

Every firing, however it is made (`fire`, `step`, `launch`, a deep step's
inner firing lifted as `Nested` or `Subnet`, the drivers, a control's
press), logs `Launched` when its transition function starts and then
`Landed` or `Failed`, and before them `Reserved` when its transition waits
for its launch. `tokens` lists every token taken or read, in arc order, on
the first of them; `put_back` lists the taken ones only. The events share
the firing's `FiringId`, which is how a reader pairs them. A net counts
its firings from 1, gives the id at the first moment and never reuses it;
each inner net has its own count; a built, restored or duplicated net
starts at 1 and a save does not keep the count;
`Net::continue_firing_ids(&old)` carries it on to a net rebuilt in
another's place, as a runner's `reset` does. `Net::next_firing_id` gives
the next.

`Nested` (slice 15) is an inner net's event, lifted into the record with
the place and token it happened in, the inner net's name and its stable
id; the rules for when are in §6.6. What a net did before it arrived
inside another is not told there; what it holds then is (§6.6). With `serde` the wrapped event is under
`"inner"`, since `"event"` is the tag.

`Resynced` (slice 16) is Python petritype's event of the same name:
something changed that is not told as events. `import_marking` emits it
once, instead of a `Removed` and an `Added` per token, and moves
`state_counter` by one; every token after it has an id the reader has not
seen, so a view re-reads the marking. Python records one per place, with the
place's name; an import here replaces every place at once, so it is one,
with no fields. The runner already reported a variant it does not know as
`reloaded {reason: "resync"}`, which is what this one means, and since
slice 17 maps it so by name, inside an inner net as `nested` around it.

### 8.2 Read API

```rust
net.places()      -> impl Iterator<Item = (PlaceId, PlaceInfo<'_>)>    // by value: name, type_name, serializable, nested, stepping (Some iff the place holds nets, 2026-11-21), keys (§8.3), subnet, port, port_of (§6.7), count (count is live, never stored)
net.transitions() -> impl Iterator<Item = (TransitionId, TransitionInfo<'_>)>  // by value: name, arcs, switched_on, in_flight, reserved, auto_concurrency, per_thread, counts, guard, priority, inline, waits_for_launch, real_time_limit, reads_external_state
net.arcs()       -> impl Iterator<Item = ArcInfo>   // Input { name, place, transition, kind, filter, reaches } | Output { name, transition, place }; transition order, inputs then outputs
net.topology()    -> Topology   // places, transitions, arcs and topology_counter as owned values; shape only, no counts or switches (slice 14)
net.groups()      -> impl Iterator<Item = &str>   // §6.8: the groups' names in declared order; PlaceInfo::group and TransitionInfo::group say a node's
net.place_named(&str) -> Option<PlaceId>;  net.transition_named(&str) -> Option<TransitionId>
net.place_ref::<T>(&str) -> Option<PlaceRef<T>>   // slice 15: a typed handle by name, checked by TypeId
net.nested(place, token) -> Option<Vec<(&str, &Net)>>   // slice 15: a nested token's inner nets (§6.6)
net.nested_scope(place, token, f) -> Result<R, NetError>    // slice 15: the same, mutably, lifting on return
net.subnet(place) -> Option<&Net>;  net.subnet_scope(place, f) -> Result<R, NetError>   // §6.7: a subnet place's subnet, to read, and to step or change
net.port_ref::<T>(subnet, &str) -> Option<PlaceRef<T>>   // §6.7: this net's handle for a port, by its subnet place and its name
net.is_quiescent_deep() -> bool                   // slice 15: quiescent here and in every inner net not in a passive place
net.param::<T>(name) -> Option<&T>;  net.params() -> impl Iterator<Item = (&str, &'static str)>   // §10: a parameter by name; every name and type name
net.enabled() -> Vec<TransitionId>;  net.is_enabled(t) -> bool;  net.is_switched_on(t) -> bool;  net.priority_of(t) -> Result<f64, SelectionFailed>
net.count(place)  -> usize
net.tokens(place) -> impl Iterator<Item = (TokenId, &dyn Any)>
net.label(place, token) -> Option<String>            // via PlaceMeta.debug; truncated to label_limit (default 100) + "..."
net.debug(place, token) -> Option<String>            // the same Debug text untruncated: what label is cut from
net.token::<T>(place, token) -> Option<&T>           // typed downcast for custom widgets
#[cfg(feature = "serde")]
net.json(place, token) -> Option<Result<serde_json::Value, NoJsonForm>>  // structured view, serializable places only; no JSON form for a NaN or an infinity
#[cfg(feature = "serde")]
net.export_marking() -> Result<Marking, NetError>    // slice 16: every place's tokens as JSON by place name (§9)
#[cfg(feature = "serde")]
net.duplicate() -> Result<Net, NetError>                  // slice 16: rebuilt from its template, state copied across (§6.6)
#[cfg(feature = "serde")]
net.template() -> Option<&str>;  net.templates() -> &Templates   // slice 16: the stamp's name; the registry nested tokens are rebuilt from
net.snapshot() -> Result<Snapshot, NetError>         // owned copy of the *state*, not the net (see below); Err if any no_clone place
net.keys(place, token) -> Option<Keys>               // slice 18: the token's keys, derived now (§8.3)
net.query(&Query) -> Result<Vec<Match>, NetError>   // slice 18: every token a query keeps, from the index (§8.3)
net.distinct_values(key, places) -> Vec<KeyValue>    // slice 18: a key's values in order of first appearance
net.matches(&Query, place, token) -> Result<bool, NetError>            // slice 18: one token against a query, parameters read from the net
net.first_match(place, &Filter) -> Result<Option<TokenId>, NetError>   // slice 19: the token an arc with this filter would choose now
net.topology_counter(), net.state_counter()
net.counts() -> Counts; net.transition_counts(t) -> Counts   // §4.1; also TransitionInfo::counts
```

`Snapshot` (slice 11) is the marking, the switches, the in-flight set, the
parameters and the counters, cloned through the `PlaceMeta` vtables into an
owned `Send + Sync + Clone` value with the same read API names as `Net`
(`places`, `transitions`, `arcs`, `topology`, `count`, `tokens`, `token`,
`label`, `debug`, `json`, `is_switched_on`, `in_flight`, `param`, `nested` since slice 16, `keys`, `query`,
`distinct_values` and `matches` since slice 18, by scanning, `groups` since 2026-11-21, the counters). It is *not* a `Net`, and
cannot be: guards and priorities are boxed closures that cannot be cloned,
and the tokens a firing in flight took are not in the net at all; a what-if
copy is a rebuild from the builder. What it is for: a renderer or inspector on another thread owns
a consistent copy while the driver keeps `&mut Net`, and a test keeps the
state at one moment to compare with another. The enabled set is not stored
(guards are closures on the live net). Snapshotting emits nothing and moves
no counter. Without `serde` a net with a nested place cannot be snapshotted;
with it (slice 16) the nested place's tokens are duplicated from their templates
(§6.6), and `snapshot.nested(place, token)` reads their inner nets, under the
live token ids. A subnet place's subnet is snapshotted as a `Snapshot` of
its own, which `snapshot.subnet(place)` reads (§6.7).

### 8.3 Keys, queries and the index

**Built 2026-10-09, slice 18.** Phase 1 of the token-keys proposal, the
Rust track's first item. A token may carry **keys**: named
attributes a place derives from each of its tokens, each by a function the
net's author writes. With keys, "every bird" is a question the net can
answer: a process asks for the tokens a filter lets through and gets each
one's place, id, keys, label and JSON; a viewer filters what it draws by
them, and makes its tabs from the values one key takes. The example is
`petritype/examples/wildlife.rs`, species across habitats, which is also
the protocol's conformance net `wildlife` (PROTOCOL.md §11).

```rust
pub enum KeyValue { Str(String), Int(i64), Bool(bool), Float(f64) }   // Clone, Eq, Hash, Ord; From<&str | String | i64 | bool | f64>; Display
pub enum KeyKind { Str, Int, Bool, Float }                 // what a key is, read off its function's type
pub trait KeyType: sealed {}                               // String, &'static str; i64, i32, i16, i8, u32, u16, u8; bool; f64; an Option of one
pub struct Keys;                                           // (name, value) pairs in declaration order, a missing key left off: get, iter, names, len, is_empty
b.key(place: PlaceRef<T>, name: &'static str, f: impl Fn(&T) -> K + Send + Sync + 'static)   // K: KeyType

#[non_exhaustive] pub enum Filter { .. }                   // the `filter` module: Filter::equal, one_of, all_of, absent, function, ..
pub struct Query { pub filter: Option<Filter>, pub places: Option<Vec<PlaceId>>, pub prefix: Option<String> }

#[non_exhaustive] pub struct Match { pub place, pub token, pub keys: Keys, pub label: String, #[cfg(serde)] pub json: Option<Value> }
net.keys(place, token) -> Option<Keys>
net.query(&query) -> Result<Vec<Match>, NetError>             // NoSuchPlace for a place `places` names that is not there; FilterRefused
net.query_ids(&query) -> Result<Vec<(PlaceId, TokenId)>, NetError>   // slice 20: the same tokens, nothing rendered
net.distinct_values(key, places: Option<&[PlaceId]>) -> Vec<KeyValue>
net.matches(&query, place, token) -> Result<bool, NetError>
net.check_query(&query) -> Result<(), NetError>               // what `query` would refuse, asked alone
snapshot.{keys, query, query_ids, distinct_values, matches}  // the same answers, by scanning
PlaceInfo::keys;  TopologyPlace::keys;  KeyInfo { name, kind, optional }
BuildError::{FilterRefused, SeedKeyRefused};  NetError::{FilterRefused, KeyRefused};  FilterRefusal
```

- **Declaring.** One call per key, `b.key(place, "species", |s: &Species|
  s.name.clone())`, the keys listed in the order of the calls. The kind is
  read off the function's return type, a sealed `KeyType`, so it cannot
  be written wrong: the types that convert to a key value without loss and
  show as what they are, and an `Option` of one (below). `u64`, `usize`
  and `f32` are not, each a compile error. The
  names and kinds are known before any token exists, because a reader
  needs them first: a viewer's filter bar, the protocol's `keys`
  (PROTOCOL.md §13.1). The token type needs no trait. A name declared
  twice on one place is `BuildError::DuplicateKeyName { place, name }`,
  reported from `build()` like `NotNested`, the call itself staying
  infallible. Any place may declare keys, a nested one included.
- **Values** are strings, whole numbers, booleans and, since 2026-12-02,
  numbers with a fraction, nothing else, and compare by kind and then by
  value: `Int(1)`, `Str("1")`, `Bool(true)` and `Float(1.0)` are four
  values. With `serde`, `KeyValue` is untagged, the bare JSON value (a
  fraction a JSON number), and `Keys` serialises as an object in
  declaration order. `Ord` exists for sorted containers and is arbitrary
  across kinds.
- **Kinds, 2026-12-02.** Each key has a kind, `KeyKind::Str`, `Int`,
  `Bool` or `Float`, from its function's type. A `Float` is finite, with equality, hashing and order written by hand so that the
  index can hold one (`-0.0` equals `0.0`). A key with a fraction is
  compared by order only, since equality between fractions gives wrong
  answers: `equal`, `not_equal`, `one_of` or `same_key` on one is
  refused (`FilterRefusal::EqualityOnFraction`, below). A key function that
  gives a fraction that is not finite is refused where the token would
  land: the firing that would land it fails, with a
  `KeyRefused` as its error, before any of its outputs land, as it does
  for a key function that panics there (since round 5a of stage 2), so
  the error shows where it was caused and no token lies in a place with
  a key nobody can read; an inject or
  a command is refused with `NetError::KeyRefused`, the net unchanged
  (`put`, `extend` and `set_tokens` panic with its message); an import is
  refused; and a seed is `BuildError::SeedKeyRefused`.
  `PlaceInfo::keys` lists each key as a `KeyInfo`.
- **A key that may be absent, 2026-12-02.** A function returning
  `Option<K>` declares a key a token may lack (`KeyInfo::optional`); `None`
  leaves the key off the token's `Keys`, so `distinct_values` lists values
  only. A missing key equals nothing and has no order: `equal`, `one_of`
  and the order comparisons reject the token, `not_equal` accepts it,
  `absent` and `present` select by it, and `same_key` never pairs
  it. Not taken: a stand-in value, which shows as if it were real, and
  every comparison rejecting a missing key, under which "is 3" and "is not
  3" would leave a token to neither.
- **The vtable** (§4.2) gains the keys, one entry per `key` call (§4.2
  shows them). A token's keys are read once each time it lands, every
  function asked once, and the values handed to the index.
- **Keys are derived, never stored.** `Net::keys` computes them from the
  token each time it is asked, which is why it returns `Keys` by value
  where the proposal wrote `Option<&Keys>`. A `replace` that changes what
  a key function reads changes the token's keys. A key
  function should be pure: a key that changes behind the net's back (by interior
  mutability, say) is one the index does not see. Nor should it panic: it
  runs inside the net's bookkeeping, where a panic is not caught as a
  transition function's is (§7), the footing a token's `Debug` and `Clone`
  are on already.
- **Reading the names.** `PlaceInfo::keys` is a slice borrowed from the
  net, so that `PlaceInfo` stays `Copy` (the Bevy reader takes it by
  value); `TopologyPlace::keys` is owned, and with `serde` written as the
  wire writes it, `"keys": [{"name", "kind", "optional"?}]`, only when non-empty. With
  `serde`, `KeyKind` reads its four words as well as writing them.
- **Filters, 2026-12-02** (stage 2, step 3b; the reasons are in
  `dev-docs/API_MODEL.md`, "Firing"). A filter is a function of one token that says yes or
  no, where until then it was a list of clauses: the standard ones are
  data a caller with no registered code can send, a designer's is a named
  closure, and the `filter` module lists them. A `Query` holds a filter,
  or none to keep every token, and beside it the places it looks in,
  `places` by id and `prefix` by the start of a place's *name* (the
  protocol's §13.2), never a transition, which holds no tokens. A query
  passes over a place that does not declare a key its standard filters
  name, or holds another type than its designer's filters ask of. A place
  in `places` the net does not have is `NetError::NoSuchPlace` (the wire's
  `unknown_place`). What a filter cannot ask of a place is refused, never
  answered with a quiet no, `FilterRefusal` saying what: on an arc as
  `BuildError::FilterRefused`, in a query as `NetError::FilterRefused`
  from `query`, `query_ids`, `matches`, `first_match` and `check_query`,
  which a runner asks before it keeps a connection's filter. With `serde`
  a `Filter` is `Serialize` in the protocol's shape, and the runner keeps
  a wire shape of its own.
- **A parameter in a filter.** A comparison may name a net parameter of a
  key type or an `Option` of one, `Parameter::named("limit")`, read
  whenever the filter is asked; holding `None` it is equal to nothing and
  has no order, as a missing key is. A name the net lacks, a parameter of
  another type, and one whose type is of another kind than the key are
  refused with or without `serde`, so no cargo feature decides whether a
  net builds.
- **Queries.** `Net::query` returns `Match`es in place order and then
  token order, the order `tokens` gives (oldest first); `label` is
  `Net::label`, `json` is `Net::json` for a serializable place.
  `Net::query_ids` (slice 20) finds the same tokens in the same order and
  returns their `(place, token)` alone, rendering no label and no JSON: what
  the runner's projection (§19.3.12) counts, pages and remembers, rendering
  only the tokens it writes. `Net::matches`
  asks the same question of one token, for a reader that has just been told
  of a token by an event. `Net::distinct_values(key, places)` lists the
  values in order of first appearance, place order then token order (the
  proposal's `Bird, Mammal, Reptile, Fish`; `Omnivore, Herbivore` for
  `Tundra`), and is empty for a key no place declares.
- **The index** is what lets a query cost what it finds. Per key name, per
  value, the ordered set of `(PlaceId, TokenId)` holding it
  (`HashMap<&'static str, HashMap<KeyValue, BTreeSet<..>>>`, values no token
  holds removed). A query resolves its parameters once; where its filter
  asks keys for equality (`equal`, `one_of`, inside `all_of` too) it asks
  the index how many tokens hold each one's values, starts from the one
  the fewest hold, and reads only those tokens (found in their place by
  binary search, since a place's queue is in id order), asking the rest of
  the filter of each. A filter that asks no equality reads the places it
  covers in full.
  `distinct_values` reads the index alone. It is kept by the net at every
  point a token enters a place, leaves one or changes in it: the one
  insertion path `insert_erased` (seeds, `put`, `extend`, `set_tokens`,
  `apply`, a firing's outputs, an import), a failed firing restoring what it
  took, the consuming arcs at launch, `remove`, the clearing in
  `set_tokens` and `replace`. No token's keys are stored: key functions are
  pure, so a token's old entries are found by extracting from the value
  about to leave. Around a `nested_scope` closure, where a key may read the
  inner nets, the token's keys are read before the nets are lent and again
  after. The one change the net learns
  of only afterwards is an inner firing of a deep step; there a key whose
  new value already lists the token is left as it is, and a key the firing
  changed is found by looking through that key's values (since 2026-11-28,
  where every key was). Reading each member's keys before its turn would
  cost more: most turns tried fire nothing. `import_marking` empties the index and refills it as it
  refills the places; nothing of it is ever saved (the proposal's R7). A
  `Net`'s `Debug` prints how many values each key has, never the values.
- **Token order.** The index's sets are in place order then id order, and
  a place's queue is in id order too, except after two restoring firings of
  one place land out of order behind a token put in meanwhile (§7). Such a
  place is marked unordered until it next empties, and a query or a
  `distinct_values` reads it in queue order instead. Correctness first: the
  crate's own tests compare the kept index with one rebuilt from the
  marking after every kind of change, and `tests/keys_and_queries.rs`
  compares the net's answers with a snapshot's and with the read API by hand.
- **A snapshot** has no index of its own: `Snapshot::query`,
  `distinct_values`, `keys` and `matches` scan, and give the net's answers
  for the same moment, parameters included.
- **What Python does differently** (its "As built"). No index: keys are
  derived on demand and a query scans, the index being this side's
  performance measure; the spelling is `Place(keys={..})`,
  `Keys.of`, `Filters.equal("class", "Bird")`, `Query.matches` and
  `Query.distinct`, and a query names places by name.

**Arcs with a filter, 2026-10-09** (slice 19). Phase 2 of the same
proposal, its R5. An arc with a filter chooses its token by its keys
instead of taking the front one, so that "the oldest bird in `Forest`" is
one arc rather than a transition that takes the whole place and puts most
of it back. Python built the same (its "As built").

```rust
TakeArc::new(forest).filter(Filter::equal("class", "Bird")).named("species")   // on any arc (§4.4)
TransitionInfo::filters: &[Option<Filter>]     // beside `inputs`, Some exactly for an arc with a filter
TopologyTransition::filters: Vec<Option<Filter>>
ArcInfo::Input { .., filter: Option<Filter> }  // not Copy
net.first_match(place, &filter) -> Result<Option<TokenId>, NetError>
BuildError::FilterRefused { transition, arc, refusal }
#[cfg(serde)] Filter: Serialize   // the protocol's shape
```

- **Enabled** when, besides the usual conditions, the arc's place holds
  a token its filter accepts, asked of that one place. A parameter the
  filter names is read whenever the net asks whether a transition is
  enabled, so a `set_param` can make it enabled or not without a token
  moving; its key value is read once per value. A guard is asked only of
  tokens the filters accept.
- **Which token.** The first in queue order its filter accepts: the oldest,
  unless a restoring firing has put a younger one in front (token order,
  above). A take arc takes it from wherever it stands; a read arc lends it
  where it stands (§8.4). Every other token stays where it was, under its
  id: the firing's `Launched` names the one token, and no `Removed` or
  `Added` is emitted for the rest.
- **Asked of the index** (`index.rs`, "Arcs with filters"). For a filter
  of equalities alone, the equality whose values the fewest tokens hold
  gives the candidates, in id order within the place, and the first that
  the other equalities' postings also hold is the token, found without
  extracting a key; a filter that asks more is asked of those candidates,
  or of every token in queue order where it asks no equality. An
  unordered place is walked in queue order instead. So an arc whose
  equalities are rare on a long place costs the matches it tries, not the
  place's length, and the enabling check runs at every scan. The crate's
  tests compare it with a front-to-back scan after every kind of change.
- **The index kept right** at the same points as before: a token taken
  from the middle leaves it as one taken from the front does (removal from
  the middle keeps a place in id order).
- **Failure.** A failed firing puts a filtered take's token back where
  it was, in the middle of its place if it came from there, with its id.
- **Checks.** A take arc with a filter may share its place with other
  takes (§4.4); a read arc with one shares it with no arc
  (`ArcCannotSharePlace`). A take consumes, so it counts in
  `assert_acyclic` and in `assert_no_source_transitions`; a read arc
  consumes nothing and counts in neither. A filter that names a key its place does not
  declare, or asks what the key cannot answer, is
  `BuildError::FilterRefused`: a transition that can never fire is
  cheaper refused at build than found by watching a net that does not
  move. (There is no warning channel to say it more gently.) A wrong
  function parameter is a compile error, as for every arc (`tests/ui/`).
- **The types.** The filter is not `Copy`, so it lives *beside* the kind:
  `ArcKind` stays `Copy`, and `TransitionInfo` keeps its `inputs` slice
  beside a parallel `filters` slice (still `Copy`, being borrowed).
  `ArcInfo::Input` carries the filter and is not `Copy`.
- **On the wire** (PROTOCOL.md §5.1, §13.5) an arc with a filter carries
  it as declared, a parameter by its name, unevaluated. The core's
  `Serialize` for `ArcInfo` and `Topology` writes it in the protocol's
  shape (`{"arc":"input",..,"does":"take","count":1,"filter":{"function":"equal","key":"class","value":"Bird"}}`,
  `filter` and `filters` written only where there is one): the protocol's
  shapes keyed by name live in the runner (§19.2), which maps the ids. `petritype-dot` dashes an arc
  with a filter and writes the filter on a temporary arc only (`class =
  Bird`).
- **The example.** `Migrate Forest Wetland` is one take arc with the
  filter `class = Bird` into `Migrating`; its guard keeps the test on `season`, which is a parameter
  and not a key of the token. On a `Forest` of a robin and a fox: one
  firing, one token taken and one produced, the fox under its old id;
  with the fox in front and an owl behind it, the owl is taken.
- **The example, second edition** (2026-10-13, with the Python track,
  which re-recorded the shared `06_keys_query_filter.json`). Every
  transition but `Settle` has a filter: the migrations take the oldest
  bird in autumn, the default; `Spread Savanna Wetland` halves the egret while it
  is above `spread_threshold` (200) and sends a copy with the rest to
  `Wetland`; `Decline Forest` halves the deer while above 10 and `Decline
  Tundra` the lemmings while above 100. Left alone, the net fires nineteen
  times and stops.

**Choosing by another input** ("the unit this order names") is the
standard guard `Guard::same_key(("order", "unit"), ("unit", "name"))`
(since 2026-12-03, in place of the filter `equal_to_input` of
2026-11-23): the arc declared later is looked up through the key index by
the value of the earlier arc's token, the earliest pair in declaration
order first, an order whose unit is not there waiting without holding back
the orders behind it. Both arcs hand one token, they may share a place (a
token is never its own partner), no arc is paired on and paired from, and
the keys are of one kind, without a fraction; a missing key never pairs
(`GuardRefusal`, `guard.rs`). Inside
`all_of` a designer's guard is asked only of the pairs the index gives.
On the wire it is the transition's `guard`, `{"function": "same_key",
"arcs": [{"arc", "key"}, {"arc", "key"}]}`, and `petritype-dot` draws it
under the transition's name, `[order.unit = unit.name]`. The shared
conformance nets `couriers`, `roll-call` and `crew` (inside `all_of`)
and their transcripts show it.
`tests/guards.rs`, `tests/same_key.rs`.

**Pattern notes.** A game's pattern "select by key" (take the whole place,
a guard that scans it, a transition function that splits it, the rest
returned through a placement) is one arc with a filter now. Its cost was
per firing, in the size *n* of the place: *n* tokens consumed and *n*
produced (a remove and an add per token, as the proposal counts them), *n*
− 1 of them tokens nothing happened to, back where they were under fresh
ids, and a viewer re-animating every one; and the choice was made twice,
by a scan in the guard and another in the transition function. Such an arc
costs one token out and, if the function says so, one in; the others are
not mentioned and keep their ids; and the choice is one question to the
index, asked by the enabling check and again at launch. `wildlife`'s
`Migrate` was P2 until this slice. P1 (a guard comparing the *front*
token's key) stays right where only the front may go, since FIFO order is
the point there; P2 is the pattern this replaces.

Choosing one token by a value another input carries ("the unit this order
names") meant, until 2026-11-23, taking every unit, finding the one the
order names in the transition function, and putting every unit back, each
under a fresh id, a viewer re-animating them all, the choice made in the
function where no guard or reader could see it. A `same_key` does it in
one firing (above): the unit is chosen by the index, the others are not
mentioned and keep their ids, and an order whose unit is not there waits
without holding back the orders behind it.

### 8.4 Read arcs

**2026-11-23** (step 2 of the arcs spec, names agreed with Oleg; built with
the Python track). A read arc and a survey arc lend the transition
function tokens to look at, without taking or copying them:

```rust
ReadArc::new(limit).named("limit")               // &T, the oldest token; with .filter(f), the oldest the filter accepts
SurveyArc::new(promos).named("promos")           // Vec<&T>, every token, zero or more
```

- **Words.** A *read arc* is the literature's arc that tests a token
  without taking it; a *survey arc* reads every token. With the inhibitor
  arc they are the arcs that take nothing.
- **Nothing moves.** No token leaves its place, no id changes, nothing is
  copied. The firing's `Launched` lists each token read as `Does::Read`,
  and a `Failed` puts none back. A firing whose inputs all take nothing is
  still a firing, reported as such. A read arc holds its transition back
  while there is no token (one its filter accepts, if it has one); a
  survey arc never does, and lends an empty `Vec` on an empty place.
- **No `Clone`.** The impls ask `T: Send + Sync + 'static` alone, so a read
  or survey arc reads a `place_no_clone` place and a place of net-carrying
  tokens. A token that carries nets is read in place, so its nets keep
  their ids.
- **How the token is lent** (since round 7a of stage 2). The launch
  clones the place's `Arc` of each token a read arc chose into the
  firing's shares (`reads`, in arc order, beside `taken`), and the
  transition function is lent it from there through
  `ErasedInput::Lent(&'a ErasedToken)` or `ErasedInput::LentAll(Vec<&'a
  ErasedToken>)`, as a take is lent its token. The share goes back as the
  firing lands or fails. Such an arc shares its place with no other arc of
  its transition (`ArcCannotSharePlace`). No unsafe code. The transition
  function cannot change what it is lent
  (`tests/ui/fail_read_arc_mutates.rs`, `fail_read_arc_writes.rs`).
- **Held.** A token in a place whose `Arc` anything else shares is being
  read (`place::is_read`): only a launch makes a share, on the engine's
  thread. Every act that needs a token alone asks first: an arc that
  takes passes it over (`search::Busy`), a reset arc waits, `remove`,
  `replace`, `set_tokens` and `nested_scope` refuse it (`BeingRead`), a
  transition function's `CarriedNet::remove` fails its firing, and a deep
  step and the concurrent driver pass over its nets (`Net::held`). Each
  transition records what its firing in flight reads
  (`TransitionSlot::reading`) so that a refusal names it.
- **With the other rules.** A read arc with a filter chooses as a take arc
  with one does, through the index, a port's through its subnet's, and a
  read arc, which gives one token, may be paired by a `same_key` (§8.3); a
  survey arc gives every token and is refused there. Neither consumes, so
  neither counts in
  `assert_acyclic` or `assert_no_source_transitions`. Both work on a port of a subnet place.
- **Drawn** by `petritype-dot` dotted and dim grey with a normal
  arrowhead, dashed with a filter; a survey arc has the hollow square at
  its tail of the arcs of every token, zero or more. The shared conformance net `roll-call` and `17_read_arcs.json`
  read a place of net-carrying tokens by each form. `tests/read_arcs.rs`.

### 8.5 Ports on a token's net, and the reach an arc declares

**2026-11-23** (step 3 of the arcs spec, parts 3a and 3b; built with the
Python track). A net a token carries may mark ports as any net may
(`NetBuilder::port`).

```rust
TakeArc::new(field).reaching(["Orders In"]).named("unit")   // only on an arc that takes
ArcInfo::Input { .., reaches: Vec<Reach> }    // empty for an arc that names none
TransitionInfo::reaches: &[Vec<Reach>]         // TopologyTransition::reaches, one per input arc
BuildError::{ReachOnArcThatDoesNotTake, ReachIntoNoNets, EmptyReachName}
```

- **Ports shown everywhere (3a).** The runner writes `port: true` on a
  marked place in the topology of every net, the loaded net and a net a
  token carries as well as a subnet (PROTOCOL.md §5.1). `petritype-dot`
  marks such a place with one dotted ring (§6.9).
- **No declaration on the place of nets.** A place whose tokens carry nets
  does not say which ports they offer: the nets arrive with their tokens at
  run time and may differ, each shows its own ports when read by path, and
  the arc's reach is the outer net's statement of what it uses. A
  declaration on the place would be a second statement of the same thing,
  true of the nets the author had in mind and checked against none.
- **The reach (3b).** `.reaching([..])` records the names on the arc
  (`InputSpec::Arc::reaches`), which takes exactly as it would without
  them. Since 2026-12-05 only an arc that takes has it (`TakeArc`,
  `ResetArc`, a take with a list): only a transition function that took a
  token writes into its nets. On a read, survey or inhibitor arc it does
  not compile (the marker `ReachOnTake`,
  `tests/ui/fail_reach_where_no_take.rs`), and the build check behind that
  is `ReachOnArcThatDoesNotTake`, before `ReachIntoNoNets`. The names
  travel with the transition (`TransitionSlot::reaches`, beside `filters`)
  to the read API, the topology, a snapshot, the wire (`reaches`, written
  only when not empty) and a drawing (`petritype-dot`, since 2026-12-14, a
  cell per place reached in the place that holds the nets, with arrows for
  what the transition function puts and removes).
- **Enforced since 2026-11-28** (§6.9). A transition function writes an
  encapsulated net its arc hands it only at the ports the arc names. The
  names are an upper bound: a name the token's net does not have as a port
  is found out nowhere, the nets arriving at run time, and is no error.
  The build refuses only what can never be right: a reach on an arc that
  does not take, on a place whose tokens carry no nets
  (`ReachIntoNoNets`), and an empty name (`EmptyReachName`).
- **The conformance net** `trays` and `18_ports_on_a_token.json`: a unit, a
  token that is a net with two ports, handed an order through one and its
  shot collected from the other, each outer arc naming the port it
  reaches, and the unit read by path showing `port`. `tests/reaches.rs`.
- **Every place a transition function changes, with what it puts there
  (2026-12-12, stage 4 step 3; `dev-docs/placerules.md`, rule 5).** The
  reach names every place a transition function changes in a carried net,
  exposed or encapsulated: a put, a removal, a token moved in. An entry is
  a `Reach`: a name alone (any number of new tokens), or a name with an
  output arc's count or range and `passing_on`, refused at build as an
  output arc's would be, plus a number that follows an arc or passes on
  where the reaching arc takes other than one token, and a place named
  twice (`InvalidReach`). A most at a place with a capacity is reserved in
  the taken token's net (on the firing's `Hold`, counted as coming there),
  and a token whose net has not the room is passed over; an arc of every
  token that such a most follows chooses after the arc that reaches. A net
  arriving where an arc would reach a place with a capacity with no most
  is refused, at `Net::admit_reach`, by every path (`ReachWithoutMost`).
  At a port the arcs are the subnet's and those of the net around through
  the window, which the subnet keeps (`Net::reached_around`) since it
  never sees that net. `tests/reach_into_carried_nets.rs`.
- **What a transition function removes (2026-12-14,
  `dev-docs/reachrules.md`).** An entry states its removal in an input
  arc's words (`Reach::removes`, `Removal`), and with none lets the
  transition function remove nothing; a removal alone puts nothing,
  replacing the most of 0. A removal not allowed is refused as made
  (`RemovalBeyondReach`), one short of the least fails at landing
  (`OutputFault::Removed`). The search passes over a token whose net holds
  too few unread tokens to remove (`limits::carried_lacking`, limits
  looked at or not, as a filter is), and the room reserved is the most
  less the least removed, so a full place's token is swapped in one
  firing. `tests/a_reach_states_what_its_transition_function_removes.rs`.

## 9. External input

In-process input is plain methods; `&mut Net` guarantees a single writer:

```rust
net.extend(place: PlaceRef<T>, tokens: impl IntoIterator<Item = T>) -> Vec<TokenId>
net.put(place: PlaceRef<T>, token: T) -> TokenId                       // sugar: extend of one
net.set_tokens(place: PlaceRef<T>, tokens: impl IntoIterator<Item = T>) // replace all; empty = clear
net.remove(place: PlaceId, token: TokenId) -> Result<(), NetError>
net.take(place: PlaceRef<T>, count: usize) -> Vec<T>                  // the oldest; a net carried leaves the tree; try_take
net.replace(place: PlaceRef<T>, token: TokenId, value: T) -> Result<(), NetError>   // emits Mutated
net.set_switched_on(t: TransitionId, switched_on: bool);  net.switch_on(t);  net.switch_off(t);  net.is_switched_on(t)
```

Parameters: `net.set_param(name, value)`, see §10.

For input crossing a thread or coming from an untyped UI:

```rust
pub enum Command {
    Extend    { place: PlaceId, tokens: Vec<Box<dyn Any + Send + Sync>> },
    SetTokens { place: PlaceId, tokens: Vec<Box<dyn Any + Send + Sync>> },
    Remove    { place: PlaceId, token: TokenId },
    Replace   { place: PlaceId, token: TokenId, value: Box<dyn Any + Send + Sync> },
    SwitchOn    { transition: TransitionId },
    SwitchOff   { transition: TransitionId },
    SetParam  { name: String, value: Box<dyn Any + Send + Sync> },   // slice 11 (§10)
}
Command::{extend, put, set_tokens, replace}(place: PlaceRef<T>, ..)   // typed constructors, erased result
Command::{remove, switch_on, switch_off}(..)
net.apply(cmd) -> Result<(), CommandError>   // the one runtime TypeId check in the engine
```

**Done, slice 10.**

- A `Command` is built typed and travels erased. It carries a bare `PlaceId`,
  no `NetId` stamp: it is meant to cross a boundary where the stamp means
  nothing, and the `TypeId` check in `apply` is the guard. A command built
  for one net and applied to another therefore succeeds if the place at that
  index has the same type, and is `TypeMismatch` otherwise.
- `apply` is **atomic**: every token of an `Extend` or `SetTokens` is checked
  against the place's type before anything is written or cleared (Python's
  `_apply_command` checks all tokens first too), so a rejected command
  changes nothing and emits nothing. `TypeMismatch.found` is `"<erased>"`: a
  `dyn Any` knows its `TypeId` but not its name.
- The typed methods and `apply` share one erased path (`extend_erased`,
  `set_erased`, `replace_erased` over `push_erased`), so the two cannot
  drift; as a consequence the typed `extend`/`set_tokens` are atomic too.
- Channels between a UI thread and the driver are the caller's concern; a
  driver drains one in `run_indefinitely`'s `each_round` hook (§13), and
  the sender wakes it with the run's `RunSignal` (`wake`).
- With the `serde` feature, `JsonCommand` is the wire form: internally
  tagged (`{"command": "extend", "place": "Inbox", "tokens": [1, 2]}`),
  places and transitions **by name** (what a UI author or a saved file knows,
  stable across declaration-order changes), tokens as `serde_json::Value`
  and `TokenId`s as bare numbers. `Command::from_json(&net, json)` resolves
  names and decodes tokens with the place's `from_json` (places marked
  `serializable` only; `NotSerializable` otherwise), `Command::to_json(&net)`
  is the inverse, `net.apply_json(json)` is decode-then-apply. `PlaceId`,
  `TransitionId` and `TokenId` derive `Serialize`/`Deserialize` transparently;
  `NetId` only `Serialize`, since slice 15 (§4.1).

Input may arrive whenever the caller holds `&mut Net`, including while
firings are in flight.

**Done, slice 16** (`serde`): a whole marking, out and back in.

```rust
pub struct Marking;   // place name -> tokens as serde_json::Value, oldest first; BTreeMap, #[serde(transparent)]
Marking::new(); marking.get(place) -> Option<&[Value]>; marking.insert(place, tokens); marking.iter(); len(); is_empty()
net.export_marking() -> Result<Marking, NetError>
net.import_marking(&Marking) -> Result<(), CommandError>
```

- `export_marking` writes every place, empty ones as `[]`, in name order,
  so the same marking always prints the same text:
  `{"Door": ["Ada"], "Seats": ["Bram", "Cato"]}`. Every place must be
  marked `serializable` (`NetError::NotSerializable`, the first offender,
  checked before anything is encoded), nested places included, whose tokens
  then carry their inner nets in `Net`'s saved form (§6.6). Reading is not a
  change; tokens airborne with a firing in flight are in no place and in no
  marking.
- `import_marking` is a wholesale replacement: every check first
  (`NoSuchPlaceName`, then `NotSerializable` for any place of the net, then
  `InvalidToken`), then every place emptied and filled; a place the marking
  does not mention loads empty. **Token ids are not preserved**: each token
  gets a fresh id from this net (an id-preserving variant can follow). The
  event rule: one `Event::Resynced` and nothing per token (§8.1), the
  incoming nested tokens' inner logs forgotten as setup. Switches,
  parameters and the in-flight set are untouched. Atomic, like `apply`.

## 10. Parameters

Python's `kwargs` injected run-varying values (secrets, API tokens, tuning
constants) into a transition at construction, and `SetParam` changed them at
run time, without adding places to the diagram. Rust equivalent: a named
parameter, asked for by `Param::<T>::named(name)`, a non-arc input declared
alongside the input arcs. Transitions state what they need; `build()`
refuses to build until every parameter asked for has a value.

```rust
b.param("token", ApiToken("..."));     // serializable_param for one that may also cross a wire
b.transition("Fetch", (TakeArc::new(urls).named("urls"), Param::<ApiToken>::named("token")), (pages.named("pages"),), |url: Url, token: ApiToken| ..);
net.set_param("token", ApiToken("..."))?;  // between steps; emits ParamChanged { name }
net.param::<ApiToken>("token")             // Option<&T>, for guards and inspectors; net.params() lists them
```

**Done, slice 11; found by name since 2026-12-02**, until then by type, so
that a standard filter can name one and both libraries find it alike.
`Param<T>` implements `InputArc`, the one implementor that reads no place;
the sealed description of an input tuple yields `Arc { name, place, kind,
.. }` or `Param { name, type_id, type_name }` per position, and the
transition keeps the transition function's argument order as a list of
sources over its (arcs-only) input list, so the enabling check, `arcs()`,
the shared-place check, the cycle and source walks and the launch see
exactly the place arcs they always did. Build checks are in §12. A
parameter no transition asks for is allowed: a value for a guard, a filter
or a reader.

- **Storage**: one value per name on the `Net`, so two of one type need no
  newtypes.
- **What the transition function receives**: a clone. The function may run
  off-thread and cannot borrow the net. Heavy parameters put their big
  fields in `Arc`, as tokens do.
- **Bounds**: `Clone + Send + Sync + 'static`. Deliberately no `Debug`:
  `label()` and inspectors can never print a secret; a visualiser is told
  the name and the type name only.
- **Whether a transition is enabled**: changed only through a guard or a
  filter that reads one. Parameters always exist after `build()`;
  `set_param` replaces atomically between steps.
- **Diagram**: not a node. `TransitionInfo::params` and `param_names` list
  each transition's parameter types and names so a renderer can badge it.
- **Snapshot**: parameters are cloned into the `Snapshot`, readable there
  through `param::<T>(name)`.
- **Command**: `Command::set_param(name, value)`, checked by name and
  `TypeId` in `apply` (`NoSuchParam`, `ParamTypeMismatch`). On the wire,
  `JsonCommand::SetParam { param: "api_token", value }` sets a parameter
  given with `serializable_param`; `NoSuchParamName`, `InvalidParam`,
  `ParamNotSerializable` are the JSON route's failures.
- **Timing**: the clone is taken at launch, so a firing already in flight
  keeps the value it was given and the next launch sees the new one.
- **Not an arc**: excluded from `arcs()`, `assert_acyclic`, and
  `assert_no_source_transitions`.

Closures may also simply capture values (`move |url| fetch(&token, url)`).
That is plain Rust, not a feature: the net knows nothing about captured
values, they cannot be changed or observed, and the dependency is invisible.
Fine for a fixed database handle; prefer `Param` for anything that varies per
run or that a reader of the net should know about.

## 11. Runtime changes

- **The switch** is in the net (`set_switched_on`), not the driver: it
  affects whether a transition is enabled, visualisers read it from the net, every driver honours it.
- **Topology editing** is not built in v1 but is not precluded: ids are never
  reused, `topology_counter` exists, `Firing` does not borrow the net,
  `land` validates its targets. Adding `add_place::<T>()` later returns
  a fresh `PlaceRef<T>` and keeps compile-time arc checking.

## 12. Build-time checks

`NetBuilder::build() -> Result<Net, BuildError>`.

Always:
- Duplicate place or transition names.
- `stepping` on a place that holds no nets, one not declared with
  `place_nested` (`NotNested`, the first one given a rule; slice 15 for the
  `passive` mark, which the rule replaced on 2026-11-21). `stepping` itself
  stays infallible, as the other per-place options are.
- A key declared twice on one place (`DuplicateKeyName { place, name }`),
  the first offender, after `NotNested` (slice 18, §8.3). `key` itself is
  infallible.
- Arc names (§4.4): an empty one (`EmptyName`), one repeated among a
  transition's inputs or among its outputs (`DuplicateArcName`), and an
  input arc named as a parameter is (`InputNamedAsParam`).
- A count of 0, or of 1 written on a take or a read arc (`InvalidCount`).
- A transition's firing numbers, the first offender in declaration order:
  a real-time limit or a `recheck_every` of zero or one the clock cannot
  count to (`InvalidRealTimeLimit`, `InvalidRecheckInterval`), an
  auto-concurrency or `per_thread` of 0 (`InvalidAutoConcurrency`,
  `InvalidPerThread`), a `per_thread` other than 1 on an inline transition
  (`PerThreadInline`), a priority number that is not finite
  (`InvalidPriority`); a priority function or the selector asking what it
  cannot be handed (`PriorityRefused`, `SelectorRefused`); a launch or a
  cancel control whose node does not wait for its launch
  (`LaunchControlNode`, `CancelControlNode`); a
  timing or a net-time deadline with an argument it cannot have or a
  parameter it cannot read (`TimingRefused`, `DeadlineRefused`, §6.5).
- The net's clock given a rate it cannot run at, or the real clock given
  one (`InvalidClockRate`), or a simulated one to start before 1970 or
  after 9999 (`InvalidClockStart`, §6.5).
- Two reset arcs, or two survey arcs, of one transition on one place
  (`ArcCannotSharePlace { transition, place, kind }`, §4.4), checked for
  each transition before its arcs one by one; two output arcs of one
  transition into one place that both carry new tokens, or both pass on
  one input arc (`DuplicateOutputPlace`), after its guard.
- A filter that asks what its arc's place cannot answer
  (`FilterRefused { transition, arc, refusal }`, §8.3). Checked arc by arc
  with the counts and shared places above, the first offender in
  transition order.
- A guard that cannot be asked of its arcs (`GuardRefused { transition,
  refusal }`, §8.3), after the transition's other input checks.
- Groups (§6.8): two of one name (`DuplicateGroupName`), then the first
  node put in a second group (`PlaceInTwoGroups`, `TransitionInTwoGroups`)
  or a port's handle put in one (`PortInGroup`). `in_group` and
  `TransitionBuilder::group` stay infallible.
- Two parameters of one name (`DuplicateParamName`), then a
  `Param::<T>::named(name)` the net has no parameter for (`MissingParam`)
  or has at another type (`ParamTypeMismatch`). All before routing.
- Routed-output resolution (§4.5): `UnroutableOutput`, `AmbiguousOutput`,
  `UnreachableOutput`, each naming the transition and the type or arcs.
- (Return position count vs output arc count is carried by the types; a
  `debug_assert!` in `land` guards the erased index.)
- Last, after the opt-in checks below: a seed whose keys its place refuses
  (`SeedKeyRefused`, §8.3).

Opt-in:
- `b.assert_acyclic()`: iterative three-colour DFS over the input arcs that
  always take a token (take arcs, and reset arcs with a least) and output
  arcs; arcs that take nothing are excluded (they move no tokens), and so
  is a reset arc with no least, which may take nothing, so the proof does
  not lean on it (§4.4).
  Since 2026-11-28 a subnet place is followed through: a port leads to
  every port of the same subnet place that the subnet's own flow reaches,
  at any depth, itself included when a way leads back to it, so a cycle
  through a subnet's ports is found; one wholly inside a subnet is the
  subnet's own. Roots are transitions in declaration order, then places;
  the first cycle found is reported as
  `BuildError::Cycle { path }`, node names from the repeated node round to
  itself (first == last, so it normally starts at a transition), a port as
  `S/In` with `(inside subnet place "S")` between two ports, joined with
  `" -> "` in the message.
- `b.assert_no_source_transitions()`: every transition has at least one
  input arc that always takes a token, a take arc or a reset arc with a
  least; a transition whose arcs all take nothing (read, survey and
  inhibitor arcs) fails, and so does one whose only take is a reset arc
  with no least, which fires for ever on an empty place.
  First offender in declaration order → `BuildError::SourceTransition`.
- Both run after the always-on checks, source transitions before cycles.
- The pair is a static termination proof; each alone proves less, and the
  docs say so.

Compile-time (no check needed): arcs vs parameter types, positional
return position types and count, non-unit return with zero output places, seeded token
types, `Placement::along` argument types, a placement function's parameter
and return types.

## 13. Drivers

Thin loops over the net's own firing, in `petritype::drivers`: the
sequential one an unnamed `fire` waited for, the concurrent one each
net's maximal `step`. A run takes over the firings already in flight on
its net when it starts, and those its `each_round` leaves in flight, and
lands them. A failure in the net's tree while the run goes ends it,
whoever launched or landed the firing, a cancel excepted: each net tells
the run's listener (`observe::FailureListener`), lent down as observers
are. The summary counts what the run and `each_round` reserve, launch
and land, and, from the listener, every failure in the tree while the run
goes, a cancel included.

```rust
pub enum Mode { Sequential, Concurrent, ConcurrentWith { threads: NonZeroUsize } } // Default: Sequential
pub struct Limits { pub stop_after_n_firings: Option<u64>, pub error_after_n_firings: Option<u64> }
pub struct RunSummary { pub quiesced: bool, pub counts: Counts, pub waiting: Option<Waiting> }
pub enum DriverError {
    TooManyFirings { limit: u64, transition: TransitionId, summary: RunSummary },
    FiringFailed   { summary: RunSummary, error: FiringFailed },
    NetHeld { .. },   // a net around holds this one still (§6.3)
}

drivers::run(&mut net, mode, limits) -> Result<RunSummary, DriverError>
drivers::run_indefinitely(&mut net, mode, pace: Option<Duration>, signal: &RunSignal,
                          each_round: impl FnMut(&mut Net)) -> Result<RunSummary, DriverError>
```

- `run`: until quiescent or `stop_after_n_firings`. `quiesced == false` means
  a limit stopped the run and work may remain; call again to continue, or
  that it went as far as it could, which `waiting` says, reservations
  waiting for their launch included. The
  fuse (`error_after_n_firings`) raises `TooManyFirings` before the offending
  firing consumes anything. Subsumes Python's `execute_graph`, `Runner.run`
  and `run_to_completion`, which differed only in limits and return type.
- Both limits are **per call** and count **launches** (attempts, failures
  included), never a reservation, which neither stops; `counts` are the
  call's four, in the net and inside it, a firing the call did not begin
  left out. Python's fuse lives on a `RunContext` shared between calls;
  `Limits` is a plain `Copy` argument, so no half-spent fuse is carried
  from one call to the next.
- A failure stops the run: `DriverError::FiringFailed` carries the
  *first* one. There is no policy to switch off or go on, since a failed
  firing's tokens are back and it would fire again.
- `run_indefinitely`: the real-time regime. Never stops because nothing is
  enabled; ends at the first round after its `RunSignal` is stopped. Both
  drivers go by rounds (the module docs of `drivers` hold the rule):
  launch phase, land phase in launch
  order, then `each_round` with `&mut Net`, where the caller drains its own
  input channel or applies `Command`s: the driver stays channel-agnostic
  (§9), which is why there is no `inbox` parameter. A `fire` made there
  lands with the run's next round. The program calls the signal's `wake`
  once it has sent input, which wakes a run that waits; a round that
  changed nothing waits for a transition function's return, a wake, a
  time-out or the stop, never for a fixed time. `pace`, none by default,
  is a least time between the starts of two rounds. In sequential mode a
  round is one unnamed `fire`, waited for. No `Limits`: an indefinite run
  has no firing budget.
- `Mode::Concurrent` hears its transition functions return on an `mpsc`
  channel, which the signal wakes it on too. It launches each net's
  maximal step, each launch the net's own choice (§6.4). A firing that
  reads runs on a worker as any other.
- **Threads** (the thread limit, §6.4). The transition functions
  run on worker threads, `std` only, each idle worker waiting on a channel
  of its own: a call is handed only to an idle worker or to one spawned
  for it, so none waits for a worker, and a worker puts itself back among
  the idle before it hands on what came back. The limit is a variant of
  `Mode` rather than a field of `Limits` because `run_indefinitely` takes
  no `Limits`. The workers are threads of their own, not of a scope, so
  that a run ends while a transition function abandoned at its limit runs
  on: the driver waits on its channel until the earliest limit of a firing
  airborne, and ends that firing in its net.
- **A panic on the driver's thread.** A guard, priority,
  selector, key function, `Clone` or `each_round` that panics stops the
  launching as an error does: the loop runs under `catch_unwind`, every
  firing airborne is then waited for and landed (a landing that
  panics is kept and the others still land), and the first panic goes on
  with `resume_unwind`. So a driver never leaves a transition in flight,
  panic or not. A launch clears the in-flight mark when it panics, and
  `nested_scope` and `subnet_scope` index, lift and check on a panic as on
  a return (§17).
- **Added 0.4.0: the launch takes all its tokens or none.** It runs in
  three passes: `binding` reads the net and runs every key function and
  `Clone` the launch needs (the keys of each token to be taken, a
  parameter's clone), changing nothing; `mark_taken` runs `Nested::nets_mut` on the tokens
  where they lie; `take` moves the tokens and runs none of the net's own
  code. So a panic of any of it leaves every token where it was, with its
  id and its index entries, and the marks lapse with the firing's dropped
  hold. No token is cloned for it. Past that point only a transition
  function runs, under `catch_unwind` (§7).
- A driver never returns with anything in flight, on the error path
  included: it stops launching, then lands every completion it is
  still owed. So `in_flight()` is empty whenever a driver returns, and a
  driver never drops a firing (§7).
- `fire` (one firing) and `step` (a maximal step) are on `Net` itself;
  the selector is the net's own, given at build.

**Done, slice 15** (nets as tokens, §6.6):

- `Mode::Sequential`, in `run` and `run_indefinitely`, is a deep step in a
  loop (an unnamed `fire`) rather than the
  net's own choice alone, so running a net runs its inner nets, in §6.6's
  order and deterministically. `quiesced` is deep quiescence; the end of
  `run_indefinitely` asks `is_quiescent_deep`.
- `Mode::Concurrent` keeps its launch sweep for the outer net. When a sweep
  launches nothing and nothing is airborne, it makes one inner firing
  inline, as `step_deep` would choose it, and sweeps again (an outer guard
  may read an inner marking). Inner nets never get threads of their own in
  this version, and the ordering guarantee is the sequential driver's.
  (Superseded in 0.4.0: inner nets launch beside the outer net, below.)
- Both limits count every launch, inner ones included, and the fuse blames
  the first enabled transition at any depth. `RunSummary.counts` count
  inner firings as well as the outer net's, which the outer net's own
  counts leave out, so the driver counts each as it lands.

**Done, slice 21** (the deep policy, §6.6; 2026-10-12), **and the stepping
rule since 2026-11-21**:

- `Mode::Sequential` is a deep step in a loop, in `run` and
  `run_indefinitely`, so it follows the stepping rules as they stand; the
  loop did not change.
- (Superseded in 0.4.0 by deep concurrent firing, below; the rules kept
  their meaning.) `Mode::Concurrent` takes a deep step's three parts as
  `step_deep` does, a launch sweep being the outer net's own turn. Each
  time round the loop is one turn: an inline firing among the turns ahead of the outer net's (its
  inner-first places, then the ring's members before it), else the sweep
  (which, when it launches anything, makes the outer net the ring's cursor,
  through `Net::took_own_turn` inside the crate), else an inline firing
  among the turns behind it (the rest of the ring, then the outer-first
  places, which the net offers only while nothing of its own is airborne).
  After an inner turn the loop takes whatever has landed without waiting
  and goes round again. `run_indefinitely` takes one such turn a tick. So
  an inner-first net comes to rest before the outer net launches, a
  take-turns net has its turns whether or not outer firings are in flight,
  and an outer-first net waits for the sweeps to find nothing and for
  every firing to land, which is how every inner net ran here before slice
  21. The loop has no rule of its own: the parts are
  `Net::take_turn(Part::Ahead)` and `Net::take_turn(Part::Behind)`, inside
  the crate, where slice 21 had the round's two ranges (`Net::round`,
  `Net::inner_turn`) and a flag for the interleaved policy.
- The fuse blames what the round would try next: `first_enabled_deep`
  takes the parts in the same order, each member's own first one level
  down. In the concurrent driver (since 2026-11-28) each turn blames its
  own: an inner turn the first enabled of its part (`first_enabled_in`),
  a sweep the transition it chose, so a selector that declines attempts
  nothing and trips nothing, as in Python's concurrent loops. Since 0.4.0
  every net's sweep blames the transition it chose, at whatever depth.

**Added 0.4.0: deep concurrent firing** (proposal 3.2, built to the
owner's answers to the questions it left). Asked for by programs whose
inner nets are many and alike, a game's characters or a room's machines,
whose transition functions queued behind one another on the driver's
thread while the outer net's ran in parallel.

- **A pass.** Each time round its loop `Mode::Concurrent` makes one pass
  over the whole tree (`Pass::round` in `drivers.rs`): every net takes its
  round, and a net's own turn in it is a launch sweep of its own
  transitions (`Pass::own`), each launch its own choice by its selector,
  priorities and tie-break, its round robin's cursor moving, each function
  on a thread within the call's one thread limit, for every level. A pass that
  launched is followed at once by the next.
- **The rules keep their meaning** (§6.6); what changes is that the nets a
  band lets go go together. A net is *at rest* in a pass when its round
  launched nothing at any depth and nothing the driver launched inside it
  is in flight. Band 1: every inner-first member's round; the rest waits
  until every one is at rest, so the net around them fires only with the
  inside at rest, as in a deep step. Band 2, the ring, from where its
  cursor says: the net's own sweep and every take-turns member's round,
  each in every pass, none waiting for another to come to rest; the cursor
  moves to each that launched, so a member that could not go this pass
  goes first in the next. Band 3: every outer-first member's round, once
  the ring is at rest and nothing of the net's own is in flight, which is
  the rule's condition on what is in flight, unchanged. Passive members,
  and nets a firing holds, are never entered. A subnet held still by the
  in-flight rule of §6.7 takes no turn and keeps its place in the ring.
- **Addressing.** A firing goes to the crew with its *way*, one
  `deep::Level` per net on the way down: the `PathStep` a path names it by
  and the net's nested id. It lands by it (`Net::within_way`): each level
  found by its place, its token's id and its net's id, the completion
  landed in the net at the end, and on the way back up what each net
  logged lifted into the net around it (`Event::Nested`, `Event::Subnet`)
  and each token indexed again, as a deep step lifts a member's firing.
  The ids tell apart two nets of one name in one token. `PathStep` itself
  is unchanged; `FiringFailed` carries the ids beside its path
  (`nested_ids`).
- **Busy tokens.** A token one of whose nets has a firing in flight, at
  any depth, whoever launched it, is busy (`deep::Busy`) until every one
  has landed (since round 7a of stage 2; until then a token was busy only
  for the firings the concurrent driver had airborne, which the crew
  counts per net id, and only in that driver). Every arc but an inhibitor
  arc minds it when the question is whether a transition can launch: a
  take arc passes it over as if it were not in its place, through the
  pairing of bound arcs, shared places and the launch alike; a read arc
  passes it over, and a survey arc leaves it out of its list, so that a
  net a reader holds never has a landing to take; a reset arc
  (`takes_every`) takes every token of its place, as it is drawn, so it
  waits until none is busy, holding the place meanwhile in the concurrent
  driver (below). For whether a transition is enabled a busy token is in
  its place, as a token being read is, and an inhibitor arc counts it: a
  transition that fits only busy tokens is enabled, cannot launch, and
  a named `fire` refuses it with `CarrierBusy`, naming the net and the firing in
  it. The cost is a walk of the carried nets for a firing in flight
  (`Net::has_in_flight_deep`) per candidate token, on a place that holds
  nets and nowhere else (`Busy::for_arc`), and only for a launch's
  question. The rule keeps a way good and keeps a net with a firing in
  flight out of a transition function's hands and a reader's.
- **A waiting transition holds the nets of its tokens still**, for every
  input arc that needs its token free, a take, a reset, a read or a
  survey. A firable transition
  that waits for tokens whose nets have a firing in flight holds the nets
  of every token its oldest binding would take or read (`Net::holding`):
  the driver launches nothing new inside them, at any depth, until the
  transition has had its turn. What is in flight lands, the tokens come
  free, and the transition is offered to the net's ordinary choice, its
  selector, priorities and tie-break. A net sets what it holds at the end of each of its own sweeps
  (`deep::Holds`, kept on the call's crew from pass to pass): a transition
  that was offered in that sweep, chosen or not, holds nothing, and
  neither does one that is no longer enabled otherwise (its guard false,
  another input taken, switched off), so its hold lapses there and the
  nets go on. A subnet's port, reached through its window, is held in the
  subnet, whose round steps the nets there. Only those nets are held: the
  net's other transitions, readers, guards and takes of that very place
  among them, its other places and the nets inside them go on as before,
  and a pass in which a hold kept nets from their round is never the one
  that calls the net quiescent.
- **Why the hold.** The firings that make a token busy run on the crew,
  which land without the waiting transition, so the wait ends once they
  have landed, unless a token is made busy again before the net's own
  sweep looks. Without the hold that was what happened to a reset arc on a
  take-turns or an outer-first place whose nets never come to rest by
  themselves, two or more of them or one with two firings in flight at
  once: one net landed and launched again while another was in flight, a
  token of the place was busy at every sweep, and the transition waited
  for as long as they ran, where the sequential driver fires it between
  their steps. With the hold no token of its place becomes busy again
  before its turn. An inner-first place needs none: the net's own sweep
  comes only once every net there is at rest.
- **What the hold leaves to the program.** A wait can still last for good
  if a transition function in flight waits, by some means of the program's
  own, for the waiting transition or for a launch the hold keeps back. A
  selector that declines the transition when it is offered ends the hold
  as surely as one that chooses it: the nets go on, and the next time the
  transition waits they are held again. Under a selector that never
  chooses it, those nets come to rest at each of its waits and go on after
  each offer, slower but never stopped for good, and the pause is the
  selector's doing. A net that leaves the tree while it holds a place sets
  nothing again; what it held is dropped once such entries pile up
  (`Holds::prune`).
- **Encapsulated nets.** The firings of an inner net are its own moves (§6.9):
  the pass and the landing reach the nets inside directly, as a deep step
  does, not through `nested_scope` or `subnet_scope`, so no shield and no
  transition function's mark stands in their way.
- **Failures and limits.** `stop_after_n_firings` and
  `error_after_n_firings` count every launch at every level, checked before
  each; the fuse blames the transition the net chose. A failure inside
  carries its way as its path and ids, and the first stops the run. A
  choice an inner net cannot make stops it too, its path naming the net. Whatever ends the loop,
  an error or a panic of the net's own code at any depth, everything in
  flight lands first (`Crew::land_all`). A panic inside a member's round,
  or inside a deep step's member turn, goes on only once what that net had
  logged is lifted into the net around it, at every level; a member's
  events are lifted before its token is indexed again, so a key function
  that panics loses none of them. Until then such events stayed in the
  inner net's log.
- **Waiting.** A round's passes launch until one launches nothing, and
  its land phase lands what has come home (the module docs of `drivers`
  hold the rounds).
- **A token moved under a firing in flight.** Only `each_round` of
  `run_indefinitely` could move one, since no arc chooses a busy token. A
  completion whose way no longer leads to its net is landed in the net
  found by its id anywhere in the tree (`Net::find_way`); a net no longer
  in the tree has gone with its token, and the completion with it.
- **Evidence.** `tests/deep_concurrent.rs`: sibling nets, subnets and nets
  three levels down whose transition functions wait for each other to
  start, under each rule, on a deadline rather than a sleep; the thread
  limit holding across levels; the busy rule for each arc, readers and guards
  included, reset arcs with and without a least waiting for every token of
  their place, one with no least on busy tokens alone among them; the
  hold, on take-turns and outer-first places of two nets that never rest
  or of one with two firings in flight, under each mode, on a clock and
  through a subnet's port, each ending with the reset arc taking the whole
  place, where before the hold each concurrent run went on to its firing
  limit; a reset arc whose guard is false holding nothing, a hold lapsing
  when the guard turns false or another transition takes the reset arc's
  other input, two reset arcs holding their own places while a third
  place's net goes on, the held place read and taken from meanwhile, a
  selector that declines the reset arc three times and one that never
  chooses it, and the limits and failures while a place is held; each
  rule's order beside the sequential driver's and no member starved, a
  take-turns subnet and the net around it sharing a port included; a
  confluent net three levels deep with ports, ending with the sequential
  driver's marking and firings under thread limits 1, 2, 3, 8 and the
  default, and sixty times more; a failure, a choice and a panic inside, each landing
  what is in flight; the limits; and a carried net, taken and passed on,
  run on the pool of the run around it. The protocol runner does its own
  stepping, and its shared transcripts replay unchanged.
- **Considered and not done.** Letting the net around inner-first nets
  launch once their launches were handed over (the proposal's second
  reading): the outer net would fire with the inside not at rest, which is
  what inner first rules out. Letting a reset arc take the
  tokens that are not busy and leave the others, as first built: it took
  part of its place, which is not what it draws, and one with no least on
  busy tokens alone fired and took nothing. Holding, of a transition with
  two such places, only the one whose tokens are busy: the nets of the
  other could launch meanwhile and keep it waiting in turn. Keeping a hold
  past an offer the selector declined, until the transition fires: a
  selector that never chooses it would stop those nets for good. Limiting
  a ring member's turn
  to one launch, as a deep step's turn is one firing: every net would then
  wait for every other's landings, which is what the change is for
  avoiding; where two members take from one port the cursor makes them
  alternate. A lock per inner net or per token: a launch takes its tokens
  at once on the driver's thread, which is the whole of the conflict
  resolution, as at the top. A switch back to the old inline stepping: not
  built; `ConcurrentWith { threads: MIN }` keeps the transition functions
  from overlapping but not the old order, and `Sequential` keeps a fixed
  one. The reusable `WorkerPool` (proposal 3.1, second piece) is still not
  built.

## 14. Crate layout

Cargo workspace, edition 2024, MSRV = current stable minus two (must be
≥ 1.78 for `#[diagnostic::on_unimplemented]`).

| crate | contents | deps |
|---|---|---|
| `petritype` | builder, `Net`, events, checks, `drivers` | `thiserror`; feature `serde` adds `serde`, `serde_json` |
| `petritype-derive` | `#[derive(Routed)]` on enums (variants) and structs (leaf); `#[derive(Inputs)]` and `#[derive(Outputs)]` on structs (slice 23, §4.4) | `syn` 2, `quote`, `proc-macro2`; re-exported by `petritype` unconditionally as `petritype::Routed`, `petritype::Inputs` and `petritype::Outputs` |
| `petritype-dot` | Graphviz DOT text of a net and its marking (**done, slice 12**) | `petritype` only |
| `petritype-layout` | the layered layout: ranks, orders, groups open in frames or closed as one box each (§6.8), ghosted hubs, and subnet places as one box each holding its ports' circles (§6.7), in its own `Point` and `Bounds` (moved out of `petritype-bevy` 2026-10-19, so a renderer that is not Bevy can share it) | `petritype` only |
| `petritype-activity` | the activity model behind the viewer's thumbnail: a pulse and an ember per place and transition, decaying on wall time or on firings, with flow, failure and a base glow from the token count; `ActivitySettings`; the `Grid` of cells from a whole-net layout; the `Thumbnail`'s colour per cell and its SVG (2026-10-19; since then a record of activity over time and an event log, each with a player) | `petritype`, `petritype-layout`; feature `serde` adds `serde`, `serde_json` |
| `petritype-bevy` | `NetRes`, mirror systems, token entities, in-flight highlighting, task-pool driver | pins one Bevy version |
| `petritype-tokio` | only if a need appears | |
| `petritype-runner` | turns a user's binary into a net process speaking the shared protocol (**done, slice 14**, §19.3) | `petritype` with `serde`, `serde_json`, `rustix` on Unix |

Examples (each also an integration test), mirroring the Python acceptance set:
quickstart, parcel distribution,
match-up tokens (two reset arcs + guard + positional), web scrape (routed
enums), execution modes (sequential vs concurrent).
Parcel distribution keeps its net in `examples/parcel_distribution/net.rs`,
the conformance net `parcel-distribution`, which the runner's example
includes too, and so needs `serde`. Beyond the ports, each needing `serde`; the first three items keep their
nets in files of their own, which the runner's example includes as
conformance nets of the protocol:

- **transit** (slice 15, §6.6), the nets-as-tokens proposal's example,
  which runs its journey on its own (`examples/transit.rs`,
  `examples/transit/net.rs`); its vehicles save their cabins as JSON.
- **wildlife** (slice 18, §8.3), the token-keys proposal's example
  (`examples/wildlife.rs` for the proposal's questions and their answers
  as tests, `examples/wildlife/net.rs`); its species are JSON and its
  `season` is a wire parameter. Every transition but `Settle` has a
  filter, and a plain run ends after nineteen firings.
- **shop** and **traffic light** (slice 22, §4.4), the arcs-on-empty-places
  proposal's examples (`examples/shop.rs`, `examples/shop/net.rs`,
  `examples/traffic_light.rs`, `examples/traffic_light/net.rs`): orders
  priced with every promotion running, read by a survey and wired by name
  (§4.4), and cars waiting at a light that cycles red, green and amber, all
  going through a reset arc when it turns green. Their places are
  serializable for the wire's `inject`; the nets depend on `petritype` and
  `serde` alone.
- **levels** (2026-11-21, §6.7), the subnet places example: a world whose
  `Level 1` and `Level 2` are subnet places built from one template, heroes
  entering each by its `Lobby` port and leaving by its `Exit Hall` port,
  saved part of the way and loaded again. Since stage 2 its net,
  `examples/levels/net.rs`, is the conformance net `levels` too.

**Done, slice 12.**

- `petritype-dot` renders through a `DotSource` trait implemented for `Net`
  and `Snapshot` (a render thread can own a snapshot), takes `&` only, and
  is a pure function of source and `Style { rankdir, show_tokens,
  max_tokens, highlight, graph_name }`. Node ids are `p<i>` / `t<i>`; names
  live in labels, escaped. The styling mirrors the Python renderer (ovals
  deepskyblue, boxes lightgreen, gold for in flight, magenta outline for the
  last firing via `Highlight::from_event(&Event)`) with three additions: switched-off
  transitions grey and dashed, `*` on a reset arc, red for a `Failed`
  event. Since
  0.4.0 the places of a net declared exposed are dashed, a port and a group's
  frame dotted, in both renderers (§6.9). A
  highlighted arc that takes nothing keeps its shape and only changes colour. A subnet
  place is one `Mrecord` box, its ports cells of it (§6.7).
- The examples live in `petritype/examples/` as cargo examples with
  `test = true`, so `cargo test` runs their assertions and `cargo run
  --example` shows them; they draw their nets with `petritype-dot`, which
  makes it a path-only dev-dependency of `petritype`, a cycle cargo
  permits and strips at publish. Where the Python was perpetual or random
  (parcel distribution) the port is finite and deterministic. Order assertions rely on the default selector's
  declaration-order tie-break.

Names: the crate is `petritype`, the repository `petritype-rs` (decided
2026-09-20). Same-name packages across PyPI and crates.io are the norm, an
`-rs` suffix is discouraged on crates.io and would land in every import path,
and the repository name already tells the two projects apart. `petritype`,
`petritype-derive` and `petritype-dot` were all free on crates.io on
2026-09-20.

## 15. Bevy adapter sketch

**Decided 2026-09-20.** `petritype-bevy` is a separate repository
(`../petritype-bevy`, github.com/olenive/petritype-bevy), not a workspace
member: Bevy compiles in minutes and releases every few months, and the
core must not pay for either. It pins the released Bevy (0.19.1; 0.20 when
final) and depends on `petritype` by path until `petritype` is published,
then by version. First cut is layers (a) and (b) below (the resource, a
per-frame stepping system, and the event mirror) with a plain grid
layout, split as a headless `MirrorPlugin` (testable under
`MinimalPlugins`) and a `RenderPlugin`. Layout, hover and the inspector
follow once the demo moves. **2026-10-02:** the demo moved: the layered
layout, hover tooltips, the Step / Repeat Step / Activate run modes, the
theme and Reset landed in the same repository. **2026-10-02:** mouse pan
and zoom and a read-only inspector panel landed too; a menu of options
registered by the net's author is deferred. **2026-10-03:** the remote
net source (a net process watched over the protocol, §19.4) was designed
in the viewer's repository and its first slice landed: every system
reads the net through a `NetReader` over whichever source is present,
`NetRes` being the in-process one. **2026-10-04:** slices 2 to 4 landed:
`RemoteNet` mirrors a net process over the protocol, is driven from the
same controls, and `RemoteNet::spawn` starts either runner; the `remote`
example shows the conformance net under Python or under this
workspace's `parcel_runner`, and its process tests run against both.
The
first run on screen, the same day, found one glitch, fixed as slice 4a: a
token is hidden while its tween waits, so a one-piece firing's output no
longer shows at the transition before its input has arrived.
**2026-10-05:** slice 5 landed, the last transport: `HttpTransport`
behind the `http` feature reaches a net already loaded on a
petritype-server worker, requests as the server's routes and
notifications as server-sent events, with no `describe` or `load`. The
relay does not keep the pipe's order between an answer and the
notifications its request caused, so the transport holds a state-changing
answer until the stream reaches its version, and the mirror ignores a
version it already holds instead of calling it a gap (protocol §9).

**2026-10-09:** nested nets (phase 4 of nets as tokens, R9): a token that holds nets is
badged with the tokens inside (from `nets[].count`, kept from `nested`; locally from
`Net::nested` and `Event::Nested`), and `RemoteNet::descend` shows its first inner net in the
same window, read by `nested_id` so the view stays attached as the token moves, with
`Enter`/`Backspace`, a breadcrumb, and a return up when the inner net is gone; one level,
remote only, not over HTTP (the server relays no `nested_id`); 190 tests with `http`. **2026-10-09:** token keys (phase 4, R4): keys and arc
filters on the wire and in the mirror, a `TokenFilter` that composes with
`ViewFilter` (hidden tokens keep their entities, marked `FilteredOut`;
counts read `matching / count`; a banner clears), a filter bar with
toggles and tabs (`K`), `distinct` asked only when the mirror knows fewer
tokens than the net holds, arcs with a filter dashed; the `set_filter` projection
deferred (bevy DESIGN §3.6); 213 tests with `http`. **2026-10-10:** inner views (bevy DESIGN §3.5): one
`RemoteNet` follows the outer net and any number of inner nets by `nested_id`,
shown in place (`Enter`, double-click), in a side panel (`P`), in windows of
their own and as a peek (`get_state {nested_id, token_limit: 0}`), with outer
firings that touch an inner net named and flashed inside; none over HTTP; the
viewer attributes a firing's inner effects to it (the example runner then
told a step's firing as one `fired`, after them); 232 tests with `http`.

- `NetRes(Net)` newtype `Resource` (orphan rule; the newtype lives in the
  adapter).
- Startup: `net.places()`, `net.transitions()`, `net.arcs()` → spawn view
  entities, lay out; `net.record_events(true)`. Re-run when
  `topology_counter` changes.
- Each frame: `net.step()` or `net.catch_up()`, which land what has
  returned and never wait for a transition function, then
  `drain_events()`:
  - `Launched` → restyle the transition entity, despawn or animate the
    tokens it took; `Landed` → spawn token entities for `produced`;
    `HashMap<TokenId, Entity>`.
  - `Mutated` → refresh the cached label via `net.label()`.
  - `Switched` → restyle the transition entity.
- Hover/click → `net.token::<T>()` or `net.json()` for a detail panel.
- Edits from an inspector → `net.apply(Command)` → `Mutated` → view refresh.
  The view never writes to the net except through commands.
- Controls and token styles are on the net (2026-10-16, §18): a legend lists
  `net.controls()` and sends `net.press(name, value)`; a token's fill is
  `net.style(place, token)`, a place's fill rule `PlaceInfo::style`.

## 16. Rust features used, and why

| problem | feature |
|---|---|
| heterogeneous typed places in one net | `Arc<dyn Any + Send + Sync>` storage + `TypeId`; typed handle `PlaceRef<T>` with `PhantomData<fn() -> T>` |
| per-type helpers without trait objects on tokens | monomorphised generic fns coerced to `fn` pointers, stored in `PlaceMeta` |
| transition functions of any arity in one list | trait over tuples, `macro_rules!` impls for arity 0..=16 (as Bevy `IntoSystem`, axum handlers, which stop there too) |
| `Lent<T>`, `&T` and `Vec<&T>` parameters lent by take, read and survey arcs | generic associated type `type Arg<'a>` on `ArcSealed` |
| readable mismatch errors | `#[diagnostic::on_unimplemented]` |
| a transition function may return plain or `Result` | trait `IntoOutcome<Outputs, Marker>` over the return type; marker tags (`Positional`, `Failing<M>`, later `Routed` and `Named`) keep the impls from overlapping, as Bevy's `IntoSystem<Marker>` |
| a return position, or a named output field, may hold one / maybe one / many | trait `IntoTokens<T>` for `T`, `Option<T>`, `Vec<T>`; `Accepts<V>` for `PlaceRef<T>` over it, for a field (slice 23) |
| routing by payload type without runtime reflection | trait `RoutedOutput` (`describe` lists `TypeId`s, `emit` pushes into a `RouteSink`); `#[derive(Routed)]` proc macro names `petritype::routing`, so that module is public; table resolved from types at `transition()`, problems reported at `build()`. Cost of marker-based form selection: a return type that fits neither form is blamed on `IntoOutcome`, whose notes therefore describe both forms |
| one input position wiring several arcs | `ArcSealed::describe` appends to a `Vec<InputSpec>` and `extract` takes from `ErasedCursor`, an `IterMut` over the erased inputs whose items borrow the inputs rather than the cursor; everything after the builder sees the flat list (slice 23) |
| a function's inputs and outputs wired by field name, its structs free of places and arcs | `#[derive(Inputs)]` / `#[derive(Outputs)]` generate a struct of arcs with one type parameter per field, bounded by `Reads<V>` / `Accepts<V>`, the bound spanned at the field so that a wrong arc is reported against it (slice 23) |
| a borrowed field (`&'a T`, `Lent<'a, T>`) filled for one call | `Reads<&T>` and `Reads<Lent<'_, T>>` for any lifetime, and the hidden `Extract<'a, V>` asked for `for<'a>`, which ties the field's lifetime to the cursor's; stable, no `unsafe` (slice 23) |
| derived impls of sealed engine traits from another crate | a hidden public module, `petritype::wiring`, re-exporting `ArcSealed` and `PlaceTupleSealed`: the seal's one opening, as `petritype::routing` is public for `Routed`. Concrete impls rather than blankets over a hidden trait, which would have rustc blame that trait for every non-arc in an input tuple (slice 23) |
| a named return beside the positional and routed ones | marker `Named`; the routed impl asks `Outputs: TupleOfPlaces` (sealed, tuples only), so a type deriving both `Routed` and `Outputs` is never ambiguous (slice 23) |
| a transition function in flight without borrowing the net | `Arc<dyn Fn>` in the slot, a share with the firing, an `in_flight` mark beside it |
| transition functions on other threads | `Send + 'static` bounds; a firing's shares always `Send` (a share of each token taken or read); a thread started at launch, or a driver's worker |
| no aliasing between tokens | ownership and moves; `Clone` explicit; `Arc` for sharing; `Arc::make_mut` for copy-on-write |
| forbid unsafe sharing | `Send + Sync` bounds reject `Rc`, `RefCell`, `Cell` |
| single writer | `&mut Net` |
| forward-compatible enums | `#[non_exhaustive]` on `Event` and errors |
| errors | `thiserror` |
| surviving user panics | `std::panic::catch_unwind` + `AssertUnwindSafe` |
| finding the nets inside a token whose type the net has forgotten | trait `Nested`; `T::nets` / `T::nets_mut` monomorphised into `PlaceMeta` as `fn` pointers, as `debug` and `clone` are (slice 15) |
| an event inside an event inside an event | `Box<Event>` in `Event::Nested`: one level per box, depth unbounded |
| a key's kind that cannot be written wrong | one typed function per key, `Fn(&T) -> K` with `K` a sealed `KeyType` whose kind is a constant, an `Option` of one a key that may be absent; any other type refused with its own note (2026-12-02) |
| a key with a fraction in a hashed, ordered index | `Eq`, `Hash` and `Ord` on `KeyValue` written by hand, `-0.0` as `0.0`, through `f64::total_cmp` (2026-12-02) |
| an arc declared in one expression, named once | `new(place)`, chainable methods by value (`filter`, `at_least`, `count`, `reaching`), and `named(name)` last, which wraps the arc in a `NamedArc`: only a `NamedArc` is an input of a tuple (`InputArc`), and only an arc without a name fills a field of a wiring (`Reads`), so both mistakes are compile errors (2026-12-02) |
| a per-place closure in a vtable that must stay `Clone` | `Arc<dyn Fn(&dyn Any) -> Option<KeyValue> + Send + Sync>` per key beside the `fn` pointers (slice 18) |
| a query that costs what it finds, in place then token order | an index of `HashMap<KeyValue, BTreeSet<(PlaceId, TokenId)>>` per key name, kept by the net (slice 18) |
| an arc that chooses its token by keys, without extracting any | the same index: a `range` over one place of the rarest equality's sets, membership in the others' (slice 19) |
| a filter on an arc without losing `Copy` on `ArcKind` | the filter beside the kind (`TransitionInfo::filters`, a parallel slice), and on `ArcInfo`, which is not `Copy` (slice 19) |
| FIFO places | `VecDeque` |

## 17. Open questions

- Borrowed transition function parameters: **resolved, slice 2.** The GAT
  route works under the arity macro and the `for<'a> Fn` bound; no
  fallback.
- Identity preservation for pass-through transition functions: **answered
  by `pass_on`** (round 5b, §7).
- `Broadcast(value)` sugar: deferred.
- Stamped net id in `PlaceRef`: **done, slice 2** (§4.1).
- Observability of an inner net used as a transition (§6.6): how a visualiser
  reaches inside. Deferred until the Bevy adapter needs it; **answered
  2026-10-09, slice 15**, by moving the inner net from a transition
  function into a token. The net lifts every inner event into its own log
  as `Event::Nested`, with the place and token id of the moment and the
  inner net's stable `NetId`; a visualiser reads an inner net with
  `net.nested(place, token)` and follows one by `nested_id` across moves.
  Paths on the runner protocol and a "descend" view in the Bevy adapter
  are phases 3 and 4 of the proposal.
- Stranded in-flight transitions: **done 2026-12-06**, a dropped firing is
  a failed firing, ended at the net's next call that launches, lands,
  waits or cancels (§7), and
  a launch that panics takes none of its tokens. A program holds only a
  `Firing`, whose firing lands whether it is kept or not, so none is
  stranded (§6.2).
- Interop follow-ups (§19), deferred until a user asks, except the first,
  **done 2026-10-03**: explicit `PlaceId`/`TransitionId`/`TokenId`
  constructors for a remote mirror (§4.1), instead of going through their
  `serde` form; parameter lists for
  `describe` derived from a schema crate rather than written by hand;
  running a net process's firings with `Mode::Concurrent` (`start`
  launches one firing at a time in v1); a non-Unix answer to the stdout
  guard.

## 18. Implementation plan

The plan was a list of slices, each with its tests, and every slice is
built. Each line names the sections that describe what it built and, where
it has them, the files in `petritype/tests/` that hold its tests, which are
named by the mechanic they test; the numbers stay because this document
cites them.

1. Places and tokens: ids, `NetBuilder`, the read API, the token writes and
   their events (§4.1, §4.2, §8). Tests: `places_and_tokens.rs`.
2. Arcs, transition functions over tuples and `transition()` (§4.4, §16).
   Tests: `declaring_transitions.rs`, with compile-fail cases in
   `petritype/tests/ui/`.
3. Enabled transitions, the selector, `step()`, guards, priority, switch on and
   switch off (§6.1). Tests: `firing.rs`.
4. Outputs routed by type, `#[derive(Routed)]` (§4.5). Tests:
   `routed_outputs.rs`.
5. The placement function (§4.5). Tests: `placement_functions.rs`.
6. One firing launched, run and landed in separate calls, and `MutateArc`,
   gone since 2026-12-05 (§6.2, §7). Tests: `launch_and_land.rs`.
7. Failure (§7). Tests: `failed_firings.rs`.
8. Build-time checks (§12). Tests: `arcs_and_opt_in_checks.rs`.
9. Drivers (§13). Tests: `drivers.rs`.
10. `Command` and `apply`, and the `serde` feature (§9). Tests:
    `commands.rs`.
11. `snapshot()` and parameters (§8.2, §10). Tests:
    `parameters_and_snapshots.rs`.
12. `petritype-dot` (§14), and the Python examples ported as integration
    tests.
13. petritype-bevy, in its own repository (§15): a first cut on 2026-09-20,
    and its remote source, HTTP behind the `http` feature included, by
    2026-10-05.
14. Interop (§19), 2026-10-03: the owned `Topology`, `Serialize` on events
    and arcs, and the `petritype-runner` crate, held to the shared
    transcripts (§19.3.10). Tests: `topology.rs`.
15. Nets as tokens, phase 1 (§6.6), 2026-10-09. Tests: `nets_as_tokens.rs`.
16. Nets as tokens, phase 2, saving and duplicating (§6.6, §9), 2026-10-09.
    Tests: `saving_and_duplicating.rs`.
17. Nets as tokens, phase 3, inner nets on the wire (§19.3.11, PROTOCOL.md
    §12), 2026-10-09. Tests: `nets_as_tokens.rs`,
    `parameters_and_snapshots.rs` and `topology.rs`.
18. Token keys, phase 1, keys and queries (§8.3), 2026-10-09. Tests:
    `keys_and_queries.rs`.
19. Token keys, phase 2, arcs with a filter (§8.3), 2026-10-09. Tests:
    `filters_on_arcs.rs`.
20. Token keys, phase 3, keys on the wire (§19.3.12, PROTOCOL.md §13),
    2026-10-09. Tests: `keys_and_queries.rs`.
21. Engine policies and the protocol's wording gaps (§6.1, §6.6, §13,
    §19.3.13), 2026-10-12: decisions A and B, shared with the Python track.
    Tests: `taking_turns.rs`. Its deep policy, and slice 15's passive mark,
    gave way on 2026-11-21 to the stepping rule per place (§6.6,
    `tests/stepping.rs`).
22. Arcs on empty places (§4.4, §6.1, §12, §19.3.14), 2026-10-14; the
    viewer drew them in petritype-bevy. Tests: `reset_and_survey_arcs.rs`.
23. Wiring by name (§4.4, §4.5, §5, §16), 2026-10-15. Tests: `wiring.rs`.

Three changes have no slice number, and their reasons are recorded here.

**2026-10-10: the `transit` example runs its own journey.** Stepped in the
Bevy viewer with nothing switched off, the city of slices 15 to 17 boarded
its three passengers at `Depot` and alighted them again, for ever, and no
cabin fired once. `step_deep` fired the outer net first and an inner net
only when the outer had nothing; the default tie-break took the first
declared of `Board Depot` and `Alight Depot`, and the two kept each other
enabled. The acceptance script had hidden it by holding `Alight`, `Depart`
and `Arrive` back and firing them by hand. An example shows a net that runs
its process correctly on its own, not a net and a script that makes it
work, so a vehicle's state became what the Petri net idiom makes it, where
tokens are in its cabin: one token per door in `Doors Open` or
`Doors Closed` (§6.6). A first cut the same day kept the phase as a word in
one token of one place, which the viewer drew as one token with
`Close Doors` a loop on it, showing nothing of the phase; as two places the
phase is where the tokens are, each change of phase is an arrow, and more
doors are more tokens. `Arrive` opens the doors in its own transition
function, because a cabin that opened its own doors would leave `Depart`
enabled until the cabin's turn came. Alighted passengers go to `Arrived`
rather than back to a platform, where they would board again. §19.3.11 has
what the transcript and the runner gained.

**2026-10-16: the shop surveys, the traffic light resets** (§4.4). Decided
by Oleg: the shop of slice 22 mixed two mechanics, and emptying the
promotions read badly, so the shop keeps its survey alone and a new
example, the traffic light, shows the reset arc. Its light is one place, `Light`, whose one
token is the colour, since three places (`Red`, `Green`, `Amber`, a token
standing in one) and four transitions would make a junction of several
lights unreadable; and it has two transitions, as Oleg expected: `Change`
for the light and `Go` for the cars.

**2026-10-16: net-declared controls and token styles.** Decided with Oleg:
a net declares, as data, the buttons it wants and how its tokens look; a
viewer renders that with widgets it already has and never names a net; and
a press runs code written beside the net, in the net's language, so its
every effect is an ordinary event. Since 2026-12-13 that code is a
function that reads the net and gives one `Command` or none, which the
net applies whole or refuses whole by the refusal's own code, as Python
does: a press can no longer leave half its writes behind. The core's
half is the `control` and `style` modules, the wire's PROTOCOL.md §5.1 and
§6.6.

- The net carries its controls, the one point where Rust differs from
  Python's control map kept off the net: the `Net` is what both a runner's
  factory and the viewer's `NetRes` hand over.
- `Net::press` checks the value against the control's kind, an option not
  listed and a number outside a slider's bounds included, so a runner only
  decodes JSON.
- A token's fill comes from its place's style (`Net::style`, written
  `#rrggbb`), and the runner sends it as the token's `fill`: in token
  entries, in `added` and in a `produced` entry.
- A style is a fill for now. A glyph and an image join it later, which is
  why `Style` is `#[non_exhaustive]`.

## 19. Interop: one protocol, two runtimes, two viewers

**Decided 2026-10-03.** A net can run on the Python library or on this
crate, behind the same server, and be watched in the Svelte frontend
(petrivelte) or in the Bevy visualiser. A net is written in one language,
its transition functions are code, so "mix and match" means choosing the
runtime per net and the viewer per session; a net never moves between
languages. What makes it work is one protocol, specified once in the
Python repository: [`../petritype/PROTOCOL.md`](../petritype/PROTOCOL.md)
(<https://github.com/olenive/petritype/blob/main/PROTOCOL.md>). A net
process speaks it as newline-delimited JSON on stdin and stdout; the
server relays the same shapes over HTTP and server-sent events. This
section is the Rust side only and does not restate the shapes.

The decisions that shape it, all of 2026-10-03:

- **The protocol lives in the Python library**, as its optional
  `petritype.runner` module, because any viewer can then host a Python net
  by spawning it, with no server. This crate conforms to that spec; the
  shared transcripts (`PROTOCOL.md` §11) are its acceptance tests.
- **Layout belongs to the viewer.** The protocol carries topology and
  optional position hints. No runner computes coordinates, so nothing here
  grows a layout; `petritype-dot` is unaffected and stays a rendering of
  its own.
- **Rust nets reach petritype-server as a built Linux binary**: the server's
  build pipeline gains a cargo step and the worker spawns the artifact. No
  Rust toolchain on the worker. Details in
  the server's own docs, which are not yet public.
- **Python adopts this crate's model of identity**: monotonic token ids that
  are never reused, and the tokens taken and produced per firing. The
  protocol's `launched`, `landed`, `failed`, `added`, `removed`, `mutated`
  and `switched` are `Event`'s variants with names in place of ids.

### 19.1 Mapping onto §8 and §9

| protocol | Rust |
|---|---|
| `topology.places` | `net.places()`: `name`, `type_name`, and `serializable` (new field, §19.2) |
| `topology.transitions[].detail` | `TransitionInfo::params`, as type names |
| `topology.arcs` | `net.arcs()`, each with its `name`; an output arc by its name and ends alone |
| an input arc's `does`, `count`, `at_least` (§5.1) | `ArcKind`'s `does` and `count` by `translate::input_arc`: `"take"`, `"read"` or `"inhibit"`, `Count::All { at_least }` as `"all"` with `at_least`, 0 included (2026-12-02); a reader keeps a word it does not know as `protocol::Does::Other` |
| an arc's `filter` (§5.1, §13.5) | `ArcInfo::Input::filter` (slice 19), written by `translate::filter_to_wire` |
| a transition's `guard` (§5.1, §13.5) | `TransitionInfo::guard`, written by `protocol::Guard::of` (2026-12-03) |
| `topology.places[].nested`, `stepping` (§5.1, §12.2, §12.3) | `TopologyPlace::nested`, written only when true; `TopologyPlace::stepping` as `protocol::Stepping`, written for every place that holds nets, the default included (protocol version 2, §19.3.16; version 1 had `passive`, written when the rule was `Stepping::Passive`) |
| `path`, `nested_id` (§12.1) | a path is a list of steps (`protocol::PathStep`, since protocol version 2), read by `protocol::parse_path` and resolved one step at a time through `net.nested(place, token)`; a nested id is the inner net's `NetId` printed with its `Display`, read back as a `u64` in that spelling alone (since 0.4.0; compared as text until then) and found by walking every nested place at every depth; mutable reach (`inject`) through `nested_scope` at each level (§19.3.15) |
| a token's `nets` (§12.2) | `net.nested(place, token)`: each net's name, `id()`, its path (the path of the net the token is in and one step more), `template()`, and the sum of its own places' counts, ports included and the places it has for its subnets' ports not (`translate::own_count`, §19.3.17) |
| a subnet place, its `ports`, `subnet` and `port` (§5.1, §12.7) | `TopologyPlace::subnet`; its `type_name` is `net.subnet(place)?.template()`, or `""`; its `ports` are the subnet's own places with `TopologyPlace::port`; the places the net has for them (`TopologyPlace::port_of`, its windows) are not listed, and an arc on one names `place` and `port`; `port: true` only in a subnet's own topology (§19.3.17) |
| `topology.groups`, a place's, subnet place's and transition's `group` (§5.1) | `Topology::groups`, `TopologyPlace::group` and `TopologyTransition::group` of the net read, each written only when set; a port in a subnet place's `ports` carries none (§6.8, §19.3.18) |
| a port named by the pair (§7.1, §8, §12.7, §13.2) | `protocol::PlaceName`, from a window's `port_of` |
| a subnet place's entry `{subnet, ports}` (§12.7) | `net.subnet(place)`: its id, path, template and own count, and each port read in the subnet, under the subnet's projection |
| `subnet_marking_versions`, `outer_marking_version` (§12.7) | the runner's, from the places a core event took, put or put back, or a token event's place (§19.3.17) |
| `nested` notification (§12.4) | `Event::Nested` and `Event::Subnet`, unwrapped to the event the innermost net logged: one wrapper with the full path, the inner notification built with that net's names and version |
| inner `marking_version` (§12.3) | the runner's counter per inner net, one per state notification of that net; the outer one does not move |
| an unnamed `fire` or a running net, inside (§12.3) | `Net::fire_choice_with`, the inner firing within the call: two `nested` lines, around `launched` and around `landed` or `failed`, the entries its launch left told after its `launched` |
| `topology.places[].keys`, a token's `keys` (§13.1) | `TopologyPlace::keys` as `{name, kind}`, the kinds by the words `string`, `whole`, `boolean`, `real` (2026-12-02), written only when non-empty; `Net::keys`, read when the line is written (slice 20, §19.3.12) |
| a firing's tokens (§7.1) | each an object: `launched.tokens` `protocol::FiringToken` `{arc, place, port?, id, does}`, `landed.produced` `protocol::Produced` `{arc, place, port?, id, label, fill?, keys?}` (`fill` from `Net::style`, `keys` where the place declares them), `failed.put_back` `protocol::PutBack` `{arc, place, port?, id}`; the arc by its name; `reserved.tokens` as `launched.tokens`; a log entry's `consumed` and `produced` `protocol::LogToken`, shaped as `put_back`, its `outcome` `protocol::LogOutcome`, `landed` or `failed` |
| `firing` on `reserved`, `launched`, `landed`, `failed`, `function_returned`, an answer and a log entry | the event's `FiringId`, a number |
| a request's `filter`, `places`, `prefix` (§13.2) | `translate::query`: the filter read by `protocol::Filter::parse`, the standard functions only, the place names resolved to the named net's ids, and the `Query` asked `Net::check_query` |
| `query`, `distinct` (§13.3) | `Net::query_ids` (slice 20), rendering only the matches written; `Net::distinct_values` |
| `set_filter`, `matching`, `hidden` (§13.4) | a `Projection` per net, the runner's (§19.3.12): `Net::query_ids` for reads, `Net::matches` for each token an event names, a set of what was shown for the tokens that are gone |
| `transitions[name]` | `is_switched_on`, `Net::standing` (the priority, the enabling degree, waiting for a free token, firable, what outranks it), `firings_in_flight`, `firings_reserved`, `transition_counts`; `waiting_for_thread` from the library's count of the threads in use, `Net::threads_in_use` |
| `marking` | `tokens(place)` ids; the wire `label` is `debug(place, token)` cut by the runner at the protocol's 1000 characters, whatever the net's own `label_limit` |
| token id `"17"` | `TokenId` printed with its `Display` (the bare number) |
| `progress.counts`, a transition's `counts` (§5.2, §5.4) | `Net::counts()` and `Net::transition_counts(t)` of the net read, per net |
| `progress.last_landed`, `last_progress_at` | kept by the runner from the net's own `Landed` events, under its own transition names; a failure moves neither, a reset clears both |
| `marking_version` | the runner's own counter, one per state notification. Not `state_counter`, which starts at 0 again when `reset` rebuilds the net |
| `generation` | the runner's counter of loads and resets; a rebuilt `Net` numbers its tokens from the start again, which is why the protocol has generations at all |
| state notifications | `Event` variants, ids resolved to names through the read API, produced tokens labelled with `label()`; `ParamChanged { name }` under that name |
| `enabled` notification | the runner compares each transition's entry, and the threads in use, after each batch of events |
| `fire`, `step`, `launch`, `start`, a press that fires or launches | `Net::fire_with`, `fire_choice_with`, `step_with`, `launch_with`, `press_with`, judged against `load`'s `threads`; a run takes one unnamed `fire` per turn; a transition function's return lands by `catch_up`, woken by `Net::wake_on_return` |
| `inject {place, token}` | `apply_json` of `JsonCommand::Extend` with one token; the new id is read off the `Added` event. Needs a `serializable` place, else `not_serializable`. Into an inner net through `nested_scope` at each level, answered with that net's version, `path` and `nested_id` (slice 21) |
| `switch_on`, `switch_off` | `net.switch_on(t)`, `net.switch_off(t)` (`Switched`) |
| `set_param {param, value}` | `JsonCommand::SetParam`; a `transition` is `invalid_params`, as a name the net has no parameter under is; `unsupported` for one not given with `serializable_param` |
| `get_token {id}` | `net.json()` gives `kind: "json"`; otherwise, or for a token with no JSON form (a NaN or an infinity in it), `debug()` gives `kind: "text"`, untruncated |
| `reset` | rebuild from the same factory, parameters and threads, the firing count carried on with `Net::continue_firing_ids`; a `load` starts at 1. Both first cancel what is in flight (`Net::cancel_in_flight`) and hand the old net to `Net::continue_abandoned` |

The runner owns the `Net` on one thread and is its only writer, which is
§9's single-writer rule unchanged. A transition function holds no borrow
of the net (§6.2), so every request is answered from the live net while
transition functions run, without `snapshot()`. The runner uses the
library's public interface alone.

### 19.2 Additive work in the core

All landed 2026-10-03, the core part of slice 14. All behind the existing
`serde` feature except the first two:

- `PlaceInfo::serializable: bool`. `PlaceInfo` is `#[non_exhaustive]`, so
  adding a field breaks nothing. Always present, `false` without `serde`.
- `Net::debug` and `Snapshot::debug`, the `Debug` rendering before
  `label_limit` is applied. Done 2026-10-03. Without it a non-serializable
  token's "full value" on the wire would have been the net's 100-character
  label.
- An owned `Topology` (`net.topology()`, and the same on `Snapshot`): places,
  transitions and arcs as owned values, `Serialize` with `serde`. A render
  thread or a runner can then hold the shape of the net without a borrow.
  As built: `Topology { places: Vec<TopologyPlace>, transitions:
  Vec<TopologyTransition>, arcs: Vec<ArcInfo>, topology_counter }`, shape
  only (no counts, no switches), each entry carrying its id although index
  and id agree, and no `NetId` because that is process-local. One
  crate-private constructor builds it from the read API, and `Snapshot`
  gained `arcs()` so both sides derive arcs through the same helper.
- `Serialize` (not `Deserialize`) on `Event`, `ArcInfo` and `ArcKind`, in
  their id form, for logs and tests. Shapes: `ArcKind` writes its fields,
  `"does":"take","count":1` (§4.4); `ArcInfo` is tagged under `"arc"`,
  with the kind's fields beside its own; `Event` is tagged under `"event"`
  with variant names in snake_case (`"param_changed"`).
- Slice 19: `Serialize` on `Filter`, in the protocol's shape (§13.2). An
  arc's filter is written on its
  `ArcInfo` and in `TopologyTransition::filters`, each only where there is
  one.

The protocol's own shapes, keyed by names with string token ids, live in
`petritype-runner`, not in the core: the core's types must not be frozen by
a wire format they do not own. `Snapshot` stays unserialisable; tokens are
`dyn Any` and have JSON only on `serializable` places.

### 19.3 The `petritype-runner` crate

**Designed and built 2026-10-03**; as-built notes in §19.3.10, nested nets in §19.3.11, keys in §19.3.12, the protocol's wording gaps and the engine policies in §19.3.13, protocol version 2 in §19.3.15 and §19.3.16, subnet places in §19.3.17, groups in §19.3.18, four more shared transcripts and `--net` in §19.3.19. A library crate in this
workspace plus an example binary. A net's transition functions are the
user's code, so the binary is always the user's own: it lists its nets and
hands over to the crate. Dependencies: `petritype` with `serde`, `serde`,
`serde_json`, and `rustix` (Unix only, for the stdout guard). No async
runtime: the protocol is one line in, some lines out, and a transition
function runs on a thread of its own.

The example binary (`examples/parcel_runner.rs`, its nets in
`parcel_runner/nets.rs`) carries the conformance nets of PROTOCOL.md §11,
and only those. A conformance net that is one of the core's examples is
not copied: `nets.rs` includes the core's file with `#[path]` and registers
its build function as the entry's factory, as for `parcel-distribution`
(`petritype/examples/parcel_distribution/net.rs`,
`build_parcel_distribution`), `transit` (`petritype/examples/transit/net.rs`,
`build_city`) and `wildlife` (`petritype/examples/wildlife/net.rs`,
`build_wildlife`).

#### 19.3.1 What the user writes

```rust
use petritype_runner::{Hosting, LoadError, NetEntry, ParamSpec, Params};

fn main() -> std::process::ExitCode {
    petritype_runner::main([
        NetEntry::new("parcel-distribution", parcel::build)
            .description("Sort and dispatch parcels")
            .param(ParamSpec::new("trucks", "u32").default(2)),
        NetEntry::new("feed-watcher", feeds::build).hosting(Hosting::Continuous),
    ])
}

// A factory takes the load parameters as JSON and returns a built net.
// `Params` is `serde_json::Map<String, serde_json::Value>`.
fn build(params: &Params) -> Result<petritype::Net, LoadError>;
```

- `main` takes any `IntoIterator<Item = NetEntry>`. Factories are stored
  boxed (`Box<dyn Fn(&Params) -> Result<Net, LoadError> + Send + Sync>`),
  so `NetEntry::new` and `NetEntry::typed` take `impl Fn` and a plain `fn`
  works.
- `LoadError::{InvalidParams(String), Build(BuildError), Other(String)}`
  maps to `invalid_params`, `load_failed`, `load_failed`. A factory that
  panics is `load_failed` with the panic message (`catch_unwind`, as
  transition functions already get in slice 7).
- `NetEntry::typed::<P: DeserializeOwned>(name, fn(P) -> Result<Net, LoadError>)`
  decodes the parameters first and reports a bad one as `invalid_params`.
- **For phase 3 of nets as tokens** (2026-10-09): the core's `Templates`
  (§6.6, slice 16) stores factories of this shape, `Fn(&Params) ->
  Result<Net, E>` with the error boxed, and `petritype::Params` is the same
  `serde_json::Map<String, serde_json::Value>` as the runner's, so a
  `NetEntry` factory can be registered as a template as it is (`LoadError`
  being an error that converts into a boxed one) and a template's net loaded
  as an entry.
- **Registry: a plain function table**, passed to `main`. Chosen over a
  `register!` macro collecting entries at link time (`inventory`-style):
  no extra dependency, no linker behaviour to explain, and the list of nets
  is visible where the binary starts.
- `Hosting::{Manual, Continuous, Batch, Cron(&'static str)}` becomes
  `describe`'s `mode` (`"manual"`, `"24/7"`, `"batch"`, `"cron"`) and
  `schedule`, the same hints Python's `@petri_net` declares. `Manual` is the
  default.
- `main` handles `--describe` (print the `describe` answer as one line, exit
  0), no arguments (serve stdin), and anything else (usage on stderr, exit
  2). `runtime` is `"rust"`, `runtime_version` the `petritype` crate
  version.

#### 19.3.2 Three layers, and only the outer one does I/O

1. **`protocol`**: the wire shapes as serde types, keyed by names with
   string token ids, and the closed set of error codes. Nothing here knows
   about a `Net`. This is where PROTOCOL.md's JSON lives in Rust, and it is
   deliberately not in the core (§19.2).
2. **`Owner`**: the state machine. It owns the registry and `Option<Loaded>`
   and exposes one method, `handle(&mut self, Input) -> Vec<Outgoing>`:

   ```rust
   enum Input    { Request(Request), Returned, Tick }
   enum Outgoing { Line(String), Exit }
   ```

   `Line` is a notification or a response, already serialised, in the order
   it must be written. The net starts a thread for each transition
   function that is not inline; the function given to
   `Owner::wake_on_return` is called when one returns, and the caller
   feeds `Returned`; `Owner::wake_in` says when the earliest real-time
   limit or net-time deadline of a firing in flight anywhere in the tree
   comes, for a `Tick`, and while a run goes the next thing due on the
   clock and its `until` too. A run that comes to rest on a clock that
   stands still advances it up to its `until`, telling each advance by
   `clock` and `enabled`, or stops waiting for the clock; on a
   clock that moves it waits for that `Tick`. `Owner` creates no threads,
   reads every instant from the loaded net's clock as it tells it and
   every real time from its source, so it is handed no time, and writes
   nothing, which is what makes every behaviour below testable by feeding
   inputs and reading lines, and what the transcript tests (§19.3.8)
   drive.
3. **`main`**: the stdout guard, a reader thread that parses stdin into
   `Input::Request` (a malformed line becomes an `invalid_params` error
   response carrying the line's `id` if one could be read, else `""`); a
   writer thread that owns the duplicated stdout and takes whole batches of
   lines, so nothing ever splits a request's notifications from its
   response; a heartbeat thread (§19.3.5); one `mpsc` channel that the
   reader and the transition functions' returns feed; and the loop, which
   waits for a message or `wake_in` and for nothing else, `handle`s it,
   hands the batch to the writer, and stops on `Exit` or end of file. It
   waits in the machine's time: a `ManualTime` moved by hand does not wake
   it, and nothing over the wire can make one.

#### 19.3.3 What `Loaded` holds besides the net

The core dropped these on purpose (§2); the runner keeps them:

| field | why |
|---|---|
| `topology: Topology` | the name tables, taken once per generation (§19.2); every id in an event is resolved through it |
| `generation`, `marking_version`, `running` | §4 of the protocol; `marking_version` continues across `load` and `reset` and never decreases, which is our reading of a spec that says both "sets a new value" and "does not move it" (flagged upstream) |
| `flights` | the loaded net's firings told launched and not yet ended, for the log, `duration_ms`, the heartbeat and the earliest limit |
| `threads` | the thread limit `load` stated; the threads in use are the library's count (§19.3.5) |
| `waits`, `ends`, `turn` | the `fire` and `step` requests whose answers wait, how each firing they name ended as its line told it, and the run's own firing |
| `deferred: VecDeque<Request>` | reads addressed into a net a firing in flight holds, served after that landing |
| `carried` | the abandoned functions taken on from the nets replaced, with their generation |
| `last_enabled`, `last_in_use` | the last entries and threads in use sent, compared after every batch |
| `log: VecDeque<LogEntry>` (1000) | `get_log`; each entry keeps, off the wire, the chain of nested ids it happened in (slice 17) |
| `inner: HashMap<NetId, Inner>` | slice 17: per inner net, its own `marking_version`, `Topology` and `Names`, progress, last enabled set, template and last path (§19.3.11) |
| `touched: Vec<NetId>` | slice 17: inner nets with events since their enabled set was last compared |
| `projection: Option<Projection>` | slice 20: the connection's filter for the outer net and what it has been shown (§19.3.12); an inner net's is in its `Inner` |
| `progress: {last_landed, last_progress_at}` | `progress`, the outer net's own; an inner net's is in its `Inner` (per net since protocol version 2, §19.3.15); the counts are the core's |
| `idle: bool` | one `idle` per idle spell |
| `factory`, `params` | `reset` rebuilds from them |

#### 19.3.4 Translating events

The owner asks the net it loads to keep its record: every connection hears
every event until stage 8's `subscribe`. After every core
call that can change the net, it drains the record and writes one
notification per event, in order, each stamped with the
`marking_version` it raised to, and then compares `net.enabled()` to the
last set sent. Only then does it write the response, which is the protocol's
"notifications before the response" rule.

| `Event` | notification |
|---|---|
| `Launched` | `launched {firing, transition, launched_at, tokens}`, the event's own time |
| `Landed` | `landed {firing, transition, produced, duration_ms}`, the time since its `launched` was told, or, for an inner firing an unnamed `fire` made, since its launch |
| `Failed` | `failed {firing, transition, kind, error, put_back}`, `kind` the `FailureKind` as serde writes it (`"transition_function"`, `"result"`, ...); the log gets a `"failed"` entry |
| `Added` / `Removed` / `Mutated` | `added` / `removed` / `mutated` (a caller's replace), or under the connection's filter `hidden`, or an `added` or a `removed` for a replace across it (§19.3.12) |
| `Switched` | `switched` |
| `ParamChanged` | `param_changed {param}`, the name the event carries |
| `Resynced` | `reloaded {reason: "resync"}` (slice 16's `import_marking`), which moves no version |
| `Nested` | `nested {path, nested_id, event}` around the inner net's own notification (slice 17, §19.3.11) |

A token entry on the wire is `{id, label}` (a firing's tokens have shapes
of their own, §19.1): the id is `TokenId`'s `Display`, the
label `debug()` cut at 1000 characters on a character boundary with `"..."`
(§19.1). Rust places are monomorphic, so `type_name` is never sent, and
`fill` was not either until 2026-10-16, when a place's style came to give
one (`Net::style`, written `#rrggbb`, §18). What a token has besides, since
slice 18, is keys (§8.3): named values its place derives from it, which the
protocol's §13 puts on a token entry as `keys: {name: value}` (from
`Net::keys`) and on a place as `keys` with their kinds (from
`TopologyPlace::keys`), and the runner writes them
since slice 20 (§19.3.12). A transition's `detail` is
`{params}`; `priority` is `priority_of` behind `catch_unwind`
and omitted if the closure panicked, returned NaN or an infinity.

#### 19.3.5 The firing cycle

PROTOCOL.md §6.3 is the contract; this is how the runner keeps it.

- `fire`, `step`, `launch` and a press that fires or launches call the
  library (`fire_with`, `fire_choice_with`, `step_with`, `launch_with`,
  `press_with`) with `Launch { threads, wait: false }`: the owner never
  waits for a transition function. A firing reserved is told `reserved`
  and answered apart; no answer waits for it. Each call's events are told,
  its landings first, then the answer, at once or, with `wait`, once each
  firing it launched has told its end. Any number of firings are in
  flight; every request is handled when it arrives, but for a read
  addressed into a net a firing holds.
- A transition function's return calls the net's wake, which feeds
  `Returned`; the owner then calls `catch_up` and tells what landed, the
  `enabled` after it, and the answers that waited. Whatever input comes
  next also lands what has returned first, so a wake the loop's full
  channel drops loses nothing. `wake_in` asks for a `Tick` at the earliest
  limit in the tree, when `catch_up` fails the firing out of time. Nothing
  polls.
- The threads in use on the wire, in `threads`, are the library's count,
  `Net::threads_in_use`, which changes only at a line: a call counts from
  its `launched` to its `landed`, `failed` or `try_failed`, an abandoned one
  to its `function_returned`. `waiting_for_thread` is judged against them.
- A running net takes one turn at a time, an unnamed `fire`, the next once
  its own firing has ended; a turn that ended within its call asks for a
  tick (`wants_tick`), which the loop holds back until no request waits,
  so a `stop` is heard first. It stops on the first failure told in its
  tree while it runs, a cancel excepted, whoever launched the firing, a
  request's included; on a refusal or a failed choice it meets; and when
  nothing could launch with nothing in flight (`idle` once per spell for
  `Continuous`). A request's refusal never stops it.
- A firing inside an inner net runs within the unnamed `fire` that made
  it, until stage 6: the owner answers nothing else while its transition
  function runs. `fire_choice_with`'s function takes, at that launch, the
  entries to tell after its `launched` and names the firing in the status
  cell.
- The heartbeat thread writes `heartbeat` every period from a status cell
  the owner sets after each input: of the loaded net's firings in flight,
  the one launched earliest, or an inner one while it runs and none of the
  loaded net's does; beside it, the firings reserved and in flight across
  the tree. Its `marking_version` is stamped by the writer, which alone
  knows which lines went out before it.

#### 19.3.6 Load, reset, shutdown

- `load {net, params, threads}`: the factory runs on the owner thread under
  `catch_unwind`, after `load_progress`; on success the old net is done
  with: what returned lands, what is in flight is cancelled
  (`cancel_in_flight`) and told, the answers that waited for it are
  written, and the new net takes on its abandoned functions
  (`continue_abandoned`) before `reloaded` and the answer. `reset` is the
  same with the same factory, parameters and threads, carrying the firing
  count on. A run in progress stops with no `execution_stopped`.
- `shutdown`: answer `{status: "ok"}`, then `Exit`; transition functions
  still running are abandoned with the process. End of file on stdin is
  `Exit` without a response.

#### 19.3.7 Error mapping

`CommandError` and `NetError` variants map onto the protocol's closed set:
unknown place or transition names and ids to `unknown_place`,
`unknown_transition`, `unknown_token`; a place without a JSON form to
`not_serializable`; a decode failure to `invalid_token`, a nested token
whose saved net the core refuses included (§12.5); a parameter name the net
does not know to `invalid_params` (`unsupported` until slice 17) and a
parameter not given with `serializable_param` to `unsupported`; an address that names no
live inner net to `unknown_net`; a request before `load` to `not_loaded`;
malformed params to `invalid_params`; anything else to `internal` with the
error's `Display` as the message. The mapping is one function with a test
per arm.

#### 19.3.8 Tests

- **Unit**: `Owner` driven directly. Each method has a test feeding a
  request and asserting the exact lines out, including the order of
  notifications before responses, the deferred `step`, the out-of-order
  reads, quiescence and `idle`, failure stopping a run, generation and
  version arithmetic, and the error mapping.
- **Transcripts**: `tests/protocol/*.json`, the format this crate defines
  and the Python repository will adopt (§11 of the protocol): `{net, params,
  exchanges: [{send: request, expect: [line, ...]}]}` where an expected line
  may use the masks `"<label>"`, `"<time>"`, `"<ms>"` and `"<id>"` in any
  string position. A harness runs the conformance nets through `Owner`
  (no process), feeding each `Launch` back synchronously, and compares
  every line as it is told, folding nothing. Both
  runtimes tell every firing as `launched` then `landed` or `failed`, so
  that a viewer watching a slow transition function sees its inputs taken
  while it runs; reads meanwhile show the taken inputs gone.
- **Process**: one test spawns the example binary, sends `describe`, `load`,
  `fire`, `shutdown` over real pipes, and checks that a `println!` in a
  transition function arrived on stderr, not stdout.

#### 19.3.9 Not in this slice

HTTP and server-sent events (the host relays); protocol version 0; token
fills (until 2026-10-16, when a place's style came to give them, §18) and
position hints (nothing in the core produces them); `get_state
{token_limit}` beyond the default 200 and `get_place_tokens` paging are in,
but no complete-snapshot cache, because reads are answered from the live net.

#### 19.3.10 As built, 2026-10-03

Where the implementation settled something the design left open, or chose
differently, with the reason:

- **A firing made within one call**, an inner one of a deep step, is told
  as `launched` then `landed` or `failed` like any other, its
  `duration_ms` the time the call took, measured by the owner round it.
- **`enabled` is compared after every batch**, a launch's included, so an
  `enabled` follows a `launched` that changed the set. For a firing made
  within one call, the sets are taken from the net as the inner launch
  left it (`Net::fire_choice_with`); what comes into
  a filter's view waits for the landing. One a control's command or the
  host program makes is not watched, and is compared once, after it. At
  `load` and `reset` the set is recorded silently; the `reloaded` already
  means "refetch".
- **Inline runs stay interruptible.** A running net whose next firing is
  inline fires one per `handle` and `Owner::wants_tick()` asks the loop for
  a `Tick`, which it hands over once nothing else waits, so a `stop` between
  firings is heard before the next one (§19.3.5).
- **Answered while a transition function runs**: the five reads and
  `stop`, plus `describe` and `shutdown`.
- **Heartbeat** carries `marking_version` and `running` like every
  notification, read from atomics the owner mirrors (`running` also before
  an inline transition function, §19.3.5); sent only while a net is
  loaded. Period from `PETRITYPE_RUNNER_HEARTBEAT_MS` when set, for tests.
- **Load parameters**: `ParamSpec` defaults are filled in before the
  factory runs; a missing required parameter is `invalid_params`.
- **`set_param`**: a value that does not decode is `invalid_params`; a
  parameter the net knows but did not register for the wire is
  `unsupported`.
- **`describe`** omits `schedule` and `description` when absent; the
  protocol's example was corrected to match the same day.
  `runtime_version` is the runner crate's own version; the core exports no
  version constant.
- **Future `Event` variants** the runner does not know become `reloaded
  {reason: "resync"}`. `load_progress` is sent for `load` only.
- **Token ids start at 0** in Rust and at 1 in Python. PROTOCOL.md §2 and
  §4 now say ids and version steps are the runtime's business and
  §11 has shared transcripts mask `<id>` and `<version>`. The wire label cap
  of 1000 characters includes the `...` marker (§5.3), which the runner
  honours.
- **Four transcripts** in `petritype-runner/tests/protocol/`: describe and
  load and state; steps with inject and `get_token`; switching on and off,
  a failing transition function, `set_param` and reset; a continuous net
  going idle and waking. (Gone in round 6c of stage 2: the folder now
  holds copies of all 24 shared transcripts and none of its own.)
- **Shared transcripts** (2026-10-03): the harness gained `<any>`,
  `{"<unordered>": [...]}` (with backtracking) and `<id:NAME>`, reads the
  shared set from `../petritype/tests/protocol/` or
  `PETRITYPE_PROTOCOL_TRANSCRIPTS` and skips with a message when neither is
  there, and replays it against the conformance net alone, the §11 rule
  settled when the first meeting of the two runtimes showed `describe` as
  the only difference. Everything else matched first time: `enabled`
  timing, `load_progress`, progress, log entries, `execution_stopped`,
  slots, `reloaded`, `get_token`. (`{"<unordered>": [...]}` went on
  2026-12-05, in stage 2: the transcripts record a topology's arcs in the
  order PROTOCOL.md §5.1 states.)
- The crate is `#![forbid(unsafe_code)]`; the fd swap is `rustix`'s
  `fcntl_dupfd_cloexec` and `dup2_stdout`. The non-Unix path compiles and
  is untested.

#### 19.3.11 Nested nets on the wire, 2026-10-09

Phase 3 of nets as tokens, slice 17: the proposal's R8, on PROTOCOL.md §12,
which the Python track wrote first and this runner conforms to. The shared
transcript `05_nested_nets.json`, over the conformance net `transit`,
replays here unchanged, both from the Python repository and from a verbatim
copy in `tests/protocol/`. It was recorded again on 2026-10-10 for the net
that runs its own journey (§6.6, §18), with nothing held back, and replays
unchanged too, after one runner fix: an injected token's inner nets get
their records at the inject (below). Recorded again the same day for the
doors as two places, `Doors Open` and `Doors Closed`, it replays with no
runner change.

- **Addressing** (§12.1). Every read and `inject` takes `path` or
  `nested_id`; both is `invalid_params`, neither the outer net. A path is
  walked level by level through `Net::nested`. Until protocol version 2
  (2026-11-21, §19.3.15) it was text: the entry's name, then per level the
  place, `#` and the token id, and the net's name in the token, joined with
  `/`; since then it is a list of steps, `[]` the outer net. A
  nested id is the inner net's `NetId` as its `Display` prints it, read
  back as a `u64` in that spelling alone (since 0.4.0), so `"07"` names no
  net, and found by walking every nested place, passive ones included, at
  every depth. No
  match is `unknown_net`, and the message names the step that failed (by
  its index from 0) or the id. `step`,
  `start`, `stop`, `reset`, `switch_on`, `switch_off` and `set_param` act on the
  outer net alone, and a `path` or `nested_id` on one is `invalid_params`
  (`step` too, as in the Python runner). An `inject` into an inner net goes
  through `nested_scope` at every level, so its `added` is lifted level by
  level as each scope closes.
- **A record per inner net** (`Loaded::inner`, by `NetId`; §12.3): its own
  `marking_version` (0 when first seen, one more per state notification of
  that net), its `Topology` and `Names` (taken once: an inner net's
  topology never changes), its progress, its last enabled set, its
  template and the path it was last seen at. Made at `load` and `reset` by
  walking the marking, at an `inject` for the nets inside the token it
  brings (since 2026-10-10, as the Python owner does: the transcript's
  injected shuttle announces the empty set its first firing leaves), or
  when a request names the net (in each case the enabled set is taken
  silently, as `load` takes the outer one), or when one of its events
  arrives first (its enabled set empty, so a non-empty one is announced).
  Dropped eagerly, at the first landing or inner firing after which its id
  no longer resolves: one walk of the nested places per landing, never
  while a firing holds a token, so a vehicle in transit keeps its record
  and its version. Since 2026-11-28 the walk that makes records for new
  nets and drops those of nets gone is one walk, and a step, a landing or
  an inject takes it only when its events, at some depth, put, took,
  added, removed or changed a token of a place that holds nets; a firing
  that moves plain tokens inside an inner net walks nothing. A press and
  the host program's changes walk every time, since their code can put a
  net in place of another through `nested_scope` and log nothing of it. An
  inner net whose enabled set is compared is looked for by the path its
  record last saw it at, and by a walk only when that path no longer leads
  to it. `load` and `reset` drop them all.
- **Versions are per net.** A `nested` line carries the outer
  `marking_version`, unchanged; the inner net's is inside its `event`.
  `nets[].count` is a hint read with the outer state.
- **The `nested` wrapper** (§12.4). `flush_events` unwraps an
  `Event::Nested` to the event the innermost net logged and writes one
  `nested {path, nested_id, event}` whatever the depth: the inner
  notification built as the outer net's would be, with that net's names,
  version and labels. The path is the places and tokens the event was
  lifted under, place names taken from the records of the nets above.
  Labels come from the inner net when it can be reached. When it cannot,
  its token being in a firing's hands or gone by the time the events are
  written, an inner `added`'s label is `""` (a `mutated`'s is left out).
  An inner `ParamChanged` carries its name. `Resynced` inside is `nested`
  around `reloaded {generation: 1, reason: "resync"}`; outside it is
  `reloaded {reason: "resync"}`, mapped explicitly now, as an unknown
  variant still is.
- **The wire tells a firing's inner effects before the firing's
  landing**, in the order the core logs them (rule 2 of §6.6): `Board`
  reads `launched`, `nested` `added`, `landed`, the path on the `nested`
  line being the station the vehicle is passed on to.
- **Inner firings are inline.** An unnamed `fire` takes the turns of
  §6.6 (`Net::fire_choice_with`); an inner firing is launched, run and
  landed within the call, the inner net logging `Launched` and `Landed`
  or `Failed`, and the wire says two `nested` lines, around `launched` and
  around `landed` or `failed`. The answer's entry for it carries `path`,
  `nested_id`, the firing's id in the inner net and its end; no entry
  means nothing could launch anywhere outside passive places. A running
  net does the same, one inner firing per `handle` with `wants_tick`
  asking for the next, so a stop or an `idle` comes only with nothing in
  flight in the tree, a passive place's net included, and says what the
  net waits for (`waiting`), `execution_stopped {reason:
  "no_enabled_transitions"}` meaning nothing does; an inner failure stops
  a run as an outer one does. Progress is per net
  (PROTOCOL.md §5.4): an inner net's counts its own firings.
- **Inner `enabled`** (§7.2, §12.4). After a batch, after the outer
  `enabled`, each inner net that had events since the last compare is
  compared with the last set sent for it,
  and `nested` around `enabled` goes out when it differs. It moves no
  version. As `05_nested_nets.json` has it: the cabin's `["Sit"]` after the
  first board, nothing at load.
- **Reads** (§12.2, §12.3). `topology.places[]` carry `nested` and
  `passive` when true (since protocol version 2 a place that holds nets
  carries `stepping` in place of `passive`, §19.3.16). Every token entry (`get_state`, `get_place_tokens`,
  `get_token`) carries `nets: [{name, nested_id, path, template?, count}]`
  when its token holds nets; `produced`, `added` and `mutated` carry none.
  An inner `get_state` is that net's state: `net` its name in its token,
  `generation` 1, its own version, topology, transitions, marking and
  progress, plus `path`, `nested_id` and `template`; `get_place_tokens` and
  `get_token` echo `path` and `nested_id`. `inject` into an inner net
  answers with that net's version and no address, as the shared transcript
  has it (until 2026-10-12: now with `path` and `nested_id` too,
  §19.3.13). While a firing is in flight, a read whose address does not
  resolve waits for the landing (the net may be inside the token it took)
  and is answered then, or `unknown_net`; every other inner net is read at
  once. Inner firings run inline on the owner thread, so nothing is read
  during one.
- **The log** (§8) is one ring. Every entry starts at its firing's
  `launched_at`, as its `Launched` gave it. An inner firing's entry, written
  when its `Landed` or `Failed` is flushed (`duration_ms` the time its
  transition function took when the runner ran it and 0 when the host
  program made the firing), carries `path` and `nested_id` and the inner
  net's place names and ids; `seq` is shared. Each entry keeps, off the
  wire, the chain of nested ids from the outer net down, and `get_log`
  with an address keeps the entries whose chain holds that net: its own
  and those of the nets inside it.
- **Errors.** `set_param` naming a parameter the net does not have is
  `invalid_params`, as `05_nested_nets.json` pins (it was `unsupported`):
  the runtime does set parameters, the request named one that is not there.
  `unsupported` stays for one not given with `serializable_param`. A nested
  token the core refuses on `inject` (an unknown template, a parameter the
  template does not declare, an unknown inner place or transition, an inner
  token that does not decode) comes back from the core as `InvalidToken`,
  so `invalid_token` (§12.5) with no new arm.
- **The harness** (`tests/transcripts.rs`) replays a transcript over a
  conformance net against that net alone, wherever the file is. It gained
  the `<path>` mask and captures substituted inside a longer string when
  sending (a text path's token, both gone with protocol version 2,
  §19.3.15), and folds of a firing's two pieces into one `fired`, gone on
  2026-12-06. Our transcript 01's `describe` lists `transit` too, since the
  example binary carries it, and 03 has `invalid_params` for the unknown
  parameter.
- **Deferred.** Inner firings on threads of their own; an id-preserving
  import. (Keys, queries and filters, deferred here, landed as slice 20,
  §19.3.12.)

#### 19.3.12 Keys, queries and the projection on the wire, 2026-10-09

Phase 3 of token keys, slice 20: the proposal's R3, on PROTOCOL.md §13,
which the Python track wrote first and this runner conforms to. The shared
transcript `06_keys_query_filter.json`, over the conformance net `wildlife`
(the core's example, included by path as `transit` is), replays here
unchanged, both from the Python repository and from a verbatim copy in
`tests/protocol/`; 01 to 05 still do.

- **Keys on the wire** (§13.1). `topology.places[].keys` comes from
  `TopologyPlace::keys`, written only when there are some. A token
  entry (in `get_state`, `get_place_tokens` and `query`) carries `keys`
  (`protocol::Keys`, an object in declaration order) from `Net::keys` when
  its place declares keys, and so do `added` and `mutated`, read when the
  line is written, as labels are, so a `mutated` has the keys after the
  change. `get_token`'s answer is not a token entry and has none, as the
  transcript has it. A `produced` entry, `protocol::Produced`, carries
  `keys` when its place declares them and `fill` when its place's style
  gives one (§18, §19.1).
- **Arcs with a filter** (§13.5) go out with their `filter` as declared,
  places mapped from ids to names, a parameter by its name, unevaluated.
- **A filter off the wire** (§13.2) is read by `protocol::Filter::parse`,
  as strictly as Python's: one object, `"function"` first, with the
  members its function has and no other. `translate::query` takes the
  standard functions only and resolves `places` and `prefix`, beside the
  filter, against the net the request names. A bad shape, or a filter a
  request cannot carry, is `invalid_params`, an unknown place
  `unknown_place` (`CoreError::Filter`, a test per arm).
- **Served from the index.** Every question of many tokens asks
  `Net::query_ids`, the core's one addition: `query`'s tokens as ids alone,
  from the key index, so a reader renders (label, keys, nets, JSON) only
  the tokens it writes. `query` counts all its matches and renders the first
  `token_limit` (200 by default, 1 to 1000); `get_state` under a filter
  groups the kept ids by place, for `matching` and the first `token_limit`
  of each; `get_place_tokens` pages its place's (asked of that place
  alone). `distinct` is `Net::distinct_values`, the index alone. Not from
  the index: one token's question as its event is read, which
  `Net::matches` answers by extracting that token's keys, and `get_token`'s.
- **`query` and `distinct` are reads.** Answered at once while a firing is
  in flight, from the live net (a taken token is absent, as from
  `get_state`), and held for the landing only when they name an inner net
  a firing may hold, like the other reads. `query` without `filter` uses
  the connection's filter for that net, or else keeps every token; with
  one, that one alone. `distinct` is over the net's tokens, not the
  projection: §13.3 says so, and Python does the same.
- **One projection per net.** `set_filter {filter?, path?, nested_id?}`
  gives the net it names a `Projection` (`projection.rs`): the core's
  `Query`, places by id, and the set of `(place, token)` the connection has
  been shown. The outer net's is in `Loaded`, an inner net's in its `Inner`
  record, so it goes with the record, and `load` and `reset` clear the
  outer one (in Python too: a new generation is a new net record). An inner
  net's events go through its own projection, never the outer net's.
  `set_filter` answers with the named net's version and announces nothing:
  the client changed its view and reads it afresh. It is not a read, so it
  waits for a firing in flight to land: a firing is told through one
  filter from its `launched` to its landing.
- **The `hidden` rule.** As the owner flushes the log, each token event
  goes through the net's projection (`token_line`, shared by the outer flush
  and the inner lift). An `added` is told when the filter keeps the token
  where it stands; a `removed` when the connection had been shown the
  token; a `mutated` by where it crosses: kept before and after,
  `mutated`; after only, `added`; before only, `removed`; neither,
  `hidden`. In place of every line it hides the connection gets `hidden
  {kind, place}`, a state notification, so the version moves exactly as it
  would unfiltered and a filtered client never sees a gap. A firing's lists
  name only what the connection is told: `launched.tokens` the tokens it
  had been shown, the taken ones kept aside by the projection;
  `failed.put_back` the taken ones of those, shown again;
  `landed.produced` the produced tokens the filter keeps. The line
  goes out with empty lists too, since it moves the version. The set of
  what was shown is the one thing a filter cannot answer by itself: a
  consumed or removed token is gone by the time its event is read.
- **Into or out of view without a token event.** After a batch's events and
  before its `enabled`s: when a parameter of a net changed and that net's
  filter names a parameter, every token the filter keeps now
  (from the index) is compared with what was shown, and the difference is
  told as `removed`s and then `added`s, each in id order, the Python
  runner's `_sync_visible`; after inner events, only the tokens they were
  lifted through are compared, since a key may read the nets a token holds
  (§8.3). Python compares after every batch; here only where something can
  have moved without an event, so a filtered firing costs the tokens it
  names. These lines are state notifications of their net and move its
  version, as in Python: the one place a filtered connection's version runs
  ahead of the version an unfiltered one would have read.
- **The outer progress** counted the runner's inner firings (§19.3.11),
  for parity with the Python runner, until protocol version 2 made
  progress per net in both (§19.3.15).
- **`set_param` keeps the parameter's JSON type**, as it always has: the
  value goes through the parameter's strict decoder (§6.4), so a string for
  a number, a float for an integer or a number for a string is
  `invalid_params` and moves nothing. Now tested as such.
- **What the harness needed.** The `wildlife` registry.
- **Read in PROTOCOL.md, where it is silent or loose** (for its next
  revision): a `failed`'s list is projected like its `launched`'s here,
  so a hidden token's id is never told, where §13.4 then named only
  `launched`, `landed` and `fired` and the Python runner listed every
  token taken; the `added`s and `removed`s a parameter change brings move the
  version, which §13.4's "the versions a filtered connection sees are the
  net's" does not quite say; an empty `one_of` is `invalid_params`,
  as in Python, where §13.2 says nothing; and `query {filter: null}` reads
  as no filter here (Python answers `invalid_params`). (2026-10-12: the phase's
  decisions for PROTOCOL.md's next revision settle the first and the
  fourth as this runner had them, A6 and A5; §19.3.13.)

#### 19.3.13 The protocol's wording gaps and the engine policies, 2026-10-12

Slice 21: the runner's half of the phase's decisions, A (eight wording gaps
in PROTOCOL.md, which the Python track writes into its next revision, cited
here by the sections they amend) and B (the engine policies, §6.1 and
§6.6), in the same words as the Python runner.

- **A2, `inject` into an inner net answers with its address** (§12.3,
  §12.5): `{status, id, marking_version, path, nested_id}`, the version the
  inner net's, as every result about an inner net carries `path` and
  `nested_id`. The path is the one the address resolved to, whichever of
  the two the request gave.
- **A3, `step` is outer-only** (§12.3): it was already refused with
  `invalid_params`, as `switch_on`, `switch_off`, `set_param`, `start`, `stop`
  and `reset` are (§19.3.11); a test now sends it a `path` as well as a
  `nested_id`.
- **A4, an undeclared `set_param` name is `invalid_params`** (§6.4): so
  since slice 17, and tested.
- **A5, `null` for an optional request field counts as absence** (§2,
  §13.3), except `inject.token` and `set_param.value`, which are values
  and may be `null`: one helper, `optional`, reads every optional field (`path`,
  `nested_id`, `filter`, `token_limit`, `offset`, `limit`, `after`,
  `places`, and `load`'s `net` and `params`), so `query {filter: null}` is
  `query {}`, the connection's filter if it set one, and `step {path:
  null}` is a `step`, where the outer-only check used to see the key and
  refuse it. A required field is read directly: `inject`'s `token: null`
  is a token for a place whose type takes it, and `set_param`'s `value:
  null` a value, which `transit`'s `destination` takes. A request's
  `params: null` is `{}` in `Owner` as it already was off the wire. Tests
  for `query`, `get_state` and the rest.
- **A6, a `failed`'s list is projected like its `launched`'s** (§13.4: a
  firing's lists hold only matching tokens, and a `failed` puts back the
  taken ones its `launched` listed): so since slice 20, and tested
  (§19.3.12).
- **A7, when an inner net's baseline enabled set is taken** (§7.2,
  §12.3: at `load` for seeded inner nets, at the `inject` that carried the
  token, at the landing of the outer firing that produced the token, and
  `reset` and `load` retake them): at `load`, `reset` and an `inject` it
  already was; at the landing of the outer firing that produced its token
  it was not. A net a transition function built arrived through its lifted
  events, its record made with an empty set, and its first `enabled`
  announced the baseline. `land`, and the report of an inner firing, now
  call `Loaded::know_new` before the flush (since 2026-11-28 only when the
  flush's events touch a place that holds nets), so the set is taken
  there, silently; the test's `hatchery` has a transition function build a
  truck and its bin. No transcript has such a firing.
- **A8, a parameter value decodes by its declared type** (§6.4):
  `set_param` goes through the parameter's own decoder, from
  `serializable_param` (§19.3.12), so `transit`'s `Destination(Option<Location>)` takes a
  station or `null` in either order and refuses a number; a test sends
  both orders.
- **The policies are honoured** (B1, B2). An unnamed `fire` and a running
  net take the library's deep step (`Net::fire_choice_with`): the outer
  net's turn is launched there and lands later, a turn inside is an inner
  firing made inline. The choice is the net's own, so a round-robin net
  alternates over the wire too. A reset rebuilds the net, so its cursors
  start afresh, as a load does. PROTOCOL.md §12.3's words are quoted in
  §6.6: the policy is the runtime's own, and nothing on the wire changes.
  Tests: `rivals` (round
  robin) and `carousel` (an always-live `Spin` and a worker, the policy a
  load parameter) stepped and run under each policy, and a reset.
- **`transit` takes `destination` as a load parameter.** A8's consequence
  on the Python side, pinned by the shared transcript: the Python factory took
  `destination: str | None = None` as a keyword for A8, so its `describe`
  lists it, and `05_nested_nets.json`, recorded again for A2 (its inject of
  `Hal` into the bus's cabin answers with the address now), pins
  `describe` in full (§11). The example binary's `transit` entry declares
  `destination` (`Option<Location>`, default `null`), a typed entry whose
  factory builds the city with it as the net parameter's value
  (`build_city_with`), so a number is `invalid_params` at `load` as at
  `set_param`.
- **Transcripts.** The re-recorded `05_nested_nets.json` replays here
  unchanged, and replaces the verbatim copy in `tests/protocol/`; our own 01
  lists `transit`'s new parameter; 02 to 04 and 06 are untouched, and every
  one replays. Against the sibling checkout's shared set the old 05 fails
  on exactly those two lines (`describe` and the inner inject) until the
  Python track's re-recorded file lands there; the set with the new 05
  (`PETRITYPE_PROTOCOL_TRANSCRIPTS`) replays in full.

#### 19.3.14 Arcs on empty places on the wire, 2026-10-14

Slice 22, the runner's half of the arcs-on-empty-places proposal (its R6;
§4.4 has the engine's half): a reset arc with no least, which takes every
token of its place, zero or more, and a copied survey, which reads every
token, zero or more (both `"count": "all"` with `"at_least": 0` on the wire
since 2026-12-02, §19.3.25). Neither holds its transition back on an empty
place. `launched.tokens` lists what a reset arc took, none from an empty
place, in the order taken, and each token a survey read, as `read`.
- **`enabled`** (PROTOCOL.md §5.2, amended the same day: "every input
  place non-empty (but one read through a `drain` or `survey` arc, §5.1)")
  is `Net::enabled` as it always was, so the runner's `enabled`
  notifications and `transitions[].enabled` follow the new rule with no
  change of their own: an inject into `Promotions` alone announces nothing,
  and one into `Orders` makes `Price Order` enabled whatever `Promotions`
  holds.
- **The conformance net `shop`** (PROTOCOL.md §11): the example binary
  includes `petritype/examples/shop/net.rs` as it includes transit's and
  wildlife's, under the description the Python factory gives it ("Price
  orders with whatever promotions are running, and end them at the
  close"), manual hosting, no load parameters and no net parameters.
  `nets::shop_registry` carries it alone, for the transcripts over it.
- **Transcripts.** The Python track recorded `07_shop.json`
  (the proposal's §2 script over the wire: `describe`, `load`, `get_state`
  with the two kinds in the topology, the script's injects and steps, a
  step with nothing enabled, a final `get_state`, and a `get_token` of
  each of the six output tokens, which is what pins the §6 values, labels
  being masked); its copy in `tests/protocol/` is byte for byte the shared
  file and replays with no runner change beyond the two kinds and the
  entry. Our own `01` lists `shop` in
  `describe`, which lists everything the example carries; 02 to 06 are
  untouched. A test drives a net of a take, a survey and a reset arc through
  `Owner` (`reset_and_survey_arcs_go_out_as_they_are_declared`).
- **2026-10-16.** The shop was split in two (§18): `shop` keeps the survey,
  under the description "Price orders with whatever promotions are
  running", and the reset arc went to a new conformance net, `traffic-light`
  ("Cars wait at a light that cycles red, green and amber, and all go when
  it turns green"), which the example binary includes from
  `petritype/examples/traffic_light/net.rs` and `nets::traffic_light_registry`
  carries alone. `07_shop.json` was recorded again over the
  reduced shop and `08_traffic_light.json` is new; their copies here are
  byte for byte the shared files, and our own `01` lists both nets.
  `08_traffic_light.json` was recorded again the same day, for the light
  as one place and then for its two transitions (§18); its copy here is
  again the shared file each time, and it replays with no runner change.
- **2026-12-05** (round 6c of stage 2). `shop` became the priced shop,
  the same in both runtimes and hosted 24/7 (§4.4), and `07` was recorded
  anew for it.

#### 19.3.15 Protocol version 2: structured addresses, 2026-11-21

The runner's half of step 2 of the subnet places change
(`dev-docs/subnet-place-spec.md` §2.1, §4), on PROTOCOL.md version 2, which
the Python track wrote, built and recorded first.

- **The version.** `protocol::PROTOCOL_VERSION` is 2, in `describe` and in
  every `get_state`. A reader of version 2 does not read version 1 (§10).
- **A path is a list of steps** (§12.1): `protocol::PathStep::Token {
  place, token, net }` for a net carried by a token, written `{"place",
  "token", "net"}`, and `PathStep::Subnet { place }` for a subnet, written
  `{"place"}`; `[]` is the loaded net. It is the type of every `path` the
  runner writes: a token's `nets[]`, the results about an inner net
  (`get_state`, `get_place_tokens`, `get_token`, `inject`, `step`), the
  `nested` notification and the log entries.
- **Reading a request's path** is two questions, in this order.
  `protocol::parse_path` reads the shape: a list, each step an object with
  a string `place` and both or neither of `token` and `net`, each a
  string, a `null` being a value of the wrong type and any other key
  ignored. A wrong shape is `invalid_params`, its message naming the step
  by its index from 0, before anything is resolved. Then `resolve_path`
  takes one step at a time (`descend_step`): the place by its name
  (`Net::place_named`, so never the place a net has for a port), whose
  tokens must carry nets; the token by its id in its one canonical form
  (`translate::token_id`, so `"01"` names no token); the net by its name
  in the token. A step that names nothing is `unknown_net`, its message
  starting `step N of the path:` as the Python runner's does. A step of the
  subnet form takes a level into the subnet of a subnet place (§19.3.17);
  until then it was read and answered `unknown_net`.
- **Nothing is spelt as text.** `translate::level`, which joined a level
  with `/` and `#`, and the `resolve_path` that split one, are gone;
  `translate::step` builds a step from the names taken whole, so a place
  named `#Bay/1` or a net named `#a/b` is addressed as any other. The walk
  keeps its path as a stack of steps. Nothing in the runner checked names
  for `/` or `#`: the rule that such names cannot be spelt was the text
  form's, and went with it. A message that shows a path writes it as JSON.
- **Progress is per net** (§5.4). `ProgressKept::inside` and its
  `fired_inside` are gone: the outer net's counts are its own, under its
  own transitions' names, and an
  inner firing is counted in its own net's progress alone, whether a
  `step`, a run or the program behind a hosted net made it.
- **Subnet places came to the wire later the same day** (§19.3.17). Until
  then `load` and `reset` refused a net that held a subnet place, or whose
  tokens held a net that did, as `unsupported`, and the walk skipped the
  places a net has for ports, as it still does.
- **The harness** follows §11: the `<path>` mask is gone, and a capture is
  substituted whole, a token id in a step of a path included, never inside
  a longer string.
- **Transcripts.** The shared `05` to `08` are copied verbatim from the
  Python track's recording for version 2 (each pins `protocol_version` 2,
  and `05` spells its paths as lists of steps) and replay with nothing
  more than the above. Of our own, `01` and `04` pin `protocol_version` 2
  in place of 1, and `02` and `03`, which carry no version, are unchanged.

#### 19.3.16 The stepping rule on the wire, 2026-11-21

The runner's half of step 3 of the subnet places change
(`dev-docs/subnet-place-spec.md` §2.3), on PROTOCOL.md §5.1 and §12.3 as the
Python track rewrote them. The rule per place is the core's (§6.6), and
the runner already stepped by it through the core's deep step; only the
wire changes.

- **`stepping` in the topology** (§5.1). `protocol::Place` has `stepping:
  Option<protocol::Stepping>`, the four protocol names, `inner_first`,
  `take_turns`, `outer_first` and `passive`, in place of `passive: bool`.
  `translate::topology` writes `TopologyPlace::stepping`, which the core
  gives exactly for a place that holds nets, so every nested place carries
  its rule, the default included, and a plain place carries none. A rule
  the runner does not know would go out as none. Nothing on the wire sets a
  rule.
- **While a firing of a net is in flight** the nets of its outer-first
  places wait (§12.3). The core's deep step does that already, and the
  runner never takes a deep step while a firing of its own is airborne.
- **`transit`** states outer first on its places of vehicles (§6.6), so its
  topology now shows `stepping: "outer_first"` on them, and the shared
  `05_nested_nets.json`, recorded again with those fields, replays.
- **The conformance net `stepping-rules`** (§11): the outer places `Late`
  (outer first), `Ring` (take turns), `Early` (inner first) and `Shelf`
  (passive), each holding one net, then `Inbox` and `Outbox` with `Forward`
  between them; the team at `Early` is the second level, its `Helpers`
  taking turns with it. Each token of a place of nets is a bare `Net`, so a
  step of a path to one names its net `""`. The nets are built from two
  templates, `Worker` (its `jobs` read from its parameters) and `Team`, and
  every place of nets is serializable, so a token's `nets[]` names its
  template. The net is written in the example's `nets.rs`, since the core
  has no example of it, and
  `nets::stepping_rules_registry` carries it alone for the transcript over
  it. It is hosted `manual`, with no parameters.
- **Transcripts.** `10_stepping_rules.json` is new and `05_nested_nets.json`
  is replaced, both verbatim from the Python track; `06` to `08` did not
  change. Both replay with no runner change beyond the field and the net.
  Our own `01` lists `stepping-rules` in `describe`, which lists everything
  the example carries; none of our own showed `passive`.

#### 19.3.17 Subnet places on the wire, 2026-11-21

The runner's half of step 7 of the subnet places change
(`dev-docs/subnet-place-spec.md` §2.2, §4), on PROTOCOL.md §12.7 and its
mentions elsewhere, which the Python track wrote, built and recorded first.
The core's subnet places are §6.7; the runner serves them with no addition
to the core.

- **A subnet is one more inner net.** A level of a path is
  `Level::Token { place, token, index }` or `Level::Subnet { place }`: the
  walk visits a subnet place's subnet at its place's position (and never
  the places a net has for ports, its windows, whose tokens are reached in
  the subnet), `descend` reads it with `Net::subnet`, `descend_mut` reaches
  it through `Net::subnet_scope`, and `Lifted` unwraps `Event::Subnet` as it
  unwraps `Event::Nested`. So a subnet has an `Inner` record like a token's
  net: made by the walk at `load` and `reset`, its enabled baseline taken
  silently, and never pruned while its net lives, with its own version,
  topology, progress, projection and log entries (their chain holds its
  nested id). Its name, what its `get_state` calls it, is its subnet
  place's. Each record also keeps `around`, the net that holds its subnet
  place (`Around::Loaded`, or `Around::Inner` by nested id), which never
  changes, and each net, the loaded one in `Loaded`, keeps its subnet places
  as `Seat`s: the place, the subnet's nested id, and each window with the
  port's own id in the subnet. A subnet built without a template is served
  as any other.
- **Addresses** (§12.1). `descend_step` takes `{place}` to the subnet of a
  subnet place; `place X is not a subnet place` and `place X is a subnet
  place, whose step names the place alone` are its refusals, as the Python
  runner's, under `unknown_net`.
- **Topology** (§5.1, §12.7). `translate::topology` is given the net and
  whether it is a subnet. Windows are not listed. A subnet place is
  `{name, type_name, subnet: true, ports, stepping}`: its `type_name` the
  subnet's template or `""`, its `ports` the subnet's own places marked
  `port`, as the subnet's own topology has them (a nested port with its
  `stepping`), and no `serializable`, so `protocol::Place::serializable` is
  an `Option`. An arc on a window names the subnet place and the port
  (`protocol::TopologyArc::port`). `port: true` is written in a subnet's own
  topology alone: a net loaded alone, or carried by a token, has no net
  around it, whatever its definition marks.
- **References** (§7.1, §8, §12.7, §13.2). `translate::Names` knows each
  window's subnet place, so a window is named by the pair: `port` beside
  `place` in `added`, `removed`, `mutated`, `hidden`, each token of a
  firing's lists, a page of tokens and a query's match, and
  `protocol::PlaceName` (`"Door"` or `{"place", "port"}`) in the log's
  pairs and a filter's and a `distinct`'s `places`, read strictly by
  `PlaceName::parse`.
- **State** (§12.7). A subnet place's entry is `PlaceEntry::Subnet`,
  `{subnet: {nested_id, path, template?, count}, ports}`, each port read in
  the subnet, so that the paths of its tokens' nets go through it, under the
  subnet's projection. `count` is `translate::own_count`: the net's own
  places, its ports included, its windows and subnet places not. A token's
  `nets[].count` is that count too, which before it counted a window's
  tokens a second time.
- **Requests.** `resolve_place` reads `place` and `port` with §12.7's
  errors: a subnet place without `port` is `invalid_params`, a `port` its
  subnet place lacks or beside a place that is no subnet place
  `unknown_place`, and a `port` that is not a string `invalid_params`.
  `inject` by the pair decodes the token as the subnet's port does
  (`Command::from_json` on the subnet) and puts it into the window, so the
  net around tells it, under the subnet's id; addressed to the subnet it is
  an inject like any other. `get_token` searches the net's own places only,
  a port's tokens carrying the subnet's ids, and reads an id in its one
  canonical form (it took `"01"` and `"+1"`, where the Python runner and a
  path step do not). `query` and `distinct` cover the windows at their
  subnet place's position (the core's queries read through a window), and
  `query` without a `filter` takes each window's tokens by its subnet's
  projection and the net's own places by the net's.
- **One place, two views: the projections** (§12.7, §13.4). A net's own
  projection is kept to its own places (`projection::own_places`), and a
  `projection::Lens`, taken out of the records for one event and put back,
  routes each token an event names to the projection that covers its place:
  the net's own, or for a window its subnet's, under the port's own id. A
  lens's `landed` clears every projection it holds, since one firing happens
  at a time across the tree.
- **Versions** (§4, §12.7). `changed_places` reads what a core event took,
  put, or put back after a failure, or a token event's place; a token
  read changes nothing. `Loaded::cross`
  then raises, once each, the version of each subnet one of whose windows
  changed, and, when the net is a subnet and one of its own ports changed,
  the version of the net around it, the loaded net's being the owner's own
  counter; `Notification::across` writes them as `subnet_marking_versions`
  and `outer_marking_version`. A `nested` wrapper carries the loaded net's
  version after the event. The quiet path of a hosted net crosses alike, so
  quiet and listening agree, and so do a filter's coming-into-view lines.
- **Enabled sets** (§12.4, §12.7). A crossing touches each net it moved, so
  both nets' sets are compared after a change of a port, and the inner sets
  are compared shallower nets first, so that a net's line precedes those of
  the nets inside it.
- **Reads during a firing** (§12.3). A read addressed to a subnet one of
  whose windows the firing in flight has an arc on waited until it landed,
  until stage 3 answered every read at once; a read of any other subnet,
  and of the loaded net, is answered at once, the window showing what the
  launch took. A subnet's own firings are inline, as every inner firing
  here, so the net around one is never read while a subnet's transition
  function runs.
- **Inside as outside.** A subnet's firing is told as `launched` then
  `landed` or `failed`, each with its own version fields, as the Python
  runner tells it.
- **The host server** has nothing of its own: a hosted net's subnets are
  walked, told and kept quiet as its other inner nets are, a change the
  program makes through `subnet_scope` told by the subnet.
- **The conformance net `levels`** (§11) is the core's levels example's
  net, `petritype/examples/levels/net.rs`, included as it is (since stage
  2; until then written in the example's `nets.rs`), and
  `nets::levels_registry` carries it alone for the transcript over it. `nets::registry()`, what the example binary carries,
  lists it too, and a process test loads it over real pipes.
- **Transcripts.** `09_subnet_places.json` is copied verbatim from the
  Python track's recording and replays; `05` to `08` and `10` did not change, and our
  own are untouched. `tests/subnets.rs` has the rest: the versions in each
  case, at two depths, with a subnet inside a token's net and a token's net
  inside a port, keys and filters on a port, a failed firing that restores
  into one, arcs that take nothing and a reset arc on an empty place that change nothing there, the
  read that waits, and a hosted world quiet and told.
- **What a reader of the protocol types meets** (the viewer, §6.1 of the
  spec): `Notification`'s firing and token variants gained the two version
  fields, and a token on the wire `port` beside `place`; `LogEntry` and
  `Filter::places` name a place by `PlaceName`; `Marking::places` holds `PlaceEntry`s;
  `Place` gained `subnet`, `ports` and `port`, and its `serializable` is an
  `Option`.

#### 19.3.18 Groups on the wire, 2026-11-22

The runner's half of step 3 of the groups change (`dev-docs/group-spec.md`
§3), on PROTOCOL.md §5.1 and the conformance net `groups` of §11, which the
Python track wrote, built and recorded first. The core's groups are §6.8;
the runner serves them with no addition to the core, and the protocol stays
version 2.

- **Topology** (§5.1). `translate::topology` writes the core topology's
  `groups` as `protocol::Topology::groups`, and each place's, subnet
  place's and transition's group as `protocol::Place::group` and
  `protocol::Transition::group`, each written only when set. Every net's
  topology, the loaded net's and each inner net's, a subnet's and a token's
  net's, is written from that net's own core topology, so each shows its
  own groups and none of the net around it. A port listed in a subnet
  place's `ports` is given no `group`: its group is the subnet's, shown in
  the subnet's own topology. A window is not listed, and the core puts it
  in no group.
- **The rest of the wire is unchanged.** Requests, notifications, marking
  entries and log entries carry no group, and the engine reads none, so
  firing, stepping, ids and versions are those of the same net with no
  groups.
- **The conformance net `groups`** (§11) is written in the example's
  `nets.rs`, its subnet built through a `Templates` that registers `Box`,
  so that the subnet is stamped with that name.
  `nets::groups_registry` carries it alone for the transcript over it, and
  `nets::registry()`, what the example binary carries, lists it after
  `levels`; a process test loads it over real pipes.
- **Transcripts.** `11_groups.json` is copied verbatim from the Python
  track's recording and replays with no change to the harness; `05` to
  `10` did not change, and our own `01_describe_load_state.json` lists
  `groups` in `describe`. `tests/groups.rs` has the rest: the fields of the
  loaded net and of its subnet by path and by nested id, a token's net with
  groups of its own in a net with none, nets with none at any depth
  (`levels`, `transit`), and firings, a page of tokens and the log, which
  name no group.

#### 19.3.19 Four more shared transcripts, 2026-11-22

The Python track recorded four shared transcripts over four new
conformance nets, each then described in words in the protocol, so that it
could be built from the text alone. The runner replays them with nothing on the wire
changed and no new rule in the harness.

- **The conformance nets** are written in the example's `nets.rs`, as
  `stepping-rules` and `groups` are, each carried alone by its own registry for the
  transcript over it. `workshop` (`12_failures.json`): each transition
  function fails for a pot whose text begins with `"Cracked"`, and the pot
  is back. `cellar` (`13_ports_from_outside.json`): its key `years`, an
  integer, is declared on the outer `Table` and on the port `Rack` inside
  the subnet, and the template seeds the port's bottle. `harbour`
  (`14_subnet_in_a_token.json`): `Quay` and `Sea` hold ships, nets the
  template `Ship` builds, each holding a subnet the template `Hold`
  builds, and both places are serializable through those templates.
  `odd-names` (`15_odd_names.json`): every name, the template's included,
  holds a slash, a hash, a space and a double quote, and the core takes
  them as they are. Each subnet is built through a `Templates` that
  registers its template's name, so that it is stamped with that name.
  `nets::registry()`, what the example binary carries, lists the four
  after `groups`, and process tests run `workshop`'s failures, without and
  with `restore`, and `odd-names` over real pipes.
- **A failure's text.** A shared transcript masks a failure's `error`, in
  a `failed` and in a log entry, as `"<label>"`, since the Python runner
  writes `"Type: message"` and this one the error's `Display` (§6.3, since
  2026-11-22). The harness's string masks match it already, as the Python
  harness's do, and `the_masks` pins that.
- **Transcripts.** The four are copied verbatim from the Python track's
  recording and replay with no runner change; `05` to `11` did not change,
  and our own `01_describe_load_state.json` lists the four nets in
  `describe`. Every failure in `12_failures.json` is a firing of the loaded
  net, which both runners report as `launched` then `failed`. `cellar`'s
  `Age` takes its bottle and puts an older one back (a mutate arc until
  2026-12-05).
- **One net alone over pipes.** Twelve of the fifteen shared transcripts
  pin `describe` in full, and the example binary carries every net, so a
  host replaying a shared transcript against it over pipes could not match
  `describe`. `main` takes `--net <name>`, with `--describe` or without,
  in either order: it keeps the entry registered as `<name>`, the first if
  several are, as `load` finds one, and drops the rest before anything
  else, so that `describe` is that of the net's own registry, the one the
  replay without a process uses. A name the binary does not carry exits 2
  with `unknown net "<name>" for --net` and the names it carries, on
  stderr; `--net` with no name, or an option given twice, is the usage
  error. Every binary built on `main` takes it, the example's included.
  `the_shared_transcripts_hold_over_real_pipes` replays every shared
  transcript in `tests/protocol/` against the binary started with `--net`,
  with the harness's own rules, reading each exchange's lines up to its
  response and then, while fewer lines have come than it expects or a
  `launched` waits for its landing, what follows, as a running net's
  firings follow the answer to `start`.

#### 19.3.20 Choosing by another input on the wire

Since 2026-12-03 it is the transition's `guard`, `same_key` (§8.3), read
and written by `protocol::Guard`, which takes a function it does not know
for a designer's guard and refuses members that do not fit. The
conformance nets `couriers` and `roll-call` carry it; `16_same_key_guard.json`
and `17_read_arcs.json` are copied from the Python track's recording.

#### 19.3.21 Read arcs on the wire, and readers that do not know a word, 2026-11-23

- **Writing them.** A read or survey arc goes out with `"does": "read"`
  (§19.1, §19.3.25). Its firing is told as `launched`, which lists each
  token read, then `landed`, as every firing is.
- **Reading tolerantly.** `protocol::Does` has an untagged
  `Other(String)`, last, so that a word this version does not know is kept
  as written, written back unchanged, and the rest is read; a filter
  function it does not know reads as a designer's, by its name, which
  `filter_from_wire` refuses in a request as `invalid_params`.
  `TransitionDetail` is the Rust runner's own `detail` and stays strict, so
  these types still cannot read a topology the Python runner wrote, whose
  `detail` has other keys (PROTOCOL.md §5.1 lets a reader ignore it).
- **The conformance net** `roll-call` is written in the example's `nets.rs`
  from the protocol's words of the time: `Barracks` holds squads, each a net the
  template `Squad` builds and then given its members, keyed by `leader`,
  and read by `Call the Roll` (a survey arc), `Check the Front` (a read
  arc) and `Inspect` (a read arc with a filter, bound to `Inspections` by
  `leader`).
  `17_read_arcs.json` is copied verbatim from the Python track's
  recording.

#### 19.3.22 Ports on every net, and an arc's reach on the wire, 2026-11-23

- **Ports.** `topology` writes `port: true` on a marked place of whatever
  net it writes, where it wrote it only on a subnet's (`View::subnet` and
  `Inner::is_subnet` are gone with the rule). No shared transcript before
  `18` read a loaded net or a token's net that marks a port, so none
  changed.
- **Reaches.** `protocol::TopologyArc::reaches`, written only when not empty, from
  `ArcInfo::Input::reaches`. The `protocol` types read an arc field they
  do not know by passing over it, as serde does by default, so a reader
  built on 0.2.x reads a topology carrying `reaches` and drops the names;
  Python's wire models refused unknown fields until this step.
- **The conformance net** `trays`, from PROTOCOL.md §11: `Hand Over` takes
  an order and the front unit
  (`TakeArc::new(field).reaching(["Orders In"]).named("unit")`), puts the
  order into the unit's `Orders In` and passes the unit on, the unit's `Fire` shoots inside it, and `Collect`
  takes the unit, moves the shots out of `Shots Out` into `Reports` and
  passes it on, guarded on there being one. `18_ports_on_a_token.json` is copied verbatim from the
  Python track's recording.

#### 19.3.23 Encapsulated nets on the wire, 2026-11-23

- **`inject`.** Refused outside the ports of an encapsulated net (§6.9), at the
  top level and by path, it answers the new error code `encapsulated_net`
  (`ErrorCode::EncapsulatedNet`, mapped from `NetError::EncapsulatedNet` in
  `errors.rs`), the net unchanged and nothing told. A window of an encapsulated
  net is never one of its ports, so an `inject` with `port` beside `place`
  into an encapsulated net's subnet place is `encapsulated_net` too. An older client
  sees a code it does not know, which PROTOCOL.md §3 tells it to treat as a
  failed request. Since 2026-11-28 an `inject` by `path` or `nested_id`
  into a net inside an encapsulated net is `encapsulated_net` at any place, a port
  included: `descend_mut` reaches it through `nested_scope` and
  `subnet_scope`, which shield it, so the runner needs no check of its
  own. `unknown_place` and `invalid_token` are answered first. The other
  requests that change a net (`switch_on`, `switch_off`, `set_param`, `press`)
  are knobs, which the rule leaves to the program and the runner.
- **`exposed`.** `protocol::Topology::exposed`, written as `exposed: true` only for
  a net whose definition declares it exposed, from `Net::is_exposed`. A reader
  knows a net is encapsulated when its topology shows no `exposed` (since
  2026-11-28; from 2026-11-23, a `port` and no `exposed`).
  `protocol::Topology` gained a field, so code that builds one by struct
  literal adds `exposed: false`. The `enabled`, `launched` and `failed`
  reporting is unchanged: a transition function's refusal is an ordinary
  `failed` firing whose `error` the fixtures mask.
- **The conformance net** `post-office`, from PROTOCOL.md §11: `Posts`
  holds a `Post`, encapsulated since it marks `Inbox` a port, and an `Open
  Post`, the same declared exposed. `Deliver` takes a letter and the front
  post (`TakeArc::new(posts).reaching(["Inbox"]).named("post")`), puts the
  letter into its `Inbox` and passes the post on; `Forge` takes a forgery
  and the front post and writes the forgery into the post's `Ledger`,
  which the encapsulated post refuses, failing the firing, which puts both
  tokens back (§7). `19_encapsulated_nets.json` is copied
  verbatim from the Python track's recording. The protocol stays version
  2: `exposed` is an optional new field and `encapsulated_net` a new code, both of
  which an older reader passes over or treats as a failed request.

#### 19.3.24 Protocol version 3: the literature's names, 2026-12-01

Stage 1 of `dev-docs/API_BUILD_PLAN.md` (its "Names") renames the wire with the
library, nothing else, so `protocol::PROTOCOL_VERSION` is 3 and a reader of
version 3 does not read version 2. `edges` and `edge` are `arcs` and `arc`;
a topology's `open: true` is `exposed: true`, and the code `closed_net` is
`encapsulated_net`; the methods `enable` and `disable` are `switch_on` and
`switch_off`, the notification `toggled {transition, enabled}` is
`switched {transition, switched_on}`, `enabled` is `switched_on` wherever it
tells the switch (a topology's transition, a saved net), and a control's
action `"enable"` is `"switch"`; the notification `fireable`, and every key
of that name, is `enabled`, and `no_fireable_transitions` is
`no_enabled_transitions`; `distributed` is `landed`; and a token's `color`
is `fill`. The copies here of the shared transcripts carry the same
renames, applied by a script, and the six whose names held an old word are
renamed with them (`03_switch_fail_reset.json`, `07_empty_place_arcs.json`,
`17_read_arcs.json`, `19_encapsulated_nets.json`, `20_arc_order.json`,
`21_arc_order_running.json`).

#### 19.3.25 Arcs and keys as declared, on the wire, 2026-12-02

Step 2b of stage 2, protocol version still 3. Every arc carries its `name`; an input arc its `does`
(`take`, `read`, `inhibit` since round 3a; the temporary `snapshot` until
round 6c and `mutate` until round 6b, which a reader now keeps as words it
does not know, `Does::Other`) and `count` (a
number, or `"all"` with `at_least`, 0 included), its `filter` and
`reaches` only when it has them; an output its `slot`, which round 5c
removed. `kind`
and `translate::arc_kind` are gone, with no fallback. A place lists
`keys: [{name, kind, optional?}]` in declared order, the kinds `string`, `whole`,
`boolean` and `real`, in place of `key_names`. The core's `Does::Copy`
became `Does::Snapshot` (gone in round 6c), and its serde writes `KeyKind`
by the same four words.
The Rust copies of the conformance nets take the Python names of their
arcs, so the shared transcripts, recorded again, pin them.

Step 3b, still version 3: a filter is one object with `"function"` first
(`protocol/filter.rs`), in an arc and in a request, and `query` and
`set_filter` carry `places` and `prefix` beside it. A function this
runner does not know reads as a designer's, by its name alone, and is
refused with any member but `over`, so a new standard filter changes the
version. The conformance net `depot` steps through every form, in the
shared transcript `23_filters_and_optional_keys.json` and in
`tests/depot.rs`.

### 19.4 Who spawns it

- **petritype-server**: the user's repository is a cargo package whose
  binary calls `petritype_runner::main`; the build stage compiles it to a
  static Linux binary, runs `--describe`, and stores both; the worker
  downloads the binary and spawns it like `python -m petritype.runner`.
- **petritype-bevy**: spawns the binary (or `python -m petritype.runner`)
  itself and mirrors it as a remote source, beside today's in-process
  `NetRes` (building on §15).

### 19.5 Out of scope

Moving a net between languages; composing across languages (a transition
function in one language running a net in the other) beyond the fact that
such a function could speak the same protocol; WASM.
