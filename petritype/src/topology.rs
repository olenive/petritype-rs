//! [`Topology`]: the shape of a net, owned.

use crate::arc::{ArcInfo, ArcKind, OutputCount};
use crate::filter::Filter;
use crate::firing::TieBreak;
use crate::guard::GuardInfo;
use crate::ids::{PlaceId, TransitionId};
use crate::keys::KeyInfo;
use crate::net::PlaceInfo;
use crate::priority::PriorityInfo;
use crate::style::PlaceStyle;
use crate::transition::{ExternalState, TransitionInfo};

/// The shape of a net at one moment, owned: its places, its transitions,
/// the arcs between them and its groups, from
/// [`Net::topology`](crate::Net::topology) or
/// [`Snapshot::topology`](crate::Snapshot::topology).
///
/// # What it is for
///
/// A render thread, or a runner that serves a net to a viewer, needs the
/// wiring to lay out a diagram, and needs it without holding a borrow of the
/// net the driver is writing to. This is that wiring, `Send + Sync + Clone`
/// and `'static`. With the `serde` feature it is `Serialize`, for logs and
/// tests.
///
/// # What it is not
///
/// - Not state. There are no token counts, no
///   [`switched_on`](crate::TransitionInfo::switched_on) switches and no
///   [`in_flight`](crate::TransitionInfo::in_flight) marks: those change as
///   the net runs, and live on the [`Net`](crate::Net) and on a
///   [`Snapshot`](crate::Snapshot). Putting a token into a place leaves the
///   topology equal to what it was.
/// - Not a snapshot. A [`Snapshot`](crate::Snapshot) is the marking and the
///   switches as well, and owns the tokens; a topology is a few small
///   vectors of names and ids.
/// - Not the wire protocol. It speaks in the core's ids, [`PlaceId`] and
///   [`TransitionId`]; a protocol keyed by names lives with whatever speaks
///   it, outside this crate.
///
/// The [`NetId`](crate::NetId) of the net is deliberately absent: it is
/// process-local and has no serialised form.
///
/// # Staleness
///
/// [`topology_counter`](Topology::topology_counter) is
/// [`Net::topology_counter`](crate::Net::topology_counter) at the moment the
/// copy was taken. A reader that compares the two knows whether its copy is
/// stale without comparing the copy itself.
///
/// # Ids and indices
///
/// `places[i].id` is `PlaceId(i)` and `transitions[i].id` is
/// `TransitionId(i)`: each vector is in id order and the index *is* the id.
/// The ids are kept explicitly anyway, so that a serialised form describes
/// itself.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
pub struct Topology {
    /// Every place, in id order: [`Net::places`](crate::Net::places) without
    /// the counts.
    pub places: Vec<TopologyPlace>,
    /// Every transition, in id order:
    /// [`Net::transitions`](crate::Net::transitions) without the switches.
    pub transitions: Vec<TopologyTransition>,
    /// Every arc, in the order [`Net::arcs`](crate::Net::arcs) gives
    /// them.
    pub arcs: Vec<ArcInfo>,
    /// The completion criteria the net declares, in the order declared
    /// ([`Net::completion_criteria`](crate::Net::completion_criteria)).
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    pub completion_criteria: Vec<crate::CompletionCriterion>,
    /// The names of the net's groups, in declared order:
    /// [`Net::groups`](crate::Net::groups). With `serde`, written only when
    /// there are some, so that the shape of a net with no groups is what it
    /// always was.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    pub groups: Vec<String>,
    /// How the net breaks ties,
    /// [`Net::tie_break`](crate::Net::tie_break). With `serde`, always
    /// written, in snake case: `"first_declared"`, `"last_declared"` or
    /// `"round_robin"`.
    pub tie_break: TieBreak,
    /// The name of the net's selector,
    /// [`Net::selector_name`](crate::Net::selector_name), `None` for a net
    /// without one. With `serde`, written only for a net
    /// with one.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub selector: Option<String>,
    /// [`Net::topology_counter`](crate::Net::topology_counter) when this was
    /// taken.
    pub topology_counter: u64,
}

