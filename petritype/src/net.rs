//! The net itself: token storage, the read API and external input.
//!
//! Firing is the other half of `Net`, and lives in [`crate::firing`]: which
//! transitions could fire, which one does, and what one firing changes.

use std::any::{Any, TypeId, type_name};
use std::borrow::Borrow;
use std::fmt;
use std::sync::Arc;

use crate::arc::ArcInfo;
use crate::encapsulated::{ADD, PUT, REMOVE, REPLACE, SET, TAKE};
use crate::error::NetError;
use crate::event::Event;
use crate::firing::{ThreadStarter, TieBreak};
use crate::ids::{FiringId, NetId, PlaceId, PlaceRef, TokenId, TransitionId, foreign_place};
use crate::index::KeyIndex;
use crate::keys::KeyInfo;
use crate::nested::Stepping;
use crate::param::{ParamSlot, param_of, param_slot_index};
use crate::place::{ErasedToken, KeptKeys, PlaceSlot, Window, erase_all, is_read};
use crate::priority::Selector;
use crate::said::{NetMention, Said};
use crate::style::{PlaceStyle, Style};
use crate::topology::Topology;
use crate::transition::{Counts, TransitionInfo, TransitionSlot};

/// One entry of a net's log: an event, and beside a
/// [`Failed`](Event::Failed), a [`TryFailed`](Event::TryFailed) or a
/// [`FunctionReturned`](Event::FunctionReturned) what its error said, when
/// it is the library's.
pub(crate) type Logged = (Event, Option<Box<Said>>);

/// The error text of the [`Failed`](Event::Failed),
/// [`TryFailed`](Event::TryFailed) or
/// [`FunctionReturned`](Event::FunctionReturned) that `event` is, or wraps
/// at any depth.
fn failure_error(event: &mut Event) -> Option<&mut String> {
    match event {
        Event::Failed { error, .. } | Event::TryFailed { error, .. } => Some(error),
        Event::FunctionReturned { error, .. } => error.as_mut(),
        Event::Nested { event, .. } | Event::Subnet { event, .. } => failure_error(event),
        _ => None,
    }
}

/// A built net: places, their tokens, and what observes it.
///
/// A net is created by [`NetBuilder::build`](crate::NetBuilder::build) and
/// changed only through `&mut self` methods, so there is exactly one writer at
/// a time. A view reads the marking with [`places`](Net::places) /
/// [`tokens`](Net::tokens) / [`label`](Net::label) and follows changes with
/// an observer ([`observe`](Net::observe)), called at each, or with the
/// record it asked the net to keep ([`record_events`](Net::record_events)),
/// which [`drain_events`](Net::drain_events) reads.
pub struct Net {
    /// Stamped into every [`PlaceRef`] this net's builder handed out, and
    /// compared before any of them is used as an index.
    pub(crate) id: NetId,
    /// Indexed by [`PlaceId`]; ids are never reused, so this vector only grows.
    pub(crate) places: Vec<PlaceSlot>,
    /// Indexed by [`TransitionId`], in declaration order.
    pub(crate) transitions: Vec<TransitionSlot>,
    /// The parameters, one per name, in the order they were given (DESIGN
    /// §10).
    ///
    /// A short linear list rather than a map: a net has a handful of
    /// parameters at most. It never grows or shrinks after
    /// [`build`](crate::NetBuilder::build): only the values are replaced,
    /// by [`set_param`](Net::set_param).
    pub(crate) params: Vec<ParamSlot>,
    /// The id the next token will get. Monotonic for the life of the net.
    pub(crate) next_token_id: u64,
    /// The id the next firing launched here gets: what its events carry and
    /// a loan's [`PassOn`](crate::PassOn) names it by. Never reused; carried
    /// over to a net rebuilt in this one's place by
    /// [`continue_firing_ids`](Net::continue_firing_ids).
    pub(crate) next_firing: FiringId,
    /// Bumped by connectivity changes only. Nothing in this version bumps it.
    pub(crate) topology_counter: u64,
    /// Bumped once per state-changing event.
    pub(crate) state_counter: u64,
    /// How the net chooses among the firable transitions that can launch,
    /// or `None` for the tie-break. Set when the net is built,
    /// [`NetBuilder::selector`](crate::NetBuilder::selector).
    pub(crate) selector: Option<Selector>,
    /// How the net breaks ties among what it would offer a selector, when
    /// it has none. Set when the net is built,
    /// [`NetBuilder::tie_break`](crate::NetBuilder::tie_break).
    pub(crate) tie_break: TieBreak,
    /// The clock of the tree this net is in, and whether it is the
    /// outermost net, whose clock it is: made from the builder's setting,
    /// taken from the net around as the net enters it, and copied by a
    /// duplicate (see [`clock`](crate::clock)).
    pub(crate) clock: crate::clock::NetClock,
    /// What starts the thread a launch of this net hands a transition
    /// function to that is not inline: the library's own, but in the
    /// library's own tests, which set another with
    /// `Net::set_thread_starter`.
    pub(crate) thread_starter: ThreadStarter,
    /// What the net calls on a transition function's thread when the
    /// function of a firing it launched returns
    /// ([`wake_on_return`](Net::wake_on_return)). In memory only: never
    /// saved, duplicated or copied.
    pub(crate) wake: Option<crate::firing::Wake>,
    /// The wake of the tree, while a scope has lent this net: what a
    /// transition function launched here calls when it returns where this
    /// net has no [`wake`](Net::wake) of its own. A
    /// [`Weak`](std::sync::Weak) to what the scope keeps, which lapses when
    /// it ends, as [`around`](Net::around) does; a function launched
    /// meanwhile keeps the wake itself. Never saved, duplicated or copied.
    pub(crate) wake_lent: Option<std::sync::Weak<dyn Fn() + Send + Sync>>,
    /// The tie-break's last choice taken to be fired: the cursor of
    /// [`TieBreak::RoundRobin`], moved by each choice of the net's own. In
    /// memory only: never saved or duplicated.
    pub(crate) last_pick: Option<TransitionId>,
    /// The member of this net's ring that took the last turn in it: this
    /// net's own id, or the nested id of a net in a take-turns place
    /// ([`Stepping`]). In memory only: never saved or duplicated.
    pub(crate) ring_cursor: Option<NetId>,
    /// The nets this net's transitions hold still, each with the transition
    /// that holds it, firable and waiting: set at each choice of this
    /// net, an unnamed `fire`, a `step` or a step of a run, and kept until
    /// the next. In memory only.
    pub(crate) holds: Vec<(TransitionId, NetId)>,
    /// What holds this net, or a net inside it, still, while a scope of a
    /// net around lends it: a [`Weak`](std::sync::Weak) to what the scope
    /// keeps, which lapses when it ends, as [`around`](Net::around) does.
    /// Never saved, duplicated or copied.
    pub(crate) held_still: Option<std::sync::Weak<crate::encapsulated::HeldStill>>,
    /// Whether the author declared the net safe to rebuild as a reset. See
    /// [`is_resettable`](Net::is_resettable).
    pub(crate) resettable: bool,
    /// Whether the definition declared the net exposed
    /// ([`NetBuilder::exposed`](crate::NetBuilder::exposed)): part of the
    /// definition, never saved. See [`is_exposed`](Net::is_exposed).
    pub(crate) exposed: bool,
    /// The mark of the firing whose transition function holds this net, if
    /// one does: a [`Weak`](std::sync::Weak) to that firing's hold, which
    /// lapses when the function has returned and the firing lands or is
    /// dropped, and what the function may write here (DESIGN §6.9). Never
    /// saved, duplicated or copied.
    pub(crate) held: Option<crate::encapsulated::Mark>,
    /// The nearest encapsulated net around this one, while a
    /// [`nested_scope`](Net::nested_scope) or
    /// [`subnet_scope`](Net::subnet_scope) has lent it from inside one: a
    /// [`Weak`](std::sync::Weak) to what that scope keeps of it, which
    /// lapses when the scope ends, however it ends (DESIGN §6.9). Never
    /// saved, duplicated or copied.
    pub(crate) shield: Option<std::sync::Weak<crate::encapsulated::Shield>>,
    /// True while [`press`](Net::press) applies the command of one of this
    /// net's own controls, which is inside the net and writes where it
    /// likes.
    pub(crate) inside: bool,
    /// The functions the engine abandoned in this net's own firings, not
    /// yet found returned, in the order they were abandoned
    /// ([`abandoned`](Net::abandoned)). Never saved, duplicated or copied.
    pub(crate) abandoned: Vec<crate::transition::AbandonedFunction>,
    /// The failed firings of this net whose transition function's thread
    /// had not let go of them, not yet found done, in the order they
    /// failed. Never saved, duplicated or copied.
    pub(crate) unreleased: Vec<crate::transition::Unreleased>,
    /// The tries of async functions whose loans were still out when the
    /// net was done with them, not yet found all back. Never saved,
    /// duplicated or copied.
    pub(crate) loaned: Vec<crate::transition::Loaned>,
    /// The functions abandoned in a net this one replaced, which still keep
    /// it from launching ([`continue_abandoned`](Net::continue_abandoned)).
    /// Never saved, duplicated or copied.
    pub(crate) elsewhere: Vec<crate::firing::Elsewhere>,
    /// The functions abandoned in the nets around this one, while a scope
    /// has lent it: a [`Weak`](std::sync::Weak) to what the scope keeps,
    /// which lapses when it ends, as [`shield`](Net::shield) does. Never
    /// saved, duplicated or copied.
    pub(crate) around: Option<std::sync::Weak<Vec<crate::firing::Elsewhere>>>,
    /// Maximum number of characters in a [`label`](Net::label).
    pub(crate) label_limit: usize,
    /// Its observers, its record of events, and what the nets around lend
    /// it while they reach into it (see [`observe`](crate::observe)). Never
    /// saved, duplicated or copied.
    pub(crate) observation: crate::observe::Observation,
    /// The controls the builder declared, in declaration order (see the
    /// [`control`](crate::control) module). Never saved: a net rebuilt from
    /// its template declares them again.
    pub(crate) controls: Vec<crate::control::Control>,
    /// The names of the groups the builder declared, in declared order (see
    /// [`groups`](Net::groups)). Part of the definition, never saved: a net
    /// rebuilt from its template declares them again.
    pub(crate) groups: Vec<String>,
    /// Per key name, per value, the tokens that hold it: what
    /// [`query`](Net::query) starts from (DESIGN §8.3). Kept in step by every
    /// method that moves or changes a token, never saved.
    pub(crate) index: KeyIndex,
    /// The keys the call under way is to work out as it ends, of tokens
    /// whose nets it changed ([`one_call`](Net::one_call)). Never saved,
    /// duplicated or copied.
    pub(crate) keys_due: crate::one_call::KeysDue,
    /// The firings the last fire, step, launch, wait, catch-up or cancel asked
    /// of this net launched, a later try among them, and that failed, where that call failed too
    /// ([`failed_beside_call_error`](Net::failed_beside_call_error)). In
    /// memory only: never saved, duplicated or copied.
    pub(crate) failed_beside: Vec<crate::FiringFailed>,
    /// What the last fire, step, launch or cancel asked of this net did
    /// itself, where it failed ([`take_own_change`](Net::take_own_change)).
    /// In memory only, as `failed_beside` is.
    pub(crate) own_change: crate::firing::OwnChange,
    /// The firing that landed last, or is landing, and the real time its
    /// transition function took ([`function_took`](Net::function_took)).
    pub(crate) landing_took: Option<(FiringId, std::time::Duration)>,
    /// Per transition, what the net last worked out of it, and what tells
    /// it which of that a change reaches (see [`kept`](crate::kept)). Never
    /// saved, duplicated or copied.
    pub(crate) kept: crate::kept::Kept,
    /// Whether one of this net's own places holds nets, a nested place or a
    /// subnet place, whatever its stepping rule: what a deep step walks.
    /// Fixed at build, as the places are, so a flat net's deep step is its
    /// own step and nothing more.
    pub(crate) holds_nets: bool,
    /// The entries with no most of the reaches of the net around's arcs
    /// that take from this net's ports, for the check on a net arriving at
    /// a port ([`admit_reach`](Net::admit_reach)). Filled as the net around
    /// is built, for the subnet's whole life there; empty for a net that is
    /// no subnet.
    pub(crate) reached_around: Vec<crate::reach::ReachedAround>,
    /// Whether this is a stand-in ([`Net::stand_in`]), which a firing
    /// swaps for the real net of a token carried on.
    pub(crate) stand_in: bool,
    /// The template that built this net, if one did: what lets it be saved
    /// and [duplicated](Net::duplicate) (DESIGN §6.6). Set by
    /// [`Templates::build`](crate::Templates::build), never by the builder.
    #[cfg(feature = "serde")]
    pub(crate) stamp: Option<crate::template::Stamp>,
    /// The registry this net's nested tokens are restored from, in scope
    /// wherever the net decodes tokens.
    #[cfg(feature = "serde")]
    pub(crate) templates: crate::template::Templates,
}

/// The stand-in name for an id that indexes nothing, in the message of an
/// error that carries both a name and an id.
///
/// Unreachable in practice (an id only reaches an error message after the
/// net has established that it is one of its own), and written like the
/// engine's other stand-ins (`"<erased>"` for a type a `dyn Any` cannot name)
/// so that a reader can tell at a glance that it is not a name an author
/// wrote.
pub(crate) const UNKNOWN_NAME: &str = "<unknown>";

