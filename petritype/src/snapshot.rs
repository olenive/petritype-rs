//! [`Net::snapshot`]: a consistent, owned copy of everything a reader can see.

use std::any::Any;
use std::fmt;
use std::sync::Arc;

use crate::amount_arcs::AmountArcInfo;
use crate::arc::ArcInfo;
use crate::binding_function::Level;
use crate::error::NetError;
use crate::filter::Query;
use crate::firing::TieBreak;
use crate::ids::QuantityRef;
use crate::ids::{NetId, PlaceId, TokenId, TransitionId};
use crate::keys::{
    KeyValue, Keys, Match, check_query, distinct_scan, keys_in, matches_in, query_ids_scan,
    query_scan,
};
use crate::nested::nested_in;
#[cfg(feature = "serde")]
use crate::net::json_in;
use crate::net::{
    Net, PlaceInfo, arcs_of, count_in, debug_in, group_name, label_in, place_named_in, places_of,
    slot_of, token_in, tokens_in,
};
use crate::param::{ParamSlot, param_of};
use crate::place::{PlaceSlot, Queue};
use crate::quantity::Quantity;
use crate::quantity_place::{AnyLevel, any_level_in, level_in};
use crate::topology::Topology;
use crate::transition::{Counts, TransitionInfo};

impl Net {
    /// A consistent, owned copy of everything a reader can see: the marking,
    /// the switches, the in-flight set, the parameters and the counters.
    ///
    /// Taking one changes nothing: no event is emitted and no counter moves,
    /// including [`state_counter`](Net::state_counter). Reading is not a
    /// change.
    ///
    /// ```
    /// # use petritype::{Launch, Lent, NetBuilder, TakeArc};
    /// # let mut b = NetBuilder::new();
    /// # let inbox = b.place::<u32>("Inbox");
    /// # let out = b.place::<u32>("Out");
    /// # b.seed(inbox, [21]);
    /// # b.transition("Double", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u32>| (*n * 2,));
    /// # let mut net = b.build()?;
    /// let before = net.snapshot()?;
    /// net.fire_with(None, Launch::WAIT)?;
    ///
    /// assert_eq!(before.count(inbox.id()), 1, "the copy did not move with the net");
    /// assert_eq!(net.count(inbox.id()), 0);
    /// assert_eq!(before.counts().landed, 0);
    /// assert_eq!(net.counts().landed, 1);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Nested places
    ///
    /// A [nested](crate::NetBuilder::place_nested) place has no cloner (a
    /// token that owns a [`Net`] cannot be cloned), so without the `serde`
    /// feature it is refused like any no-clone place. With it, each of its
    /// tokens is copied with `Nested::duplicate`, which copies the token's
    /// inner nets with their markings, parameters and switches, under this
    /// net's `templates` in scope. The
    /// copies keep the live token ids, and [`Snapshot::nested`] reads their
    /// inner nets.
    ///
    /// # Subnet places
    ///
    /// A [subnet place](crate::NetBuilder::subnet_place)'s subnet is
    /// copied as a snapshot of its own, at every depth, which
    /// [`Snapshot::subnet`] reads; it needs no template, and a subnet's
    /// places are copied by these same rules. A port's tokens are copied
    /// into this snapshot's place for the port too, under the same live ids,
    /// so a port reads the same from either snapshot, as it does from either
    /// net.
    ///
    /// # Errors
    ///
    /// [`NetError::NoClonePlace`] if any place was declared with
    /// [`place_no_clone`](crate::NetBuilder::place_no_clone) (or, without
    /// `serde`, with `place_nested`), since its tokens cannot be copied, and
    /// half a state is no state. With `serde`, `NetError::CannotDuplicate` naming
    /// the place and the first token whose duplicate failed, and why: a token
    /// type that keeps the default `duplicate`, an inner net with a place that is
    /// not serializable. A subnet's own refusal is either of these, naming the
    /// subnet's place.
    ///
    /// Every place of this net is checked before anything is cloned, so a
    /// `NoClonePlace` of its own costs nothing. A subnet's places are
    /// checked by the subnet's own snapshot, once this net's places have
    /// been copied, and a duplicate fails as it is made, after the places before
    /// it have been copied: those refusals come after that work, which is
    /// then dropped.
    pub fn snapshot(&self) -> Result<Snapshot, NetError> {
        // Checked first, all of it, so that a net with a `no_clone` place in
        // the middle does not pay for copying the places before it. A subnet
        // place holds no tokens: its subnet is checked by its own snapshot.
        if let Some((index, slot)) = self.places.iter().enumerate().find(|(_, slot)| {
            let of_tokens = !slot.meta.subnet && slot.meta.quantity.is_none();
            of_tokens && slot.meta.clone.is_none() && !duplicates(slot)
        }) {
            return Err(NetError::NoClonePlace {
                place: PlaceId(index as u32),
                name: slot.meta.name.clone(),
            });
        }

        // A nested token is duplicated under this net's templates, in a subnet
        // as well as here, so that a template is found as an import finds it.
        #[cfg(feature = "serde")]
        let (places, subnets) = self
            .templates
            .scope(|| -> Result<_, NetError> { Ok((self.copy_places()?, self.copy_subnets()?)) })?;
        #[cfg(not(feature = "serde"))]
        let (places, subnets) = (self.copy_places()?, self.copy_subnets()?);
        let transitions = self
            .transitions
            .iter()
            .map(|slot| SnapshotTransition {
                name: slot.name.clone(),
                inputs: slot.inputs.clone(),
                input_names: slot.input_names.clone(),
                filters: slot.filters.clone(),
                reaches: slot.reaches.clone(),
                cancels_reserved: slot.cancels_reserved.clone(),
                at_least: slot.at_least.clone(),
                at_most: slot.at_most.clone(),
                chosen_by_binding_function: slot.chosen_by_binding_function.clone(),
                params: slot.params.clone(),
                param_names: slot.param_names.clone(),
                outputs: slot.outputs.clone(),
                output_names: slot.output_names.clone(),
                output_counts: slot.output_counts.clone(),
                passes_on: slot.passes_on.clone(),
                switched_on: slot.switched_on,
                in_flight: slot.in_flight(),
                reserved: slot.has_reserved(),
                auto_concurrency: slot.auto_concurrency,
                batch: slot.batch,
                per_thread: slot.per_thread,
                counts: slot.counts,
                group: slot.group,
                guard: slot.guard.clone(),
                binding_function: slot.binding_function.clone(),
                placement_function: slot
                    .placement_function
                    .as_ref()
                    .map(|(name, _)| name.clone()),
                priority: slot.priority.clone(),
                runs: slot.runs(),
                waits_for_launch: slot.waits_for_launch,
                real_time_limit: slot.limit(),
                external: slot.external.clone(),
                timing: slot.timing.clone(),
                net_time_deadline: slot.net_time_deadline.clone(),
                tries: slot.tries(),
                wait_between_tries: slot.wait_between_tries.clone(),
                switched_off_when_failed: slot.switches_off_when_failed(),
            })
            .collect();

        Ok(Snapshot {
            id: self.id,
            takes: self.takes,
            places,
            subnets,
            transitions,
            amount_arcs: self.amount_arcs().collect(),
            criteria: self.declared_criteria(),
            groups: self.groups.clone(),
            exposed: self.exposed,
            tie_break: self.tie_break,
            selector: self
                .selector
                .as_ref()
                .map(|selector| selector.name().to_owned()),
            params: self.params.clone(),
            label_limit: self.label_limit,
            topology_counter: self.topology_counter,
            state_counter: self.state_counter,
        })
    }
}