/// One place of a [`Topology`]: what [`PlaceInfo`] reports, owned, minus the
/// count.
///
/// A [subnet place](crate::NetBuilder::subnet_place) is one entry with
/// [`subnet`](TopologyPlace::subnet) set, and its ports follow it, one entry
/// each in the subnet's declaration order, with
/// [`port_of`](TopologyPlace::port_of) naming it: a port's entry has the
/// port's own name, type, serializability, keys and style, as the subnet's
/// definition gave them, and an arc of this net on a port names that
/// entry. The subnet's own topology
/// ([`Net::subnet`](crate::Net::subnet)`(place)?.topology()`) has every
/// place of the subnet, the ports marked [`port`](TopologyPlace::port), and
/// says of a port whose tokens carry nets whether those nets are autonomous;
/// the subnet's template, with the `serde` feature, is the subnet's
/// `Net::template` (not linked here: the link would dangle
/// without the feature).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
pub struct TopologyPlace {
    /// The place's id, equal to its index in [`Topology::places`].
    pub id: PlaceId,
    /// The place's name, unique among the net's own places; for a port of a
    /// subnet place, unique among that subnet place's ports.
    pub name: String,
    /// The Rust type of its tokens, `std::any::type_name::<T>()`;
    /// `"<subnet>"` for a subnet place, and `"<whole>"` or `"<real>"` for a
    /// quantitative place, which hold none.
    pub type_name: &'static str,
    /// [`PlaceInfo::serializable`]: whether the place was marked
    /// serializable, and so has a JSON view of its tokens.
    pub serializable: bool,
    /// [`PlaceInfo::nested`]: whether the place's tokens carry nets of their
    /// own. With `serde`, written only when true, so that the shape of a net
    /// without nesting is what it always was.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "std::ops::Not::not"))]
    pub nested: bool,
    /// [`PlaceInfo::autonomous`]: whether the nets in the place launch in turn
    /// with this net, `false` where they are driven, `None` for a place that
    /// holds none. With `serde`, written only for a place that holds nets.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub autonomous: Option<bool>,
    /// [`PlaceInfo::keys`]: the keys the place derives from its tokens,
    /// each with its kind, in declaration order, empty for none. With
    /// `serde`, written only when there are some, like `nested`, as
    /// `"keys": [{"name": "table", "kind": "whole"}]`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    pub keys: Vec<KeyInfo>,
    /// [`PlaceInfo::style`]: how the place itself is drawn. With `serde`,
    /// written only when there is one, as `{"fill": "token"}`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub style: Option<PlaceStyle>,
    /// [`PlaceInfo::subnet`]: whether the place is a subnet place. With
    /// `serde`, written only when true, like `nested`.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "std::ops::Not::not"))]
    pub subnet: bool,
    /// [`PlaceInfo::port`]: whether this net's definition marked the place
    /// a port. With `serde`, written only when true.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "std::ops::Not::not"))]
    pub port: bool,
    /// [`PlaceInfo::port_of`]: for this net's place for a port of one of
    /// its subnet places, that subnet place. With `serde`, written only for
    /// such a place.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub port_of: Option<PlaceId>,
    /// [`PlaceInfo::group`]: the name of the place's group, one of
    /// [`Topology::groups`]. With `serde`, written only for a place in a
    /// group.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub group: Option<String>,
    /// [`PlaceInfo::capacity`]: the most tokens the place may hold. With
    /// `serde`, written only for a place that declares one.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub capacity: Option<u32>,
    /// [`PlaceInfo::minimum`]: the fewest a token may leave behind. With
    /// `serde`, written only where it is not 0.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "is_zero"))]
    pub minimum: u32,
}

/// Whether a minimum is the default, 0, which serde leaves out.
#[cfg(feature = "serde")]
#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_zero(minimum: &u32) -> bool {
    *minimum == 0
}