/// A view of one place, for building and refreshing a diagram.
///
/// Returned by value from [`Net::places`]: the net stores the pieces (a name,
/// a type name, a queue) and this struct is assembled on demand rather than
/// kept alongside them, so the count can never go stale. The name is borrowed
/// from the net, so nothing is allocated.
///
/// # Subnet places and ports
///
/// A [subnet place](crate::NetBuilder::subnet_place) is listed as a place
/// with [`subnet`](PlaceInfo::subnet) set, a count of zero and the type name
/// `"<subnet>"`: it holds a net, which [`Net::subnet`] reads, and no tokens.
/// Right after it come the places this net has for the subnet's ports, one
/// each, in the subnet's declaration order, each with
/// [`port_of`](PlaceInfo::port_of) naming the subnet place. A port's entry
/// has the port's own name, type, keys and style, and its count is the
/// port's, the same seen from either net. Names are unique among a net's
/// own places and among the ports of one subnet place, so a port is named
/// by the pair, its subnet place and its name. In the subnet's own
/// [`places`](Net::places) the port is an ordinary place with
/// [`port`](PlaceInfo::port) set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct PlaceInfo<'a> {
    /// The place's name: unique among the net's own places, or, for a port
    /// of a subnet place, the port's name, unique among that subnet place's
    /// ports.
    pub name: &'a str,
    /// The Rust type of the tokens this place holds,
    /// `std::any::type_name::<T>()`; `"<subnet>"` for a subnet place.
    pub type_name: &'static str,
    /// How many tokens the place holds right now.
    pub count: usize,
    /// Whether the place was marked serializable in the builder, with
    /// `NetBuilder::serializable` (a `serde` feature method, so not linked
    /// here: the link would dangle without the feature).
    ///
    /// That mark is what decides whether the place's tokens have a JSON view
    /// (`Net::json`) and can be injected from JSON (`Command::from_json`).
    /// The field is always present, so a reader need not be feature-gated
    /// itself, and it is always `false` without the `serde` feature, which is
    /// the only way to mark a place.
    pub serializable: bool,
    /// Whether the place was declared with
    /// [`NetBuilder::place_nested`](crate::NetBuilder::place_nested): its
    /// tokens carry nets of their own, which [`Net::nested`] reads and
    /// an unnamed [`Net::fire`] runs. A renderer may badge such a place, or offer
    /// to open a token.
    pub nested: bool,
    /// How the nets the place holds take their turns beside this net
    /// ([`Stepping`]), as [`Net::stepping`] reads it: inner first, take
    /// turns, outer first or passive. `Some` exactly for a place that holds
    /// nets this net steps: a `nested` place, or a subnet place
    /// ([`NetBuilder::subnet_place`](crate::NetBuilder::subnet_place)). A
    /// place that holds no nets has no rule, and nor does a port of a
    /// subnet place, whose rule is its subnet's.
    pub stepping: Option<Stepping>,
    /// The keys the place derives from each of its tokens, each with its
    /// kind ([`KeyInfo`]), in the order
    /// [`NetBuilder::key`](crate::NetBuilder::key) declared them; empty for
    /// a place without keys. What a viewer lists in a filter bar, before any
    /// token is there to ask. Borrowed from the net, so that `PlaceInfo`
    /// stays `Copy`.
    pub keys: &'a [KeyInfo],
    /// How the place itself is drawn, as declared with
    /// [`NetBuilder::place_style`](crate::NetBuilder::place_style); `None`
    /// for a place drawn as any other. A rule the viewer evaluates (see the
    /// [`style`](crate::style) module).
    pub style: Option<PlaceStyle>,
    /// Whether the place is a subnet place
    /// ([`NetBuilder::subnet_place`](crate::NetBuilder::subnet_place)): it
    /// holds a net of its own, which [`Net::subnet`] reads, and no tokens.
    pub subnet: bool,
    /// Whether this net's definition marked the place a port
    /// ([`NetBuilder::port`](crate::NetBuilder::port)), for a net around
    /// this one to reach through a subnet place: the place seen from
    /// inside.
    pub port: bool,
    /// For the place this net has for a port of one of its subnet places,
    /// that subnet place: the port seen from outside. `None` for every
    /// other place. Its tokens are the port's, and what it is beyond them
    /// is said by the subnet's definition.
    pub port_of: Option<PlaceId>,
    /// The name of the group the place is in, as
    /// [`NetBuilder::in_group`](crate::NetBuilder::in_group) put it there,
    /// or `None` for a place in no group. A subnet place may be in one; the
    /// place this net has for a port is in none, since it is drawn in its
    /// subnet place's box. Only drawings read it: being in a group changes
    /// nothing about how the net runs.
    pub group: Option<&'a str>,
    /// The most tokens the place may hold, as
    /// [`NetBuilder::capacity`](crate::NetBuilder::capacity) declared it,
    /// or `None` for a place with no limit; a port's own, seen from either
    /// net. What it holds against it is [`Net::holding`].
    pub capacity: Option<u32>,
    /// The fewest a token may leave behind in the place, as
    /// [`NetBuilder::minimum`](crate::NetBuilder::minimum) declared it: 0
    /// unless declared.
    pub minimum: u32,
}

impl Net {
    /// A stand-in: an empty net that holds the place of a real one in a
    /// token a transition function carries on
    /// ([`Lent::carry_on`](crate::Lent::carry_on)), which the engine swaps
    /// for the real net as the firing lands. Anywhere else, in a new token
    /// a firing makes or puts into a port, it fails the firing
    /// ([`PassOnFault::StandIn`](crate::PassOnFault::StandIn)).
    pub fn stand_in() -> Net {
        let mut net = crate::NetBuilder::new()
            .build()
            .expect("an empty net builds");
        net.stand_in = true;
        net
    }

    /// Whether this is a [stand-in](Net::stand_in).
    pub(crate) fn is_stand_in(&self) -> bool {
        self.stand_in
    }

    // ----- read API -------------------------------------------------------

    /// This net's id, the one every [`PlaceRef`] it handed out carries.
    ///
    /// Two nets built from two builders never share an id, so a handle can
    /// always say which net it means. That is what makes composition, where
    /// an inner net is the transition function of an outer net's
    /// transition, safe to write.
    pub fn id(&self) -> NetId {
        self.id
    }

    /// Every place, in id order, with its name, token type and token count.
    ///
    /// ```
    /// # let mut b = petritype::NetBuilder::new();
    /// # let inbox = b.place::<u32>("Inbox");
    /// # b.seed(inbox, [1, 2]);
    /// # let net = b.build().unwrap();
    /// let names: Vec<_> = net.places().map(|(_, info)| info.name).collect();
    /// assert_eq!(names, ["Inbox"]);
    /// ```
    pub fn places(&self) -> impl Iterator<Item = (PlaceId, PlaceInfo<'_>)> {
        places_of(&self.places, &self.groups)
    }

    /// The names of the net's groups, in the order they were declared,
    /// which is the order drawings place them in.
    ///
    /// A group is a named set of places and transitions, declared with
    /// [`NetBuilder::group`](crate::NetBuilder::group), that only drawings
    /// read. Which nodes are in it is on each node:
    /// [`PlaceInfo::group`] and [`TransitionInfo::group`]. A subnet's
    /// groups are its own, read from
    /// [`subnet`](Net::subnet)`(place)?.groups()`.
    ///
    /// ```
    /// # use petritype::NetBuilder;
    /// let mut b = NetBuilder::new();
    /// let walk = b.group("Walk");
    /// let _eat = b.group("Eat");
    /// let trail = b.place::<u32>("Trail");
    /// b.in_group(walk, trail);
    /// let net = b.build()?;
    ///
    /// assert_eq!(net.groups().collect::<Vec<_>>(), ["Walk", "Eat"]);
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    pub fn groups(&self) -> impl Iterator<Item = &str> {
        self.groups.iter().map(String::as_str)
    }

    /// Every transition, in declaration order, with its name, its input
    /// arcs and its output places.
    ///
    /// ```
    /// # use petritype::{ArcKind, Count, Does, Lent, NetBuilder, TakeArc};
    /// # let mut b = NetBuilder::new();
    /// # let inbox = b.place::<u32>("Inbox");
    /// # let out = b.place::<u32>("Out");
    /// # b.transition("Double", (TakeArc::new(inbox).named("n"),), (out.named("doubled"),), |n: Lent<u32>| (*n * 2,));
    /// # let net = b.build().unwrap();
    /// let (id, info) = net.transitions().next().unwrap();
    /// assert_eq!(info.name, "Double");
    /// let take = ArcKind { does: Does::Take, count: Count::One };
    /// assert_eq!(info.inputs, [(inbox.id(), take)]);
    /// assert_eq!((info.input_names, info.output_names), (&["n".to_owned()][..], &["doubled".to_owned()][..]));
    /// assert!(info.params.is_empty(), "no parameters declared");
    /// assert_eq!(info.outputs, [out.id()]);
    /// assert!(info.switched_on, "the switch is on");
    /// assert!(!info.in_flight, "nothing has been launched");
    /// assert_eq!(net.transition_named("Double"), Some(id));
    /// ```
    pub fn transitions(&self) -> impl Iterator<Item = (TransitionId, TransitionInfo<'_>)> {
        self.transitions.iter().enumerate().map(|(index, slot)| {
            // The index is where the id came from in the first place.
            let id = TransitionId::of(self.id, index);
            let info = TransitionInfo {
                name: &slot.name,
                inputs: &slot.inputs,
                input_names: &slot.input_names,
                filters: &slot.filters,
                reaches: &slot.reaches,
                cancels_reserved: &slot.cancels_reserved,
                chosen_by_binding_function: &slot.chosen_by_binding_function,
                params: &slot.params,
                param_names: &slot.param_names,
                outputs: &slot.outputs,
                output_names: &slot.output_names,
                output_counts: &slot.output_counts,
                passes_on: &slot.passes_on,
                switched_on: slot.switched_on,
                in_flight: slot.in_flight(),
                reserved: slot.has_reserved(),
                auto_concurrency: slot.auto_concurrency,
                batch: slot.batch,
                per_thread: slot.per_thread,
                counts: slot.counts,
                group: group_name(&self.groups, slot.group),
                guard: slot.guard.as_ref(),
                binding_function: slot.binding_function.as_deref(),
                placement_function: slot.placement_function.as_ref().map(|(name, _)| &**name),
                priority: &slot.priority,
                runs: slot.runs(),
                waits_for_launch: slot.waits_for_launch,
                real_time_limit: slot.limit(),
                reads_external_state: slot.external.as_ref(),
                timing: slot.timing.as_ref(),
                net_time_deadline: slot.net_time_deadline.as_ref(),
                tries: slot.tries(),
                wait_between_tries: slot.wait_between_tries.as_ref(),
                switched_off_when_failed: slot.switches_off_when_failed(),
            };
            (id, info)
        })
    }

    /// Every arc of the net, as a diagram draws it: transition by
    /// transition in declaration order, each one's input arcs in
    /// declaration order and then its output arcs. A transition's
    /// consuming arcs are thus in the order its events' `consumed` names
    /// the tokens they take, arc by arc.
    ///
    /// The same wiring [`transitions`](Net::transitions) reports, one arc at
    /// a time and with both endpoints named, which is the form a layout or a
    /// DOT file is built from. It is topology, so it only changes when
    /// [`topology_counter`](Net::topology_counter) does: never in this
    /// version, where a net is wired once and then run.
    ///
    /// ```
    /// # use petritype::{ArcInfo, ArcKind, AtMost, Count, Does, Lent, NetBuilder, OutputCount, ReadArc, TakeArc};
    /// # #[derive(Debug, Clone)] struct Parcel { id: u32, weight: f32 }
    /// # #[derive(Debug, Clone)] struct Config { max_weight: f32 }
    /// # let mut b = NetBuilder::new();
    /// let inbox = b.place::<Parcel>("Inbox");
    /// let heavy = b.place::<Parcel>("Heavy");
    /// let config = b.place::<Config>("Config");
    /// let weigh = b
    ///     .transition(
    ///         "Weigh",
    ///         (TakeArc::new(inbox).named("parcel"), ReadArc::new(config).named("config")),
    ///         (heavy.named("heavy").passing_on("parcel").at_least(0),),
    ///         |parcel: Lent<Parcel>, config: &Config| {
    ///             (if parcel.weight > config.max_weight { Some(parcel.pass_on()) } else { None },)
    ///         },
    ///     )
    ///     .id();
    /// let net = b.build()?;
    ///
    /// let one = |does| ArcKind { does, count: Count::One };
    /// let input = |name: &str, place, kind| ArcInfo::Input {
    ///     name: name.to_owned(), place, transition: weigh, kind, filter: None, reaches: vec![],
    ///     cancels_reserved: false,
    /// };
    /// assert_eq!(
    ///     net.arcs().collect::<Vec<_>>(),
    ///     [
    ///         input("parcel", inbox.id(), one(Does::Take)),
    ///         input("config", config.id(), one(Does::Read)),
    ///         ArcInfo::Output {
    ///             name: "heavy".to_owned(),
    ///             transition: weigh,
    ///             place: heavy.id(),
    ///             count: OutputCount::Range { at_least: 0, at_most: AtMost::AsManyAs("parcel".to_owned()) },
    ///             passes_on: Some("parcel".to_owned()),
    ///         },
    ///     ],
    /// );
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    ///
    /// A place nothing reads or writes appears in no arc; it is still a
    /// node, and [`places`](Net::places) is where a diagram gets its nodes.
    /// An arc with a filter carries it in `filter`, which is `None` on
    /// every other input arc.
    pub fn arcs(&self) -> impl Iterator<Item = ArcInfo> {
        arcs_of(self.transitions())
    }