impl Net {
    /// Every place copied for a snapshot, each in an `Arc` so that a clone
    /// of the snapshot can share what it cannot copy again.
    ///
    /// Every place has already been checked for a way to copy it. A subnet
    /// place is copied with no subnet, and a port's place with the port's
    /// tokens, which [`slot_of`](crate::net::slot_of) then reads there.
    fn copy_places(&self) -> Result<Vec<Arc<PlaceSlot>>, NetError> {
        self.places
            .iter()
            .enumerate()
            .map(|(index, slot)| {
                let place = PlaceId(index as u32);
                // The port's slot, in the subnet, for a window.
                let holder = slot_of(&self.places, place).expect("a place of this net");
                let tokens = if slot.meta.subnet || slot.meta.quantity.is_some() {
                    Queue::default()
                } else {
                    copy_tokens(holder, place, &slot.meta.name)?
                };
                Ok(Arc::new(PlaceSlot {
                    meta: Clone::clone(&slot.meta),
                    tokens,
                    taken: Vec::new(),
                    coming: 0.into(),
                    subnet: None,
                    quantity: holder.quantity.clone(),
                }))
            })
            .collect()
    }

    /// A snapshot of every subnet, by its subnet place, in place order.
    fn copy_subnets(&self) -> Result<Vec<(PlaceId, Snapshot)>, NetError> {
        self.places
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| {
                let subnet = slot.subnet.as_deref()?;
                Some(
                    subnet
                        .net()
                        .snapshot()
                        .map(|copy| (PlaceId(index as u32), copy)),
                )
            })
            .collect()
    }
}