/// One transition of a [`Topology`]: what [`TransitionInfo`] reports, owned,
/// minus the [`switched_on`](TransitionInfo::switched_on) and
/// [`in_flight`](TransitionInfo::in_flight) switches, which are state.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[non_exhaustive]
pub struct TopologyTransition {
    /// The transition's id, equal to its index in
    /// [`Topology::transitions`].
    pub id: TransitionId,
    /// The transition's name, unique within the net.
    pub name: String,
    /// Input places and how each is read, in declaration order:
    /// [`TransitionInfo::inputs`].
    pub inputs: Vec<(PlaceId, ArcKind)>,
    /// The name of each input arc: [`TransitionInfo::input_names`].
    pub input_names: Vec<String>,
    /// The filter of each input arc, `None` for an arc without one:
    /// [`TransitionInfo::filters`]. With `serde`, written only when some
    /// input has one, so that the shape of a net without filters is what
    /// it always was.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "no_filters"))]
    pub filters: Vec<Option<Filter>>,
    /// The places each input arc says its transition function changes, each
    /// with what the function puts there: [`TransitionInfo::reaches`]. With
    /// `serde`, written only when some arc names one.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "no_reaches"))]
    pub reaches: Vec<Vec<crate::reach::Reach>>,
    /// The types of the parameters it asks for, by type name:
    /// [`TransitionInfo::params`].
    pub params: Vec<&'static str>,
    /// The names of those parameters, in the same order:
    /// [`TransitionInfo::param_names`]. With `serde`, written only when it
    /// asks for one, so that the shape of a net without parameters is what
    /// it always was.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    pub param_names: Vec<String>,
    /// The place of each output arc, in declaration order:
    /// [`TransitionInfo::outputs`].
    pub outputs: Vec<PlaceId>,
    /// The name of each output arc: [`TransitionInfo::output_names`].
    pub output_names: Vec<String>,
    /// How many tokens each output arc carries:
    /// [`TransitionInfo::output_counts`]. With `serde`, written only when
    /// some arc declares other than one token.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "all_one"))]
    pub output_counts: Vec<OutputCount>,
    /// The input arc each output arc passes on: [`TransitionInfo::passes_on`].
    /// With `serde`, written only when some arc passes on.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "none_passes_on"))]
    pub passes_on: Vec<Option<String>>,
    /// [`TransitionInfo::group`]: the name of the transition's group, one
    /// of [`Topology::groups`]. With `serde`, written only for a transition
    /// in a group.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub group: Option<String>,
    /// [`TransitionInfo::guard`]: the transition's guard. With `serde`,
    /// written only for a transition with one, in the protocol's shape.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Option::is_none"))]
    pub guard: Option<GuardInfo>,
    /// [`TransitionInfo::placement_function`]: the name of the placement
    /// function composed after its transition function. With `serde`,
    /// written only for a transition with one, in the shape of a designer's
    /// guard: `{"function": "route"}`.
    #[cfg_attr(
        feature = "serde",
        serde(
            skip_serializing_if = "Option::is_none",
            serialize_with = "named_function"
        )
    )]
    pub placement_function: Option<String>,
    /// [`TransitionInfo::priority`]. With `serde`, a
    /// number or a function's name, always written.
    pub priority: PriorityInfo,
    /// [`TransitionInfo::auto_concurrency`].
    pub auto_concurrency: u32,
    /// [`TransitionInfo::batch`]. With `serde`, written only for a
    /// transition that fires in batches, as the protocol writes it:
    /// `batch_at_least`, a number, and `batch_at_most`, a number or
    /// `"any"`.
    #[cfg_attr(feature = "serde", serde(flatten, serialize_with = "batch"))]
    pub batch: Option<crate::transition::Batch>,
    /// [`TransitionInfo::per_thread`].
    pub per_thread: u32,
    /// [`TransitionInfo::runs`]. With `serde`, `"thread"`, `"inline"` or
    /// `"async"`, as the protocol writes it.
    pub runs: crate::transition::Runs,
    /// [`TransitionInfo::waits_for_launch`].
    pub waits_for_launch: bool,
    /// [`TransitionInfo::real_time_limit`]. With `serde`,
    /// a number of seconds, as the protocol writes it.
    #[cfg_attr(feature = "serde", serde(serialize_with = "seconds"))]
    pub real_time_limit: std::time::Duration,
    /// [`TransitionInfo::reads_external_state`]: what one of its functions
    /// reads that the net does not hold, if it declared that. With `serde`,
    /// written only for a transition that declares it, as an object with
    /// `recheck_every` in seconds and `what`, each written only when
    /// stated, so the declaration alone is `{}`.
    #[cfg_attr(
        feature = "serde",
        serde(
            skip_serializing_if = "Option::is_none",
            serialize_with = "external_state"
        )
    )]
    pub reads_external_state: Option<ExternalState>,
}

/// A transition's [`Batch`](crate::transition::Batch) as the protocol
/// writes it, flattened into the transition: `batch_at_least` and
/// `batch_at_most`, a number or `"any"`; nothing for a transition that does
/// not fire in batches.
#[cfg(feature = "serde")]
fn batch<S: serde::Serializer>(
    batch: &Option<crate::transition::Batch>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeMap;
    let Some(batch) = batch else {
        return serializer.serialize_map(Some(0))?.end();
    };
    let mut map = serializer.serialize_map(Some(2))?;
    map.serialize_entry("batch_at_least", &batch.at_least)?;
    match batch.at_most {
        Some(most) => map.serialize_entry("batch_at_most", &most)?,
        None => map.serialize_entry("batch_at_most", "any")?,
    }
    map.end()
}

/// A designer's function by its name alone, as the protocol writes a
/// placement function: `{"function": "route"}`.
#[cfg(feature = "serde")]
fn named_function<S: serde::Serializer>(
    name: &Option<String>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeMap;
    let mut map = serializer.serialize_map(Some(1))?;
    if let Some(name) = name {
        map.serialize_entry("function", name)?;
    }
    map.end()
}

