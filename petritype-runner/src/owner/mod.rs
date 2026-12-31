//! The state machine at the heart of the runner (DESIGN §19.3.2–§19.3.6,
//! §19.3.11 for nested nets, §19.3.12 for keys, queries and the
//! connection's projection, and §19.3.17 for subnet places).
//!
//! [`Owner`] owns the registry and the loaded net and turns each [`Input`]
//! into the [`Outgoing`] lines it causes. It creates no threads of its own:
//! the net starts a thread for each transition function that is not inline,
//! and the function given to [`Owner::wake_on_return`] tells the caller
//! when a function returns, for it to feed [`Input::Returned`]. Every
//! instant it tells is read from the loaded net's clock ([`Net::now`]) as
//! it is told, and every real time it counts, how long a firing took and
//! when a firing in flight runs out of time ([`Owner::wake_in`]), from that
//! clock's source of real time ([`Net::real_time`]). It writes nothing, so
//! every behaviour of the protocol can be tested by feeding it inputs, a
//! net's clock moved by hand among them, and reading what comes out.

mod address;
mod args;
mod clock;
mod commands;
mod dispatch;
mod events;
mod firing;
mod held;
mod hosted;
mod lifted;
mod naming;
mod numbers;
mod placed;
mod reads;
mod refused;
mod room;
mod roster;
mod under_way;
mod waiting;

use std::collections::{HashMap, VecDeque};
use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use petritype::{FiringId, InputToken, Net, NetId, PlaceId, SystemTime, Topology};

use crate::errors::{CoreError, code_of, outside_words};
use crate::projection::{LeftOut, Projection};
use crate::protocol::{
    self, Describe, ErrorCode, LogEntry, Notification, PathStep, Request, Response,
};
use crate::registry::{NetEntry, Params};
use crate::time::iso8601;
use crate::translate::Names;

use events::enablings;
use numbers::Numbers;
use room::Room;

/// What the heartbeat thread reads: what is in flight in the loaded net's
/// tree ([`InFlightNow`]), as the owner last read it from the library.
///
/// The owner writes it ([`Owner::new`] says when) and a heartbeat reads it:
/// [`main`](crate::main)'s writes it as the heartbeat's `reserved`,
/// `in_flight`, `abandoned` and `longest`.
pub type StatusCell = Arc<Mutex<InFlightNow>>;

/// What is in flight in the loaded net's tree, as a heartbeat tells it
/// (PROTOCOL.md §7.2), read from the library's
/// [`Net::in_flight_summary`]: how many firings are reserved, how many are
/// in flight, how many abandoned functions have not returned, and the firing
/// launched earliest. All nothing while no net is loaded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct InFlightNow {
    /// The firings reserved and not yet launched, in the loaded net and
    /// every net inside it.
    pub reserved: usize,
    /// The firings in flight, in the loaded net and every net inside it.
    pub in_flight: usize,
    /// The firings between tries, in the loaded net and every net inside
    /// it.
    pub between_tries: usize,
    /// The abandoned functions that have not returned and keep it from
    /// launching.
    pub abandoned: usize,
    /// The firing in flight launched earliest, if one is.
    pub longest: Option<LongestNow>,
}

/// The firing in flight launched earliest, as [`InFlightNow`] names it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LongestNow {
    /// The firing's id, in its net.
    pub firing: u64,
    /// Its transition's name, in its net.
    pub transition: String,
    /// When it was launched.
    pub launched_at: SystemTime,
    /// Where its net is, for a net inside the loaded one; `None` for the
    /// loaded net's own.
    pub address: Option<InnerAddress>,
    /// Whether its cancel was asked and it has not ended, as the library
    /// tells it ([`petritype::LongestFiring::cancel_asked`]).
    pub cancel_asked: bool,
}

impl InFlightNow {
    /// The heartbeat that tells this, with the loaded net's marking stamp
    /// and whether it runs.
    pub(crate) fn heartbeat(self, marking_stamp: u64, running: Running) -> Notification {
        Notification::Heartbeat {
            reserved: self.reserved as u64,
            in_flight: self.in_flight as u64,
            between_tries: self.between_tries as u64,
            abandoned: self.abandoned as u64,
            longest: self.longest.map(|longest| {
                let (path, nested_id) = longest.address.map_or((None, None), |address| {
                    (Some(address.path), Some(address.nested_id))
                });
                protocol::Longest {
                    firing: longest.firing,
                    transition: longest.transition,
                    launched_at: iso8601(longest.launched_at),
                    path,
                    nested_id,
                    cancel_asked: longest.cancel_asked,
                }
            }),
            marking_stamp,
            running: running.is,
            running_stamp: running.stamp,
        }
    }
}

/// Where an inner net is, as the wire names it (PROTOCOL.md §12.1): its
/// `path` from the loaded net and its `nested_id`, the two fields that a
/// `fire` answer and a log entry carry for a firing inside an inner net.
/// [`LongestNow`] holds one for a firing in an inner net.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct InnerAddress {
    /// The net's path, one step per level from the loaded net down.
    pub path: Vec<PathStep>,
    /// The net's nested id, as the wire writes it.
    pub nested_id: String,
}

/// How many entries `get_log` keeps (PROTOCOL.md §8).
const LOG_CAPACITY: usize = 1000;

/// What a transition function's return calls ([`Owner::wake_on_return`]).
type Wake = Arc<dyn Fn() + Send + Sync>;

/// One thing that happened to the runner.
#[derive(Debug)]
pub enum Input {
    /// A request line, already parsed.
    Request(Request),
    /// A transition function of the loaded net has returned, a function the
    /// engine abandoned among them: what the function given to
    /// [`Owner::wake_on_return`] says. The owner lands what has returned,
    /// tells what that changed, and answers the requests it ended.
    Returned,
    /// The time [`Owner::wake_in`] asked for has come, or the owner
    /// [wants one](Owner::wants_tick): a firing in flight whose time is up
    /// fails, and a running net that is free takes its next turn.
    Tick,
}

/// One thing the caller of [`Owner::handle`] must do, in order.
#[derive(Debug)]
pub enum Outgoing {
    /// A notification or a response, serialised, without its newline. Lines
    /// must be written in the order they come.
    Line(String),
    /// `shutdown` was answered: stop reading and exit once the lines before
    /// this one are written.
    Exit,
}

/// Whether the loaded net runs, and how often that has changed since the
/// process began: the `running` and `running_stamp` that every line and
/// every answer that tells one tells together (PROTOCOL.md §4). One value,
/// so that no line pairs one with an older or a newer other.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Running {
    pub(crate) is: bool,
    pub(crate) stamp: u64,
}

impl Running {
    /// Says whether the net runs: the one way it changes, which raises the
    /// stamp by one, and leaves it where nothing changes, at a `stop` of a
    /// net at rest say.
    fn set(&mut self, running: bool) {
        if self.is != running {
            self.is = running;
            self.stamp += 1;
        }
    }
}

/// What the heartbeat thread reads besides the status cell: whether the
/// net runs, mirrored after every [`Owner::handle`] and also just before a
/// transition function runs inline. The marking stamp and whether a net
/// is loaded are not here: [`main`](crate::main) hands them to the writer
/// with each batch of lines, so that a heartbeat carries the marking stamp
/// of the lines written before it.
#[derive(Debug, Default)]
pub(crate) struct Gauges {
    /// The [`Running`] last told, its stamp above its lowest bit and
    /// whether the net runs in it: one number, so that the two are read as
    /// they were told, together.
    running: AtomicU64,
}

impl Gauges {
    /// Keeps `running` for the heartbeat.
    fn tell(&self, running: Running) {
        let told = running.stamp << 1 | u64::from(running.is);
        self.running.store(told, Ordering::Relaxed);
    }