/// The tokens of one place copied, keeping their ids: cloned, or, for a
/// nested place, each duplicated.
///
/// The place has already been checked for a way to copy it.
#[cfg(not(feature = "serde"))]
fn copy_tokens(slot: &PlaceSlot, _place: PlaceId, _name: &str) -> Result<Queue, NetError> {
    Ok(slot
        .try_clone()
        .expect("every place was just checked for a cloner")
        .tokens)
}

/// The tokens of one place copied, keeping their ids and their keys:
/// cloned, or, for a nested place, each duplicated, under the templates in
/// scope. `place` and `name` are what a failed duplicate is reported under.
///
/// The place has already been checked for a way to copy it.
#[cfg(feature = "serde")]
fn copy_tokens(slot: &PlaceSlot, place: PlaceId, name: &str) -> Result<Queue, NetError> {
    if let Some(copy) = slot.try_clone() {
        return Ok(copy.tokens);
    }
    let duplicate = slot
        .meta
        .nested
        .expect("every place was just checked for a cloner or a duplicate")
        .duplicate;
    let nested = slot.meta.nested;
    slot.tokens
        .iter()
        .enumerate()
        .map(|(at, (token, value))| {
            duplicate(&**value)
                .map(|mut copy| {
                    if let (Some(nested), Some(value)) =
                        (nested, crate::place::exclusive(&mut copy))
                    {
                        note_under_way(nested, value, &*slot.tokens[at].1);
                    }
                    (*token, copy, slot.keys_at(at).cloned())
                })
                .map_err(|source| NetError::CannotDuplicate {
                    place,
                    name: name.to_owned(),
                    token: *token,
                    source: Box::new(source),
                    also: Box::default(),
                })
        })
        .collect()
}

/// Notes on each net of `copy`, a copy of `token`, whether the net it is a
/// copy of has a firing under way, which a copy does not carry
/// ([`Net::copied_under_way`]), and whether it was then completed.
#[cfg(feature = "serde")]
fn note_under_way(
    nested: crate::nested::NestedVtable,
    copy: &mut (dyn std::any::Any + Send + Sync),
    token: &(dyn std::any::Any + Send + Sync),
) {
    let copied = (nested.nets_mut)(copy).into_iter();
    for ((_, copy), (_, net)) in copied.zip((nested.nets)(token)) {
        copy.copied_under_way = net.is_under_way();
        if copy.copied_under_way {
            copy.copied_completion = net.completed();
        }
    }
}

/// Whether a place without a cloner can still be copied, by duplicating its
/// tokens: a nested place, with the `serde` feature.
fn duplicates(slot: &PlaceSlot) -> bool {
    cfg!(feature = "serde") && slot.meta.nested.is_some()
}

/// One transition inside a [`Snapshot`]: everything
/// [`TransitionInfo`] reports, owned.
///
/// The topology comes along with the state: it is a few small vectors, and a
/// renderer holding a snapshot can then draw the whole net from it rather
/// than needing the `Net` for the wiring and the snapshot for the marking.
struct SnapshotTransition {
    name: String,
    inputs: Vec<(PlaceId, crate::ArcKind)>,
    input_names: Vec<String>,
    filters: Vec<Option<crate::filter::Filter>>,
    reaches: Arc<[Vec<crate::reach::Reach>]>,
    cancels_reserved: Vec<bool>,
    at_least: Vec<Option<crate::BindingBound>>,
    at_most: Vec<Option<crate::BindingBound>>,
    /// Whether its binding function decides each input arc, as on the net.
    chosen_by_binding_function: Vec<bool>,
    params: Vec<&'static str>,
    param_names: Vec<String>,
    outputs: Vec<PlaceId>,
    output_names: Vec<String>,
    output_counts: Vec<crate::arc::OutputCount>,
    passes_on: Vec<Option<String>>,
    switched_on: bool,
    in_flight: bool,
    reserved: bool,
    /// Its auto-concurrency, as on the net.
    auto_concurrency: u32,
    /// Its batch firing, as on the net.
    batch: Option<crate::transition::Batch>,
    /// How many calls of its transition function count as one thread
    /// against the thread limit, as on the net.
    per_thread: u32,
    counts: Counts,
    /// The group's position among [`Snapshot::groups`], as on the net.
    group: Option<u32>,
    /// The transition's guard, as on the net.
    guard: Option<crate::guard::GuardInfo>,
    /// The transition's binding function, as on the net: boxed, as there.
    binding_function: Option<Box<crate::binding_function::BindingFunction>>,
    /// The name of its placement function, as on the net.
    placement_function: Option<String>,
    /// Its priority, as on the net.
    priority: crate::priority::PriorityInfo,
    /// How its function runs, as on the net.
    runs: crate::transition::Runs,
    /// Whether its firings wait for their launch, as on the net.
    waits_for_launch: bool,
    /// Its real-time limit, as on the net.
    real_time_limit: std::time::Duration,
    /// What it declared it reads beyond the net, as on the net.
    external: Option<crate::transition::ExternalState>,
    /// Its timing, as on the net.
    timing: Option<crate::timing::Timing>,
    /// Its net-time deadline, as on the net.
    net_time_deadline: Option<crate::timing::Timing>,
    /// Its tries, as on the net.
    tries: u32,
    /// Its wait between tries, as on the net.
    wait_between_tries: Option<crate::timing::Timing>,
    /// Whether its failure switches it off, as on the net.
    switched_off_when_failed: bool,
}