    /// The shape of the net, owned: its places, transitions and arcs, with
    /// no tokens and no switches. See [`Topology`].
    ///
    /// ```
    /// # use petritype::{Lent, NetBuilder, TakeArc};
    /// # let mut b = NetBuilder::new();
    /// # let inbox = b.place::<u32>("Inbox");
    /// # b.port(inbox);
    /// # let out = b.place::<u32>("Out");
    /// # b.transition("Double", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u32>| (*n * 2,));
    /// # let mut net = b.build()?;
    /// let shape = net.topology();
    /// net.put(inbox, 7);
    /// assert_eq!(net.topology(), shape, "tokens are state, not shape");
    /// assert_eq!(shape.places[1].name, "Out");
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    pub fn topology(&self) -> Topology {
        Topology::from_read_api(
            self.places(),
            self.transitions(),
            self.arcs(),
            self.groups(),
            (
                self.tie_break,
                self.selector
                    .as_ref()
                    .map(|selector| selector.name().to_owned()),
            ),
            self.topology_counter,
        )
    }

    /// The id of the transition with this name, if the net has one. Names are
    /// unique: [`build`](crate::NetBuilder::build) rejects duplicates.
    pub fn transition_named(&self, name: &str) -> Option<TransitionId> {
        self.transitions
            .iter()
            .position(|slot| slot.name == name)
            .map(|index| TransitionId::of(self.id, index))
    }

    /// The id of the place with this name, if the net has one. Names are
    /// unique: [`build`](crate::NetBuilder::build) rejects duplicates.
    pub fn place_named(&self, name: &str) -> Option<PlaceId> {
        place_named_in(&self.places, name)
    }