    /// What was last told.
    pub(crate) fn running(&self) -> Running {
        let told = self.running.load(Ordering::Relaxed);
        Running {
            is: told & 1 == 1,
            stamp: told >> 1,
        }
    }
}

/// The runner's state machine: the registry, the loaded net and everything
/// the protocol keeps about it.
///
/// Feed it [`Input`]s with [`handle`](Owner::handle) and do what the
/// [`Outgoing`]s it returns say. [`main`](crate::main) does exactly that with
/// stdin, stdout and threads; a test or an embedding host can do it with none
/// of them.
pub struct Owner {
    nets: Vec<NetEntry>,
    status: StatusCell,
    gauges: Arc<Gauges>,
    heartbeat: Duration,
    /// Loads and resets so far: 0 until the first `load`.
    generation: u64,
    /// Never decreases, and continues across `load` and `reset`.
    marking_stamp: u64,
    loaded: Option<Loaded>,
    /// The highest number applied from each viewer (PROTOCOL.md §6.7),
    /// which continues across `load` and `reset`.
    numbers: Numbers,
    /// Set when a run's turn ended within the last `handle`, an inline
    /// transition function or a firing inside, and it could take the next
    /// at once.
    poke: bool,
    /// The loaded net is the host program's ([`Owner::hosted`]): the wire
    /// reads it and never loads, fires or changes it.
    hosted: bool,
    /// What the caller gave [`Owner::wake_on_return`], which every net the
    /// owner installs calls when a transition function returns.
    wake: Option<Wake>,
    /// What the caller gave [`Owner::set_spawner`], which every net the
    /// owner installs hands the tasks of its async functions to.
    spawner: Option<petritype::Spawner>,
    /// Set by a transition function's return, so that whichever input comes
    /// next lands what has returned first.
    returned: Arc<AtomicBool>,
    /// Someone reads the lines that tell of a hosted net's changes. While
    /// nobody does, [`host_changes`](Owner::host_changes) builds no line
    /// and keeps the rest. Always true for a net the wire loads.
    listening: bool,
}

/// One generation of one net, and what the runner keeps about it
/// (DESIGN §19.3.3).
struct Loaded {
    entry: usize,
    /// The entry's name: what `get_state` calls the net.
    name: &'static str,
    params: Params,
    net: Net,
    /// The clock `load` named, which a `reset` makes again: the real clock
    /// for a hosted net, whose clock is the host program's.
    clock: clock::Named,
    /// The rate of the net's clock as the request that set it last gave it,
    /// where that was a whole number: what the wire tells of a rate past
    /// 2^53, which the clock's `f64` rounds.
    whole_rate: Option<i64>,
    topology: Topology,
    names: Names,
    /// Whether the net runs, and how often that has changed, which goes on
    /// from the net this one replaced.
    running: Running,
    /// The thread limit `load` stated (PROTOCOL.md §6.2), which a `reset`
    /// states again; `None` where it stated none. The limit in force and
    /// the threads in use are the library's to tell ([`Room::of`]).
    threads: Option<NonZeroUsize>,
    /// The threads in use, and whether the system refused a thread, as the
    /// last `enabled` told them, or as the net was installed.
    last_in_use: Vec<(u32, u64)>,
    last_refused: bool,
    /// The loaded net's own firings told launched and not yet landed or
    /// failed, oldest first: what each took and when, for its log entry,
    /// its `duration_ms` and its time limit.
    flights: Vec<Flight>,
    /// The loaded net's own firings told reserved and not yet launched or
    /// failed, oldest first: what each took, for its log entry.
    reserved: Vec<ReservedFlight>,
    /// The firings of the nets inside told reserved or launched and not yet
    /// landed or failed, by their net's nested id and their id there: what
    /// each took and when, for its log entry, and when its try in flight is
    /// out of time.
    inner_flights: HashMap<(NetId, FiringId), InnerFlight>,
    /// The places of its own net where a firing reserved room, by its net
    /// (`None` for the loaded net) and its id there, from its `reserved` or
    /// `launched` to its `landed` or `failed`: where its end frees room, a
    /// change of a port place there (PROTOCOL.md §12.7). Only firings that
    /// reserved room in their own net are kept.
    room_held: HashMap<(Option<NetId>, FiringId), Vec<PlaceId>>,
    /// Where each firing changes who holds a token by its end, by its net
    /// (`None` for the loaded net) and its id there (PROTOCOL.md §12.7).
    reading: HashMap<(Option<NetId>, FiringId), held::Reading>,
    /// How each firing that a request or the run waits for ended, as its
    /// `landed` or `failed` told it, by its net and its id there; kept from
    /// its line until the answer is written.
    ends: HashMap<(NetId, FiringId), End>,
    /// The `fire` and `step` requests whose answer waits for their firings
    /// to end, in arrival order.
    waits: Vec<Waiting>,
    /// The run's own firing in flight: the next turn comes once it has
    /// ended.
    turn: Option<petritype::Firing>,
    /// The firings that the run launched in nets inside and that wait between
    /// tries: a later try of one, in flight, is the run's own firing again.
    turns_inside: Vec<petritype::Firing>,
    /// The first failure told in the tree while the net ran, a cancel
    /// excepted, whoever launched the firing: its net, its id there and
    /// its words. It stops the run ([`drive`](Owner::drive)).
    failed_while_running: Option<((NetId, FiringId), String)>,
    /// The functions this net, or a net inside it, took on from the nets it
    /// replaced, still running: what an entry of `abandoned` and a
    /// `function_returned` of one name, the nets being gone.
    carried: Vec<Carried>,
    /// The keys that what a request found to land failed while the net ran,
    /// on which the run stops once the request is answered
    /// ([`drive`](Owner::drive)).
    key_landed: Option<petritype::KeyRefused>,
    /// Every transition's entry as the last `enabled` left it, or as it
    /// stood at `load` or `reset`.
    last_enabled: Vec<(String, protocol::Enabling)>,
    /// Whether a run's turn is telling what its first call did, the tries
    /// due that it launched and what it landed, and goes on to its own
    /// firing: the `enabled`s wait for what that comes to, and with them the
    /// answers, so that a turn tells each once
    /// ([`turn_told`](Owner::turn_told)).
    turn_goes_on: bool,
    /// Whether a turn has told such changes whose `enabled`s it has not.
    enabled_owed: bool,
    log: VecDeque<Logged>,
    log_seq: u64,
    progress: ProgressKept,
    idle: bool,
    /// The instant the run `start` named runs to, its `until`, on the
    /// loaded net's clock (PROTOCOL.md §6.3): `None` for a run with none,
    /// and while the net does not run.
    until: Option<SystemTime>,
    /// On a clock that moves, once the run's turn at its `until`, its last,
    /// launched something, that turn's piece of work
    /// ([`Net::last_piece_of_work`]), on whose answers the run's stop is
    /// read once the turn has ended.
    until_turn: Option<u64>,
    /// Whether the clock came to `until` while a firing held the run, its
    /// own in flight, or before one in flight then had returned and landed
    /// ([`look_at_until`](Owner::look_at_until)): the run launches nothing
    /// more, and stops once its own firing has ended (`rules/time.md` 21).
    over: bool,
    /// Whether a try due was held back for the run's `until`: the runner
    /// launches it once the run has stopped, as any of a net not running.
    tries_held: bool,
    /// The clock's reading as the owner last began to launch the tries due
    /// ([`catch_up`](Owner::catch_up)), and as it last gave a run its turn:
    /// an instant counts as woken at once the clock read it then, so that
    /// what comes due after is woken for though the clock has passed it by
    /// the time the wait is worked out ([`Owner::wake_in`]).
    tried_at: SystemTime,
    looked_at: SystemTime,
    /// Whether a call since then, a request's or a turn's, launched or
    /// cancelled a firing, or a request switched a transition on: what it
    /// let go of may have held back a try due before, or a deadline passed
    /// in a net it held, which the call, looking for those first, left
    /// ([`Owner::wake_in`]). Or whether a request set a parameter, by which
    /// a try may be due before then, or its wait have failed. Or whether that call or a turn met a failure
    /// that ends the run, which holds back the tries due until it has
    /// stopped.
    let_go: bool,
    /// Once a run's turn has fired nothing, when an answer of what reads
    /// outside the net that the turn went by is to be asked again
    /// ([`Net::recheck_kept`]): the next look, though the clock passes it
    /// before the wait is worked out ([`Owner::wake_in`]). `None` where a
    /// look now would ask nothing, the run's own firing in flight say.
    recheck_at: Option<SystemTime>,
    /// Whether the run's last turn fired nothing and went on to a turn
    /// more ([`a_turn_more`](Owner::a_turn_more)): the next turn does not.
    went_on: bool,
    /// One record per live inner net, by nested id (PROTOCOL.md §12.3).
    inner: HashMap<NetId, Inner>,
    /// The nets the marking holds inside the loaded one, as they were last
    /// looked at: what says which records are to be made and which to be
    /// dropped.
    roster: roster::Roster,
    /// Inner nets that have had events since their enabled set was last
    /// compared or taken afresh, in the order they first had them.
    touched: roster::Touched,
    /// The connection's projection of the outer net (PROTOCOL.md §13.4),
    /// while `set_filter` has set one. A generation's own: `load` and
    /// `reset` clear it.
    projection: Option<Projection>,
    /// What the lines of the outer net's firings under way left out, which
    /// their `failed`s leave out too, whatever filter is set by then.
    left_out: LeftOut,
    /// The loaded net's subnet places (PROTOCOL.md §12.7).
    seats: Vec<Seat>,
    /// The loaded net's places that hold nets ([`holding`]): empty for a
    /// flat net, which never holds an inner net.
    holding: Vec<PlaceId>,
    /// Whether a transition of the loaded net declares a timing or more
    /// than one try ([`comes_due`]): in a net that holds no nets, only then
    /// can something come due as a turn looks
    /// ([`a_turn_more`](Owner::a_turn_more)).
    comes_due: bool,
    /// The tokens each `landed`, `added` and `mutated` names and who holds
    /// each net, as an observer of the net read them at each event, until the
    /// batch that tells them is drained.
    watched: Arc<Mutex<placed::Watched>>,
}