/// The state of a net at one moment, owned and independent of it.
///
/// # Why it exists
///
/// A driver holds `&mut Net` and is the only writer. Anything else that wants
/// to look at the net (a renderer on another thread, an inspector, a test
/// comparing one moment with another) either borrows the net and blocks the
/// driver, or takes a copy. This is the copy: `Send + Sync + Clone`, owning
/// its tokens and its parameter values, answering the same questions as
/// [`Net`] in the same words ([`count`](Snapshot::count),
/// [`tokens`](Snapshot::tokens), [`label`](Snapshot::label),
/// [`param`](Snapshot::param), the counters) and going stale the moment the
/// net moves on. That is the point: it is a *moment*, and the counters on
/// it say which one.
///
/// # Why it is not a `Net`
///
/// The obvious design, `snapshot() -> Result<Net, NetError>`, a deep copy
/// of the net, cannot be built. A transition's guard and priority are boxed
/// closures, which have no `Clone`, and the transition function of a firing
/// [in flight](Net::in_flight) runs elsewhere, lent the tokens it took,
/// which a copy could not share. So a snapshot is the net's *state*, not
/// the net. A what-if copy that can be run is a
/// second `build()` from the builder that declared the first.
///
/// # What it holds
///
/// The marking with the tokens' ids and their places' metadata, so labels and
/// JSON read exactly as they do on the net; each transition's name, wiring,
/// switch, in-flight mark, [`Counts`], detachability and declared parameter
/// types; the net's groups and which group each node is in; the parameter
/// *values*, cloned; the label limit; the two change counters; and each
/// subnet place's subnet, as a snapshot of its own.
///
/// What is **not** here is the enabled set. Whether a transition is enabled depends on guards,
/// which are closures over the live net (`Fn(&Net) -> bool`): they cannot be
/// cloned and cannot be asked a question about a snapshot. Ask
/// [`Net::enabled`](Net::enabled) of the net itself. For the same reason
/// there is no `step`, no `priority_of` and no selector here: a snapshot is
/// something to read, not something to run.
///
/// `Debug` prints place names with counts and transition names. It never
/// prints a token's contents in bulk, and never a parameter value, which has
/// no `Debug` bound at all.
pub struct Snapshot {
    id: NetId,
    /// Which handles it takes, as its net does.
    takes: crate::ids::Takes,
    /// Each place in an `Arc`: a nested place's tokens were duplicated once,
    /// fallibly, and a clone of the snapshot shares them rather than duplicate
    /// again. Nothing reads a snapshot mutably, so sharing is copying. A
    /// subnet place's slot holds no subnet, and a port's place holds the
    /// port's tokens itself.
    places: Vec<Arc<PlaceSlot>>,
    /// A snapshot of each subnet, by its subnet place, in place order.
    subnets: Vec<(PlaceId, Snapshot)>,
    transitions: Vec<SnapshotTransition>,
    /// The arcs on quantitative places: part of the definition.
    amount_arcs: Vec<AmountArcInfo>,
    /// The net's group names, in declared order: part of the definition,
    /// carried so that the snapshot reads and draws as the net does.
    criteria: Arc<[crate::CompletionCriterion]>,
    groups: Vec<String>,
    /// Whether the net's definition declared it exposed, carried for the same
    /// reason.
    exposed: bool,
    /// How the net breaks ties, and its selector's name: part of the
    /// definition, carried for the same reason.
    tie_break: TieBreak,
    selector: Option<String>,
    params: Vec<ParamSlot>,
    label_limit: usize,
    topology_counter: u64,
    state_counter: u64,
}

impl Snapshot {
    /// The id of the net this is a snapshot of, as [`Net::id`] reports it.
    ///
    /// Carried so that a reader holding snapshots of two nets can tell them
    /// apart, and so that a [`PlaceId`] from a snapshot is known to mean a
    /// place of that net.
    pub fn id(&self) -> NetId {
        self.id
    }