    /// A typed handle to the place with this name, if the net has one and it
    /// holds `T`; stamped with this net's id, exactly as the builder's own
    /// handle was.
    ///
    /// For code that holds a net it did not build: a transition function
    /// handed a token whose inner net it reaches into, which knows the
    /// inner places by name and type but was never given their handles. The
    /// type is checked by [`TypeId`], so a wrong guess is `None` rather
    /// than a handle that would panic later.
    ///
    /// ```
    /// # use petritype::NetBuilder;
    /// let mut b = NetBuilder::new();
    /// let door = b.place::<String>("Door");
    /// b.port(door);
    /// let mut net = b.build()?;
    ///
    /// let found = net.place_ref::<String>("Door").expect("a String place");
    /// assert_eq!(found, door, "the same handle the builder gave out");
    /// assert_eq!(net.place_ref::<u32>("Door"), None, "the wrong type");
    /// assert_eq!(net.place_ref::<String>("Roof"), None, "no such place");
    /// net.put(found, "Ada".to_owned());
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    pub fn place_ref<T: 'static>(&self, name: &str) -> Option<PlaceRef<T>> {
        let place = self.place_named(name)?;
        (self.places[place.0 as usize].meta.type_id == TypeId::of::<T>())
            .then(|| PlaceRef::new(self.id, place))
    }

    /// A typed handle to the port called `name` of the subnet place
    /// `subnet`, if this net has that subnet place, the subnet has that
    /// port and it holds `T`: the handle
    /// [`port_of`](crate::NetBuilder::port_of) gave out, stamped with this
    /// net's id.
    ///
    /// [`place_ref`](Net::place_ref) for a port, which a name alone cannot
    /// find: a port is named by its subnet place and its own name, and
    /// several subnet places may each have a port of the same name. The
    /// handle names this net's place for the port, whose tokens are the
    /// port's.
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
    /// let net = b.build()?;
    ///
    /// let subnet = net.place_named("Level 3").expect("a subnet place");
    /// assert_eq!(net.port_ref::<String>(subnet, "Lobby"), Some(door));
    /// assert_eq!(net.port_ref::<u32>(subnet, "Lobby"), None, "the wrong type");
    /// assert_eq!(net.port_ref::<String>(subnet, "Arena"), None, "no such port");
    /// assert_eq!(net.place_named("Lobby"), None, "a port is not named by its name alone");
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    pub fn port_ref<T: 'static>(&self, subnet: PlaceId, name: &str) -> Option<PlaceRef<T>> {
        let index = self.places.iter().position(|slot| {
            slot.meta
                .window
                .is_some_and(|window| window.subnet == subnet)
                && slot.meta.name == name
        })?;
        (self.places[index].meta.type_id == TypeId::of::<T>())
            .then(|| PlaceRef::new(self.id, PlaceId(index as u32)))
    }

    /// How many tokens a place holds. An unknown place counts zero.
    pub fn count(&self, place: PlaceId) -> usize {
        count_in(&self.places, place)
    }

    /// The tokens of a place, oldest first: the order in which they will be
    /// consumed.
    ///
    /// The values are erased; use [`token`](Net::token) when the concrete type
    /// is known, [`label`](Net::label) for a rendering, or downcast the
    /// `&dyn Any` yourself. An unknown place yields nothing.
    pub fn tokens(&self, place: PlaceId) -> impl Iterator<Item = (TokenId, &dyn Any)> {
        tokens_in(&self.places, place)
    }

    /// One token of a place, downcast to `T`.
    ///
    /// `None` if the place or the token does not exist, or if the place holds
    /// some other type. The typed API cannot produce that last case, but a
    /// widget that was told a type by a human can ask for the wrong one.
    pub fn token<T: 'static>(&self, place: PlaceId, token: TokenId) -> Option<&T> {
        token_in::<T>(&self.places, place, token)
    }

    /// A token rendered with its type's `Debug`, for a diagram.
    ///
    /// Truncated to [`label_limit`](Net::label_limit) characters, on a
    /// character boundary, with `"..."` appended when anything was cut.
    /// `None` if the place or the token does not exist.
    pub fn label(&self, place: PlaceId, token: TokenId) -> Option<String> {
        label_in(&self.places, place, token, self.label_limit)
    }

    /// A token rendered with its type's `Debug`, untruncated: the text
    /// [`label`](Net::label) is cut from.
    ///
    /// For a reader that applies a limit of its own, such as a wire format
    /// with a cap the net's author never chose, or an inspector showing one
    /// token in full. `None` if the place or the token does not exist.
    pub fn debug(&self, place: PlaceId, token: TokenId) -> Option<String> {
        debug_in(&self.places, place, token)
    }

    /// What a token looks like: its place's style function, as declared with
    /// [`NetBuilder::style`](crate::NetBuilder::style) or
    /// [`styled`](crate::NetBuilder::styled), applied to it now.
    ///
    /// `None` when the place has no style function, or the place or the
    /// token does not exist. See the [`style`](crate::style) module.
    pub fn style(&self, place: PlaceId, token: TokenId) -> Option<Style> {
        let slot = slot_of(&self.places, place)?;
        let style = slot.meta.style.as_ref()?;
        let index = slot.position(token)?;
        Some(style(&*slot.tokens[index].1))
    }

    /// A token rendered as JSON, for an inspector that wants structure rather
    /// than a `Debug` string.
    ///
    /// `Some` only for a place marked
    /// [`serializable`](crate::NetBuilder::serializable); an ordinary place
    /// has no serialiser recorded and returns `None`, as does an unknown
    /// place or token.
    ///
    /// Inside the `Some`, the JSON, or [`NoJsonForm`](crate::NoJsonForm) for
    /// a token that has none now: its own `Serialize` refused, or it holds a
    /// `NaN` or an infinity, which JSON has no number for. A program that
    /// wants something to show falls back on [`debug`](Net::debug).
    ///
    /// ```
    /// use petritype::NetBuilder;
    /// use serde_json::json;
    ///
    /// let mut b = NetBuilder::new();
    /// let readings = b.place::<f64>("Readings");
    /// b.serializable(readings);
    /// b.seed(readings, [2.5, f64::NAN]);
    /// let net = b.build()?;
    /// let tokens: Vec<_> = net.tokens(readings.id()).map(|(token, _)| token).collect();
    ///
    /// assert_eq!(net.json(readings.id(), tokens[0]), Some(Ok(json!(2.5))));
    /// let none = net.json(readings.id(), tokens[1]).unwrap().unwrap_err();
    /// assert!(none.message.contains("NaN"), "{none}");
    /// assert_eq!(net.debug(readings.id(), tokens[1]).as_deref(), Some("NaN"));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[cfg(feature = "serde")]
    pub fn json(
        &self,
        place: PlaceId,
        token: TokenId,
    ) -> Option<Result<serde_json::Value, crate::NoJsonForm>> {
        json_in(&self.places, place, token)
    }

    /// The current value of the parameter named `name`, or `None` if this
    /// net has no parameter of that name, or has one of another type than
    /// `T`.
    ///
    /// The borrow is the net's own value, not a clone: a transition
    /// function is handed a copy because it may run elsewhere, but a reader
    /// holding `&Net` can simply look, as a [guard](crate::Guard) that asks
    /// for it is handed it by reference:
    ///
    /// ```
    /// # use petritype::{Guard, Lent, NetBuilder, TakeArc};
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<u32>("Inbox");
    /// let out = b.place::<u32>("Out");
    /// b.seed(inbox, [1]);
    /// b.param("paused", true);
    /// let double = b
    ///     .transition("Double", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u32>| {
    ///         (*n * 2,)
    ///     })
    ///     .guard(Guard::function("running", ("paused",), |paused: &bool| !*paused))
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// assert!(!net.transition_status(double).unwrap().enabled, "paused");
    /// assert_eq!(net.param::<bool>("paused"), Some(&true));
    /// net.set_param("paused", false)?;
    /// assert!(net.transition_status(double).unwrap().enabled);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn param<T: 'static>(&self, name: &str) -> Option<&T> {
        param_of::<T>(&self.params, name)
    }

    /// The names of this net's parameters, in the order they were given,
    /// each with its type name: what a reader may be told of them, never
    /// their values.
    pub fn params(&self) -> impl Iterator<Item = (&str, &'static str)> {
        self.params
            .iter()
            .map(|slot| (slot.name.as_str(), slot.type_name))
    }

    /// Increments when the net's connectivity changes. Nothing in this
    /// version changes connectivity after `build`, so it stays at zero; a
    /// view that lays out nodes and arcs can already watch it.
    pub fn topology_counter(&self) -> u64 {
        self.topology_counter
    }

    /// The net's version: it increments once per change after the net was
    /// built, a change inside a net inside it included, whether or not
    /// anything observes the net, so it moves by the events it would
    /// record. A view that has seen *n* and sees *n* again needs no refresh.
    ///
    /// A freshly built net is at zero however it was seeded: the initial
    /// marking is setup, not a change. It is also not a firing count; that is
    /// [`counts`](Net::counts).
    pub fn state_counter(&self) -> u64 {
        self.state_counter
    }

    /// This net's firings: the [`Counts`] of each of its own transitions
    /// ([`transition_counts`](Net::transition_counts)) added up. A firing of
    /// a net inside this one is counted by that net alone. A built net
    /// starts from zero, and so does a net a runner rebuilds at a reset; a
    /// restored or duplicated one from the landed and failed its save or
    /// its original had, its launched their sum.
    pub fn counts(&self) -> Counts {
        self.transitions
            .iter()
            .fold(Counts::default(), |sum, slot| sum.plus(slot.counts))
    }

    /// The [`Counts`] of one transition, its firings launched, landed and
    /// failed, as [`TransitionInfo::counts`] has them. An unknown id counts
    /// zero.
    pub fn transition_counts(&self, transition: TransitionId) -> Counts {
        self.transitions
            .get(transition.0 as usize)
            .map_or_else(Counts::default, |slot| slot.counts)
    }

    /// The id the next firing chosen in this net will get, at its
    /// reservation or else its launch: `FiringId::new(1)` in a net that has
    /// had none. A duplicate starts there whatever its template's factory
    /// fired as it built it; a restored net goes on from those firings.
    ///
    /// ```
    /// # use petritype::{FiringId, Lent, NetBuilder, TakeArc};
    /// # let mut b = NetBuilder::new();
    /// # let inbox = b.place::<u32>("Inbox");
    /// # let out = b.place::<u32>("Out");
    /// # b.seed(inbox, [1, 2]);
    /// # let copy = b.transition("Copy", (TakeArc::new(inbox).named("inbox"),), (out.named("out").passing_on("inbox"),), |n: Lent<u32>| (n.pass_on(),)).id();
    /// let mut net = b.build()?;
    /// assert_eq!(net.next_firing_id(), FiringId::new(1));
    /// let firing = net.fire(copy)?.expect("named");
    /// assert_eq!(firing.id(), FiringId::new(1));
    /// assert_eq!(net.next_firing_id(), FiringId::new(2), "given at launch");
    /// # net.wait(&[firing])?;
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn next_firing_id(&self) -> FiringId {
        self.next_firing
    }

    /// Goes on with the firing ids of the net this one replaces, `before`,
    /// so that no id is used twice in what a reader takes for one net: every
    /// firing launched here from now on gets an id `before` never gave. For
    /// a program that replaces its net by one rebuilt from the same recipe,
    /// as a runner does at a reset. Ids this net has given already are not
    /// changed, and only the net itself is: each net inside it keeps its own
    /// count.
    ///
    /// ```
    /// # use petritype::{FiringId, Launch, Lent, NetBuilder, TakeArc};
    /// # fn recipe() -> Result<(petritype::Net, petritype::TransitionId), petritype::BuildError> {
    /// #     let mut b = NetBuilder::new();
    /// #     let inbox = b.place::<u32>("Inbox");
    /// #     let out = b.place::<u32>("Out");
    /// #     b.seed(inbox, [1]);
    /// #     let copy = b.transition("Copy", (TakeArc::new(inbox).named("inbox"),), (out.named("out").passing_on("inbox"),), |n: Lent<u32>| (n.pass_on(),)).id();
    /// #     Ok((b.build()?, copy))
    /// # }
    /// let (mut net, copy) = recipe()?;
    /// net.fire_with(copy, Launch::WAIT)?;
    /// let (mut rebuilt, _) = recipe()?;
    /// rebuilt.continue_firing_ids(&net);
    /// assert_eq!(rebuilt.next_firing_id(), FiringId::new(2));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn continue_firing_ids(&mut self, before: &Net) {
        if before.next_firing.0 > self.next_firing.0 {
            self.next_firing = before.next_firing;
        }
    }

    /// The maximum number of characters [`label`](Net::label) returns before
    /// truncating, as set by
    /// [`NetBuilder::label_limit`](crate::NetBuilder::label_limit).
    pub fn label_limit(&self) -> usize {
        self.label_limit
    }

    /// Whether the author declared, with
    /// [`NetBuilder::resettable`](crate::NetBuilder::resettable), that this
    /// net may be reset.
    ///
    /// A net cannot be cloned (its transition functions are closures), so
    /// "reset" can only mean building it again from the function that built
    /// it. Whether that really gives back an equivalent starting state is
    /// something only the author knows: a transition function may write
    /// files, call a network service, draw random numbers or touch global
    /// state, and none of that is undone by building a new net. So the
    /// author says so, and a tool that offers a reset (the Bevy
    /// visualiser's Reset button) refuses for a net that does not. False
    /// unless declared.
    pub fn is_resettable(&self) -> bool {
        self.resettable
    }

    // ----- events ---------------------------------------------------------

    /// Takes the events this net recorded since the last drain, in order:
    /// nothing unless it was asked to keep its record
    /// ([`record_events`](Net::record_events)) when they happened.
    ///
    /// The record grows until it is read, so a program that keeps one
    /// drains it as it goes, even if it ignores what it gets.
    ///
    /// ```
    /// # use petritype::{Event, NetBuilder};
    /// # let mut b = NetBuilder::new();
    /// # let inbox = b.place::<u32>("Inbox");
    /// # b.port(inbox);
    /// # let mut net = b.build().unwrap();
    /// net.record_events(true);
    /// let token = net.put(inbox, 7);
    /// let events: Vec<Event> = net.drain_events().collect();
    /// assert_eq!(events, [Event::Added { place: inbox.id(), token, firing: None }]);
    /// assert_eq!(net.drain_events().count(), 0);
    /// ```
    pub fn drain_events(&mut self) -> std::vec::Drain<'_, Event> {
        self.observation.said.clear();
        self.observation.events.drain(..)
    }

    /// [`drain_events`](Net::drain_events), the text of each
    /// [`Event::Failed`] and [`Event::TryFailed`], lifted or not, written for a reader outside
    /// the process: when the firing failed with an error of this library, alone or quoted by
    /// another, every place and transition it names is named by its name alone, without the id
    /// its message writes beside it, a token by its number, a place or a transition that does
    /// not exist without its id, and every net it names is written by `name`, given what the
    /// failure knew of the net ([`NetMention`]). So is the error of an
    /// [`Event::FunctionReturned`]. An error of the program's says so what it quotes of a
    /// write refused to its firing's functions, or of an error of the library's in its source
    /// chain, and keeps its other words, but that a net they name by its id, `net "NetId(7)"`,
    /// is written by `name` too. Every other event is as `drain_events` gives it.
    ///
    /// A runner writes nets by the names on its wire this way, where a
    /// message says `NetId(7)` of a net no template built. What the text is
    /// made from is kept beside the event and never in it, so nothing that
    /// saves, serialises or sends events carries it.
    ///
    /// ```
    /// use petritype::{Event, Launch, Lent, Net, NetBuilder, NetError, Outcome, TakeArc};
    ///
    /// let mut post = NetBuilder::new();
    /// let inbox = post.place::<String>("Inbox");
    /// post.place::<String>("Ledger");
    /// post.port(inbox);
    /// let post = post.build()?;
    /// let post_id = post.id();
    ///
    /// let mut b = NetBuilder::new();
    /// let orders = b.place::<String>("Orders");
    /// let posts = b.place_nested::<Net>("Posts");
    /// b.seed(orders, ["IOU".to_owned()]);
    /// b.seed(posts, [post]);
    /// b.transition(
    ///     "Forge",
    ///     (TakeArc::new(orders).named("orders"), TakeArc::new(posts).named("post")),
    ///     (posts.named("posts").passing_on("post"),),
    ///     |order: Lent<String>, post: Lent<Net>| -> Result<_, NetError> {
    ///         let ledger = post.place_ref::<String>("Ledger").expect("a post");
    ///         post.net().put(ledger, (*order).clone())?;
    ///         Ok((post.pass_on(),))
    ///     },
    /// );
    /// let mut office = b.build()?;
    /// office.record_events(true);
    /// let forge = office.transition_named("Forge").expect("Forge");
    /// let firing = office.fire_with(forge, Launch::WAIT)?.expect("named");
    /// assert!(firing.outcome().and_then(Outcome::failure).is_some());
    ///
    /// let events = office.drain_events_naming(|net| {
    ///     assert_eq!(net.id, Some(post_id));
    ///     "the post".to_owned()
    /// });
    /// let failed = events.iter().find_map(|event| match event {
    ///     Event::Failed { error, .. } => Some(error.as_str()),
    ///     _ => None,
    /// });
    /// assert_eq!(
    ///     failed,
    ///     Some(
    ///         "cannot put a token into \"Ledger\" from outside the post, which is encapsulated: from \
    ///          outside it, tokens are written only at its ports, and \"Ledger\" is not one. \
    ///          Mark the place as a port, start the net with the token in its definition, or \
    ///          declare the net exposed"
    ///     )
    /// );
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn drain_events_naming(
        &mut self,
        mut name: impl FnMut(NetMention<'_>) -> String,
    ) -> Vec<Event> {
        self.take_record()
            .map(|(mut event, said)| {
                if let Some(error) = failure_error(&mut event) {
                    *error = match said {
                        Some(said) => said.render(&mut name),
                        None => crate::said::for_a_reader(error, &mut name),
                    };
                }
                event
            })
            .collect()
    }

    // ----- external input -------------------------------------------------

    /// Appends tokens to a place, in iteration order, and returns their new
    /// ids.
    ///
    /// Emits one [`Added`](Event::Added) per token and bumps
    /// [`state_counter`](Net::state_counter) once per event.
    ///
    /// It notices nothing of the net's firings: one whose transition
    /// function has returned, or whose time is up, stays in flight, its
    /// tokens taken, until a call that launches, lands, waits or cancels
    /// ([`catch_up`](Net::catch_up)).
    ///
    /// The erased [`Command::Extend`](crate::Command::Extend) is the same
    /// call with the type forgotten, and goes through the same internal
    /// `extend_checked` as this one, so the two cannot drift.
    ///
    /// # Panics
    ///
    /// If `place` does not belong to this net, with a message naming both
    /// nets: a `PlaceRef` is only valid for the net built from the builder
    /// that handed it out. Otherwise on every refusal
    /// [`try_extend`](Net::try_extend) returns, with its message, nothing
    /// written; a function that meets one fails its firing with it. A write
    /// the rule of [encapsulated nets](Net::is_encapsulated) refuses
    /// ([`NetError::EncapsulatedNet`]) that should land is put right by
    /// marking the place as a port, starting the net with the tokens in its
    /// definition, or declaring the net
    /// [exposed](crate::NetBuilder::exposed).
    pub fn extend<T, I>(&mut self, place: PlaceRef<T>, tokens: I) -> Vec<TokenId>
    where
        T: Send + Sync + 'static,
        I: IntoIterator<Item = T>,
    {
        self.checked_index(place, "extend");
        self.admit_or_panic(place.id(), ADD);
        self.check_tokens(place.id(), erase_all(tokens), type_name::<T>())
            .and_then(|tokens| self.extend_checked(place.id(), tokens))
            .unwrap_or_else(|refused| panic!("{refused}"))
    }

    /// [`extend`](Net::extend) for a caller that handles a refusal: the new
    /// ids, or the error, the net unchanged.
    ///
    /// ```
    /// use petritype::{NetBuilder, NetError};
    ///
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<u32>("Inbox");
    /// let ledger = b.place::<u32>("Ledger");
    /// b.port(inbox);
    /// let mut net = b.build()?;
    ///
    /// assert_eq!(net.try_extend(inbox, [1, 2])?.len(), 2);
    /// let refused = net.try_extend(ledger, [3]).unwrap_err();
    /// assert!(matches!(refused, NetError::EncapsulatedNet { act: "add tokens to", .. }));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`NetError::NoSuchPlace`] if `place` belongs to another net,
    /// [`NetError::EncapsulatedNet`] when the rule of [encapsulated nets](Net::is_encapsulated)
    /// refuses the write, at a place of an encapsulated net that is not one of its
    /// ports for one, [`NetError::BeingRead`] while a firing in flight
    /// reads one of the place's tokens, naming the first,
    /// [`NetError::KeyRefused`] for a token whose keys the place refuses,
    /// [`NetError::ReachWithoutMost`] for a token that carries a net with a
    /// capacity at a place an arc taking from this one reaches with no most,
    /// [`NetError::PlaceFull`] for a batch that would take the place over
    /// its [capacity](crate::NetBuilder::capacity), and
    /// [`NetError::InFlight`] for a token that carries a net from another
    /// clock with a firing reserved or in flight; the batch is checked whole
    /// before any of it is written.
    pub fn try_extend<T, I>(
        &mut self,
        place: PlaceRef<T>,
        tokens: I,
    ) -> Result<Vec<TokenId>, NetError>
    where
        T: Send + Sync + 'static,
        I: IntoIterator<Item = T>,
    {
        self.own(place)?;
        self.admit(place.id(), ADD)?;
        let tokens = self.check_tokens(place.id(), erase_all(tokens), type_name::<T>())?;
        self.extend_checked(place.id(), tokens)
    }

    /// Appends one token to a place and returns its new id. Sugar for an
    /// [`extend`](Net::extend) of one, and like it notices nothing of the
    /// net's firings.
    ///
    /// # Panics
    ///
    /// As [`extend`](Net::extend) does: if `place` does not belong to this
    /// net, and otherwise on every refusal [`try_put`](Net::try_put)
    /// returns, with its message, nothing written.
    pub fn put<T: Send + Sync + 'static>(&mut self, place: PlaceRef<T>, token: T) -> TokenId {
        self.push_typed(place, token, "put")
    }

    /// [`put`](Net::put) for a caller that handles a refusal: the new id,
    /// or the error, the net unchanged.
    ///
    /// # Errors
    ///
    /// [`NetError::NoSuchPlace`] if `place` belongs to another net,
    /// [`NetError::EncapsulatedNet`] when the rule of [encapsulated nets](Net::is_encapsulated)
    /// refuses the write, at a place of an encapsulated net that is not one of its
    /// ports for one, [`NetError::BeingRead`] while a firing in flight
    /// reads one of the place's tokens, naming the first,
    /// [`NetError::PlaceFull`] for a place at its
    /// [capacity](crate::NetBuilder::capacity), counted over the firings in
    /// flight, and, as [`try_extend`](Net::try_extend) refuses them,
    /// [`NetError::KeyRefused`], [`NetError::ReachWithoutMost`] and
    /// [`NetError::InFlight`].
    pub fn try_put<T: Send + Sync + 'static>(
        &mut self,
        place: PlaceRef<T>,
        token: T,
    ) -> Result<TokenId, NetError> {
        self.own(place)?;
        self.admit(place.id(), PUT)?;
        self.push_erased(place.id(), Arc::new(token), type_name::<T>())
    }

    /// Replaces everything in a place. An empty iterator clears it.
    ///
    /// Emits a [`Removed`](Event::Removed) for every token that was there,
    /// then an [`Added`](Event::Added) for every new one: the old tokens are
    /// gone and their ids retire, the new ones are new tokens with new ids,
    /// and a view replaying the log ends up in the same state as the net.
    ///
    /// It notices nothing of the net's firings: one whose transition
    /// function has returned, or whose time is up, stays in flight, its
    /// tokens taken, until a call that launches, lands, waits or cancels
    /// ([`catch_up`](Net::catch_up)).
    ///
    /// The erased [`Command::SetTokens`](crate::Command::SetTokens) is the
    /// same call with the type forgotten, and goes through the same internal
    /// `set_checked` as this one, so the two cannot drift.
    ///
    /// # Panics
    ///
    /// As [`extend`](Net::extend) does: if `place` does not belong to this
    /// net, and otherwise on every refusal
    /// [`try_set_tokens`](Net::try_set_tokens) returns, with its message,
    /// the place as it was.
    pub fn set_tokens<T, I>(&mut self, place: PlaceRef<T>, tokens: I)
    where
        T: Send + Sync + 'static,
        I: IntoIterator<Item = T>,
    {
        // Checked before the clear, not by the insertion that follows it: a
        // foreign handle must not empty a place of this net on its way to
        // the panic.
        self.checked_index(place, "set_tokens");
        self.admit_or_panic(place.id(), SET);
        self.check_tokens(place.id(), erase_all(tokens), type_name::<T>())
            .and_then(|tokens| self.set_checked(place.id(), tokens))
            .unwrap_or_else(|refused| panic!("{refused}"));
    }

    /// [`set_tokens`](Net::set_tokens) for a caller that handles a refusal,
    /// the net unchanged when it is refused.
    ///
    /// # Errors
    ///
    /// [`NetError::NoSuchPlace`] if `place` belongs to another net,
    /// [`NetError::EncapsulatedNet`] when the rule of [encapsulated nets](Net::is_encapsulated)
    /// refuses the write, at a place of an encapsulated net that is not one of its
    /// ports for one, [`NetError::BeingRead`] while a firing in flight
    /// reads one of the place's tokens, naming the first,
    /// [`NetError::InFlight`] while one of them carries a net with a firing
    /// reserved or in flight, at any depth, which stays where it is,
    /// [`NetError::PlaceFull`] for more tokens than its
    /// [capacity](crate::NetBuilder::capacity) has room for once its own
    /// have gone, [`NetError::BelowMinimum`] for fewer than were there
    /// and fewer than its [minimum](crate::NetBuilder::minimum), and, as
    /// [`try_extend`](Net::try_extend) refuses them,
    /// [`NetError::KeyRefused`], [`NetError::ReachWithoutMost`] and
    /// [`NetError::InFlight`].
    pub fn try_set_tokens<T, I>(&mut self, place: PlaceRef<T>, tokens: I) -> Result<(), NetError>
    where
        T: Send + Sync + 'static,
        I: IntoIterator<Item = T>,
    {
        self.own(place)?;
        self.admit(place.id(), SET)?;
        let tokens = self.check_tokens(place.id(), erase_all(tokens), type_name::<T>())?;
        self.set_checked(place.id(), tokens).map(drop)
    }

    /// Removes one token by id.
    ///
    /// Emits [`Removed`](Event::Removed). The id retires with the token and is
    /// never handed out again. Takes a [`PlaceId`] rather than a `PlaceRef`
    /// because removal does not care about the type, and an inspector usually
    /// only has the erased id.
    ///
    /// It notices nothing of the net's firings: one whose transition
    /// function has returned, or whose time is up, stays in flight, its
    /// tokens taken, until a call that launches, lands, waits or cancels
    /// ([`catch_up`](Net::catch_up)).
    ///
    /// # Errors
    ///
    /// [`NetError::NoSuchPlace`], [`NetError::EncapsulatedNet`] when the rule of
    /// [encapsulated nets](Net::is_encapsulated) refuses the write,
    /// [`NetError::NoSuchToken`], a token a firing in flight took included,
    /// [`NetError::BeingRead`] for a token a firing in flight reads,
    /// which stays until every reader has landed,
    /// [`NetError::BelowMinimum`] for a token whose place would keep fewer
    /// than its [minimum](crate::NetBuilder::minimum), or
    /// [`NetError::InFlight`] for a token that carries a net with a firing
    /// reserved or in flight, at any depth, which stays where it is; the
    /// net is unchanged in each case.
    pub fn remove(&mut self, place: PlaceId, token: TokenId) -> Result<(), NetError> {
        if place.0 as usize >= self.places.len() {
            return Err(NetError::NoSuchPlace { place });
        }
        self.admit(place, REMOVE)?;
        // A token the place holds leaves only if its minimum stays.
        if slot_of(&self.places, place).is_some_and(|slot| slot.position(token).is_some()) {
            self.check_minimum(place, 1, 0)?;
        }
        self.remove_admitted(place, token, None)
    }

    /// [`remove`](Net::remove) once the place is known to be this net's
    /// and the write admitted: a caller's, and a transition function's
    /// removal from a net it reaches, as its firing lands.
    pub(crate) fn remove_admitted(
        &mut self,
        place: PlaceId,
        token: TokenId,
        firing: Option<FiringId>,
    ) -> Result<(), NetError> {
        // A token a firing reads stays until it lands.
        if self.token_is_read(place, token) {
            return Err(self.being_read(place, token, REMOVE));
        }
        // A busy carrier stays where it is. A transition function's removal
        // from a net it holds was refused so as the function made it, and
        // that net is held still until the firing lands.
        if firing.is_none() {
            self.admit_leaving(place, token)?;
        }
        self.take_out(place, token, firing).map(drop)
    }

    /// Takes the `count` oldest tokens out of a place and hands them back,
    /// oldest first. Emits [`Removed`](Event::Removed) for each, and their
    /// ids retire, as a [`remove`](Net::remove) of each does.
    ///
    /// It notices nothing of the net's firings: one whose transition
    /// function has returned, or whose time is up, stays in flight, its
    /// tokens taken, until a call that launches, lands, waits or cancels
    /// ([`catch_up`](Net::catch_up)).
    ///
    /// A net a token taken carries leaves this net's tree, with every net
    /// inside it: it is the outermost net of a tree of its own from then
    /// on, going by a copy of the clock it had, the same reading, rate and
    /// source, which this net's clock moves no more, and it keeps its
    /// waits. It may be advanced and given a clock as any outermost net,
    /// and no observer of this net hears it. Put into a net again, it
    /// enters as any net does.
    ///
    /// ```
    /// use petritype::{Net, NetBuilder};
    ///
    /// let mut inner = NetBuilder::new();
    /// inner.place::<u32>("Seat");
    /// let mut b = NetBuilder::new();
    /// let dock = b.place_nested::<Net>("Dock");
    /// let queue = b.place::<u32>("Queue");
    /// b.seed(dock, [inner.build()?]);
    /// b.seed(queue, [1, 2, 3]);
    /// b.exposed(); // an encapsulated net gives tokens up at its ports alone
    /// let mut net = b.build()?;
    ///
    /// assert_eq!(net.take(queue, 2), [1, 2], "the oldest, oldest first");
    /// let [mut traveller] = net.take(dock, 1).try_into().unwrap();
    /// traveller.set_clock(petritype::Clock::real())?; // outermost now
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Panics
    ///
    /// As [`extend`](Net::extend) does: if `place` does not belong to this
    /// net, and otherwise on every refusal [`try_take`](Net::try_take)
    /// returns, with its message, nothing taken.
    pub fn take<T: Send + Sync + 'static>(&mut self, place: PlaceRef<T>, count: usize) -> Vec<T> {
        self.checked_index(place, "take");
        self.try_take(place, count)
            .unwrap_or_else(|refused| panic!("{refused}"))
    }

    /// [`take`](Net::take) for a caller that handles a refusal: the tokens,
    /// or the error, the net unchanged.
    ///
    /// # Errors
    ///
    /// Checked whole, by what refuses a [`remove`](Net::remove) of each
    /// token, in the same order, and refused whole:
    /// [`NetError::NoSuchPlace`] if `place` belongs to another net,
    /// [`NetError::EncapsulatedNet`] when the rule of
    /// [encapsulated nets](Net::is_encapsulated) refuses the write (an
    /// encapsulated net gives tokens up at its ports alone),
    /// [`NetError::TooFewTokens`] for a place that holds fewer than
    /// `count`, [`NetError::BelowMinimum`] for a take that would leave the
    /// place below its [minimum](crate::NetBuilder::minimum), and, for each
    /// token oldest first, [`NetError::BeingRead`] for one a firing in
    /// flight reads and [`NetError::InFlight`] for one that carries a net
    /// with a firing reserved or in flight, at any depth, naming the first
    /// and the way down to its net. A token a firing took is not in its
    /// place, and is not taken.
    pub fn try_take<T: Send + Sync + 'static>(
        &mut self,
        place: PlaceRef<T>,
        count: usize,
    ) -> Result<Vec<T>, NetError> {
        self.own(place)?;
        let place = place.id();
        self.admit(place, TAKE)?;
        let tokens: Vec<TokenId> = {
            let slot = slot_of(&self.places, place).expect("a place of this net, as just checked");
            if slot.tokens.len() < count {
                return Err(NetError::TooFewTokens {
                    place,
                    name: self.place_name(place),
                    holds: slot.tokens.len(),
                    count,
                });
            }
            slot.tokens
                .iter()
                .take(count)
                .map(|(token, _)| *token)
                .collect()
        };
        self.check_minimum(place, count, 0)?;
        for &token in &tokens {
            if self.token_is_read(place, token) {
                return Err(self.being_read(place, token, TAKE));
            }
            self.admit_leaving(place, token)?;
        }
        let nested = self.places[place.0 as usize].meta.nested;
        let take = |net: &mut Net| {
            tokens
                .iter()
                .map(|&token| {
                    net.take_out(place, token, None)
                        .expect("a token of the place, as just found")
                })
                .collect::<Vec<ErasedToken>>()
        };
        let taken = if count > 1 {
            self.one_change(take)
        } else {
            take(self)
        };
        Ok(taken
            .into_iter()
            .map(|value| {
                if let Some(nested) = nested {
                    for (_, inner) in (nested.nets)(&*value) {
                        inner.leave_tree();
                    }
                }
                let value = value
                    .downcast::<T>()
                    .unwrap_or_else(|_| panic!("a token has the type of its place"));
                Arc::into_inner(value).expect("a token no firing reads is its place's alone")
            })
            .collect())
    }

    /// The token `token` out of `place`, told as removed, its keys out of
    /// the index: [`NetError::NoSuchToken`] for one the place does not
    /// hold. Every other check is the caller's.
    fn take_out(
        &mut self,
        place: PlaceId,
        token: TokenId,
        firing: Option<FiringId>,
    ) -> Result<ErasedToken, NetError> {
        let removed = {
            let (holder, at) = self.holder_mut(place);
            let slot = &mut holder.places[at.0 as usize];
            let index = slot.position(token).ok_or_else(|| NetError::NoSuchToken {
                place,
                name: slot.meta.name.clone(),
                token,
            })?;
            // Unindexed by the keys kept beside it: one that rests without
            // keys is in no posting.
            let removed = slot
                .tokens
                .remove(index)
                .expect("the position was just found");
            holder
                .index
                .left(&slot.meta, at, removed.arrival, removed.keys.indexed());
            removed
        };
        // What a read met in the call under way is told as it ends.
        if let Some(refused) = removed.keys.untold_failure() {
            self.key_failed_in_hold(place, token, refused);
        }
        self.touch(place);
        self.emit(|| Event::Removed {
            place,
            token,
            firing,
        });
        Ok(removed.value)
    }

    /// Refuses a write that would send the token `token` of `place` away
    /// from this net, a take, a removal, a replacement or a set of the
    /// place's tokens, while a net it carries has a firing reserved or in
    /// flight, at any depth: [`NetError::InFlight`], naming the first in
    /// walk order and the way down from this net, the token first. A busy
    /// carrier stays where it is, as a net with such a firing comes under
    /// no other clock. A token the place does not hold passes, for the
    /// caller's own check.
    pub(crate) fn admit_leaving(&self, place: PlaceId, token: TokenId) -> Result<(), NetError> {
        let Some(nested) = self
            .places
            .get(place.0 as usize)
            .and_then(|slot| slot.meta.nested)
        else {
            return Ok(());
        };
        let Some(slot) = slot_of(&self.places, place) else {
            return Ok(());
        };
        let Some(at) = slot.position(token) else {
            return Ok(());
        };
        for (net, inner) in (nested.nets)(&*slot.tokens[at].1) {
            match inner.check_landed_in_tree() {
                Ok(()) => {}
                Err(NetError::InFlight {
                    transition,
                    name,
                    path,
                    reserved,
                    between_tries,
                    ..
                }) => {
                    let step = crate::error::PathStep::Token {
                        place,
                        token,
                        net: net.to_owned(),
                    };
                    let path: Vec<_> = std::iter::once(step).chain(path).collect();
                    return Err(NetError::InFlight {
                        transition,
                        name,
                        names: self.way_names(&path),
                        path,
                        reserved,
                        between_tries,
                    });
                }
                Err(refused) => return Err(refused),
            }
        }
        Ok(())
    }

    /// Overwrites one token in place, keeping its id and its position in the
    /// queue.
    ///
    /// Emits [`Mutated`](Event::Mutated). This is the edit an inspector makes:
    /// the token is the same token as far as any view is concerned, so a view
    /// refreshes its label instead of destroying and recreating it.
    ///
    /// It notices nothing of the net's firings: one whose transition
    /// function has returned, or whose time is up, stays in flight, its
    /// tokens taken, until a call that launches, lands, waits or cancels
    /// ([`catch_up`](Net::catch_up)).
    ///
    /// # Errors
    ///
    /// [`NetError::NoSuchPlace`] if the handle is from another net,
    /// [`NetError::EncapsulatedNet`] when the rule of [encapsulated nets](Net::is_encapsulated)
    /// refuses the write, [`NetError::NoSuchToken`], [`NetError::BeingRead`] for a token a
    /// firing in flight reads, which is not changed under it, [`NetError::InFlight`] for a
    /// token that carries a net with a firing reserved or in flight, at any depth, which stays
    /// where it is, and, as [`try_put`](Net::try_put) refuses them, for a value whose nets
    /// would come under this net's clock with such a firing, [`NetError::ReachWithoutMost`]
    /// and [`NetError::KeyRefused`]; the net is unchanged in each case. Unlike the infallible half of this API, `replace` has somewhere to report a
    /// foreign handle, so it does. ([`NetError::TypeMismatch`] is kept as a defensive check: a
    /// stamped handle always indexes a place of its own type, and the erased command route is
    /// where a type can really be wrong.)
    pub fn replace<T: Send + Sync + 'static>(
        &mut self,
        place: PlaceRef<T>,
        token: TokenId,
        value: T,
    ) -> Result<(), NetError> {
        self.own(place)?;
        self.admit(place.id(), REPLACE)?;
        let value: ErasedToken = Arc::new(value);
        self.replace_erased(place.id(), token, (value, None), type_name::<T>())
    }

    /// Replaces the value of the parameter named `name`.
    ///
    /// Emits [`ParamChanged`](Event::ParamChanged) and so bumps
    /// [`state_counter`](Net::state_counter) once. The name is all the
    /// event carries: a parameter has no `Debug` bound, deliberately, so that
    /// a secret cannot leak into a log or a label.
    ///
    /// **Atomic between steps.** A firing that has already been
    /// launched keeps the clone it was given at launch, so a
    /// transition function in flight is never handed a value that changes
    /// under it; the next launch sees the new one. A parameter changes
    /// which transitions are enabled only through a guard or a filter that
    /// reads it.
    ///
    /// ```
    /// # use petritype::{Event, Launch, Lent, NetBuilder, Param, TakeArc};
    /// # #[derive(Clone)] struct Scale(u32);
    /// # let mut b = NetBuilder::new();
    /// # let inbox = b.place::<u32>("Inbox");
    /// # let out = b.place::<u32>("Out");
    /// # b.seed(inbox, [1, 1]);
    /// # b.param("scale", Scale(2));
    /// # b.transition("Scale", (TakeArc::new(inbox).named("inbox"), Param::<Scale>::named("scale")), (out.named("out"),), |n: Lent<u32>, s: Scale| (*n * s.0,));
    /// # let mut net = b.build()?;
    /// net.fire_with(None, Launch::WAIT)?;
    /// net.set_param("scale", Scale(10))?;
    /// net.fire_with(None, Launch::WAIT)?;
    ///
    /// let values: Vec<u32> = net
    ///     .tokens(out.id())
    ///     .map(|(_, v)| *v.downcast_ref::<u32>().unwrap())
    ///     .collect();
    /// assert_eq!(values, [2, 10], "the second firing saw the new value");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`NetError::NoSuchParam`] if this net has no parameter named `name`,
    /// and [`NetError::ParamTypeMismatch`] if it has one of another type.
    /// Parameters are fixed at [`build`](crate::NetBuilder::build): this adds
    /// none, and the net is unchanged and silent when it refuses.
    pub fn set_param<T: Clone + Send + Sync + 'static>(
        &mut self,
        name: &str,
        value: T,
    ) -> Result<(), NetError> {
        self.set_param_erased(name, Arc::new(value), type_name::<T>())
    }

    // ----- internals ------------------------------------------------------

    /// Hands out the next token id. Ids are never reused.
    fn mint_token_id(&mut self) -> TokenId {
        let id = TokenId(self.next_token_id);
        self.next_token_id += 1;
        id
    }

    /// The name of one of this net's places, for the message of an error
    /// that also carries its id.
    ///
    /// An id that indexes no place cannot reach this: every caller has
    /// already established that the place is one of this net's. But an error
    /// path is the wrong place to panic, so an unknown id gets
    /// [`UNKNOWN_NAME`] rather than an index out of bounds.
    pub(crate) fn place_name(&self, place: PlaceId) -> String {
        self.places
            .get(place.0 as usize)
            .map_or_else(|| String::from(UNKNOWN_NAME), |slot| slot.meta.name.clone())
    }

    /// The name of one of this net's transitions, for the message of an
    /// error that also carries its id. As [`place_name`](Net::place_name),
    /// stand-in included.
    pub(crate) fn transition_name(&self, transition: TransitionId) -> String {
        self.transitions
            .get(transition.0 as usize)
            .map_or_else(|| String::from(UNKNOWN_NAME), |slot| slot.name.clone())
    }

    /// The one insertion path: mint an id, check the type, push the token.
    ///
    /// Everything that adds a token (the typed methods here, the seeds in
    /// [`build`](crate::NetBuilder::build), the erased
    /// [`Command`](crate::Command) form and the output side of a firing)
    /// goes through this function, so
    /// id minting and the type check are written once. It deliberately does
    /// *not* log: the caller decides whether the insertion is a change an
    /// observer should hear about ([`push_erased`](Net::push_erased)) or part
    /// of setting the net up ([`build`](crate::NetBuilder::build)).
    ///
    /// `found` is the type name to blame in a [`NetError::TypeMismatch`]: the
    /// typed callers pass `type_name::<T>()`, an erased caller passes whatever
    /// it knows.
    pub(crate) fn insert_erased(
        &mut self,
        place: PlaceId,
        value: ErasedToken,
        found: &'static str,
    ) -> Result<TokenId, NetError> {
        let index = place.0 as usize;
        let slot = self
            .places
            .get(index)
            .ok_or(NetError::NoSuchPlace { place })?;
        // `(*value).type_id()` and not `value.type_id()`: the latter would ask
        // the `Arc` for *its* type, since `Arc<dyn Any + ..>` is itself `Any`.
        if (*value).type_id() != slot.meta.type_id {
            return Err(NetError::TypeMismatch {
                place,
                name: slot.meta.name.clone(),
                expected: slot.meta.type_name,
                found,
            });
        }
        self.check_room(place, 1, 0)?;
        self.admit_nets(place, &value)?;
        // Its keys before anything moves: a value its place refuses, or a
        // key function that panics, is not written, and the token id is not
        // spent. A window's keys are its port's, so the refusal names the
        // place the caller named.
        let values =
            checked_keys(self.id, place, &slot.meta, &*value).map_err(NetError::KeyRefused)?;
        Ok(self.insert_read(place, value, values))
    }

    /// Refuses a token for `place` whose nets would come under this net's
    /// clock from another while a firing is reserved or in flight in one of
    /// them, or in a net inside it, as [`set_clock`](Net::set_clock) is
    /// refused: [`NetError::InFlight`], from the net that token carries.
    /// The instants of such a firing are of the clock it went by. A net
    /// that goes by this net's clock already is not affected.
    pub(crate) fn admit_nets(&self, place: PlaceId, value: &ErasedToken) -> Result<(), NetError> {
        let Some(nested) = self
            .places
            .get(place.0 as usize)
            .and_then(|slot| slot.meta.nested)
        else {
            return Ok(());
        };
        let shared = self.clock.shared();
        for (_, inner) in (nested.nets)(&**value) {
            if !inner.goes_by(&shared) {
                inner.check_landed_in_tree()?;
            }
        }
        self.admit_reach(place, value)
    }

    /// Refuses a token for `place` whose nets share a name
    /// ([`NetError::NetsShareName`]), or that carries a net with a capacity
    /// at a place that an arc taking from `place` reaches with no most, so
    /// that no firing could reserve room for what its transition function
    /// puts there: [`NetError::ReachWithoutMost`], for the first such arc.
    ///
    /// The arcs that take from a port are the subnet's own and those of the
    /// net around that take from it through its window, whichever net the
    /// token arrives by: the subnet's first, in transition order, then arc
    /// order, then entry order, then the net around's in the same order. A
    /// place that holds no nets, and an arc whose reach declares a most at
    /// every place, or states a removal alone there, ask nothing.
    pub(crate) fn admit_reach(&self, place: PlaceId, value: &ErasedToken) -> Result<(), NetError> {
        let (net, place) = self.holder_of(place);
        let Some(slot) = net.places.get(place.0 as usize) else {
            return Ok(());
        };
        let Some(nested) = slot.meta.nested else {
            return Ok(());
        };
        // Its nets are known by their names: one name for two is refused
        // first, as `nets` answers now.
        let names = (nested.nets)(&**value);
        if let Some(at) =
            (1..names.len()).find(|&at| names[..at].iter().any(|(name, _)| *name == names[at].0))
        {
            return Err(NetError::NetsShareName {
                place: slot.meta.name.clone(),
                name: names[at].0.to_owned(),
            });
        }
        let refuse = |transition: &str, arc: &str, reached: &str| {
            for (_, inner) in (nested.nets)(&**value) {
                let Some(at) = inner.place_named(reached) else {
                    continue;
                };
                if let Some(capacity) = inner.places[at.0 as usize].meta.capacity {
                    return Err(NetError::ReachWithoutMost {
                        arriving: Some(slot.meta.name.clone()),
                        transition: transition.to_owned(),
                        arc: arc.to_owned(),
                        reached: reached.to_owned(),
                        capacity,
                    });
                }
            }
            Ok(())
        };
        for transition in &net.transitions {
            for (arc, &(from, kind)) in transition.inputs.iter().enumerate() {
                if from != place || !kind.consumes() {
                    continue;
                }
                let (Some(reaches), Some(rules)) =
                    (transition.reaches.get(arc), transition.reach_rules.get(arc))
                else {
                    continue;
                };
                for (reach, rule) in reaches.iter().zip(rules.iter()) {
                    if rule.at_most.is_none() {
                        refuse(&transition.name, &transition.input_names[arc], &reach.place)?;
                    }
                }
            }
        }
        for around in net
            .reached_around
            .iter()
            .filter(|around| around.port == place)
        {
            refuse(&around.transition, &around.arc, &around.place)?;
        }
        Ok(())
    }

    /// The insertion proper, the token's type and keys checked and its key
    /// values worked out already ([`checked_keys`]): mint an id, index the
    /// token, push it with its key values beside it. Written once for
    /// [`insert_erased`](Net::insert_erased) and a firing's outputs, which
    /// work each token's keys out once.
    pub(crate) fn insert_read(
        &mut self,
        place: PlaceId,
        value: ErasedToken,
        values: Option<crate::index::KeyValues>,
    ) -> TokenId {
        // A window's token goes into its port, under an id its subnet
        // mints: one queue and one set of ids, whichever net put it there.
        let token = if self.places[place.0 as usize].meta.window.is_some() {
            self.holder_mut(place).0.mint_token_id()
        } else {
            self.mint_token_id()
        };
        self.arrive(place, token, value, values);
        token
    }

    /// A token in at the back of `place`, under `token`, as the newest
    /// there, and into the index, its key values worked out already and
    /// kept beside it: for a token new to the net that holds the place, once
    /// that net minted its id, and for one passed on within that net, which
    /// keeps its id.
    pub(crate) fn arrive(
        &mut self,
        place: PlaceId,
        token: TokenId,
        value: ErasedToken,
        values: Option<crate::index::KeyValues>,
    ) {
        let (holder, at) = self.holder_mut(place);
        let slot = &mut holder.places[at.0 as usize];
        let arrival = slot.tokens.push_back(token, value, values);
        let kept = slot.tokens.kept_at(slot.tokens.len() - 1);
        let kept = kept.and_then(KeptKeys::indexed);
        holder.index.enter_values(&slot.meta, at, arrival, kept);
        self.touch(place);
    }

    /// Whether two places of this net hold their tokens in the same net:
    /// both this net's own, or both windows onto one subnet. A token passed
    /// on between them stays in its net, and keeps its id.
    pub(crate) fn same_holder(&self, one: PlaceId, other: PlaceId) -> bool {
        let holder = |place: PlaceId| {
            self.places
                .get(place.0 as usize)
                .and_then(|slot| slot.meta.window)
                .map(|window| window.subnet)
        };
        holder(one) == holder(other)
    }

    /// The first key of a token for this place that the place refuses, as
    /// a [`KeyRefused`](crate::KeyRefused); the token's key values when
    /// there is none, for [`insert_read`](Net::insert_read). What a firing
    /// that would land the token fails with, before anything lands.
    pub(crate) fn read_keys(
        &self,
        place: PlaceId,
        value: &dyn std::any::Any,
    ) -> Result<Option<crate::index::KeyValues>, Box<crate::KeyRefused>> {
        let Some(slot) = self.places.get(place.0 as usize) else {
            return Ok(None);
        };
        checked_keys(self.id, place, &slot.meta, value)
    }

    /// The net that holds a place's tokens, and the place there: this net
    /// and the place itself, or, for a window, the subnet and its port.
    ///
    /// What every writer of a place's tokens goes through, with the place's
    /// id here kept for what it reports: the queue, the key index and the
    /// token counter it then works on are the holder's. A place that is not
    /// there is its own holder, and the caller's own checks find that out.
    #[inline]
    pub(crate) fn holder_mut(&mut self, place: PlaceId) -> (&mut Net, PlaceId) {
        match self
            .places
            .get(place.0 as usize)
            .and_then(|slot| slot.meta.window)
        {
            None => (self, place),
            Some(window) => (self.subnet_behind(window), window.port),
        }
    }

    /// The net that holds a place's tokens, and the place there:
    /// [`holder_mut`](Net::holder_mut) for reading.
    pub(crate) fn holder_of(&self, place: PlaceId) -> (&Net, PlaceId) {
        let window = self
            .places
            .get(place.0 as usize)
            .and_then(|slot| slot.meta.window);
        match window.and_then(|window| self.subnet(window.subnet).map(|net| (net, window.port))) {
            None => (self, place),
            Some(held) => held,
        }
    }

    /// The subnet behind a window, mutably: [`holder_mut`](Net::holder_mut)'s
    /// other branch, kept out of line.
    #[cold]
    fn subnet_behind(&mut self, window: Window) -> &mut Net {
        &mut self.places[window.subnet.0 as usize]
            .subnet
            .as_deref_mut()
            .expect("a window's subnet place holds its subnet")
            .net
    }

    /// [`insert_erased`](Net::insert_erased) plus the [`Added`](Event::Added)
    /// event: an insertion that happens to a *running* net, which an observer
    /// has to hear about.
    pub(crate) fn push_erased(
        &mut self,
        place: PlaceId,
        value: ErasedToken,
        found: &'static str,
    ) -> Result<TokenId, NetError> {
        let token = self.insert_erased(place, value, found)?;
        self.announce(place, token);
        Ok(token)
    }

    /// A token of a batch checked whole into `place`, its key values read
    /// already, with its [`Added`](Event::Added): what
    /// [`push_erased`](Net::push_erased) does once the checks are done.
    fn push_checked(
        &mut self,
        place: PlaceId,
        value: ErasedToken,
        values: Option<crate::index::KeyValues>,
    ) -> TokenId {
        let token = self.insert_read(place, value, values);
        self.announce(place, token);
        token
    }

    /// Tells the observers a caller's token arrived in `place`, then what a
    /// nested token's nets did before it arrived, which they say only once
    /// its arrival has been told.
    fn announce(&mut self, place: PlaceId, token: TokenId) {
        self.emit(|| Event::Added {
            place,
            token,
            firing: None,
        });
        self.lift(place, token);
    }

    /// A token into `place`, its type checked and its key values read
    /// already, with the [`Added`](Event::Added) and what a nested token's
    /// nets have to tell after it: a transition function's write into a net
    /// it reaches, as its firing lands. With `changed`, its nets changed
    /// since its keys were read, which are worked out again
    /// ([`landed_keys_changed`](Net::landed_keys_changed)).
    pub(crate) fn push_read(
        &mut self,
        place: PlaceId,
        value: ErasedToken,
        (values, changed): (Option<crate::index::KeyValues>, bool),
        firing: FiringId,
    ) -> TokenId {
        let token = self.insert_read(place, value, values);
        if changed {
            self.landed_keys_changed(place, token);
        }
        self.emit(|| Event::Added {
            place,
            token,
            firing: Some(firing),
        });
        self.lift(place, token);
        token
    }

    /// The output side of a firing: mint an id and push a token whose type
    /// was checked when the transition was declared.
    ///
    /// [`insert_erased`](Net::insert_erased) without the two things stage
    /// three does not need. There is nothing to blame in a type mismatch,
    /// because the transition function's return type was matched against
    /// the output place's type at compile time; and there is no
    /// [`Added`](Event::Added), because a firing reports every token it
    /// produced together in its [`Landed`](Event::Landed). Insertion from
    /// outside the net ([`push_erased`](Net::push_erased)) and the
    /// builder's seeds are unaffected.
    pub(crate) fn push_produced(
        &mut self,
        place: PlaceId,
        value: ErasedToken,
        values: Option<crate::index::KeyValues>,
    ) -> TokenId {
        self.insert_read(place, value, values)
    }

    /// Checks a whole batch before any of it is written: the place exists,
    /// every token in it has the place's type, the place takes every token's
    /// keys, and an arc's reach takes its nets. Gives the batch back, each
    /// token with its key values, which are worked out here and nowhere
    /// else on the way in, so that one write asks each key function once.
    ///
    /// This is what makes an [`Extend`](crate::Command::Extend) or a
    /// [`SetTokens`](crate::Command::SetTokens) all-or-nothing. Without it a
    /// batch whose third token is of the wrong type would leave the first two
    /// behind, and an observer would have seen two
    /// [`Added`](Event::Added) events for a command that was rejected.
    pub(crate) fn check_tokens(
        &self,
        place: PlaceId,
        tokens: Vec<ErasedToken>,
        found: &'static str,
    ) -> Result<Vec<CheckedToken>, NetError> {
        let slot = self
            .places
            .get(place.0 as usize)
            .ok_or(NetError::NoSuchPlace { place })?;
        for token in &tokens {
            // `(**token).type_id()`: the inner `dyn Any`'s type, not the
            // `Arc`'s. See [`insert_erased`](Net::insert_erased).
            if (**token).type_id() != slot.meta.type_id {
                return Err(NetError::TypeMismatch {
                    place,
                    name: slot.meta.name.clone(),
                    expected: slot.meta.type_name,
                    found,
                });
            }
        }
        let tokens = tokens
            .into_iter()
            .map(|token| {
                let keys = self
                    .read_keys(place, &*token)
                    .map_err(NetError::KeyRefused)?;
                Ok((token, keys))
            })
            .collect::<Result<Vec<CheckedToken>, NetError>>()?;
        for (token, _) in &tokens {
            self.admit_reach(place, token)?;
        }
        Ok(tokens)
    }

    /// The shared body of [`extend`](Net::extend) and
    /// [`Command::Extend`](crate::Command::Extend), of a batch
    /// [`check_tokens`](Net::check_tokens) gave back: check the rest of
    /// what refuses it, then push every token with its
    /// [`Added`](Event::Added), several [one change](Net::one_change).
    pub(crate) fn extend_checked(
        &mut self,
        place: PlaceId,
        tokens: Vec<CheckedToken>,
    ) -> Result<Vec<TokenId>, NetError> {
        // The whole batch before any of it is written: its room, and the
        // nets its tokens carry.
        self.check_room(place, tokens.len(), 0)?;
        self.admit_all_nets(place, &tokens)?;
        let several = tokens.len() > 1;
        let push = |net: &mut Net| net.push_all_checked(place, tokens);
        Ok(if several {
            self.one_change(push)
        } else {
            push(self)
        })
    }

    /// [`admit_nets`](Net::admit_nets) for every token of a batch.
    fn admit_all_nets(&self, place: PlaceId, tokens: &[CheckedToken]) -> Result<(), NetError> {
        tokens
            .iter()
            .try_for_each(|(token, _)| self.admit_nets(place, token))
    }

    /// Every token of a batch checked whole into `place`, in order, each
    /// with the key values read for it.
    fn push_all_checked(&mut self, place: PlaceId, tokens: Vec<CheckedToken>) -> Vec<TokenId> {
        tokens
            .into_iter()
            .map(|(token, values)| self.push_checked(place, token, values))
            .collect()
    }

    /// The shared body of [`set_tokens`](Net::set_tokens) and
    /// [`Command::SetTokens`](crate::Command::SetTokens), of a batch
    /// [`check_tokens`](Net::check_tokens) gave back: check the rest of
    /// what refuses it, *then* clear and push, several events
    /// [one change](Net::one_change).
    ///
    /// Every check comes first, so that a refused batch leaves the place,
    /// its tokens, their ids and order and the record as they were.
    pub(crate) fn set_checked(
        &mut self,
        place: PlaceId,
        tokens: Vec<CheckedToken>,
    ) -> Result<Vec<TokenId>, NetError> {
        // A token a firing reads stays until it lands: the place is not
        // emptied under it.
        let mut leaving = 0;
        if let Some(slot) = slot_of(&self.places, place) {
            if let Some((token, _)) = slot.tokens.iter().find(|(_, value)| is_read(value)) {
                return Err(self.being_read(place, *token, SET));
            }
            leaving = slot.tokens.len();
            // Nor is a busy carrier set away.
            let present: Vec<TokenId> = slot.tokens.iter().map(|(token, _)| *token).collect();
            for token in present {
                self.admit_leaving(place, token)?;
            }
        }
        self.check_room(place, tokens.len(), leaving)?;
        self.check_minimum(place, leaving, tokens.len())?;
        self.admit_all_nets(place, &tokens)?;
        let several = leaving + tokens.len() > 1;
        let set = |net: &mut Net| {
            net.clear(place);
            net.push_all_checked(place, tokens)
        };
        Ok(if several {
            self.one_change(set)
        } else {
            set(self)
        })
    }

    /// The shared body of [`replace`](Net::replace) and
    /// [`Command::Replace`](crate::Command::Replace): type first, then the
    /// token, then the write and its [`Mutated`](Event::Mutated). `keys`
    /// are the value's key values where the caller has worked them out
    /// already ([`check_tokens`](Net::check_tokens)), and `None` where they
    /// are to be worked out here, last.
    pub(crate) fn replace_erased(
        &mut self,
        place: PlaceId,
        token: TokenId,
        (value, keys): (ErasedToken, Option<Option<crate::index::KeyValues>>),
        found: &'static str,
    ) -> Result<(), NetError> {
        if place.0 as usize >= self.places.len() {
            return Err(NetError::NoSuchPlace { place });
        }
        let read = {
            let (holder, at) = self.holder_mut(place);
            let slot = &mut holder.places[at.0 as usize];
            if (*value).type_id() != slot.meta.type_id {
                return Err(NetError::TypeMismatch {
                    place,
                    name: slot.meta.name.clone(),
                    expected: slot.meta.type_name,
                    found,
                });
            }
            let index = slot.position(token).ok_or_else(|| NetError::NoSuchToken {
                place,
                name: slot.meta.name.clone(),
                token,
            })?;
            // What a firing reads is what it still reads when it lands.
            if is_read(&slot.tokens[index].1) {
                None
            } else {
                Some(index)
            }
        };
        let Some(index) = read else {
            return Err(self.being_read(place, token, REPLACE));
        };
        // A busy carrier is not replaced: its nets would leave the tree.
        self.admit_leaving(place, token)?;
        // The new value's nets arrive in the place, as a put's do: none with
        // a firing reserved or in flight comes under this net's clock.
        self.admit_nets(place, &value)?;
        {
            let id = self.id;
            let (holder, at) = self.holder_mut(place);
            let slot = &mut holder.places[at.0 as usize];
            let values = match keys {
                Some(values) => values,
                None => {
                    checked_keys(id, place, &slot.meta, &*value).map_err(NetError::KeyRefused)?
                }
            };
            // Same token, same id, same place in the queue: only its keys
            // may have changed. The new value's are worked out, and the old
            // are those kept beside it; one that rested without keys is in
            // no posting, and enters by the new.
            let arrival = slot.tokens.arrival_at(index);
            match (
                slot.tokens.kept_at(index).and_then(KeptKeys::indexed),
                &values,
            ) {
                (Some(before), Some(after)) => {
                    holder.index.changed(&slot.meta, at, arrival, before, after);
                }
                (None, after) => {
                    holder
                        .index
                        .enter_values(&slot.meta, at, arrival, after.as_ref());
                }
                (Some(_), None) => {}
            }
            *slot.tokens.value_mut(index) = value;
            slot.tokens.set_keys(index, KeptKeys::Known(values));
        }
        self.forget_answers(place, token);
        self.touch(place);
        self.emit(|| Event::Mutated {
            place,
            token,
            firing: None,
        });
        // What the incoming value's nets logged comes after the `Mutated`,
        // under the id it takes.
        self.lift(place, token);
        Ok(())
    }

    /// The shared body of [`set_param`](Net::set_param) and
    /// [`Command::SetParam`](crate::Command::SetParam): find the parameter by
    /// its name, check the value's type against it, replace it, say so.
    /// `found` is the value's type name, for the refusal.
    pub(crate) fn set_param_erased(
        &mut self,
        name: &str,
        value: ErasedToken,
        found: &'static str,
    ) -> Result<(), NetError> {
        let Some(index) = param_slot_index(&self.params, name) else {
            return Err(NetError::NoSuchParam {
                name: name.to_owned(),
            });
        };
        // `(*value).type_id()` and not `value.type_id()`: the latter would
        // ask the `Arc` for *its* type, as on the token path.
        let slot = &self.params[index];
        if (*value).type_id() != slot.type_id {
            return Err(NetError::ParamTypeMismatch {
                name: name.to_owned(),
                expected: slot.type_name,
                found,
            });
        }
        self.params[index].set(value);
        self.kept.mark_param(index);
        self.kept.shared_answers.forget_param(name);
        // A wait between tries that reads it works its due instant out
        // again, from the same start.
        self.rework_waits();
        self.emit(|| Event::ParamChanged {
            name: name.to_owned(),
        });
        Ok(())
    }

    /// `push_erased` for a caller that still knows `T`, where the only way to
    /// fail is to use a handle from another net.
    fn push_typed<T: Send + Sync + 'static>(
        &mut self,
        place: PlaceRef<T>,
        value: T,
        method: &str,
    ) -> TokenId {
        self.checked_index(place, method);
        self.admit_or_panic(place.id(), PUT);
        self.push_erased(place.id(), Arc::new(value), type_name::<T>())
            .unwrap_or_else(|refused| panic!("{refused}"))
    }

    /// [`NetError::NoSuchPlace`] for a handle from another net: the
    /// fallible half's answer to what [`checked_index`](Net::checked_index)
    /// panics on.
    fn own<T>(&self, place: PlaceRef<T>) -> Result<(), NetError> {
        if place.net() == self.id {
            Ok(())
        } else {
            Err(NetError::NoSuchPlace { place: place.id() })
        }
    }

    /// The index of a handle in this net, or a panic naming both nets.
    ///
    /// The infallible half of the API ([`extend`](Net::extend),
    /// [`put`](Net::put), [`set_tokens`](Net::set_tokens)) has nowhere to
    /// report a foreign handle, and silently writing to whatever place sits
    /// at that index in *this* net would be the worse answer. The fallible
    /// half ([`remove`](Net::remove), [`replace`](Net::replace)) returns
    /// [`NetError::NoSuchPlace`] instead.
    fn checked_index<T>(&self, place: PlaceRef<T>, method: &str) -> usize {
        assert!(
            place.net() == self.id,
            "{}",
            foreign_place(method, place.id(), place.net(), self.id)
        );
        place.id().0 as usize
    }

    /// Removes every token of a place, emitting one
    /// [`Removed`](Event::Removed) each. An unknown place is a no-op.
    fn clear(&mut self, place: PlaceId) {
        if place.0 as usize >= self.places.len() {
            return;
        }
        let (holder, at) = self.holder_mut(place);
        let count = holder.places[at.0 as usize].tokens.len();
        // One at a time, oldest first, each told as it leaves, unindexed by
        // the keys kept beside it.
        for _ in 0..count {
            let (holder, at) = self.holder_mut(place);
            let slot = &mut holder.places[at.0 as usize];
            let removed = slot.tokens.remove(0).expect("a token for each read");
            holder
                .index
                .left(&slot.meta, at, removed.arrival, removed.keys.indexed());
            self.touch(place);
            let token = removed.token;
            self.emit(|| Event::Removed {
                place,
                token,
                firing: None,
            });
        }
    }
}

