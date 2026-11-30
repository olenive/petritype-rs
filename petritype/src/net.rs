//! The net itself: token storage, the read API and external input.
//!
//! Firing is the other half of `Net`, and lives in [`crate::firing`]: which
//! transitions could fire, which one does, and what one firing changes.

use std::any::{Any, TypeId, type_name};
use std::borrow::Borrow;
use std::fmt;

use crate::closed::{ADD, DRAIN_EVENTS, PUT, REMOVE, REPLACE, SET, SET_PARAM};
use crate::command::ERASED;
use crate::edge::EdgeInfo;
use crate::error::NetError;
use crate::event::Event;
use crate::firing::{Selector, TieBreak};
use crate::ids::{NetId, PlaceId, PlaceRef, TokenId, TransitionId, foreign_place};
use crate::index::KeyIndex;
use crate::nested::{Stepping, lift_from};
use crate::param::{ParamSlot, param_of, param_slot_index};
use crate::place::{ErasedToken, PlaceSlot, Window, erase_all};
use crate::said::{NetMention, Said};
use crate::style::{PlaceStyle, Style};
use crate::topology::Topology;
use crate::transition::{TransitionInfo, TransitionSlot};

/// One entry of a net's log: an event, and beside a
/// [`Failed`](Event::Failed) what its error said, when it is the library's.
pub(crate) type Logged = (Event, Option<Box<Said>>);

/// The text of the [`Failed`](Event::Failed) that `event` is, or wraps at
/// any depth.
fn failed_error(event: &mut Event) -> Option<&mut String> {
    match event {
        Event::Failed { error, .. } => Some(error),
        Event::Nested { event, .. } | Event::Subnet { event, .. } => failed_error(event),
        _ => None,
    }
}

/// A built net: places, their tokens, and the log of what has changed.
///
/// A net is created by [`NetBuilder::build`](crate::NetBuilder::build) and
/// changed only through `&mut self` methods, so there is exactly one writer at
/// a time. An observer holds the same `&mut Net` between steps: it reads the
/// marking with [`places`](Net::places) / [`tokens`](Net::tokens) /
/// [`label`](Net::label) and follows changes with
/// [`drain_events`](Net::drain_events).
pub struct Net {
    /// Stamped into every [`PlaceRef`] this net's builder handed out, and
    /// compared before any of them is used as an index.
    pub(crate) id: NetId,
    /// Indexed by [`PlaceId`]; ids are never reused, so this vector only grows.
    pub(crate) places: Vec<PlaceSlot>,
    /// Indexed by [`TransitionId`], in declaration order.
    pub(crate) transitions: Vec<TransitionSlot>,
    /// The parameter values, one per type, in the order the builder first
    /// heard of each type (DESIGN §10).
    ///
    /// A short linear list keyed by [`TypeId`] rather than a map: a net has a
    /// handful of parameters at most, and a scan over that many `TypeId`s
    /// beats hashing one. It never grows or shrinks after
    /// [`build`](crate::NetBuilder::build): only the values are replaced,
    /// by [`set_param`](Net::set_param).
    pub(crate) params: Vec<ParamSlot>,
    /// The id the next token will get. Monotonic for the life of the net.
    pub(crate) next_token_id: u64,
    /// Bumped by connectivity changes only. Nothing in this version bumps it.
    pub(crate) topology_counter: u64,
    /// Bumped once per state-changing event.
    pub(crate) state_counter: u64,
    /// Completed firings. A statistic, not a change counter.
    pub(crate) fired_count: u64,
    /// How [`step`](Net::step) chooses among the fireable transitions, or
    /// `None` for the default (highest priority, ties by `tie_break`). Set by
    /// [`set_selector`](Net::set_selector).
    pub(crate) selector: Option<Selector>,
    /// How the default selector breaks ties. Set by the builder or by
    /// [`set_tie_break`](Net::set_tie_break).
    pub(crate) tie_break: TieBreak,
    /// The default selector's last choice taken to be fired: the cursor of
    /// [`TieBreak::RoundRobin`], moved by [`step`](Net::step) and
    /// [`choose`](Net::choose). In memory only: never saved or forked.
    pub(crate) last_pick: Option<TransitionId>,
    /// The member of this net's ring that took the last turn in it: this
    /// net's own id, or the nested id of a net in a take-turns place
    /// ([`Stepping`]). In memory only: never saved or forked.
    pub(crate) ring_cursor: Option<NetId>,
    /// Whether the author declared the net safe to rebuild as a reset. See
    /// [`is_resettable`](Net::is_resettable).
    pub(crate) resettable: bool,
    /// Whether the definition declared the net open
    /// ([`NetBuilder::open`](crate::NetBuilder::open)): part of the
    /// definition, never saved. See [`is_open`](Net::is_open).
    pub(crate) open: bool,
    /// The mark of the firing whose body holds this net, if one does: a
    /// [`Weak`](std::sync::Weak) to that firing's hold, which lapses when
    /// the firing ends, and what the body may write here (DESIGN §6.9).
    /// Never saved, forked or copied.
    pub(crate) held: Option<crate::closed::Mark>,
    /// The nearest closed net around this one, while a
    /// [`nested_scope`](Net::nested_scope) or
    /// [`subnet_scope`](Net::subnet_scope) has lent it from inside one: a
    /// [`Weak`](std::sync::Weak) to what that scope keeps of it, which
    /// lapses when the scope ends, however it ends (DESIGN §6.9). Never
    /// saved, forked or copied.
    pub(crate) shield: Option<std::sync::Weak<crate::closed::Shield>>,
    /// True while [`press`](Net::press) runs one of this net's own
    /// controls' handlers, which are inside the net and write where they
    /// like.
    pub(crate) inside: bool,
    /// Maximum number of characters in a [`label`](Net::label).
    pub(crate) label_limit: usize,
    /// Appended to by the net, drained by the driver.
    pub(crate) events: Vec<Event>,
    /// Beside `events`, one entry each: what the error a firing failed with
    /// said, beside its [`Failed`](Event::Failed), lifted or not, when it is
    /// the library's, and `None` beside every other event. Never saved,
    /// forked or copied.
    pub(crate) said: Vec<Option<Box<Said>>>,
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
    /// Whether one of this net's own places holds nets, a nested place or a
    /// subnet place, whatever its stepping rule: what a deep step walks.
    /// Fixed at build, as the places are, so a flat net's deep step is its
    /// own step and nothing more.
    pub(crate) holds_nets: bool,
    /// The template that built this net, if one did: what lets it be saved
    /// and [forked](Net::fork) (DESIGN §6.6). Set by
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
    /// [`Net::step_deep`] runs. A renderer may badge such a place, or offer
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
    /// The keys the place derives from each of its tokens, in the order
    /// [`NetBuilder::keys`](crate::NetBuilder::keys) declared them; empty for
    /// a place without keys. What a viewer lists in a filter bar, before any
    /// token is there to ask. Borrowed from the net, so that `PlaceInfo`
    /// stays `Copy`.
    pub key_names: &'a [&'static str],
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
}

