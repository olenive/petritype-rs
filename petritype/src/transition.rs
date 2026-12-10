//! Transitions: what the net stores, what the read API reports, and the
//! handle the builder returns while a transition is being declared.

use std::any::TypeId;
use std::fmt;
use std::sync::{Arc, Weak};
use std::time::Duration;

use crate::arc::ArcKind;
use crate::clock::SystemTime;
use crate::erased::ErasedBody;
use crate::event::FailureKind;
use crate::filter::Filter;
use crate::firing::BodyWatch;
use crate::guard::{Asked, AskedInput, Guard, GuardInfo};
use crate::ids::{FiringId, NetId, PlaceId, TokenId, TransitionId};
use crate::priority::{Priority, PriorityInfo};
use crate::search::Pin;

/// Where one of the body's arguments comes from (DESIGN §10).
///
/// A transition's inputs are written as one tuple, which is also the body's
/// parameter list, but the two kinds of input are stored apart: the arcs in
/// [`TransitionSlot::inputs`](TransitionSlot::inputs), which is what
/// the enabling check, the read API and the build-time checks read, and the
/// parameters nowhere but here. This is the thread back: one entry per
/// argument, in tuple order, saying which list the argument comes out of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ArgSource {
    /// The argument of the *i*th input arc of this transition.
    Arc(usize),
    /// The clone of a parameter value, looked up in the net by name.
    Param {
        /// The parameter's name, which the build checks the net has. Also
        /// kept, in tuple order, in
        /// [`TransitionSlot::param_names`](TransitionSlot::param_names).
        name: String,
        /// `TypeId::of::<T>()`, which the build checks the parameter's
        /// type against.
        type_id: TypeId,
        /// `std::any::type_name::<T>()`, for
        /// [`BuildError::ParamTypeMismatch`](crate::BuildError::ParamTypeMismatch).
        /// Also kept, in tuple order, in
        /// [`TransitionSlot::params`](TransitionSlot::params), which is where
        /// the read API hands it out as a slice.
        type_name: &'static str,
    },
    /// The body's own firing ([`AskFiring`](crate::AskFiring)).
    Firing,
}