impl fmt::Debug for Net {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = f.debug_struct("Net");
        out.field("id", &self.id)
            .field("places", &self.places)
            .field("transitions", &self.transitions)
            // Type names only: a parameter value is never printed (DESIGN
            // §10), and `ParamSlot`'s own `Debug` is what says so.
            .field("params", &self.params)
            .field("state_counter", &self.state_counter)
            .field("topology_counter", &self.topology_counter)
            .field("selector", &self.selector)
            .field("tie_break", &self.tie_break)
            .field("clock", &self.clock)
            .field("last_pick", &self.last_pick)
            .field("ring_cursor", &self.ring_cursor)
            .field("resettable", &self.resettable)
            .field("exposed", &self.exposed)
            .field("held", &self.is_held())
            .field(
                "shielded_by",
                &self.live_shield().map(|around| around.name.clone()),
            )
            .field("observation", &self.observation)
            .field(
                "controls",
                &self
                    .controls
                    .iter()
                    .map(|control| control.name())
                    .collect::<Vec<_>>(),
            )
            .field("groups", &self.groups)
            .field("index", &self.index);
        #[cfg(feature = "serde")]
        out.field("template", &self.template())
            .field("templates", &self.templates);
        out.finish()
    }
}

// ----- the read API, over places alone -------------------------------------
//
// A [`Snapshot`](crate::Snapshot) is the net's state without its functions,
// and a reader must be able to ask it the same questions in the same words.
// These functions are those questions, written once over a plain slice of
// places, and both `Net` and `Snapshot` are thin typed wrappers around
// them, which is also why a snapshot's labels and JSON come out exactly as
// the net's do: it carries the same [`PlaceMeta`](crate::place::PlaceMeta)
// vtables.

