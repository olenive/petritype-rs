# petritype-rs

Typed, executable, observable Petri nets in Rust. A port of
[petritype](https://github.com/olenive/petritype) (Python).

Version 0.5.0, an early release, and the API will change. The next release speaks version 4 of the net protocol;
0.5.0 spoke version 3, 0.2.0 version 2 and 0.1.0 version 1.
[`CHANGELOG.md`](https://github.com/olenive/petritype-rs/blob/main/CHANGELOG.md) lists each change and what a
program changes for it. Quantitative places, for the quantitative Petri nets of systems biology, are not built yet.

## Where to read more

- [`rules/`](https://github.com/olenive/petritype-rs/tree/main/rules): how a net behaves, in short numbered rules,
  the same text as the Python library's.
- The API docs: `cargo doc --workspace --no-deps --features serde --open`.
- [`DESIGN.md`](https://github.com/olenive/petritype-rs/blob/main/DESIGN.md): the design's decisions and their
  reasons, and what is still open.
- [`dev-docs/NAMING_CONVENTIONS.md`](https://github.com/olenive/petritype-rs/blob/main/dev-docs/NAMING_CONVENTIONS.md):
  the vocabulary shared with the Python library.
- [`PROTOCOL.md`](https://github.com/olenive/petritype/blob/main/PROTOCOL.md) in the Python repository: the net
  protocol that `petritype-runner` speaks.

## Installation

The crates are not yet on crates.io, so depend on this repository with git:

```toml
[dependencies]
petritype = { git = "https://github.com/olenive/petritype-rs" }
petritype-dot = { git = "https://github.com/olenive/petritype-rs" }   # for the quickstart's drawing
```

Add `features = ["serde"]` for JSON commands and for saving and loading nets, and `"tokio"` for a spawner that runs
async functions on a Tokio runtime.

Rust 1.96 or newer, edition 2024: 1.96 is the minimum supported Rust version, and CI checks the workspace against it.

## Build and test

```sh
cargo test --workspace --features serde
just check   # every gate CI runs; `just` lists the recipes
```

`just` comes from cargo (`cargo install just`) or Homebrew (`brew install just`). The runner's tests also replay
the protocol transcripts shared with the Python runtime: their copies in `petritype-runner/tests/protocol/`, and
the originals from `../petritype/tests/protocol` (the Python repository checked out beside this one) or from the
directory in `PETRITYPE_PROTOCOL_TRANSCRIPTS`; with neither, that second test passes with a note. CI checks out both
repositories side by side.

`just housekeeping` reports free disk space, the size of `target` and the build output an earlier Rust left
there, and newer dependencies; it changes nothing. `just housekeeping-clean` lists that stale build output and
deletes it with `--yes`. Both run `scripts/housekeeping.py` (Python 3.9 or newer), whose `--help` has the options.

## Quickstart

```rust
use petritype::drivers::{self, Limits, Mode};
use petritype::{Lent, NetBuilder, TakeArc};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut b = NetBuilder::new();
    let input = b.place::<i64>("Input");
    let output = b.place::<i64>("Output");
    b.seed(input, [1, 2, 3]);
    b.transition("Double", (TakeArc::new(input).named("input"),), (output.named("output"),), |x: Lent<i64>| (*x * 2,));
    let mut net = b.build()?;

    println!("{}", petritype_dot::dot(&net)); // Graphviz DOT of the net and its marking

    let summary = drivers::run(&mut net, Mode::Sequential, Limits::default())?;
    let doubled: Vec<i64> = net
        .tokens(output.id())
        .filter_map(|(_, value)| value.downcast_ref::<i64>().copied())
        .collect();
    assert_eq!(doubled, [2, 4, 6]);
    assert_eq!(summary.counts.landed, 3);
    Ok(())
}
```

Condensed from `petritype/examples/quickstart.rs` (`cargo run -p petritype --example quickstart`). Every example in
`petritype/examples/` is also a test; parcel distribution, match-up tokens, web scrape and execution modes port the
Python acceptance set.

## Core idea

A Petri net has two kinds of nodes connected by directed arcs: **places** hold tokens of one declared type, and
**transitions** take tokens from input places, run a function and land the results in output places. A transition
is enabled when it is switched on, a binding exists (a choice of tokens for its input arcs that their filters and
its guard accept), its firing fits its places' limits, and fewer of its firings are reserved, in flight or between tries
than its auto-concurrency; it is firable once any delay has passed and nothing of higher priority in its net is firable or in
flight. The tokens across all places are the live state of the system.

In the literature a net whose tokens carry data is a *coloured Petri net*: a token's value is its colour, and the
type a place holds is its colour set. That is what petritype builds, with Rust types as the colour sets, guards as
guards and transition functions in place of arc expressions. A place is a bag kept in order of arrival, and where
several tokens would do the engine takes the oldest, so a run of one firing at a time repeats. What differs is that
the net is run as the program itself, with no state-space analysis. A token that carries a net of its own is what
the literature calls *nets within nets*, or object nets; a place that holds a net of its own is nearest to the
*substitution place* of hierarchical coloured nets. Colour in that sense has nothing to do with the fill a token may
be given for display.

## Arcs

An input arc says what a transition does with a place's tokens, and so what its transition function is handed. Each
is made from its place with `new`, given the rest by chainable methods, and named last with `.named(..)`:

| arc | takes | function parameter | holds its transition back until the place has |
|---|---|---|---|
| `TakeArc::new(orders).named("order")` | the oldest token | `Lent<T>` | a token |
| `TakeArc::new(eggs).list_of(3).named("eggs")` | the 3 oldest | `Vec<Lent<T>>`, oldest first | 3 tokens |
| `ResetArc::new(waiting).named("cars")` | every token, oldest first, maybe none | `Vec<Lent<T>>` | nothing; with `.at_least(n)`, n tokens |
| `ReadArc::new(limit).named("limit")` | nothing: the oldest token, lent to look at | `&T` | a token |
| `ReadArc::new(recipes).list_of(2).named("recipes")` | nothing: the 2 oldest, lent | `Vec<&T>` | 2 tokens |
| `SurveyArc::new(promos).named("promos")` | nothing: every token, lent to look at | `Vec<&T>`, possibly empty | nothing; with `.at_least(n)`, n tokens |
| `InhibitorArc::new(closed).named("closed")` | nothing, and hands the function nothing | none | fewer than 1 token, or than its `.count(n)` |

`.filter(f)` on any of them chooses, or counts, only the tokens a filter accepts ([Keys and
queries](#keys-and-queries)). An inhibitor arc is added on the transition, `.inhibitor(InhibitorArc::new(closed)
.named("closed"))`. An output arc is a place with its name, `invoices.named("invoice")`, and carries exactly one new
token each firing unless it declares otherwise: `count(3)`, `as_many_as("cars")`, a range such as `at_most(1)` or
`at_least(2).at_most(12)`, or `passing_on("cars")` for the tokens that input arc took. A return type that cannot keep
to its arc is refused at build, and a result that does not fails its firing as it lands. Input arcs of one
transition may share a place, each with tokens of its own, and so may output arcs that carry different things.
`rules/arcs.md` has the rules.

A take lends the transition function what it takes, `Lent<T>`, which reads the token and never changes it. The
engine keeps the token while the function runs, so a firing that fails, by an `Err`, a panic or at landing, has
every token back where it was, with its id. To send a token on as it is, the function returns `lent.pass_on()` (or
`cars.pass_on()` for a list) along an arc that declares `passing_on`; a changed token is a new one, so a token with
large data holds it in an `Arc`. A transition function is `Fn` and keeps no state between firings: what it must
remember is a token. A reset arc with no least and a survey arc are for a place a transition only needs to empty,
or to look at, when something is there: a shop prices an order with whatever promotions are running
(`petritype/examples/shop.rs`), and a traffic light lets every car waiting go while it is green
(`petritype/examples/traffic_light.rs`).

```rust
b.transition("Price Order", (TakeArc::new(orders).named("order"), SurveyArc::new(promotions).named("promotions")), (priced.named("priced"), savings.named("savings").at_most_any()),
    |order: Lent<Order>, promotions: Vec<&Promotion>| { /* a receipt, and one saving per promotion that applies, maybe none */ });
```

A transition function's result reaches its output arcs by position (a tuple), by name (a struct deriving
`Outputs`), by type (a routed enum, each payload along the one arc whose place has its type), or through a named
placement function composed onto it, `function.placement_function("route", f)`, which answers a `Placement` of
(output arc, token) pairs for routing that depends on the data. Inputs may be wired by name too:

```rust
#[derive(Inputs)]
pub struct Pricing<'a> { pub order: Lent<'a, Order>, pub promotions: Vec<&'a Promotion> }

#[derive(Outputs)]
pub struct Priced { pub priced: Receipt, pub savings: Vec<Saving> }

pub fn price_order(p: Pricing<'_>) -> Priced { /* knows nothing about places */ }

b.transition(
    "Price Order",
    (PricingArcs { order: TakeArc::new(orders), promotions: SurveyArc::new(promotions) },),
    PricedArcs { priced, savings },
    price_order,
);
```

`PricingArcs` and `PricedArcs` are generated, so one library function serves nets that read its inputs
differently, and a wrong arc is a compile error at its field.

## Keys and queries

A place can declare *keys*: named values that it derives from every token, one function per key. A key is a string,
a whole number, true or false, or a number with a fraction, as the function's return type says; a function that
returns an `Option` gives a key a token may lack.

```rust
b.key(forest, "species", |s: &Species| s.name.clone());   // a String: a string key
b.key(forest, "population", |s: &Species| s.population);  // a u32: a whole number
b.param("crowd", 100);

let birds = net.query(&Query::from(Filter::equal("class", "Bird")))?;   // each match: place, token, keys, label, JSON
let crowded = Query::from(Filter::greater_than("population", Parameter::named("crowd"))).with_prefix("Forest");
let tabs = net.distinct_values("class", None);                          // Bird, Mammal, Reptile, Fish
```

A filter is a function of one token that says yes or no: a standard one (`Filter::equal`, `greater_than`,
`one_of`, `absent`, `all_of` and the rest) compares a key with a value, a net parameter or a set, and
`Filter::function(name, f)` is a designer's own. What a filter cannot ask of a place is refused, saying why. The
net keeps an index of the keys, so a query costs what it finds. An arc with a filter takes the oldest token its
filter accepts, wherever it stands, and every other token stays where it is under its id.
`petritype/examples/wildlife.rs` shows them (`cargo run -p petritype --example wildlife --features serde`).

## Guards, priority and time

A guard is handed, by reference, only the input arcs and net parameters it names, never the net:
`.guard(Guard::function("fits", ("parcel", "van", "margin"), |parcel: &Parcel, van: &Van, margin: &f64| parcel.weight
+ margin <= van.room))`, a list as `&[&T]`, checked at build. `Guard::same_key(("order", "unit"), ("unit", "name"))`
pairs two arcs by a key of each through the index, "the unit this order names", and `Guard::all_of([..])` joins
guards. A priority, a number or `Priority::function(..)`, holds lower transitions back while one of higher priority
is firable or in flight; among the rest the net's selector, `b.selector(Selector::function(..))`, or else its
tie-break picks. `rules/enabling.md` has the rules.

A net goes by one clock, shared down its tree, so that a cadence, a delay or a deadline is part of the net and a test
goes through it in no real time: `Clock::real()`, the default, or `Clock::simulated(start)`, which stands still until
advanced or runs at a `.rate(r)`; real time comes from its source, a `ManualTime` in a test. A cadence or a delay is
a timed transition, firable once due:

```rust
b.clock(Clock::simulated(start));
b.transition("Scrape", (TakeArc::new(pages).named("page"), AskFiring), (out.named("out"),), scrape)
    .timing(Timing::every(Duration::from_secs(2))); // drawn as the row `every 2s`
drivers::run(&mut net, Mode::Sequential, Limits { until: Some(start + Duration::from_secs(8)), ..Limits::default() })?;
```

`after`, `every` and `daily_at` are standard and `Timing::function` a designer's own; the same give a net-time
deadline, `.net_time_deadline(..)`. `petritype/examples/web_scrape.rs` paces its fetches so, and `rules/time.md` has
the rules.

## Running a firing

`net.fire(None)` fires the net's choice, `net.fire(t)` a named transition and `net.step()` a maximal step of the
net's own transitions; each returns at launch, and `net.wait(&[firing])`, `net.catch_up()` or `Launch::WAIT` given to
`fire_with` or `step_with` lands it. `drivers::run` and `drivers::run_indefinitely` run a net in `Mode::Sequential`,
one firing at a time and deterministic, or concurrently. `rules/firing.md` has the rules.

- **Threads.** A transition function runs on a thread of its own unless its transition is `inline` or it is async.
  A tree of nets has one thread limit, 16 until a call states another (`Launch`, `Mode::ConcurrentWith`, or
  `Net::set_thread_limit`, which launches nothing), and a
  call on a thread counts against it, `1 / per_thread` of a thread, until the net records how its firing ended.
  Up to a transition's auto-concurrency of its firings, 1 unless declared, may be reserved, in flight or between tries at once.
- **The real-time limit**, five minutes unless the transition or the net declares one. A firing out of time fails;
  a function on a thread cannot be stopped, so it runs on, abandoned, its result refused, and nothing launches in
  its tree until it returns (`net.abandoned()`).
- **Async functions.** `transition_async` declares a function that returns a `Send` future, handed owned loans
  (`Loan<T>`, `ReadLoan<T>`). It runs on the executor the program gives the outermost net, a `Spawner`, and takes no
  thread; with the `tokio` feature, `net.set_spawner(petritype::tokio::current()?)?`. A stopped async function's
  future is dropped.
- **Firings that wait for their launch.** A transition declared `.waits_for_launch()` reserves its firing, tokens
  held, until `net.launch(id, value)` starts its function or `net.cancel(id)` gives the tokens back.
- **Tries.** `.tries(3)` lets a firing's function be started up to three times, `.wait_between_tries(..)` between
  them, and `.switched_off_when_failed(true)` switches the transition off when a firing of it fails, a cancel
  excepted, and that failure ends no run.
- **Batch firing.** `.batch()`, with `.batch_at_least(n)` and `.batch_at_most(n)`, lets one firing do its transition
  as many times as fit, in one call of its function.
- **A place's limits.** `b.capacity(place, n)` and `b.minimum(place, n)`: a firing reserves room at its first moment,
  its reservation or else its launch, and a transition whose firing would not fit is not enabled (`rules/places.md`).

```rust
b.transition("Fetch", (TakeArc::new(urls).named("url"),), (pages.named("page"),), fetch)
    .auto_concurrency(20) // drawn `×20`
    .per_thread(10)       // drawn `10 per thread`: twenty fetches on two threads
    .real_time_limit(Duration::from_secs(30));
let mut net = b.build()?;
drivers::run(&mut net, Mode::ConcurrentWith { threads: NonZeroUsize::new(2).unwrap() }, Limits::default())?;
```

## Observing a net

`net.observe(|event, way, net| ...)` attaches an observer, called at every change of the net and of the nets inside
it; `net.record_events(true)` keeps the events until `net.drain_events()` reads them. A net that nothing observes
builds no event: only its `state_counter` and its counts move. `net.snapshot()` is an owned copy of the state for a
renderer on another thread.

## Nets inside nets

A token can carry nets of its own: say which, and declare its place with `place_nested`.

```rust
impl Nested for Vehicle {
    fn nets(&self) -> Vec<(&str, &Net)> { vec![("cabin", &self.cabin)] }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> { vec![("cabin", &mut self.cabin)] }
}
let depot = b.place_nested::<Vehicle>("Depot");   // run by `net.fire(None)` and the drivers, read by `net.nested(place, token)`
b.stepping(depot, Stepping::TakeTurns);           // or InnerFirst (the default), OuterFirst, Passive
```

Inner events arrive in the outer record as `Event::Nested`, and the stepping rule of each place says how its nets
take turns beside the outer net. `petritype/examples/transit.rs` is a city of buses and ferries built this way
(`cargo run -p petritype --example transit --features serde`). With `serde`, a net built by a registered template
saves and loads as JSON, inside its token too, and `net.duplicate()` rebuilds a copy.

A *subnet place* holds one net of its own for the whole life of the net around it, which reaches it only through
the places the subnet marks as ports:

```rust
level.port(lobby);                                                     // in the subnet's definition
let level_1 = b.subnet_place("Level 1", templates.build("Level", &Params::new())?);
let lobby_1 = b.port_of::<Hero>(level_1, "Lobby");                      // a PlaceRef<Hero>
```

`petritype/examples/levels.rs` runs a world of two levels built from one template.

Every net is **encapsulated** unless its definition declares it exposed (`b.exposed()`): from outside it, tokens
are put, taken, removed, replaced or set only at its ports, so a drawing shows every way in. A transition function
changes a net its token carries only at the places its arc names in `.reaching([..])`, and the program writes no net
inside an encapsulated net: a token goes in at the encapsulated net's port, and a transition there carries it on. A
write refused is `NetError::EncapsulatedNet`, whose message says how to put it right; `put`, `extend` and
`set_tokens` panic with it, and `try_put` and the rest return it. Parameters, switches, controls and firing stay with
the program on any net.

A *group* is a named set of a net's places and transitions that only drawings read (`b.group`, `b.in_group`,
`.group(..)` on a transition), for a flat net read by its parts: `petritype/examples/hike.rs`.
`rules/nets-inside-nets.md` has the rules for these, and `rules/nets-and-tokens.md` 4 for groups.

## Controls and token styles

A net can declare, as data, how its tokens look and which buttons it wants. A viewer draws them with widgets it
already has; pressing one asks a function written beside the net for one command, which the net applies whole or
refuses whole, so whatever it does is an ordinary event:

```rust
b.styled(light);                                   // Colour: TokenStyle, a fill per colour
b.place_style(light, PlaceStyle::fill_token());    // Light is drawn in its token's fill
b.control(Control::fire("change", "Change", change));
b.control(car);                                    // + Car: a text box on Waiting

net.press("car", Value::Text("Taxi".into()))?;     // an `Added` in Waiting
```

`petritype/examples/traffic_light.rs` presses them after its script.

## Serving a net

`petritype-runner` turns a binary of yours into a net process speaking the net protocol on stdin and stdout, for any
host that spawns it:

```sh
cargo run -p petritype-runner --example parcel_runner -- --describe   # the nets it carries
cargo run -p petritype-runner --example parcel_runner                 # serve them
cargo run -p petritype-runner --example parcel_runner -- --net workshop   # one net alone
```

It reads one JSON request per line, such as `{"id":"1","method":"load","params":{"net":"parcel-distribution"}}`,
and writes its answers and notifications. `--net <name>` carries one net alone, so that `describe` lists only it,
which is how a host replays a shared transcript against the binary.

A program that builds a net and fires it from its own code, a game or a simulation, can let a viewer on the same
machine watch it:

```rust
let mut server = petritype_runner::HostServer::bind("127.0.0.1:7878", "my-net", net)?;
// On every tick of the program:
server.change(|net| net.step())?; // anything a `&mut Net` allows
server.serve(); // let viewers in and answer them; never blocks
```

A viewer connects to the port, speaks the protocol line by line and is told of every change; it cannot change the
net. The server authenticates and encrypts nothing, so bind it to loopback.

## Crates

| crate | what it is |
|---|---|
| `petritype` | the builder, `Net`, events, checks, drivers, commands, snapshots |
| `petritype-derive` | `#[derive(Routed)]`, `#[derive(Inputs)]` and `#[derive(Outputs)]`, re-exported by `petritype` |
| `petritype-dot` | Graphviz DOT text of a `Net` or a `Snapshot` |
| `petritype-layout` | the layered layout of a net in plain `Point`s and `Bounds` any renderer converts |
| `petritype-activity` | a net's activity per place and transition, and the activity thumbnail it lights, with no graphics dependency |
| `petritype-runner` | a net process speaking the shared [net protocol](https://github.com/olenive/petritype/blob/main/PROTOCOL.md), and a server for a net your program owns |

A Bevy visualiser that mirrors a running net is a separate repository, not yet public.

## Licence

MIT. See [LICENSE-MIT](https://github.com/olenive/petritype-rs/blob/main/LICENSE-MIT).
