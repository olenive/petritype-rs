//! Transitions: what the net stores, what the read API reports, and the
//! handle the builder returns while a transition is being declared.

use std::any::TypeId;
use std::fmt;
use std::sync::{Arc, Weak};
use std::time::Duration;

use crate::arc::{ArcKind, OutputCount};
use crate::binding_function::BindingBound;
use crate::clock::SystemTime;
use crate::erased::Function;
use crate::event::FailureKind;
use crate::filter::Filter;
use crate::firing::FunctionWatch;
use crate::guard::{Asked, AskedInput, Guard, GuardInfo};
use crate::ids::{FiringId, NetId, PlaceId, TokenId, TransitionId};
use crate::priority::{Priority, PriorityInfo};
use crate::search::Pin;

/// Where one of the transition function's arguments comes from (DESIGN
/// §10).
///
/// A transition's inputs are written as one tuple, which is also the
/// function's parameter list, but the two kinds of input are stored apart:
/// the arcs in [`TransitionSlot::inputs`](TransitionSlot::inputs), which is
/// what the enabling check, the read API and the build-time checks read,
/// and the parameters nowhere but here. This is the thread back: one entry
/// per argument, in tuple order, saying which list the argument comes out
/// of.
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
    /// The amount of one of this transition's [`amounts`], with its place's
    /// level, as they stood at the firing's first moment.
    ///
    /// [`amounts`]: TransitionSlot::amounts
    Amount {
        /// The arc's name, which the build checks takes, reads or surveys an
        /// amount.
        name: String,
        /// The type of number asked for, which the build checks its place's
        /// against.
        kind: crate::quantity_place::QuantityKind,
    },
    /// The number that the binding function gave this firing for an amount.
    AmountByName {
        /// The amount's name, which the build checks an arc of the transition
        /// names.
        name: String,
        /// The type of number asked for, which the build checks against its
        /// places'.
        kind: crate::quantity_place::QuantityKind,
    },
    /// The transition function's own firing
    /// ([`AskFiring`](crate::AskFiring)).
    Firing,
}

/// One transition as the net holds it, with its transition function's types
/// erased.
///
/// There is no `routing` field: a function that routes its outputs by type
/// resolves its `TypeId -> output index` table when it is declared and the
/// erased function captures it, so the net itself stores nothing about
/// routing and firing costs one lookup either way.
pub(crate) struct TransitionSlot {
    /// The name given in the builder; unique within a net.
    pub(crate) name: String,
    /// The same, shared with what each of its firings leaves the program
    /// ([`End`](crate::firing::End)).
    pub(crate) shared_name: Arc<str>,
    /// Input places and how each is read, in declaration order, with the
    /// [parameters](crate::Param) left out. A place may stand here more
    /// than once, each arc with tokens of its own
    /// ([`shared`](TransitionSlot::shared)).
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
    /// whose place another input arc of this transition reads, inhibitor
    /// arcs left out, in arc order. Found when the transition is declared;
    /// empty for almost every transition. The search chooses their tokens
    /// together ([`sharing`](crate::sharing)).
    pub(crate) shared: Vec<usize>,
    /// One entry per input arc, beside [`inputs`](TransitionSlot::inputs):
    /// the arc's filter, `None` for an arc without one. Apart rather than
    /// inside the kind so that the kind stays `Copy` and everything that
    /// reads only places reads on unchanged.
    pub(crate) filters: Vec<Option<Filter>>,
    /// Whether one designer's filter stands twice among those of its input
    /// arcs on one place, on two arcs or within one arc's, which share its
    /// answers; set when the net is built.
    pub(crate) repeats_a_filter: bool,
    /// One entry per input arc, beside [`inputs`](TransitionSlot::inputs):
    /// the places of its tokens' nets the arc says its transition function
    /// changes ([`reaching`](crate::TakeArc::reaching)), empty for an arc
    /// that names none. Shared, so that a firing that hands its function a
    /// net keeps them on its [`Hold`](crate::encapsulated::Hold) for the
    /// price of a count.
    pub(crate) reaches: std::sync::Arc<[Vec<crate::reach::Reach>]>,
    /// Beside [`reaches`](TransitionSlot::reaches), entry by entry, what
    /// the transition function may put there as the landing checks it,
    /// filled when the net is built: a name alone puts any number of new
    /// tokens.
    pub(crate) reach_rules: std::sync::Arc<[Vec<OutputRule>]>,
    /// Whether an entry of its reach declares a most other than 0, so that
    /// a token whose net has not the room for it is passed over; set when
    /// the net is built.
    pub(crate) reach_room: bool,
    /// Whether an entry of the reach of an input arc removes a least of 1
    /// or more, so that the arc passes over a token whose nets hold too few
    /// there. Worked out when the net is built.
    pub(crate) reach_removes: bool,
    /// One entry per input arc, beside [`inputs`](TransitionSlot::inputs):
    /// whether it cancels the firings reserved in the nets of the tokens it
    /// takes ([`cancels_reserved`](crate::TakeArc::cancels_reserved)).
    pub(crate) cancels_reserved: Vec<bool>,
    /// One entry per input arc, beside [`inputs`](TransitionSlot::inputs),
    /// whose kinds have the numbers these come to as the net's parameters
    /// stand ([`arc_limits`](crate::arc_limits)): the least an arc of every
    /// token declares, `None` for every other arc.
    pub(crate) at_least: Vec<Option<BindingBound>>,
    /// Beside it, the most an arc of every token that takes declares.
    pub(crate) at_most: Vec<Option<BindingBound>>,
    /// Whether an arc has a most, so that a search reads one: set with the
    /// numbers.
    pub(crate) capped: bool,
    /// One entry per input arc, beside [`inputs`](TransitionSlot::inputs):
    /// whether its binding function decides it, choosing its tokens; set
    /// when the net is built, from the arcs the build found it decides
    /// ([`TransitionInfo::chosen_by_binding_function`]).
    pub(crate) chosen_by_binding_function: Vec<bool>,
    /// One entry per input arc, beside [`inputs`](TransitionSlot::inputs):
    /// whether every token the arc takes is passed on, so that a token
    /// whose net has a firing reserved is not passed over for it, nor one
    /// whose net has a firing in flight where the arc
    /// [`moves`](TransitionSlot::moves) such a token; set when
    /// the net is built, from the declarations of its output arcs and
    /// reaches.
    pub(crate) whole: Vec<bool>,
    /// The subnet places whose subnets a read arc of the net reads whole and this
    /// transition reads so or changes at a port, in declaration order: at each it waits
    /// for the firings of some transitions, and theirs for its own
    /// ([`whole_subnet`](crate::whole_subnet)). Set when the net is built.
    pub(crate) apart: Box<[PlaceId]>,
    /// The type names of the parameters the transition asks for, in
    /// declaration order: what
    /// [`TransitionInfo::params`](TransitionInfo::params) reports so that a
    /// renderer can badge the transition (DESIGN §10).
    pub(crate) params: Vec<&'static str>,
    /// The names of those parameters, in the same order:
    /// [`TransitionInfo::param_names`](TransitionInfo::param_names).
    pub(crate) param_names: Vec<String>,
    /// One entry per transition function argument, in the order the input
    /// tuple was written: an index into [`inputs`](TransitionSlot::inputs),
    /// or a parameter type to look up in the net.
    pub(crate) args: Vec<ArgSource>,
    /// The place of each output arc, in declaration order. A result tagged
    /// with an index, as a tuple's position, a wiring struct's field and a
    /// value routed by type are, goes to the place at that index.
    pub(crate) outputs: Vec<PlaceId>,
    /// One entry per output arc, beside
    /// [`outputs`](TransitionSlot::outputs): the arc's name, unique among
    /// the transition's outputs.
    pub(crate) output_names: Vec<String>,
    /// Beside [`outputs`](TransitionSlot::outputs): how many tokens each
    /// arc carries, as declared, set when the net is built.
    pub(crate) output_counts: Vec<OutputCount>,
    /// Beside [`outputs`](TransitionSlot::outputs): the input arc whose
    /// tokens each arc passes on, by name, as declared.
    pub(crate) passes_on: Vec<Option<String>>,
    /// Beside [`outputs`](TransitionSlot::outputs): what a landing checks
    /// of each arc, its names resolved to input arcs.
    pub(crate) output_rules: Vec<OutputRule>,
    /// What its arcs on quantitative places move, `None` for a transition with
    /// no such arc: boxed, so that one without, as most are, stays small.
    pub(crate) amounts: Option<Box<crate::amount_arcs::Amounts>>,
    /// Whether a place it takes from has a minimum or a place it produces
    /// into has a capacity, set when the net is built: only then are a
    /// place's limits looked at for it ([`limits`](crate::limits)).
    pub(crate) limited: bool,
    /// Whether a place it takes from has a capacity, set when the net is
    /// built: only then does its landing mark that place, for the room its
    /// tokens out with the firing gave back.
    pub(crate) frees_room: bool,
    /// Whether a place without a capacity it takes from has its level read
    /// by a binding function of its net, or is a window or a port, whose
    /// level a net inside or around may read: only then does its landing
    /// mark the readers of those levels ([`Net::touch_levels`](crate::Net)).
    pub(crate) frees_levels: bool,
    /// Whether an output arc of it is at a port that a completion criterion of the
    /// subnet names: only then is the subnet told what each of its firings may put
    /// there ([`Net::tell_subnets`](crate::Net)).
    pub(crate) tells_subnets: bool,
    /// The erased function, called on a thread or inline, or async. It
    /// stays here while a firing runs: the launch carries a share of it to
    /// wherever it is called.
    pub(crate) function: Function,
    /// The firings of this transition reserved or in flight, oldest first:
    /// each pushed when its tokens are taken and taken out, by its id, as it
    /// lands or fails, or as the net finds it dropped. The transition is
    /// enabled only while there are fewer than its
    /// [`auto_concurrency`](TransitionSlot::auto_concurrency).
    pub(crate) flights: Vec<Flight>,
    /// The most of its firings that may be reserved, in flight or between
    /// tries at once, at least 1 once the net is built
    /// ([`TransitionBuilder::auto_concurrency`]).
    pub(crate) auto_concurrency: u32,
    /// Its batch firing, as declared ([`TransitionBuilder::batch`]), or
    /// `None` for a transition that fires one time a firing.
    pub(crate) batch: Option<Batch>,
    /// How many calls of its transition function count as one thread
    /// against the thread limit, at least 1 once the net is built
    /// ([`TransitionBuilder::per_thread`]).
    pub(crate) per_thread: u32,
    /// Its firings reserved, launched, landed and failed
    /// ([`Net::counts`](crate::Net::counts)).
    pub(crate) counts: Counts,
    /// The transition's guard, or `None` for no guard.
    pub(crate) guard: Option<GuardInfo>,
    /// The name of the placement function composed after its transition
    /// function, with that function's type, which tells two functions of
    /// one name apart; `None` for a transition function without one.
    pub(crate) placement_function: Option<(String, std::any::TypeId)>,
    /// The transition's binding function, or `None` for none: boxed, so
    /// that a transition without one, as most are, stays small.
    pub(crate) binding_function: Option<Box<crate::binding_function::BindingFunction>>,
    /// What its binding function asks for, each name found by
    /// [`build`](crate::NetBuilder::build), and the arcs it decides: what
    /// the search asks. `None` until then, and for a transition with none.
    pub(crate) binding: Option<Box<crate::binding_function::Checked>>,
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
    /// Whether its transition function runs on the thread that runs the
    /// firing, rather than on another ([`TransitionBuilder::inline`]); so
    /// does a firing with no function, which has nothing to run.
    pub(crate) inline: bool,
    /// Whether its firings wait to be launched once reserved
    /// ([`TransitionBuilder::waits_for_launch`]).
    pub(crate) waits_for_launch: bool,
    /// Its own real-time limit, as [`TransitionBuilder::real_time_limit`]
    /// gave it, until [`build`](crate::NetBuilder::build), which puts its
    /// net's default where it gave none: from then on the limit its firings
    /// keep to.
    pub(crate) real_time_limit: Option<Duration>,
    /// What it declared one of its functions reads beyond the net
    /// ([`TransitionBuilder::reads_external_state`]), or `None`.
    pub(crate) external: Option<ExternalState>,
    /// Its timing ([`TransitionBuilder::timing`]), or `None` for an
    /// untimed transition.
    pub(crate) timing: Option<crate::timing::Timing>,
    /// By when each of its firings must have landed, from its launch
    /// ([`TransitionBuilder::net_time_deadline`]), or `None`.
    pub(crate) net_time_deadline: Option<crate::timing::Timing>,
    /// How many times a firing's function may be started, as
    /// [`TransitionBuilder::tries`] gave it, until
    /// [`build`](crate::NetBuilder::build), which puts its net's, else 1,
    /// where it gave none: from then on the number its firings keep to.
    pub(crate) tries: Option<u32>,
    /// The wait between two tries of a firing, as
    /// [`TransitionBuilder::wait_between_tries`] gave it, until
    /// [`build`](crate::NetBuilder::build), which puts its net's, else the
    /// default, where it gave none and has more than 1 try: from then on
    /// its firings' wait, `None` for a transition of 1 try.
    pub(crate) wait_between_tries: Option<crate::timing::Timing>,
    /// Whether its firing's failure switches it off, as
    /// [`TransitionBuilder::switched_off_when_failed`] gave it, until
    /// [`build`](crate::NetBuilder::build), which puts its net's, else
    /// false, where it gave none.
    pub(crate) switched_off_when_failed: Option<bool>,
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
            .field("reach_rules", &self.reach_rules)
            // The type names only: a parameter's value is never printed
            // anywhere (DESIGN §10).
            .field("params", &self.params)
            .field("outputs", &self.outputs)
            .field("output_names", &self.output_names)
            .field("output_counts", &self.output_counts)
            .field("passes_on", &self.passes_on)
            .field("amounts", &self.amounts)
            .field("limited", &self.limited)
            .field("frees_room", &self.frees_room)
            .field("frees_levels", &self.frees_levels)
            .field("tells_subnets", &self.tells_subnets)
            .field("flights", &self.flights)
            .field("auto_concurrency", &self.auto_concurrency)
            .field("batch", &self.batch)
            .field("per_thread", &self.per_thread)
            .field("counts", &self.counts)
            .field("guard", &self.guard)
            .field("binding_function", &self.binding_function)
            .field("priority", &self.priority)
            .field("switched_on", &self.switched_on)
            .field("group", &self.group)
            .field("inline", &self.inline)
            .field("waits_for_launch", &self.waits_for_launch)
            .field("real_time_limit", &self.real_time_limit)
            .field("external", &self.external)
            .field("timing", &self.timing)
            .field("net_time_deadline", &self.net_time_deadline)
            .field("tries", &self.tries)
            .field("wait_between_tries", &self.wait_between_tries)
            .field("switched_off_when_failed", &self.switched_off_when_failed)
            .finish()
    }
}