/// The slot that holds a place's tokens: the place's own, or, for a window,
/// its port's slot in the subnet, read by reference. `None` for a place that
/// is not there.
///
/// Every reader of a place's tokens asks this rather than indexing the
/// places itself, so that a port reads the same from either net. A window
/// whose subnet place holds no subnet holds the port's tokens itself: a
/// [`Snapshot`](crate::Snapshot)'s windows do, since a snapshot keeps a
/// snapshot of each subnet beside its places rather than the subnet.
#[inline]
pub(crate) fn slot_of(places: &[impl Borrow<PlaceSlot>], place: PlaceId) -> Option<&PlaceSlot> {
    let slot = places.get(place.0 as usize)?.borrow();
    match slot.meta.window {
        None => Some(slot),
        Some(window) => Some(port_slot(places, window).unwrap_or(slot)),
    }
}

/// The port's slot in the subnet behind a window: [`slot_of`]'s other
/// branch, kept out of line so that a net without subnet places reads its
/// places as it always has. `None` where the subnet place holds no subnet,
/// as in a snapshot.
#[cold]
fn port_slot(places: &[impl Borrow<PlaceSlot>], window: Window) -> Option<&PlaceSlot> {
    let subnet = places
        .get(window.subnet.0 as usize)?
        .borrow()
        .subnet
        .as_deref()?;
    subnet.net.places.get(window.port.0 as usize)
}