    /// Every place, in id order, with its name, token type and token count as
    /// they were: [`Net::places`].
    pub fn places(&self) -> impl Iterator<Item = (PlaceId, PlaceInfo<'_>)> {
        places_of(&self.places, &self.groups)
    }

    /// Every arc on a quantitative place: [`Net::amount_arcs`].
    #[doc(hidden)]
    pub fn amount_arcs(&self) -> impl Iterator<Item = AmountArcInfo> + '_ {
        self.amount_arcs.iter().cloned()
    }

    /// The completion criteria the net declares: [`Net::completion_criteria`].
    pub fn completion_criteria(&self) -> &[crate::CompletionCriterion] {
        &self.criteria
    }

    /// The names of the net's groups, in declared order: [`Net::groups`].
    pub fn groups(&self) -> impl Iterator<Item = &str> {
        self.groups.iter().map(String::as_str)
    }

    /// Whether the net's definition declared it exposed: [`Net::is_exposed`].
    pub fn is_exposed(&self) -> bool {
        self.exposed
    }

    /// How the net breaks ties: [`Net::tie_break`].
    pub fn tie_break(&self) -> TieBreak {
        self.tie_break
    }

    /// The name of the net's selector, `None` for a net without one:
    /// [`Net::selector_name`].
    pub fn selector_name(&self) -> Option<&str> {
        self.selector.as_deref()
    }

    /// Every transition, in declaration order: [`Net::transitions`].
    ///
    /// The same [`TransitionInfo`] the net hands out, down to
    /// [`in_flight`](TransitionInfo::in_flight), which is what was airborne
    /// when the snapshot was taken.
    pub fn transitions(&self) -> impl Iterator<Item = (TransitionId, TransitionInfo<'_>)> {
        self.transitions.iter().enumerate().map(|(index, slot)| {
            // The index is where the id came from in the first place.
            let id = TransitionId::of(self.takes.family, index);
            let info = TransitionInfo {
                name: &slot.name,
                inputs: &slot.inputs,
                input_names: &slot.input_names,
                filters: &slot.filters,
                reaches: &slot.reaches,
                cancels_reserved: &slot.cancels_reserved,
                at_least: &slot.at_least,
                at_most: &slot.at_most,
                chosen_by_binding_function: &slot.chosen_by_binding_function,
                params: &slot.params,
                param_names: &slot.param_names,
                outputs: &slot.outputs,
                output_names: &slot.output_names,
                output_counts: &slot.output_counts,
                passes_on: &slot.passes_on,
                switched_on: slot.switched_on,
                in_flight: slot.in_flight,
                reserved: slot.reserved,
                auto_concurrency: slot.auto_concurrency,
                batch: slot.batch,
                per_thread: slot.per_thread,
                counts: slot.counts,
                group: group_name(&self.groups, slot.group),
                guard: slot.guard.as_ref(),
                binding_function: slot.binding_function.as_deref(),
                placement_function: slot.placement_function.as_deref(),
                priority: &slot.priority,
                runs: slot.runs,
                waits_for_launch: slot.waits_for_launch,
                real_time_limit: slot.real_time_limit,
                reads_external_state: slot.external.as_ref(),
                timing: slot.timing.as_ref(),
                net_time_deadline: slot.net_time_deadline.as_ref(),
                tries: slot.tries,
                wait_between_tries: slot.wait_between_tries.as_ref(),
                switched_off_when_failed: slot.switched_off_when_failed,
            };
            (id, info)
        })
    }

    /// Every arc, as it was: [`Net::arcs`], in the same order
    /// (transition by transition, inputs and then outputs).
    pub fn arcs(&self) -> impl Iterator<Item = ArcInfo> {
        arcs_of(self.transitions())
    }

    /// The shape of the net, owned: [`Net::topology`], and equal to it for
    /// the same net.
    pub fn topology(&self) -> Topology {
        Topology::from_read_api(
            self.places(),
            self.transitions(),
            self.arcs(),
            &self.criteria,
            self.groups(),
            (self.tie_break, self.selector.clone()),
            self.topology_counter,
        )
    }

    /// The id of the place with this name: [`Net::place_named`].
    pub fn place_named(&self, name: &str) -> Option<PlaceId> {
        place_named_in(&self.places, name)
    }

    /// The id of the transition with this name: [`Net::transition_named`].
    pub fn transition_named(&self, name: &str) -> Option<TransitionId> {
        self.transitions
            .iter()
            .position(|slot| slot.name == name)
            .map(|index| TransitionId::of(self.takes.family, index))
    }

    /// The level of a quantitative place as it stood when the snapshot was
    /// taken; see [`Net::level`]. A subnet's own is read in
    /// [`subnet`](Snapshot::subnet).
    ///
    /// # Panics
    ///
    /// If `place` does not belong to the net the snapshot is of, as
    /// [`Net::level`] does.
    pub fn level<Q: Quantity>(&self, place: QuantityRef<Q>) -> Level<Q> {
        level_in(&self.places, (self.id, &self.takes), place)
    }

    /// The level of the place with this id, where it is a quantitative one.
    /// Hidden: for the drawings, as [`Net::any_level`] is.
    #[doc(hidden)]
    pub fn any_level(&self, place: PlaceId) -> Option<AnyLevel> {
        any_level_in(&self.places, place)
    }

    /// How many tokens a place held: [`Net::count`].
    pub fn count(&self, place: PlaceId) -> usize {
        count_in(&self.places, place)
    }

    /// The tokens of a place, oldest first: [`Net::tokens`].
    pub fn tokens(&self, place: PlaceId) -> impl Iterator<Item = (TokenId, &dyn Any)> {
        tokens_in(&self.places, place)
    }

    /// One token of a place, downcast to `T`: [`Net::token`].
    pub fn token<T: 'static>(&self, place: PlaceId, token: TokenId) -> Option<&T> {
        token_in::<T>(&self.places, place, token)
    }

    /// One token rendered with its type's `Debug`: [`Net::label`].
    ///
    /// Truncated to the net's own
    /// [`label_limit`](Net::label_limit), which the snapshot carried along so
    /// that a label reads the same either side of the copy.
    pub fn label(&self, place: PlaceId, token: TokenId) -> Option<String> {
        label_in(&self.places, place, token, self.label_limit)
    }

    /// One token rendered with its type's `Debug`, untruncated: [`Net::debug`].
    pub fn debug(&self, place: PlaceId, token: TokenId) -> Option<String> {
        debug_in(&self.places, place, token)
    }

    /// One token as JSON, or why it has none: [`Net::json`], for a place
    /// marked [`serializable`](crate::NetBuilder::serializable).
    #[cfg(feature = "serde")]
    pub fn json(
        &self,
        place: PlaceId,
        token: TokenId,
    ) -> Option<Result<serde_json::Value, crate::NoJsonForm>> {
        json_in(&self.places, place, token)
    }

    /// The inner nets of one token of a nested place, as they were:
    /// [`Net::nested`]. Read-only, as everything on a snapshot is.
    ///
    /// They are the duplicates [`Net::snapshot`] made of the live ones, so they
    /// have their own [`NetId`]s; their markings, parameters
    /// and switches are the live nets' at that moment. Without the `serde`
    /// feature a net with a nested place cannot be snapshotted, and this is
    /// always `None`.
    pub fn nested(&self, place: PlaceId, token: TokenId) -> Option<Vec<(&str, &Net)>> {
        nested_in(&self.places, place, token)
    }

    /// The subnet of a subnet place, as it was: [`Net::subnet`], as a
    /// snapshot of its own, taken at the same moment. `None` for a place
    /// that held no subnet, or that the net does not have.
    ///
    /// Its id, ids and counters are the live subnet's, so a port reads the
    /// same tokens under the same ids from it as from this snapshot's place
    /// for the port.
    ///
    /// ```
    /// use petritype::NetBuilder;
    ///
    /// let mut b = NetBuilder::new();
    /// let lobby = b.place::<String>("Lobby");
    /// b.port(lobby);
    /// let level = b.build()?;
    ///
    /// let mut b = NetBuilder::new();
    /// let level_3 = b.subnet_place("Level 3", level);
    /// let door = b.port_of::<String>(level_3, "Lobby");
    /// b.exposed(); // so that the program may put a hero at the door
    /// let mut world = b.build()?;
    /// let ada = world.put(door, "Ada".to_owned());
    ///
    /// let taken = world.snapshot()?;
    /// world.put(door, "Bram".to_owned());
    /// let inside = taken.subnet(level_3.id()).expect("a subnet place");
    /// assert_eq!(inside.tokens(lobby.id()).map(|(id, _)| id).collect::<Vec<_>>(), [ada]);
    /// assert_eq!(taken.count(door.id()), 1, "the same moment, from outside");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn subnet(&self, place: PlaceId) -> Option<&Snapshot> {
        self.subnets
            .iter()
            .find(|(at, _)| *at == place)
            .map(|(_, subnet)| subnet)
    }

    /// One token's keys, as they were: [`Net::keys`].
    pub fn keys(&self, place: PlaceId, token: TokenId) -> Option<Keys> {
        keys_in(&self.places, place, token)
    }

    /// Every token `query` kept, in place order then token order:
    /// [`Net::query`], and the same answer for the same moment.
    ///
    /// A snapshot carries no index, so this reads every place the query
    /// covers; a parameter a filter names is read as it was.
    ///
    /// # Errors
    ///
    /// As for [`Net::query`].
    pub fn query(&self, query: &Query) -> Result<Vec<Match>, NetError> {
        query_scan(&self.places, &self.params, self.label_limit, query)
    }

    /// The tokens `query` kept, as ids: [`Net::query_ids`], by reading
    /// every place the query covers.
    ///
    /// # Errors
    ///
    /// As for [`query`](Snapshot::query).
    pub fn query_ids(&self, query: &Query) -> Result<Vec<(PlaceId, TokenId)>, NetError> {
        query_ids_scan(&self.places, &self.params, query)
    }

    /// The distinct values of a key, in order of first appearance:
    /// [`Net::distinct_values`], by reading every place asked about.
    pub fn distinct_values(&self, key: &str, places: Option<&[PlaceId]>) -> Vec<KeyValue> {
        distinct_scan(&self.places, key, places)
    }

    /// Whether `query` kept one token: [`Net::matches`].
    ///
    /// # Errors
    ///
    /// As for [`Net::matches`].
    pub fn matches(&self, query: &Query, place: PlaceId, token: TokenId) -> Result<bool, NetError> {
        check_query(&self.places, &self.params, query)?;
        Ok(matches_in(&self.places, &self.params, query, place, token))
    }

    /// The maximum number of characters [`label`](Snapshot::label) returns:
    /// [`Net::label_limit`].
    pub fn label_limit(&self) -> usize {
        self.label_limit
    }

    /// Whether a transition's switch was on: [`Net::is_switched_on`]. An unknown
    /// id is not switched on.
    pub fn is_switched_on(&self, transition: TransitionId) -> bool {
        self.transitions
            .get(transition.0 as usize)
            .is_some_and(|slot| slot.switched_on)
    }

    /// Whether a firing of a transition was in flight:
    /// [`Net::is_in_flight`]. An unknown id is not in flight.
    pub fn is_in_flight(&self, transition: TransitionId) -> bool {
        self.transitions
            .get(transition.0 as usize)
            .is_some_and(|slot| slot.in_flight)
    }

    /// Every transition that was in flight, in declaration order:
    /// [`Net::in_flight`].
    pub fn in_flight(&self) -> Vec<TransitionId> {
        self.transitions
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.in_flight)
            .map(|(index, _)| TransitionId::of(self.takes.family, index))
            .collect()
    }

    /// The value the parameter named `name` had, if it is of type `T`:
    /// [`Net::param`].
    ///
    /// The snapshot owns its own copy, so a later
    /// [`set_param`](Net::set_param) on the net does not reach it.
    pub fn param<T: 'static>(&self, name: &str) -> Option<&T> {
        param_of::<T>(&self.params, name)
    }

    /// The net's [`topology_counter`](Net::topology_counter) at that moment.
    pub fn topology_counter(&self) -> u64 {
        self.topology_counter
    }

    /// The net's [`state_counter`](Net::state_counter) at that moment, which
    /// is what says *which* moment this is, and what a view compares against
    /// to know whether it needs to redraw.
    pub fn state_counter(&self) -> u64 {
        self.state_counter
    }

    /// The net's [`counts`](Net::counts) at that moment: its
    /// transitions' added up.
    pub fn counts(&self) -> Counts {
        self.transitions
            .iter()
            .fold(Counts::default(), |sum, slot| sum.plus(slot.counts))
    }

    /// One transition's counts at that moment:
    /// [`Net::transition_counts`]. An unknown id counts zero.
    pub fn transition_counts(&self, transition: TransitionId) -> Counts {
        self.transitions
            .get(transition.0 as usize)
            .map_or_else(Counts::default, |slot| slot.counts)
    }
}