impl TransitionSlot {
    /// Its arcs on quantitative places that do as `does`, in the order declared.
    pub(crate) fn amount_arcs(
        &self,
        does: crate::amount_arcs::AmountArcDoes,
    ) -> impl Iterator<Item = &crate::amount_arcs::DeclaredAmount> {
        let arcs = self.amounts.iter().flat_map(|amounts| &amounts.arcs);
        arcs.filter(move |arc| arc.does == does)
    }

    /// Whether a firing of this transition is in flight, launched, as the
    /// net last found it: one dropped or out of time since is in flight
    /// until the net's next call that launches, lands, waits or cancels
    /// ([`Net::sweep_firings`]).
    /// A reserved firing is not in flight, nor one between tries.
    pub(crate) fn in_flight(&self) -> bool {
        self.flights.iter().any(|flight| !flight.is_waiting())
    }

    /// Whether a firing of this transition is between tries.
    pub(crate) fn has_between_tries(&self) -> bool {
        self.flights.iter().any(Flight::is_between_tries)
    }

    /// Whether a firing of this transition is reserved, waiting for its
    /// launch.
    pub(crate) fn has_reserved(&self) -> bool {
        self.flights.iter().any(Flight::is_reserved)
    }

    /// Its oldest reserved firing, if it has one: the first reserved, which
    /// has the lowest id.
    pub(crate) fn oldest_reserved(&self) -> Option<FiringId> {
        self.flights
            .iter()
            .filter(|flight| flight.is_reserved())
            .map(|flight| flight.id)
            .min_by_key(|id| id.0)
    }

    /// Whether a firing's function needs a thread, and so a share of the
    /// thread limit: neither inline nor async.
    pub(crate) fn needs_thread(&self) -> bool {
        self.runs() == Runs::Thread
    }

    /// How its function runs.
    pub(crate) fn runs(&self) -> Runs {
        if self.function.is_none() {
            Runs::None
        } else if self.function.is_async() {
            Runs::Async
        } else if self.inline {
            Runs::Inline
        } else {
            Runs::Thread
        }
    }

    /// Its `per_thread`, which the build checked is not 0: each transition
    /// function of it on a thread uses `1 / per_thread` of a thread of the
    /// thread limit.
    pub(crate) fn share(&self) -> std::num::NonZeroU32 {
        std::num::NonZeroU32::new(self.per_thread).unwrap_or(std::num::NonZeroU32::MIN)
    }

    /// How many more of its firings its auto-concurrency lets start now: a
    /// firing reserved or between tries counts against it as one in flight
    /// does.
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

    /// The real-time limit its firings keep to, once the net is built: the
    /// longest length there is where it has no function to limit.
    pub(crate) fn limit(&self) -> Duration {
        if self.function.is_none() {
            return Duration::MAX;
        }
        self.real_time_limit
            .unwrap_or(crate::DEFAULT_REAL_TIME_LIMIT)
    }

    /// How many times a firing's function may be started, once the net is
    /// built: 1 or more.
    pub(crate) fn tries(&self) -> u32 {
        self.tries.unwrap_or(1)
    }

    /// Whether the input arc at `arc` only passes its tokens on, once the net
    /// is built, and so takes a token while a firing is in flight in a net it
    /// carries (`enabling.md` 8): every token it takes is passed on
    /// ([`whole`](TransitionSlot::whole)), it declares no reach and it
    /// cancels nothing reserved. Not where the transition waits for its
    /// launch or has more tries than one: the firing that moves such a token
    /// is then always under way, so what waits for it to end waits no longer
    /// than it runs.
    pub(crate) fn moves(&self, arc: usize) -> bool {
        self.whole.get(arc).copied().unwrap_or(false)
            && !self.waits_for_launch
            && (self.tries() == 1 || self.function.is_none())
            && self.reaches.get(arc).is_none_or(Vec::is_empty)
            && !self.cancels_reserved.get(arc).copied().unwrap_or(false)
    }

    /// Whether its firing's failure switches it off, once the net is built.
    pub(crate) fn switches_off_when_failed(&self) -> bool {
        self.switched_off_when_failed.unwrap_or(false)
    }
}

/// What the net keeps of a firing that holds its tokens, reserved or in
/// flight: what lets it be launched, land, fail, or be ended once its
/// [`Launched`](crate::firing::Launched) or
/// [`Completed`](crate::firing::Completed) is found dropped.
/// What a landing checks of one output arc: how many tokens it allows, and
/// the input arc whose tokens it passes on, by index among the
/// transition's input arcs. The same for an entry of an input arc's reach,
/// of what its transition function puts there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OutputRule {
    /// The fewest tokens along it.
    pub(crate) at_least: Amount,
    /// The most, `None` for any number.
    pub(crate) at_most: Option<Amount>,
    /// The input arc whose tokens it passes on.
    pub(crate) passes_on: Option<usize>,
}