/// One transition as the net holds it, with its body's types erased.
///
/// There is no `routing` field, although DESIGN §4.4 lists one: a body that routes its outputs by type resolves its
/// `TypeId -> output index` table when it is declared and the erased body
/// captures it, so the net itself stores nothing about routing and firing
/// costs one lookup either way.
pub(crate) struct TransitionSlot {
    /// The name given in the builder; unique within a net.
    pub(crate) name: String,
    /// Input places and how each is read, in declaration order, with the
    /// [parameters](crate::Param) left out. A place may stand here more
    /// than once only for arcs that each take a token of their own
    /// ([`shared`](TransitionSlot::shared)), as
    /// [`build`](crate::NetBuilder::build) checks.
    ///
    /// Arcs only, because everything that reads this field is about places:
    /// the enabling check, [`Net::arcs`](crate::Net::arcs), the shared-place
    /// check, the acyclicity and source walks, and the launch's consumption.
    /// [`args`](TransitionSlot::args) is what remembers where the parameters
    /// stood among them.
    pub(crate) inputs: Vec<(PlaceId, ArcKind)>,
    /// One entry per input arc, beside [`inputs`](TransitionSlot::inputs):
    /// the arc's name, unique among the transition's inputs.
    pub(crate) input_names: Vec<String>,
    /// The input arcs, by their index in [`inputs`](TransitionSlot::inputs),
    /// whose place another input arc of this transition reads, in arc
    /// order: once the net is built, take arcs alone (DESIGN
    /// §4.4, since 0.4.0). Found when the transition is declared; empty for
    /// almost every transition. The enabling check and the launch choose their
    /// tokens together ([`share`](crate::sharing::share)).
    pub(crate) shared: Vec<usize>,
    /// One entry per input arc, beside [`inputs`](TransitionSlot::inputs):
    /// the arc's filter, `None` for an arc without one. Apart rather than
    /// inside the kind so that the kind stays `Copy` and everything that
    /// reads only places reads on unchanged.
    pub(crate) filters: Vec<Option<Filter>>,
    /// One entry per input arc, beside [`inputs`](TransitionSlot::inputs):
    /// the ports of its tokens' nets the arc says its body reaches
    /// ([`reaching`](crate::TakeArc::reaching)), empty for an arc that names none.
    /// Shared, so that a firing that hands its body a net keeps them on its
    /// [`Hold`](crate::encapsulated::Hold) for the price of a count.
    pub(crate) reaches: std::sync::Arc<[Vec<String>]>,
    /// The type names of the parameters the transition asks for, in
    /// declaration order: what
    /// [`TransitionInfo::params`](TransitionInfo::params) reports so that a
    /// renderer can badge the transition (DESIGN §10).
    pub(crate) params: Vec<&'static str>,
    /// The names of those parameters, in the same order:
    /// [`TransitionInfo::param_names`](TransitionInfo::param_names).
    pub(crate) param_names: Vec<String>,
    /// One entry per body argument, in the order the input tuple was
    /// written: an index into [`inputs`](TransitionSlot::inputs), or a
    /// parameter type to look up in the net.
    pub(crate) args: Vec<ArgSource>,
    /// Output places in declaration order. A result tagged with an index,
    /// as a tuple's position, a wiring struct's field and a value routed by
    /// type are, goes to the place at that index.
    pub(crate) outputs: Vec<PlaceId>,
    /// One entry per output arc, beside
    /// [`outputs`](TransitionSlot::outputs): the arc's name, unique among
    /// the transition's outputs.
    pub(crate) output_names: Vec<String>,
    /// The erased body. It stays here while a firing runs: the launch
    /// carries a share of it to wherever the body is called.
    pub(crate) body: ErasedBody,
    /// The firings of this transition in flight, oldest first: each pushed
    /// at its launch and taken out, by its id, as it
    /// lands or fails, or as the net finds it dropped. The transition is
    /// enabled only while there are fewer than its
    /// [`auto_concurrency`](TransitionSlot::auto_concurrency).
    pub(crate) flights: Vec<Flight>,
    /// The most of its firings that may be in flight at once, at least 1
    /// once the net is built ([`TransitionBuilder::auto_concurrency`]).
    pub(crate) auto_concurrency: u32,
    /// How many of its bodies share one of a run's threads, at least 1 once
    /// the net is built ([`TransitionBuilder::per_thread`]).
    pub(crate) per_thread: u32,
    /// Its firings launched, landed and failed
    /// ([`Net::counts`](crate::Net::counts)).
    pub(crate) counts: Counts,
    /// The transition's guard, or `None` for no guard.
    pub(crate) guard: Option<GuardInfo>,
    /// Each `same_key` of the guard, its arcs found by name, checked and
    /// found by [`build`](crate::NetBuilder::build): what the search pairs
    /// by. Empty until then, and for a transition with none.
    pub(crate) pins: Vec<Pin>,
    /// Each designer's guard in the guard, what it asks for found by name
    /// and checked by [`build`](crate::NetBuilder::build): what the search
    /// asks. Empty until then, and for a transition with none.
    pub(crate) asked: Vec<Asked>,
    /// Its priority: a number, 0 unless it declared another, or a
    /// designer's function.
    pub(crate) priority: PriorityInfo,
    /// What a priority function asks for, each name found and checked by
    /// [`build`](crate::NetBuilder::build). Empty until then, and for a
    /// number.
    pub(crate) priority_asked: Vec<AskedInput>,
    /// The on/off switch: a switched-off transition is never enabled, whatever
    /// its places hold. Transitions start switched on;
    /// [`Net::switch_on`](crate::Net::switch_on) and
    /// [`Net::switch_off`](crate::Net::switch_off) flip it.
    pub(crate) switched_on: bool,
    /// The position, in the net's declared order of groups, of the group
    /// [`TransitionBuilder::group`] put the transition in, or `None` for a
    /// transition in no group. Only drawings read it.
    pub(crate) group: Option<u32>,
    /// Whether its body runs on the thread that runs the firing, rather
    /// than on another ([`TransitionBuilder::inline`]).
    pub(crate) inline: bool,
    /// Its own real-time limit, as [`TransitionBuilder::real_time_limit`]
    /// gave it, until [`build`](crate::NetBuilder::build), which puts its
    /// net's default where it gave none: from then on the limit its firings
    /// keep to.
    pub(crate) real_time_limit: Option<Duration>,
    /// What it declared one of its functions reads beyond the net
    /// ([`TransitionBuilder::reads_external_state`]), or `None`.
    pub(crate) external: Option<ExternalState>,
}

impl fmt::Debug for TransitionSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransitionSlot")
            .field("name", &self.name)
            .field("inputs", &self.inputs)
            .field("input_names", &self.input_names)
            .field("filters", &self.filters)
            .field("shared", &self.shared)
            .field("pins", &self.pins)
            .field("asked", &self.asked)
            .field("reaches", &self.reaches)
            // The type names only: a parameter's value is never printed
            // anywhere (DESIGN §10).
            .field("params", &self.params)
            .field("outputs", &self.outputs)
            .field("output_names", &self.output_names)
            .field("flights", &self.flights)
            .field("auto_concurrency", &self.auto_concurrency)
            .field("per_thread", &self.per_thread)
            .field("counts", &self.counts)
            .field("guard", &self.guard)
            .field("priority", &self.priority)
            .field("switched_on", &self.switched_on)
            .field("group", &self.group)
            .field("inline", &self.inline)
            .field("real_time_limit", &self.real_time_limit)
            .field("external", &self.external)
            .finish()
    }
}

impl TransitionSlot {
    /// Whether a firing of this transition is in flight, as the net last
    /// found it: one dropped or out of time since is in flight until the
    /// net's next call that changes it ([`Net::sweep_firings`]).
    pub(crate) fn in_flight(&self) -> bool {
        !self.flights.is_empty()
    }

    /// Its `per_thread`, which the build checked is not 0: each body of it
    /// on a thread uses `1 / per_thread` of a run's capacity.
    pub(crate) fn share(&self) -> std::num::NonZeroU32 {
        std::num::NonZeroU32::new(self.per_thread).unwrap_or(std::num::NonZeroU32::MIN)
    }

    /// How many more of its firings its auto-concurrency lets start now.
    pub(crate) fn room(&self) -> u32 {
        self.auto_concurrency
            .saturating_sub(u32::try_from(self.flights.len()).unwrap_or(u32::MAX))
    }