/// Cloning re-clones every token through its place's recorded cloner, and
/// every parameter through its own: the copy is as independent of this
/// snapshot as this snapshot is of the net. A nested place, whose tokens
/// were duplicated rather than cloned, is shared between the two instead of
/// duplicated again (a duplicate is fallible and `clone` is not), which no reader
/// can tell apart, since a snapshot is never written to.
impl Clone for Snapshot {
    fn clone(&self) -> Self {
        Snapshot {
            id: self.id,
            takes: self.takes,
            places: self
                .places
                .iter()
                .map(|slot| match slot.try_clone() {
                    Some(copy) => Arc::new(copy),
                    None => Arc::clone(slot),
                })
                .collect(),
            subnets: self.subnets.clone(),
            amount_arcs: self.amount_arcs.clone(),
            transitions: self
                .transitions
                .iter()
                .map(|slot| SnapshotTransition {
                    name: slot.name.clone(),
                    inputs: slot.inputs.clone(),
                    input_names: slot.input_names.clone(),
                    filters: slot.filters.clone(),
                    reaches: slot.reaches.clone(),
                    cancels_reserved: slot.cancels_reserved.clone(),
                    at_least: slot.at_least.clone(),
                    at_most: slot.at_most.clone(),
                    chosen_by_binding_function: slot.chosen_by_binding_function.clone(),
                    params: slot.params.clone(),
                    param_names: slot.param_names.clone(),
                    outputs: slot.outputs.clone(),
                    output_names: slot.output_names.clone(),
                    output_counts: slot.output_counts.clone(),
                    passes_on: slot.passes_on.clone(),
                    switched_on: slot.switched_on,
                    in_flight: slot.in_flight,
                    reserved: slot.reserved,
                    auto_concurrency: slot.auto_concurrency,
                    batch: slot.batch,
                    per_thread: slot.per_thread,
                    counts: slot.counts,
                    group: slot.group,
                    guard: slot.guard.clone(),
                    binding_function: slot.binding_function.clone(),
                    placement_function: slot.placement_function.clone(),
                    priority: slot.priority.clone(),
                    runs: slot.runs,
                    waits_for_launch: slot.waits_for_launch,
                    real_time_limit: slot.real_time_limit,
                    external: slot.external.clone(),
                    timing: slot.timing.clone(),
                    net_time_deadline: slot.net_time_deadline.clone(),
                    tries: slot.tries,
                    wait_between_tries: slot.wait_between_tries.clone(),
                    switched_off_when_failed: slot.switched_off_when_failed,
                })
                .collect(),
            criteria: self.criteria.clone(),
            groups: self.groups.clone(),
            exposed: self.exposed,
            tie_break: self.tie_break,
            selector: self.selector.clone(),
            params: self.params.clone(),
            label_limit: self.label_limit,
            topology_counter: self.topology_counter,
            state_counter: self.state_counter,
        }
    }
}

