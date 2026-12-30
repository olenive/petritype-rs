# petritype-rs: Design

Typed, executable, observable Petri nets in Rust. A port of the Python
[petritype](https://github.com/olenive/petritype) library, redesigned around ownership instead of
runtime reflection.

Status: designed 2026-09-19 and built since. 0.1.0 was the first release; 0.5.0 speaks version 3
of the net protocol, and the next release version 4. The code and its doc comments are the
reference for what is built, `rules/` states how a net behaves in the same words as the Python
library, and `PROTOCOL.md` in the Python repository is the wire's contract. This document keeps
the overview, each decision with its reason, and what is still open (§17). Vocabulary is fixed in
`dev-docs/NAMING_CONVENTIONS.md`.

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
- **Runtime-agnostic core.** No async runtime of its own, no game engine,
  no I/O. A firing returns at launch and lands at a later call of the
  program's (`wait`, `catch_up`, the next `fire` or `step`), so any driver
  (a `for` loop, a Bevy system, an executor) decides when the net changes;
  an async transition function runs on the executor the program hands the
  net (§6.5).
- **Public crate** on its own semver; Bevy's churn stays in the viewer's
  repository (§15).
- **Lightweight** in API surface and dependencies: the core needs
  `thiserror`, `log` and its own derive crate; `serde` and `tokio` are
  optional features.

Not built and not planned for now: persistence of markings beyond their
JSON form (§9), distributed nets, stochastic or continuous time (the net
has a clock, §6.5), and editing the topology at run time (designed for,
§11). `dev-docs/FUTURE.md` lists what may come later.

## 2. Relationship to Python petritype

Kept, with the same meaning:

| Python | Rust |
|---|---|
| FIFO token extraction | `VecDeque::pop_front` |
| `list[T]` argument = take all tokens | a reset arc with a least of one (§4.4) |
| read and survey arcs | same, the transition function lent `&T` (§4.4) |
| presence required on an input arc, but for the arcs of every token, zero or more | same: a reset arc with no least and a survey arc (§4.4) |
| results per output arc by name, `Results(arc=value)` | a tuple by arc order, or a wiring struct by field |
| a result by type, along the one output arc it fits | routed output form, resolved at build time |
| a named placement function answering a `Placement` of arc names and tokens | `function.placement_function("name", f)` answering a `Placement`, by a typed handle of each arc |
| a firing launched in one call and landed in a later one | `fire` or `step`, then `wait` or `catch_up` |
| a firing reserved, then launched on request | same: `waits_for_launch`, `Net::launch` (§6.2) |
| concurrent mode: consume synchronously, land later | same |
| auto-concurrency, 1 unless declared; the enabling degree | same (§6.1) |
| a transition function on another thread unless its transition is inline | same |
| guard, priority, selector | same |
| switch on / switch off | same, stored in the net |
| a failed firing puts back what it took | same, always; `Failed` names the tokens |
| `assert_acyclic`, `assert_no_source_transitions` | build-time opt-in checks |
| fuse (`error_after_n_firings`), `RunSummary.quiesced` | driver features |
| `step`, `run`, `run_indefinitely` | same |
| tokens in places are the single source of truth; UI never mutates directly | enforced by `&mut Net` |
| net parameters | `Param::<T>::named(name)` on the transition, `b.param(name, value)`, `net.set_param(name, value)` (§10) |
| keys, filters and queries | the same, with an index Python does without (§8.3) |

Dropped, and why:

| Python | Reason |
|---|---|
| `isinstance` routing, subclass matching | no subtyping; enums replace unions |
| list-at-scalar-place "batch" heuristic, empty-list-matches-everything | `Vec<T>` and `T` are distinct types; `Vec::new()` knows its `T` |
| `allow_token_copying`, deepcopy, `id(token)` bookkeeping | ownership: no aliasing unless the author writes `Arc` |
| `Optional[...]` place types to make `None` routable | a return position of type `Option<T>`; place type stays `T` |
| `RunContext.observers` | observers belong to the net: `Net::observe` (§8.1) |
| `transition_history`, place histories, `token_history` | event log |
| `fired_since` | derivable from the event log; a transition's firings are its four counts (§4.1), and `last_fired` is the runner's `last_landed` |
| AST extraction, relationship graph, `@petri_net` registry | out of scope |
| pydantic validation | the compiler |
| `strict` flag | `Result` |

A transition function runs on a thread, inline, or, declared with
`transition_async`, as a task of the executor the program gives its net
(`Spawner`); how async functions differ by language is in
`rules/in-python.md`, `rules/in-rust.md` and
`dev-docs/LIBRARY_DIFFERENCES.md`.

## 3. Vocabulary

- **Place**: a typed bag of tokens, kept in order of arrival; the engine
  takes the oldest that would do. It may declare a capacity and a
  minimum (`rules/places.md`).
- **Token**: one owned value of the place's type, with a `TokenId`.
- **Transition**: its transition function, input and output arcs, and
  optionally a placement function, guard, priority and timing, with a
  switch.
- **Arc**: a named, directed connection, known by its transition, its
  direction and its name. An input arc declares what it does with tokens
  (take or read them), how many (a number, the arc weight, or all) and
  which (any, or those a filter accepts); an output arc is a place with
  its name and what it carries (§4.4).
- **Marking**: the set of all tokens in all places.
- **Switched on**: the author's on/off switch on a transition.
- **Enabled**: switched on, fewer firings reserved, in flight or between tries than its
  **auto-concurrency**, its firing fits its places' limits, and a
  binding exists: tokens its arcs accept that its guard passes. Its
  **enabling degree** is how many more firings it could start now.
  **Firable**: enabled, due if timed, and **outranked** by no transition
  of higher priority firable or in flight in its net (§6.1).
- **Firing**: launch (take or read the inputs, start the transition
  function), then land the outputs or fail. A transition that **waits for
  its launch** first reserves: its tokens are held and its function waits
  for a launch (§6.2).
- **Quiescent**: nothing enabled and nothing in flight.
- **Inner net**: a net carried by a token; the net holding the token is
  the **outer net** (§6.6). *Quiescent deep*: quiescent here and in every
  inner net that is not in a passive place.
- **Subnet place**: a place that holds one net of its own, its
  **subnet**, for the outer net's whole life, and no tokens; a **port**
  is a place of the subnet that its definition marks, which the net
  around it reaches by the pair of the subnet place and the port's name
  (§6.7). A subnet is an inner net too.
- **Stepping rule**: how the nets in one place that holds nets take their
  turns beside the outer net: inner first (the default), take turns,
  outer first or passive (§6.6).
- **Group**: a named set of places and transitions of one net that only
  drawings read (§6.8).
- **Key**: a named attribute a place derives from each token with a
  function the author declared (§8.3). A **filter** is a function of one
  token that says yes or no; a **query** asks a net for the tokens a
  filter keeps.
- **Template**: a function registered by name that builds a net; a net
  built through one is **stamped** with it, and can then be saved,
  restored and **duplicated** (§6.6).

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

`PlaceRef<T>` is a typed handle over the erased `PlaceId`; beside it are
`TransitionId`, `TokenId`, `FiringId` (one firing in its net, counted from
1) and `NetId` (process-unique, from one atomic counter; a `u64` since
0.4.0, so that a process that builds nets for years cannot wrap it).

- Ids are **never reused**. A token passed on keeps its id in its net; a
  token removed or used up retires it. Ids do not give a place's order,
  arrival does.
- `PlaceRef<T>` is `Copy`, `Send` and `Sync` whatever `T` is (the
  phantom is `fn() -> T` on purpose), and is stamped with its net's
  `NetId`. Every method that takes one compares the stamp first, because
  composition (§6.6) puts two nets' handles in one scope: an infallible
  method panics with both ids, a fallible one returns `NoSuchPlace`. The
  stamp names the net's *family*: a duplicate (§6.6) takes the handles of
  the net it was copied from, each as its own place, and gives out the same.
- The erased ids have public constructors and `FromStr`, for a mirror of
  a remote net that reads ids off the wire. An id the net never issued is
  answered with `None` or `false`; it cannot become a `PlaceRef`.
- `NetId` is `Serialize` and not `Deserialize`: it names an inner net in
  its events while its token's id changes, an opaque, process-local id,
  not something to store and read back. The runner spells it as a decimal
  string, `nested_id`, which a JSON reader that keeps numbers as doubles
  reads exactly at any size.
- Two counters: `topology_counter` for connectivity, which nothing moves
  while the topology cannot be edited (§11), and `state_counter`, one
  step per event whether or not anything observes the net, 0 for a freshly built net however it was seeded. Neither counts
  firings: each transition has four counts, reserved, launched, landed and
  failed, one per moment of a firing. A save keeps landed and failed; a
  restored or duplicated net has reserved and launched their sum.

### 4.2 Places and tokens

Typed at the API boundary, erased inside. A place keeps its tokens as
`Arc<dyn Any + Send + Sync>`, in order of arrival, and a hand-rolled
vtable of plain `fn` pointers, monomorphised where the builder knows `T`
(the token's `Debug`, `Clone`, JSON form and the nets it carries): no
per-token overhead, and no trait on the token beyond what its builder
method asks. Key functions are the one entry that is a closure, kept in
an `Arc` so that the vtable stays `Clone` and a snapshot shares it. A
token is behind an `Arc` so that a firing holds a share of each token it
took or read while its place keeps it (§7).

A token's JSON form is fallible: a `Serialize` may refuse (a token holding
a net no template built), and a save must hear it.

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
`Net::snapshot()` return `Err`. `place_nested::<T>()` is the second:
`T: Nested`, no `Clone`, because a `Net` cannot be cloned; with the
`serde` feature a snapshot copies its tokens with `Nested::duplicate`,
which copies their nets (§6.6).

Big data idiom: put heavy fields in `Arc`. Moves are free (a `Vec` is 24
bytes to move); `Arc::clone` is a counter bump; `Arc::make_mut` is
copy-on-write. Shared *mutation* requires `Arc<Mutex<_>>`, which is visible
in the place's type.

### 4.4 Transitions and arcs

An input arc declares what it does with tokens, how many and which. Five
arcs cover it, each made from its place by `new(place)`, given the rest by
chainable methods and named last by `.named(name)` (a struct of inputs
names its arcs by its fields instead). `rules/arcs.md` states what each
does.

| arc | does | how many | function parameter | holds its transition back until its place has |
|---|---|---|---|---|
| `TakeArc::new(orders).named("order")` | takes | one, the oldest | `Lent<T>` | a token |
| `TakeArc::new(eggs).list_of(3).named("eggs")` | takes | 3, the oldest | `Vec<Lent<T>>`, oldest first | 3 tokens |
| `ResetArc::new(waiting).named("cars")` | takes | all, oldest first | `Vec<Lent<T>>` | nothing; with `.at_least(n)`, n tokens |
| `ReadArc::new(limit).named("limit")` | lends it to look at, where it lies | one, the oldest | `&T` | a token |
| `ReadArc::new(recipes).list_of(2).named("recipes")` | lends them, where they lie | 2, the oldest | `Vec<&T>`, oldest first | 2 tokens |
| `SurveyArc::new(promos).named("promos")` | lends them, where they lie | all, oldest first | `Vec<&T>`, possibly empty | nothing; with `.at_least(n)`, n tokens |
| `InhibitorArc::new(closed).named("closed")` | nothing; hands the function nothing | counts them | none | fewer than 1, or its `.count(n)` |

`.filter(f)` on any arc chooses, or for an inhibitor arc counts, only the
tokens a filter accepts (§8.3); a reset or survey arc may instead carry a
filter over all its tokens, `.filter_all(name, f)`. `.reaching([..])`, on
an arc that takes, names the places of its tokens' nets the transition
function changes (§8.5). An output arc is a place with its name,
`invoices.named("invoice")`, carrying one new token each firing unless it
declares a count, a range, `as_many_as` an input arc, or `passing_on` the
tokens an input arc took (`rules/arcs.md`).

Decisions, with their reasons:

- **An arc is declared in one expression and named last.** `named` wraps
  the arc in a `NamedArc`; only a `NamedArc` is an input of a tuple, and
  only an arc without a name fills a field of a wiring, so both mistakes
  are compile errors. Every arc is named, uniquely among a transition's
  inputs and among its outputs.
- **A list's number is a value**, `.list_of(n)`, so data may set it. Not
  taken: the number in the type, `[T; N]`, which data cannot set. A list
  of 1 hands a list and is told apart from the arc without one, on the
  wire and drawn.
- **An inhibitor arc is added on the transition**, `.inhibitor(..)`, not
  in the tuple: it hands the function nothing, and a place in the tuple
  would need the function's arity to skip a position, which the typed
  layer cannot do without a parameter of type `()`.
- **Input arcs of one transition may share a place**, each with tokens of
  its own, in any mix (`rules/arcs.md`, `enabling.md`): two take arcs take
  two oxygen radicals for one molecule; a take and a survey take one order
  from a queue and read the rest. The arcs of a number choose in
  declaration order, and the search goes back where a later arc, the
  guard or a limit finds nothing. It replaced a greedy choice
  (2026-12-03) that left a transition waiting though a binding existed;
  the conformance net `crew` shows both runtimes going back. No cap on the
  search: a cap would make "enabled" depend on a number. Two reset arcs,
  or two survey arcs, on one place are refused at build: they would split
  what both accept by the order declared.
- **Output arcs of one transition may share a place** where each carries
  something else: at most one of new tokens, and at most one passing on
  each input arc, so that a transition may pass a token back and put a
  new one beside it.
- **The enabling check and the launch ask the same search** of the same
  marking, and the binding is chosen before anything moves, so a key
  function or a `Clone` that panics leaves every token where it was.
- **Arcs on empty places** (2026-10-14): a reset arc with no least and a
  survey arc require no presence. An arc that holds its transition back
  until its place has a token is right for a token the transition works
  *on*, and wrong for a place it only needs to look at, or to empty, when
  something is there: "every promotion running", where none is a good
  answer. The workaround was an *empty twin*, a second transition guarded
  on the place being empty, so *k* such places read by one transition
  needed 2^*k* transitions. A reset arc, in the literature, empties its
  place and leaves enabling alone; a survey arc is a pure data dependency.
  The opt-in checks count only the arcs that always take a token, so a
  transition whose only input is a reset arc with no least is a source
  (§12). The shop and traffic light examples show them.

**Wiring by name** (2026-10-15). A function is wired to a net by position
(a tuple of inputs is the parameter list, a returned tuple fills the
outputs in order), by type (routed outputs, §4.5) or by name: a struct's
fields, whose derives generate a struct of arcs to fill. "Binding" keeps
the literature's sense, the tokens chosen for one firing. Wiring by
position goes wrong at the sizes a game reaches, twelve to sixteen
positions each way: an insertion shifts every later parameter, two
parameters of one type swap silently, and a struct of *arcs* in the
function's signature would tie a library function to one way of reading
its inputs. Wiring by name keeps the function's struct free of places and
arcs, so one function serves nets that read it differently:

```rust
#[derive(Inputs)]
pub struct Pricing<'a> { pub order: Lent<'a, Order>, pub promotions: Vec<&'a Promotion> }

// The shop: the front order taken, every promotion running surveyed.
PricingArcs { order: TakeArc::new(orders), promotions: SurveyArc::new(promotions) }
```

- The struct of arcs is **one position** of the input tuple, beside other
  arcs and parameters; the net, the topology and the wire see the flat
  list of arcs, in field order.
- **It is not accepted without the tuple around it**: the blanket impl
  that would allow it puts two impls in reach of every input tuple, and
  the compiler then reports a place handle in a tuple as "not a tuple" and
  every mismatch of the outputs as one of the inputs.
- **`Extract` is written out per arc** rather than as one blanket impl,
  which compiled too but gave a wrong arc a second error naming the hidden
  trait; and the derive implements the engine traits for each wiring
  itself, since with a blanket impl over a hidden trait rustc explained the
  plainest mistake, a place handle in the tuple, as that trait not being
  satisfied.

**Transition functions are `Fn`**: no function of a net keeps state between
firings, so what must be remembered is a token, which a save holds and a
drawing shows. What one captures must be `Send + Sync`: `Arc`, `Mutex` or
atomics for what it shares with its host. So is a placement function.

**A guard, a filter, a key function and a priority are handed the tokens
themselves**, by reference, never copies (decided 2026-12-04): they are
asked far more often than a transition function runs, and the designer is
trusted not to change a token in one. A guard names the input arcs and
parameters it reads and is handed only those. The first form, handed every
input of the transition function, was dropped the same day: a transition
function then had to take what only its guard needed, and the search could
not pass over the arcs a guard does not read.

### 4.5 Outputs

Output arcs are declared in the builder, as a tuple or as the struct of
outputs `#[derive(Outputs)]` generates. The transition function's return
type selects one of three forms, whose tokens land arc by arc in the order
the arcs are declared; or a placement function composed after the
transition function answers the outputs itself.

- **Positional**: a tuple. Position *i* goes along output arc *i* and is
  `T`, `Option<T>` or `Vec<T>` for its place's `T`, checked at compile
  time.
- **Named**: a struct deriving `Outputs`, each field along the arc wired to
  its name. The struct names no place, so one library function's result
  goes to different places in different nets.
- **Routed**: any other value; each payload goes along the one output arc
  its type fits, so the order of output arcs does not matter.
  `#[derive(Routed)]` on an enum (a variant `V(P)` sends `P`) or a struct
  (a leaf), `Either<A, B>`, and `Option<T>` or `Vec<T>` of those implement
  it. There is deliberately **no impl for a bare `T`**: it would overlap
  `Option<T>` and `Vec<T>` under coherence and make `Option<u32>`
  ambiguous at the call site (E0283); a bare std value uses the 1-tuple
  `(value,)`. The build refuses a payload type that fits no arc or two,
  and an output arc no payload reaches: the diagram must not lie. The
  table from type to arc is resolved when the function is wrapped, so
  `transition()` stays infallible and `build()` reports the problem. The
  web-scrape shape:

  ```rust
  (successes.named("successes").at_most(1), uncertain.named("uncertain").at_most(1))  ⇐  |d: ScrapedData| -> Outcome   // enum Outcome { Ok(SuccessfulScrape), Unsure(UncertainScrapeResult) }
  ```
- **Placement function**: a named function composed onto the transition
  function, `function.placement_function("name", f)`, handed its result
  alone and answering a `Placement`, an ordered list of typed (output arc,
  token) pairs. It is for data-dependent routing among arcs into
  same-typed places, dynamic fan-out, or an order of arrival, and keeps
  domain functions unchanged: the decision lives beside the net. Each arc
  is named by a handle, `OutputArcRef<T>`, never by a place, since output
  arcs of one transition may share one; the handle carries the place's
  type, so a token of another type does not compile. There is no
  build-time reachability check: a placement may never name some arc. A
  transition function never returns a `Placement`: without a placement
  function it does not compile, and with one the net is refused at build
  (no bound refuses one type alone, so the type is compared). The coloured
  balls, three output places of one type:

  ```rust
  let balls = (red.named("red").at_most(1), blue.named("blue").at_most(1), other.named("other").at_most(1));
  let (to_red, to_blue, to_other) = (balls.0.arc_ref(), balls.1.arc_ref(), balls.2.arc_ref());
  b.transition("Make a Ball", (TakeArc::new(paint).named("paint"),), balls,
      make_a_ball.placement_function("by_colour", move |ball: Ball| {
          let arc = match ball.color.as_str() { "red" => &to_red, "blue" => &to_blue, _ => &to_other };
          Placement::new().along(arc, ball)        // type-checked against the arc's place
      }));
  ```

Rules common to all forms: `Result<Outputs, E>` always means failure
(§7), never routing; zero output arcs means the function returns `()`, and
a non-unit return is a build error rather than a silent discard; a value
sent along two arcs is cloned by the function, and a `Broadcast(value)`
helper is deferred until asked for. The form is not read back: every form
gives its result per output arc by name, and the read API, the topology
and the wire list an output arc by its name, its ends and what it
declares.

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
.auto_concurrency(2)                                     // up to two firings reserved, in flight or between tries at once; 1 unless declared
.real_time_limit(Duration::from_secs(60))                // the net's, five minutes by default, unless declared
// also .inline(), .per_thread(n), .waits_for_launch(), .tries(n), .timing(..), .reads_external_state(..)
.id();                                                   // TransitionId, only if needed later

let net = b.build()?;   // Result<Net, BuildError>
```

The same transition may wire its transition function by name (§4.4): a
library function takes and returns structs that name no place and no arc
kind, and the net wires their fields through the structs
`#[derive(Inputs)]` and `#[derive(Outputs)]` generate. The struct of
inputs is one input position; the struct of outputs is the whole of the
outputs.

Conventions:
- **Transitions chain; places don't.** `transition()` returns a
  `TransitionBuilder` whose options return it again, and `.id()` yields
  the id when needed; a place's few options are calls on the builder.
  While a `TransitionBuilder` is alive, `b` is borrowed: declare places
  first.
- Annotate closure parameter types. Inference through the arity trait is
  not reliable, and the annotation doubles as documentation.
- Transition functions, guards and priorities are `'static`: capture place
  handles with `move` (`PlaceRef` is `Copy`, so it costs nothing).
- Input and output arity are capped at 16, where Bevy's `IntoSystem` and
  axum's handlers stop. Inputs and outputs are always tuples: a single one
  needs the trailing comma, and `()` means none. A struct of arcs has no
  cap of its own, so a function with more inputs or outputs takes them as
  one struct each.
- Transition functions may return `Outputs` or `Result<Outputs, E>` where
  `E: Error + Send + Sync + 'static`.
- Mismatch errors use `#[diagnostic::on_unimplemented]`, so the compiler
  says "transition function parameters do not match its input arcs", not
  a trait soup.
- Prefer routed outputs when types are distinct, and wiring by name for a
  library function more than one net wires, or wherever two parameters of
  one type could swap.

## 6. Firing semantics

`rules/enabling.md`, `rules/firing.md` and `rules/time.md` state how a
firing goes; this section keeps the overview and the reasons.

### 6.1 Enabled transitions and selection

A transition is **enabled** when it is switched on, has fewer firings
reserved, in flight or between tries than its auto-concurrency, its firing fits its
places' limits, and a binding exists that the arcs' filters and its guard
accept. Its **enabling degree** is how many firings a `step` would start.
Only free tokens count, so a transition whose arcs are met only by tokens
in use (read by a firing, carrying a net with a firing in flight, unless
the arc only passes it on, or kept by an abandoned function) is enabled with degree 0, *waiting for a free
token*.

**What a net keeps.** Per transition, the answer it last worked out
(whether it can launch and with which binding, that binding's priority,
the enabling degree, what a place's limit holds it back by), worked out
again only once a change that can reach it marks it: a token in a place it
has an arc on, a change in a net such a token carries, a parameter its
functions name, its own switch, launch or landing. An answer is worked out
in stages that share notes of what each filter and guard answered, so no
designer's function is asked twice of the same tokens and its one answer
stands. So those functions may depend only on what they are handed. A
transition one of whose functions reads what the net does not hold is
marked `reads_external_state`: it is asked again in each piece of work (a
choice, a step, a round of a run, a reading), once, the mark is drawn and
sent, and its `recheck_every` asks a waiting run to ask again after that
long. `Net::check_kept_answers`
compares what is kept with answers worked out afresh, and one pass of
`just test` turns it on for every net built.

**Selection.** A priority, a finite number (0 unless declared) or a named
function of the binding, holds lower transitions back, as the literature
means: a transition is **firable** when enabled, due if timed (§6.5), and
nothing of higher priority in its net is firable or in flight. The net's
one selector, given at build, is handed the firable transitions that can
launch now, by id and name, and the parameters it names; without one the
tie-break picks. A choice that cannot be made (a priority that is not
finite, a timing that failed, a selector that declines or answers what it
was not offered) is `SelectionFailed`, and nothing fires.

The tie-break is part of the definition, `TieBreak::FirstDeclared` (the
default, the Python rule), `LastDeclared` or `RoundRobin`, fixed once the
net is built so that what the topology sends and a drawing shows stays
true. With FIFO places the first drains a pipeline in batches and the
second lets each token flow through before the next enters. Round robin
picks the first transition declared after the one the default selector
chose last, its *cursor*, which lives in memory only: a fresh, restored or
duplicated net and a reset start their round afresh. A custom selector
neither reads nor moves it. `NetBuilder::resettable()` records the
author's promise that rebuilding the net is a true reset.

### 6.2 Launched, in flight, landed

`fire` and `step` return at launch; `wait` lands what returns until the
firings named have ended, `catch_up` lands what has returned without
blocking, and `fire_with(t, Launch::WAIT)` launches and waits in one call.

- **A `Firing` is a small value**: its id, its transition, the way down to
  its net and, once it has ended, its outcome. Clones are the same firing,
  and one dropped leaves its firing to land all the same. The net keeps
  the firing's share of each token it took, which the place keeps marked
  taken (§7); nothing borrows `Net`.
- **The net changes only inside a call.** A transition function's result
  waits with the net once it has returned, until the next call that lands,
  which lands what has returned before anything else. A landing judges once,
  as it begins, which functions have returned, in every net of its tree: one
  that returns while it goes on is the next landing's. The moment is a
  number, the count of returns the tree's clock keeps, and no walk: it costs
  a landing one read, however many nets it goes through.
- **A firing reserved.** A transition declared `waits_for_launch` reserves
  the firing a `fire`, `step`, run or press chooses: its tokens are held as
  at a launch, it has its id, and its function waits for `Net::launch`, a
  launch control or the wire's `launch`, which hands it a value. It takes
  no thread, runs no real-time limit and holds nothing lower back. A
  token whose net has a firing reserved, at any depth, is not consumed
  with it unless the arc passes every token on or declares
  `cancels_reserved`, so a reservation lands in the tree it was made in or
  is cancelled.
- **Reading is sharing.** A read or survey arc leaves its tokens in their
  place, and the firing holds a share of each until it lands, so no
  transition function runs inside the launch. Any number of firings read
  one token; an arc that takes passes over a token being read for the
  oldest free one, and a reset arc waits until none it would take is read.
- Landing is atomic: every target place is checked before any token is
  written. A transition function's failure is its firing's outcome, not an
  error of the call that launched or waited.

### 6.3 Sequential

`net.fire(None)` is one firing of the net's choice, in this net or a net
inside it, in the order the stepping rules give (§6.6); `net.fire(t)` is
named, ignores the selector and is refused, nothing changed, with the
first reason that holds; `net.step()` is a maximal step of the net's own
transitions (§6.4). Deterministic given the selectors: the basis for tests
and replay. Every launch is judged against the thread limit (§6.4), and a
net that a waiting transition of a net around holds still refuses them
(`NetHeld`). A call waits for the firings it launched only when asked:
`Launch::WAIT`, `wait`, and the sequential driver.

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

Consuming synchronously in the launch sweep is the conflict resolver: no
locks. Each launch of a sweep is the net's own choice, made as an unnamed
`fire` makes it, afresh after each launch. Completion order depends on
the wall clock, so this mode promises no replay.

**The thread limit.** A tree of nets has one thread limit and one count,
its threads in use, both kept with the clock the tree shares, so that
every net of it, lent by a scope or read alone, judges by them. The number
a run, `fire`, `step` or `launch` on any of its nets states is in force in
the whole tree until another is stated, and `Net::set_thread_limit` states
one and launches nothing; a call that states none is judged by it, 16
before any. 16 is the same on every machine (since 0.5.0; it
was `available_parallelism` before): with the machine's number the same
program launched two firings on a laptop and had the second refused in a
container of one processor, and threads are not processors, since a
function that waits on a file or the network needs none of its own. A
call on a thread uses `1 / per_thread` of a thread, summed exactly in
whole numbers, from its launch until the net records how it ended, an
abandoned one until its return is told, so the count changes only at a
call on a net. An inline or async call uses none. A firing launches only
when its function can start at once: one that does not fit is *waiting
for a thread*, firable, its tokens in their places, and no firing waits
in a queue with its tokens taken and its limit counting.

### 6.5 Time

A net goes by a clock so that a cadence, a delay or a deadline is part of
the net, drawn and enforced, where a transition function or a guard
reading the time kept it out of sight; and so that a simulation or a test
goes through a day of it in no real time, the same every time.
`rules/time.md` states the rules, `dev-docs/API_MODEL.md` ("Timed
transitions") holds their reasons, and the modules `clock` and `timing`
say how.

- **One clock for a tree of nets**, chosen when the outermost net is
  built: real, or simulated from a start, standing still until advanced or
  moving at a rate. The nets of a tree share it rather than have it handed
  down, because a net inside is also read and stamped by itself, lent to a
  scope or a transition function, with no way up. A save holds no clock.
- **A run until an instant that is asked of a net inside moves the clock of
  its tree too**, where that stands still, as far as the outermost net's
  `HorizonForRunsInside` lets it. It does nothing in the nets around, which
  the scope borrows, so it stops at the first thing due there and while a
  firing is in flight there. The scope leaves the net it was opened on with
  the clock while its closure runs, and the first run that asks looks there
  for what is ahead, so that a scope in which none asks looks for nothing.
  As such a run ends, it looks there again for the names its summary gives.
  Only the nets of one token, lent together, tell each other as they change.
  A place keeps what is first due in its tokens' nets once a run has asked,
  so that the next looks again only at those that changed.
- **Real time is read from the clock's source**: the real-time limit, a
  firing's time left, `wait`, and the drivers' waits and pace. A test gives
  it a `ManualTime`, whose every move wakes a wait on it, so that no test
  sleeps. A browser's frame loop asks `recheck_in` or `next_due`, neither
  of which blocks.
- **A cadence or a delay is a timed transition**, firable once due, the
  due instant worked out from when it became enabled by `after`, `every`,
  `daily_at` or a designer's function, which keeps nothing. A guard or a
  selector that read the time for a cadence becomes one. Only the timed
  transitions a change reached are asked, so an untimed net pays nothing.
  A late one fires once; nothing is made up. A net whose only work waits
  for the clock is not quiescent: a run on a clock that stands still
  advances it to each due instant up to its `until`, and one on a clock
  that moves sleeps until the next.
- **A firing may have a net-time deadline**, worked out once at its
  launch, a second limit beside the real-time one.

**Threads, tasks and the limit** (decided 2026-12-06):

- **A transition function runs on another thread unless its transition is
  inline or it is async**, so that something can watch it against its
  real-time limit. Where no thread can be had the launch is refused before
  it takes anything; in a browser only an inline transition launches, or
  an async one on an executor of the calling thread. Measured on an Apple
  M4 Max (2026-12-06), a firing of a trivial function cost 0.8 µs inline,
  13 µs on a thread started for it, and 6 µs on the concurrent driver's
  reused worker, which is why the driver reuses its workers and why
  `inline` exists; `just bench` measures the firing today
  (`dev-docs/BENCHMARK.md`).
- **The limit counts from the launch until the function returns**; a
  result waiting to land is not late, and a reservation has no limit. A
  function on a thread has begun once its firing launches. The net notices
  a firing out of time at its next call that launches, lands, waits or
  cancels; `wait` and the drivers notice it on time.
- **A function on a thread cannot be stopped.** A firing out of time
  fails, and its function runs on, abandoned, its result and its writes
  refused; the net refuses every launch in its tree until it returns. A
  runner that rebuilds its net at a reset carries the list over. An async
  function is stopped: its future is dropped. Killing a function on a
  thread would need it in a process of its own (`dev-docs/FUTURE.md`).
- **An async function** (decided 2026-12-18) is handed owned loans, so its
  future, `Send` on every target, may hold them across its waits; it runs
  on the executor the program gives the outermost net (`Spawner`), takes
  no thread, and counts against nothing but its auto-concurrency. A wait
  that would block an executor of the calling thread is refused rather
  than deadlock. What is not built yet is in `dev-docs/FUTURE.md`.

### 6.6 Composition: nets as tokens

A token may carry Petri nets of its own, *inner nets*; the net holding the
token is the *outer net*. The engine runs, reads and reports on inner nets
through the token. Asked for by a consumer whose entities (a vehicle, a
body, a building) move between the places of a larger process and have
life cycles of their own, of differing shapes. `petritype/examples/transit.rs`
is a city whose vehicles carry a cabin, a deck or a pod, its journey run
on the net's own choice. A token says which nets it owns with the trait
`Nested`, and its place is declared with `place_nested`.

**A token owns the nets it carries**, chosen on 2026-12-01 from the proofs
made before stage 2, over a token that holds a handle into a store of nets
the engine keeps: authors write nothing new, there is no handle to police,
a net is dropped with its token, and in the proofs' model a firing cost
30 ns against 73 ns. What would change it: addressing nets by id at a
scale where an index beside the tokens proves fragile; a wish to keep
carried nets and subnet places in one store, which a handle is close to;
or transition functions that often change a carrier's own data, if
building it round a stand-in net (`carry_on`, §7) proves awkward.

**The stepping rule** (2026-11-21; `rules/nets-inside-nets.md`, and
`dev-docs/subnet-place-concept.md` for the reasons).
Each place that holds nets has one rule, `Stepping`, set at build or with
`Net::set_stepping`. One deep step of a net `N`, an unnamed `fire`, tries
in this order and stops at the first firing:

1. every net in a place of `N` whose rule is inner first, in walk order: a
   deep step of that net;
2. the *ring*: `N` itself and every net in a place of `N` whose rule is
   take turns, starting after the member that fired last and going round
   once; `N`'s turn is one firing of its own choice, another member's a
   deep step of that net;
3. every net in a place of `N` whose rule is outer first.

A passive place is in no band; only the program steps its nets, through
`nested_scope`, and they do not count against quiescence. Walk order is
places in declaration order, a place's tokens oldest first, a token's nets
in `nets()` order. Each level follows the rules of its own places, and one
deep step fires at most one transition in the whole tree. Why each rule:
inner first means that whenever the outer net fires, the inside has nothing
to launch (a net there that always has stops the net around it, and its
place takes turns or is passive instead); take turns means that no live
member waits longer than one round, however busy the others are; outer
first is the order every deep step had before 2026-11-21, and starves the
inner nets of an outer net that can always fire, so a net meant to run so
gives its outer transitions guards that wait on what is inside, as the
transit city waits on its vehicles' doors. The rule replaced a deep policy
set per net and a passive mark per place: the rule is per place and holds
at every level, where the policy of the outermost net governed the whole
tree. With outer first on every place the transit city fires exactly what
the old default walk fired, which a test beside the example compares
under each tie-break. The ring's cursor lives in memory only, like the
tie-break's. Planned (stage 6 of `dev-docs/API_BUILD_PLAN.md`): autonomous
and driven nets and one rotation in place of the four rules.

- **Watching a deep step.** An inner firing runs its function within the
  unnamed `fire`, so a program that tells what runs cannot see its launch
  from outside. `Net::fire_choice_with` calls a function once that firing
  has launched and before its function runs. It stands until inner firings
  are in flight like any other (stage 6 of `dev-docs/API_BUILD_PLAN.md`).
- **Going inside.** A transition function reads a taken token's nets
  through `CarriedNet` and writes at the places its arc reaches (§7, §8.5);
  a guard that names the arc reads them; the program uses `nested_scope`.
  `place_ref::<T>(name)` turns a place's name into the inner net's handle,
  rather than every token type storing handles beside its net.
- **An outer firing is one unit**: a transition function's writes into the
  nets it reaches land with its firing, so a failure leaves every net it
  reached as it was (§7).
- **Observability.** An inner net's events come out in the outer record
  wrapped, `Event::Nested`, a `Nested` inside a `Nested` one level further
  down, so consumers that know nothing of nesting are untouched. The *net*
  lifts them, not the driver, so every driver and every caller gets the
  same record, before the call that made them returns. A net that arrives
  holding changes the nets around were never told is told as it is, one
  `Added` per token. `nested_id` is the inner net's own `NetId`, which does
  not change when its token is taken and put back under a new `TokenId`,
  so a consumer follows a vehicle by it from station to station.
- **Failures say where**: a failure inside carries its path, one step per
  level, and the nested id of each net beside it, which tells apart two
  nets of one name in one token.
- **Limits.** No shared places: the outer net reaches in only through the
  token, and no inner guard or function sees the outer net (a subnet
  place's ports are the one kind of shared place, §6.7). Depth is
  unbounded. Adding a vehicle is adding a token, never a place.

**Saving and duplicating** (`serde`). The saved form of a net is
`{"template"?, "marking", "params", "built_with"?, "switched_on",
"stepping", "counts", "highest_firing"}` (PROTOCOL.md §12.5): the template
that built it, its marking, every parameter, the value each had as the net
was built where one has changed since, every transition's switch, the
stepping rule of every place that holds nets, the landed and failed counts,
and the highest number the net has given a firing. A template is a factory
of the runner's shape registered by name; a net built through it is stamped with its name, its `Params` and
an `Arc` of the factory, so that saving and `duplicate` need no registry.
A duplicate of a net that no template built is made from the definition,
whose functions both nets share.
A net that no template built is saved without a name, and loaded into one
built by the same code (`Net::load_saved`); one inside a token or a subnet
place is not saved, an error and not a quiet loss, since no restore could
build it. Decisions that differ from the first proposal, and why:

1. The factory is given what the net was built with, and the present
   values are then set, by a restore and a duplicate alike: a net whose
   places or transitions follow a parameter comes back with the shape it
   had, whatever the parameter was set to since. The net it builds must have
   been built with exactly that, and so must a subnet that lives, which
   its entry in a marking fills: a net of another shape or value would
   load unnoticed. What a factory was given beyond its net's parameters is
   kept on the stamp for `duplicate`, not saved.
2. A snapshot of a nested place whose token's net no template built is a
   run-time error naming the place and token, since the builder cannot
   know what template a future token's net will carry.
3. A templated nested place stays a no-clone place: no arc clones a token
   (§4.3), so every arc works on it.
4. An import emits one `Event::Resynced`, Python's event for a change not
   told as events, rather than a `Removed` and an `Added` per token.
5. A net takes the handles of every net of its family, and a handle means
   the place, transition or arc of the net it is given to: the controls and
   the placement functions a duplicate shares hold handles of the original,
   and so does the program. The factory of a template builds a duplicate
   with handles of its own, so its net joins the family where it declares
   the same names, types and arcs in the same order, compared once as the
   duplicate is made. Where it does not, the duplicate takes its own
   handles alone, so none is read as another place.
6. `Deserialize` for a type with a `Net` field finds its registry in a
   scope kept per thread (`Templates::scope`), the one way a derived
   `Deserialize` can be given context; the net opens it itself wherever it
   decodes.

A transition function may still own a net privately, but the engine sees
nothing of it: a token is where an inner net lives when the outer net
should see it. Invocation transitions, a declared form of this, are in
`dev-docs/FUTURE.md`.

### 6.7 Subnet places and port places

**Built 2026-11-21** with the Python library (`rules/nets-inside-nets.md`;
`dev-docs/subnet-place-concept.md` has the reasons). A *subnet place* holds
one net, its *subnet*, for the outer net's whole life, and holds no
tokens. The subnet is separate and isolated: the outer
net reaches it only through its *port places*, ordinary places of the
subnet that its definition marks as ports, and an arc of the outer net on
a port is an ordinary arc. `petritype/examples/levels.rs` is a world whose
`Level 1` and `Level 2` are built from one template, heroes entering each
by its `Lobby` and leaving by its `Exit Hall`.

- **A port is one place.** The outer net has a place for each port of each
  of its subnet places, a *window*, with its own `PlaceId`, so that arcs,
  guards, the read API and external input name it as any place; every
  function that touches tokens finds the port in the subnet and works on
  the port's queue, the subnet's index and ids. What a port is beyond its
  tokens (keys, style, serialiser, stepping rule) is the subnet's to
  declare, so the per-place options of the builder refuse a window.
- **Considered and set aside: moving the queue.** The spec first had a
  firing borrow a port's queue into the window for the length of the
  firing. A spike showed it does not hold: the two nets' counts differ
  while a firing is in flight, ids collide, and two firings in flight on
  one port lose a token. The window that resolves to the port was built
  instead.
- **Events.** A change is told once, by the net whose transition made it:
  an outer firing on a port in the outer net's events, under the window's
  id, a subnet's own firing lifted as `Event::Subnet`.
- **The in-flight rule.** While a firing of the outer net with an arc on a
  subnet's port is in flight, that subnet takes no turn (it keeps its place
  in the ring) and `subnet_scope` refuses it.
- **Saving.** A subnet built through a template is saved, restored and
  duplicated with the outer net, written in the marking as a list of one
  under its place; a port's tokens are written once, in the subnet's
  marking. A subnet built without a template runs and is duplicated, and
  the outer net then has no saved form (`CannotSaveSubnet`).
- **Drawing.** A subnet place is one box holding a circle or cell per
  port, in `petritype-layout` and `petritype-dot` alike, drawn as the
  Python renderer draws it; a net with no subnet places lays out and draws
  as before.

### 6.8 Groups

**Built 2026-11-21** with the Python library
(`dev-docs/subnet-place-concept.md` has the reasons). A *group* is a named
set of places and transitions of one net, stated in the net's definition,
that only drawings read. The engine never does: firing, stepping, ids,
saving and the events are those of the same net with no groups. A net
whose rules all read and change one shared place
cannot be split into subnets without moving those rules to the outer net,
which leaves the first view no simpler, so such a net stays flat and is
read by gathering its parts under names. `petritype/examples/hike.rs`,
Python's net, is one: walking, eating and resting each take the hiker's
`Energy` and put a new level back, each concern is a group, and the energy
is in none.

| | Group | Subnet place |
|---|---|---|
| What it is | a label on parts of one net | a separate net held by a place |
| Token logic | the flat net's, unchanged | its own net, its own ids and turns |
| Shared places | yes, freely | no, only ports |
| What it is for | reading a large flat net | a part that is really separate |

A place or a transition is in one group or in none; groups are flat, in
declared order, and part of the definition, so a marking or a saved net
never mentions them. A subnet, or a net carried by a token, has groups of
its own; a window is in none, since a port is drawn in its subnet place's
box. `petritype-dot` draws a group as a cluster with a dotted frame, and
`petritype-layout` lays an open group out in a frame and a closed one as
one box among the nodes in no group; closing a group is the viewer's.

### 6.9 Encapsulated nets

**Decided and built 2026-11-23, stage two 2026-11-28**, with the Python
library. The owner's words: "in general, we don't want to be injecting
tokens arbitrarily into places in the Petri net... unless a net has been
specifically flagged as one where we expect to inject tokens, that should
also throw an error if your program does it... I would rather err on the
side of being too strict here." Not taken: encapsulation only where a net
or an arc asks for it, which protects only what asks and adds a second
word beside "port" for one idea.

Every net is **encapsulated** unless its definition declares it
**exposed**: from outside it, tokens are put, taken, removed, replaced or
set only at its ports, and a net that marks no port takes no token from
outside at all (`rules/nets-inside-nets.md` states the rules).

**Why every net.** On learning that an arc's `reaches` was an unchecked
label, the owner said it "goes against the most fundamental principle of
this library - that code and visual representation can not disagree".
About nine in ten writes by a transition function into a net, measured on
the Python suite and notebooks, went into nets that marked no port, where
`reaches` had nothing to name. What a drawing now means: a place marked as
a port is where tokens can enter a net from outside, the `reaches` on an
arc is where its function goes inside a token's net, and a net declared
exposed is the stated exception, which its topology shows and both
renderers draw with a dashed outline on every place but a port and a
subnet place. An encapsulated net also shields the nets inside it from the
program and the runner (the owner: "unexpected skipping sounds bad"):
until then a token put into a subnet's port by addressing the subnet
skipped whatever route the outer net draws to that port.

**How a way in is drawn** (2026-11-28, both renderers): a port is one
dotted ring, `style="filled,dotted"`, where it had a second ring that
looked like a place nested inside a place, and only a nested net is to
look nested. The marks stay light so that a firing and tokens moving catch
the eye; making ports stand out more is to be a visualiser's option.

**Who is outside.** A transition function, guard or key function of a
transition of the net around it; the program and its drivers; a runner's
requests. **Inside:** the functions, guards and keys of its own
transitions; the commands of its own controls while `Net::press` applies
them; the tokens its definition starts it with (seeds, a template's
tokens); and the engine's own moves (a firing's outputs, a failed firing's
restore, a deep step's inner firings). A write at a window from outside is
judged by the holding net's rule first; this is the strict, literal
reading the owner asked for. A transition function writes at no window of a
net it holds: the subnet is a net inside the one it holds.

**Knobs stay with the program.** Setting a parameter, a switch or a
stepping rule, firing, pressing a control, importing a marking and
draining events stay with the program, its drivers and the runner,
whatever the net, and are never a transition function's on a net it holds:
it holds a carried net only as `CarriedNet`, a `&Net`, so the compiler
refuses it all of them. The override exposes the places, not the controls.
Whole-state acts (importing a marking, restoring, duplicating, rebuilding
as a reset, saving) stay allowed for the program, but for an import into a
shielded net: they replace the state as a whole, and are how a save is
loaded.

**How it is held.** The check is on the net itself, in every public method
that writes a token, whoever calls. A transition function is told apart
from the program by a mark on the nets it holds, made at the launch and
lapsing as landing begins, per firing and with no global state; a scope on
an encapsulated net lends its nets a shield that lapses when the scope
ends, however it ends. Every write to a place goes through a `Net` or
`CarriedNet` method, so the rule holds in full here; Python can enforce it
only through its library's own functions and the runner, with a
before-and-after check for a transition function.

**What Rust cannot hold the same way.** A transition function that writes a
net no arc handed it (one it built, or reached through a captured
`Arc<Mutex<Net>>`) and meets a shield has no hold to record the refusal
on, there being no global state: it fails its firing only if it passes the
error on, as the program would. Nor can the compiler close interior
mutability inside a token or a closure's captured state to a guard, a key
function, a priority or a selector, which are handed `&T` or `&Net`; and a
placement function, given the result by value, can change a net the
transition function built into it, which Python refuses.

## 7. Failure semantics

`rules/firing.md` ("Failure", "Tries") states what a failed firing does;
`dev-docs/failurerules.md` holds the reasons.

- **Expected outcomes are data.** Route a token to an error place via a
  routed enum or a positional `Option` return.
- **Unexpected failures return `Err`** from the transition function,
  erased to `Arc<dyn Error + Send + Sync>` in `FiringFailed::error`, so
  that `FiringFailed` is `Clone`.
- **Panics are caught** in the one place a transition function is called,
  and in its placement function's, and become a failure whose error is
  `Panicked`. Under `panic = "abort"` the process dies, as the user chose.
- **A take lends.** The engine keeps a taken token in its place's keeping,
  not counted, listed or bound again while its firing is in flight,
  written back by a save where it stood, and put back there by a failure.
  The transition function is handed `Lent<T>` and reads it through
  `Deref`, never `&mut T`. To send a token on as it is, it returns
  `lent.pass_on()` along an output arc that declares `passing_on` that
  input arc: back to its own place it keeps its position, elsewhere in its
  net it is the newest with the id it had, and through a port into another
  net it takes an id of that net. A loan is passed on once, which the
  compiler checks.
- **Every arc that changes a token takes it** (2026-12-05, when the mutate
  arc went): a function that changes a token's data takes it and puts a
  new token back; one that only writes into the nets a token carries takes
  it with its reach and passes it on. No transition function holds `&mut`
  to anything in a place, and no firing sends `Mutated`. A token that
  carries nets is lent as any other; its function reads each net through
  `CarriedNet`, and `carry_on(token)` lands a new token built round
  `Net::stand_in()`s with the real nets swapped in once every check has
  passed.
- **A failed firing always has its tokens.** Every token it took is back
  where it was, with its id, and every net it reached as it was, before
  the `Failed` event; nothing is cloned for it. `kind` says which function
  failed, or what else ended the firing.
- **Nothing is lost** (decided 2026-12-19, as in the Python library). A
  limit or a cancel that ends a firing sets its kind and leads its
  message, else the first failure does, and what failed after it (the
  function's own failure, a refused write before it, the try a failing
  wait followed) is told after it (`FiringFailed::later`), never dropped.
- **Landing is all or nothing.** Every output and every write into a net
  the transition function reaches is checked, keys included, before any
  token lands, so the net stays consistent after any failure: the
  transition not in flight, nothing landed.
- **Guards, filters, key functions and priorities are handed `&T`.**
  Changing a token through interior mutability there is bad practice and
  at the designer's own risk: nothing undoes it.
- **A failure stops a run** (§13), a cancel and a failure that switches its
  transition off excepted.
- **A dropped firing is a failed firing.** A firing the library's own
  handle drops without landing is ended as cancelled at the net's next
  call that launches, lands, waits or cancels, so nothing is stranded in
  flight. A public `Firing` dropped changes nothing: its firing lands all
  the same.

Error types use `thiserror` and are `#[non_exhaustive]`: `BuildError`
from `build`, `NetError` for misuse and refusals (wrapping `FiringFailed`
transparently, so `?` on an outcome gives a `NetError`), `StepError` and
`DriverError` for steps and runs, `CommandError` for external input,
`TemplateError` with `serde`. A rejected command or import changes nothing
and emits nothing.

**Names in errors (decided 2026-09-20).** An error escapes the scope where
the net lives: a `?` in `main` prints the message and exits, and by then an
id is useless to the person reading the log. So a runtime error about a
thing that *exists* carries its name beside its id: the name goes in the
message, the id stays as the field a program matches on. A not-found error
carries the id alone, since there is no name. `BuildError` carries names
only. Events carry ids only: they are for programs, and the net is alive
when they are read. A caller that names nets its own way, as the runner
does by nested id, takes the words of `NetError::message_naming` and
`Net::drain_events_naming`, which spell no id of the library's.

## 8. Observation

Two channels with different jobs, and the net itself. A firing reserved or
in flight is kept on its transition, with its id, tokens and times, until
it lands or fails, and every reader reads it there (`firings_in_flight`,
`firings_reserved`): a fact that has a home on the net goes there, not
into a channel per reader, so a heartbeat can say which transition has
run for fifteen minutes.

### 8.1 Events and observation

An event is one change to a net, so updates for a visualiser are
O(changes), never O(state). A net builds an event only while something
observes it, and never makes text for one otherwise; its `state_counter`
and its counts move either way.

- **An observer** (`net.observe(f)`) is called once per event, in order,
  within the call that makes the change and on its thread, never on a
  transition function's, with the way down and the net it happened in.
  It hears the nets inside too unless asked not to.
- **The record** (`net.record_events(true)`) keeps the events until
  `drain_events` reads them. Off unless asked.
- A net inside another is reached only through the net around it, which
  lends it its observers for as long as it reaches in. Nothing global is
  kept, and a net lent nothing pays nothing.

Every firing logs `Launched` and then `Landed` or `Failed`, and before them
`Reserved` when its transition waits for its launch; the events share its
`FiringId`. A net counts its firings from 1 and never reuses an id; each
inner net has its own count, and `Net::continue_firing_ids` carries a
count on to a net rebuilt in another's place, as a runner's `reset` does.
`Resynced` is Python's event for a change not told as events: an import
emits it once, and a view then reads the marking again.

### 8.2 Read API

The read API (`places`, `transitions`, `arcs`, `topology`, `tokens`,
`label`, `json`, `transition_statuses` and the rest; the crate docs list
it) reads the live net. `Snapshot` is the marking, the switches, the
in-flight set, the parameters and the counters cloned into an owned
`Send + Sync + Clone` value with the same read API names. It is *not* a
`Net`, and cannot be: guards and priorities are closures that cannot be
cloned, and the tokens a firing in flight took are not in the net at all;
a what-if copy is a rebuild from the builder or `duplicate`. What it is
for: a renderer on another thread owns a consistent copy while the driver
keeps `&mut Net`, and a test keeps the state at one moment to compare with
another.

### 8.3 Keys, queries and the index

**Built 2026-10-09**, kinds and filters as functions since 2026-12-02. A
place may derive **keys** from each of its tokens, each by a function the
net's author writes, so that "every bird" is a question the net can
answer: a process asks for the tokens a filter lets through, and a viewer
filters what it draws by them and makes its tabs from the values one key
takes. The example is `petritype/examples/wildlife.rs`, species across
habitats, also the conformance net `wildlife`.

- **A key's kind is read off its function's return type**, a sealed
  `KeyType`: a string, a whole number, a boolean or a number with a
  fraction, or an `Option` of one, so it cannot be written wrong. The
  names and kinds are known before any token exists, because a reader needs
  them first (a viewer's filter bar, the protocol's `keys`). `u64`,
  `usize` and `f32` are not key types, each a compile error.
- **A key with a fraction is compared by order only**, since equality
  between fractions gives wrong answers, and one that is not finite is
  refused where its token would land, so no token lies in a place with a
  key nobody can read.
- **A key that may be absent.** A missing key equals nothing and has no
  order: `not_equal` accepts the token, the other comparisons reject it,
  `absent` and `present` select by it. Not taken: a stand-in value, which
  shows as if it were real, and every comparison rejecting a missing key,
  under which "is 3" and "is not 3" would leave a token to neither.
- **Keys are worked out as a token lands and kept beside it** in its
  place's queue (2026-12-21, `rules/nets-and-tokens.md` 9), so a key
  function is asked once of a token: every filter, query, listing and
  move reads the kept values. A replace works them out again, and so does
  a call that changed a net the token carries, once, as it ends (or its
  first read of them before that). A key function should be pure and
  should not panic: it runs inside the net's bookkeeping.
- **A filter is a function of one token** (2026-12-02; the reasons are in
  `dev-docs/API_MODEL.md`, "What a net's own code may read"): the standard
  ones are data a caller with no registered code can send, a designer's is
  a named closure. What a filter cannot ask of a place is refused, never
  answered with a quiet no, at build on an arc and in a query when asked: a
  transition that can never fire is cheaper refused at build than found by
  watching a net that does not move.
- **The index** is what lets a query cost what it finds: per key name, per
  value, the ordered set of tokens holding it. A query or an arc whose
  filter asks keys for equality starts from the value the fewest tokens
  hold, so an arc whose equalities are rare on a long place costs the
  matches it tries, not the place's length. It is kept at every point a
  token enters a place, leaves one or changes in it, and never saved; the
  crate's tests compare it with one rebuilt from the marking after every
  kind of change. A snapshot has no index and scans. Python has no index:
  this is the Rust side's performance measure.
- **An arc with a filter** takes the oldest token its filter accepts
  wherever it stands, and every other token stays where it was, under its
  id. It replaced the pattern of taking a whole place, choosing in the
  function and putting the rest back under fresh ids, a viewer
  re-animating every one.
- **Choosing by another input** ("the unit this order names") is the
  standard guard `Guard::same_key` (2026-12-03): the later arc's token is
  looked up through the index by the value of the earlier arc's, and an
  order whose unit is not there waits without holding back the orders
  behind it. It replaced taking every unit and putting each back.

### 8.4 Read arcs

**2026-11-23**, built with the Python library. A read arc and a survey arc
lend the transition function tokens to look at without taking or copying
them: no token leaves its place, no id changes, and a `Failed` puts none
back. So they ask no `Clone` of the token type, and read a no-clone place
or a place of net-carrying tokens, whose nets keep their ids. The launch
takes a share of each token read, which goes back as the firing lands or
fails, and the function cannot change what it is lent. A token being read
is in use: an arc that takes passes it over, a reset arc waits, and
`remove`, `replace`, `set_tokens` and `nested_scope` refuse it. A read arc
may share its place with other arcs of its transition (§4.4), and with
the inhibitor arc they are the arcs that take nothing, so neither counts
in the opt-in checks.

### 8.5 Ports on a token's net, and the reach an arc declares

**2026-11-23**, enforced since 2026-11-28 (§6.9). A net a token carries may
mark ports as any net may, and shows them on the wire.

- **No declaration on the place of nets.** A place whose tokens carry nets
  does not say which ports they offer: the nets arrive with their tokens
  at run time and may differ, each shows its own ports, and the arc's
  reach is the outer net's statement of what it uses. A declaration on the
  place would be a second statement of the same thing, true of the nets
  the author had in mind and checked against none.
- **The reach is on an arc that takes** (`TakeArc`, `ResetArc`, a take
  with a list): only a transition function that took a token writes into
  its nets, and on any other arc `.reaching` does not compile. An entry, a
  `Reach`, names every place the function changes in a carried net, with
  what it puts in an output arc's words and what it removes in an input
  arc's (`dev-docs/reachrules.md`); an entry that states no removal lets
  the function remove nothing, and one that states a removal alone lets it
  put nothing.
- **The names are an upper bound.** A name the token's net does not have
  is found out nowhere, the nets arriving at run time, and is no error. The
  build refuses only what can never be right.
- **Room.** A most at a place with a capacity is reserved in the taken
  token's net, and a token whose net lacks the room, or holds too few
  tokens to remove the least, is passed over as one a filter refuses; the
  room reserved is the most less the least removed, so a full place's
  token is swapped in one firing.

## 9. External input

In-process input is plain methods (`put`, `extend`, `set_tokens`,
`remove`, `take`, `replace`, `switch_on`, `switch_off`, `set_param`), and
`&mut Net` guarantees a single writer. Input may arrive whenever the caller
holds `&mut Net`, including while firings are in flight.

For input crossing a thread or coming from an untyped UI, a `Command` is
built typed and travels erased, and `net.apply(cmd)` is the one runtime
`TypeId` check in the engine.

- A command carries a bare `PlaceId`, no `NetId` stamp: it is meant to
  cross a boundary where the stamp means nothing, and the `TypeId` check
  is the guard.
- `apply` is **atomic**: every token is checked against the place's type
  before anything is written or cleared, so a rejected command changes
  nothing and emits nothing. The typed methods and `apply` share one
  erased path, so the two cannot drift.
- Channels between a UI thread and the driver are the caller's concern; a
  driver drains one in `run_indefinitely`'s `each_round`, and the sender
  wakes the run with its `RunSignal`.
- With `serde`, `JsonCommand` is the wire form, naming places and
  transitions **by name**, what a UI author or a saved file knows, stable
  across declaration-order changes.
- **A whole marking** goes out with `export_marking`, every place in name
  order so the same marking always prints the same text, and comes back
  with `import_marking`, a wholesale replacement checked whole first, one
  `Resynced` and nothing per token. Token ids are not preserved: each
  token gets a fresh id (an id-preserving import is open, §17).

## 10. Parameters

Python's `kwargs` injected run-varying values (tuning constants, say) into
a transition, changeable at run time, without adding places to the diagram. Here a transition asks for a named parameter with
`Param::<T>::named(name)`, a non-arc input beside its arcs, and `build()`
refuses to build until every parameter asked for has a value of its type.
A parameter no transition asks for is allowed: a value for a guard, a
filter or a reader.

- **Found by name** since 2026-12-02 (by type until then), so that a
  standard filter can name one and both libraries find it alike; one value
  per name, so two of one type need no newtypes.
- **The transition function receives a clone**, taken at launch: the
  function may run off-thread and cannot borrow the net, and a firing in
  flight keeps the value it was given.
- **Data that a save keeps** (decided 2026-12-24), so that no save fails,
  or loses a value unseen, because of a parameter: with the `serde` feature
  the bound is serde's, and a value that is not written as JSON and read
  back as itself is refused as the net is built and at every set. Without it
  nothing is saved, so nothing is asked. A live thing, a connection say, is
  made by a transition function from details held in parameters; a secret is
  no parameter's value, since a parameter is saved and shown.
- **No `Debug` bound**: a visualiser is told the name and the type name
  only.
- **Not an arc and not a node**: excluded from `arcs()` and the opt-in
  checks; `TransitionInfo` lists each transition's parameters so a
  renderer can badge it.

Closures may also simply capture values. That is plain Rust, not a
feature: the net knows nothing about captured values, they cannot be
changed or observed, and the dependency is invisible. Fine for a fixed
database handle; prefer `Param` for anything that varies per run or that a
reader of the net should know about.

## 11. Runtime changes

- **The switch** is in the net, not the driver: it decides whether a
  transition is enabled, visualisers read it from the net, and every
  driver honours it.
- **Topology editing** is not built but is not precluded: ids are never
  reused, `topology_counter` exists, `Firing` does not borrow the net, and
  landing validates its targets. An `add_place::<T>()` later returns a
  fresh `PlaceRef<T>` and keeps compile-time arc checking.

## 12. Build-time checks

`NetBuilder::build() -> Result<Net, BuildError>`. The builder's per-node
options stay infallible and record what is wrong; `build` reports every
fault at once, in the order declared, the first with the others in its
`also`. `BuildError`'s variants say what each check refuses: a
declaration no firing could keep is refused here rather than found by
watching a net that never moves. What the types carry needs no check:
arcs against parameter types, positional return types and counts, a
non-unit return with no output arcs, seeded token types, a placement's arc
types.

Opt-in, a static termination proof together, each alone proving less:

- `b.assert_acyclic()`: no cycle through the input arcs that always take
  a token (a take arc, a reset arc with a least) and the output arcs; arcs
  that take nothing, and a reset arc with no least, which may take
  nothing, are left out so the proof does not lean on them. A subnet place
  is followed through its ports, so a cycle through a subnet is found.
- `b.assert_no_source_transitions()`: every transition has an input arc
  that always takes a token, so a transition whose only take is a reset
  arc with no least, which fires for ever on an empty place, is refused.

## 13. Drivers

Thin loops over the net's own firing, in `petritype::drivers`:
`Mode::Sequential` an unnamed `fire` waited for, in a loop; the concurrent
modes each net's maximal `step`. The module docs of `drivers` state the
rounds. A run takes over the firings already in flight on its net and
lands them, and a failure anywhere in the tree while it goes ends it,
whoever launched the firing, a cancel excepted.

- `run` goes until quiescent or a limit; `quiesced == false` means work
  may remain or the run went as far as it could. The summary says why it
  ended, `ended_because` and every one of its `reasons`, and names
  everything it waits for, `waits_for`; `waiting` is the first of that, as
  one answer. A run at its limit, or stopped, asks no function to say so.
  It subsumes Python's `execute_graph`, `Runner.run` and
  `run_to_completion`, which differed only in limits and return type.
- **Limits are per call and count launches**, failures included. `Limits`
  is a plain `Copy` argument, so no half-spent fuse is carried from one
  call to the next. The fuse raises `TooManyFirings` before the offending firing
  consumes anything.
- **A failure stops the run** with the first one. There is no policy to
  switch off or go on, since a failed firing's tokens are back and it
  would fire again; a transition that declares `switched_off_when_failed`
  is the designer's way to go on.
- `run_indefinitely` is the real-time regime: it never stops because
  nothing is enabled, and ends at the first round after its `RunSignal` is
  stopped. `each_round` gets `&mut Net`, where the caller drains its own
  input channel or applies commands: the driver stays channel-agnostic,
  which is why there is no `inbox` parameter. A round that changed nothing
  waits for a function's return, a wake, a time-out or the stop, never for
  a fixed time.
- **Workers.** The concurrent modes run transition functions on worker
  threads, `std` only, reused, each idle one waiting on a channel of its
  own, so none waits for a worker. They are threads of their own, not of a
  scope, so that a run ends while a function abandoned at its limit runs
  on. The thread limit is a variant of `Mode` rather than a field of
  `Limits` because `run_indefinitely` takes no `Limits`.
- **A driver never returns with anything in flight**, on the error and
  panic paths included: it stops launching, then lands every completion it
  is owed, and a panic of the net's own code goes on with `resume_unwind`
  only after. The launch takes all its tokens or none: it reads the net and
  runs every `Clone`, and any key function, it needs before anything
  moves.

**Deep concurrent firing** (0.4.0). Asked for by programs whose inner nets
are many and alike, a game's characters or a room's machines, whose
transition functions queued behind one another on the driver's thread
while the outer net's ran in parallel. Each pass of the concurrent driver
goes over the whole tree, every net launching its own sweep within the
tree's one thread limit, a firing landed in its net by its way down.

- **The rules order launches** (§6.6), and make no net wait for a function
  that is running (`rules/nets-inside-nets.md` 23): the nets of a band go
  together, and a later band launches only where the earlier ones have
  launched nothing in that round.
- **Busy tokens.** A token one of whose nets has a firing in flight, at
  any depth, is busy until every one has landed: an arc that takes or reads
  passes it over, and a reset arc waits until none is busy. This keeps a
  net with a firing in flight out of a reader's hands and those of a
  transition function that would use it up or change it. An arc that only
  passes its tokens on takes it (`rules/enabling.md` 8): nothing lands in
  the net meanwhile, and the run finds the way to it anew.
- **A waiting transition holds the nets of its tokens still**: one firable
  but for busy tokens holds the nets of every token its oldest binding
  would use, so nothing new launches inside them until it has had its
  turn. Why: without the hold, a reset arc on a take-turns or outer-first
  place whose nets never come to rest by themselves found a token busy at
  every sweep and waited for as long as they ran, where the sequential
  driver fires it between their steps. The hold lapses once the
  transition has been offered, chosen or not, so a selector that never
  chooses it slows those nets and never stops them for good. A step works
  its holds out as it makes its first offer and again after its last launch
  (`rules/nets-inside-nets.md` 21): the first alone would miss a transition
  that comes to wait in the step, and the last alone one that waits as a
  failure ends it. A net with no arc that takes or reads at a place of nets
  does no work for it, which its build knows; another asks only the
  transitions with such an arc, once it holds a net or one inside it has a
  firing in flight, from the answers it keeps (`Net::update_holds`).
- **Considered and not done.** Letting a reset arc take the tokens that are not busy:
  it took part of its place, which is not what it draws. Holding, of a
  transition with two such places, only the one whose tokens are busy: the
  other's nets could keep it waiting in turn. Keeping a hold past an offer
  the selector declined: a selector that never chooses the transition
  would stop those nets for good. Limiting a ring member's turn to one
  launch: every net would then wait for every other's landings. A lock per
  inner net or per token: a launch takes its tokens at once on the
  driver's thread, which is the whole of the conflict resolution. A switch
  back to the old inline stepping: `ConcurrentWith { threads: MIN }` keeps
  the functions from overlapping and `Sequential` keeps a fixed order.

## 14. Crate layout

Cargo workspace, edition 2024; the minimum supported Rust is the
`rust-version` in `Cargo.toml`, which CI checks. The stored compiler errors
(`petritype/tests/ui/*.stderr`) follow the current stable compiler, and are
recorded again when it changes.

| crate | contents | deps |
|---|---|---|
| `petritype` | builder, `Net`, events, checks, drivers, commands, snapshots | `petritype-derive`, `thiserror`, `log`; feature `serde` adds `serde`, `serde_json`; feature `tokio` a spawner for a Tokio runtime; `web-time` on `wasm32` |
| `petritype-derive` | `#[derive(Routed)]`, `#[derive(Inputs)]` and `#[derive(Outputs)]`, re-exported by `petritype` | `syn` 2, `quote`, `proc-macro2` |
| `petritype-dot` | Graphviz DOT text of a `Net` or a `Snapshot` | `petritype` |
| `petritype-layout` | the layered layout: ranks, orders, groups, ghosted hubs, subnet places as boxes holding their ports, in its own `Point` and `Bounds`, so that a renderer that is not Bevy can share it | `petritype` |
| `petritype-activity` | the activity model behind a viewer's thumbnail, its record over time and an event log, each with a player | `petritype`, `petritype-layout`; feature `serde` |
| `petritype-runner` | turns a user's binary into a net process speaking the shared protocol (§19.3) | `petritype` with `serde`, `serde_json`, `rustix` on Unix |

The Bevy visualiser is a repository of its own (§15).

`petritype-dot` renders through a `DotSource` trait implemented for `Net`
and `Snapshot` (a render thread can own a snapshot) and is a pure function
of source and style; it mirrors the Python renderer, where a rule says
what is drawn. The examples live in `petritype/examples/` as cargo
examples with `test = true`, so `cargo test` runs their assertions and
`cargo run --example` shows them; they draw their nets with
`petritype-dot`, a path-only dev-dependency of `petritype`, a cycle cargo
permits and strips at publish. Quickstart, parcel distribution, match-up
tokens, web scrape and execution modes port the Python acceptance set;
where the Python was perpetual or random the port is finite and
deterministic. Several keep their net in a file of its own
that the runner's example includes as a conformance net of the protocol
(`parcel_distribution`, `transit`, `wildlife`, `shop`, `traffic_light`,
`levels`); `dev-docs/EXAMPLE_COVERAGE.md` says which mechanics each shows.

Names: the crate is `petritype`, the repository `petritype-rs` (decided
2026-09-20). Same-name packages across PyPI and crates.io are the norm, an
`-rs` suffix is discouraged on crates.io and would land in every import
path, and the repository name already tells the two projects apart.

## 15. Bevy adapter

**Decided 2026-09-20.** The Bevy visualiser is a separate repository, not a
workspace member: Bevy compiles in minutes and releases every few months,
and the core must not pay for either. It reads a net in process through
the read API, `record_events` and `drain_events`, re-reading the topology
when `topology_counter` moves, or a net process over the protocol (§19),
and its own design document has the rest. The view never writes to the
net except through commands and control presses, so every change it makes
is an ordinary event.

## 16. Rust features used, and why

| problem | feature |
|---|---|
| heterogeneous typed places in one net | `Arc<dyn Any + Send + Sync>` storage + `TypeId`; typed handle `PlaceRef<T>` with `PhantomData<fn() -> T>` |
| per-type helpers without trait objects on tokens | monomorphised generic fns coerced to `fn` pointers, stored in the place's vtable |
| transition functions of any arity in one list | trait over tuples, `macro_rules!` impls for arity 0..=16 (as Bevy's `IntoSystem` and axum's handlers, which stop there too) |
| `Lent<T>`, `&T` and `Vec<&T>` parameters lent by take, read and survey arcs | generic associated type `type Arg<'a>` on `ArcSealed` |
| readable mismatch errors | `#[diagnostic::on_unimplemented]` |
| a transition function may return plain or `Result` | trait `IntoOutcome<Outputs, Marker>` over the return type; marker tags keep the impls from overlapping, as Bevy's `IntoSystem<Marker>` |
| a return position, or a named output field, may hold one / maybe one / many | trait `IntoTokens<T>` for `T`, `Option<T>`, `Vec<T>`; `Accepts<V>` over it for a field |
| routing by payload type without runtime reflection | trait `RoutedOutput` (`describe` lists `TypeId`s, `emit` pushes into a sink); the table resolved from types at `transition()`, problems reported at `build()`. Cost of marker-based form selection: a return type that fits neither form is blamed on `IntoOutcome`, whose notes therefore describe both forms |
| one input position wiring several arcs | `ArcSealed::describe` appends to a list and `extract` takes from a cursor over the erased inputs; everything after the builder sees the flat list |
| a function's inputs and outputs wired by field name, its structs free of places and arcs | `#[derive(Inputs)]` / `#[derive(Outputs)]` generate a struct of arcs with one type parameter per field, bounded by `Reads<V>` / `Accepts<V>`, the bound spanned at the field so that a wrong arc is reported against it |
| a borrowed field filled for one call | `Reads<&T>` and `Reads<Lent<'_, T>>` for any lifetime, and the hidden `Extract<'a, V>` asked for `for<'a>`, which ties the field's lifetime to the cursor's; stable, no `unsafe` |
| derived impls of sealed engine traits from another crate | a hidden public module, `petritype::wiring`, the seal's one opening, as `petritype::routing` is public for `Routed` |
| a named return beside the positional and routed ones | marker `Named`; the routed impl asks for a tuple of outputs, so a type deriving both `Routed` and `Outputs` is never ambiguous |
| an arc declared in one expression, named once | `new(place)`, chainable methods by value, and `named(name)` last, which wraps the arc in a `NamedArc`: only a `NamedArc` is an input of a tuple, and only an arc without a name fills a field of a wiring |
| transition functions on other threads | `Send + 'static` bounds; a firing's shares always `Send`; a thread started at launch, or a driver's reused worker |
| async transition functions on any executor | a `Send` future handed to the program's `Spawner`, holding owned loans; no executor in the core |
| no aliasing between tokens | ownership and moves; `Clone` explicit; `Arc` for sharing; `Arc::make_mut` for copy-on-write |
| forbid unsafe sharing | `Send + Sync` bounds reject `Rc`, `RefCell`, `Cell` |
| single writer | `&mut Net` |
| forward-compatible enums | `#[non_exhaustive]` on `Event` and errors |
| surviving user panics | `std::panic::catch_unwind` + `AssertUnwindSafe` |
| finding the nets inside a token whose type the net has forgotten | trait `Nested`; `T::nets` / `T::nets_mut` monomorphised into the vtable as `fn` pointers |
| an event inside an event inside an event | `Box<Event>` in `Event::Nested`: one level per box, depth unbounded |
| a key's kind that cannot be written wrong | one typed function per key, `Fn(&T) -> K` with `K` a sealed `KeyType` whose kind is a constant |
| a key with a fraction in a hashed, ordered index | `Eq`, `Hash` and `Ord` on `KeyValue` written by hand, `-0.0` as `0.0`, through `f64::total_cmp` |
| a query that costs what it finds, in place then token order | an index of `HashMap<KeyValue, BTreeSet<(PlaceId, TokenId)>>` per key name, kept by the net |
| a filter on an arc without losing `Copy` on the arc's kind | the filter beside the kind, in a parallel list |
| FIFO places | `VecDeque` |

## 17. Open questions

Planned work is in `dev-docs/API_BUILD_PLAN.md` (the binding function,
quantitative places, nets inside nets, definitions, operations and the
release) and later wishes in `dev-docs/FUTURE.md`. Open here:

- **`Broadcast(value)`**, cloning a value into every output place of its
  type: deferred until asked for.
- **An id-preserving import** of a marking.
- **Returning a token to the front of a place** from a transition
  function.
- **Inner firings in flight like any other** (stage 6): an inner firing of
  a deep step runs within its call, and the runner answers nothing else
  while its function runs (§19.3.5).
- **Interop follow-ups**, deferred until a user asks: parameter lists for
  `describe` derived from a schema crate rather than written by hand;
  serving a net process's run concurrently, where a running net takes one
  turn at a time; a stdout guard where there are no file descriptors, where
  the runner shares stdout with transition functions today.
- **A reusable worker pool** shared between runs.
- **Topology editing at run time** (§11).

## 18. Implementation plan

Built: slices 1 to 23 (2026-09 to 2026-10, each with its tests), then the
first stages of the API model shared with the Python library (names,
arcs, firing, timed transitions, a place's limits), and async functions;
`dev-docs/API_BUILD_PLAN.md` holds what is left. The tests in
`petritype/tests/` are named by the mechanic they test. Three changes that
no plan numbered keep their reasons here:

- **2026-10-10: the `transit` example runs its own journey.** Stepped in
  the viewer with nothing switched off, the city boarded its passengers
  and alighted them again for ever, and no cabin fired once; an acceptance
  script had hidden it by firing transitions by hand. An example shows a
  net that runs its process correctly on its own, not a net and a script
  that makes it work, so a vehicle's state became what the Petri net idiom
  makes it: one token per door in `Doors Open` or `Doors Closed`. As two
  places the phase is where the tokens are, each change of phase is an
  arrow, and more doors are more tokens, where a phase as a word in one
  token drew as one token with a loop on it.
- **2026-10-16: the shop surveys, the traffic light resets.** Decided by
  the owner: the shop mixed two mechanics and emptying the promotions read
  badly, so the shop keeps its survey and a new example, the traffic
  light, shows the reset arc. Its light is one place whose one token is
  the colour, since three places and four transitions would make a junction
  of several lights unreadable.
- **2026-10-16: net-declared controls and token styles.** A net declares,
  as data, the buttons it wants and how its tokens look; a viewer renders
  that with widgets it already has and never names a net; and a press runs
  code written beside the net, in the net's language, so its every effect
  is an ordinary event. Since 2026-12-13 that code is a function that reads
  the net and gives one `Command` or none, which the net applies whole or
  refuses whole, as Python does: a press cannot leave half its writes
  behind. The net carries its controls, where Python keeps its control map
  off the net, because the `Net` is what a runner's factory and a viewer
  both hand over. A style is a fill for now; a glyph and an image join it
  later, which is why `Style` is `#[non_exhaustive]`.

## 19. Interop: one protocol, two runtimes, two viewers

**Decided 2026-10-03.** A net can run on the Python library or on this
crate, behind the same host, and be watched in either viewer. A net is
written in one language, its transition functions are code, so "mix and
match" means choosing the runtime per net and the viewer per session; a
net never moves between languages. What makes it work is one protocol,
specified once in the Python repository:
[`../petritype/PROTOCOL.md`](../petritype/PROTOCOL.md)
(<https://github.com/olenive/petritype/blob/main/PROTOCOL.md>). A net
process speaks it as newline-delimited JSON on stdin and stdout. This
section is the Rust side only and does not restate the shapes.

- **The protocol lives in the Python library**, as its optional
  `petritype.runner` module, because any viewer can then host a Python net
  by spawning it, with no server. This crate conforms to that spec; the
  shared transcripts are its acceptance tests.
- **Layout belongs to the viewer.** The protocol carries topology and
  optional position hints. No runner computes coordinates.
- **A Rust net is shipped as a built binary** that a host spawns, so no
  Rust toolchain is needed where nets run.
- **Python adopts this crate's model of identity**: monotonic token ids
  that are never reused, and the tokens taken and produced per firing.

### 19.1 Mapping onto §8 and §9

The runner reads the net through the library's public interface alone,
and `translate` turns its ids into the wire's names: a place, transition
or arc by name, a port by the pair of its subnet place and its name, a
token's id as a string, an inner net by its path or nested id. The
runner owns the `Net` on one thread and is its only writer, §9's
single-writer rule unchanged; a transition function holds no borrow of the
net, so every request is answered from the live net while functions run,
without `snapshot()`.

### 19.2 Additive work in the core

The core gained what a reader of a remote net needs and nothing of the
wire: an owned `Topology` (shape only, `Serialize` with `serde`), the
untruncated `Debug` text of a token, `Serialize` on events and arcs in
their id form for logs and tests, and the public id constructors (§4.1).
The protocol's own shapes, keyed by names with string token ids, live in
`petritype-runner`: the core's types must not be frozen by a wire format
they do not own.

### 19.3 The `petritype-runner` crate

**Designed and built 2026-10-03.** A library crate in this workspace plus
an example binary. A net's transition functions are the user's code, so the
binary is always the user's own: it lists its nets and hands over to the
crate. No async runtime: the protocol is one line in, some lines out, and
a transition function runs on a thread of its own or as a task of the
spawner its host gives (`main_with_spawner`). The example binary
(`examples/parcel_runner.rs`) carries the conformance nets of PROTOCOL.md
§11, and only those, including the core's example nets by path rather
than copying them. `HostServer` serves a net that a program builds and
fires from its own code to a viewer on the same machine.

#### 19.3.1 What the user writes

`petritype_runner::main([NetEntry::new("name", build), ..])`, each entry a
factory from the load parameters to a built net; `NetEntry::typed`
decodes the parameters first. A factory that panics is `load_failed`.

- **Registry: a plain function table**, passed to `main`. Chosen over a
  `register!` macro collecting entries at link time: no extra dependency,
  no linker behaviour to explain, and the list of nets is visible where
  the binary starts.
- **A factory has the shape of a template** (§6.6): the core's `Templates`
  store factories of the same shape over the same `Params`, so an entry
  can be registered as a template as it is and a template's net loaded as
  an entry.
- `Hosting` gives `describe`'s `mode` and `schedule`, the hints Python's
  `@petri_net` declares. `runtime_version` is the runner crate's version,
  which this workspace keeps the same as the library's.

#### 19.3.2 Three layers, and only the outer one does I/O

1. **`protocol`**: the wire shapes as serde types and the closed set of
   error codes. Nothing here knows about a `Net` (§19.2).
2. **`Owner`**: the state machine, `handle(Input) -> Vec<Outgoing>`, each
   outgoing line already serialised, in the order it must be written. It
   creates no threads, reads every instant from the net's clock and every
   real time from its source, and writes nothing, which is what makes every
   behaviour testable by feeding inputs and reading lines.
3. **`main`**: the stdout guard (a transition function's `println!` goes to
   stderr, not into the protocol stream), a reader thread, a writer thread
   that takes whole batches so nothing splits a request's notifications
   from its response, a heartbeat thread, and a loop that waits for a
   message or the owner's next wake and for nothing else.

#### 19.3.3 What `Loaded` holds besides the net

What the core dropped on purpose (§2) and the wire needs: the topology's
name tables, whether the net runs with its `running_stamp`, one value so
that no line pairs one with an older other, the firings told and not
ended, the answers that wait, the abandoned functions carried over from
the nets replaced, the last enabled sets sent, the log, a record per inner
net, the connection's projection, progress, and the factory and parameters
a `reset` rebuilds from. `marking_stamp`, kept beside the generation, and
`running_stamp` continue across `load` and `reset` and never decrease. The
highest request number applied from each viewer (PROTOCOL.md §6.7) is the
`Owner`'s too, for the last 1000 viewers to have a request applied: a net
replaced must not let an overtaken request through. An owner whose net is a
host program's looks at no number, since the wire drives nothing there.

#### 19.3.4 Translating events

The owner keeps its net's record, and after every core call that can
change the net it writes one notification per event, in order, each
stamped with the `marking_stamp` it raised to, then compares the enabled
sets, and only then writes the response: the protocol's "notifications
before the response". A token's label is its `debug` text cut at the
protocol's 1000 characters, whatever the net's own `label_limit`; an
event the runner does not know becomes `reloaded {reason: "resync"}`.

#### 19.3.5 The firing cycle

PROTOCOL.md §6.3 is the contract. The owner never waits for a transition
function: it launches with `wait: false`, and a function's return wakes the
loop, which lands it with `catch_up`. Nothing polls. It states `load`'s
`threads` once, as it installs the net (`Net::set_thread_limit`), and its
launches state none; the wire's `threads` is the limit in force in the tree
and the library's count, so they change only at a line. A
running net takes one turn at a time, an unnamed `fire`, and a turn that
ended within its call asks the loop for a tick, which the loop holds back
until no request waits, so a `stop` is heard first. An inner firing runs
within its turn's call (§17), so the owner answers nothing else while its
function runs.

#### 19.3.6 Load, reset, shutdown

`load` runs the factory on the owner's thread; on success the old net is
done with (what returned lands, what is in flight is cancelled and told)
and the new net takes on its abandoned functions before `reloaded` and the
answer. `reset` is the same with the same factory, parameters and threads,
carrying the firing count on. `shutdown` answers, then exits; transition
functions still running are abandoned with the process.

#### 19.3.7 Error mapping

`CommandError` and `NetError` map onto the protocol's closed set of codes
in one function with a test per arm (`errors.rs`); anything else is
`internal` with the error's message.

#### 19.3.8 Tests

`Owner` is driven directly, a request fed and the exact lines out
asserted. The shared transcripts in `tests/protocol/`, verbatim copies of
the Python repository's recordings, replay through `Owner` with no
process, every line compared as it is told; they replay again against the
example binary over real pipes with `--net`, and against the Python
repository's originals when it is checked out beside this one. A process
test checks that a `println!` in a transition function arrives on stderr.

#### 19.3.9 Not in this slice

HTTP and server-sent events are a host's to relay: the runner speaks lines
on stdin and stdout, or over a local TCP connection from `HostServer`.
Position hints: nothing in the core produces them. No complete-snapshot
cache, because reads are answered from the live net.

#### 19.3.10 As built, 2026-10-03

Token ids start at 0 here and at 1 in Python; the protocol leaves ids and
the steps of a stamp to the runtime, and shared transcripts mask them. The
crate is `#![forbid(unsafe_code)]`.

#### 19.3.11 Nested nets on the wire, 2026-10-09

An inner net is addressed by its path, a list of steps from the loaded
net, or by its nested id (PROTOCOL.md §12). The runner keeps a record per
inner net, its own stamp, topology, progress, enabled set and
projection, made when the net is first seen and dropped once its id no
longer resolves; stamps are per net. An inner net's events go out in one
`nested` wrapper whatever the depth, the inner notification built as the
outer net's would be.

#### 19.3.12 Keys, queries and the projection on the wire, 2026-10-09

Every question of many tokens is served from the key index
(`Net::query_ids`), so a reader renders only the tokens it writes. A
connection's filter gives each net a projection: a token event the filter
hides is told as `hidden`, so the stamp moves exactly as it would
unfiltered and a filtered client never sees a gap; the set of what was
shown is kept, since a consumed token is gone by the time its event is
read. Where something can come into view without a token event (a
parameter a filter names), the runner compares what the filter keeps now
with what was shown.

#### 19.3.13 The protocol's wording gaps and the engine policies, 2026-10-12

The runner's half of eight wording decisions in PROTOCOL.md, made with the
Python library, and of the engine policies. Among them: a result about an
inner net carries its address; `null` for an optional request field counts
as absence; a parameter decodes by its declared type.

#### 19.3.14 Arcs on empty places on the wire, 2026-10-14

A reset arc with no least and a survey arc go out as declared, and the
runner's `enabled` follows the library's: nothing of its own changed.

#### 19.3.15 Protocol version 2: structured addresses, 2026-11-21

A path is a list of steps, never text, so a name holding `/` or `#` is
addressed as any other; progress is per net.

#### 19.3.16 The stepping rule on the wire, 2026-11-21

Every place that holds nets carries its `stepping`; no request changes one,
and a net injected has the rules its saved form gives.

#### 19.3.17 Subnet places on the wire, 2026-11-21

A subnet is one more inner net, with a record of its own. A port is named
by the pair of its subnet place and its name, a change of a port moves the
stamps of both nets that see it, and each token an event names goes
through the projection of the net whose place it is in.

#### 19.3.18 Groups on the wire, 2026-11-22

Each net's topology lists its own groups and its members' `group`; nothing
else on the wire carries one.

#### 19.3.19 Four more shared transcripts, 2026-11-22

`--net <name>` keeps one net of the binary alone, so that a host can
replay a shared transcript, which pins `describe`, against the binary over
pipes. A failure's text differs by runtime and is masked.

#### 19.3.20 Choosing by another input on the wire

The `same_key` guard (§8.3) is the transition's `guard`; a function the
reader does not know reads as a designer's.

#### 19.3.21 Read arcs on the wire, and readers that do not know a word, 2026-11-23

The protocol types keep a word they do not know as written
(`Does::Other`) and pass over a field of an arc they do not know, so an
older reader reads a topology that carries a newer word or field.

#### 19.3.22 Ports on every net, and an arc's reach on the wire, 2026-11-23

Every net's topology marks its ports, and an arc carries its `reaches`.

#### 19.3.23 Encapsulated nets on the wire, 2026-11-23

An `inject` refused by the rule answers `encapsulated_net`; the runner
needs no check of its own, since it reaches inner nets through the scopes
that shield them. A topology says `exposed` only for a net declared so.

#### 19.3.24 Protocol version 3: the literature's names, 2026-12-01

The wire renamed with the library and nothing else, the first stage of
the API model shared with the Python library.

#### 19.3.25 Arcs and keys as declared, on the wire, 2026-12-02

Every arc carries its name and what it declares, a place its keys with
their kinds, and a filter is one object with `"function"` first. Version 4,
which the next release speaks, carries a transition's `runs` and placement
function, a failure's kind by the function that failed, an abandoned
function's error, what a net waits for, the thread limit as `threads`, and
the stamps of PROTOCOL.md §4, whose §10 lists the differences.

### 19.4 Who spawns it

A host builds the user's cargo package, whose binary calls
`petritype_runner::main`, runs `--describe`, and spawns the binary as it
would `python -m petritype.runner`. A viewer may spawn it too and mirror
it as a remote source, beside an in-process net (§15).

### 19.5 Out of scope

Moving a net between languages; composing across languages (a transition
function in one language running a net in the other) beyond the fact that
such a function could speak the same protocol. The runner does build
for `wasm32-unknown-unknown`, as a viewer in a browser builds it; there a
transition function launches only inline, or async on an executor of the
calling thread.