    /// Its firing in flight with this id, if it has one.
    pub(crate) fn flight(&self, firing: FiringId) -> Option<&Flight> {
        self.flights.iter().find(|flight| flight.id == firing)
    }

    /// Takes its firing in flight with this id out, if it has one.
    pub(crate) fn take_flight(&mut self, firing: FiringId) -> Option<Flight> {
        let at = self.flights.iter().position(|flight| flight.id == firing)?;
        Some(self.flights.remove(at))
    }

    /// The real-time limit its firings keep to, once the net is built.
    pub(crate) fn limit(&self) -> Duration {
        self.real_time_limit
            .unwrap_or(crate::DEFAULT_REAL_TIME_LIMIT)
    }
}

/// What the net keeps of a firing in flight: what lets it land, fail, or
/// be ended once its [`Launched`](crate::firing::Launched) or
/// [`Completed`](crate::firing::Completed) is found dropped.
pub(crate) struct Flight {
    /// The firing's id.
    pub(crate) id: FiringId,
    /// A [`Weak`] to the mark the firing holds, which lapses when the firing
    /// is dropped, or when its landing takes it apart, after this has been
    /// taken out of the slot: a lapsed mark in a slot is a dropped firing.
    pub(crate) mark: Weak<FlightMark>,
    /// What the launch took out of the input places, in arc order, by
    /// place and id: what goes back should the firing fail.
    pub(crate) consumed: Vec<(PlaceId, TokenId)>,
    /// Beside `consumed`, the input arc that took each token.
    pub(crate) arcs: Vec<usize>,
    /// The tokens the firing reads, by place and id, as its read and survey
    /// arcs chose them at launch: what a refusal names it by while it holds
    /// them.
    pub(crate) reading: Vec<(PlaceId, TokenId)>,
    /// Beside `reading`, the input arc that reads each one.
    pub(crate) read_arcs: Vec<usize>,
    /// When it was launched, by the wall clock.
    pub(crate) launched_at: SystemTime,
    /// The net's own share of each token in `reading`: it keeps the token
    /// in use until the net ends the firing, whenever the body lets go of
    /// its own.
    pub(crate) shares: Vec<crate::place::ErasedToken>,
    /// What its body has done, against its real-time limit.
    pub(crate) watch: Arc<BodyWatch>,
    /// The priority worked out from its binding at its launch, which holds
    /// lower transitions back while it is in flight.
    pub(crate) priority: f64,
    /// Where its body's result waits once it has returned, and its outcome
    /// once it has ended, shared with the [`Firing`](crate::Firing)s a
    /// program holds.
    pub(crate) end: Arc<crate::firing::End>,
}

impl fmt::Debug for Flight {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Flight")
            .field("id", &self.id)
            .field("dropped", &(self.mark.strong_count() == 0))
            .field("consumed", &self.consumed)
            .field("arcs", &self.arcs)
            .field("reading", &self.reading)
            .field("read_arcs", &self.read_arcs)
            .field("launched_at", &self.launched_at)
            .field("watch", &self.watch)
            .field("priority", &self.priority)
            .finish()
    }
}

/// A function the engine abandoned that had not returned when the net last
/// looked: what [`Net::abandoned`](crate::Net::abandoned) lists and what
/// keeps the net from launching.
#[derive(Debug, Clone)]
pub(crate) struct AbandonedFunction {
    /// The firing it ran for, and its transition, in the net `net`.
    pub(crate) firing: FiringId,
    pub(crate) transition: TransitionId,
    /// The net whose firing it was: this one, or a net it replaced.
    pub(crate) net: NetId,
    /// Its transition's name in that net.
    pub(crate) name: String,
    /// How its firing failed: timed out or cancelled.
    pub(crate) kind: FailureKind,
    /// When its firing was launched.
    pub(crate) launched_at: SystemTime,
    /// Its watch, which says when it returns.
    pub(crate) watch: Arc<BodyWatch>,
    /// The tokens of this net its firing held, read, or taken and put
    /// back, and the net's own share of each: what keeps them in use until
    /// the net finds the function returned.
    pub(crate) held: Vec<(PlaceId, TokenId)>,
    pub(crate) shares: Vec<crate::place::ErasedToken>,
}

/// A function the engine abandoned that still runs, as
/// [`Net::abandoned`](crate::Net::abandoned) lists it: the firing it ran
/// for, which failed as timed out or cancelled, its transition, the net
/// whose firing it was, why it was abandoned and since when. Until it
/// returns, the net and every net inside it launch nothing
/// ([`FunctionStillRunning`](crate::FunctionStillRunning)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Abandoned {
    /// The firing's id, in the net `net`.
    pub firing: FiringId,
    /// Its transition, in the net `net`.
    pub transition: TransitionId,
    /// The net whose firing it was: the net that lists it, or a net that
    /// one replaced and took it on from
    /// ([`continue_abandoned`](crate::Net::continue_abandoned)), whose
    /// transition ids are its own.
    pub net: NetId,
    /// Why it was abandoned: [`FailureKind::TimedOut`] for a firing that
    /// ran past its real-time limit, [`FailureKind::Cancelled`] for one
    /// cancelled or dropped.
    pub kind: FailureKind,
    /// When its firing was launched, by the wall clock.
    pub launched_at: SystemTime,
}