impl fmt::Debug for Snapshot {
    /// Place names with their counts, transition names, parameter type names
    /// and the counters. Never a token's contents (there may be thousands),
    /// and never a parameter's value, which has no `Debug` to print.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Snapshot")
            .field("id", &self.id)
            .field(
                "places",
                &self
                    .places
                    .iter()
                    .map(|slot| (slot.meta.name.as_str(), slot.tokens.len()))
                    .collect::<Vec<_>>(),
            )
            .field("subnets", &self.subnets)
            .field(
                "transitions",
                &self
                    .transitions
                    .iter()
                    .map(|slot| slot.name.as_str())
                    .collect::<Vec<_>>(),
            )
            .field("groups", &self.groups)
            .field("exposed", &self.exposed)
            .field("params", &self.params)
            .field("state_counter", &self.state_counter)
            .field("topology_counter", &self.topology_counter)
            .field("counts", &self.counts())
            .finish()
    }
}

impl fmt::Debug for SnapshotTransition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SnapshotTransition")
            .field("name", &self.name)
            .field("inputs", &self.inputs)
            .field("filters", &self.filters)
            .field("reaches", &self.reaches)
            .field("cancels_reserved", &self.cancels_reserved)
            .field("params", &self.params)
            .field("outputs", &self.outputs)
            .field("switched_on", &self.switched_on)
            .field("in_flight", &self.in_flight)
            .field("counts", &self.counts)
            .field("group", &self.group)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use crate::{Lent, NetBuilder, Snapshot, TakeArc};

    /// The whole point of the type: it can be handed to another thread and
    /// shared there.
    #[test]
    fn a_snapshot_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Snapshot>();
    }

    #[test]
    fn a_snapshot_is_independent_of_the_net_it_came_from() {
        let mut b = NetBuilder::new();
        let inbox = b.place::<u32>("Inbox");
        let out = b.place::<u32>("Out");
        b.port(inbox);
        b.seed(inbox, [1]);
        b.transition(
            "Copy",
            (TakeArc::new(inbox).named("inbox"),),
            (out.named("out").passing_on("inbox"),),
            |n: Lent<u32>| (n.pass_on(),),
        );
        let mut net = b.build().expect("a one-transition net");

        let taken = net.snapshot().expect("every place can clone");
        net.put(inbox, 2);

        assert_eq!(taken.count(inbox.id()), 1);
        assert_eq!(net.count(inbox.id()), 2);
        assert_eq!(taken.state_counter(), 0);
        assert_eq!(net.state_counter(), 1);
    }
}