/// Every place, in id order, with its name, token type and live count, and
/// the name of its group among `groups`, the net's in declared order.
pub(crate) fn places_of<'a>(
    places: &'a [impl Borrow<PlaceSlot>],
    groups: &'a [String],
) -> impl Iterator<Item = (PlaceId, PlaceInfo<'a>)> {
    places.iter().enumerate().map(|(index, slot)| {
        let slot = slot.borrow();
        // The index is where the id came from in the first place.
        let id = PlaceId(index as u32);
        let info = PlaceInfo {
            name: &slot.meta.name,
            type_name: slot.meta.type_name,
            count: count_in(places, id),
            #[cfg(feature = "serde")]
            serializable: slot.meta.to_json.is_some(),
            #[cfg(not(feature = "serde"))]
            serializable: false,
            nested: slot.meta.nested.is_some(),
            stepping: slot.meta.holds_nets().then_some(slot.meta.stepping),
            keys: slot
                .meta
                .keys
                .as_ref()
                .map_or(&[], |keys| &keys.declared[..]),
            style: slot.meta.place_style,
            subnet: slot.meta.subnet,
            port: slot.meta.port,
            port_of: slot.meta.window.map(|window| window.subnet),
            group: group_name(groups, slot.meta.group),
            capacity: slot.meta.capacity,
            minimum: slot.meta.minimum,
        };
        (id, info)
    })
}