/// One subnet place of a net, as the owner keeps it (PROTOCOL.md §12.7):
/// the place, its subnet's nested id, and the places the net has for the
/// subnet's ports, its *windows* (DESIGN §6.7), each with the port's own id
/// in the subnet. A subnet lives as long as its net, so a net's seats never
/// change.
#[derive(Debug, Clone)]
struct Seat {
    place: PlaceId,
    id: NetId,
    windows: Vec<(PlaceId, PlaceId)>,
}

/// The subnet places of `net`, in declaration order.
fn seats_of(net: &Net) -> Vec<Seat> {
    net.places()
        .filter(|(_, info)| info.subnet)
        .filter_map(|(place, _)| {
            let subnet = net.subnet(place)?;
            let windows = net
                .places()
                .filter(|(_, info)| info.port_of == Some(place))
                .filter_map(|(window, info)| Some((window, subnet.place_named(info.name)?)))
                .collect();
            Some(Seat {
                place,
                id: subnet.id(),
                windows,
            })
        })
        .collect()
}

/// The net around a subnet: the net that holds its subnet place, which
/// sees the subnet's ports too, so that a change of one moves its stamp
/// as well (PROTOCOL.md §12.7). It never changes: a subnet lives in its
/// net for that net's whole life.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Around {
    /// The loaded net.
    Loaded,
    /// An inner net, by its nested id.
    Inner(NetId),
}

/// What the runner keeps about one inner net (PROTOCOL.md §12.3,
/// DESIGN §19.3.11): what it keeps about the outer net, per net.
///
/// Made when the net is first seen (at `load` and `reset` by walking the
/// marking, at an `inject` for the nets inside the token it brings, when a
/// request names it, or when one of its events arrives)
/// and dropped at the first landing (or inner firing) after which its
/// nested id no longer resolves: the token that held it was consumed and
/// not put back. A subnet's record lives as long as the net around it
/// (PROTOCOL.md §12.7): for the loaded net's subnets, from `load` or
/// `reset` until the next.
struct Inner {
    /// Its own stamp: 0 when first seen, one more per state notification
    /// of this net. Never the outer net's.
    marking_stamp: u64,
    /// Its shape, which never changes once built (§12.6). `None` only for a
    /// net first heard of while its token was in a transition function's
    /// hands, until it is seen.
    topology: Option<Topology>,
    /// Its name tables, empty while `topology` is `None`.
    names: Names,
    progress: ProgressKept,
    /// As [`Loaded`]'s: empty until its baseline is taken or the first
    /// `enabled` told, every transition then standing at degree 0.
    last_enabled: Vec<(String, protocol::Enabling)>,
    /// The template that built it, when one did.
    template: Option<String>,
    /// The path it was last found at or reported under.
    last_path: Vec<PathStep>,
    /// The connection's projection of this net, while `set_filter` named it
    /// and set one (PROTOCOL.md §13.4); it goes with the record.
    projection: Option<Projection>,
    /// As [`Loaded`]'s, of this net's firings.
    left_out: LeftOut,
    /// Its subnet places, empty while `topology` is `None`.
    seats: Vec<Seat>,
    /// Its places that hold nets ([`holding`]), empty while `topology` is
    /// `None`.
    holding: Vec<PlaceId>,
    /// For a subnet, the net around it; `None` for a net a token carries.
    around: Option<Around>,
}

impl Inner {
    /// A record for `net`, found at `path`, a subnet of the net `around`
    /// says or a token's net for `None`. `silent` records its entries as
    /// already known, judged against `room`, as a `load` does for the outer
    /// net; otherwise the first non-empty set is announced.
    fn new(
        net: Option<&Net>,
        path: Vec<PathStep>,
        silent: Option<&Room>,
        around: Option<Around>,
    ) -> Inner {
        Inner::shaped(net.map(Shape::of), net, path, silent, around)
    }

    /// [`new`](Inner::new), the shape of the net known, which is told by its
    /// names though the net is gone, `net` then `None`.
    fn shaped(
        shape: Option<Shape>,
        net: Option<&Net>,
        path: Vec<PathStep>,
        silent: Option<&Room>,
        around: Option<Around>,
    ) -> Inner {
        let mut inner = Inner {
            marking_stamp: 0,
            topology: None,
            names: Names::default(),
            progress: ProgressKept::default(),
            last_enabled: Vec::new(),
            template: None,
            last_path: path,
            projection: None,
            left_out: LeftOut::new(),
            seats: Vec::new(),
            holding: Vec::new(),
            around,
        };
        if let Some(shape) = shape {
            inner.take_shape(shape);
        }
        if let (Some(net), Some(room)) = (net, silent) {
            let asked = (net, &inner.last_path[..]);
            inner.last_enabled = enablings(asked, &inner.names, room);
        }
        inner
    }

    /// Takes the shape of a net heard of before it was seen.
    fn see(&mut self, net: &Net) {
        if self.topology.is_none() {
            self.take_shape(Shape::of(net));
        }
    }