impl Net {
    // ----- read API -------------------------------------------------------

    /// This net's id, the one every [`PlaceRef`] it handed out carries.
    ///
    /// Two nets built from two builders never share an id, so a handle can
    /// always say which net it means. That is what makes composition, where
    /// an inner net is the body of an outer net's transition, safe to write.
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
    /// edges and its output places.
    ///
    /// ```
    /// # use petritype::{EdgeKind, NetBuilder, TakeEdge};
    /// # let mut b = NetBuilder::new();
    /// # let inbox = b.place::<u32>("Inbox");
    /// # let out = b.place::<u32>("Out");
    /// # b.transition("Double", (TakeEdge(inbox),), (out,), |n: u32| (n * 2,));
    /// # let net = b.build().unwrap();
    /// let (id, info) = net.transitions().next().unwrap();
    /// assert_eq!(info.name, "Double");
    /// assert_eq!(info.inputs, [(inbox.id(), EdgeKind::Take)]);
    /// assert!(info.params.is_empty(), "no parameters declared");
    /// assert_eq!(info.outputs, [out.id()]);
    /// assert!(info.enabled, "the switch is on");
    /// assert!(!info.in_flight, "nothing has been launched");
    /// assert!(info.detachable, "no mutating edge, so it may run off the net");
    /// assert_eq!(net.transition_named("Double"), Some(id));
    /// ```
    pub fn transitions(&self) -> impl Iterator<Item = (TransitionId, TransitionInfo<'_>)> {
        self.transitions.iter().enumerate().map(|(index, slot)| {
            // The index is where the id came from in the first place.
            let id = TransitionId(index as u32);
            let info = TransitionInfo {
                name: &slot.name,
                inputs: &slot.inputs,
                filters: &slot.filters,
                reaches: &slot.reaches,
                params: &slot.params,
                outputs: &slot.outputs,
                positional: slot.positional,
                enabled: slot.enabled,
                // An empty body slot is the in-flight mark: there is no
                // register of airborne firings to consult.
                in_flight: slot.body.is_none(),
                detachable: slot.detachable,
                group: group_name(&self.groups, slot.group),
            };
            (id, info)
        })
    }

    /// Every edge of the net, as a diagram draws it: transition by
    /// transition in declaration order, each one's input edges in
    /// declaration order and then its output edges. A transition's
    /// consuming edges are thus in the order its events' `consumed` names
    /// the tokens they take, edge by edge.
    ///
    /// The same wiring [`transitions`](Net::transitions) reports, one edge at
    /// a time and with both endpoints named, which is the form a layout or a
    /// DOT file is built from. It is topology, so it only changes when
    /// [`topology_counter`](Net::topology_counter) does: never in this
    /// version, where a net is wired once and then run.
    ///
    /// ```
    /// # use petritype::{EdgeInfo, EdgeKind, NetBuilder, SnapshotEdge, TakeEdge};
    /// # #[derive(Debug, Clone)] struct Parcel { id: u32, weight: f32 }
    /// # #[derive(Debug, Clone)] struct Config { max_weight: f32 }
    /// # let mut b = NetBuilder::new();
    /// let inbox = b.place::<Parcel>("Inbox");
    /// let heavy = b.place::<Parcel>("Heavy");
    /// let config = b.place::<Config>("Config");
    /// let weigh = b
    ///     .transition(
    ///         "Weigh",
    ///         (TakeEdge(inbox), SnapshotEdge(config)),
    ///         (heavy,),
    ///         |parcel: Parcel, cfg: Config| (Some(parcel).filter(|p| p.weight > cfg.max_weight),),
    ///     )
    ///     .id();
    /// let net = b.build()?;
    ///
    /// assert_eq!(
    ///     net.edges().collect::<Vec<_>>(),
    ///     [
    ///         EdgeInfo::Input { place: inbox.id(), transition: weigh, kind: EdgeKind::Take, filter: None, reaches: vec![] },
    ///         EdgeInfo::Input { place: config.id(), transition: weigh, kind: EdgeKind::Snapshot, filter: None, reaches: vec![] },
    ///         EdgeInfo::Output { transition: weigh, place: heavy.id(), slot: 0 },
    ///     ],
    /// );
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    ///
    /// A place nothing reads or writes appears in no edge; it is still a
    /// node, and [`places`](Net::places) is where a diagram gets its nodes.
    /// A keyed edge ([`TakeWhereEdge`](crate::TakeWhereEdge),
    /// [`MutateWhereEdge`](crate::MutateWhereEdge)) carries its filter in
    /// `filter`, which is `None` on every other input edge.
    pub fn edges(&self) -> impl Iterator<Item = EdgeInfo> {
        edges_of(self.transitions())
    }

