# petritype-rs

Typed, executable, observable Petri nets in Rust. A port of
[petritype](https://github.com/olenive/petritype) (Python).

Version 0.5.0, an early release.
The API will change. The next release speaks version 4 of the net protocol; 0.5.0
spoke version 3, 0.2.0 version 2 and 0.1.0 version 1.

## What changed

Version 0.5.0 is a rework that breaks nearly every program: the Petri net literature's names, every
arc declared and named, firings reserved and launched on request, time, a place's limits, tries and batch firing.
[`CHANGELOG.md`](https://github.com/olenive/petritype-rs/blob/main/CHANGELOG.md) lists each change and what a
program changes; [`rules/`](https://github.com/olenive/petritype-rs/tree/main/rules) states in short numbered
rules how a net behaves, in the same words as the Python library.

## Not built yet

- Quantitative places, for the quantitative Petri nets of systems biology.

## Installation

The crates are not yet on crates.io, so depend on this repository with git:

```toml
[dependencies]
petritype = { git = "https://github.com/olenive/petritype-rs" }
```

Add `features = ["serde"]` for JSON commands and for saving and loading nets, and `"tokio"` for a
spawner that runs async functions on a Tokio runtime. The
quickstart below also prints its net as Graphviz DOT, which needs `petritype-dot` as well:

```toml
petritype-dot = { git = "https://github.com/olenive/petritype-rs" }
```

## Requirements

Rust 1.96 or newer, edition 2024. 1.96 is the minimum supported Rust version, and CI
checks the workspace against it.

## Build and test

```sh
cargo test --workspace --features serde
```

`just check` runs the full gate: that suite, the core crate alone, clippy with warnings
denied, the formatting check and the docs with warnings denied, clippy and the docs once
with serde and again for each crate that has the feature, built without it. `just` comes from cargo
(`cargo install just`) or Homebrew (`brew install just`).

The runner's tests also replay the protocol transcripts shared with the Python runtime: their
copies in `petritype-runner/tests/protocol/`, and again the originals, read from
`../petritype/tests/protocol` (the Python repository checked out beside this one) or from the
directory in `PETRITYPE_PROTOCOL_TRANSCRIPTS`. With neither, that second test passes with a
note; CI checks out both repositories side by side, so it runs there.

## Housekeeping

`just housekeeping` looks at the checkout and prints one line per check: the free space on
the disk, the size of `target`, how much of `target` was built by an earlier Rust and so can
never be used again, Time Machine's local snapshots, newer versions of the dependencies
(`cargo update --dry-run`), whether rustup knows of a newer Rust, and the advisory audit
when `cargo audit` is installed. It deletes nothing and changes nothing, and should a dry run
touch `Cargo.lock` it puts the file back byte for byte. It exits with 1 when something needs
attention and with 0 otherwise, so a scheduled run can stay quiet until then.
`just housekeeping --offline` skips the checks that need the network.

The limits are in the recipe: attention below 50 GB free, above 40 GB in `target`, and above
5 GB built by an earlier Rust. To change one for a single run, pass it again, as in
`just housekeeping --cargo-limit-gb 60`; to change it for good, edit the recipe in the
`Justfile`.

`just housekeeping-clean` lists the build output in `target` that the active Rust can never
use, because it was built before that Rust was installed, with its size, and deletes nothing.
`just housekeeping-clean --yes` deletes it. Adding `--older-than-days N` also takes the
per-variant folders, `target/<profile>/build/<crate>/<hash>/`, whose newest file is older than
N days; cargo builds them again when it needs them. The clean deletes files only inside the
profile folders of the build folder and never follows a link out of them. It stops while cargo
or rustc is running with the build folder (`--ignore-running` goes on anyway), and when the
build folder is outside the repository (`--outside-repo` allows that where `CARGO_TARGET_DIR`
names the folder). Time Machine snapshots are yours to delete: the report prints the command
when it counts some.

Both recipes run `scripts/housekeeping.py`, which needs Python 3.9 or newer and nothing else.
The same file serves the Python repository.

## Documentation

```sh
cargo doc --workspace --no-deps --features serde --open
```

[`DESIGN.md`](https://github.com/olenive/petritype-rs/blob/main/DESIGN.md) has the design, and
[`dev-docs/NAMING_CONVENTIONS.md`](https://github.com/olenive/petritype-rs/blob/main/dev-docs/NAMING_CONVENTIONS.md)
the vocabulary shared with the Python library.

## Running the runner example

```sh
cargo run -p petritype-runner --example parcel_runner -- --describe
cargo run -p petritype-runner --example parcel_runner
```

The first prints the nets the example carries. The second serves them over the net
protocol: it reads one JSON request per line on stdin, such as
`{"id":"1","method":"load","params":{"net":"parcel-distribution"}}`, and writes its answers
and notifications on stdout.

`--net <name>`, with either, carries the one net of that name alone, so that `describe` lists it only:

```sh
cargo run -p petritype-runner --example parcel_runner -- --net workshop
```

A shared protocol transcript is recorded against a runner carrying its own net alone, so this is how a host
replays one against the binary over pipes. A name the binary does not carry is refused with the names it does.
Every runner binary built on `petritype_runner::main` takes the option.

## A net inside your own program

A program that builds a net and fires it from its own code, a game or a simulation, can let a viewer watch it
while it runs. It gives the net to a `HostServer` and reaches it through the server from then on:

```rust
let mut server = petritype_runner::HostServer::bind("127.0.0.1:7878", "my-net", net)?;
// On every tick of the program:
server.change(|net| net.step())?; // fire, put tokens in, anything a `&mut Net` allows
server.serve(); // let viewers in and answer them; never blocks
```

`HostServer::bind_with` takes a `HostServerConfig` for its limits: viewers, line and backlog sizes, how much one
`serve` does, timeouts and the heartbeat. The server is for a viewer on the same machine; it authenticates and
encrypts nothing, so bind it to loopback.

A viewer connects to the port and speaks the net protocol line by line, starting with `get_state`. It reads the
net, inner nets included, and is told of every change; it cannot load, fire or change anything. The Bevy viewer
attaches with `cargo run --example remote -- --attach 127.0.0.1:7878` in `petritype-bevy`.

While no viewer has asked anything, the server makes no lines and compares no enabling degrees, so `change` costs
less. It still keeps the log, the progress and the marking version, and a viewer that attaches later reads them as
if it had been watching all along.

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

Condensed from `petritype/examples/quickstart.rs`; `cargo run -p petritype
--example quickstart` runs the full version. The other examples in `petritype/examples/` port the
Python acceptance set (parcel distribution, match-up tokens,
web scrape and execution modes); each is also a test.

## Observing a net

`net.observe(|event, way, net| ...)` attaches an observer, called at every change of the net and of the nets
inside it, with the `Event`, the way down to the net it happened in and that net as the event left it;
`net.record_events(true)` keeps the events until `net.drain_events()` reads them. Neither is on unless asked,
and a net that nothing observes builds no event: only its `state_counter` and its counts move.

## Nets as tokens

A token can carry nets of its own: say which, and declare its place with `place_nested`.

```rust
impl Nested for Vehicle {
    fn nets(&self) -> Vec<(&str, &Net)> { vec![("cabin", &self.cabin)] }
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> { vec![("cabin", &mut self.cabin)] }
}
let depot = b.place_nested::<Vehicle>("Depot");   // run by `net.fire(None)` and the drivers, read by `net.nested(place, token)`
```

Inner events arrive in the outer net's record as `Event::Nested`, with the place, the token and the inner
net's id. With the `serde` feature, an inner net built by a registered template (`Templates::build`)
saves as `{"template", "marking", "params", "switched_on", "counts"}` inside its token, `export_marking` and
`import_marking` save and load a whole outer net through JSON text, and `net.duplicate()` rebuilds a copy,
so `net.snapshot()` works on a net of vehicles too. `petritype/examples/transit.rs` is a city of buses
and ferries built this way (`cargo run -p petritype --example transit --features serde`), whose journey runs on the net's
own choice, `net.fire(None)`, because each vehicle's state is where the tokens in its cabin are, each door in `Doors Open` or
`Doors Closed`, which the city's guards read in the vehicle they ask for; `DESIGN.md` §6.6 has the rules.

Each nested place has a stepping rule, which says how the nets in it take their turns beside the outer net:

```rust
b.stepping(depot, Stepping::TakeTurns);   // or InnerFirst (the default), OuterFirst, Passive
```

Under inner first the nets in the place fire until they are at rest before the outer net fires. Under take turns the
outer net and each net in the place fire in turn, so an outer net that can always fire does not starve them. Under
outer first they fire only when the outer net has nothing to fire, which is the rule the transit city states on its
vehicle places, since its guards wait on what is inside the vehicles. A passive place's nets are stepped by the program alone (`nested_scope`).
Each level follows the rules of its own places, and one `net.fire(None)` fires one transition in the whole tree.
`b.tie_break(TieBreak::RoundRobin)` takes a net's own transitions of equal priority in turn the same way; a tie-break
is part of the definition, fixed once the net is built, sent on its topology and drawn.
`net.fire(None)` and `net.step()`, a maximal step of the net's own transitions, return at launch: `net.wait(&[firing])`
waits for a firing to land or fail, and `Launch::WAIT` given to `fire_with` or `step_with` waits within the call.
Served by `petritype-runner`, an inner net is addressed by its path, a list of steps from the loaded net down
(`[{"place": "Depot", "token": "0", "net": "cabin"}]`), or by its stable nested id, and its events arrive wrapped
in `nested` notifications (PROTOCOL.md §12, `DESIGN.md` §19.3.11 and §19.3.15).

## Subnet places

A place can hold one net of its own for the whole life of the net around it: a *subnet place*. The net around
it reaches the subnet only through the places the subnet's definition marks as ports, and its arcs on a port
are ordinary arcs.

```rust
let lobby = level.place::<Hero>("Lobby");
level.port(lobby);                                          // in the subnet's definition

let level_1 = b.subnet_place("Level 1", templates.build("Level", &Params::new())?);
let lobby_1 = b.port_of::<Hero>(level_1, "Lobby");          // a PlaceRef<Hero>, named by the pair
b.transition("Enter", (TakeArc::new(door).named("hero"),), (lobby_1.named("hero").passing_on("hero"),), |hero: Lent<Hero>| (hero.pass_on(),));
```

A port is one place, its tokens and ids the subnet's, whichever net looks. A subnet steps under its
place's stepping rule like a token's net, its events arrive as `Event::Subnet`, `net.subnet(place)` reads it and
`net.subnet_scope(place, f)` steps or changes it. A subnet built by a template is saved, restored and duplicated with
the net around it, written in the marking as a list of one under its place. `petritype/examples/levels.rs` runs a
world of two levels built from one template, the same net as the Python library's and the conformance net `levels`
(`cargo run -p petritype --example levels --features serde`); `DESIGN.md` §6.7 has the rules.
Served by `petritype-runner`, a subnet is addressed by the step `{"place": "Level 1"}`, the net around it names a
port by the pair (`{"place": "Level 1", "port": "Lobby"}`), and a change of a port moves the versions of both nets
that see it (PROTOCOL.md §12.7, `DESIGN.md` §19.3.17).

## Encapsulated nets

Every net is **encapsulated** unless its definition declares it exposed: from outside it, tokens are put, taken,
removed, replaced or set only at its ports, and a net that marks no port takes no token from outside at all. A port
is where tokens enter a net from outside, so a drawing shows every way in: `petritype-dot` dots a port's outline and
dashes every other place of a net declared exposed.
That holds for everyone outside: a transition function of the net around it, lent the net with the token an arc takes,
the program and its drivers, and the runner's `inject`, at the top level and by path. Its own transitions, the
commands of its own controls and the tokens its definition starts it with are inside, and the place a net has for a
port of one of its subnet places is a place of that net, so a write there from outside is refused unless that net is
exposed.

```rust
b.port(inbox);                                   // from outside, only Inbox takes tokens
b.exposed();                                        // the override, in the definition: exposed, ports or not
post.put(ledger, letter);                        // panics on an encapsulated net, Ledger not being a port
post.try_put(ledger, letter)?;                   // NetError::EncapsulatedNet instead; also try_extend, try_set_tokens
```

`remove`, `replace` and an erased `Command` return `NetError::EncapsulatedNet`, and `inject` answers
`encapsulated_net`. Three more rules hold, so that the drawing shows every way a token comes in:

- **A transition function is held to its arc.** It changes a net its arc handed it only at the places the arc names in
  its `reaching`, an encapsulated net at its ports alone and an exposed one at any place; an arc that names none lets
  it change none. Naming more than the function changes is no error.
- **A transition function writes no net inside the one it holds**, a net one of its tokens carries or a subnet, at a
  port or not: through a handle to its place, encapsulated or exposed, and through a window, an encapsulated subnet.
  An arc names ports of the net it hands over only.
- **An encapsulated net shields the nets inside it.** The program, its drivers and the runner write no place of a net inside
  an encapsulated net, at any depth, at a port or not, through `nested_scope`, `subnet_scope` or `inject` by path or nested
  id, and import no marking into it. Declare every net around exposed, or give the encapsulated net a port and a transition
  that carries the token in.

`EncapsulatedNet::why` says which refusal it was (`EncapsulatedRefusal`), and the message how to put it right. A
transition function that is refused fails its firing with the error, whether or not it passed the error on, and the
firing's tokens are back, as after any failure, a token carrying a net with its net as it was: what the function wrote
lands only with its firing. A transition function is lent the net a token carries to read and to change at the places
its arc reaches (`CarriedNet`), so its knobs, its controls, firing it and stepping it stay with the program, and the
knobs of a net inside an encapsulated net stay with the program too. `DESIGN.md` §6.9 has the rules;
`petritype-runner`'s conformance net `post-office` shows them on the wire.

What a program changes:

- **How to tell a net is encapsulated.** It does not declare itself exposed. On the wire its topology shows no `exposed`; in
  Rust, `Net::is_encapsulated()`; in Python, `net.is_encapsulated`.
- **Three ways to make a refused write land.** Mark the place as a port; start the net with the token in its
  definition, as a seed or a template's token; or declare the net exposed (`b.exposed()`, Python `exposed=True`).
- **Knobs and firing by name** (a parameter, a switch, the stepping rule, `fire`, `step`, a control) stay with the
  program, its drivers and the runner on any net. A transition function of the net around has none of them on a net it
  was lent, exposed or encapsulated, since declaring a net exposed exposes its places and not its knobs: give such a
  setting to a transition of the net's own, or leave it to the program.
- **A transition function's write at a place its arc does not name** is put right by naming the place in the arc's
  `reaching`. A write into a net inside the one its firing took is refused (`EncapsulatedRefusal::Deeper`): it goes to
  a port of the net its firing took, and a transition of that net carries it further in.
- **A write or an import from outside into a net inside an encapsulated net** is put right by declaring every net around
  exposed, or by giving the encapsulated net a port and a transition that carries the token in.
- **Whole-state acts** (importing a marking, restoring, duplicating, resetting, saving) stay allowed for the program, but
  an import into a net inside an encapsulated net is refused: import into the net around as a whole.

## Groups

A net whose parts all take and put back one shared place cannot be split into subnets, so it stays flat and is read
by its parts: a *group* is a named set of a net's places and transitions that only drawings read.

```rust
let energy = b.place::<Energy>("Energy");                   // shared by every concern, in no group
let walk = b.group("Walk");                                 // a GroupRef
let walked = b.place::<String>("Walked");
b.in_group(walk, walked);                                   // a place or a subnet place
b.transition("Walk", (TakeArc::new(trail).named("leg"), TakeArc::new(energy).named("energy")),
    (walked.named("walked").passing_on("leg"), energy.named("energy")),
    |leg: Lent<String>, energy: Lent<Energy>| (leg.pass_on(), Energy { level: energy.level - 2 }))
.group(walk);                                               // a transition, where it is declared
```

A node is in one group or in none, and the net fires, steps, saves and logs exactly as it would with no groups.
`net.groups()` lists the names in declared order, `PlaceInfo::group` and `TransitionInfo::group` say which group
a node is in, and a subnet has groups of its own. `petritype-dot` draws each group as a dotted frame.
`petritype/examples/hike.rs` is a hiker whose walking, eating and resting all take and put back its `Energy`, each
concern a group and the energy in none, the same net as Python's held to one stated run
(`cargo run -p petritype --example hike`); `DESIGN.md` §6.8 has the rules.
Served by `petritype-runner`, each net's topology lists its own groups as `groups` and the `group` of each member,
for a viewer to draw (PROTOCOL.md §5.1, `DESIGN.md` §19.3.18). `petritype-layout` lays an open group out on its own
in a frame, the nodes in no group together with no frame, and a group named in `Layout::closed` as one box that
ranks with the nodes in no group, its arcs merged into one arrow each way per neighbour.

## Keys and queries

A place can declare *keys*: named values that it derives from every token, one function per key. A key is a string,
a whole number, true or false, or a number with a fraction, as the function's return type says; a function that
returns an `Option` gives a key a token may lack. The token type needs nothing for them, and the net can then be
asked for its tokens by them.

```rust
b.key(forest, "species", |s: &Species| s.name.clone());   // a String: a string key
b.key(forest, "class", |s: &Species| s.class.clone());
b.key(forest, "population", |s: &Species| s.population);  // a u32: a whole number
b.key(forest, "ring", |s: &Species| s.ring);               // an Option<u32>: a key a token may lack
b.param("crowd", 100);

let birds = net.query(&Query::from(Filter::equal("class", "Bird")))?;   // each match: place, token, keys, label, JSON
let crowded = Query::from(Filter::greater_than("population", Parameter::named("crowd"))).with_prefix("Forest");
let tabs = net.distinct_values("class", None);                          // Bird, Mammal, Reptile, Fish
```

A filter is a function of one token that says yes or no: a standard one (`Filter::equal`, `greater_than`, `one_of`,
`absent`, `all_of` and the rest) compares a key with a fixed value, a net parameter of a key type or an `Option` of
one, or a set, and `Filter::function(name, f)` is a designer's own. A `Query` holds a filter and, beside it, the
places or name prefix to look in. A missing key, like a parameter holding `None`, equals nothing and has no order; a
key with a fraction is compared by order only, and one that is not finite is refused where its token would land. What a filter cannot ask of a place is refused, saying why
(`FilterRefusal`): on an arc at build, in a query with `NetError::FilterRefused`, and when served with
`invalid_params`. Keys are derived, never stored, so a replace changes them; the net keeps an index of them, so a
query costs what it finds.

An arc with a filter chooses its token by them: `TakeArc::new(forest).filter(Filter::equal("class", "Bird"))
.named("species")` takes the oldest bird, wherever it stands, and every other token stays where it is under its id. A
reset or a survey arc may instead carry a filter over all its tokens, `.filter_all(name, f)`, handed them and
returning the ones to use.

A condition across arcs is the transition's guard, handed by reference only the input arcs and net parameters it
names, never the net: `.guard(Guard::function("fits", ("parcel", "van", "margin"), |parcel: &Parcel, van: &Van,
margin: &f64| parcel.weight + margin <= van.room))`, a list as `&[&T]`, checked at build. The transition is enabled
when some choice of tokens passes its filters and its guard, the oldest tried first. `Guard::same_key(("order", "unit"), ("unit", "name"))`
pairs two arcs by a key of each through the index, "the unit this order names": the order taken with the unit it
names, an order whose unit is not there waiting without holding back the orders behind it; `Guard::all_of([..])`
joins guards. The guard is on the wire and drawn under the transition's name, `[order.unit = unit.name and fits]`.

A priority holds lower transitions back, as the literature means: a transition is firable while no transition of
higher priority in its net is firable or has a firing in flight, in every way of running, and a named `fire` of one
held back is refused as `Outranked`. It is a number, `.priority(5.0)`, or a function handed what a guard would be,
`Priority::function("urgency", ("order",), |order: &Order| ..)`, asked of the oldest binding, and drawn as a row
`priority 5` or `priority urgency`. Among the firable transitions that can launch, which share one priority, the net's
one selector, `b.selector(Selector::function(..))`, handed them by name and the parameters it asks for, picks one; a
net without one goes by its tie-break.

A net goes by one clock, shared down its tree, so that a cadence, a delay or a deadline is part of the net and a test
goes through it in no real time: `Clock::real()`, the default, or `Clock::simulated(start)`, which stands still until
advanced or runs at a `.rate(r)`. Every instant a net tells is on it, and real time, a
real-time limit's, comes from its source, a `ManualTime` in a test. A cadence or a delay is a timed transition,
firable once due, counted from when it became enabled; a guard or a selector that read the time for one becomes one:

```rust
b.clock(Clock::simulated(start));
b.transition("Scrape", (TakeArc::new(pages).named("page"), AskFiring), (out.named("out"),), scrape)
    .timing(Timing::every(Duration::from_secs(2))); // drawn as the row `every 2s`
drivers::run(&mut net, Mode::Sequential, Limits { until: Some(start + Duration::from_secs(8)), ..Limits::default() })?;
```

The run advances the clock to each due instant and ends at `until`; each firing tells its `due_at`
(`petritype/examples/web_scrape.rs`). `after`, `every` and `daily_at` are standard, `Timing::function` a designer's
own, and the same give a net-time deadline, `.net_time_deadline(..)`, drawn `lands by after 5min`. The runner tells
it all on the wire.

`petritype/examples/wildlife.rs` asks five questions of species across habitats, migrates
its birds through take arcs with a filter, and spreads the egret and thins the deer and the lemmings through
take arcs with one that put the species back changed, each filter saying which species and how many
(`cargo run -p petritype --example wildlife --features serde`);
`DESIGN.md` §8.3 has the rules.
Served by `petritype-runner`, a place lists its keys with their kinds and every token carries its keys on the wire, and a
host can `query` the net, list a key's `distinct` values, or `set_filter` so that it reads and hears of only the tokens a
filter keeps, the rest told as `hidden` (PROTOCOL.md §13, `DESIGN.md` §19.3.12).

## Input arcs

An input arc says what a transition does with a place's tokens, and so what its transition function is handed. Each is
made from its place with `new`, given the rest by chainable methods, and named last with `.named(..)`:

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
queries](#keys-and-queries)). The number of a list, the arc weight, is a value, so it may come from data;
`.list_of(1)` hands a list of one, to the transition function and to a guard or a priority, and is drawn and sent with
its 1, but counts as the arc without one; `.list_of(0)` is refused at build. An inhibitor arc hands the transition
function nothing, so it is added on the transition,
`b.transition(..).inhibitor(InhibitorArc::new(closed).named("closed"))`, beside a tuple of inputs or a wiring, and
counts every token in its place but those out with a firing: "cook while no sign says closed", or "take a routine
order while fewer than two urgent ones wait" with a take and an inhibitor arc on one place. An output arc is a place
with its name, `invoices.named("invoice")`, and carries exactly one new token each firing unless it declares otherwise
after its name: `count(3)`; `as_many_as("cars")`, as many as that input arc took; a range, `at_most(1)`,
`at_least(2).at_most(12)`, `at_most_any()` or `at_most_as_many_as("cars")`; and `passing_on("cars")` for an arc whose
tokens are those that input arc took, all of them unless it declares fewer. A transition function's return type that
cannot keep to its arc, such as an `Option` on an arc of one, is refused at build, and a result that does not fails
its firing as it lands. Every arc is named, and a name is unique among a transition's inputs and among its outputs.

A take lends the transition function what it takes, `Lent<T>`, which reads the token through `Deref` and never changes
it. The engine keeps the token while the function runs, so a firing that fails, by an `Err`, a panic or at landing,
has every token back where it was, with its id, whatever its type; a failure ends a driver's run, but for a cancel and
one that switches its transition off ([tries](#tries-and-a-failure-that-switches-a-transition-off)). To send a token
on as it is, the function returns `lent.pass_on()`, or a whole list with `cars.pass_on()` (`PassOnAll`), along an arc
that declares `passing_on`; back to its own place it keeps its id and its position, and elsewhere it arrives as the
newest with the id it had. A loan compares as its token does: `colour == "red"`. A changed token is a new one, built
from a clone of what it keeps, so a token with large data holds it in an `Arc`, which a clone shares (Python says the
same with a `Shared[...]` field). The function reads a net its token carries through `lent.net()` or `lent.nets()`, a
`CarriedNet`, and changes the places its arc reaches with `put`, `remove` and `put_lent` (a token the firing took,
moved in); the writes land with the firing, and the net fires only on its own turn. One that carries a net is changed
with `lent.carry_on(new)`, a `CarryOn`, `new` built round `Net::stand_in()`, which keeps the net: a new token, along
an arc that does not pass on. Landing is all or nothing: every output, every write and their keys are checked before
any token lands. Guards, filters, key functions and priorities are handed `&T`; changing a token through interior
mutability there is at the designer's own risk.

The read and survey arcs lend the transition function tokens without taking or copying them, so they ask no `Clone` of
the token type and can read a place whose tokens carry nets. The firing holds what it reads until it lands: any number
of firings may read one token at once, a take passes over a token being read for the oldest free one, and nothing
changes, removes or steps a token being read meanwhile. A transition function is `Fn`, runs off the engine's turn, and
keeps no state between firings: what it must remember is a token it takes and hands on.

Input arcs of one transition may share a place, each with tokens of its own. Two oxygen
radicals make a molecule, and the transition waits while the place holds one; a ballroom gives a couple through two
take arcs with filters, and the transition waits for a lady and a gentleman:

```rust
b.transition("Bond", (TakeArc::new(radicals).named("first"), TakeArc::new(radicals).named("second")), (molecules.named("molecule"),),
    |a: Lent<Radical>, b: Lent<Radical>| (Molecule((*a).clone(), (*b).clone()),));
b.transition("Dance", (TakeArc::new(ballroom).filter(role("lady")).named("lady"), TakeArc::new(ballroom).filter(role("gentleman")).named("gentleman")), (floor.named("couple"),),
    |lady: Lent<Dancer>, gentleman: Lent<Dancer>| (((*lady).clone(), (*gentleman).clone()),));
```

The arcs of a number choose in the order they are declared, each the oldest tokens no arc before it took (or the
oldest its filter accepts); when a later arc finds none, an earlier one gives its token up and tries its next, so the
order decides which tokens go together, never whether the transition is enabled. A reset arc then takes what they
leave, and a survey arc reads what is left. An inhibitor arc counts what is there before the firing. Two reset arcs
or two survey arcs on one place are a build error, `BuildError::ArcCannotSharePlace`.

Output arcs of one transition may share a place where each carries something else: one of new tokens, and one passing
on each input arc, so that a transition may pass a token back and put a new one beside it. Their tokens arrive arc by
arc in the order the arcs are declared, or in the order of the list a placement function answers, a token passed back
to its own place where it stood. Two that carry the same are
`BuildError::DuplicateOutputPlace`: one arc with a count or a range puts several tokens there.

An arc that takes from a place whose tokens carry nets names every place in them its transition function changes, a
put, a removal or a token moved in:
`TakeArc::new(field).reaching([Reach::new("Orders In").passing_on("order"), "Notes".into()]).named("unit")`. An entry
says what the function puts there in an output arc's words, a name alone any number of new tokens, and what it removes
in an input arc's words, `removes(1)`, `removes_at_least`, `removes_at_most` or `removes_at_most_any`; a token the
firing took is moved in only where the entry passes on its arc. An entry that states no removal lets the function
remove none there, and one that states a removal alone lets it put none. The runner sends the entries as `reaches`, a
drawing shows a cell for each place reached in the place that holds the nets, with an arrow to it for what the
function puts and one from it for what it removes, and the function is held to the entries as it writes and as its
firing lands. A token whose net has too few tokens there to remove the least is passed over, as one its filter refuses
is. At a place with a capacity an entry declares a most for what it puts, a number or as many as an input arc took, or
states a removal alone: the firing reserves that most less the least it removes in the net it takes, and a token whose
net has not the room is passed over; so `Reach::new("Driver").count(1).removes(1)` swaps the one driver of a full
place, the function removing first. A net that arrives where an arc would reach such a place with no most is refused,
at a subnet's port by the arcs of either net. A read or survey arc has no reach, which does not compile: a transition
function that reads a token only reads its net. Every net shows its own ports on the wire, the nets that tokens carry
included. A token's net is encapsulated unless it is declared exposed, so the function changes it only at the ports
its arc names (see [Encapsulated nets](#encapsulated-nets)).

A reset arc with no least and a survey arc are for a place a transition only needs to empty, or to look at, when
something is there. A shop prices an order with whatever promotions are running, and a shop with none running still
sells things; a traffic light lets everyone waiting go in one firing while it is green:

```rust
b.transition("Price Order", (TakeArc::new(orders).named("order"), SurveyArc::new(promotions).named("promotions")), (priced.named("priced"), savings.named("savings").at_most_any()),
    |order: Lent<Order>, promotions: Vec<&Promotion>| { /* a receipt, and one saving per promotion that applies, maybe none */ });
b.transition("Go", (ResetArc::new(waiting).named("cars"), ReadArc::new(light).named("light")), (passed.named("passed").passing_on("cars"),),
    |cars: Vec<Lent<String>>, _green: &Colour| { /* every car waiting goes; the light is only read */ })
    .guard(Guard::function("green_and_waiting", ("light", "cars"), |light: &Colour, cars: &[&String]| {
        *light == Colour::Green && !cars.is_empty()
    }));
```

Without them each transition needs an "empty twin" guarded on the place being empty. A reset arc with no least may
take nothing, so `assert_no_source_transitions` does not count it: a transition whose only input is one fires for
ever, and `Go`, whose other arc only reads, would fire at every green taking nothing, which is why its guard asks for
someone waiting as well. `petritype/examples/shop.rs` runs the shop, its transition written as a wiring ([Wiring by
name](#wiring-by-name)), and `petritype/examples/traffic_light.rs` the light, one place whose token is its colour,
moved on by an unguarded `Change` (`cargo run -p petritype --example shop --features serde`, and `--example
traffic_light`). `DESIGN.md` §4.4 has the rules. On the wire each arc says what it declares
(PROTOCOL.md §5.1): `{"name": "cars", .., "does": "take", "list_of": "all", "at_least": 0}` for the reset arc.

## A place's limits

A place may declare a capacity, the most tokens it may hold, and a minimum, how many it keeps when tokens leave, both
fixed in its definition; a place may start below its minimum, and then only fills.

```rust
b.capacity(shelf, 12); // drawn `capacity 12` under its name
b.minimum(float, 2);   // drawn `keeps 2`
```

A transition is enabled only if its firing fits: room in each place an output arc feeds for the arc's most, less what
the firing takes from there, and the minimum left in each place it takes from. Against its capacity a place holds its
tokens, those out with a firing reserved or in flight, and the room such a firing reserved, so a failed firing's
tokens always fit back; `net.holding(place)` reads it, drawn as `3 here, 1 out, 1 coming`. An arc that takes all takes
no more than the minimum and the room allow, and its firing tells what it left behind (`LeftBehind`). A refusal to
fire names the place and the limit; a write from outside that would break one is refused whole (`NetError::PlaceFull`,
`BelowMinimum`); a load restores a marking below a minimum, never over a capacity; and a limit no firing could ever
meet is refused at build.

## Batch firing

A transition may fire in batches: one firing does it `times` times, as many as its tokens, filters, guard and places'
limits allow, from a least, 1 unless declared, to a most, any unless declared. It is one firing, with one id, one call
of the transition function, one landing or failure and one real-time limit, and it counts once against
auto-concurrency.

```rust
b.transition("Throw", (TakeArc::new(lumps).list_of(2).named("lumps"),), (pots.named("pot"),),
    |lumps: Vec<Lent<String>>| (lumps.chunks(2).map(|pair| format!("{}{}", *pair[0], *pair[1])).collect::<Vec<_>>(),))
    .batch_at_least(2)
    .batch_at_most(3); // drawn `batch 2..3`; `.batch()` alone is `batch`, 1 time to any
```

Each arc that takes declares a list and hands the transition function `times` times its weight, the first time's
tokens first; a read arc reads the first time's tokens once; an output arc's numbers are for one time, and the
function gives a `Vec` along every output arc. Below its least the transition is not enabled. An arc that takes all,
and a reach, are refused on a batch transition at build. `times` is fixed at the firing's first moment and told there,
and a function that asks for its firing reads it (`FiringInfo::times`).

## Auto-concurrency, threads and the real-time limit

Up to a transition's auto-concurrency of its firings, 1 unless declared, may be reserved or in flight at once, in no
promised order; `net.enabling_degree(t)` says how many more could start now. A transition function runs on a thread of
its own unless its transition is `inline`, which runs it on the thread of the call that launches it, or it is
[async](#async-functions). A tree of nets has one thread limit, the number the last call on any of its nets that stated
one stated (`Launch`, `Mode::ConcurrentWith`), 16 on every machine before any (`net.threads()`); a call that states none
is judged by it. Every function running on a thread anywhere in the tree counts against it, using `1 / per_thread` of a
thread until its firing lands or fails, or its try fails, and an abandoned one until its return is told; every net of
the tree reads that one count (`net.threads_in_use()`), and a net taken out with its token takes its own calls with it.
A firing launches only when its function can start at once; until then a step or a run leaves its transition waiting,
firable, its tokens in their places, and a fire by name is refused.

```rust
b.transition("Fetch", (TakeArc::new(urls).named("url"),), (pages.named("page"),), fetch)
    .auto_concurrency(20) // drawn `×20`
    .per_thread(10)       // drawn `10 per thread`: twenty fetches on two threads
    .real_time_limit(Duration::from_secs(30)); // else the net's, `b.real_time_limit(..)`, else five minutes
let mut net = b.build()?;
drivers::run(&mut net, Mode::ConcurrentWith { threads: NonZeroUsize::new(2).unwrap() }, Limits::default())?;
```

A firing that runs out of its real-time limit, counted in real time from its launch, fails as timed out. A transition
function on a thread cannot be stopped: it is abandoned, its result and writes refused, and until it returns nothing
launches in its net, the nets around it or the nets inside them (`net.abandoned()`). An inline one is never cut off:
it fails as timed out when it returns late.

## Async functions

`transition_async` declares a function that returns a future. It is handed owned loans (`Loan<T>` for a take,
`ReadLoan<T>` for a read, a list of either where a function on a thread gets a list), so the future may hold them
across its waits; it is `Send`. Each launch hands a task to the executor the program gave the outermost net, a
`Spawner` that says whether it runs work on threads of its own or only on the calling thread. An async function takes
no thread: auto-concurrency alone limits it.

```rust
b.transition_async("Fetch", (TakeArc::new(urls).named("url"),), (pages.named("page"),), |url: Loan<String>| async move {
    (get(&url).await,)
})
.auto_concurrency(100);
let mut net = b.build()?;
net.set_spawner(Spawner::on_own_threads(move |task| { pool.spawn(task); Ok(()) }))?;
```

With the `tokio` feature a program on Tokio gives its net the runtime in one line,
`net.set_spawner(petritype::tokio::current()?)?;`, a current-thread runtime being the calling-thread kind.

A launch with no spawner, or one it refuses, is refused before anything is taken. A firing that ends with its function
unfinished, past a limit or cancelled, stops it at the call that notices: its future is dropped, at once if it waits,
else when the step it is in returns, and only until then is it abandoned. A task the executor drops fails its firing as
cancelled, which ends a run. With an executor of the calling thread, a wait that would block it is refused
(`WaitWouldBlock`): the program polls its executor and lands with `catch_up`, woken by `wake_on_return` if it likes.
An async function does not yet reach into the nets its tokens carry.

## Firings that wait for their launch

A transition may declare that its firings wait for their launch. A firing chosen for it, by a fire, a step or a run, is
then reserved: it has its id and holds its tokens, but takes no thread and does not start its transition function
until it is launched, the transition's oldest or one named by id, with a value the function reads as
`FiringInfo::launch_value`. The parameters the function names are read at the launch.

```rust
let approve = b.transition("Approve", (TakeArc::new(claims).named("claim"),), (paid.named("paid"),), pay)
    .waits_for_launch() // drawn `waits for launch`
    .id();
let mut net = b.build()?;
let reserved = net.fire(approve)?.expect("named: reserved, or refused"); // the claim is held from now
net.launch(reserved.id(), Value::Bool(true))?; // or `net.cancel(reserved.id())`, the claim back
```

A reservation counts against auto-concurrency, holds back nothing of lower priority until its launch, and is never
waited for: a net with only reservations left is at rest. It is not launched while its transition is switched off, and
a cancel fails it, switched on or off, its tokens back. `net.firings_reserved()` lists them.

## Tries, and a failure that switches a transition off

A transition, or its net for each transition that does not, may declare its tries, how many times a firing's
transition function may be started; the wait between them, a timing handed the instant a try was found failed and the
try's number; and that a failure switches it off. Without them: 1 try, a wait that doubles from 1 second
(`Timing::doubling`), no switch-off.

```rust
b.transition("Charge", (TakeArc::new(orders).named("order"),), (receipts.named("receipt"),), charge)
    .tries(3)
    .wait_between_tries(Timing::after(Duration::from_secs(30))) // drawn `tries 3, waits 30s`
    .switched_off_when_failed(true);                            // drawn `switched off when failed`
```

A transition function that fails or runs out of its real-time limit while tries remain fails only its try: the same
firing, with its id, tokens and binding, holds them between tries and tries again once due (`Event::TryFailed`,
`TryLaunched`), and a failed try leaves nothing behind. A cancel, a passed deadline and a result that cannot be placed
fail the firing whatever tries remain. Where a transition declares that a failure switches it off, a firing of it that
fails, a cancel excepted, switches it off in the same change and ends no run; it stays off until switched on
(`net.switch_on(t)`), and its firings reserved or between tries wait until then. `rules/firing.md` and
`rules/places.md` state all of this in full.

## Controls and token styles

A net can declare, as data, how its tokens look and which buttons it wants. A viewer draws them with widgets it
already has and never names the net; pressing one asks a function written beside the net for one command, which the
net applies whole or refuses whole, so whatever it does is an ordinary event. The traffic light gives its token the fill of the lamp it lights and fills its place
with it, and offers four controls: a text box that adds a car, a button that changes the light, a button that holds it
and a select of reasons that lets it go:

```rust
b.styled(light);                                   // Colour: TokenStyle, red #ff6347, green #32cd32, amber #ffa500
b.place_style(light, PlaceStyle::fill_token());    // Light is drawn in its token's fill
b.control(Control::fire("change", "Change", change));
b.control(car);                                    // + Car: a text box on Waiting, `Car N` when nothing is typed

net.press("car", Value::Text("Taxi".into()))?;     // Pressed::Applied: an `Added` in Waiting
net.style(light.id(), token).and_then(|style| style.fill);   // Some(Rgb(0xff, 0x63, 0x47)) while it is red
```

A press's value is checked against the control's kind (a button none, a toggle a boolean, a slider a number in range,
a select one of its options, a text box a string) before its function is asked. Served by `petritype-runner` the controls
are `topology.controls`, a press is `press {control, value?}`, and a styled token carries its `fill` (PROTOCOL.md
§5.1, §6). `petritype/examples/traffic_light.rs` presses them after its script (`cargo run -p petritype --example
traffic_light --features serde`); `DESIGN.md` §18 has the decisions.

## Wiring by name

A transition function is wired to a net by position (a tuple of inputs is its parameter list, a returned tuple fills
the outputs in order), by type (a routed return), or by name: a library function takes and returns structs that name
no place and no arc, and each net wires their fields its own way.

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

`PricingArcs` and `PricedArcs` are generated: each input field takes any arc that hands over its shape (a filtered take
would do as well, and a net parameter fills a field of its type through `Param::named(..)`), and each output field a
place that accepts it, an `Option<T>` field zero or one token and a `Vec<T>` field any number. The field names its arc
on both sides, so an arc in a struct of inputs has no `.named(..)`, and a compile error says so. The order of the
fields is the order of the arcs the net and the wire see, and a wrong arc is a compile error at the field. A struct of
inputs is one position of the input tuple; a struct of outputs is all of the outputs. Neither has the tuples' cap.
`petritype/examples/shop.rs` prices orders this way (`cargo run -p petritype --features serde --example shop`), its net
in `petritype/examples/shop/net.rs`; `DESIGN.md` §4.4 and §4.5 have the rules.

## Crates

| crate | what it is |
|---|---|
| `petritype` | the builder, `Net`, events, checks, drivers, commands, snapshots |
| `petritype-derive` | `#[derive(Routed)]`, `#[derive(Inputs)]` and `#[derive(Outputs)]`, re-exported as `petritype::Routed`, `petritype::Inputs` and `petritype::Outputs` |
| `petritype-dot` | Graphviz DOT text of a `Net` or a `Snapshot` |
| `petritype-layout` | the layered layout of a net (ranks, orders, groups open in frames or closed as boxes, ghosted hubs, a subnet place as one box holding its ports) in plain `Point`s and `Bounds` any renderer converts; the Bevy visualiser (not yet public) draws with it |
| `petritype-activity` | a net's activity as a fast and a slow level per place and transition, fed by its events and decaying on wall time or on firings, and the activity thumbnail it lights: a grid of cells from the layout, a colour per cell and an SVG writer, with no graphics dependency |
| `petritype-runner` | turns your binary into a net process speaking the shared [net protocol](https://github.com/olenive/petritype/blob/main/PROTOCOL.md) on stdin and stdout, for any host that spawns it |
| `petritype-bevy` | separate repository, not yet public: a Bevy visualiser that mirrors a running net into entities |

## Core Idea

A Petri net has two kinds of nodes connected by directed arcs:

- **Places** hold tokens of one declared type.
- **Transitions** consume tokens from input places, run a function, and
  land the results in output places.

A transition is enabled when it is switched on, a binding exists, its
firing fits its places' limits, and fewer of its firings are reserved or in
flight than its auto-concurrency. A binding is a choice of tokens for its
input arcs, as many as each needs, that their filters and its guard accept,
while each inhibitor arc finds fewer than its count; a reset arc with no
least and a survey arc accept whatever their place holds, nothing included.
An enabled transition is firable once any delay has passed and nothing of
higher priority in its net is firable or in flight. A firing consumes the
tokens it takes, runs its transition function and lands the outputs. The
tokens across all places are the live state of the system.

### Where this sits among Petri nets

In the literature a net whose tokens carry data is a *coloured Petri net*: a
token's value is its colour, and the type a place holds is its colour set. That
is what petritype builds, with Rust types as the colour sets, guards as guards
and transition functions in place of arc expressions. A place is a bag, as in
the textbook; it keeps its tokens in order of arrival, and where several
would do the engine takes the oldest, so a run of one firing at a time
repeats. What differs is that the net is run as the program itself, with no
state-space analysis. A token that carries a net of its own
([Nets as tokens](#nets-as-tokens)) is what the literature calls *nets within
nets*, or object nets. A place that holds a net of its own
([Subnet places](#subnet-places)) is nearest to the *substitution place* of the
hierarchical coloured nets, joined to the net around it through port places as
there, with a net of its own inside that steps by its own rule.

Colour in that sense has nothing to do with the fill a token may be given for
display ([Controls and token styles](#controls-and-token-styles)).

## Anatomy of a transition

| term | what it is | who writes it |
|---|---|---|
| **transition** | name + input arcs + output arcs + transition function + optional placement function + optional guard, priority and timing | you, in the builder |
| **transition function** | a transition's own function; knows nothing about places | you, usually it already exists |
| **placement function** | named; handed the transition function's result alone, it answers which token goes along which output arc, in what order; composed onto the transition function with `function.placement_function("route", f)` | you, next to the net, where the arc handles are in scope |
| `Placement` | what a placement function answers: an ordered list of typed (output arc, token) pairs, each arc named by its handle, `arc.arc_ref()` | returned, not written |
| `land` | the engine step that applies whatever the transition function or placement function returned | nobody; internal |

Without a placement function, a transition function gives its result per
output arc in one of three ways, chosen by its return type, and the tokens
land arc by arc in the order the arcs are declared:

- **Positional**: a tuple; position *i* goes to the *i*-th output arc. Use when
  output places share a type.
- **Named**: a struct deriving `Outputs`; each field goes to the arc named for
  it. Use for a library function several nets wire.
- **Routed**: any other value; each payload goes along the one output arc whose
  place has its type (two such arcs are `AmbiguousOutput`). Use when types are
  distinct.

With a placement function the transition function returns any value, and
the placement function's `Placement` names each arc by a handle taken from
it; its tokens land in the order of the list, so two arcs into one place may
be interleaved. Use it for data-dependent routing among arcs into same-typed
places, dynamic fan-out, or an order of arrival. Only a placement function
answers a `Placement`: a transition function that returns one does not
compile. It keeps domain functions unchanged when the net's connectivity
changes, the decision living beside the net. A drawing shows it as
`placement route`, and the wire lists it as `{"function": "route"}`.

A value sent along two arcs is cloned by the transition function.

## Licence

MIT. See [LICENSE-MIT](https://github.com/olenive/petritype-rs/blob/main/LICENSE-MIT).