impl OutputRule {
    /// The rule of an arc that declares nothing: exactly one new token.
    pub(crate) const ONE: OutputRule = OutputRule {
        at_least: Amount::Number(1),
        at_most: Some(Amount::Number(1)),
        passes_on: None,
    };

    /// Whether an entry of a reach with this rule reserves room in a
    /// carried net's place with a capacity: it declares a most, and not the
    /// most of 0 of an entry that states a removal alone, with which the
    /// transition function puts nothing there.
    pub(crate) fn reserves_room(&self) -> bool {
        matches!(self.at_most, Some(most) if most != Amount::Number(0))
    }
}

/// A number of tokens an [`OutputRule`] allows: a number, or as many as the
/// input arc at this index took in the firing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Amount {
    Number(u32),
    Took(usize),
}

impl Amount {
    /// The number, `took` giving how many tokens an input arc took.
    pub(crate) fn of(self, took: impl Fn(usize) -> u32) -> u32 {
        match self {
            Amount::Number(number) => number,
            Amount::Took(arc) => took(arc),
        }
    }
}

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
    /// When it was reserved, on the net's clock: when it was launched too,
    /// for a transition that does not wait for its launch.
    pub(crate) reserved_at: SystemTime,
    /// For a timed transition, the due instant it was chosen for.
    pub(crate) due_at: Option<SystemTime>,
    /// Whether it is reserved, the net keeping the firing until its launch,
    /// or launched, and when.
    pub(crate) stage: Stage,
    /// The net's own share of each token in `reading`: it keeps the token
    /// in use until the net ends the firing, whenever the transition
    /// function lets go of its own.
    pub(crate) shares: Vec<crate::place::ErasedToken>,
    /// What its transition function has done, against its real-time limit.
    pub(crate) watch: Arc<FunctionWatch>,
    /// Its try's call on a thread, counted in its tree's thread limit while
    /// it is launched: `None` while it is reserved or between tries, and
    /// for an inline or async transition function.
    pub(crate) counted: Option<crate::thread_limit::Counted>,
    /// The priority worked out from its binding when it was reserved, which
    /// holds lower transitions back from its launch to its end.
    pub(crate) priority: f64,
    /// Where its transition function's result waits once it has returned,
    /// and its outcome once it has ended, shared with the
    /// [`Firing`](crate::Firing)s a program holds.
    pub(crate) end: Arc<crate::firing::End>,
    /// The hold it marks the nets it took with, while one lives: what its
    /// end gives the room in those nets back through
    /// ([`Hold::ended`](crate::encapsulated::Hold::ended)).
    pub(crate) hold: Weak<crate::encapsulated::Hold>,
    /// The room it holds in each place with a capacity it may produce into,
    /// beyond the tokens it took from there, by place of this net: given
    /// back as it lands or fails. Empty for a transition with no such
    /// place.
    pub(crate) room: Vec<(PlaceId, u32)>,
    /// Every room it holds, as it is told: [`room`](Flight::room)'s, then
    /// that for its transition function's puts in the nets of the tokens it
    /// took, as its reach declares, which its hold keeps and gives back as
    /// the firing ends.
    pub(crate) room_reserved: Vec<crate::limits::RoomReserved>,
    /// Each arc of every token that took fewer than its filter accepted,
    /// and why.
    pub(crate) left_behind: Vec<crate::limits::LeftBehind>,
    /// What it does at quantitative places, as its first moment had it; `None`
    /// for a transition with no arc on one.
    pub(crate) moves: Option<crate::amount_arcs::Moves>,
    /// For a batch firing, its times, fixed at its first moment; `None` for
    /// a firing of a transition that does not fire in batches.
    pub(crate) times: Option<u64>,
    /// How many tries of its function have been launched: 1 from its
    /// launch, 0 while it is reserved.
    pub(crate) try_number: u32,
    /// The transition function's arguments as each try is handed them, the
    /// tokens and its own firing in their places and each parameter read at
    /// the try's launch: kept for a transition of more than 1 try, empty
    /// otherwise.
    pub(crate) shape: Vec<crate::firing::Arg>,
    /// Counts it on its tree's clock from the asking of its cancel
    /// ([`ask_cancel`](Flight::ask_cancel)) to its end.
    pub(crate) asked: std::sync::OnceLock<crate::clock::CancelAsked>,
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
            .field("reserved_at", &self.reserved_at)
            .field("due_at", &self.due_at)
            .field("launched_at", &self.launched_at())
            .field("watch", &self.watch)
            .field("priority", &self.priority)
            .field("room", &self.room)
            .field("room_reserved", &self.room_reserved)
            .field("left_behind", &self.left_behind)
            .field("times", &self.times)
            .field("try_number", &self.try_number)
            .field("between_tries", &self.is_between_tries())
            .finish()
    }
}

impl Flight {
    /// Every token it took or reads, by place and id.
    pub(crate) fn held(&self) -> impl Iterator<Item = (PlaceId, TokenId)> + '_ {
        self.consumed.iter().chain(&self.reading).copied()
    }

    /// Whether it is reserved, waiting for its launch.
    pub(crate) fn is_reserved(&self) -> bool {
        matches!(self.stage, Stage::Reserved(_))
    }

    /// Whether the executor of its async function let go of its task, and
    /// the task has let go of it: its mark has lapsed with what the task
    /// held, which the task drops once it is marked let go of. A sweep
    /// ends it now, as cancelled or by the limit it had run out of.
    pub(crate) fn let_go(&self) -> bool {
        self.mark.strong_count() == 0 && self.watch.let_go()
    }

    /// Whether it is between tries: a try failed, and the next is to come.
    pub(crate) fn is_between_tries(&self) -> bool {
        matches!(self.stage, Stage::BetweenTries(_))
    }

    /// Whether it runs no function and holds no thread: reserved, or
    /// between tries.
    pub(crate) fn is_waiting(&self) -> bool {
        !matches!(self.stage, Stage::Launched(_))
    }

    /// Whether a cancel lands it, or fails it by a limit, rather than end it:
    /// in flight, its function has returned or is out of a limit, and its
    /// cancel was not asked before (`firing.md` 23).
    pub(crate) fn ends_before_a_cancel(&self) -> bool {
        !self.is_waiting()
            && !self.cancel_asked()
            && (self.end.has_returned() || self.watch.is_late())
    }

    /// Whether its transition function had returned as the landing `began`.
    pub(crate) fn returned_by(&self, began: &crate::clock::LandingBegan) -> bool {
        self.end.returned_by(began, &self.watch)
    }

    /// Which of the three it is.
    pub(crate) fn under_way(&self) -> UnderWay {
        match self.stage {
            Stage::Launched(_) => UnderWay::InFlight,
            Stage::Reserved(_) => UnderWay::Reserved,
            Stage::BetweenTries(_) => UnderWay::BetweenTries,
        }
    }

    /// Asks its cancel, `clock` its tree's: from now it says so wherever it
    /// is listed, its function's writes are refused, and it launches no try
    /// (`firing.md` 23).
    pub(crate) fn ask_cancel(&self, clock: &Arc<crate::clock::SharedClock>) {
        self.watch.ask_cancel();
        self.end.ask_cancel();
        if let Some(counted) = &self.counted {
            counted.ask_cancel();
        }
        self.asked
            .get_or_init(|| crate::clock::CancelAsked::of(clock));
    }

    /// Whether its cancel was asked, the firing not ended yet.
    pub(crate) fn cancel_asked(&self) -> bool {
        self.end.cancel_asked()
    }

    /// Whether a cancel of all under way asked its cancel and has not ended
    /// it: it never launches, a next try included, its result is refused, and
    /// where its net was held by its token then, the first call that lands
    /// once the token is let go ends it as cancelled (`firing.md` 23).
    pub(crate) fn is_left(&self) -> bool {
        self.cancel_asked()
    }

    /// When it was launched, its first try, or `None` while it is
    /// reserved.
    pub(crate) fn launched_at(&self) -> Option<SystemTime> {
        match &self.stage {
            Stage::Reserved(_) => None,
            Stage::Launched(at) => Some(*at),
            Stage::BetweenTries(between) => Some(between.launched_at),
        }
    }

    /// The net-time deadline it is to reach, `None` where it has none, and
    /// once its cancel was asked: it then ends as cancelled, never by its
    /// deadline, which is due nowhere (`firing.md` 23, `time.md` 17).
    pub(crate) fn deadline_due(&self) -> Option<SystemTime> {
        self.watch.deadline_at().filter(|_| !self.cancel_asked())
    }

    /// When its next try is due, while it is between tries.
    pub(crate) fn next_try_at(&self) -> Option<SystemTime> {
        match &self.stage {
            Stage::BetweenTries(between) => Some(between.next_try_at),
            _ => None,
        }
    }
}

/// Where a firing the net keeps stands: reserved, launched, or between
/// tries.
pub(crate) enum Stage {
    /// Reserved: its tokens taken, its transition function not started, and
    /// no thread taken. The net keeps the firing, with no seat, until its
    /// launch ([`Net::launch`](crate::Net::launch)) or its cancelling.
    Reserved(Box<crate::firing::Launched>),
    /// Launched at this time, on the net's clock, its first try: its
    /// transition function handed to its thread, or run here.
    Launched(SystemTime),
    /// Between tries: a try failed and another is to come. The net keeps
    /// the firing as it keeps a reservation, its tokens and its room held,
    /// with no seat, until its next try is launched, it is cancelled, or
    /// its deadline passes.
    BetweenTries(Box<BetweenTries>),
}