/// A duration as a number of seconds, as the protocol writes a real-time
/// limit.
#[cfg(feature = "serde")]
fn seconds<S: serde::Serializer>(
    duration: &std::time::Duration,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_f64(duration.as_secs_f64())
}

/// A transition's [`ExternalState`] in the protocol's shape: `recheck_every`
/// as a number of seconds and `what`, each only when stated. The shape
/// lives here, beside the topology that writes it, so that
/// [`ExternalState`] needs no serde of its own.
#[cfg(feature = "serde")]
fn external_state<S: serde::Serializer>(
    external: &Option<ExternalState>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    use serde::Serialize;

    #[derive(Serialize)]
    struct Written<'a> {
        #[serde(skip_serializing_if = "Option::is_none")]
        recheck_every: Option<f64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        what: Option<&'a str>,
    }
    external
        .as_ref()
        .map(|external| Written {
            recheck_every: external
                .recheck_every
                .as_ref()
                .map(std::time::Duration::as_secs_f64),
            what: external.what.as_deref(),
        })
        .serialize(serializer)
}

impl Topology {
    /// Builds a topology from a read API. It is the one constructor behind
    /// [`Net::topology`](crate::Net::topology) and
    /// [`Snapshot::topology`](crate::Snapshot::topology), so the two cannot
    /// disagree.
    pub(crate) fn from_read_api<'a>(
        places: impl Iterator<Item = (PlaceId, PlaceInfo<'a>)>,
        transitions: impl Iterator<Item = (TransitionId, TransitionInfo<'a>)>,
        arcs: impl Iterator<Item = ArcInfo>,
        completion_criteria: &[crate::CompletionCriterion],
        groups: impl Iterator<Item = &'a str>,
        (tie_break, selector): (TieBreak, Option<String>),
        topology_counter: u64,
    ) -> Topology {
        Topology {
            places: places
                .map(|(id, info)| TopologyPlace {
                    id,
                    name: info.name.to_owned(),
                    type_name: info.type_name,
                    serializable: info.serializable,
                    nested: info.nested,
                    autonomous: info.autonomous,
                    keys: info.keys.to_vec(),
                    style: info.style,
                    subnet: info.subnet,
                    port: info.port,
                    port_of: info.port_of,
                    group: info.group.map(str::to_owned),
                    capacity: info.capacity,
                    minimum: info.minimum,
                })
                .collect(),
            transitions: transitions
                .map(|(id, info)| TopologyTransition {
                    id,
                    name: info.name.to_owned(),
                    inputs: info.inputs.to_vec(),
                    input_names: info.input_names.to_vec(),
                    filters: info.filters.to_vec(),
                    reaches: info.reaches.to_vec(),
                    params: info.params.to_vec(),
                    param_names: info.param_names.to_vec(),
                    outputs: info.outputs.to_vec(),
                    output_names: info.output_names.to_vec(),
                    output_counts: info.output_counts.to_vec(),
                    passes_on: info.passes_on.to_vec(),
                    group: info.group.map(str::to_owned),
                    guard: info.guard.cloned(),
                    placement_function: info.placement_function.map(str::to_owned),
                    priority: info.priority.clone(),
                    auto_concurrency: info.auto_concurrency,
                    batch: info.batch,
                    per_thread: info.per_thread,
                    runs: info.runs,
                    waits_for_launch: info.waits_for_launch,
                    real_time_limit: info.real_time_limit,
                    reads_external_state: info.reads_external_state.cloned(),
                })
                .collect(),
            arcs: arcs.collect(),
            completion_criteria: completion_criteria.to_vec(),
            groups: groups.map(str::to_owned).collect(),
            tie_break,
            selector,
            topology_counter,
        }
    }
}

/// For `skip_serializing_if`: no input of the transition has a filter.
#[cfg(feature = "serde")]
fn no_filters(filters: &[Option<Filter>]) -> bool {
    filters.iter().all(Option::is_none)
}

/// Whether no input arc names a place it reaches.
#[cfg(feature = "serde")]
fn no_reaches(reaches: &[Vec<crate::reach::Reach>]) -> bool {
    reaches.iter().all(Vec::is_empty)
}

/// Whether every output arc of the transition carries one token, as one
/// that declares nothing does.
#[cfg(feature = "serde")]
fn all_one(counts: &[OutputCount]) -> bool {
    counts.iter().all(|count| *count == OutputCount::ONE)
}

/// Whether no output arc of the transition passes on.
#[cfg(feature = "serde")]
fn none_passes_on(passes_on: &[Option<String>]) -> bool {
    passes_on.iter().all(Option::is_none)
}