/// The mark a firing in flight holds, as its
/// [`Launched`](crate::firing::Launched) and then its
/// [`Completed`](crate::firing::Completed), and the net a [`Weak`] to
/// ([`Flight::mark`]): the pattern of the hold on a token's nets (DESIGN
/// §6.9). It carries nothing; that it is gone is the message.
#[derive(Debug)]
pub(crate) struct FlightMark;

/// A transition's firings in three counts, or a net's, the sums over its
/// own transitions (DESIGN §4.1): [`Net::counts`](crate::Net::counts),
/// [`Net::transition_counts`](crate::Net::transition_counts) and
/// [`TransitionInfo::counts`].
///
/// `launched` moves when a firing's tokens are taken, `landed` when its
/// outputs are placed, and `failed` when it fails, of whatever
/// [kind](crate::FailureKind). What is in flight is what is left,
/// [`in_flight`](Counts::in_flight),
/// worked out and never kept. A firing in a net inside the net is counted by
/// that net alone.
///
/// ```
/// # use petritype::{Counts, Launch, Lent, NetBuilder, TakeArc};
/// # let mut b = NetBuilder::new();
/// # let inbox = b.place::<u32>("Inbox");
/// # let out = b.place::<u32>("Out");
/// # b.seed(inbox, [1, 2]);
/// let double = b
///     .transition("Double", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u32>| (*n * 2,))
///     .id();
/// let mut net = b.build()?;
/// net.fire_with(double, Launch::WAIT)?;
/// let firing = net.fire(double)?.expect("named");
/// assert_eq!(net.counts(), Counts { launched: 2, landed: 1, failed: 0 });
/// assert_eq!(net.counts().in_flight(), 1);
/// net.wait(&[firing])?;
/// assert_eq!(net.transition_counts(double), Counts { launched: 2, landed: 2, failed: 0 });
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Counts {
    /// Firings launched: their tokens taken.
    pub launched: u64,
    /// Firings landed: their outputs placed.
    pub landed: u64,
    /// Firings failed: their tokens put back.
    pub failed: u64,
}

impl Counts {
    /// The firings launched and neither landed nor failed:
    /// `launched - landed - failed`, zero should the three not add up.
    pub fn in_flight(&self) -> u64 {
        self.launched
            .saturating_sub(self.landed.saturating_add(self.failed))
    }

    /// These counts and `other`'s together.
    pub(crate) fn plus(self, other: Counts) -> Counts {
        Counts {
            launched: self.launched + other.launched,
            landed: self.landed + other.landed,
            failed: self.failed + other.failed,
        }
    }
}

/// A view of one transition, for building and refreshing a diagram.
///
/// Returned by value from [`Net::transitions`](crate::Net::transitions), like
/// [`PlaceInfo`](crate::PlaceInfo): the net stores the pieces and this struct
/// is assembled on demand, so it can never go stale. The slices borrow the
/// net, so nothing is allocated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct TransitionInfo<'a> {
    /// The transition's name, unique within the net.
    pub name: &'a str,
    /// Input places and how each is read, in declaration order, the
    /// [inhibitor arcs](TransitionBuilder::inhibitor) after the body's
    /// inputs. A place stands here once for each arc on it: two or more
    /// times only for take arcs, each of which takes tokens of its own
    /// (since 0.4.0), and beside an inhibitor arc, which takes none.
    ///
    /// Arcs only. A [`Param<T>`](crate::Param) is an input of the
    /// transition but not an arc of the net (it reads no place and is no
    /// node in a diagram), so it appears in [`params`](TransitionInfo::params)
    /// instead, and never in [`Net::arcs`](crate::Net::arcs).
    pub inputs: &'a [(PlaceId, ArcKind)],
    /// One entry per input arc, in the order of
    /// [`inputs`](TransitionInfo::inputs): the arc's name, unique among the
    /// transition's inputs.
    pub input_names: &'a [String],
    /// One entry per input arc, in the order of
    /// [`inputs`](TransitionInfo::inputs): the arc's [`Filter`], as
    /// declared, and `None` for an arc without one.
    ///
    /// Beside `inputs` rather than inside it, so that the arc list keeps its
    /// shape and [`ArcKind`] stays `Copy`; `filters[i]` belongs to
    /// `inputs[i]`.
    pub filters: &'a [Option<Filter>],
    /// One entry per input arc, in the order of
    /// [`inputs`](TransitionInfo::inputs): the ports of its tokens' nets the
    /// arc says its body reaches, as declared with
    /// [`reaching`](crate::TakeArc::reaching), empty for an arc that names none
    /// (since 2026-11-23).
    pub reaches: &'a [Vec<String>],
    /// The types of the [parameters](crate::Param) this transition asks
    /// for, by type name, in declaration order.
    ///
    /// Type names and names, nothing else: a parameter has no `Debug` bound,
    /// and a reader is told what a transition *needs*, never what it was
    /// given. A renderer badges the transition with these; the values live
    /// on the net and are read with [`Net::param`](crate::Net::param).
    pub params: &'a [&'static str],
    /// The names of those parameters, in the same order as
    /// [`params`](TransitionInfo::params) (since 2026-12-02).
    pub param_names: &'a [String],
    /// Output places, in declaration order.
    pub outputs: &'a [PlaceId],
    /// One entry per output arc, in the order of
    /// [`outputs`](TransitionInfo::outputs): the arc's name, unique among
    /// the transition's outputs.
    pub output_names: &'a [String],
    /// The on/off switch, as
    /// [`Net::switch_on`](crate::Net::switch_on) and
    /// [`Net::switch_off`](crate::Net::switch_off) leave it.
    ///
    /// This is *not* whether the transition can fire now: a switched-on
    /// transition whose input places are empty, or whose guard says no, is
    /// still `switched_on`. What can fire is
    /// [`Net::is_enabled`](crate::Net::is_enabled).
    pub switched_on: bool,
    /// Whether a firing of this transition is in flight right now: one was
    /// launched and has not landed or failed yet.
    /// How many, is [`counts`](TransitionInfo::counts)'
    /// [`in_flight`](Counts::in_flight).
    ///
    /// A transition with as many firings in flight as its
    /// [`auto_concurrency`](TransitionInfo::auto_concurrency) is not
    /// enabled, whatever its places hold. A diagram usually draws it
    /// differently: this is the transition that is *working*. A firing
    /// whose body has returned is in flight here until a call lands it.
    pub in_flight: bool,
    /// The most of its firings that may be in flight at once, 1 unless
    /// [`TransitionBuilder::auto_concurrency`] said more (since 2026-12-07).
    pub auto_concurrency: u32,
    /// How many of its bodies share one thread of the capacity in threads,
    /// 1 unless [`TransitionBuilder::per_thread`] said more (since
    /// 2026-12-07).
    pub per_thread: u32,
    /// Its firings launched, landed and failed (since 2026-12-06):
    /// [`Net::transition_counts`](crate::Net::transition_counts).
    pub counts: Counts,
    /// The name of the group the transition is in, as
    /// [`TransitionBuilder::group`] put it there, or `None` for a
    /// transition in no group. Only drawings read it: being in
    /// a group changes nothing about how the transition fires.
    pub group: Option<&'a str>,
    /// The transition's guard, as [`TransitionBuilder::guard`] gave it, or
    /// `None` for none (since 2026-12-03).
    pub guard: Option<&'a GuardInfo>,
    /// Its priority, as [`TransitionBuilder::priority`] gave it: the
    /// number 0 for one that declared none (since 2026-12-07).
    pub priority: &'a PriorityInfo,
    /// Whether its body runs on the thread that runs the firing rather than
    /// on another ([`TransitionBuilder::inline`], since 2026-12-06).
    pub inline: bool,
    /// The real time one of its firings may take, from its launch until its
    /// body returns: its own, else its net's default, else
    /// [`DEFAULT_REAL_TIME_LIMIT`](crate::DEFAULT_REAL_TIME_LIMIT)
    /// ([`TransitionBuilder::real_time_limit`], since 2026-12-06).
    pub real_time_limit: Duration,
    /// What one of its functions reads that the net does not hold, if it
    /// declared that ([`TransitionBuilder::reads_external_state`]).
    pub reads_external_state: Option<&'a ExternalState>,
}