/// What a firing under way is, as a refusal and what a net waits for say it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UnderWay {
    /// Launched, its try not ended.
    InFlight,
    /// Waiting for its launch.
    Reserved,
    /// A try failed, and the next is to come.
    BetweenTries,
}

impl UnderWay {
    /// As the fields `reserved` and `between_tries` of an error tell it, a
    /// firing between tries whether or not the first says that it waits.
    pub(crate) fn of(reserved: bool, between_tries: bool) -> UnderWay {
        match (reserved, between_tries) {
            (_, true) => UnderWay::BetweenTries,
            (true, false) => UnderWay::Reserved,
            (false, false) => UnderWay::InFlight,
        }
    }

    /// What it is, in words: `is reserved`, say.
    pub(crate) fn stage(self) -> &'static str {
        match self {
            UnderWay::InFlight => "in flight",
            UnderWay::Reserved => "reserved",
            UnderWay::BetweenTries => "between tries",
        }
    }

    /// Until when it holds what it took (`firing.md` 9, 26): no request
    /// launches one between tries, and a try that fails may be its last.
    pub(crate) fn until(self) -> &'static str {
        match self {
            UnderWay::InFlight => "until it lands",
            UnderWay::Reserved => "until it lands or is cancelled",
            UnderWay::BetweenTries => "until it lands, fails for good or is cancelled",
        }
    }
}

/// What the net keeps of a firing between tries.
pub(crate) struct BetweenTries {
    /// The firing as its next try takes it up: its tokens, its hold on the
    /// nets it took, its transition function and its arguments' shape, with
    /// no seat.
    pub(crate) launched: crate::firing::Launched,
    /// When its first try was launched, on the net's clock.
    pub(crate) launched_at: SystemTime,
    /// The real time that the source of its [watch](crate::firing::FunctionWatch)
    /// had passed as its last try was launched.
    pub(crate) began: Option<std::time::Duration>,
    /// When its last try was found failed: the start its wait counts from.
    pub(crate) failed_at: SystemTime,
    /// When its next try is due, worked out again from the same start for
    /// a changed parameter.
    pub(crate) next_try_at: SystemTime,
    /// Why its wait failed, worked out again for a changed parameter: the
    /// firing fails at the net's next look, as one past its deadline does.
    pub(crate) wait_failed: Option<crate::error::WaitFailed>,
    /// The value its launch handed its transition function, which each try
    /// is handed.
    pub(crate) launch_value: crate::control::Value,
    /// Its last try, which failed, as its [`TryFailed`](crate::Event::TryFailed)
    /// told it: what a deadline, a cancel or a copy of a parameter that ends
    /// the firing here tells after itself.
    pub(crate) tried: crate::error::LaterFailure,
}

/// A function the engine abandoned that had not returned when the net last
/// looked: what [`Net::abandoned`](crate::Net::abandoned) lists and what
/// keeps the net from launching.
#[derive(Debug)]
pub(crate) struct AbandonedFunction {
    /// The firing it ran for, and its transition, in the net `net`.
    pub(crate) firing: FiringId,
    pub(crate) transition: TransitionId,
    /// The net whose firing it was: this one, or a net it replaced.
    pub(crate) net: NetId,
    /// Whether its transition resolves to `switched_off_when_failed`: a
    /// run waits for its return rather than end.
    pub(crate) waited_for: bool,
    /// Its transition's name in that net.
    pub(crate) name: String,
    /// How its firing failed: timed out or cancelled.
    pub(crate) kind: FailureKind,
    /// When its firing was launched.
    pub(crate) launched_at: SystemTime,
    /// Its watch, which says when it returns.
    pub(crate) watch: Arc<FunctionWatch>,
    /// Its call on a thread, counted in its tree's thread limit until its
    /// return is told: `None` for an async function, which takes no
    /// thread.
    pub(crate) counted: Option<crate::thread_limit::Counted>,
    /// The tokens of this net its firing held, read, or taken and put
    /// back, and the net's own share of each: what keeps them in use until
    /// the net finds the function returned.
    pub(crate) held: Vec<(PlaceId, TokenId)>,
    pub(crate) shares: Vec<crate::place::ErasedToken>,
}

/// A failed firing whose function does not run on, but whose transition
/// function's thread had not let go of it when it failed: a function not
/// yet started, or one whose return was on its way. That thread's shares of
/// the tokens the firing held are out of the net's sight, so the net keeps
/// its own until it finds the thread done with the firing, and the tokens
/// come free at a call on the net, never as that thread lets go.
#[derive(Debug)]
pub(crate) struct Unreleased {
    /// The firing, in this net, and its transition.
    pub(crate) firing: FiringId,
    pub(crate) transition: TransitionId,
    /// Its watch, which says when the thread is done with it.
    pub(crate) watch: Arc<FunctionWatch>,
    /// The tokens of this net its firing held, read, or taken and put
    /// back, and the net's own share of each.
    pub(crate) held: Vec<(PlaceId, TokenId)>,
    pub(crate) shares: Vec<crate::place::ErasedToken>,
}

/// The loans an async function was handed that are still out once the net
/// is done with its try: held by a future its task has not let go of, or
/// moved out of it. The tokens they are of stay in use until the last is
/// dropped, and come free at a call on the net.
pub(crate) struct Loaned {
    /// The firing whose try it was, and its transition.
    pub(crate) firing: FiringId,
    pub(crate) transition: TransitionId,
    /// The try's watch, which counts its loans out.
    pub(crate) watch: Arc<FunctionWatch>,
    /// The tokens of this net the try took or read, and the net's own share
    /// of each still in it, kept until its loans are all back.
    pub(crate) held: Vec<(PlaceId, TokenId)>,
    pub(crate) shares: Vec<crate::place::ErasedToken>,
}

/// How a transition's function runs ([`TransitionInfo::runs`]), as a
/// topology on the wire says it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "lowercase"))]
pub enum Runs {
    /// On a thread of its own, counted against the thread limit.
    Thread,
    /// On the thread of the call that launches it
    /// ([`TransitionBuilder::inline`]).
    Inline,
    /// As a task of the program's executor, taking no thread
    /// ([`NetBuilder::transition_async`](crate::NetBuilder::transition_async)).
    Async,
    /// Not at all: the transition has no transition function
    /// ([`NetBuilder::transition_no_function`](crate::NetBuilder::transition_no_function)).
    None,
}

/// A function the engine abandoned that has not returned, as
/// [`Net::abandoned`](crate::Net::abandoned) lists it: the firing it ran
/// for, which failed out of time or cancelled, its transition, the net
/// whose firing it was, why it was abandoned and since when. Until it
/// returns, or its thread lets go of it uncalled, the net and every net
/// inside it launch nothing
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
    /// ran out of its real-time limit, [`FailureKind::DeadlinePassed`] for
    /// one past its net-time deadline, [`FailureKind::Cancelled`] for one
    /// cancelled or dropped.
    pub kind: FailureKind,
    /// When its firing was launched, on the net's clock.
    pub launched_at: SystemTime,
}

/// The mark a firing in flight holds, as its
/// [`Launched`](crate::firing::Launched) and then its
/// [`Completed`](crate::firing::Completed), and the net a [`Weak`] to
/// ([`Flight::mark`]): the pattern of the hold on a token's nets (DESIGN
/// §6.9). It carries nothing; that it is gone is the message.
#[derive(Debug)]
pub(crate) struct FlightMark;

/// A transition's firings in four counts, one for each moment of a
/// firing, or a net's, the sums over its own transitions (DESIGN §4.1):
/// [`Net::counts`](crate::Net::counts),
/// [`Net::transition_counts`](crate::Net::transition_counts) and
/// [`TransitionInfo::counts`].
///
/// `reserved` moves when a firing's tokens are taken, `launched` when its
/// transition function may start, `landed` when its outputs are placed, and
/// `failed` when it fails, of whatever [kind](crate::FailureKind), a
/// reservation cancelled included. For a transition that does not [wait for
/// its launch](crate::TransitionBuilder::waits_for_launch) the first two
/// move together. Every firing is reserved once and ends once, so what has
/// not ended, still reserved or in flight, is what is left,
/// [`unended`](Counts::unended), worked out and never kept. A firing in a
/// net inside the net is counted by that net alone.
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
/// assert_eq!(net.counts(), Counts { reserved: 2, launched: 2, landed: 1, failed: 0 });
/// assert_eq!(net.counts().unended(), 1);
/// net.wait(&[firing])?;
/// assert_eq!(net.transition_counts(double), Counts { reserved: 2, launched: 2, landed: 2, failed: 0 });
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Counts {
    /// Firings reserved: their tokens taken.
    pub reserved: u64,
    /// Firings launched: their transition functions free to start.
    pub launched: u64,
    /// Firings landed: their outputs placed.
    pub landed: u64,
    /// Firings failed: their tokens put back.
    pub failed: u64,
}

impl Counts {
    /// The firings reserved and neither landed nor failed, those still
    /// reserved and those in flight together:
    /// `reserved - landed - failed`, zero should the three not add up.
    pub fn unended(&self) -> u64 {
        self.reserved
            .saturating_sub(self.landed.saturating_add(self.failed))
    }

    /// These counts and `other`'s together.
    pub(crate) fn plus(self, other: Counts) -> Counts {
        Counts {
            reserved: self.reserved + other.reserved,
            launched: self.launched + other.launched,
            landed: self.landed + other.landed,
            failed: self.failed + other.failed,
        }
    }
}

