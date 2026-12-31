# petritype-rs

Typed, executable, observable Petri nets in Rust. A port of [petritype](https://github.com/olenive/petritype) (Python).

Version 0.5.0, an early release, and the API will change. The next release speaks version 4 of the net protocol, and
0.5.0 version 3. [`CHANGELOG.md`](https://github.com/olenive/petritype-rs/blob/main/CHANGELOG.md) says what a program
changes for each release. Quantitative places, those of the Petri nets of systems biology, are not built yet.

## Where to read more

- [`rules/`](https://github.com/olenive/petritype-rs/tree/main/rules): how a net behaves, in short numbered rules,
  the same text as the Python library's.
- The API docs: `cargo doc --workspace --no-deps --features serde --open`.
- [`DESIGN.md`](https://github.com/olenive/petritype-rs/blob/main/DESIGN.md): the decisions and their reasons.
- [`dev-docs/NAMING_CONVENTIONS.md`](https://github.com/olenive/petritype-rs/blob/main/dev-docs/NAMING_CONVENTIONS.md):
  the vocabulary shared with the Python library.
- [`PROTOCOL.md`](https://github.com/olenive/petritype/blob/main/PROTOCOL.md): the net protocol.

## Installation

The crates are not yet on crates.io, so depend on this repository with git:

```toml
[dependencies]
petritype = { git = "https://github.com/olenive/petritype-rs" }
petritype-dot = { git = "https://github.com/olenive/petritype-rs" }   # for the quickstart's drawing
```

Add `features = ["serde"]` for JSON commands and for saving and loading nets, and `"tokio"` for a spawner that runs
async functions on a Tokio runtime. Rust 1.96 or newer, edition 2024.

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
`petritype/examples/` is also a test. `petritype-runner/examples/parcel_runner/nets.rs` shows what those leave out:
`depot` binding functions, `workshop` tries and async functions, `kitchen` batch firing, `kiln` a place's limits.

## Core idea

A Petri net has two kinds of nodes connected by directed arcs: **places** hold tokens of one declared type, and
**transitions** take tokens from input places, run a function and land the results in output places. A transition is
*enabled* when it is switched on, a binding exists (a choice of tokens that its arcs' filters and its guard accept),
its firing fits its places' limits, and fewer of its firings are reserved, in flight or between tries than its
auto-concurrency; it is *firable* once any delay has passed and nothing of higher priority in its net is firable or
in flight.

In the literature this is a *coloured Petri net*: a token's value is its colour, and the type a place holds its
colour set, with transition functions in place of arc expressions. A place is a bag: the order of arrival only
settles which choice of tokens fires, the oldest, so a run of one firing at a time repeats. The net is run as the
program itself, with no state-space analysis. A token that carries a net makes *nets within nets*, or object nets; a
place that holds a net is nearest to the *substitution place* of hierarchical coloured nets.

## Arcs

An input arc says what a transition does with a place's tokens, and so what its transition function is handed:

| arc | takes | function parameter | holds its transition back until the place has |
|---|---|---|---|
| `TakeArc::new(orders).named("order")` | the oldest token | `Lent<T>` | a token |
| `TakeArc::new(eggs).list_of(3).named("eggs")` | the 3 oldest | `Vec<Lent<T>>`, oldest first | 3 tokens |
| `ResetArc::new(waiting).named("cars")` | every token, oldest first, maybe none | `Vec<Lent<T>>` | nothing; with `.at_least(n)`, n tokens |
| `ReadArc::new(limit).named("limit")` | nothing: the oldest token, lent to look at; `.list_of(n)` too | `&T` | a token |
| `SurveyArc::new(promos).named("promos")` | nothing: every token, lent to look at | `Vec<&T>`, possibly empty | nothing; with `.at_least(n)`, n tokens |
| `InhibitorArc::new(closed).named("closed")` | nothing, and hands the function nothing | none | fewer than 1 token, or than its `.count(n)` |

`.filter(f)` on any of them chooses, or counts, only the tokens a filter accepts ([Keys and
queries](#keys-and-queries)). An inhibitor arc is added on the transition, with `.inhibitor(..)`. An output arc is a
place with its name, `invoices.named("invoice")`, and carries exactly one new token each firing unless it declares
otherwise: `count(3)`, `as_many_as("cars")`, a range such as `at_most(1)`, or `passing_on("cars")` for the tokens that
input arc took. A return type that cannot keep to its arc is refused at build, and a result that does not fails its
firing as it lands. `rules/arcs.md` has the rules.

A take lends the transition function its token, `Lent<T>`, to read and never change. The engine keeps the token
meanwhile, so a firing that fails, by an `Err`, a panic or at landing, has every token back where it was, with its id.
The function sends a token on as it is with `lent.pass_on()`, along an arc that declares `passing_on`; a changed token
is a new one, so a token with large data holds it in an `Arc`. A transition function is `Fn` and keeps no state between
firings: what it must remember is a token.

Its result reaches the output arcs by position (a tuple), by name (a struct deriving `Outputs`), by type (a routed
enum), or through a placement function composed onto it, `function.placement_function("route", f)`, which answers a
`Placement` of (output arc, token) pairs. Inputs too may be wired by name, by a struct deriving `Inputs`, so that one
library function serves nets that read its inputs differently (`petritype/examples/shop.rs`).

## Keys and queries

A place can declare *keys*, named values that it derives from every token: a string, a whole number, true or false, or
a number with a fraction, as the function's return type says, and an `Option` for a key a token may lack.

```rust,ignore
b.key(forest, "species", |s: &Species| s.name.clone());   // a String: a string key
b.key(forest, "population", |s: &Species| s.population);  // a u32: a whole number
b.param("crowd", 100);

let birds = net.query(&Query::from(Filter::equal("class", "Bird")))?;   // each match: place, token, keys, label, JSON
let crowded = Query::from(Filter::greater_than("population", Parameter::named("crowd"))).with_prefix("Forest");
let tabs = net.distinct_values("class", None);                          // Bird, Mammal, Reptile, Fish
```

A filter is a function of one token that says yes or no: a standard one (`Filter::equal`, `greater_than`, `one_of`,
`absent`, `all_of` and the rest) compares a key with a value, a net parameter or a set, and `Filter::function(name, f)`
is a designer's own. The net keeps an index of the keys, so a query costs what it finds. An arc with a filter takes
the oldest token its filter accepts, wherever it stands (`petritype/examples/wildlife.rs`).

Keys are worked out again when a net the token carries changes. Where that fails, the change stands, the token rests
without keys until a later change gives it lawful ones, and a run ends with the `KeyRefused`, any other call panicking
with it (`rules/nets-and-tokens.md` 12).

## Guards, priority and time

A guard is handed, by reference, only the input arcs and net parameters it names, never the net:
`Guard::function("fits", ("parcel", "van", "margin"), |parcel: &Parcel, van: &Van, margin: &f64| parcel.weight + margin
<= van.room)`. `Guard::same_key(("order", "unit"), ("unit", "name"))` pairs two arcs by a key of each, and
`Guard::all_of([..])` joins guards. A priority, a number or `Priority::function(..)`, holds lower transitions back while
one of higher priority is firable or in flight; among the rest the net's selector, `Selector::function(..)`, or else its
tie-break picks. `rules/enabling.md` has the rules.

A net keeps the answers of these functions and asks again only where a change can reach, so each changes nothing and
answers alike for the same tokens and parameters. A transition where one reads anything else declares
`.reads_external_state(..)`, and is asked again in each piece of work: a choice, a step, a round of a run, a status
read (`rules/nets-and-tokens.md` 13, 14).

A net goes by one clock, shared down its tree: `Clock::real()`, the default, or `Clock::simulated(start)`, which stands
still until advanced or runs at a `.rate(r)`. A cadence or a delay is a timed transition,
`.timing(Timing::every(Duration::from_secs(2)))`, firable once due; `after`, `every` and `daily_at` are standard and
`Timing::function` a designer's own. The same give a net-time deadline, `.net_time_deadline(..)`, by when each firing
must have landed. `petritype/examples/web_scrape.rs` paces its fetches so, and `rules/time.md` has the rules.

## Binding functions

A transition's *binding function* says what a firing takes, before it starts: the arcs declare the limits, and it
chooses within them. It decides each arc that it asks for as `Candidates<T>`, the arc's free tokens, oldest first, with
the `Level` of their place, and the engine picks every other arc's tokens. It answers the tokens each arc it decides
takes, or `None` where nothing can move:

```rust
use petritype::{BindingFunction, Candidates, Launch, Lent, NetBuilder, PassOnAll, TakeArc};

/// The two heaviest parcels.
fn heaviest_two(parcels: Candidates<'_, u32>) -> Option<(Vec<&u32>,)> {
    let mut chosen = parcels.to_vec();
    chosen.sort_by(|a, b| b.cmp(a));
    chosen.truncate(2);
    Some((chosen,))
}

let mut b = NetBuilder::new();
let [shelf, van] = ["Shelf", "Van"].map(|name| b.place::<u32>(name));
b.seed(shelf, [3, 9, 4, 8]);
let (inputs, outputs) = (TakeArc::new(shelf).list_of(2).named("parcels"), van.named("loaded").passing_on("parcels"));
b.transition("Load", (inputs,), (outputs,), |parcels: Vec<Lent<u32>>| (parcels.pass_on(),))
    .binding_function(BindingFunction::function("heaviest_two", ("parcels",), ("parcels",), heaviest_two));
let mut net = b.build().unwrap();
net.fire_with(None, Launch::WAIT).unwrap();
let loaded: Vec<_> = net.tokens(van.id()).map(|(_, parcel)| parcel.downcast_ref::<u32>()).collect();
assert_eq!(loaded, [Some(&9), Some(&8)]);
```

One function decides all such arcs of its transition, so that those which share a place or its room are weighed
together. Its answer is judged against every limit, never cut. Three standard ones decide arcs of all, oldest token
first: `BindingFunction::as_much_as_fits("a")`, `declaration_order(&[..])`, each arc in turn as much as fits, and
`even_shares(&[..])`, each its least, then a token at a time in turn. `rules/enabling.md` 16 to 23 has the rules.

## Running a firing

`net.fire(None)` fires the net's choice, `net.fire(t)` a named transition and `net.step()` a maximal step of the
net's own transitions; each returns at launch, and `net.wait(&[firing])`, `net.catch_up()` or `Launch::WAIT` given to
`fire_with` or `step_with` lands it. `rules/firing.md` has the rules.

- **Runs.** `drivers::run` goes on until nothing is left to fire and `drivers::run_indefinitely` until told to stop,
  in `Mode::Sequential`, one firing at a time and deterministic, or concurrently. `Limits` end a run after so many
  launches or at an instant on the net's clock, `until`, launching nothing after it; `error_after_n_firings` is a fuse,
  which blows only as the run is about to launch one firing more. Every launch in the net and the nets inside it
  counts. `RunSummary::ended_because` says why a run ended, and `RunSummary::waits_for` names everything it waits for,
  each with what holds it back.
- **Threads.** A transition function runs on a thread of its own unless its transition is `inline` or it is async.
  A tree of nets has one thread limit, 16 until a call states another; a call on a thread counts against it,
  `1 / per_thread` of a thread, until the net records how its firing ended. A transition has one firing under way at a
  time unless it declares more: `.auto_concurrency(20).per_thread(10)` runs twenty at once, each on a thread of its
  own, which count as two against that limit.
- **The real-time limit**, five minutes unless the transition or the net declares one. A firing out of time fails;
  a function on a thread cannot be stopped, so it runs on, abandoned, its result refused, and nothing launches in
  its tree until it returns (`net.abandoned()`). A run that would launch there ends with `FunctionStillRunning`, or
  waits for the return where the function's transition declares `switched_off_when_failed`.
- **Async functions.** `transition_async` declares a function that returns a `Send` future. It runs on the executor
  the program gives the outermost net, `net.set_spawner(petritype::tokio::current()?)?` with the `tokio` feature, and
  takes no thread. A firing that ends first stops it by dropping its future, once no step of it is running.
- **Firings that wait for their launch.** A transition declared `.waits_for_launch()` reserves its firing, tokens
  held, until `net.launch(id, value)` starts its function or `net.cancel(id)` gives the tokens back.
- **Cancelling.** `net.cancel_in_flight()` first lands what has returned, then cancels what is still under way in the
  net and the nets inside it, and hands back both; a firing in a net that an abandoned function keeps ends once that
  function has returned.
- **Tries.** `.tries(3)` lets a firing's function be started up to three times, `.wait_between_tries(..)` between
  them, and `.switched_off_when_failed(true)` switches the transition off when a firing of it fails, a cancel
  excepted, until `net.switch_on(id)`; that failure ends no run.
- **Batch firing.** `.batch()`, `.batch_at_least(n)` or `.batch_at_most(n)` lets one firing do its transition as many
  times as fit, in one call of its function.
- **A place's limits.** `b.capacity(place, n)` and `b.minimum(place, n)`: a transition whose firing would not fit is
  not enabled (`rules/places.md`).

## Why nothing fires

`net.transition_status(t)`, and `transition_statuses()` for each, says where a transition stands: whether it is
`enabled`, its `enabling_degree`, whether it waits for a free token, whether it is `firable`, the place's limit that
alone holds it back (`held_back`), what outranks it (`outranked_by`), when it is `due`, and which of its functions
failed (`enabling_failed` for a guard or a filter, `binding_failed`, `priority_failed`, `timing_failed`).
`net.waiting()` says what a whole net waits for, as `RunSummary::waiting` does for a run that ended: the first of
these that holds, its names and instants as fields and `words()` for people.

| `Waiting` | the net waits for | what a program can do | rule in `rules/` |
|---|---|---|---|
| `Launch` | the launch of a firing reserved | `launch` it or `cancel` it | `firing.md` 8, 9 |
| `Thread` | in a net inside another, a thread that a firing outside it has | run it again once that firing has ended | `firing.md` 15 |
| `Clock` | something due at an instant, or due already in a net a firing holds | `advance` a clock that stands still; wait for that firing | `time.md` 20 |
| `Switch` | a firing between tries, its transition switched off | `switch_on` the transition, or `cancel` the firing | `firing.md` 27, 28 |
| `FreeToken` | a token, or a whole subnet, in use that an enabled transition needs | wait for the firing that holds it, or `cancel` it if reserved or between tries | `enabling.md` 8 |
| `Held` | a firing that holds a token whose net has something enabled or, for a run that ended, has a firing in flight | the same, or drop the loan of the token | `nets-inside-nets.md` 20 |

A firing that has taken or reads a token holds the nets the token carries, as does an abandoned function handed it; a
firing with an arc on a subnet's port, or one that reads the whole subnet, holds the subnet. Until it lets go, nothing
else changes them or fires there (`SubnetHeld`), and `net.net_held_by(id)` and `net.token_held_by(place, token)` name
it. `NetHeld` refuses a launch in a net that a transition of the net around holds still while it waits for a token in
use.

## Testing a net

A test on a clock that stands still never sleeps: a run given `until` moves it to each instant something is due.

```rust
use std::time::{Duration, SystemTime};
use petritype::drivers::{self, Limits, Mode};
use petritype::{Clock, NetBuilder, Timing};

let (start, minute) = (SystemTime::UNIX_EPOCH, Duration::from_secs(60));
let mut b = NetBuilder::new();
b.clock(Clock::simulated(start));
let levels = b.place::<f64>("Levels");
b.transition("Sample", (), (levels.named("level"),), || (20.5,)).timing(Timing::every(5 * minute));
let mut net = b.build().unwrap();
net.check_kept_answers(true);
let limits = Limits { until: Some(start + 15 * minute), ..Limits::default() };
drivers::run(&mut net, Mode::Sequential, limits).unwrap();
assert_eq!(net.count(levels.id()), 3); // after 5, 10 and 15 minutes
```

`check_kept_answers` panics where a guard, a filter, a key, a priority or a binding function reads what the net does
not hold and no transition declares. `net.set_clock(..)` gives a built net another clock, and `next_due` tells the next
instant anything is due. Real time, for real-time limits too, comes from the clock's source,
`Clock::real().source(time)`: a `ManualTime` moves only by the test's `move_on`. A binding function is tested by calling
it with `Candidates::new(..)`, its level made by hand, `Level::of(3).capacity(5).build()`.

## Observing a net

`net.observe(|event, way, net| ...)` attaches an observer, called at every change of the net and of the nets inside
it; `net.record_events(true)` keeps the events until `net.drain_events()` reads them. A net that nothing observes
builds no event. `net.snapshot()` is an owned copy of the state.

## Nets inside nets

A token can carry nets of its own: say which, and declare its place with `place_nested`.

```rust,ignore
impl Nested for Vehicle {
    fn nets(&self) -> Vec<(&str, &Net)> { vec![("cabin", &self.cabin)] }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> { vec![("cabin", &mut self.cabin)] }
}
let depot = b.place_nested::<Vehicle>("Depot");   // run by `net.fire(None)` and the drivers, read by `net.nested(place, token)`
b.autonomous(depot, false);                       // only where the program alone is to fire the place's nets
```

Inner events arrive in the outer record as `Event::Nested`. The outer net and the nets directly inside it launch in
turn, and an arc says where one must wait for another (`petritype/examples/transit.rs`, a city of buses and ferries). With `serde`, a net built by
a registered template saves and loads as JSON, inside its token too. A net of no
template saves too, and `net.load_saved(&saved)` loads its save into a net built by the same code. `net.duplicate()`
copies either, and a handle of the original means the copy's own place when it is given to the copy.

A *subnet place* holds one net for the whole life of the net around it, which reaches it only through its ports:

```rust,ignore
level.port(lobby);                                                     // in the subnet's definition
let level_1 = b.subnet_place("Level 1", templates.build("Level", &Params::new())?);
let lobby_1 = b.port_of::<Hero>(level_1, "Lobby");                      // a PlaceRef<Hero>
```

Every net is **encapsulated** unless its definition declares it exposed (`b.exposed()`): from outside it, tokens are
written only at its ports, so a drawing shows every way in. A transition function changes a net its token carries only
at the places its arc names in `.reaching([..])`, and the program writes no net inside an encapsulated net. A write
refused is `NetError::EncapsulatedNet`, whose message says how to put it right; `put`, `extend` and `set_tokens` panic
with it, and `try_put` and the rest return it. A write refused for several reasons at once, a transition function's too,
tells them all: the error is the first, and its field `also` holds the others (`rules/from-outside.md` 2), as `build`
tells every fault of a net it refuses. The rules are in `rules/nets-inside-nets.md`.

A transition that only passes a token on moves it while a function runs in the net it carries. To wait for that work,
put `.filter(Filter::nothing_in_flight_inside())` on its arc. To take a token only once its nets are *quiescent*, with no
transition enabled and no firing under way in them at any depth, put `.filter(Filter::equal("quiescent", true))` on the
arc: the library gives every token of a place that holds nets the key `quiescent`, which a query reads too
(`rules/nets-inside-nets.md` 24). `net.is_quiescent_deep()` says the same of a whole net.

A net that is stuck for want of a token is quiescent too. Where the work must have succeeded, the net can declare
**completion criteria**, which say what its places hold once it has reached its goal, and the arc filters on the key
`completed` (`rules/nets-inside-nets.md` 25):

```rust
use petritype::{BuildError, Filter, Lent, Net, NetBuilder, TakeArc};

fn van(parcels: u32) -> Result<Net, BuildError> {
    let mut b = NetBuilder::new();
    let to_deliver = b.place::<u32>("To deliver");
    let delivered = b.place::<u32>("Delivered");
    b.seed(to_deliver, 0..parcels);
    b.transition(
        "Deliver",
        (TakeArc::new(to_deliver).named("parcel"),),
        (delivered.named("parcel").passing_on("parcel"),),
        |parcel: Lent<u32>| (parcel.pass_on(),),
    );
    b.completion_criterion(delivered).at_least(4);
    b.completion_criterion(to_deliver).at_most(0);
    b.build()
}

fn main() -> Result<(), BuildError> {
    let mut b = NetBuilder::new();
    let vans = b.place_nested::<Net>("Vans");
    let first = van(4)?;
    assert_eq!(first.completed(), Some(false));
    b.seed(vans, [first]);
    b.transition(
        "Park",
        (TakeArc::new(vans).filter(Filter::equal("completed", true)).named("van"),),
        (),
        |_van: Lent<Net>| (),
    );
    let depot = b.build()?;
    assert!(depot.enabled().is_empty(), "the van is still to deliver");
    Ok(())
}
```

A firing under way never makes a net look completed: a parcel that a firing took does not count for `at_least`, and
still counts for `at_most`. The key is absent from a token whose nets declare no criteria, and completion stops nothing.

A read arc made from a subnet place's handle reads the whole subnet, and can filter on the same two keys:

```rust,ignore
b.transition(
    "Sail",
    (ReadArc::new(hold).filter(Filter::equal("quiescent", true)).named("hold"), TakeArc::new(orders).named("order")),
    (),
    |hold: &Net, order: Lent<String>| { /* nothing else changes the hold until this firing has ended */ },
);
```

A *group* (`b.group`) is a named set of places and transitions that only drawings read: `petritype/examples/hike.rs`.

## Controls and token styles

A net can declare, as data, how its tokens look and which buttons it wants, for any viewer to draw. Pressing one asks
a function written beside the net for one command, which the net applies whole or refuses whole:

```rust,ignore
b.styled(light);                                   // Colour: TokenStyle, a fill per colour
b.place_style(light, PlaceStyle::fill_token());    // Light is drawn in its token's fill
b.control(car);                                    // + Car: a text box on Waiting
net.press("car", Value::Text("Taxi".into()))?;     // an `Added` in Waiting (petritype/examples/traffic_light.rs)
```

## Serving a net

`petritype-runner` turns a binary of yours into a net process speaking the net protocol on stdin and stdout, one JSON
request a line, for any host that spawns it: `cargo run -p petritype-runner --example parcel_runner` serves its example
nets, `-- --describe` after it lists them and `-- --net workshop` serves one alone.

A program that fires a net from its own code, a game or a simulation, can let a viewer on the same machine watch it:

```rust,ignore
let mut server = petritype_runner::HostServer::bind("127.0.0.1:7878", "my-net", net)?;
// On every tick of the program:
server.change(|net| net.step())?; // anything a `&mut Net` allows
server.serve(); // let viewers in and answer them; never blocks
```

A viewer connects to the port and is told of every change; it cannot change the net. The server authenticates and
encrypts nothing, so bind it to loopback.

## Crates

| crate | what it is |
|---|---|
| `petritype` | the builder, `Net`, events, checks, drivers, commands, snapshots |
| `petritype-derive` | `#[derive(Routed)]`, `#[derive(Inputs)]` and `#[derive(Outputs)]`, re-exported by `petritype` |
| `petritype-dot` | Graphviz DOT text of a `Net` or a `Snapshot` |
| `petritype-layout` | the layered layout of a net, for any renderer |
| `petritype-activity` | a net's activity per place and transition, and the activity thumbnail it lights |
| `petritype-runner` | a net process speaking the net protocol, and a server for a net your program owns |

A Bevy visualiser that mirrors a running net is a separate repository, not yet public.

## Build and test

`just check` runs every gate CI runs, and `just` lists the recipes (`cargo install just`, or `brew install just`). The
runner's tests replay the protocol transcripts shared with the Python runtime, from `petritype-runner/tests/protocol/`
and, where it is there, from `../petritype/tests/protocol` or the directory in `PETRITYPE_PROTOCOL_TRANSCRIPTS`.

## Licence

MIT. See [LICENSE-MIT](https://github.com/olenive/petritype-rs/blob/main/LICENSE-MIT).