/// What a transition declares when its guard, a filter or its priority reads
/// something the net does not hold, a clock for one
/// ([`TransitionBuilder::reads_external_state`]): the net then asks it again
/// at each choice and each reading rather than keep its answer (the crate
/// docs say what a net keeps).
///
/// Both parts are optional. `recheck_every` is how long an answer holds:
/// a run that waits with nothing to do wakes then and asks again, for state
/// that nobody signals; without it, the program wakes the run when the
/// outside thing changes. `what` says what is read, and is drawn.
///
/// ```
/// use std::time::Duration;
/// use petritype::ExternalState;
///
/// let clock = ExternalState::new()
///     .what("the clock")
///     .recheck_every(Duration::from_secs(1));
/// assert_eq!(clock.what.as_deref(), Some("the clock"));
/// assert_eq!(clock.recheck_every, Some(Duration::from_secs(1)));
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct ExternalState {
    /// How long an answer holds before a waiting run asks again: positive,
    /// and one the clock can count to.
    pub recheck_every: Option<Duration>,
    /// A short text saying what is read.
    pub what: Option<String>,
}

impl ExternalState {
    /// The declaration alone, with neither part.
    pub fn new() -> ExternalState {
        ExternalState::default()
    }

    /// Says what is read, for the drawing.
    #[must_use]
    pub fn what(mut self, what: impl Into<String>) -> ExternalState {
        self.what = Some(what.into());
        self
    }

    /// Asks a waiting run to ask again after `interval`.
    #[must_use]
    pub fn recheck_every(mut self, interval: Duration) -> ExternalState {
        self.recheck_every = Some(interval);
        self
    }
}

/// The handle [`NetBuilder::transition`](crate::NetBuilder::transition)
/// returns, for the options that belong to one transition.
///
/// It holds the builder borrowed, which is why places are declared first: the
/// borrow lasts as long as the chain. Each option takes `&mut self` and
/// returns `&mut Self`, so they chain, and [`id`](TransitionBuilder::id)
/// yields the [`TransitionId`] when something later names this transition:
///
/// ```
/// # use petritype::{Guard, Lent, NetBuilder, TakeArc};
/// # let mut b = NetBuilder::new();
/// # let inbox = b.place::<u32>("Inbox");
/// # let out = b.place::<u32>("Out");
/// let double = b
///     .transition("Double", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u32>| (*n * 2,))
///     .guard(Guard::function("small", ("inbox",), |n: &u32| *n < 100))
///     .priority(1.0)
///     .id();
/// ```
///
/// `output_distribution` is deliberately *not* one of these options: by the
/// time this handle exists the body's return type has been erased, and the
/// point of an output distribution function is that its own return type
/// decides the output form. It is a method on the body instead:
/// [`OutputDistribution::output_distribution`](crate::OutputDistribution::output_distribution),
/// applied before `transition()` is called.
pub struct TransitionBuilder<'a> {
    /// The builder to write the options into.
    pub(crate) builder: &'a mut crate::NetBuilder,
    pub(crate) id: TransitionId,
}