    /// The shape of the net, owned: its places, transitions and edges, with
    /// no tokens and no switches. See [`Topology`].
    ///
    /// ```
    /// # use petritype::{NetBuilder, TakeEdge};
    /// # let mut b = NetBuilder::new();
    /// # let inbox = b.place::<u32>("Inbox");
    /// # b.port(inbox);
    /// # let out = b.place::<u32>("Out");
    /// # b.transition("Double", (TakeEdge(inbox),), (out,), |n: u32| (n * 2,));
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
            self.edges(),
            self.groups(),
            self.topology_counter,
        )
    }

    /// The id of the transition with this name, if the net has one. Names are
    /// unique: [`build`](crate::NetBuilder::build) rejects duplicates.
    pub fn transition_named(&self, name: &str) -> Option<TransitionId> {
        self.transitions
            .iter()
            .position(|slot| slot.name == name)
            .map(|index| TransitionId(index as u32))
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
    /// For code that holds a net it did not build: a body handed a token
    /// whose inner net it reaches into, which knows the inner places by name
    /// and type but was never given their handles. The type is checked by
    /// [`TypeId`], so a wrong guess is `None` rather than a handle that
    /// would panic later.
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

    /// How many tokens a place holds. An unknown place counts zero, so this is
    /// usable straight inside a guard.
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
    /// `NaN` or an infinity, which JSON has no number for (since
    /// 2026-11-28; until then this was a bare value, the refusal's text
    /// standing in for it and `null` for such a number). A program that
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

    /// The current value of the parameter of type `T`, or `None` if this net
    /// has no parameter of that type.
    ///
    /// The borrow is the net's own value, not a clone: a body is handed a
    /// copy because it may run elsewhere, but a reader holding `&Net` can
    /// simply look. That is what makes a parameter usable from a
    /// [guard](crate::TransitionBuilder::guard), which is asked with the
    /// whole net in hand:
    ///
    /// ```
    /// # use petritype::{NetBuilder, TakeEdge};
    /// #[derive(Clone)]
    /// struct Paused(bool);
    ///
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<u32>("Inbox");
    /// let out = b.place::<u32>("Out");
    /// b.seed(inbox, [1]);
    /// b.param(Paused(true));
    /// let double = b
    ///     .transition("Double", (TakeEdge(inbox),), (out,), |n: u32| (n * 2,))
    ///     .guard(|net| !net.param::<Paused>().is_some_and(|p| p.0))
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// assert!(!net.is_fireable(double), "paused");
    /// net.set_param(Paused(false))?;
    /// assert!(net.is_fireable(double));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn param<T: 'static>(&self) -> Option<&T> {
        param_of::<T>(&self.params)
    }

    /// The wire name of this net's parameter whose type is `type_name`, as
    /// given to
    /// [`serializable_param`](crate::NetBuilder::serializable_param); `None`
    /// for a parameter registered without one, or for a type this net has
    /// no parameter of.
    ///
    /// [`Event::ParamChanged`] names a parameter by its type name alone, the
    /// one thing about a parameter the log ever tells. A reader that speaks
    /// a wire protocol says the name the parameter travels under instead,
    /// and this is where it finds it, for a change it did not ask for
    /// itself, such as an outer body setting an inner net's parameter.
    ///
    /// ```
    /// # use petritype::{Event, NetBuilder};
    /// #[derive(Clone, serde::Serialize, serde::Deserialize)]
    /// struct Paused(bool);
    ///
    /// let mut b = NetBuilder::new();
    /// b.param(Paused(false));
    /// b.serializable_param::<Paused>("paused");
    /// let mut net = b.build()?;
    ///
    /// net.set_param(Paused(true))?;
    /// let Some(Event::ParamChanged { type_name }) = net.drain_events().next() else {
    ///     unreachable!("one change, one event")
    /// };
    /// assert_eq!(net.param_name(type_name), Some("paused"));
    /// assert_eq!(net.param_name("u32"), None, "no parameter of that type");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    #[cfg(feature = "serde")]
    pub fn param_name(&self, type_name: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|slot| slot.type_name == type_name)?
            .name
            .as_deref()
    }

    /// Increments when the net's connectivity changes. Nothing in this
    /// version changes connectivity after `build`, so it stays at zero; a
    /// view that lays out nodes and edges can already watch it.
    pub fn topology_counter(&self) -> u64 {
        self.topology_counter
    }

    /// A change tick for observers: it increments once per state-changing
    /// event emitted after the net was built. A view that has seen counter
    /// *n* and sees *n* again needs no refresh.
    ///
    /// A freshly built net is at zero however it was seeded: the initial
    /// marking is setup, not a change. It is also not a firing count; that is
    /// [`fired_count`](Net::fired_count).
    pub fn state_counter(&self) -> u64 {
        self.state_counter
    }

    /// How many firings of this net's own transitions have succeeded since
    /// it was built, restored or forked: one for each
    /// [`Event::Fired`](crate::Event::Fired) and each
    /// [`Event::Distributed`](crate::Event::Distributed) it logs, drained or
    /// not. A failed firing is not counted, and neither is a firing of a net
    /// inside this one, which that net counts. The statistic
    /// [`state_counter`](Net::state_counter) is deliberately not.
    pub fn fired_count(&self) -> u64 {
        self.fired_count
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
    /// A net cannot be cloned (its bodies are closures), so "reset" can
    /// only mean building it again from the function that built it. Whether
    /// that really gives back an equivalent starting state is something only
    /// the author knows: a body may write files, call a network service,
    /// draw random numbers or touch global state, and none of that is undone
    /// by building a new net. So the author says so, and a tool that offers
    /// a reset (the Bevy visualiser's Reset button) refuses for a net
    /// that does not. False unless declared.
    pub fn is_resettable(&self) -> bool {
        self.resettable
    }

    // ----- events ---------------------------------------------------------

    /// Takes the events logged since the last drain, in order.
    ///
    /// The log is unbounded until drained, so a long-running driver should
    /// drain every step even if it ignores what it gets.
    ///
    /// ```
    /// # use petritype::{Event, NetBuilder};
    /// # let mut b = NetBuilder::new();
    /// # let inbox = b.place::<u32>("Inbox");
    /// # b.port(inbox);
    /// # let mut net = b.build().unwrap();
    /// let token = net.put(inbox, 7);
    /// let events: Vec<Event> = net.drain_events().collect();
    /// assert_eq!(events, [Event::Added { place: inbox.id(), token }]);
    /// assert_eq!(net.drain_events().count(), 0);
    /// ```
    ///
    /// # Panics
    ///
    /// When a body of the net around this one holds it (since 2026-11-28):
    /// its events go to the log of the net around it, which lifts them as
    /// the firing ends, so the body's firing fails with
    /// [`NetError::HeldByBody`]. A body reads the net's marking instead.
    pub fn drain_events(&mut self) -> std::vec::Drain<'_, Event> {
        self.admit_knob_or_panic(DRAIN_EVENTS);
        self.said.clear();
        self.events.drain(..)
    }

    /// [`drain_events`](Net::drain_events), the text of each
    /// [`Event::Failed`], lifted or not, written for a reader outside the
    /// process (since 2026-11-30): when the firing failed with an error of
    /// this library, every place and transition it names is named by its
    /// name alone, without the id its message writes beside it, and every
    /// net it names is written by `name`, given what the failure knew of the
    /// net ([`NetMention`]). A failure the body of a firing passed on, from
    /// a net the firing held, says so with the nets that net's firing knew.
    /// Every other event, and a failure with an error of its body's own, is
    /// as `drain_events` gives it.
    ///
    /// A runner writes nets by the names on its wire this way, where a
    /// message says `NetId(7)` of a net no template built. What the text is
    /// made from is kept beside the event and never in it, so nothing that
    /// saves, serialises or sends events carries it.
    ///
    /// ```
    /// use petritype::{Event, MutateEdge, Net, NetBuilder, NetError, TakeEdge};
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
    ///     (TakeEdge(orders), MutateEdge(posts)),
    ///     (),
    ///     |order: String, post: &mut Net| -> Result<(), NetError> {
    ///         let ledger = post.place_ref::<String>("Ledger").expect("a post");
    ///         post.try_put(ledger, order).map(drop)
    ///     },
    /// );
    /// let mut office = b.build()?;
    /// let forge = office.transition_named("Forge").expect("Forge");
    /// assert!(office.fire(forge).is_err());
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
    ///         "cannot put a token into \"Ledger\" from outside the post, which is closed: from \
    ///          outside it, tokens are written only at its ports, and \"Ledger\" is not one. \
    ///          Mark the place as a port, start the net with the token in its definition, or \
    ///          declare the net open"
    ///     )
    /// );
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    ///
    /// # Panics
    ///
    /// As [`drain_events`](Net::drain_events) does, when a body of the net
    /// around this one holds it.
    pub fn drain_events_naming(
        &mut self,
        mut name: impl FnMut(NetMention<'_>) -> String,
    ) -> Vec<Event> {
        self.admit_knob_or_panic(DRAIN_EVENTS);
        self.take_events()
            .map(|(mut event, said)| {
                if let Some(said) = said
                    && let Some(error) = failed_error(&mut event)
                {
                    *error = said.render(&mut name);
                }
                event
            })
            .collect()
    }

    /// The engine's own draining of an inner net's events, each beside
    /// what its failure said, to lift into the log of the net around it,
    /// which a body that holds the inner net does not stop.
    pub(crate) fn take_events(&mut self) -> impl Iterator<Item = Logged> + '_ {
        debug_assert_eq!(self.events.len(), self.said.len());
        self.events.drain(..).zip(self.said.drain(..))
    }

    /// Empties the log, events and what their failures said alike.
    pub(crate) fn forget_events(&mut self) {
        self.events.clear();
        self.said.clear();
    }

    // ----- external input -------------------------------------------------

    /// Appends tokens to a place, in iteration order, and returns their new
    /// ids.
    ///
    /// Emits one [`Added`](Event::Added) per token and bumps
    /// [`state_counter`](Net::state_counter) once per event.
    ///
    /// The erased [`Command::Extend`](crate::Command::Extend) is the same
    /// call with the type forgotten, and goes through the same internal
    /// `extend_erased` as this one, so the two cannot drift.
    ///
    /// # Panics
    ///
    /// If `place` does not belong to this net. A `PlaceRef` is only valid
    /// for the net built from the builder that handed it out.
    ///
    /// If the rule of [closed nets](Net::is_closed) refuses the write (a
    /// place of a closed net that is not one of its ports since 2026-11-23,
    /// each [`ClosedRefusal`](crate::ClosedRefusal) since 2026-11-28), with
    /// the message of the [`NetError::ClosedNet`] that
    /// [`try_extend`](Net::try_extend) returns instead.
    /// A program in the right writes nothing new, and a body that meets it
    /// fails its firing with the error. A write that should land is put
    /// right by marking the place as a port, starting the net with the
    /// tokens in its definition, or declaring the net
    /// [open](crate::NetBuilder::open).
    pub fn extend<T, I>(&mut self, place: PlaceRef<T>, tokens: I) -> Vec<TokenId>
    where
        T: Send + Sync + 'static,
        I: IntoIterator<Item = T>,
    {
        self.checked_index(place, "extend");
        self.admit_or_panic(place.id(), ADD);
        self.extend_erased(place.id(), erase_all(tokens), type_name::<T>())
            .expect("a stamped handle indexes a place of its own type")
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
    /// assert!(matches!(refused, NetError::ClosedNet { act: "add tokens to", .. }));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`NetError::NoSuchPlace`] if `place` belongs to another net, and
    /// [`NetError::ClosedNet`] when the rule of [closed nets](Net::is_closed)
    /// refuses the write, at a place of a closed net that is not one of its
    /// ports for one.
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
        self.extend_erased(place.id(), erase_all(tokens), type_name::<T>())
    }

    /// Appends one token to a place and returns its new id. Sugar for an
    /// [`extend`](Net::extend) of one.
    ///
    /// # Panics
    ///
    /// If `place` does not belong to this net, and, with the message of
    /// the [`NetError::ClosedNet`] that [`try_put`](Net::try_put) returns
    /// instead, if the rule of [closed nets](Net::is_closed) refuses the
    /// write (since 2026-11-23). A program in the right changes
    /// nothing, and a body that meets it fails its firing with the error.
    pub fn put<T: Send + Sync + 'static>(&mut self, place: PlaceRef<T>, token: T) -> TokenId {
        self.push_typed(place, token, "put")
    }

    /// [`put`](Net::put) for a caller that handles a refusal: the new id,
    /// or the error, the net unchanged.
    ///
    /// # Errors
    ///
    /// [`NetError::NoSuchPlace`] if `place` belongs to another net, and
    /// [`NetError::ClosedNet`] when the rule of [closed nets](Net::is_closed)
    /// refuses the write, at a place of a closed net that is not one of its
    /// ports for one.
    pub fn try_put<T: Send + Sync + 'static>(
        &mut self,
        place: PlaceRef<T>,
        token: T,
    ) -> Result<TokenId, NetError> {
        self.own(place)?;
        self.admit(place.id(), PUT)?;
        self.push_erased(place.id(), Box::new(token), type_name::<T>())
    }

    /// Replaces everything in a place. An empty iterator clears it.
    ///
    /// Emits a [`Removed`](Event::Removed) for every token that was there,
    /// then an [`Added`](Event::Added) for every new one: the old tokens are
    /// gone and their ids retire, the new ones are new tokens with new ids,
    /// and a view replaying the log ends up in the same state as the net.
    ///
    /// The erased [`Command::SetTokens`](crate::Command::SetTokens) is the
    /// same call with the type forgotten, and goes through the same internal
    /// `set_erased` as this one, so the two cannot drift.
    ///
    /// # Panics
    ///
    /// If `place` does not belong to this net, and, with the message of
    /// the [`NetError::ClosedNet`] that [`try_set_tokens`](Net::try_set_tokens)
    /// returns instead, if the rule of [closed nets](Net::is_closed)
    /// refuses the write (since 2026-11-23). Either is checked before the
    /// place is emptied.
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
        self.set_erased(place.id(), erase_all(tokens), type_name::<T>())
            .expect("a stamped handle indexes a place of its own type");
    }

    /// [`set_tokens`](Net::set_tokens) for a caller that handles a refusal,
    /// the net unchanged when it is refused.
    ///
    /// # Errors
    ///
    /// [`NetError::NoSuchPlace`] if `place` belongs to another net, and
    /// [`NetError::ClosedNet`] when the rule of [closed nets](Net::is_closed)
    /// refuses the write, at a place of a closed net that is not one of its
    /// ports for one.
    pub fn try_set_tokens<T, I>(&mut self, place: PlaceRef<T>, tokens: I) -> Result<(), NetError>
    where
        T: Send + Sync + 'static,
        I: IntoIterator<Item = T>,
    {
        self.own(place)?;
        self.admit(place.id(), SET)?;
        self.set_erased(place.id(), erase_all(tokens), type_name::<T>())
            .map(drop)
    }

    /// Removes one token by id.
    ///
    /// Emits [`Removed`](Event::Removed). The id retires with the token and is
    /// never handed out again. Takes a [`PlaceId`] rather than a `PlaceRef`
    /// because removal does not care about the type, and an inspector usually
    /// only has the erased id.
    ///
    /// # Errors
    ///
    /// [`NetError::NoSuchPlace`], [`NetError::ClosedNet`] when the rule of
    /// [closed nets](Net::is_closed) refuses the write (since 2026-11-23),
    /// or [`NetError::NoSuchToken`]; the net is unchanged in each case.
    pub fn remove(&mut self, place: PlaceId, token: TokenId) -> Result<(), NetError> {
        if place.0 as usize >= self.places.len() {
            return Err(NetError::NoSuchPlace { place });
        }
        self.admit(place, REMOVE)?;
        let lifted = {
            let (holder, at) = self.holder_mut(place);
            let slot = &mut holder.places[at.0 as usize];
            let index = slot.position(token).ok_or_else(|| NetError::NoSuchToken {
                place,
                name: slot.meta.name.clone(),
                token,
            })?;
            // Its keys before it moves, so that a key extractor that panics
            // leaves it in its place, and the index as it was.
            let keys = KeyIndex::before(&slot.meta, &*slot.tokens[index].1);
            let (_, mut value) = slot
                .tokens
                .remove(index)
                .expect("the position was just found");
            holder.index.left(&slot.meta, at, token, keys);
            if slot.tokens.is_empty() {
                holder.index.emptied(at);
            }
            // A nested token's last words, before it is reported gone
            // (DESIGN §6.6, rule 5).
            match slot.meta.nested {
                Some(nested) => lift_from(nested, &mut value, place, token),
                None => Vec::new(),
            }
        };
        self.emit_all(lifted);
        self.emit(Event::Removed { place, token });
        Ok(())
    }

    /// Overwrites one token in place, keeping its id and its position in the
    /// queue.
    ///
    /// Emits [`Mutated`](Event::Mutated). This is the edit an inspector makes:
    /// the token is the same token as far as any view is concerned, so a view
    /// refreshes its label instead of destroying and recreating it.
    ///
    /// # Errors
    ///
    /// [`NetError::NoSuchPlace`] if the handle is from another net,
    /// [`NetError::ClosedNet`] when the rule of [closed nets](Net::is_closed)
    /// refuses the write (since 2026-11-23), or [`NetError::NoSuchToken`];
    /// the net is unchanged in each case. Unlike
    /// the infallible half of this API, `replace` has somewhere to report a
    /// foreign handle, so it does. ([`NetError::TypeMismatch`] is kept as a
    /// defensive check: a stamped handle always indexes a place of its own
    /// type, and the erased command route is where a type can really be
    /// wrong.)
    pub fn replace<T: Send + Sync + 'static>(
        &mut self,
        place: PlaceRef<T>,
        token: TokenId,
        value: T,
    ) -> Result<(), NetError> {
        self.own(place)?;
        self.admit(place.id(), REPLACE)?;
        self.replace_erased(place.id(), token, Box::new(value), type_name::<T>())
    }

    /// Replaces the value of the parameter of type `T`.
    ///
    /// Emits [`ParamChanged`](Event::ParamChanged) and so bumps
    /// [`state_counter`](Net::state_counter) once. The type name is all the
    /// event carries: a parameter has no `Debug` bound, deliberately, so that
    /// a secret cannot leak into a log or a label.
    ///
    /// **Atomic between steps.** A firing that has already been
    /// [launched](Net::launch) keeps the clone it was given at launch, so a
    /// body in flight is never handed a value that changes under it; the next
    /// launch sees the new one. Parameters do not affect
    /// [fireability](Net::fireable) (every parameter has a value from the
    /// moment the net is built), so replacing one enables nothing and
    /// disables nothing by itself, unless a guard reads it.
    ///
    /// ```
    /// # use petritype::{Event, NetBuilder, Param, TakeEdge};
    /// # #[derive(Clone)] struct Scale(u32);
    /// # let mut b = NetBuilder::new();
    /// # let inbox = b.place::<u32>("Inbox");
    /// # let out = b.place::<u32>("Out");
    /// # b.seed(inbox, [1, 1]);
    /// # b.param(Scale(2));
    /// # b.transition("Scale", (TakeEdge(inbox), Param::<Scale>::new()), (out,), |n: u32, s: Scale| (n * s.0,));
    /// # let mut net = b.build()?;
    /// net.step()?;
    /// net.set_param(Scale(10))?;
    /// net.step()?;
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
    /// [`NetError::NoSuchParam`] if this net has no parameter of type `T`.
    /// Parameters are fixed at [`build`](crate::NetBuilder::build): this adds
    /// none, and the net is unchanged and silent when it refuses.
    /// [`NetError::HeldByBody`] when a body of the net around this one holds
    /// it: its parameters are the program's.
    pub fn set_param<T: Clone + Send + Sync + 'static>(
        &mut self,
        value: T,
    ) -> Result<(), NetError> {
        self.admit_knob(SET_PARAM)?;
        if param_slot_index(&self.params, TypeId::of::<T>()).is_none() {
            return Err(NetError::NoSuchParam {
                type_name: type_name::<T>(),
            });
        }
        self.set_param_erased(Box::new(value))
    }

    // ----- internals ------------------------------------------------------

    /// Hands out the next token id. Ids are never reused.
    fn mint_token_id(&mut self) -> TokenId {
        let id = TokenId(self.next_token_id);
        self.next_token_id += 1;
        id
    }

    /// Appends an event and counts it as a state change. Every event the net
    /// emits is one, which is what makes
    /// [`state_counter`](Net::state_counter) a count of events: one firing
    /// bumps it once for its [`Fired`](Event::Fired) or
    /// [`Failed`](Event::Failed), plus once per
    /// [`Mutated`](Event::Mutated) a mutating edge produced.
    pub(crate) fn emit(&mut self, event: Event) {
        self.emit_logged((event, None));
    }

    /// [`emit`](Net::emit) with the refusal beside the event, for a
    /// [`Failed`](Event::Failed), its own or lifted.
    ///
    /// While a body holds this net, what a failure lifted from inside it
    /// said goes to the body's firing too, for a body that passes that
    /// failure on ([`Hold::passed`](crate::closed::Hold::passed)).
    pub(crate) fn emit_logged(&mut self, (event, said): Logged) {
        if let Some(said) = &said
            && let Some(holder) = self.holder()
        {
            holder.pass(said);
        }
        self.events.push(event);
        self.said.push(said);
        self.state_counter += 1;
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
        // the `Box` for *its* type, since `Box<dyn Any + ..>` is itself `Any`.
        if (*value).type_id() != slot.meta.type_id {
            return Err(NetError::TypeMismatch {
                place,
                name: slot.meta.name.clone(),
                expected: slot.meta.type_name,
                found,
            });
        }
        // A window's token goes into its port, under an id its subnet
        // mints: one queue and one set of ids, whichever net put it there.
        if slot.meta.window.is_some() {
            let (holder, at) = self.holder_mut(place);
            return holder.insert_erased(at, value, found);
        }
        let token = self.mint_token_id();
        let slot = &mut self.places[index];
        self.index.enter(&slot.meta, place, token, &*value);
        slot.tokens.push_back((token, value));
        Ok(token)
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
        self.emit(Event::Added { place, token });
        // A nested token says what its inner nets did before it arrived only
        // once its arrival has been announced (DESIGN §6.6, rule 5).
        self.lift(place, token);
        Ok(token)
    }

    /// The output side of a firing: mint an id and push a token whose type
    /// was checked when the transition was declared.
    ///
    /// [`insert_erased`](Net::insert_erased) without the two things stage
    /// three does not need. There is nothing to blame in a type mismatch,
    /// because the body's return type was matched against the output place's
    /// type at compile time; and there is no [`Added`](Event::Added), because
    /// a firing reports every token it produced together in one
    /// [`Fired`](Event::Fired). Insertion from outside the net
    /// ([`push_erased`](Net::push_erased)) and the builder's seeds are
    /// unaffected.
    pub(crate) fn push_produced(&mut self, place: PlaceId, value: ErasedToken) -> TokenId {
        self.insert_erased(place, value, "<produced>")
            .expect("a body's return type is matched against its output places when declared")
    }

    /// Checks a whole batch before any of it is written: the place exists,
    /// and every token in it has the place's type.
    ///
    /// This is what makes an [`Extend`](crate::Command::Extend) or a
    /// [`SetTokens`](crate::Command::SetTokens) all-or-nothing. Without it a
    /// batch whose third token is of the wrong type would leave the first two
    /// behind, and an observer would have seen two
    /// [`Added`](Event::Added) events for a command that was rejected.
    pub(crate) fn check_tokens(
        &self,
        place: PlaceId,
        tokens: &[ErasedToken],
        found: &'static str,
    ) -> Result<(), NetError> {
        let slot = self
            .places
            .get(place.0 as usize)
            .ok_or(NetError::NoSuchPlace { place })?;
        for token in tokens {
            // `(**token).type_id()`: the inner `dyn Any`'s type, not the
            // `Box`'s. See [`insert_erased`](Net::insert_erased).
            if (**token).type_id() != slot.meta.type_id {
                return Err(NetError::TypeMismatch {
                    place,
                    name: slot.meta.name.clone(),
                    expected: slot.meta.type_name,
                    found,
                });
            }
        }
        Ok(())
    }

    /// The shared body of [`extend`](Net::extend) and
    /// [`Command::Extend`](crate::Command::Extend): check the whole batch,
    /// then push every token with its [`Added`](Event::Added).
    pub(crate) fn extend_erased(
        &mut self,
        place: PlaceId,
        tokens: Vec<ErasedToken>,
        found: &'static str,
    ) -> Result<Vec<TokenId>, NetError> {
        self.check_tokens(place, &tokens, found)?;
        Ok(tokens
            .into_iter()
            .map(|token| {
                self.push_erased(place, token, found)
                    .expect("the batch was checked against this place above")
            })
            .collect())
    }

    /// The shared body of [`set_tokens`](Net::set_tokens) and
    /// [`Command::SetTokens`](crate::Command::SetTokens): check the whole
    /// batch, *then* clear and push.
    ///
    /// The check comes first so that a rejected batch does not empty the
    /// place on its way out.
    pub(crate) fn set_erased(
        &mut self,
        place: PlaceId,
        tokens: Vec<ErasedToken>,
        found: &'static str,
    ) -> Result<Vec<TokenId>, NetError> {
        self.check_tokens(place, &tokens, found)?;
        self.clear(place);
        self.extend_erased(place, tokens, found)
    }

    /// The shared body of [`replace`](Net::replace) and
    /// [`Command::Replace`](crate::Command::Replace): type first, then the
    /// token, then the write and its [`Mutated`](Event::Mutated).
    pub(crate) fn replace_erased(
        &mut self,
        place: PlaceId,
        token: TokenId,
        value: ErasedToken,
        found: &'static str,
    ) -> Result<(), NetError> {
        if place.0 as usize >= self.places.len() {
            return Err(NetError::NoSuchPlace { place });
        }
        let outgoing = {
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
            // The value going out speaks before the `Mutated`, the one coming
            // in after it, both under the id they share (DESIGN §6.6, rule 5).
            let outgoing = match slot.meta.nested {
                Some(nested) => lift_from(nested, &mut slot.tokens[index].1, place, token),
                None => Vec::new(),
            };
            // Same token, same id, same place in the queue: only its keys
            // may have changed. Both values' keys are read before either
            // changes, so a key extractor that panics on the new value
            // leaves the old one in place and indexed.
            holder
                .index
                .replacing(&slot.meta, at, token, &*slot.tokens[index].1, &*value);
            slot.tokens[index].1 = value;
            outgoing
        };
        self.emit_all(outgoing);
        self.emit(Event::Mutated { place, token });
        self.lift(place, token);
        Ok(())
    }

    /// The shared body of [`set_param`](Net::set_param) and
    /// [`Command::SetParam`](crate::Command::SetParam): find the parameter by
    /// the value's own type, replace it, say so.
    ///
    /// The lookup is by [`TypeId`], which an erased value knows, so the two
    /// routes are the same code; only the blame differs when there is no such
    /// parameter, because the typed caller can name the type and this one
    /// cannot. The [`ParamChanged`](Event::ParamChanged) event carries the
    /// *net's* name for the type, which is the real one either way.
    pub(crate) fn set_param_erased(&mut self, value: ErasedToken) -> Result<(), NetError> {
        self.admit_knob(SET_PARAM)?;
        // `(*value).type_id()` and not `value.type_id()`: the latter would
        // ask the `Box` for *its* type, as on the token path.
        let type_id = (*value).type_id();
        let Some(index) = param_slot_index(&self.params, type_id) else {
            return Err(NetError::NoSuchParam { type_name: ERASED });
        };
        self.params[index].set(value);
        let type_name = self.params[index].type_name;
        self.emit(Event::ParamChanged { type_name });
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
        self.push_erased(place.id(), Box::new(value), type_name::<T>())
            .expect("a stamped handle indexes a place of its own type")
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
    /// [`Removed`](Event::Removed) each, preceded by whatever a nested
    /// token's inner nets had logged (DESIGN §6.6, rule 5). An unknown place
    /// is a no-op.
    fn clear(&mut self, place: PlaceId) {
        if place.0 as usize >= self.places.len() {
            return;
        }
        let (holder, at) = self.holder_mut(place);
        let slot = &mut holder.places[at.0 as usize];
        let nested = slot.meta.nested;
        let (meta, index) = (&slot.meta, &mut holder.index);
        // Every token's keys before any moves, so that a key extractor that
        // panics leaves the place and the index as they were.
        let keys: Vec<_> = slot
            .tokens
            .iter()
            .map(|(_, value)| KeyIndex::before(meta, &**value))
            .collect();
        let removed: Vec<(TokenId, Vec<Logged>)> = slot
            .tokens
            .drain(..)
            .zip(keys)
            .map(|((token, mut value), keys)| {
                index.left(meta, at, token, keys);
                let lifted = match nested {
                    Some(nested) => lift_from(nested, &mut value, place, token),
                    None => Vec::new(),
                };
                (token, lifted)
            })
            .collect();
        holder.index.emptied(at);
        for (token, lifted) in removed {
            self.emit_all(lifted);
            self.emit(Event::Removed { place, token });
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
            .field("fired_count", &self.fired_count)
            // A selector is a closure: all a reader can be told is whether
            // the net has one of its own.
            .field("custom_selector", &self.selector.is_some())
            .field("tie_break", &self.tie_break)
            .field("last_pick", &self.last_pick)
            .field("ring_cursor", &self.ring_cursor)
            .field("resettable", &self.resettable)
            .field("open", &self.open)
            .field("held", &self.is_held())
            .field(
                "shielded_by",
                &self.live_shield().map(|around| around.name.clone()),
            )
            .field("pending_events", &self.events.len())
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
// A [`Snapshot`](crate::Snapshot) is the net's state without its bodies, and
// a reader must be able to ask it the same questions in the same words. These
// functions are those questions, written once over a plain slice of places,
// and both `Net` and `Snapshot` are thin typed wrappers around them, which
// is also why a snapshot's labels and JSON come out exactly as the net's do:
// it carries the same [`PlaceMeta`](crate::place::PlaceMeta) vtables.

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
            key_names: slot.meta.keys.as_ref().map_or(&[], |keys| &keys.names[..]),
            style: slot.meta.place_style,
            subnet: slot.meta.subnet,
            port: slot.meta.port,
            port_of: slot.meta.window.map(|window| window.subnet),
            group: group_name(groups, slot.meta.group),
        };
        (id, info)
    })
}

/// The name of the group at `group` in a net's declared order, for the
/// read API.
pub(crate) fn group_name(groups: &[String], group: Option<u32>) -> Option<&str> {
    group.map(|index| groups[index as usize].as_str())
}

/// Every edge of a net, given its transitions in id order: inputs then
/// outputs, transition by transition.
///
/// Written once so that [`Net::edges`] and
/// [`Snapshot::edges`](crate::Snapshot::edges) cannot disagree: both hand it
/// their own read API.
pub(crate) fn edges_of<'a>(
    transitions: impl Iterator<Item = (TransitionId, TransitionInfo<'a>)>,
) -> impl Iterator<Item = EdgeInfo> {
    transitions.flat_map(|(transition, info)| {
        let inputs = info.inputs.iter().zip(info.filters).zip(info.reaches).map(
            move |((&(place, kind), filter), reaches)| EdgeInfo::Input {
                place,
                transition,
                kind,
                filter: filter.clone(),
                reaches: reaches.clone(),
            },
        );
        let outputs = info
            .outputs
            .iter()
            .enumerate()
            .map(move |(slot, &place)| EdgeInfo::Output {
                transition,
                place,
                slot,
            });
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