/// The name of the group at `group` in a net's declared order, for the
/// read API.
pub(crate) fn group_name(groups: &[String], group: Option<u32>) -> Option<&str> {
    group.map(|index| groups[index as usize].as_str())
}

/// A token on its way into a place, its type and keys checked, with the key
/// values worked out for it ([`Net::check_tokens`]).
pub(crate) type CheckedToken = (ErasedToken, Option<crate::index::KeyValues>);

/// The first of a token's key values, read already, that the place's
/// declaration refuses, as a [`KeyRefused`](crate::KeyRefused) of a token
/// for `place`, a place of the net `net`; `None` for a place without keys
/// or values it takes.
pub(crate) fn refused_key(
    net: NetId,
    place: PlaceId,
    meta: &crate::place::PlaceMeta,
    values: Option<&[Option<crate::KeyValue>]>,
) -> Option<crate::KeyRefused> {
    let (keys, values) = (meta.keys.as_ref()?, values?);
    let (key, value) = keys.refused(values)?;
    Some(crate::KeyRefused::new(
        net,
        place,
        meta.name.clone(),
        key,
        crate::KeyFault::NotFinite(value),
        None,
    ))
}

/// A token's key values for a place, `None` for a place without keys, or
/// the first key the place refuses: a value it refuses, or a key function
/// that panics, whose panic is caught here so that it refuses the token
/// rather than reaching the caller. What every token that enters a place is
/// read with first: an inject, a seed, an import, and a firing's outputs
/// before any lands.
pub(crate) fn checked_keys(
    net: NetId,
    place: PlaceId,
    meta: &crate::place::PlaceMeta,
    value: &dyn std::any::Any,
) -> Result<Option<crate::index::KeyValues>, Box<crate::KeyRefused>> {
    let Some(keys) = &meta.keys else {
        return Ok(None);
    };
    let mut values = Vec::with_capacity(keys.names.len());
    for (position, name) in keys.names.iter().enumerate() {
        let read =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| keys.value(position, value)));
        match read {
            Ok(read) => values.push(read),
            Err(payload) => {
                return Err(Box::new(crate::KeyRefused::new(
                    net,
                    place,
                    meta.name.clone(),
                    name,
                    crate::KeyFault::Panicked(crate::Panicked::from_payload(payload).message),
                    None,
                )));
            }
        }
    }
    match refused_key(net, place, meta, Some(&values)) {
        Some(refused) => Err(Box::new(refused)),
        None => Ok(Some(values)),
    }
}

/// Every arc of a net, given its transitions in id order: inputs then
/// outputs, transition by transition.
///
/// Written once so that [`Net::arcs`] and
/// [`Snapshot::arcs`](crate::Snapshot::arcs) cannot disagree: both hand it
/// their own read API.
pub(crate) fn arcs_of<'a>(
    transitions: impl Iterator<Item = (TransitionId, TransitionInfo<'a>)>,
) -> impl Iterator<Item = ArcInfo> {
    transitions.flat_map(|(transition, info)| {
        let inputs = info
            .inputs
            .iter()
            .zip(info.input_names)
            .zip(info.filters)
            .zip(info.reaches)
            .zip(info.cancels_reserved)
            .map(
                move |((((&(place, kind), name), filter), reaches), &cancels_reserved)| {
                    ArcInfo::Input {
                        name: name.clone(),
                        place,
                        transition,
                        kind,
                        filter: filter.clone(),
                        reaches: reaches.clone(),
                        cancels_reserved,
                    }
                },
            );
        let outputs = info
            .outputs
            .iter()
            .zip(info.output_names)
            .zip(info.output_counts)
            .zip(info.passes_on)
            .map(
                move |(((&place, name), count), passes_on)| ArcInfo::Output {
                    name: name.clone(),
                    transition,
                    place,
                    count: count.clone(),
                    passes_on: passes_on.clone(),
                },
            );
        inputs.chain(outputs)
    })
}

/// The id of the place with this name, if there is one.
///
/// A window is not found by name: it is named by its subnet place and its
/// port, and its name is its port's, unique only among that subnet's ports.
pub(crate) fn place_named_in(places: &[impl Borrow<PlaceSlot>], name: &str) -> Option<PlaceId> {
    places
        .iter()
        .position(|slot| {
            let meta = &slot.borrow().meta;
            meta.name == name && meta.window.is_none()
        })
        .map(|index| PlaceId(index as u32))
}

/// How many tokens a place holds; an unknown place counts zero.
pub(crate) fn count_in(places: &[impl Borrow<PlaceSlot>], place: PlaceId) -> usize {
    slot_of(places, place).map_or(0, |slot| slot.tokens.len())
}

/// The tokens of a place, oldest first and erased.
pub(crate) fn tokens_in(
    places: &[impl Borrow<PlaceSlot>],
    place: PlaceId,
) -> impl Iterator<Item = (TokenId, &dyn Any)> {
    slot_of(places, place).into_iter().flat_map(|slot| {
        slot.tokens.iter().map(|(id, value)| {
            // `dyn Any + Send + Sync` unsizes to plain `dyn Any`; the
            // auto traits matter to the net, not to a reader.
            let value: &dyn Any = &**value;
            (*id, value)
        })
    })
}

/// One token of a place, downcast to `T`.
pub(crate) fn token_in<T: 'static>(
    places: &[impl Borrow<PlaceSlot>],
    place: PlaceId,
    token: TokenId,
) -> Option<&T> {
    let slot = slot_of(places, place)?;
    let index = slot.position(token)?;
    slot.tokens[index].1.downcast_ref::<T>()
}

/// One token rendered with its type's `Debug`, truncated to `limit`.
pub(crate) fn label_in(
    places: &[impl Borrow<PlaceSlot>],
    place: PlaceId,
    token: TokenId,
    limit: usize,
) -> Option<String> {
    debug_in(places, place, token).map(|text| truncate_label(text, limit))
}

/// One token's full `Debug` rendering, the text a label is cut from.
pub(crate) fn debug_in(
    places: &[impl Borrow<PlaceSlot>],
    place: PlaceId,
    token: TokenId,
) -> Option<String> {
    let slot = slot_of(places, place)?;
    let index = slot.position(token)?;
    Some((slot.meta.debug)(&*slot.tokens[index].1))
}

/// One token as JSON, or why it has none, for a place that recorded an
/// encoder.
#[cfg(feature = "serde")]
pub(crate) fn json_in(
    places: &[impl Borrow<PlaceSlot>],
    place: PlaceId,
    token: TokenId,
) -> Option<Result<serde_json::Value, crate::NoJsonForm>> {
    let slot = slot_of(places, place)?;
    let to_json = slot.meta.to_json?;
    let index = slot.position(token)?;
    Some(crate::place::json_of(to_json, &*slot.tokens[index].1))
}

/// Cuts `text` to `limit` characters, on a character boundary, appending
/// `"..."` if anything was cut.
///
/// `char_indices().nth(limit)` is both the test and the cut point: it yields
/// `Some` exactly when there is a `limit + 1`-th character, and its byte
/// offset is where the first `limit` characters end.
pub(crate) fn truncate_label(mut text: String, limit: usize) -> String {
    if let Some((byte, _)) = text.char_indices().nth(limit) {
        text.truncate(byte);
        text.push_str("...");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::truncate_label;

    #[test]
    fn short_labels_are_untouched() {
        assert_eq!(truncate_label("abc".to_owned(), 3), "abc");
    }

    #[test]
    fn long_labels_are_cut_and_marked() {
        assert_eq!(truncate_label("abcd".to_owned(), 3), "abc...");
    }

    #[test]
    fn multibyte_labels_are_cut_on_a_character_boundary() {
        // Four characters, eight bytes: a naive byte truncation at 3 would
        // split a character and panic.
        let cut = truncate_label("日本語x".to_owned(), 3);
        assert_eq!(cut, "日本語...");
    }

    #[test]
    fn a_zero_limit_keeps_nothing() {
        assert_eq!(truncate_label("abc".to_owned(), 0), "...");
    }
}