    fn take_shape(&mut self, shape: Shape) {
        self.names = shape.names;
        self.holding = holding(&shape.topology);
        self.topology = Some(shape.topology);
        self.template = shape.template;
        self.seats = shape.seats;
    }
}

/// What a net was built as, which never changes, read off it once: its lines
/// are told by these names whether or not the net is there still.
#[derive(Debug)]
struct Shape {
    topology: Topology,
    names: Names,
    template: Option<String>,
    seats: Vec<Seat>,
}

impl Shape {
    fn of(net: &Net) -> Shape {
        let topology = net.topology();
        Shape {
            names: Names::new(&topology),
            topology,
            template: net.template().map(str::to_owned),
            seats: seats_of(net),
        }
    }
}

/// The places of a net that hold nets, by its topology: its nested places,
/// its subnet places, and the places it has for ports that hold nets. Only
/// a change at one of these can bring an inner net into the marking or
/// take one out of it.
fn holding(topology: &Topology) -> Vec<PlaceId> {
    topology
        .places
        .iter()
        .filter(|place| place.nested || place.subnet)
        .map(|place| place.id)
        .collect()
}

/// Whether a transition of `net` declares a timing or more than one try:
/// what can come due on its clock with no event.
fn comes_due(net: &Net) -> bool {
    net.transitions()
        .any(|(_, info)| info.timing.is_some() || info.tries > 1)
}

/// One log entry and, off the wire, the nested ids of the nets it happened
/// in, outer to inner: empty for a firing of the outer net. `get_log` with a
/// `path` or `nested_id` keeps the entries whose chain holds that net.
struct Logged {
    entry: LogEntry,
    chain: Vec<NetId>,
}

/// A function the loaded net took on from a net it replaced, not yet
/// returned:
/// that net, the firing's id there, its transition's name there, and the
/// generation that net was (PROTOCOL.md §6.3), `None` where the program
/// replaced it and not the runner.
#[derive(Debug, Clone)]
struct Carried {
    net: NetId,
    firing: FiringId,
    name: String,
    generation: Option<u64>,
}

/// A firing of the loaded net told launched and not yet landed or failed.
#[derive(Debug, Clone)]
struct Flight {
    firing: FiringId,
    /// What it took, as its `launched` told it: what its log entry's
    /// `consumed` names.
    consumed: Vec<InputToken>,
    /// When the library launched it, as its `launched` told it: its log
    /// entry's `started_at`.
    started_at: SystemTime,
    /// Its due instant and its net-time deadline, as its `launched` told
    /// them, for its log entry.
    due_at: Option<SystemTime>,
    deadline_at: Option<SystemTime>,
    /// For a batch firing, its times, as its `reserved` or its `launched`
    /// told them, for its log entry.
    times: Option<u64>,
    /// When its `launched` was told, as the real time the net's source had
    /// passed: what its log entry's `duration_ms` counts from, should it
    /// fail.
    started: Duration,
    /// When its time is up, by the same source, a little after the core's
    /// own reckoning, so that the core finds it out of time then
    /// ([`Owner::wake_in`]): its try's, counted from that try's launch.
    deadline: Duration,
    /// Whether it is between tries: no transition function runs, and its
    /// time is not counted until its next try's launch.
    between: bool,
}

/// A firing of the loaded net told reserved and not yet launched or failed:
/// a reservation has no time limit, and its transition function has not
/// started.
#[derive(Debug, Clone)]
struct ReservedFlight {
    firing: FiringId,
    /// What it took, as its `reserved` told it: what its log entry's
    /// `consumed` names once it is launched.
    consumed: Vec<InputToken>,
    /// When it was reserved: its log entry's `started_at` should it end
    /// without a launch.
    reserved_at: SystemTime,
    /// Its due instant, as its `reserved` told it, for its log entry.
    due_at: Option<SystemTime>,
    /// For a batch firing, its times, as its `reserved` told them, for its
    /// log entry.
    times: Option<u64>,
}

/// A firing of a net inside the loaded one told reserved or launched and
/// not yet landed or failed.
#[derive(Debug, Clone)]
struct InnerFlight {
    /// What it took, as its `reserved` or `launched` told it: what its log
    /// entry's `consumed` names.
    consumed: Vec<InputToken>,
    /// When its `reserved` or `launched`, or its last try's `launched`, was
    /// told, as a [`Flight`]'s `started` is.
    started: Duration,
    /// When the library launched it, as its `launched` told it, or while it
    /// is reserved when it was reserved: its log entry's `started_at`.
    launched_at: SystemTime,
    /// Its due instant and, once launched, its net-time deadline, as its
    /// `reserved` or `launched` told them, for its log entry.
    due_at: Option<SystemTime>,
    deadline_at: Option<SystemTime>,
    /// For a batch firing, its times, as its `reserved` or `launched` told
    /// them, for its log entry.
    times: Option<u64>,
    /// While a try of it is in flight, when its time is up, by the loaded
    /// net's source of real time, as a [`Flight`]'s `deadline` is
    /// ([`Owner::wake_in`]); `None` while it is reserved or between tries.
    ends_by: Option<Duration>,
}

/// A firing as an answer names it: its net, its id, its transition's name, and
/// the address of its net when that is a net inside.
type Named = ((NetId, FiringId), String, Option<InnerAddress>);

/// How a firing ended, as its `landed` or `failed` told it: what an answer
/// that names it carries (PROTOCOL.md §6.3).
#[derive(Debug, Clone)]
struct End {
    /// The address of the net it was in, for a net inside the loaded one.
    path: Option<Vec<PathStep>>,
    nested_id: Option<String>,
    /// Its transition's name in its net.
    transition: String,
    /// What it made, or how it failed.
    how: Result<Made, (protocol::FailureKind, String)>,
}

/// What a firing that landed produced, what it moved and read at quantitative places,
/// and its note, as its `landed` told them.
type Made = (
    Vec<protocol::Produced>,
    Vec<protocol::FiringAmount>,
    Option<String>,
);

/// A `fire`, a `step` or a `launch` to answer: at once, or, with `wait`,
/// once each firing it launched has ended. No answer waits on a firing it
/// reserved.
#[derive(Debug)]
struct Waiting {
    id: String,
    /// Each firing it launched, in launch order: its net, its id, its
    /// transition's name, and the address of its net when that is a net
    /// inside.
    firings: Vec<Named>,
    /// Each firing it reserved, in the order chosen, as `firings` names
    /// them.
    reserved: Vec<Named>,
    /// The net inside that the request was addressed to, which its answer is
    /// about, by its id and its address; `None` for the loaded net.
    about: Option<(NetId, InnerAddress)>,
    /// Whether it waits for them to end; one that does not is answered as
    /// soon as what its call told is told.
    wait: bool,
    /// The keys that failed as one of `firings` ended in a net their token
    /// carries, whatever call landed it: the answer is `key_failed` once each
    /// has ended (PROTOCOL.md §13.1).
    keys_failed: Vec<petritype::KeyRefused>,
    /// Why the next try of one of `firings`, due, did not launch as the
    /// runner's own catch-up came to it: the answer is this error, at once,
    /// the firing staying between tries (PROTOCOL.md §6.3).
    unlaunched: Option<(ErrorCode, String)>,
}

/// The next try of a firing, due, that a call the runner made of its own
/// could not launch for want of a thread or an executor, as it is told.
#[derive(Debug, Clone)]
struct Unlaunched {
    /// The firing, by its net and its id there.
    firing: (NetId, FiringId),
    /// Its transition's name, in its net.
    transition: String,
    /// Its net's address, for a net inside the loaded one.
    address: waiting::Address,
    code: ErrorCode,
    /// The library's words, each net named as the wire names it.
    message: String,
}