impl TransitionBuilder<'_> {
    /// The id of the transition just declared, for the read API, events,
    /// launching and landing. Only needed if something later names this
    /// transition.
    pub fn id(&self) -> TransitionId {
        self.id
    }

    /// Adds an [`InhibitorArc`](crate::InhibitorArc): the transition is
    /// [enabled](crate::Net::enabled) only while the arc's place holds
    /// fewer than its count of tokens its filter accepts.
    ///
    /// An inhibitor arc hands the body nothing, so it is added here rather
    /// than among the inputs the body is handed, and stands after them
    /// among the transition's input arcs, in the order of the calls. Each
    /// call adds one arc; its name, written last, is unique among the
    /// transition's inputs like any input's
    /// ([`BuildError::DuplicateArcName`](crate::BuildError::DuplicateArcName)).
    /// A transition whose inputs are a wiring adds its inhibitor arcs here
    /// as well.
    ///
    /// ```
    /// # use petritype::{InhibitorArc, Lent, NetBuilder, TakeArc};
    /// let mut b = NetBuilder::new();
    /// let orders = b.place::<u32>("Orders");
    /// let alarms = b.place::<String>("Alarms");
    /// let shipped = b.place::<u32>("Shipped");
    /// b.seed(orders, [7]);
    /// b.port(alarms);
    /// let ship = b
    ///     .transition("Ship", (TakeArc::new(orders).named("order"),), (shipped.named("shipped"),), |n: Lent<u32>| (n.pass_on(),))
    ///     .inhibitor(InhibitorArc::new(alarms).named("no_alarm"))
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// assert!(net.is_enabled(ship));
    /// net.put(alarms, "fire".to_owned());
    /// assert!(!net.is_enabled(ship), "an alarm holds it back");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Panics
    ///
    /// If the arc's place came from another net, as for every arc.
    pub fn inhibitor<T>(&mut self, arc: crate::NamedArc<crate::InhibitorArc<T>>) -> &mut Self {
        let crate::arc::InputSpec::Arc {
            place,
            kind,
            net,
            filter,
            ..
        } = arc.arc().spec()
        else {
            unreachable!("an inhibitor arc describes an arc")
        };
        self.builder
            .record_inhibitor(self.id, arc.name().to_owned(), place, net, kind, filter);
        self
    }

    /// Gives the transition its guard: it is
    /// [enabled](crate::Net::enabled) only with a binding the guard says
    /// yes to. See [`Guard`] for what a guard is handed.
    ///
    /// ```
    /// use petritype::{Guard, Launch, Lent, NetBuilder, TakeArc};
    ///
    /// #[derive(Debug, Clone)]
    /// struct Order { unit: u32 }
    ///
    /// let mut b = NetBuilder::new();
    /// let orders = b.place::<Order>("Orders");
    /// let units = b.place::<u32>("Units");
    /// let done = b.place::<(Order, u32)>("Done");
    /// b.key(orders, "unit", |order: &Order| order.unit);
    /// b.key(units, "unit", |unit: &u32| *unit);
    /// b.seed(orders, [Order { unit: 7 }]);
    /// b.seed(units, [3, 7]);
    /// b.transition(
    ///     "Assign",
    ///     (TakeArc::new(orders).named("order"), TakeArc::new(units).named("unit")),
    ///     (done.named("done"),),
    ///     |order: Lent<Order>, unit: Lent<u32>| (((*order).clone(), *unit),),
    /// )
    /// .guard(Guard::same_key(("order", "unit"), ("unit", "unit")));
    /// let mut net = b.build()?;
    ///
    /// net.fire_with(None, Launch::WAIT)?;
    /// assert_eq!(net.count(units.id()), 1, "unit 7 went with its order");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// A second call replaces the first.
    ///
    /// # Errors
    ///
    /// [`BuildError::GuardRefused`](crate::BuildError::GuardRefused) from
    /// [`build`](crate::NetBuilder::build) for a guard that cannot be asked
    /// of the transition's arcs.
    pub fn guard(&mut self, guard: Guard) -> &mut Self {
        self.builder.transition_slot(self.id).guard = Some(guard.into_info());
        self
    }

    /// Gives the transition its [priority](crate::priority): a finite
    /// number, `.priority(5.0)`, or a designer's function,
    /// [`Priority::function`]. One that declares none has the number 0.
    ///
    /// A priority holds lower transitions back: a transition is
    /// [firable](crate::Net::is_firable) only while no transition of higher
    /// priority in its net is firable or has a firing in flight, in every
    /// way of running, and the selector is offered only firable ones. A
    /// second call replaces the first.
    ///
    /// ```
    /// # use petritype::{Lent, NetBuilder, TakeArc};
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<u32>("Inbox");
    /// let out = b.place::<u32>("Out");
    /// b.seed(inbox, [1]);
    /// let slow = b.transition("Slow", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u32>| (n.pass_on(),)).id();
    /// let fast = b
    ///     .transition("Fast", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u32>| (n.pass_on(),))
    ///     .priority(1.0)
    ///     .id();
    /// let mut net = b.build()?;
    /// assert_eq!(net.firable()?, [fast], "Slow is enabled and held back");
    /// assert!(net.fire(slow).is_err(), "outranked");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`BuildError::InvalidPriority`](crate::BuildError::InvalidPriority)
    /// from [`build`](crate::NetBuilder::build) for a number that is not
    /// finite, and
    /// [`BuildError::PriorityRefused`](crate::BuildError::PriorityRefused)
    /// for a function that asks what the transition and the net cannot hand
    /// it.
    pub fn priority(&mut self, priority: impl Into<Priority>) -> &mut Self {
        self.builder.transition_slot(self.id).priority = priority.into().into_info();
        self
    }

    /// Puts this transition in a group, one that
    /// [`NetBuilder::group`](crate::NetBuilder::group) declared: a label
    /// that drawings read and the engine never does.
    ///
    /// ```
    /// # use petritype::{Lent, NetBuilder, TakeArc};
    /// let mut b = NetBuilder::new();
    /// let walk = b.group("Walk");
    /// let trail = b.place::<u32>("Trail");
    /// let walked = b.place::<u32>("Walked");
    /// b.transition("Walk", (TakeArc::new(trail).named("trail"),), (walked.named("walked"),), |leg: Lent<u32>| (leg.pass_on(),))
    ///     .group(walk);
    /// let net = b.build()?;
    ///
    /// let (_, info) = net.transitions().next().unwrap();
    /// assert_eq!(info.group, Some("Walk"));
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    ///
    /// A transition is in one group or in none. The same group again
    /// changes nothing.
    ///
    /// # Errors
    ///
    /// [`BuildError::TransitionInTwoGroups`](crate::BuildError::TransitionInTwoGroups)
    /// from [`build`](crate::NetBuilder::build) if the transition is put in
    /// a second group; it stays in the first until then. The call itself is
    /// infallible, as the other options are.
    ///
    /// # Panics
    ///
    /// If `group` came from a different builder.
    pub fn group(&mut self, group: crate::GroupRef) -> &mut Self {
        self.builder.transition_in_group(self.id, group);
        self
    }

    /// Runs this transition's body on the thread that launches its firing,
    /// within the launch, rather than on another (since 2026-12-06): inside
    /// [`fire`](crate::Net::fire), [`step`](crate::Net::step), a press or a
    /// run. A `fire` or a `step` lands it before it returns.
    ///
    /// For a body that must run on that thread: one that touches state
    /// tied to it, or that must not pay for the hand-over to another. Its
    /// real-time limit is checked when it returns, since nothing else can
    /// watch it: a late result is refused and the firing fails as
    /// [timed out](crate::FailureKind::TimedOut), and a body that never
    /// returns holds the program. In a browser, which has no threads, only
    /// an inline transition can launch.
    ///
    /// ```
    /// # use petritype::{Lent, NetBuilder, TakeArc};
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<u32>("Inbox");
    /// let out = b.place::<std::thread::ThreadId>("Out");
    /// b.seed(inbox, [1]);
    /// b.transition("Here", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |_: Lent<u32>| {
    ///     (std::thread::current().id(),)
    /// })
    /// .inline();
    /// let mut net = b.build()?;
    /// net.fire(None)?;
    /// let (ran, _) = net.tokens(out.id()).next().unwrap();
    /// assert_eq!(net.token(out.id(), ran), Some(&std::thread::current().id()));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn inline(&mut self) -> &mut Self {
        self.builder.transition_slot(self.id).inline = true;
        self
    }

    /// Gives this transition its own real-time limit (since 2026-12-06):
    /// the real time one of its firings may take, counted from its launch
    /// until its body returns, whatever happens in between. A result that
    /// waits to be landed is not late. Without one, the transition keeps
    /// to its net's default
    /// ([`NetBuilder::real_time_limit`](crate::NetBuilder::real_time_limit)),
    /// or else to [`DEFAULT_REAL_TIME_LIMIT`](crate::DEFAULT_REAL_TIME_LIMIT).
    ///
    /// A firing that runs past it fails as
    /// [timed out](crate::FailureKind::TimedOut): its tokens go back with
    /// their ids, and a run stops. A body cannot be stopped: it is
    /// abandoned and runs on, its result and every write it tries into a
    /// net refused, and until it returns the net and every net inside it
    /// launch nothing ([`Net::abandoned`](crate::Net::abandoned)). A second
    /// call replaces the first.
    ///
    /// # Errors
    ///
    /// [`BuildError::InvalidRealTimeLimit`](crate::BuildError::InvalidRealTimeLimit)
    /// from [`build`](crate::NetBuilder::build) for a limit of zero, or one
    /// the clock cannot count to, which is no limit.
    pub fn real_time_limit(&mut self, limit: Duration) -> &mut Self {
        self.builder.transition_slot(self.id).real_time_limit = Some(limit);
        self
    }

    /// Declares that its guard, a filter of one of its arcs or its priority
    /// reads something the net does not hold ([`ExternalState`]): the net
    /// asks it again at each choice and each reading rather than keep its
    /// answer, and the drawing shows it. A second call replaces the first.
    ///
    /// ```
    /// use std::time::Duration;
    /// use petritype::{ExternalState, Guard, NetBuilder, ReadArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let ready = b.place::<u32>("Ready");
    /// b.transition("Tick", (ReadArc::new(ready).named("ready"),), (), |_: &u32| ())
    ///     .guard(Guard::function("daytime", ("ready",), |_: &u32| true))
    ///     .reads_external_state(
    ///         ExternalState::new()
    ///             .what("the clock")
    ///             .recheck_every(Duration::from_secs(1)),
    ///     );
    /// let net = b.build()?;
    /// let (_, tick) = net.transitions().next().unwrap();
    /// assert_eq!(
    ///     tick.reads_external_state.and_then(|external| external.what.as_deref()),
    ///     Some("the clock")
    /// );
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`BuildError::InvalidRecheckInterval`](crate::BuildError::InvalidRecheckInterval)
    /// from [`build`](crate::NetBuilder::build) for a `recheck_every` of zero,
    /// or one the clock cannot count to.
    pub fn reads_external_state(&mut self, external: ExternalState) -> &mut Self {
        self.builder.transition_slot(self.id).external = Some(external);
        self
    }

    /// Lets up to `firings` firings of this transition be in flight at once
    /// (since 2026-12-07): its auto-concurrency, 1 unless this says more. A
    /// transition with that many in flight is not
    /// [enabled](crate::Net::enabled) until one lands or fails. Above 1, no
    /// order is promised between its firings, and two of them may read one
    /// token. A second call replaces the first.
    ///
    /// ```
    /// # use std::num::NonZeroUsize;
    /// # use petritype::{Launch, Lent, NetBuilder, TakeArc};
    /// let mut b = NetBuilder::new();
    /// let orders = b.place::<u32>("Orders");
    /// let plates = b.place::<u32>("Plates");
    /// b.seed(orders, [1, 2, 3]);
    /// let cook = b
    ///     .transition("Cook", (TakeArc::new(orders).named("order"),), (plates.named("plate"),), |n: Lent<u32>| (n.pass_on(),))
    ///     .auto_concurrency(2)
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// assert_eq!(net.enabling_degree(cook), 2, "three orders, two cooks");
    /// // One step launches both, given threads for both bodies.
    /// let cooking = net.step_with(Launch { threads: NonZeroUsize::new(2), wait: false })?;
    /// assert_eq!(cooking.len(), 2);
    /// assert!(!net.is_enabled(cook), "both cooks are busy");
    /// net.wait(&cooking)?;
    /// assert_eq!(net.enabling_degree(cook), 1, "one order left");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`BuildError::InvalidAutoConcurrency`](crate::BuildError::InvalidAutoConcurrency)
    /// from [`build`](crate::NetBuilder::build) for 0, which would never
    /// let the transition fire.
    pub fn auto_concurrency(&mut self, firings: u32) -> &mut Self {
        self.builder.transition_slot(self.id).auto_concurrency = firings;
        self
    }

    /// Lets `bodies` of this transition's bodies share one thread of the
    /// capacity in threads (since 2026-12-07), 1 unless this says more: each
    /// body in flight on a thread uses `1 / bodies` of the capacity every
    /// launch is judged against ([`Launch`](crate::Launch),
    /// [`Mode`](crate::drivers::Mode)). For bodies that mostly wait on the
    /// world outside: with 10 to a thread and 2 threads, 20 may run at
    /// once, within the transition's
    /// [auto-concurrency](TransitionBuilder::auto_concurrency). Each still
    /// runs on a thread of its own; the number says how much of the cap it
    /// counts for. A second call replaces the first.
    ///
    /// ```
    /// use std::num::NonZeroUsize;
    ///
    /// use petritype::drivers::{self, Limits, Mode};
    /// # use petritype::{Lent, NetBuilder, TakeArc};
    /// let mut b = NetBuilder::new();
    /// let urls = b.place::<u32>("Urls");
    /// let pages = b.place::<u32>("Pages");
    /// b.seed(urls, 0..20);
    /// b.transition("Fetch", (TakeArc::new(urls).named("url"),), (pages.named("page"),), |n: Lent<u32>| (n.pass_on(),))
    ///     .auto_concurrency(20)
    ///     .per_thread(10);
    /// let mut net = b.build()?;
    ///
    /// // Two threads hold all twenty fetches at once.
    /// let two = Mode::ConcurrentWith { threads: NonZeroUsize::new(2).unwrap() };
    /// let summary = drivers::run(&mut net, two, Limits::default())?;
    /// assert_eq!(summary.counts.landed, 20);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`BuildError::InvalidPerThread`](crate::BuildError::InvalidPerThread)
    /// from [`build`](crate::NetBuilder::build) for 0, and
    /// [`BuildError::PerThreadInline`](crate::BuildError::PerThreadInline)
    /// for a number other than 1 on an [inline](TransitionBuilder::inline)
    /// transition, whose body uses no thread.
    pub fn per_thread(&mut self, bodies: u32) -> &mut Self {
        self.builder.transition_slot(self.id).per_thread = bodies;
        self
    }
}

impl fmt::Debug for TransitionBuilder<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Deliberately not the whole builder: this is a handle to one
        // transition, and printing the net around it would bury that.
        f.debug_struct("TransitionBuilder")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}