/// What a transition that fires in batches declares
/// ([`TransitionBuilder::batch`]): each of its firings does the transition
/// several times as one firing, as many times as its tokens, filters,
/// guard and places' limits allow, from `at_least` up to `at_most`. Each
/// time is one of them, and how many there are is the firing's `times`.
///
/// ```
/// use petritype::{Batch, Lent, NetBuilder, TakeArc};
///
/// let mut b = NetBuilder::new();
/// let lumps = b.place::<u32>("Lumps");
/// let pots = b.place::<u32>("Pots");
/// b.seed(lumps, [1, 2, 3, 4, 5]);
/// b.transition(
///     "Throw",
///     (TakeArc::new(lumps).list_of(2).named("lumps"),),
///     (pots.named("pot"),),
///     |lumps: Vec<Lent<u32>>| (lumps.chunks(2).map(|pair| *pair[0] + *pair[1]).collect::<Vec<_>>(),),
/// )
/// .batch_at_least(2);
/// let net = b.build()?;
/// let (_, throw) = net.transitions().next().unwrap();
/// assert_eq!(throw.batch, Some(Batch { at_least: 2, at_most: None }));
/// # Ok::<(), petritype::BuildError>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Batch {
    /// The fewest times a firing does the transition: 1 unless declared.
    /// Where fewer fit, the transition is not enabled.
    pub at_least: u64,
    /// The most times a firing does the transition, `None` for any number.
    pub at_most: Option<u64>,
}

impl Batch {
    /// `batch` alone: from 1 time to any number.
    pub const ANY: Batch = Batch {
        at_least: 1,
        at_most: None,
    };

    /// The most times a firing may be, 2^63 - 1: the largest whole number a
    /// place may hold, so that the other libraries count no further either.
    pub(crate) const LARGEST: u64 = i64::MAX.unsigned_abs();

    /// The most times as a number: for any the most a firing may be.
    pub(crate) fn most(self) -> u64 {
        self.at_most.unwrap_or(Batch::LARGEST)
    }
}

impl fmt::Display for Batch {
    /// As a transition's box draws it: `batch` for 1 to any, else
    /// `batch 5..any`, `batch 1..10` or `batch 5..10`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.at_least, self.at_most) {
            (1, None) => f.write_str("batch"),
            (least, None) => write!(f, "batch {least}..any"),
            (least, Some(most)) => write!(f, "batch {least}..{most}"),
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
    /// [inhibitor arcs](TransitionBuilder::inhibitor) after the transition
    /// function's inputs. A place stands here once for each arc on it,
    /// since input arcs of one transition may share a place, each with
    /// tokens of its own; an inhibitor arc among them only counts what is
    /// there.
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
    /// [`inputs`](TransitionInfo::inputs): the places of its tokens' nets
    /// the arc says its transition function changes, each with what the
    /// function puts there, as declared with
    /// [`reaching`](crate::TakeArc::reaching), empty for an arc that names
    /// none.
    pub reaches: &'a [Vec<crate::reach::Reach>],
    /// One entry per input arc, in the order of
    /// [`inputs`](TransitionInfo::inputs): whether it cancels the firings
    /// reserved in the nets of the tokens it takes, as declared with
    /// [`cancels_reserved`](crate::TakeArc::cancels_reserved).
    pub cancels_reserved: &'a [bool],
    /// One entry per input arc, in the order of
    /// [`inputs`](TransitionInfo::inputs): the least one firing moves through
    /// an arc of every token, as declared, a number or a net parameter by its
    /// name, `None` for every other arc. The arc's
    /// [`Count::All`](crate::Count::All) has the number it comes to now.
    pub at_least: &'a [Option<BindingBound>],
    /// Beside it, the most, `None` for an arc that declares none
    /// ([`ResetArc::at_most`](crate::ResetArc::at_most)).
    pub at_most: &'a [Option<BindingBound>],
    /// One entry per input arc, in the order of
    /// [`inputs`](TransitionInfo::inputs): whether the transition's
    /// [binding function](TransitionInfo::binding_function) decides it,
    /// choosing its tokens. A designer's decides each input arc that takes,
    /// of a number or of all, that it asks for as
    /// [`Candidates`](crate::Candidates); a standard one each arc of all it
    /// names, or every one of the transition's where it names none. All
    /// false for a transition without one.
    pub chosen_by_binding_function: &'a [bool],
    /// The types of the [parameters](crate::Param) this transition asks
    /// for, by type name, in declaration order.
    ///
    /// Type names and names, nothing else: a parameter has no `Debug` bound,
    /// and a reader is told what a transition *needs*, never what it was
    /// given. A renderer badges the transition with these; the values live
    /// on the net and are read with [`Net::param`](crate::Net::param).
    pub params: &'a [&'static str],
    /// The names of those parameters, in the same order as
    /// [`params`](TransitionInfo::params).
    pub param_names: &'a [String],
    /// Output places, one per output arc, in declaration order: a place
    /// stands here once for each arc into it.
    pub outputs: &'a [PlaceId],
    /// One entry per output arc, in the order of
    /// [`outputs`](TransitionInfo::outputs): the arc's name, unique among
    /// the transition's outputs.
    pub output_names: &'a [String],
    /// One entry per output arc, in the order of
    /// [`outputs`](TransitionInfo::outputs): how many tokens one firing
    /// produces along it, [`OutputCount::ONE`] for an arc that declares
    /// nothing.
    pub output_counts: &'a [OutputCount],
    /// One entry per output arc, in the order of
    /// [`outputs`](TransitionInfo::outputs): the input arc whose tokens it
    /// passes on, as declared with
    /// [`passing_on`](crate::OutputArc::passing_on), `None` for an arc of
    /// new tokens.
    pub passes_on: &'a [Option<String>],
    /// The on/off switch, as
    /// [`Net::switch_on`](crate::Net::switch_on) and
    /// [`Net::switch_off`](crate::Net::switch_off) leave it.
    ///
    /// This is *not* whether the transition can fire now: a switched-on
    /// transition whose input places are empty, or whose guard says no, is
    /// still `switched_on`. What can fire is
    /// [`Net::enabled`](crate::Net::enabled).
    pub switched_on: bool,
    /// Whether a firing of this transition is in flight right now: one was
    /// launched and has not landed or failed yet.
    ///
    /// A transition with as many firings reserved, in flight or between
    /// tries as its [`auto_concurrency`](TransitionInfo::auto_concurrency) is not
    /// enabled, whatever its places hold. A diagram usually draws it
    /// differently: this is the transition that is *working*. A firing
    /// whose transition function has returned is in flight here until a
    /// call lands it.
    pub in_flight: bool,
    /// Whether a firing of this transition is reserved right now, waiting
    /// for its launch ([`TransitionBuilder::waits_for_launch`]). A diagram
    /// draws one with a reservation and nothing in flight apart: it waits
    /// for someone, and is not working.
    pub reserved: bool,
    /// The most of its firings that may be reserved, in flight or between
    /// tries at once, 1 unless [`TransitionBuilder::auto_concurrency`] said
    /// more.
    pub auto_concurrency: u32,
    /// For a transition that fires in batches
    /// ([`TransitionBuilder::batch`]), the fewest and the most times each
    /// of its firings does it; `None` for any other.
    pub batch: Option<Batch>,
    /// How many calls of its transition function count as one thread
    /// against the thread limit, each running on a thread of its own, 1
    /// unless [`TransitionBuilder::per_thread`] said more.
    pub per_thread: u32,
    /// Its firings launched, landed and failed:
    /// [`Net::transition_counts`](crate::Net::transition_counts).
    pub counts: Counts,
    /// The name of the group the transition is in, as
    /// [`TransitionBuilder::group`] put it there, or `None` for a
    /// transition in no group. Only drawings read it: being in
    /// a group changes nothing about how the transition fires.
    pub group: Option<&'a str>,
    /// The transition's guard, as [`TransitionBuilder::guard`] gave it, or
    /// `None` for none.
    pub guard: Option<&'a GuardInfo>,
    /// The transition's [binding function](crate::binding_function), as
    /// [`TransitionBuilder::binding_function`] gave it, or `None` for none:
    /// what it is is its [`info`](crate::BindingFunction::info), and the
    /// arcs it decides
    /// [`chosen_by_binding_function`](TransitionInfo::chosen_by_binding_function).
    pub binding_function: Option<&'a crate::binding_function::BindingFunction>,
    /// The name of the [placement function](crate::PlacementFunction)
    /// composed after its transition function, or `None` for a transition
    /// function without one.
    pub placement_function: Option<&'a str>,
    /// Its priority, as [`TransitionBuilder::priority`] gave it: the
    /// number 0 for one that declared none.
    pub priority: &'a PriorityInfo,
    /// How its function runs: on a thread of its own, inline on the thread
    /// of the call that launches it ([`TransitionBuilder::inline`]), or as
    /// a task of the program's executor, async
    /// ([`NetBuilder::transition_async`](crate::NetBuilder::transition_async)),
    /// or not at all, where the transition has none.
    pub runs: Runs,
    /// Whether its firings wait to be launched once reserved
    /// ([`TransitionBuilder::waits_for_launch`]).
    pub waits_for_launch: bool,
    /// The real time one of its firings may take, from its launch until its
    /// transition function returns: its own, else its net's default, else
    /// [`DEFAULT_REAL_TIME_LIMIT`](crate::DEFAULT_REAL_TIME_LIMIT)
    /// ([`TransitionBuilder::real_time_limit`]); [`Duration::MAX`] for a
    /// transition with no transition function, which has nothing to limit.
    pub real_time_limit: Duration,
    /// What one of its functions reads that the net does not hold, if it
    /// declared that ([`TransitionBuilder::reads_external_state`]).
    pub reads_external_state: Option<&'a ExternalState>,
    /// Its [timing](crate::timing), for a timed transition: when it is due,
    /// from the instant it became enabled. `None` for an untimed one.
    pub timing: Option<&'a crate::timing::Timing>,
    /// Its net-time deadline, if it declares one: by when each of its
    /// firings must have landed, from its launch
    /// ([`TransitionBuilder::net_time_deadline`]).
    pub net_time_deadline: Option<&'a crate::timing::Timing>,
    /// How many times one of its firings' function may be started: its
    /// own, else its net's, else 1 ([`TransitionBuilder::tries`]).
    pub tries: u32,
    /// The wait between two tries of one of its firings, for a transition
    /// of more than 1 try: its own, else its net's, else
    /// [doubling](crate::Timing::doubling) from 1 second
    /// ([`TransitionBuilder::wait_between_tries`]). `None` for 1 try.
    pub wait_between_tries: Option<&'a crate::timing::Timing>,
    /// Whether the failure of one of its firings, a cancel excepted,
    /// switches it off: its own, else its net's, else false
    /// ([`TransitionBuilder::switched_off_when_failed`]).
    pub switched_off_when_failed: bool,
}