/// One net's progress (PROTOCOL.md §5.4) besides its `counts`, which are
/// the core's: the transition of this net whose firing landed most
/// recently, by the order of the net's own `Landed` events, by its own
/// name, and when. A failed or cancelled firing moves neither. A firing in
/// an inner net is that net's progress alone. A reset or a load starts it
/// afresh, and a save does not keep it.
#[derive(Default)]
struct ProgressKept {
    last_landed: Option<String>,
    last_progress_at: Option<SystemTime>,
}

impl ProgressKept {
    fn landed(&mut self, transition: &str, now: SystemTime) {
        self.last_landed = Some(transition.to_owned());
        self.last_progress_at = Some(now);
    }
}

impl std::fmt::Debug for Owner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Owner")
            .field("nets", &self.nets)
            .field("generation", &self.generation)
            .field("marking_stamp", &self.marking_stamp)
            .field("loaded", &self.loaded.as_ref().map(|l| l.name))
            .field("listening", &self.listening)
            .finish_non_exhaustive()
    }
}

impl Owner {
    /// An owner serving `nets`, with nothing loaded.
    ///
    /// `status` is the heartbeat thread's view: after each input the owner
    /// sets it to the transition function that runs, of those of the loaded
    /// net in flight the one launched earliest, by its transition and the
    /// `now` of its launch, or clears it when none runs. While a firing
    /// inside an inner net runs within a request, which an unnamed `fire`
    /// makes, and no function of the loaded net runs, it names that
    /// function, with the net's [`InnerAddress`]. `heartbeat` is the period
    /// the caller should write its heartbeat at; see
    /// [`heartbeat`](Owner::heartbeat).
    ///
    /// Give it [`wake_on_return`](Owner::wake_on_return) before the first
    /// `load`: without it nothing tells the caller that a function
    /// returned.
    pub fn new(nets: Vec<NetEntry>, status: StatusCell, heartbeat: Duration) -> Self {
        Owner {
            nets,
            status,
            gauges: Arc::default(),
            heartbeat,
            generation: 0,
            marking_stamp: 0,
            loaded: None,
            numbers: Numbers::default(),
            poke: false,
            hosted: false,
            wake: None,
            spawner: None,
            returned: Arc::default(),
            listening: true,
        }
    }

    /// Has every net this owner installs call `wake`, on the transition
    /// function's thread, each time a transition function returns in it or
    /// in a net inside it, an abandoned function among them
    /// (`Net::wake_on_return`), whether or not the designer gave a net
    /// inside a function of its own: the caller then feeds
    /// [`Input::Returned`], which lands it. It must
    /// be quick, and must not call the owner: sending on the caller's own
    /// channel is the use. Whatever input comes next lands what has
    /// returned first, so a wake the caller drops, its channel full, loses
    /// nothing. A panic of `wake` is logged and disturbs nothing else, as one
    /// of the function given to `Net::wake_on_return` is.
    pub fn wake_on_return(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        let returned = Arc::clone(&self.returned);
        let wake: Wake = Arc::new(move || {
            returned.store(true, Ordering::Release);
            wake();
        });
        if let Some(loaded) = self.loaded.as_mut().filter(|_| !self.hosted) {
            let call = Arc::clone(&wake);
            loaded.net.wake_on_return(move || call());
        }
        self.wake = Some(wake);
    }

    /// Has every net this owner loads or resets hand the tasks of its async
    /// functions to `spawner` (`Net::set_spawner`), the loaded one
    /// included: the executor the host runs. Without one, a launch of an
    /// async function is refused `no_spawner`. A host whose spawner runs
    /// work only on the calling thread has a wait for an async function
    /// refused `wait_would_block`, since the owner's thread would block it.
    pub fn set_spawner(&mut self, spawner: petritype::Spawner) {
        if let Some(loaded) = self.loaded.as_mut().filter(|_| !self.hosted) {
            // A loaded net is the outermost of its tree.
            let _ = loaded.net.set_spawner(spawner.clone());
        }
        self.spawner = Some(spawner);
    }

    /// The heartbeat period this owner was made with.
    pub fn heartbeat(&self) -> Duration {
        self.heartbeat
    }

    /// The `describe` answer: the protocol version, `"rust"`, this crate's
    /// version, and the nets. Needs no loaded net.
    pub fn describe(&self) -> Describe {
        Describe {
            protocol_version: protocol::PROTOCOL_VERSION,
            runtime: protocol::RUNTIME.to_owned(),
            runtime_version: env!("CARGO_PKG_VERSION").to_owned(),
            nets: self.nets.iter().map(NetEntry::describe).collect(),
        }
    }

    /// Whether a running net's turn ended within the last
    /// [`handle`](Owner::handle), an inline transition function or a firing
    /// inside, and it is free to take the next at once.
    ///
    /// Such a turn lands inside `handle`, so no [`Input::Returned`] will
    /// come to prompt the next. A caller that sees `true` should feed an
    /// [`Input::Tick`] once every input already waiting has been handled.
    /// Feeding it after them, instead of looping inside `handle`, is what
    /// lets a `stop` that arrived meanwhile be heard before the net fires
    /// again.
    pub fn wants_tick(&self) -> bool {
        self.poke
            && self
                .loaded
                .as_ref()
                .is_some_and(|l| l.running.is && l.turn.is_none())
    }

