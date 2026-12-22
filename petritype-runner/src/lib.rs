//! Serve a petritype net over the net protocol on stdin and stdout.
//!
//! The protocol is newline-delimited JSON, specified once for every runtime
//! and viewer in
//! [PROTOCOL.md](https://github.com/olenive/petritype/blob/main/PROTOCOL.md)
//! (version 4). A host (a server's worker, the Bevy viewer)
//! spawns a net process, asks it to `describe` and `load` a net, and then
//! drives and watches it with `get_state`, `fire`, `step`, `start`, `inject`
//! and the rest, reading the notifications the process writes as the net
//! changes.
//!
//! A net's transition functions are the author's code, so the net process
//! is always the author's own binary. It lists the nets it carries and
//! hands over to [`main`]:
//!
//! ```no_run
//! use petritype::{Lent, Net, NetBuilder, TakeArc};
//! use petritype_runner::{Hosting, LoadError, NetEntry, ParamSpec, Params};
//!
//! /// A factory takes the load parameters as JSON and returns a built net.
//! fn build(params: &Params) -> Result<Net, LoadError> {
//!     let trucks = params["trucks"]
//!         .as_u64()
//!         .ok_or_else(|| LoadError::InvalidParams("trucks must be a number".into()))?;
//!     let mut b = NetBuilder::new();
//!     let inbox = b.place::<u64>("Inbox");
//!     let out = b.place::<u64>("Out");
//!     b.seed(inbox, 0..trucks);
//!     b.transition("Double", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u64>| (*n * 2,));
//!     Ok(b.build()?)
//! }
//!
//! fn main() -> std::process::ExitCode {
//!     petritype_runner::main([
//!         NetEntry::new("doubler", build)
//!             .description("Doubles numbers")
//!             .param(ParamSpec::new("trucks", "u64").default(2)),
//!         NetEntry::new("doubler-24-7", build)
//!             .param(ParamSpec::new("trucks", "u64").default(0))
//!             .hosting(Hosting::Continuous),
//!     ])
//! }
//! ```
//!
//! `binary --describe` prints what it carries as one JSON line; `binary`
//! with no arguments serves the protocol. `--net <name>`, with either,
//! carries the one net registered as `<name>` and no other, so that
//! `describe` lists it alone: a host replays a shared transcript of
//! PROTOCOL.md §11, which may pin `describe` in full, against the binary
//! started that way. While serving, a `println!` in a transition function
//! goes to stderr, never into the protocol stream (Unix).
//!
//! A program that builds a net and fires it from its own code (a game, a
//! simulation) can be watched too: it gives the net to a [`HostServer`],
//! which listens on a TCP port, and a viewer on the same machine attaches
//! to read it. Nothing is loaded or driven over that connection, and
//! nothing on it is authenticated or encrypted, so it is for loopback use;
//! see [`Host`] and [`HostServer`].
//!
//! # Layers
//!
//! - [`protocol`]: the wire shapes as serde types, keyed by names, with
//!   string token ids. Nothing there knows about a [`Net`](petritype::Net).
//! - [`Owner`]: the state machine. It turns an [`Input`] into the
//!   [`Outgoing`] lines it causes, launches through the library's public
//!   calls alone, reads every instant from the loaded net's clock and every
//!   real time from its source, and writes nothing, so a host or a test can
//!   embed it without a
//!   process: the net starts a thread for each transition function that is
//!   not inline, and [`Owner::wake_on_return`] says when one returns.
//! - [`main`]: the stdout guard, a reader, a writer, a heartbeat, and the
//!   loop around the owner, which waits for a request, a transition
//!   function's return, the earliest real-time limit or, while a run goes,
//!   the next thing due on the clock ([`Owner::wake_in`]), and for nothing
//!   else.
//! - [`Host`]: the state machine around a net the program owns, and
//!   [`HostServer`], the TCP listener in front of it, whose limits a
//!   [`HostServerConfig`] sets.
//!
//! # How a Rust net looks on the wire
//!
//! - Every firing is reported as `launched` then `landed` or `failed`, each
//!   with the firing's id in its net, and `enabled` after each batch that
//!   changed a transition's entry or the threads in use against the thread
//!   limit `load` stated. `fire`, `step`, `launch` and a press that fires
//!   or launches answer at launch, or, with `wait`, once what they launched
//!   has ended; a firing of a transition that waits for its launch is
//!   reserved, listed apart and never waited for, until a `launch`. A
//!   transition function runs on a thread of its own unless its transition
//!   is inline or async, an async one as a task of the executor the host
//!   gave ([`main_with_spawner`], [`Owner::set_spawner`]), and a topology
//!   says which as its transition's `runs`; its landing is told when it
//!   returns. Any number of firings are in flight, and every request is
//!   handled when it arrives, `reset` and `load`, which cancel what is in
//!   flight, among them, and a read addressed into a net a firing holds,
//!   which reads it as it was at that launch. A running net fires one
//!   transition at a time. A timed transition tells its timing and since
//!   when it is enabled and when it is due; a run given `until` on a clock
//!   that stands still advances it, and one with nothing left stops for the
//!   clock, or on a clock that moves sleeps until what is next due; on
//!   either clock a run that stops at `until` with something due by then
//!   left undone, and nothing in flight, says what.
//! - A firing inside an inner net, which an unnamed `fire`, a run's turn or
//!   a `launch` addressed to that net makes, is launched, run and landed
//!   within that request: the owner answers nothing else while its
//!   transition function runs. The heartbeat counts the firings reserved,
//!   those in flight and the abandoned functions in the whole tree and
//!   names the firing launched earliest, with its net's `path` and
//!   `nested_id` for one inside ([`StatusCell`]).
//! - Token labels are the token's `Debug`, cut to 1000 characters, the
//!   `"..."` that ends a cut one among them; a token on a place marked
//!   `serializable` also has a JSON form, which is what `inject` and
//!   `get_token`'s `kind: "json"` need.
//! - `set_param` sets a net-wide parameter registered with
//!   `NetBuilder::serializable_param`; one that names a `transition` is
//!   `invalid_params`.
//! - A token that carries nets of its own (`petritype::Nested`, a place
//!   declared with `place_nested`) lists them in `nets` wherever a token is
//!   given in full, and the reads and `inject` take a `path`, a list of
//!   steps from the loaded net down
//!   (`[{"place": "Depot", "token": "0", "net": "cabin"}]`,
//!   [`protocol::PathStep`]), or a `nested_id` to act on one of them
//!   (PROTOCOL.md §12). What happens inside arrives as one `nested`
//!   notification around the inner net's own, with that net's own
//!   `marking_version`, and the wrapper carries the outer net's, which
//!   moves when the inner event changes a port place of one of the outer
//!   net's subnets (below). A firing that takes or reads a token tells
//!   each net the token carries directly that it holds it, and lets it go,
//!   in that net's own stream (`held`), each moving that net's version. An
//!   unnamed `fire` and a running net fire one
//!   transition in the order the nested places' stepping rules give
//!   (`petritype::Stepping`, which the topology writes as each such place's
//!   `stepping`). Progress is per net: an inner firing is counted in the
//!   progress of the net it was in, and no other.
//! - A subnet place (`NetBuilder::subnet_place`) holds a net of its own,
//!   its subnet, addressed by the step `{"place": "Level 1"}` and served as
//!   one more inner net (PROTOCOL.md §12.7). The net around it names a port
//!   of the subnet by the pair: `port` beside `place` in an object, and
//!   `{"place", "port"}` ([`protocol::PlaceName`]) where a place is named
//!   by position. A port's tokens carry the subnet's ids, are projected by
//!   the subnet's filter, and are told once, by the net that changed them;
//!   that notification carries the other net's new version too, as
//!   `subnet_marking_versions` or `outer_marking_version`.
//! - A net's groups (`NetBuilder::group`), a label on parts of one net that
//!   only drawings read, are in its topology: `groups` lists them in
//!   declared order, and each place, subnet place and transition in one
//!   carries its `group` (PROTOCOL.md §5.1). Each inner net's topology
//!   carries its own groups, and a port listed in a subnet place's `ports`
//!   carries none, its group being the subnet's. No notification, marking
//!   entry or log entry names a group.
//! - A topology's arcs are as their definitions declare them (PROTOCOL.md
//!   §5.1): each with its name; an input with what it `does` (`take`,
//!   `read` or `inhibit`; a reader keeps any other word), its `list_of`
//!   where it declares a list (a number, or `"all"` with its `at_least`) or
//!   an inhibitor arc's `count`, its filter and the places it reaches, each
//!   with what the transition function puts and removes there; and an
//!   output with how many tokens it carries (`count`, or `at_least` and
//!   `at_most`) and the input arc it `passes_on`, if any.
//! - A place that declares keys (`NetBuilder::key`) lists them with their
//!   kinds as `keys`, and its tokens carry theirs as `keys` wherever a token is
//!   given, `produced` entries included (PROTOCOL.md §13). `query` asks for
//!   the tokens a filter keeps and `distinct` for a key's values, from the
//!   net's key index; `set_filter` projects one net, the outer one or an
//!   inner one, through a filter, so that reads list only what it keeps,
//!   with `matching` beside `count`, and a notification about a token it
//!   hides arrives as `hidden {kind, place}`.

#![warn(missing_docs, missing_debug_implementations, unreachable_pub)]
#![forbid(unsafe_code)]

mod errors;
mod host;
mod io;
mod lines;
mod owner;
mod projection;
pub mod protocol;
mod registry;
mod time;
mod translate;

pub use host::{Host, HostServer, HostServerConfig};
pub use io::{main, main_with_spawner};
pub use owner::{InFlightNow, InnerAddress, Input, LongestNow, Outgoing, Owner, StatusCell};
pub use registry::{Factory, Hosting, LoadError, NetEntry, ParamSpec, Params};