/// What a transition declares when its guard, a filter, its priority or its
/// binding function reads something the net does not hold, a clock for one
/// ([`TransitionBuilder::reads_external_state`]): the net then asks it again
/// in each piece of work, a choice, a step, a round of a run or a reading,
/// rather than keep its answer, and once only within one (the crate docs
/// say what a net keeps).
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
/// `placement_function` is deliberately *not* one of these options: by the
/// time this handle exists the transition function's return type has been
/// erased, and a placement function is handed exactly what the transition
/// function returns. It is a method on the transition function instead:
/// [`PlacementFunction::placement_function`](crate::PlacementFunction::placement_function),
/// applied before `transition()` is called.
///
/// `F` tells whether the transition has a transition function, and is left out
/// where one is written, `TransitionBuilder<'_>`: a transition declared with
/// [none](crate::NetBuilder::transition_no_function) has only the options that
/// say what it moves, when it is enabled and which fires first.
pub struct TransitionBuilder<'a, F = WithFunction> {
    /// The builder to write the options into.
    pub(crate) builder: &'a mut crate::NetBuilder,
    pub(crate) id: TransitionId,
    pub(crate) function: std::marker::PhantomData<fn() -> F>,
}

/// Of a [`TransitionBuilder`]: its transition has a transition function.
/// Hidden: its name is not settled.
#[doc(hidden)]
#[derive(Debug)]
pub enum WithFunction {}

/// Of a [`TransitionBuilder`]: its transition has no transition function.
/// Hidden: its name is not settled.
#[doc(hidden)]
#[derive(Debug)]
pub enum NoFunction {}

impl TransitionBuilder<'_, NoFunction> {
    /// Gives a transition with no transition function an input arc of tokens:
    /// one that takes them, reads them or surveys them, named last, as in the
    /// tuple of a transition with a function. Its input arcs stand in the order
    /// of the calls.
    ///
    /// ```
    /// use petritype::{NetBuilder, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let orders = b.place::<u32>("Orders");
    /// b.seed(orders, [7]);
    /// let keg = b.quantitative_place::<f64>("Keg");
    /// b.seed_amount(keg, 5.0);
    /// let serve = b
    ///     .transition_no_function("Serve")
    ///     .input_arc(TakeArc::new(orders).named("order"))
    ///     .amount_arc(keg.take(0.5).named("beer"))
    ///     .id();
    /// let mut net = b.build()?;
    /// net.fire(serve)?;
    /// assert_eq!((net.count(orders.id()), net.level(keg).amount), (0, 4.5));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// What a function alone is handed, a [`Param`](crate::Param), an
    /// [`Amount`](crate::Amount) or its own firing, does not compile here.
    /// Hidden: its name is not settled.
    ///
    /// # Panics
    ///
    /// If the arc's place came from another net, as for every arc.
    #[doc(hidden)]
    pub fn input_arc<A>(&mut self, arc: crate::NamedArc<A>) -> &mut Self
    where
        crate::NamedArc<A>: crate::InputArc,
    {
        let mut described = Vec::with_capacity(1);
        crate::sealed::ArcSealed::describe(&arc, &mut described);
        for spec in described {
            self.builder.record_input(self.id, spec, "input_arc");
        }
        self
    }
}