    /// How long until the earliest real-time limit or net-time deadline of
    /// a firing in flight in the loaded net or in any net inside it, a
    /// driven place's included, when the caller feeds [`Input::Tick`] for
    /// the owner to fail it; or, while a run goes, until the next thing due
    /// in the tree: the instant the net asks again what reads outside it or
    /// a timed transition comes due
    /// ([`Net::recheck_in`](petritype::Net::recheck_in)), and the run's
    /// `until` on a clock that moves. Zero for one that the clock came to
    /// since the owner last looked for what was due, while it served a
    /// request say, and for a try due, or a deadline passed between tries,
    /// that a request's own firing held back until it was launched or
    /// cancelled, a try due whose transition a request switched on or whose
    /// wait it shortened, or one that a failure held back until it had
    /// stopped the run; and for a firing whose wait a request made fail, its
    /// transition switched on or off.
    /// `None` while none is. Not running, the owner sets no
    /// timer for a timed transition, a recheck or `until`. A transition
    /// function's return is told by
    /// [`wake_on_return`](Owner::wake_on_return).
    pub fn wake_in(&self) -> Option<Duration> {
        let loaded = self.loaded.as_ref().filter(|_| !self.hosted)?;
        let net = &loaded.net;
        let elapsed = net.real_time().elapsed();
        // When each try in flight is out of time: by the source of real time,
        // and on the net's clock.
        let own = loaded
            .flights
            .iter()
            .filter(|flight| !flight.between)
            .map(|flight| {
                (
                    (net.id(), flight.firing),
                    flight.deadline,
                    flight.deadline_at,
                )
            });
        let inner = loaded
            .inner_flights
            .iter()
            .filter_map(|(&key, flight)| Some((key, flight.ends_by?, flight.deadline_at)));
        // One past a limit whose executor let go of its task in time, the
        // task still being dropped, is ended by no limit: the end of the
        // drop wakes the runner. One in a net a firing has with its token, or
        // whose abandoned function keeps it, fails once that lets go, whose
        // own end or return wakes the runner.
        let out: Vec<(Duration, Option<SystemTime>)> = own
            .chain(inner)
            .filter(|&((id, firing), ends_by, deadline_at)| {
                let passed = ends_by <= elapsed || deadline_at.is_some_and(|at| at <= net.now());
                !(passed && (net.waits_for_a_drop(id, firing) || net.lands_nothing_in(id)))
            })
            .map(|(_, ends_by, deadline_at)| (ends_by, deadline_at))
            .collect();
        // A firing in flight anywhere in the tree fails once the clock reads
        // its deadline, running or not.
        let deadline = out
            .iter()
            .filter_map(|&(_, deadline_at)| deadline_at)
            .min()
            .and_then(|at| net.real_time_until(at));
        let out = out
            .iter()
            .map(|(ends_by, _)| ends_by.saturating_sub(elapsed))
            .min();
        // An instant is woken for until a look has found the clock at it;
        // on a clock that stands still, no time brings it.
        let still = net.clock_rate() == Some(0.0);
        let since = |looked_at: SystemTime| if still { net.now() } else { looked_at };
        // A firing between tries anywhere in the tree wakes the runner,
        // running or not, on a clock that moves, when its next try is due,
        // to launch it, and at its deadline, to fail it (PROTOCOL.md §6.3).
        // One due that a call since let go of, or made due, is launched at
        // once, and one past its deadline in a net a call since let go of
        // fails, as does one whose wait a call since made fail, its
        // transition switched on or off.
        if !still
            && loaded.let_go
            && (net.a_due_try_would_launch() || net.a_firing_between_tries_would_fail())
        {
            return Some(Duration::ZERO);
        }
        let tried = net
            .next_try_wake_since(since(loaded.tried_at))
            .and_then(|at| net.real_time_until(at));
        let out = [out, deadline, tried].into_iter().flatten().min();
        if !loaded.running.is {
            return out;
        }
        // A run asks again what reads outside the net when its answer's time
        // is up, and fires a timed transition once it is due; its turn fails
        // a firing of its own between tries once the clock reads its
        // deadline; and on a clock that moves, the run ends once it reads
        // `until`.
        let looked_at = since(loaded.looked_at);
        // One the turn's answers held until is looked at by a turn, which
        // acts on the answer; worked out here, it would be asked for the
        // wait alone.
        let kept = loaded.recheck_at.and_then(|at| net.real_time_until(at));
        if kept.is_some_and(|kept| kept.is_zero()) {
            return kept;
        }
        let recheck = catch_unwind(AssertUnwindSafe(|| net.run_wake_since(looked_at)))
            .ok()
            .flatten()
            .and_then(|at| net.real_time_until(at));
        let between = loaded
            .flights
            .iter()
            .filter(|flight| flight.between)
            .filter_map(|flight| flight.deadline_at)
            .min()
            .and_then(|at| net.real_time_until(at));
        let until = loaded
            .until
            .filter(|until| *until > looked_at)
            .and_then(|until| net.real_time_until(until));
        [out, kept, recheck, between, until]
            .into_iter()
            .flatten()
            .min()
    }

    /// Whether a firing is in flight in the loaded net or in any net inside
    /// it, a driven place's included, as the library counts them
    /// ([`Net::in_flight_summary`]), or a function the engine abandoned
    /// there has not returned: what calls the function given to
    /// [`wake_on_return`](Owner::wake_on_return) when it returns, unless it
    /// has and its firing has not yet landed. For a caller that waits for
    /// that, a test say.
    pub fn functions_running(&self) -> bool {
        self.loaded
            .as_ref()
            .filter(|_| !self.hosted)
            .is_some_and(|loaded| {
                loaded.net.in_flight_summary().in_flight > 0
                    || loaded.net.function_still_running().is_some()
            })
    }

    pub(crate) fn gauges(&self) -> Arc<Gauges> {
        Arc::clone(&self.gauges)
    }

    /// Handles one input and returns what to do, in order. Every instant
    /// it tells is the loaded net's clock's reading as it tells it: while
    /// no net is loaded it tells none.
    pub fn handle(&mut self, input: Input) -> Vec<Outgoing> {
        let mut out = Vec::new();
        // The tick a running net asked for is its next turn and no wake: the
        // turn itself launches the tries due, and tells what they change with
        // what its own firing does (PROTOCOL.md §7.2).
        let next_turn = matches!(input, Input::Tick) && self.wants_tick();
        self.poke = false;
        self.look_at_until();
        // What has returned lands first, whatever the input: a wake whose
        // own input is still on its way is heard here, and a run stops on a
        // firing that failed in it before a request is served.
        if self.returned.swap(false, Ordering::AcqRel) || matches!(input, Input::Tick) && !next_turn
        {
            self.catch_up(&mut out);
            self.stop_if_failed(&mut out);
        }
        match input {
            Input::Request(request) => self.request(request, &mut out),
            Input::Returned | Input::Tick => {}
        }
        if let Some(loaded) = &mut self.loaded {
            loaded.looked_at = loaded.net.now();
        }
        self.drive(&mut out);
        // A try a run held back past its `until` launches once the run has
        // stopped, as a wake launches one of a net not running.
        if let Some(loaded) = &mut self.loaded
            && !loaded.running.is
            && std::mem::take(&mut loaded.tries_held)
        {
            self.catch_up(&mut out);
        }
        self.read_in_flight();
        self.mirror_gauges();
        if let Some(loaded) = &mut self.loaded {
            loaded.forget_ends();
        }
        out
    }

    /// Copies whether the net runs into its gauge, just before a transition
    /// function runs inline: the heartbeat thread reads it while the
    /// function runs, and the first function of a run runs in the `handle`
    /// that started it, before [`mirror_gauges`](Owner::mirror_gauges)
    /// would copy it. A heartbeat's marking stamp stays that of the lines
    /// written so far, which the writer keeps.
    fn mirror_running(&self) {
        self.gauges.tell(self.running());
    }

    /// Whether the loaded net runs, and how often that has changed: at rest
    /// and never, before the first `load`.
    pub(crate) fn running(&self) -> Running {
        self.loaded.as_ref().map(|l| l.running).unwrap_or_default()
    }

    /// Copies what the heartbeat thread reads into the gauges.
    fn mirror_gauges(&self) {
        self.mirror_running();
    }

    /// The answer `result`, an object, to request `id`, whether the net
    /// runs and how often that has changed added to it.
    fn respond_with_run(&self, out: &mut Vec<Outgoing>, id: &str, mut result: serde_json::Value) {
        let running = self.running();
        result["running"] = running.is.into();
        result["running_stamp"] = running.stamp.into();
        respond(out, id, result);
    }

    /// Whether a net is loaded: a heartbeat is written only then.
    pub(crate) fn is_loaded(&self) -> bool {
        self.loaded.is_some()
    }

    fn loaded_ref(&self) -> &Loaded {
        self.loaded.as_ref().expect("checked by serve")
    }

    fn loaded_mut(&mut self) -> &mut Loaded {
        self.loaded.as_mut().expect("checked by serve")
    }
}

/// The runtime's word for a key that failed, in a `key_failed` error, stop
/// and notification: the library's type.
const KEY_FAILED: &str = "KeyRefused";

/// The runtime's word for a thread that could not be had, in a
/// `thread_unavailable` notification: the library's type.
const THREAD_UNAVAILABLE: &str = "ThreadUnavailable";

/// The same for a task no executor took, in a `no_spawner` notification.
const NO_SPAWNER: &str = "NoSpawner";