impl<F> TransitionBuilder<'_, F> {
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
    /// An inhibitor arc hands the transition function nothing, so it is
    /// added here rather than among the inputs the transition function is
    /// handed, and stands after them among the transition's input arcs, in
    /// the order of the calls. Each call adds one arc; its name, written
    /// last, is unique among the transition's inputs like any input's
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
    ///     .transition("Ship", (TakeArc::new(orders).named("order"),), (shipped.named("shipped").passing_on("order"),), |n: Lent<u32>| (n.pass_on(),))
    ///     .inhibitor(InhibitorArc::new(alarms).named("no_alarm"))
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// assert!(net.transition_status(ship).unwrap().enabled);
    /// net.put(alarms, "fire".to_owned());
    /// assert!(!net.transition_status(ship).unwrap().enabled, "an alarm holds it back");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Panics
    ///
    /// If the arc's place came from another net, as for every arc.
    pub fn inhibitor<T>(&mut self, arc: crate::NamedArc<crate::InhibitorArc<T>>) -> &mut Self {
        let mut spec = arc.arc().spec();
        if let crate::arc::InputSpec::Arc { name, .. } = &mut spec {
            arc.name().clone_into(name);
        }
        self.builder.record_input(self.id, spec, "inhibitor");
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

    /// Gives the transition its binding function, which says what a firing
    /// takes before it starts: a designer's decides each input arc that
    /// takes it is handed as [`Candidates`](crate::Candidates), a standard
    /// one the arcs of all it names, and the engine picks the tokens of
    /// every other arc. See the [module](crate::binding_function) for what
    /// it is handed and answers. A second call replaces the first.
    ///
    /// # Errors
    ///
    /// [`BuildError::BindingFunctionRefused`](crate::BuildError::BindingFunctionRefused)
    /// from [`build`](crate::NetBuilder::build) for a binding function
    /// that cannot be asked as it asks of the transition's arcs and the
    /// net's parameters, or whose `gives` is not the arcs it decides; and
    /// for a standard one that names what is no input arc of all, or whose
    /// bounds cannot be.
    pub fn binding_function(
        &mut self,
        binding_function: impl Into<crate::binding_function::BindingFunction>,
    ) -> &mut Self {
        self.builder.transition_slot(self.id).binding_function =
            Some(Box::new(binding_function.into()));
        self
    }

    /// Gives the transition its [priority](crate::priority): a finite
    /// number, `.priority(5.0)`, or a designer's function,
    /// [`Priority::function`]. One that declares none has the number 0.
    ///
    /// A priority holds lower transitions back: a transition is
    /// [firable](crate::TransitionStatus::firable) only while no transition of higher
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
    /// let slow = b.transition("Slow", (TakeArc::new(inbox).named("inbox"),), (out.named("out").passing_on("inbox"),), |n: Lent<u32>| (n.pass_on(),)).id();
    /// let fast = b
    ///     .transition("Fast", (TakeArc::new(inbox).named("inbox"),), (out.named("out").passing_on("inbox"),), |n: Lent<u32>| (n.pass_on(),))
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
    /// b.transition("Walk", (TakeArc::new(trail).named("trail"),), (walked.named("walked").passing_on("trail"),), |leg: Lent<u32>| (leg.pass_on(),))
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

    /// Declares that its firings wait to be launched: when it is chosen, by
    /// a [`fire`](crate::Net::fire), a [`step`](crate::Net::step), a run, a
    /// fire control or a deep step, its firing is reserved, its tokens held
    /// as a launch holds them, and its transition function does not start
    /// until the firing is launched, by
    /// [`Net::launch`](crate::Net::launch), a [launch
    /// control](crate::control::Control::launch) or a request on the wire,
    /// which may hand it a value
    /// ([`FiringInfo::launch_value`](crate::FiringInfo::launch_value)).
    ///
    /// A reserved firing counts against the transition's auto-concurrency,
    /// takes no thread and has no real-time limit. It holds no lower
    /// priority back until its launch, and no wait waits on it: a net with
    /// only reservations is at rest. A token that carries such a net, at
    /// any depth, is moved and not consumed: an arc that takes passes it
    /// over ([`NetError::CarrierBusy`](crate::NetError::CarrierBusy)) unless
    /// every token the arc takes is passed on, with no number declared, or
    /// the arc [cancels what is reserved](crate::TakeArc::cancels_reserved). A
    /// reset or a load cancels it, its tokens back. The drawing shows the
    /// declaration.
    ///
    /// ```
    /// use petritype::control::Value;
    /// use petritype::{AskFiring, FiringInfo, Launch, Lent, NetBuilder, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<u32>("Inbox");
    /// let out = b.place::<u32>("Out");
    /// b.seed(inbox, [21]);
    /// let approve = b
    ///     .transition(
    ///         "Approve",
    ///         (TakeArc::new(inbox).named("inbox"), AskFiring),
    ///         (out.named("out"),),
    ///         |n: Lent<u32>, firing: FiringInfo| {
    ///             let times = match firing.launch_value() {
    ///                 Value::Number(times) => *times as u32,
    ///                 _ => 1,
    ///             };
    ///             (*n * times,)
    ///         },
    ///     )
    ///     .waits_for_launch()
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// let reserved = net.fire(approve)?.expect("named: reserved, or refused");
    /// assert!(reserved.is_reserved());
    /// assert_eq!(net.count(inbox.id()), 0, "its token is held from the reservation");
    /// assert!(net.in_flight().is_empty(), "and nothing is in flight");
    ///
    /// let firing = net.launch_with(approve, Value::Number(2.0), Launch::WAIT)?;
    /// assert!(firing.outcome().is_some_and(|outcome| outcome.landed()));
    /// assert_eq!(net.token(out.id(), net.tokens(out.id()).next().unwrap().0), Some(&42u32));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn waits_for_launch(&mut self) -> &mut Self {
        self.builder.transition_slot(self.id).waits_for_launch = true;
        self
    }

    /// Declares that its guard, a filter of one of its arcs, its priority or
    /// its binding function reads something the net does not hold ([`ExternalState`]): the net
    /// asks it again in each piece of work, a choice, a step, a round of a
    /// run or a reading, rather than keep its answer, and the drawing shows
    /// it. A second call replaces the first.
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

    /// Gives this transition a [timing](crate::timing): from the instant it
    /// becomes enabled, its start, the timing works out the instant it is
    /// due, and it is firable only once the net's clock reads that instant.
    /// The engine notes, as each change of the net is whole, whether it is
    /// enabled: its start stays while it is, is set again each time it is
    /// chosen to fire, and goes when it stops being enabled. A second call
    /// replaces the first.
    ///
    /// ```
    /// use std::time::{Duration, SystemTime};
    /// use petritype::{Clock, NetBuilder, Timing};
    ///
    /// let nine = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    /// let mut b = NetBuilder::new();
    /// b.clock(Clock::simulated(nine));
    /// let ping = b
    ///     .transition("Ping", (), (), || ())
    ///     .timing(Timing::every(Duration::from_secs(10)))
    ///     .id();
    /// let net = b.build()?;
    /// assert_eq!(net.transition_status(ping).unwrap().due, Some(nine + Duration::from_secs(10)));
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`BuildError::TimingRefused`](crate::BuildError::TimingRefused) from
    /// [`build`](crate::NetBuilder::build) for an argument it cannot have,
    /// a parameter the net lacks or has at another type, and a designer's
    /// function that asks for what the net's parameters cannot hand it.
    pub fn timing(&mut self, timing: impl Into<crate::timing::Timing>) -> &mut Self {
        self.builder.transition_slot(self.id).timing = Some(timing.into());
        self
    }

    /// Lets up to `firings` firings of this transition be reserved, in
    /// flight or between tries at once: its auto-concurrency, 1 unless this
    /// says more. A transition with that many is not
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
    ///     .transition("Cook", (TakeArc::new(orders).named("order"),), (plates.named("plate").passing_on("order"),), |n: Lent<u32>| (n.pass_on(),))
    ///     .auto_concurrency(2)
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// assert_eq!(net.transition_status(cook).unwrap().enabling_degree, 2, "three orders, two cooks");
    /// // One step launches both, given threads for both functions.
    /// let cooking = net.step_with(Launch { threads: NonZeroUsize::new(2), wait: false })?;
    /// assert_eq!(cooking.len(), 2);
    /// assert!(!net.transition_status(cook).unwrap().enabled, "both cooks are busy");
    /// net.wait(&cooking)?;
    /// assert_eq!(net.transition_status(cook).unwrap().enabling_degree, 1, "one order left");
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

    /// Declares that this transition fires in batches: each of its firings
    /// does it as many times as fit, one firing all the same, with one id,
    /// one call of its function, one landing or failure and one count
    /// against its auto-concurrency. How many is the firing's `times`: the
    /// search for a binding made again and again, each time with what the
    /// times before it take set aside and the room they need reserved,
    /// until it finds none or reaches the most
    /// ([`batch_at_most`](TransitionBuilder::batch_at_most)). Where fewer
    /// than the least fit ([`batch_at_least`](TransitionBuilder::batch_at_least)),
    /// the transition is not enabled. `times` is reckoned at the firing's
    /// first moment, its reservation or else its launch, and fixed from
    /// then; a try after a failed one does the same times with the same
    /// tokens.
    ///
    /// An arc that takes declares a list, a list of 1 included, and hands
    /// the function its tokens for every time, the first time's first;
    /// a read arc reads once, the first time's tokens, for every time; an
    /// inhibitor arc is judged once. An output arc's number is for one
    /// time, and the function gives a `Vec` along every output arc, its
    /// tokens for every time. Alone, it declares 1 time at least and any
    /// number at most; either bound alone declares it too.
    ///
    /// An [arc of a fixed amount](TransitionBuilder::amount_arc) declares it for
    /// one time, and the firing takes or puts that much multiplied by its
    /// `times`, once. How many times the amounts fit is worked out from the
    /// places' limits, and costs the same however many. A read of an amount and
    /// an inhibitor arc act once, and a survey hands what every time leaves:
    ///
    /// ```
    /// use petritype::NetBuilder;
    ///
    /// let mut b = NetBuilder::new();
    /// let syrup = b.quantitative_place::<i64>("Syrup");
    /// let crates = b.quantitative_place::<i64>("Crates");
    /// b.seed_amount(syrup, 20);
    /// b.capacity(crates, 5);
    /// let bottle = b
    ///     .transition_no_function("Bottle")
    ///     .amount_arc(syrup.take(3).named("syrup"))
    ///     .amount_arc(crates.put(2).named("crate"))
    ///     .batch()
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// net.fire(bottle)?;
    /// assert_eq!((net.level(syrup).amount, net.level(crates).amount), (14, 4), "2 times");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// Of tokens:
    ///
    /// ```
    /// use petritype::{Event, Launch, Lent, NetBuilder, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let lumps = b.place::<String>("Lumps");
    /// let pots = b.place::<String>("Pots");
    /// b.seed(lumps, ["a", "b", "c", "d", "e"].map(String::from));
    /// let throw = b
    ///     .transition(
    ///         "Throw",
    ///         (TakeArc::new(lumps).list_of(2).named("lumps"),),
    ///         (pots.named("pot"),),
    ///         |lumps: Vec<Lent<String>>| {
    ///             let pots: Vec<String> =
    ///                 lumps.chunks(2).map(|pair| format!("{}{}", *pair[0], *pair[1])).collect();
    ///             (pots,)
    ///         },
    ///     )
    ///     .batch()
    ///     .id();
    /// let mut net = b.build()?;
    /// net.record_events(true);
    /// net.fire_with(throw, Launch::WAIT)?;
    /// let times = net.drain_events().find_map(|event| match event {
    ///     Event::Launched { times, .. } => times,
    ///     _ => None,
    /// });
    /// assert_eq!(times, Some(2), "five lumps make two pairs");
    /// assert_eq!(net.count(pots.id()), 2);
    /// assert_eq!(net.count(lumps.id()), 1);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// From [`build`](crate::NetBuilder::build):
    /// [`BuildError::InvalidBatch`](crate::BuildError::InvalidBatch) for a
    /// bound of 0 or a least above the most;
    /// [`BuildError::BatchRefused`](crate::BuildError::BatchRefused) for an
    /// arc that takes all, a reach, an arc that takes one token and
    /// declares no list, or no arc that takes a number of tokens or an amount;
    /// a refusal of its arcs of amounts for an amount an arc names or leaves to
    /// the transition function, and for a guard that names an arc of an amount;
    /// [`BuildError::OutputDoesNotFit`](crate::BuildError::OutputDoesNotFit)
    /// for one token or an `Option` along an output arc; and the refusals of
    /// a place's limits, every number multiplied by the least.
    pub fn batch(&mut self) -> &mut Self {
        let slot = self.builder.transition_slot(self.id);
        slot.batch = Some(slot.batch.unwrap_or(Batch::ANY));
        self
    }

    /// Declares the fewest times each batch firing of this transition does
    /// it, a whole number from 1 to 2^63 - 1, which declares
    /// [batch firing](TransitionBuilder::batch) too: where fewer fit, the
    /// transition is not enabled, its delay does not run and it holds back
    /// nothing of lower priority. A second call replaces the first.
    ///
    /// # Errors
    ///
    /// [`BuildError::InvalidBatch`](crate::BuildError::InvalidBatch) from
    /// [`build`](crate::NetBuilder::build) for 0, one above 2^63 - 1, or a least
    /// above the most.
    pub fn batch_at_least(&mut self, times: u64) -> &mut Self {
        let slot = self.builder.transition_slot(self.id);
        slot.batch = Some(Batch {
            at_least: times,
            ..slot.batch.unwrap_or(Batch::ANY)
        });
        self
    }

    /// Declares the most times each batch firing of this transition does
    /// it, a whole number from 1 to 2^63 - 1, which declares
    /// [batch firing](TransitionBuilder::batch) too: the search stops there
    /// whatever else would fit. A second call replaces the first.
    ///
    /// # Errors
    ///
    /// [`BuildError::InvalidBatch`](crate::BuildError::InvalidBatch) from
    /// [`build`](crate::NetBuilder::build) for 0, one above 2^63 - 1, or a most
    /// below the least.
    pub fn batch_at_most(&mut self, times: u64) -> &mut Self {
        let slot = self.builder.transition_slot(self.id);
        slot.batch = Some(Batch {
            at_most: Some(times),
            ..slot.batch.unwrap_or(Batch::ANY)
        });
        self
    }

    /// Declares no most for each batch firing of this transition, which
    /// declares [batch firing](TransitionBuilder::batch) too: as many times
    /// as fit. It undoes a [`batch_at_most`](TransitionBuilder::batch_at_most).
    pub fn batch_at_most_any(&mut self) -> &mut Self {
        let slot = self.builder.transition_slot(self.id);
        slot.batch = Some(Batch {
            at_most: None,
            ..slot.batch.unwrap_or(Batch::ANY)
        });
        self
    }
}

/// What needs a transition function: how one runs, by when it ends, and what
/// its failure leads to. A transition declared with none,
/// [`NetBuilder::transition_no_function`](crate::NetBuilder::transition_no_function),
/// has none of these.
impl TransitionBuilder<'_> {
    /// Runs this transition function on the thread that launches its
    /// firing, within the launch, rather than on another: inside
    /// [`fire`](crate::Net::fire), [`step`](crate::Net::step), a press or a
    /// run. A `fire` or a `step` lands it before it returns.
    ///
    /// For a function that must run on that thread: one that touches state
    /// tied to it, or that must not pay for the hand-over to another. Its
    /// real-time limit is checked when it returns, since nothing else can
    /// watch it: a late result is refused and the firing fails as
    /// [timed out](crate::FailureKind::TimedOut), and a function that never
    /// returns holds the program. In a browser, which has no threads, only
    /// an inline transition can launch, or an async one, on an executor of
    /// the calling thread
    /// ([`Spawner::on_calling_thread`](crate::Spawner::on_calling_thread)).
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
    ///
    /// # Errors
    ///
    /// [`BuildError::AsyncRefused`](crate::BuildError::AsyncRefused) from
    /// [`build`](crate::NetBuilder::build) on an async function, which is
    /// never inline.
    pub fn inline(&mut self) -> &mut Self {
        self.builder.transition_slot(self.id).inline = true;
        self
    }

    /// Gives this transition its own real-time limit: the real time one of its
    /// firings may take, counted from its launch until its transition
    /// function returns, whatever happens in between. A result that waits
    /// to be landed is not late. Without one, the transition keeps to its
    /// net's default
    /// ([`NetBuilder::real_time_limit`](crate::NetBuilder::real_time_limit)),
    /// or else to
    /// [`DEFAULT_REAL_TIME_LIMIT`](crate::DEFAULT_REAL_TIME_LIMIT).
    ///
    /// A firing that runs out of it fails as
    /// [timed out](crate::FailureKind::TimedOut): its tokens go back with
    /// their ids, and a run stops. A function on a thread cannot be
    /// stopped: one that has not returned is abandoned, its result and
    /// every write it tries into a net refused, and until it returns the
    /// net and every net inside it launch nothing
    /// ([`Net::abandoned`](crate::Net::abandoned)); an async one is
    /// stopped ([`transition_async`](crate::NetBuilder::transition_async)).
    /// A second call replaces the first.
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

    /// Gives this transition its own number of tries: how many times the
    /// function of one of its firings may be started, 1 or more. A try
    /// whose function fails, or runs out of its real-time limit, is followed
    /// by the next while tries remain, after the
    /// [wait between tries](TransitionBuilder::wait_between_tries): the
    /// same firing, with the same id, tokens, binding and launch value,
    /// holding its tokens and its room until it lands or fails. Without
    /// one, the transition keeps to its net's
    /// ([`NetBuilder::tries`](crate::NetBuilder::tries)), else 1. A second
    /// call replaces the first.
    ///
    /// Never tried again: a firing cancelled, one past its net-time
    /// deadline, one whose deadline or wait between tries failed
    /// ([`FailureKind::NetFunction`](crate::FailureKind::NetFunction)), and
    /// one whose result cannot be placed. A failed try leaves nothing
    /// behind: nothing it produced or wrote lands.
    ///
    /// ```
    /// use std::time::{Duration, SystemTime};
    /// use petritype::{Clock, Lent, NetBuilder, TakeArc};
    ///
    /// let nine = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    /// let mut b = NetBuilder::new();
    /// b.clock(Clock::simulated(nine));
    /// let orders = b.place::<u32>("Orders");
    /// b.seed(orders, [7]);
    /// let charge = b
    ///     .transition("Charge", (TakeArc::new(orders).named("order"),), (), |_: Lent<u32>| {
    ///         Err::<(), _>(std::fmt::Error)
    ///     })
    ///     .inline()
    ///     .tries(2)
    ///     .id();
    /// let mut net = b.build()?;
    /// let firing = net.fire(charge)?.expect("named");
    /// assert!(firing.is_between_tries(), "its first try failed");
    /// assert_eq!(net.next_due(), Some(nine + Duration::from_secs(1)));
    /// net.advance()?;
    /// net.catch_up()?;
    /// assert!(firing.outcome().is_some_and(|outcome| outcome.failure().is_some()));
    /// assert_eq!(net.count(orders.id()), 1, "the order is back once the firing failed");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`BuildError::InvalidTries`](crate::BuildError::InvalidTries) from
    /// [`build`](crate::NetBuilder::build) for 0 tries.
    pub fn tries(&mut self, tries: u32) -> &mut Self {
        self.builder.transition_slot(self.id).tries = Some(tries);
        self
    }

    /// Gives this transition its own wait between two tries of a firing: a
    /// [timing](crate::timing) on the net's clock, handed the instant the
    /// try was found failed, as its start, and the number of that try,
    /// which answers the instant the next is due. A standard timing,
    /// [`Timing::doubling`](crate::Timing::doubling), or a
    /// [`Timing::wait_function`](crate::Timing::wait_function). Without one,
    /// the transition keeps to its net's
    /// ([`NetBuilder::wait_between_tries`](crate::NetBuilder::wait_between_tries)),
    /// else doubling from 1 second. A second call replaces the first.
    ///
    /// # Errors
    ///
    /// From [`build`](crate::NetBuilder::build):
    /// [`BuildError::WaitWithoutTries`](crate::BuildError::WaitWithoutTries)
    /// for a transition of 1 try, and
    /// [`BuildError::WaitRefused`](crate::BuildError::WaitRefused) for a
    /// wait that cannot be one.
    pub fn wait_between_tries(&mut self, wait: impl Into<crate::timing::Timing>) -> &mut Self {
        self.builder.transition_slot(self.id).wait_between_tries = Some(wait.into());
        self
    }

    /// Says whether the failure of one of its firings switches this
    /// transition off: once its last try has failed, or at once for a
    /// failure not tried again, a cancel excepted. The switch is made in
    /// the same change, after the failure is told, and told as any switch
    /// is; such a failure ends no run, and is counted as failed. The
    /// transition stays off until it is switched on; its other firings
    /// carry on. Without this, the transition keeps to its net's
    /// ([`NetBuilder::switched_off_when_failed`](crate::NetBuilder::switched_off_when_failed)),
    /// else false. A second call replaces the first.
    pub fn switched_off_when_failed(&mut self, switched_off: bool) -> &mut Self {
        self.builder
            .transition_slot(self.id)
            .switched_off_when_failed = Some(switched_off);
        self
    }

    /// Gives this transition a net-time deadline: by when each of its
    /// firings must have landed, on the net's clock. Declared with the
    /// same [timing functions](crate::timing): handed the instant of a
    /// firing's launch, it answers its deadline, worked out once, from the
    /// parameters as they are then, and taken up to a whole millisecond,
    /// never before the launch: `after(length)` is "within five minutes",
    /// `daily_at` "by five o'clock". A transition without one has none,
    /// and a net has no default for it. A second call replaces the first.
    ///
    /// The deadline is the first instant at which the firing is late: one
    /// whose transition function has not returned when the clock reads it
    /// has failed, of kind
    /// [`DeadlinePassed`](crate::FailureKind::DeadlinePassed), as one that
    /// runs out of its [real-time
    /// limit](TransitionBuilder::real_time_limit) fails: its tokens put
    /// back, and its transition function abandoned if it has not returned.
    /// Both apply, and the one the net first finds passed ends it; where one
    /// look finds both passed, the real-time limit is told. A deadline that
    /// fails (answers nothing, panics, or answers an instant after the last
    /// a clock keeps) fails the firing at its launch, before its transition
    /// function starts, of kind
    /// [`NetFunction`](crate::FailureKind::NetFunction)
    /// ([`DeadlineFailed`](crate::DeadlineFailed)).
    ///
    /// ```
    /// use std::time::{Duration, SystemTime};
    /// use petritype::{Clock, NetBuilder, Timing};
    ///
    /// let nine = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    /// let mut b = NetBuilder::new();
    /// b.clock(Clock::simulated(nine));
    /// let ping = b
    ///     .transition("Ping", (), (), || ())
    ///     .net_time_deadline(Timing::after(Duration::from_secs(300)))
    ///     .id();
    /// let mut net = b.build()?;
    /// let firing = net.fire(ping)?.expect("named");
    /// assert_eq!(firing.deadline_at(), Some(nine + Duration::from_secs(300)));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`BuildError::DeadlineRefused`](crate::BuildError::DeadlineRefused)
    /// from [`build`](crate::NetBuilder::build), as
    /// [`timing`](TransitionBuilder::timing) is refused.
    pub fn net_time_deadline(&mut self, deadline: impl Into<crate::timing::Timing>) -> &mut Self {
        self.builder.transition_slot(self.id).net_time_deadline = Some(deadline.into());
        self
    }

    /// Counts `calls` of this transition's function as one thread against
    /// the thread limit, 1 unless this says more: each transition function
    /// in flight on a thread uses `1 / calls` of a thread of the limit
    /// every launch is judged against ([`Launch`](crate::Launch),
    /// [`Mode`](crate::drivers::Mode)). For transition functions that
    /// mostly wait on the world outside: with 10 to a thread and 2 threads,
    /// 20 may run at once, within the transition's
    /// [auto-concurrency](TransitionBuilder::auto_concurrency). Each still
    /// runs on a thread of its own; the number says how much of the limit
    /// it counts for. A second call replaces the first.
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
    /// b.transition("Fetch", (TakeArc::new(urls).named("url"),), (pages.named("page").passing_on("url"),), |n: Lent<u32>| (n.pass_on(),))
    ///     .auto_concurrency(20)
    ///     .per_thread(10);
    /// let mut net = b.build()?;
    ///
    /// // All twenty fetches run at once, each on a thread of its own, and count as two.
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
    /// transition, whose function uses no thread;
    /// [`BuildError::AsyncRefused`](crate::BuildError::AsyncRefused) for
    /// one on an async function, which uses none either.
    pub fn per_thread(&mut self, calls: u32) -> &mut Self {
        self.builder.transition_slot(self.id).per_thread = calls;
        self
    }
}

impl<F> fmt::Debug for TransitionBuilder<'_, F> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Deliberately not the whole builder: this is a handle to one
        // transition, and printing the net around it would bury that.
        f.debug_struct("TransitionBuilder")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}