impl Loaded {
    /// A key that failed as a net a token carries changed, as the wire
    /// names it (PROTOCOL.md §13.1): the key, its place in the net it is
    /// in, the token, and that net's address where it is inside the loaded
    /// one.
    fn key_failure(&self, refused: &petritype::KeyRefused) -> protocol::KeyFailure {
        let address = (!refused.path.is_empty())
            .then(|| {
                address::inner_address(&self.names, &self.inner, &refused.path, &refused.nested_ids)
            })
            .flatten();
        let (path, nested_id) = address.map_or((None, None), |address| {
            (Some(address.path), Some(address.nested_id))
        });
        protocol::KeyFailure {
            key: refused.key.to_owned(),
            place: refused.name.clone(),
            token: refused
                .token
                .map(|token| token.to_string())
                .unwrap_or_default(),
            path,
            nested_id,
        }
    }

    /// Keeps what became of the run's `until` in a call it made
    /// ([`Net::in_a_run_until`]): whether a firing held the run past it, and
    /// whether a try due was held back for it.
    fn keep_past(&mut self, (over, held_back): (bool, bool)) {
        self.over |= over;
        self.tries_held |= held_back;
    }

    /// The answer to a request whose change failed a key, in place of its
    /// result: `key_failed`, the words of the innermost key's error
    /// ([`innermost_first`]), each other key that failed after it among
    /// them, and that key as `data`.
    fn key_failed(&self, refused: &petritype::KeyRefused) -> RpcError {
        let refused = innermost_first(refused);
        RpcError {
            code: ErrorCode::KeyFailed,
            message: format!("{KEY_FAILED}: {}", self.read_out(&refused.to_string())),
            data: Some(Box::new(ErrorData::Key(self.key_failure(&refused)))),
            applied: true,
            unlaunched: None,
        }
    }

    /// The try due that `error`, which a call on the net `levels` lead to
    /// met, says did not launch: `None` for another error.
    fn unlaunched(
        &self,
        levels: &[address::Level],
        error: &petritype::NetError,
    ) -> Option<Unlaunched> {
        let (firing, transition, path) = match error {
            petritype::NetError::ThreadUnavailable(refused) => {
                (refused.firing_kept()?, &refused.name, &refused.path)
            }
            petritype::NetError::NoSpawner(refused) => {
                (refused.firing_kept()?, &refused.name, &refused.path)
            }
            _ => return None,
        };
        let asked = address::descend(&self.net, levels)?;
        let net = address::along(asked, path)
            .last()
            .map_or_else(|| asked.id(), |net| net.id());
        Some(Unlaunched {
            firing: (net, firing),
            transition: transition.clone(),
            address: address::find_live(&self.net, net).map_or((None, None), |found| {
                (Some(found.path), Some(found.nested_id.to_string()))
            }),
            code: code_of(CoreError::Net(error)),
            message: self.said(levels, error),
        })
    }

    /// Has each answer that waits for the firing `unlaunched` names say why
    /// its try did not launch: whether one does.
    fn tell_waits(&mut self, unlaunched: &Unlaunched) -> bool {
        let mut told = false;
        for each in &mut self.waits {
            if each
                .firings
                .iter()
                .any(|(key, ..)| *key == unlaunched.firing)
            {
                each.unlaunched = Some((unlaunched.code.clone(), unlaunched.message.clone()));
                told = true;
            }
        }
        told
    }

    /// Keeps each key that failed in a change no request made, `refused` and
    /// those beside it, that an answer that waits tells
    /// ([`key_to_an_answer`](Loaded::key_to_an_answer)), the change having
    /// `ended` firings. Gives the others.
    fn keys_to_answers(
        &mut self,
        refused: &petritype::KeyRefused,
        ended: &[(NetId, FiringId)],
    ) -> Option<petritype::KeyRefused> {
        let mut untold = keys_apart(refused);
        untold.retain(|key| !self.key_to_an_answer(key, ended));
        keys_together(untold)
    }

    /// Keeps `key`, which failed in a change that `ended` firings, on the
    /// first answer, in the order asked, that waits for one of those in a net
    /// the key's token carries, at any depth, since that end changed the net
    /// (PROTOCOL.md §13.1): whether one does.
    fn key_to_an_answer(
        &mut self,
        key: &petritype::KeyRefused,
        ended: &[(NetId, FiringId)],
    ) -> bool {
        let Loaded { net, waits, .. } = self;
        let answer = waits.iter_mut().find(|each| {
            each.firings
                .iter()
                .any(|(firing, ..)| ended.contains(firing) && carries(net, key, firing.0))
        });
        let told = answer.is_some();
        if let Some(answer) = answer {
            answer.keys_failed.push(key.clone());
        }
        told
    }

    /// Forgets how each firing ended that no request waits for any more:
    /// an end is kept from its line until the answer that names it.
    fn forget_ends(&mut self) {
        let waits = &self.waits;
        self.ends.retain(|key, _| {
            waits.iter().any(|each| {
                each.firings.iter().any(|(firing, ..)| firing == key)
                    || each.reserved.iter().any(|(firing, ..)| firing == key)
            })
        });
    }

    fn push_log(&mut self, entry: LogEntry, chain: Vec<NetId>) {
        if self.log.len() == LOG_CAPACITY {
            self.log.pop_front();
        }
        self.log.push_back(Logged { entry, chain });
    }
}

/// `refused` and each key beside it, apart, in order.
fn keys_apart(refused: &petritype::KeyRefused) -> Vec<petritype::KeyRefused> {
    let mut first = refused.clone();
    let others = std::mem::take(&mut first.also);
    std::iter::once(first).chain(others).collect()
}

/// `keys` as one error: the first, each other beside it; `None` for none.
fn keys_together(keys: Vec<petritype::KeyRefused>) -> Option<petritype::KeyRefused> {
    let mut keys = keys.into_iter();
    let mut first = keys.next()?;
    first.also.extend(keys);
    Some(first)
}

/// `refused` and each key beside it, in their order, but each after those
/// of the tokens inside its own, at any depth: as the wire tells them
/// (PROTOCOL.md §13.1). The library puts first one that a read met in the
/// middle of the call, a notification's say, which may be an outer one.
fn innermost_first(refused: &petritype::KeyRefused) -> petritype::KeyRefused {
    fn take(
        at: usize,
        keys: &mut [Option<petritype::KeyRefused>],
        ordered: &mut Vec<petritype::KeyRefused>,
    ) {
        let Some(key) = keys[at].take() else {
            return;
        };
        for each in 0..keys.len() {
            if keys[each]
                .as_ref()
                .is_some_and(|other| is_inside(other, &key))
            {
                take(each, keys, ordered);
            }
        }
        ordered.push(key);
    }
    let mut keys: Vec<_> = keys_apart(refused).into_iter().map(Some).collect();
    let mut ordered = Vec::with_capacity(keys.len());
    for at in 0..keys.len() {
        take(at, &mut keys, &mut ordered);
    }
    keys_together(ordered).expect("one key at least")
}

/// Whether the token whose key `inner` names rests in a net that the token
/// whose key `outer` names carries, at any depth.
fn is_inside(inner: &petritype::KeyRefused, outer: &petritype::KeyRefused) -> bool {
    inner
        .path
        .strip_prefix(outer.path.as_slice())
        .and_then(<[_]>::first)
        .is_some_and(|step| {
            matches!(step, petritype::PathStep::Token { place, token, .. }
                if *place == outer.place && Some(*token) == outer.token)
        })
}

/// Whether the token whose key `refused` names, resting in its place,
/// carries the net `id`, or a net that net is inside, at any depth, so that
/// a change in it changed a net the token carries. `outer` is the loaded
/// net, which the key's way leads down from.
fn carries(outer: &Net, refused: &petritype::KeyRefused, id: NetId) -> bool {
    use address::Level;
    use petritype::PathStep;
    let Some((found, _)) = address::find(outer, id) else {
        return false;
    };
    let Some((above, [at, ..])) = found.levels.split_at_checked(refused.path.len()) else {
        return false;
    };
    let same = |(level, step): (&Level, &PathStep)| match (level, step) {
        (
            Level::Token { place, token, .. },
            PathStep::Token {
                place: to,
                token: of,
                ..
            },
        ) => (place, token) == (to, of),
        (Level::Subnet { place }, PathStep::Subnet { place: to }) => place == to,
        _ => false,
    };
    above.iter().zip(&refused.path).all(same)
        && matches!(at, Level::Token { place, token, .. }
            if *place == refused.place && Some(*token) == refused.token)
}

/// An error answer to a request (PROTOCOL.md §3): one of the protocol's
/// codes, and a message for a human. A handler that fails returns one, and
/// [`respond_error`] writes it.
#[derive(Debug)]
struct RpcError {
    code: ErrorCode,
    message: String,
    /// What a program reads beyond the code, where the code has it. Boxed,
    /// to keep every `Result` with an `RpcError` small.
    data: Option<Box<ErrorData>>,
    /// Whether the request left something standing though it is answered
    /// with an error, a launch say, so that it takes its number (PROTOCOL.md
    /// §6.7).
    applied: bool,
    /// The try due that the request found and could not launch, off the
    /// wire: each request that waits for its firing is answered so too,
    /// after this one (PROTOCOL.md §6.3).
    unlaunched: Option<Box<Unlaunched>>,
}

/// The `data` of an error answer (PROTOCOL.md §3).
#[derive(Debug, serde::Serialize)]
#[serde(untagged)]
enum ErrorData {
    /// Of `key_failed`: the key that failed.
    Key(protocol::KeyFailure),
    /// Of `overtaken`: the highest number applied from the request's viewer,
    /// and whether the net runs, as a result says it.
    Overtaken {
        last_applied: u64,
        running: bool,
        running_stamp: u64,
    },
    /// Of a write refused for several reasons, or an advance that would pass
    /// several things due: every one but the first.
    Refused(protocol::RefusedWrite),
}

impl RpcError {
    /// The answer with this code and message.
    fn new(code: ErrorCode, message: impl Into<String>) -> RpcError {
        RpcError {
            code,
            message: message.into(),
            data: None,
            applied: false,
            unlaunched: None,
        }
    }

    /// The answer to an error of the core's or a factory's: the code
    /// [`code_of`] gives it, and the error's words for a reader outside the
    /// process, each place and transition by its name alone and a token by
    /// its number ([`petritype::NetError::message_naming`],
    /// [`petritype::CommandError::message_naming`], [`outside_words`]).
    fn core(error: CoreError<'_>) -> RpcError {
        RpcError::new(code_of(error), outside_words(error))
    }
}

// ----- helpers ---------------------------------------------------------------

/// A notification's line. One that cannot be written as JSON costs that
/// line and not the owner: it is left out and said on stderr, as the
/// Python runner does, and a host that counts stamps meets the gap as
/// any gap (PROTOCOL.md §4).
fn push(out: &mut Vec<Outgoing>, notification: Notification) {
    match notification.to_line() {
        Ok(line) => out.push(Outgoing::Line(line)),
        Err(error) => eprintln!(
            "petritype-runner: a {:?} notification is not JSON ({error}); left out",
            notification.method()
        ),
    }
}

/// The answer to request `id`. One that cannot be written as JSON is
/// answered with an `internal` error instead, said on stderr, as the
/// Python runner does.
fn respond(out: &mut Vec<Outgoing>, id: &str, result: impl serde::Serialize) {
    match Response::result(id, result).and_then(|response| response.to_line()) {
        Ok(line) => out.push(Outgoing::Line(line)),
        Err(error) => {
            eprintln!(
                "petritype-runner: the answer to request {id:?} is not JSON ({error}); answered \
                 with an internal error"
            );
            respond_error(
                out,
                id,
                RpcError::new(
                    ErrorCode::Internal,
                    format!("the answer could not be written as JSON: {error}"),
                ),
            );
        }
    }
}

fn respond_error(out: &mut Vec<Outgoing>, id: &str, error: RpcError) {
    let mut response = Response::error(id, error.code, error.message);
    if let (protocol::Outcome::Error(body), Some(data)) = (&mut response.outcome, error.data) {
        body.data = serde_json::to_value(data).ok();
    }
    match response.to_line() {
        Ok(line) => out.push(Outgoing::Line(line)),
        Err(error) => {
            eprintln!(
                "petritype-runner: the error answer to request {id:?} is not JSON ({error}); left out"
            );
        }
    }
}

/// A path as JSON, for a message.
fn path_text(path: &[protocol::PathStep]) -> String {
    protocol::to_line(path).unwrap_or_else(|_| format!("{path:?}"))
}

fn lock<T>(cell: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    // The cell holds plain data; a panic elsewhere cannot leave it torn.
    cell.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A span as the wire's `duration_ms`: milliseconds, fractions kept.
fn millis(span: Duration) -> f64 {
    span.as_secs_f64() * 1000.0
}

fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&'static str>() {
        (*message).to_owned()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else if let Some(refused) = payload.downcast_ref::<petritype::KeyRefused>() {
        refused.to_string()
    } else {
        "panic payload of unknown type".to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    /// The gauge the heartbeat reads gives back what it was told, whole.
    #[test]
    fn the_gauge_keeps_whether_the_net_runs_and_its_stamp_together() {
        let gauges = Gauges::default();
        assert_eq!(gauges.running(), Running::default(), "before any load");
        let mut running = Running::default();
        for (runs, stamp) in [(true, 1), (true, 1), (false, 2), (false, 2), (true, 3)] {
            running.set(runs);
            assert_eq!(running, Running { is: runs, stamp });
            gauges.tell(running);
            assert_eq!(gauges.running(), running);
        }
    }

    /// The heartbeat writes the reservations counted, directly before the
    /// firings in flight, and the firing launched earliest.
    #[test]
    fn a_heartbeat_tells_the_reservations_before_the_firings_in_flight() {
        let now = InFlightNow {
            reserved: 2,
            in_flight: 1,
            between_tries: 0,
            abandoned: 0,
            longest: Some(LongestNow {
                firing: 3,
                transition: "Plain".into(),
                launched_at: SystemTime::UNIX_EPOCH,
                address: None,
                cancel_asked: false,
            }),
        };
        assert_eq!(
            now.heartbeat(7, Running { is: true, stamp: 3 })
                .to_line()
                .unwrap(),
            r#"{"method":"heartbeat","params":{"reserved":2,"in_flight":1,"between_tries":0,"abandoned":0,"longest":{"firing":3,"transition":"Plain","launched_at":"1970-01-01T00:00:00.000Z"},"marking_stamp":7,"running":true,"running_stamp":3}}"#
        );
    }

    /// A result whose `Serialize` refuses.
    struct Unwritable;

    impl serde::Serialize for Unwritable {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("cannot be written"))
        }
    }

    #[test]
    fn an_answer_that_is_not_json_is_an_internal_error_and_the_owner_goes_on() {
        let mut out = Vec::new();
        respond(&mut out, "7", Unwritable);
        respond(&mut out, "8", json!({"status": "ok"}));
        let lines: Vec<Value> = out
            .iter()
            .map(|outgoing| match outgoing {
                Outgoing::Line(line) => serde_json::from_str(line).expect("a JSON line"),
                _ => panic!("lines only"),
            })
            .collect();
        assert_eq!(
            lines,
            [
                json!({"id": "7", "error": {"code": "internal",
                       "message": "the answer could not be written as JSON: cannot be written"}}),
                json!({"id": "8", "result": {"status": "ok"}}),
            ]
        );
        assert!(protocol::Response::result("9", Unwritable).is_err());
    }
}
