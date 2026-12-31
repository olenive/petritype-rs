//! Declaring a net. The builder is the only place where the concrete token
//! type of each place is still known, so it is where the per-place vtable is
//! filled in.
//!
//! It is also where the net is checked, every fault told at once. Most checks
//! always run (duplicate names, an arc's name repeated, two reset or two survey arcs of one
//! transition on one place, two output arcs of one transition into one place
//! that carry the same, a copy or a restore of a place that cannot clone, an output no payload
//! type can reach), because each one is a wiring mistake with no sensible
//! reading. Two more are opt-in, because what they forbid is legitimate in
//! many nets: [`assert_acyclic`](NetBuilder::assert_acyclic) and
//! [`assert_no_source_transitions`](NetBuilder::assert_no_source_transitions).
//!
//! # The termination proof
//!
//! Together the two are a static proof that the net stops. The marking is
//! finite, every firing consumes at least one token (no source transitions),
//! and tokens only move forward through a directed acyclic graph, so the
//! supply is finite and no firing replenishes anything upstream of itself:
//! the net runs out of things to do.
//!
//! Each alone proves less. An acyclic net with a source transition never
//! quiesces, because the source's firing leaves every place it reads as it
//! found them and it is immediately enabled again. A net where every
//! transition consumes can still run for ever around a cycle, since the
//! tokens a firing consumes come back to where they started.
//!
//! The proof is about the net left to itself. Tokens put in from outside
//! after [`build`](NetBuilder::build) ([`Net::put`](crate::Net::put),
//! [`Net::extend`](crate::Net::extend),
//! [`Net::set_tokens`](crate::Net::set_tokens)) are outside it: an
//! interactive net that is fed while it runs has no finish line, and is
//! bounded while it runs instead. Non-consuming arcs are outside it too, and are
//! excluded from both checks, because they move no tokens: a configuration
//! place every transition reads is not a cycle, and a transition that only
//! reads is a source however many input arcs it has.
//!
//! So is a [`ResetArc`](crate::ResetArc) with no least, for a different
//! reason: it consumes, but it takes every token there is, which may be
//! none, so a firing through it need not consume anything, and "every
//! firing consumes at least one token" cannot lean on it. Both checks count
//! only the arcs that always take a token (a [`TakeArc`](crate::TakeArc),
//! or a reset arc [`at_least(1)`](crate::ResetArc::at_least)), and the
//! proof holds over them as stated: each transition has one, fed only from
//! upstream of it, so it fires no more often than that place is fed,
//! however many tokens a reset arc carries round meanwhile.

mod cycles;
pub(crate) mod faults;
mod outputs;
mod validate;

use std::any::{TypeId, type_name};
use std::fmt;
use std::sync::Arc;

use crate::amount_arcs::Amounts;
use crate::amount_given::Position;
use crate::arc::{InputArcs, InputSpec, OutputSpec};
use crate::control::Control;
use crate::erased::Function;
use crate::erased::RoutingProblem;
use crate::error::{BuildError, Named};
use crate::firing::TieBreak;
use crate::ids::{
    Family, GroupRef, NetId, PlaceHandle, PlaceId, PlaceRef, QuantityRef, SubnetRef, TransitionId,
    foreign_group, foreign_place,
};
use crate::nested::{Nested, NestedVtable, Stepping};
use crate::net::Net;
use crate::param::ParamSlot;
use crate::place::{
    CloneFn, DebugFn, ErasedToken, PlaceMeta, PlaceSlot, Queue, SUBNET_TYPE_NAME, Subnet,
    SubnetMarker, Window, clone_of, debug_of,
};
use crate::quantity::Quantity;
use crate::quantity_place;
use crate::sealed::{
    ArcTupleSealed, AsyncTransitionFnSealed, PlaceTupleSealed, PortHandleSealed, TransitionFnSealed,
};
use crate::style::{PlaceStyle, Style, TokenStyle, style_fn};
use crate::transition::{ArgSource, TransitionBuilder, TransitionSlot};
use crate::transition_fn::{AsyncTransitionFn, OutputPlaces, TransitionFn};

use cycles::Node;
use faults::{At, Faults, OfPlace, OfTransition};

/// The refusal of the empty string as the name of `what`.
fn empty_name(what: Named) -> BuildError {
    BuildError::EmptyName {
        what,
        also: Box::default(),
    }
}

/// How many characters a label keeps by default, as in Python petritype.
const DEFAULT_LABEL_LIMIT: usize = 100;

/// Declares the places of a net and builds it.
///
/// ```
/// use petritype::NetBuilder;
///
/// #[derive(Debug, Clone, PartialEq)]
/// struct Parcel { id: u32 }
///
/// let mut b = NetBuilder::new();
/// let inbox = b.place::<Parcel>("Inbox");     // PlaceRef<Parcel>
/// b.seed(inbox, [Parcel { id: 1 }]);
/// let net = b.build()?;
///
/// assert_eq!(net.count(inbox.id()), 1);
/// # Ok::<(), petritype::BuildError>(())
/// ```
///
/// Places do not chain: `place` returns the typed handle you need for
/// everything else, and the few per-place options take that handle
/// ([`seed`](NetBuilder::seed), and `serializable` with the `serde`
/// feature).
pub struct NetBuilder {
    /// Stamped into every handle this builder hands out, and into the net it
    /// builds. Minted here, once, so that a handle can say which net it
    /// belongs to.
    net: NetId,
    /// Places in declaration order; the index is the [`PlaceId`].
    places: Vec<PlaceSlot>,
    /// Transitions in declaration order; the index is the
    /// [`TransitionId`].
    transitions: Vec<TransitionSlot>,
    /// Initial tokens per place, parallel to `places`. They are erased values
    /// without ids: ids are minted by [`build`](NetBuilder::build) so that a
    /// half-built net never hands out ids the net will not have.
    seeds: Vec<Vec<ErasedToken>>,
    /// What resolving each transition's routed outputs found, parallel to
    /// `transitions`, and nothing for the transitions that had nothing to
    /// resolve.
    ///
    /// Routing itself lives in the erased transition function, which
    /// captured the table it resolved; only the complaint has to wait,
    /// because [`transition`](NetBuilder::transition) is infallible and
    /// [`build`](NetBuilder::build) is where a wiring mistake is reported.
    /// It stays on the builder rather than on the transition so that the
    /// net carries nothing that was only ever a question at build time.
    routing: Vec<Vec<RoutingProblem>>,
    /// One entry per transition, beside `routing`: what each output arc
    /// declares, as written, checked and resolved by
    /// [`build`](NetBuilder::build).
    declared: Vec<Vec<crate::arc::Declared>>,
    /// One entry per transition, beside `routing`: what the transition
    /// function's type tells of each output arc's tokens, empty where it
    /// tells nothing per arc.
    shapes: Vec<Vec<crate::transition_fn::Shape>>,
    /// One entry per call of [`param`](NetBuilder::param), in the order of
    /// the calls, a name given twice included, which
    /// [`build`](NetBuilder::build) refuses. A short linear list: a net has
    /// a handful of parameters at most.
    params: Vec<ParamSlot>,
    label_limit: usize,
    /// Whether [`build`](NetBuilder::build) refuses a net whose token flow
    /// has a cycle, as asked for by
    /// [`assert_acyclic`](NetBuilder::assert_acyclic). Off by default: a
    /// feedback loop is a perfectly good net.
    assert_acyclic: bool,
    /// Whether [`build`](NetBuilder::build) refuses a net with a transition
    /// that consumes nothing, as asked for by
    /// [`assert_no_source_transitions`](NetBuilder::assert_no_source_transitions).
    /// Off by default: a generator is a perfectly good transition.
    assert_no_source_transitions: bool,
    /// How the built net breaks ties among what it offers its selector, as
    /// set by [`tie_break`](NetBuilder::tie_break).
    tie_break: TieBreak,
    /// The clock the built net makes its own, as set by
    /// [`clock`](NetBuilder::clock): the real clock unless said.
    clock: crate::Clock,
    /// How far a run asked of a net inside the built net may move its clock,
    /// as set by [`horizon_for_runs_inside`](NetBuilder::horizon_for_runs_inside).
    horizon: crate::HorizonForRunsInside,
    /// The built net's selector, as set by
    /// [`selector`](NetBuilder::selector), or `None` for the tie-break.
    pub(super) selector: Option<crate::priority::Selector>,
    /// Whether the author declared the net resettable, with
    /// [`resettable`](NetBuilder::resettable).
    resettable: bool,
    /// Whether the author declared the net exposed, with
    /// [`exposed`](NetBuilder::exposed).
    exposed: bool,
    /// The real-time limit of every transition that gives none of its own,
    /// as set by [`real_time_limit`](NetBuilder::real_time_limit).
    real_time_limit: Option<std::time::Duration>,
    /// The tries of every transition that gives none of its own, as set by
    /// [`tries`](NetBuilder::tries).
    tries: Option<u32>,
    /// The wait between tries of every transition that gives none of its
    /// own, as set by [`wait_between_tries`](NetBuilder::wait_between_tries).
    wait_between_tries: Option<crate::timing::Timing>,
    /// Whether a failure switches off every transition that says nothing
    /// of its own, as set by
    /// [`switched_off_when_failed`](NetBuilder::switched_off_when_failed).
    switched_off_when_failed: Option<bool>,
    /// What the calls so far declared wrongly, each kept until
    /// [`build`](NetBuilder::build) tells it with the net's other faults: the
    /// calls themselves are infallible.
    faults: Faults,
    /// The places [`port_of`](NetBuilder::port_of) handed out for a port that is
    /// not there or holds another type, by which nothing else is judged.
    stand_ins: Vec<PlaceId>,
    /// The controls declared with [`control`](NetBuilder::control), in
    /// order; names are checked by [`build`](NetBuilder::build).
    controls: Vec<Control>,
    /// The names of the groups declared with [`group`](NetBuilder::group),
    /// in declared order; the index is the group's position, which a
    /// [`GroupRef`] carries. Names are checked by
    /// [`build`](NetBuilder::build).
    groups: Vec<String>,
    /// The registry the net will restore its nested tokens from, as given
    /// to [`template`](NetBuilder::template) and
    /// [`templates`](NetBuilder::templates).
    #[cfg(feature = "serde")]
    templates: crate::template::Templates,
}

impl NetBuilder {
    /// A builder with no places, no transitions, a fresh [`NetId`] and the
    /// default label limit of 100 characters.
    pub fn new() -> Self {
        NetBuilder {
            net: NetId::mint(),
            places: Vec::new(),
            transitions: Vec::new(),
            seeds: Vec::new(),
            routing: Vec::new(),
            declared: Vec::new(),
            shapes: Vec::new(),
            params: Vec::new(),
            label_limit: DEFAULT_LABEL_LIMIT,
            assert_acyclic: false,
            assert_no_source_transitions: false,
            tie_break: TieBreak::FirstDeclared,
            clock: crate::Clock::real(),
            horizon: crate::HorizonForRunsInside::default(),
            selector: None,
            resettable: false,
            exposed: false,
            real_time_limit: None,
            tries: None,
            wait_between_tries: None,
            switched_off_when_failed: None,
            faults: Faults::default(),
            stand_ins: Vec::new(),
            controls: Vec::new(),
            groups: Vec::new(),
            #[cfg(feature = "serde")]
            templates: crate::template::Templates::new(),
        }
    }

    /// The id of the net being built, as [`Net::id`] will report it. Every
    /// handle this builder hands out carries it.
    pub fn id(&self) -> NetId {
        self.net
    }

    /// Declares a place holding tokens of type `T`.
    ///
    /// The bound is the universal token bound: `Debug` for labels, `Clone` for
    /// snapshots (never called unless something asks for one), `Send + Sync`
    /// because transition functions may run on another thread and the net
    /// may live in a `Resource`, and `'static` because tokens are owned
    /// values, not borrows. A type that cannot be cloned goes in a
    /// [`place_no_clone`](NetBuilder::place_no_clone).
    ///
    /// The returned [`PlaceRef<T>`] is `Copy`: hold it in a local and use it
    /// as often as you like.
    pub fn place<T>(&mut self, name: impl Into<String>) -> PlaceRef<T>
    where
        T: fmt::Debug + Clone + Send + Sync + 'static,
    {
        self.insert::<T>(name.into(), Some(clone_of::<T> as CloneFn))
    }

    /// Declares a place holding tokens that cannot be cloned: a `File`, a
    /// socket, a connection handle.
    ///
    /// Everything else works as in [`place`](NetBuilder::place). What such a
    /// place gives up is [`Net::snapshot`], which clones every token; no arc
    /// clones a token, so every arc works on it.
    pub fn place_no_clone<T>(&mut self, name: impl Into<String>) -> PlaceRef<T>
    where
        T: fmt::Debug + Send + Sync + 'static,
    {
        self.insert::<T>(name.into(), None)
    }

    /// Declares a quantitative place: a place that holds one number in place
    /// of tokens, a stock, a level or a balance. `Q` is `i64`, a whole
    /// number, or `f64`, a finite real, and no other type.
    ///
    /// It holds 0 unless [`seed_amount`](NetBuilder::seed_amount) gives it
    /// another number. A [`capacity`](NetBuilder::capacity) and a
    /// [`minimum`](NetBuilder::minimum) may bound it, numbers of its own
    /// type, either of which may be below 0. One of reals always has an
    /// [absolute](NetBuilder::absolute_tolerance) and a
    /// [relative](NetBuilder::relative_tolerance) tolerance, so that 0.1 + 0.2
    /// fits where 0.3 does. Money, and anything counted, belong in whole units, cents or millilitres, at a
    /// place of `i64`, which is always exact. It may be a
    /// [`port`](NetBuilder::port) and in a [group](NetBuilder::in_group). It
    /// has no token type, keys, style or stepping rule, and its name is
    /// unique among the net's places of every kind. [`Net::level`] reads it,
    /// and [`Net::add_amount`], [`Net::remove_amount`] and
    /// [`Net::set_amount`] change it from outside.
    ///
    /// ```
    /// use petritype::NetBuilder;
    ///
    /// let mut b = NetBuilder::new();
    /// let water = b.quantitative_place::<f64>("Water");
    /// b.seed_amount(water, 1.5);
    /// b.capacity(water, 2.0);
    /// b.minimum(water, 0.5);
    /// let account = b.quantitative_place::<i64>("Account");
    /// b.minimum(account, -500);
    /// let net = b.build()?;
    ///
    /// assert_eq!((net.level(water).available, net.level(water).room), (1.0, Some(0.5)));
    /// assert_eq!(net.level(account).available, 500);
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    ///
    /// A transition takes a fixed amount from it, reads one, surveys what is
    /// there, is inhibited by an amount or puts one, each along an arc of its own
    /// ([`TransitionBuilder::amount_arc`]). A net that holds one is saved,
    /// loaded and served by the protocol runner as any other is.
    ///
    /// # Errors
    ///
    /// [`BuildError::QuantitativePlaceRefused`] from
    /// [`build`](NetBuilder::build) for a declaration that contradicts
    /// itself, telling every reason: a minimum or a capacity that is not
    /// finite, or a minimum above the capacity; a tolerance that no such
    /// place may have; an initial number that is not finite or is above the capacity, which 0 is where the capacity is
    /// below 0; and an empty name. The call itself is infallible, as the
    /// per-place options are.
    pub fn quantitative_place<Q: Quantity>(&mut self, name: impl Into<String>) -> QuantityRef<Q> {
        let id = PlaceId(self.places.len() as u32);
        self.places.push(quantity_place::slot_for::<Q>(name.into()));
        self.seeds.push(Vec::new());
        QuantityRef::new(self.net, id)
    }

    /// Gives a [quantitative place](NetBuilder::quantitative_place) its
    /// initial number, 0 unless given. It is within the place's capacity and
    /// may be below its minimum. A second call replaces the first.
    ///
    /// As [`seed`](NetBuilder::seed) it is setup, not change.
    ///
    /// # Errors
    ///
    /// [`BuildError::PortOption`] from [`build`](NetBuilder::build) for a port of
    /// a subnet place, whose number the subnet's own definition gives.
    ///
    /// # Panics
    ///
    /// If `place` came from a different builder.
    pub fn seed_amount<Q: Quantity>(&mut self, place: QuantityRef<Q>, amount: Q) {
        let index = self.index_of_erased(place.id(), place.net(), "seed_amount");
        if self.own_place(index, "seed_amount") {
            quantity_place::seed(&mut self.places[index], amount);
        }
    }

    /// Declares a place whose tokens carry Petri nets of their own: inner
    /// nets, which the engine runs, reads and reports on through the token.
    ///
    /// The token type says which nets it owns by implementing [`Nested`]; a
    /// type that does not is refused when the program compiles. What the
    /// place adds over an ordinary one:
    ///
    /// - [`Net::nested`] reads a token's inner nets, for a viewer;
    /// - an unnamed [`Net::fire`] and the [`drivers`](crate::drivers) fire them,
    ///   in the order the place's [`stepping`](NetBuilder::stepping) rule
    ///   gives: before the outer net fires, as built
    ///   ([`Stepping::InnerFirst`]), or as the rule says;
    /// - everything they log comes out in this net's record as an
    ///   [`Event::Nested`](crate::Event::Nested), with this place and the
    ///   token's id.
    ///
    /// The place is a [no-clone](NetBuilder::place_no_clone) place: without
    /// the `serde` feature there is no [`Net::snapshot`] of the net; with
    /// it, a snapshot
    /// copies the place's tokens with `Nested::duplicate`, which copies their
    /// inner nets. A [`TakeArc`](crate::TakeArc) that
    /// [reaches](crate::TakeArc::reaching) an inner net's ports is the way an
    /// outer transition function writes into it
    /// ([`Lent::nets`](crate::Lent::nets)), its writes landing with its
    /// firing, and a [`ReadArc`](crate::ReadArc) the way it looks at one.
    ///
    /// With the `serde` feature, marking the place `serializable` as any
    /// other (the token type deriving `Serialize` and `Deserialize`, its
    /// nets saved in `Net`'s own form) is what lets the outer net's marking
    /// be saved and loaded with its inner nets in it.
    ///
    /// ```
    /// use petritype::{Nested, Net, NetBuilder};
    ///
    /// #[derive(Debug)]
    /// struct Vehicle {
    ///     inner: Net,
    /// }
    ///
    /// impl Nested for Vehicle {
    ///     fn nets(&self) -> Vec<(&str, &Net)> {
    ///         vec![("cabin", &self.inner)]
    ///     }
    ///     fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
    ///         vec![("cabin", &mut self.inner)]
    ///     }
    /// }
    ///
    /// let cabin = NetBuilder::new().build()?;
    /// let mut b = NetBuilder::new();
    /// let depot = b.place_nested::<Vehicle>("Depot");
    /// b.seed(depot, [Vehicle { inner: cabin }]);
    /// let net = b.build()?;
    ///
    /// let (token, _) = net.tokens(depot.id()).next().unwrap();
    /// let nets = net.nested(depot.id(), token).expect("a nested place");
    /// assert_eq!(nets[0].0, "cabin");
    /// assert!(net.places().next().unwrap().1.nested);
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    pub fn place_nested<T>(&mut self, name: impl Into<String>) -> PlaceRef<T>
    where
        T: Nested + fmt::Debug + Send + Sync + 'static,
    {
        let place = self.insert::<T>(name.into(), None);
        let slot = &mut self.places[place.id().0 as usize];
        slot.meta.nested = Some(NestedVtable::of::<T>());
        slot.tokens.carries_nets();
        place
    }

    /// Marks a place of this net as a *port*: a place where tokens enter it
    /// from outside. A net around this one, holding it in a
    /// [subnet place](NetBuilder::subnet_place), reaches its ports with its
    /// own arcs; every other place stays out of its reach. `place` is a
    /// [`PlaceRef`] or a [`QuantityRef`].
    ///
    /// A port is an ordinary place here, or one whose tokens carry nets;
    /// marking one changes nothing about how this net uses it. Direction
    /// comes from the arcs that touch it, on either side, so there is one
    /// kind of port. A second call changes nothing.
    ///
    /// **Every net is encapsulated** unless it is declared [exposed](NetBuilder::exposed)
    /// ([`Net::is_encapsulated`]): from outside it, tokens are put, taken, removed,
    /// replaced or set only at its ports, whoever writes: a transition
    /// function of a net around it holding this net as a token, at the
    /// ports its arc reaches, the program, a runner's `inject`. Anything
    /// else is
    /// [`NetError::EncapsulatedNet`](crate::NetError::EncapsulatedNet), and
    /// a net that marks no port takes no token from outside at all. Its own
    /// transitions, its controls' commands and the tokens it is
    /// [seeded](NetBuilder::seed) with are inside. A write that should land
    /// is put right in one of three ways: mark its place as a port, start
    /// the net with the token in its definition, or declare the net
    /// exposed.
    ///
    /// ```
    /// use petritype::NetBuilder;
    ///
    /// let mut b = NetBuilder::new();
    /// let lobby = b.place::<String>("Lobby");
    /// b.port(lobby);
    /// let level = b.build()?;
    ///
    /// let mut world = NetBuilder::new();
    /// let level_3 = world.subnet_place("Level 3", level);
    /// let _lobby = world.port_of::<String>(level_3, "Lobby");
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`BuildError::PortIsSubnetPlace`] from [`build`](NetBuilder::build)
    /// if `place` is a port of one of this net's own subnet places, as
    /// [`port_of`](NetBuilder::port_of) hands them out: a port is a place of
    /// the net that marks it, so that no arc crosses two borders. A subnet
    /// place itself is a [`SubnetRef`], which this does not take. The call
    /// itself is infallible, as the other per-place options are.
    ///
    /// # Panics
    ///
    /// If `place` came from a different builder.
    pub fn port(&mut self, place: impl PortHandleSealed) {
        let (place, net) = place.handle();
        let index = self.index_of_erased(place, net, "port");
        let meta = &self.places[index].meta;
        if let Some(window) = meta.window {
            let problem = BuildError::PortIsSubnetPlace {
                place: meta.name.clone(),
                subnet: self.places[window.subnet.0 as usize].meta.name.clone(),
                also: Box::default(),
            };
            let at = At::Place(index as u32, OfPlace::Port);
            self.faults.add(at, problem);
            return;
        }
        self.places[index].meta.port = true;
    }

    /// Declares a *subnet place*: a place of this net that holds `net`, a
    /// separate net of its own, for as long as this net lives.
    ///
    /// The subnet is isolated. It never sees this net, and this net reaches
    /// it only through its ports, the places its definition marked with
    /// [`port`](NetBuilder::port): [`port_of`](NetBuilder::port_of) hands
    /// out a typed handle to each, which this net's arcs, guards, queries
    /// and external input use as they use any other place. A port has one
    /// queue and one set of token ids, the subnet's, whichever net looks at
    /// it, and nothing else of the subnet can be named from out here. A net
    /// arriving at a port is checked against the arcs of both nets that take
    /// from it, whichever net it arrives by
    /// ([`NetError::ReachWithoutMost`](crate::NetError::ReachWithoutMost)):
    /// the subnet keeps what this net's arcs ask there.
    ///
    /// The subnet place holds no tokens of its own, and no arc can name
    /// it: it is a [`SubnetRef`], not a [`PlaceRef`]. To an unnamed
    /// [`Net::fire`] the subnet is one net at this place's position,
    /// under the place's [`stepping`](NetBuilder::stepping) rule, inner
    /// first by default. What it logs comes out in this net's record as
    /// [`Event::Subnet`](crate::Event::Subnet). [`Net::subnet`] reads it
    /// and [`Net::subnet_scope`] reaches into it.
    ///
    /// ```
    /// use petritype::{Event, Launch, Lent, NetBuilder, TakeArc};
    ///
    /// // A level: whoever is in the lobby walks to the exit hall.
    /// let mut b = NetBuilder::new();
    /// let lobby = b.place::<String>("Lobby");
    /// let exit = b.place::<String>("Exit Hall");
    /// b.port(lobby);
    /// b.port(exit);
    /// b.transition("Walk", (TakeArc::new(lobby).named("lobby"),), (exit.named("exit").passing_on("lobby"),), |hero: Lent<String>| (hero.pass_on(),));
    /// let level = b.build()?;
    ///
    /// // The world around it: heroes enter through the door.
    /// let mut b = NetBuilder::new();
    /// let door = b.place::<String>("Door");
    /// let level_3 = b.subnet_place("Level 3", level);
    /// let lobby = b.port_of::<String>(level_3, "Lobby");
    /// let exit = b.port_of::<String>(level_3, "Exit Hall");
    /// b.seed(door, ["Ada".to_owned()]);
    /// b.transition("Enter", (TakeArc::new(door).named("hero"),), (lobby.named("lobby").passing_on("hero"),), |hero: Lent<String>| (hero.pass_on(),));
    /// let mut world = b.build()?;
    /// world.record_events(true);
    ///
    /// while world.fire_with(None, Launch::WAIT)?.is_some() {}
    /// assert_eq!(world.count(exit.id()), 1, "Ada walked through the level");
    /// assert!(world.drain_events().any(|event| matches!(event, Event::Subnet { .. })));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// Whatever `net` had logged before it was handed over is setup, as for
    /// a seeded token's inner nets, and is dropped.
    pub fn subnet_place(&mut self, name: impl Into<String>, mut net: Net) -> SubnetRef {
        net.forget_events();
        let id = PlaceId(self.places.len() as u32);
        // One window per port, in the subnet's place order: the outer net
        // knows every port, whether or not an arc of its own uses it. A
        // port's group is one of the subnet's, so its window is in none
        // here: it is drawn in its subnet place's box.
        let windows: Vec<PlaceMeta> = net
            .places
            .iter()
            .enumerate()
            .filter(|(_, slot)| slot.meta.port)
            .map(|(port, slot)| PlaceMeta {
                window: Some(Window {
                    subnet: id,
                    port: PlaceId(port as u32),
                }),
                port: false,
                group: None,
                ..Clone::clone(&slot.meta)
            })
            .collect();
        self.places.push(PlaceSlot {
            meta: PlaceMeta {
                subnet: true,
                ..PlaceMeta::new(name.into(), SUBNET_TYPE_NAME, TypeId::of::<SubnetMarker>())
            },
            tokens: Queue::default(),
            taken: Vec::new(),
            coming: 0,
            subnet: Some(Box::new(Subnet {
                net,
                through: Vec::new(),
            })),
            quantity: None,
        });
        self.seeds.push(Vec::new());
        for meta in windows {
            self.places.push(PlaceSlot::new(meta, None));
            self.seeds.push(Vec::new());
        }
        SubnetRef::new(self.net, id)
    }

    /// A typed handle to the port called `name` of a subnet place, for this
    /// net's arcs, guards, queries and external input: what the subnet's
    /// definition marked with [`port`](NetBuilder::port).
    ///
    /// The handle names a place of this net that stands for the port, with
    /// the port's name and its own [`PlaceId`] here. Its tokens are the
    /// port's: one queue, ids minted by the subnet, whichever net reads or
    /// changes them. An arc on it is an ordinary arc, of any kind, and any
    /// way of choosing an output (by position, by name, by type, by a
    /// [`Placement`](crate::Placement)) can choose it. A change this
    /// net makes to it is told once, in this net's record, under this place;
    /// a change the subnet makes is told in the subnet's, and lifted here as
    /// an [`Event::Subnet`](crate::Event::Subnet).
    ///
    /// What the port is, beyond its tokens, is the subnet's to say: its
    /// keys, its style, its serialiser and its stepping rule come from the
    /// subnet's definition. The per-place options here (`keys`, `style`,
    /// `styled`, `place_style`, `serializable`) refuse such a handle with
    /// [`BuildError::PortOption`] from [`build`](NetBuilder::build),
    /// [`in_group`](NetBuilder::in_group) with [`BuildError::PortInGroup`],
    /// [`port`](NetBuilder::port) with [`BuildError::PortIsSubnetPlace`], and
    /// [`stepping`](NetBuilder::stepping) with [`BuildError::NotNested`], as a
    /// place that holds no nets of this net's to step.
    /// [`seed`](NetBuilder::seed) puts tokens into the port, as [`Net::put`]
    /// does.
    ///
    /// # Errors
    ///
    /// From [`build`](NetBuilder::build), before anything else:
    /// [`BuildError::NoSuchPort`] if the subnet has no port of that name,
    /// and [`BuildError::PortTypeMismatch`] if it holds another type than
    /// `T`. The call itself is infallible, as the other per-place options
    /// are: the handle it returns then names a stand-in place, and the
    /// build refuses the net.
    ///
    /// # Panics
    ///
    /// If `subnet` came from a different builder.
    pub fn port_of<T>(&mut self, subnet: SubnetRef, name: &str) -> PlaceRef<T>
    where
        T: fmt::Debug + Send + Sync + 'static,
    {
        let holds = |meta: &PlaceMeta| meta.type_id == TypeId::of::<T>();
        match self.window_on((subnet, "port_of"), name, holds, type_name::<T>()) {
            Some(window) => PlaceRef::new(Family(self.net), window),
            // A stand-in of the asked-for type, so that the typed options work
            // on the handle until the build refuses the net.
            None => {
                let stand_in = self.insert::<T>(name.to_owned(), None);
                self.stand_ins.push(stand_in.id());
                stand_in
            }
        }
    }

    /// [`port_of`](NetBuilder::port_of) for a port that is a
    /// [quantitative place](NetBuilder::quantitative_place): the handle its arcs
    /// are made from, as from one of this net's own places. Its number and its
    /// level are the port's, whichever net asks. Hidden: its name is not settled.
    ///
    /// What the port declares, its number at first included, is the subnet's to
    /// say: `capacity`, `minimum`, `absolute_tolerance`, `relative_tolerance` and
    /// `seed_amount` refuse such a handle with [`BuildError::PortOption`].
    ///
    /// ```
    /// use petritype::NetBuilder;
    ///
    /// let mut b = NetBuilder::new();
    /// let keg = b.quantitative_place::<f64>("Keg");
    /// b.seed_amount(keg, 10.0);
    /// b.port(keg);
    /// let cellar = b.build()?;
    ///
    /// let mut b = NetBuilder::new();
    /// let cellar = b.subnet_place("Cellar", cellar);
    /// let keg = b.quantitative_port_of::<f64>(cellar, "Keg");
    /// let pour = b
    ///     .transition_no_function("Pour")
    ///     .amount_arc(keg.take(0.5).named("beer"))
    ///     .id();
    /// let mut net = b.build()?;
    /// net.fire(pour)?;
    /// assert_eq!(net.level(keg).amount, 9.5);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// As [`port_of`](NetBuilder::port_of): from [`build`](NetBuilder::build),
    /// where the subnet has no port of that name, or one that holds tokens or the
    /// other type of number.
    ///
    /// # Panics
    ///
    /// If `subnet` came from a different builder.
    #[doc(hidden)]
    pub fn quantitative_port_of<Q: Quantity>(
        &mut self,
        subnet: SubnetRef,
        name: &str,
    ) -> QuantityRef<Q> {
        let holds = |meta: &PlaceMeta| meta.quantity == Some(Q::KIND);
        let asked = (subnet, "quantitative_port_of");
        match self.window_on(asked, name, holds, Q::KIND.type_name()) {
            Some(window) => QuantityRef::new(self.net, window),
            None => {
                let stand_in = self.quantitative_place(name);
                self.stand_ins.push(stand_in.id());
                stand_in
            }
        }
    }

    /// The place this net has for the port `name` of `subnet`, whose meta
    /// `holds` what was asked for, `found` by its type's name; or `None`, the
    /// problem kept for the build to report. `method` asked.
    fn window_on(
        &mut self,
        (subnet, method): (SubnetRef, &str),
        name: &str,
        holds: impl Fn(&PlaceMeta) -> bool,
        found: &'static str,
    ) -> Option<PlaceId> {
        let at = self.index_of_erased(subnet.place, subnet.net, method);
        let there = self.places.iter().position(|slot| {
            slot.meta
                .window
                .is_some_and(|window| window.subnet.0 as usize == at)
                && slot.meta.name == name
        });
        let problem = match there {
            Some(index) if holds(&self.places[index].meta) => {
                return Some(PlaceId(index as u32));
            }
            Some(index) => BuildError::PortTypeMismatch {
                subnet: self.places[at].meta.name.clone(),
                port: name.to_owned(),
                expected: self.places[index].meta.type_name,
                found,
                also: Box::default(),
            },
            None => BuildError::NoSuchPort {
                subnet: self.places[at].meta.name.clone(),
                port: name.to_owned(),
                also: Box::default(),
            },
        };
        self.faults
            .add(At::Place(at as u32, OfPlace::Port), problem);
        None
    }

    /// Says whether the nets a place holds are *autonomous*, as they are
    /// unless this says otherwise, or *driven*. [`Net::set_autonomous`]
    /// changes it later. A second call replaces the first.
    ///
    /// An autonomous net fires on its own, in turn with the net around it
    /// ([turns](crate::Nested#turns)), in an unnamed [`Net::fire`] of that net
    /// and in every [run](crate::drivers) of it. A driven net fires only when
    /// the program fires it, through [`Net::nested_scope`] or
    /// [`Net::subnet_scope`], and so do the nets inside it.
    ///
    /// `place` is a place whose tokens carry nets
    /// ([`place_nested`](NetBuilder::place_nested)), as a [`PlaceRef`], or
    /// a [subnet place](NetBuilder::subnet_place), as a [`SubnetRef`].
    ///
    /// ```
    /// use petritype::{Launch, Lent, NetBuilder, TakeArc};
    ///
    /// let mut inner = NetBuilder::new();
    /// let todo = inner.place::<u32>("Todo");
    /// let done = inner.place::<u32>("Done");
    /// inner.seed(todo, [1]);
    /// inner.transition("Work", (TakeArc::new(todo).named("todo"),), (done.named("done").passing_on("todo"),), |n: Lent<u32>| (n.pass_on(),));
    /// let inner = inner.build()?;
    ///
    /// let mut b = NetBuilder::new();
    /// let desk = b.place_nested::<petritype::Net>("Desk");
    /// b.seed(desk, [inner]);
    /// b.autonomous(desk, false);
    /// let mut net = b.build()?;
    ///
    /// assert!(net.fire(None)?.is_none(), "the desk's net is driven");
    /// let (token, _) = net.tokens(desk.id()).next().unwrap();
    /// let fired = net.nested_scope(desk.id(), token, |nets| nets[0].1.fire_with(None, Launch::WAIT))??;
    /// assert!(fired.is_some(), "the program fires it");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`BuildError::NotNested`] from [`build`](NetBuilder::build) if the
    /// place holds no nets of this net's own: it was declared with
    /// neither [`place_nested`](NetBuilder::place_nested) nor
    /// [`subnet_place`](NetBuilder::subnet_place), or it is a port of a
    /// subnet place, whose nets have their turns in the subnet, as the
    /// subnet's definition says. The call itself is infallible, as the other
    /// per-place options are.
    ///
    /// # Panics
    ///
    /// If `place` came from a different builder.
    pub fn autonomous(&mut self, place: impl PlaceHandle, autonomous: bool) {
        let rule = if autonomous {
            Stepping::InnerFirst
        } else {
            Stepping::Passive
        };
        self.stepping(place, rule);
    }

    /// Sets how the nets a place holds take their turns beside the net
    /// around them: [`Stepping::InnerFirst`] (the default),
    /// [`TakeTurns`](Stepping::TakeTurns),
    /// [`OuterFirst`](Stepping::OuterFirst) or
    /// [`Passive`](Stepping::Passive). [`Stepping`] says what each does in an
    /// unnamed [`Net::fire`], and [`Net::set_stepping`] changes it later. A second call
    /// replaces the first.
    ///
    /// `place` is a place whose tokens carry nets
    /// ([`place_nested`](NetBuilder::place_nested)), as a [`PlaceRef`], or
    /// a [subnet place](NetBuilder::subnet_place), as a [`SubnetRef`]: a
    /// subnet is one net at its place's position, under its place's rule.
    ///
    /// ```
    /// use petritype::{Launch, Lent, NetBuilder, PathStep, Stepping, TakeArc};
    ///
    /// let mut inner = NetBuilder::new();
    /// let todo = inner.place::<u32>("Todo");
    /// let done = inner.place::<u32>("Done");
    /// inner.seed(todo, [1]);
    /// inner.transition("Work", (TakeArc::new(todo).named("todo"),), (done.named("done").passing_on("todo"),), |n: Lent<u32>| (n.pass_on(),));
    /// let inner = inner.build()?;
    ///
    /// let mut b = NetBuilder::new();
    /// let desk = b.place_nested::<petritype::Net>("Desk");
    /// let inbox = b.place::<u32>("Inbox");
    /// let outbox = b.place::<u32>("Outbox");
    /// b.seed(desk, [inner]);
    /// b.seed(inbox, [7]);
    /// let forward = b.transition("Forward", (TakeArc::new(inbox).named("inbox"),), (outbox.named("outbox").passing_on("inbox"),), |n: Lent<u32>| (n.pass_on(),)).id();
    /// b.stepping(desk, Stepping::OuterFirst);
    /// let mut net = b.build()?;
    ///
    /// let first = net.fire_with(None, Launch::WAIT)?.expect("Forward can fire");
    /// assert_eq!((first.transition(), first.path()), (forward, &[][..]), "the outer net first");
    /// let then = net.fire_with(None, Launch::WAIT)?.expect("Work can fire");
    /// assert!(matches!(then.path(), [PathStep::Token { .. }]), "then the desk");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`BuildError::NotNested`] from [`build`](NetBuilder::build) if the
    /// place holds no nets for this net to step: it was declared with
    /// neither [`place_nested`](NetBuilder::place_nested) nor
    /// [`subnet_place`](NetBuilder::subnet_place), or it is a port of a
    /// subnet place, whose nets are the subnet's to step under the port's
    /// own rule. The call itself is infallible, as the other per-place
    /// options are.
    ///
    /// # Panics
    ///
    /// If `place` came from a different builder.
    pub fn stepping(&mut self, place: impl PlaceHandle, stepping: Stepping) {
        let (place, net) = place.handle();
        let index = self.index_of_erased(place, net, "stepping");
        let meta = &mut self.places[index].meta;
        if meta.holds_nets() {
            meta.stepping = stepping;
        } else {
            let place = meta.name.clone();
            self.faults.add(
                At::Place(index as u32, OfPlace::Stepping),
                BuildError::NotNested {
                    place,
                    also: Box::default(),
                },
            );
        }
    }

    /// Declares a place's capacity: the most tokens it may hold, counted
    /// over every outcome of the firings reserved or in flight (the
    /// [`Holding`](crate::Holding) [`Net::holding`] reads).
    ///
    /// A transition that produces into it is enabled only while it has room
    /// for the most the arc may carry, which each firing reserves from its
    /// first moment until it lands or fails; a firing that also takes from
    /// the place holds the larger of what it took there and what it may
    /// produce, not the sum. A caller's write that would take it over its
    /// capacity is refused ([`NetError::PlaceFull`](crate::NetError::PlaceFull)),
    /// and so is a transition function's write into a net its token
    /// carries. An output arc into it must declare a most: a range with
    /// none is refused when the net is built.
    ///
    /// ```
    /// use petritype::{Launch, Lent, NetBuilder, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<u32>("Inbox");
    /// let shelf = b.place::<u32>("Shelf");
    /// b.capacity(shelf, 2);
    /// b.seed(inbox, [1, 2, 3]);
    /// let stock = b.transition("Stock", (TakeArc::new(inbox).named("item"),), (shelf.named("shelf").passing_on("item"),), |item: Lent<u32>| (item.pass_on(),)).id();
    /// let mut net = b.build()?;
    ///
    /// while net.fire_with(None, Launch::WAIT)?.is_some() {}
    /// assert_eq!(net.count(shelf.id()), 2, "the shelf is full");
    /// assert!(!net.transition_status(stock).unwrap().enabled);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// At a [quantitative place](NetBuilder::quantitative_place) it is the
    /// most the place's number may be, of the number's own type, and may be 0
    /// or below.
    ///
    /// # Errors
    ///
    /// From [`build`](NetBuilder::build):
    /// [`BuildError::QuantitativePlaceRefused`] at a quantitative place; and
    /// [`BuildError::InvalidPlaceLimit`] for a capacity of 0, a capacity
    /// below the place's [minimum](NetBuilder::minimum), or a subnet place,
    /// which holds its one net for good;
    /// [`BuildError::InitialMarkingOverCapacity`] for more seeds than the
    /// capacity; [`BuildError::PortOption`] for a port of a subnet
    /// place, which declares its limits in its subnet's definition;
    /// [`BuildError::InvalidOutputCount`] for an output arc into the place
    /// with no most, or an exact count or a most above the capacity, which
    /// no firing could reserve room for; [`BuildError::InvalidCount`] for a
    /// read arc of more than the capacity, or a take arc, alone or with the
    /// take arcs before it on the place, of more than the capacity less the
    /// minimum, which no firing could take; and
    /// [`BuildError::InvalidAtLeast`] for the like least on a survey or a
    /// reset arc. The call itself is infallible, as the other per-place
    /// options are.
    ///
    /// # Panics
    ///
    /// If `place` came from a different builder.
    pub fn capacity<H: PlaceHandle>(&mut self, place: H, capacity: H::Number) {
        if let Some(index) = self.limited_place(place, "capacity") {
            quantity_place::declare_capacity(&mut self.places[index], capacity);
        }
    }

    /// Declares a place's minimum: a token leaves the place only if at
    /// least this many remain, whoever takes it. 0 unless declared.
    ///
    /// A transition that takes from it is enabled only while that leaves
    /// the minimum present; an arc that takes every token takes all above
    /// it. A place may start below its minimum: it then only fills, and once
    /// it has reached it never drops below. The minimum is a limit on
    /// taking, not a promise of what the place holds. A caller's removal,
    /// clear or replacement that would leave fewer is refused
    /// ([`NetError::BelowMinimum`](crate::NetError::BelowMinimum)); a
    /// transition function's writes into a net its token carries that would
    /// leave fewer fail its firing as it lands, judged on the whole for
    /// each place; a marking loaded is restored as saved.
    ///
    /// ```
    /// use petritype::{Launch, Lent, NetBuilder, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let float = b.place::<u32>("Float");
    /// let spent = b.place::<u32>("Spent");
    /// b.minimum(float, 2);
    /// b.seed(float, [1, 2, 3]);
    /// b.transition("Spend", (TakeArc::new(float).named("coin"),), (spent.named("spent").passing_on("coin"),), |coin: Lent<u32>| (coin.pass_on(),));
    /// let mut net = b.build()?;
    ///
    /// while net.fire_with(None, Launch::WAIT)?.is_some() {}
    /// assert_eq!(net.count(float.id()), 2, "the float keeps two");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// At a [quantitative place](NetBuilder::quantitative_place) it is what a
    /// take must leave of the place's number, of the number's own type, and
    /// may be below 0.
    ///
    /// # Errors
    ///
    /// As [`capacity`](NetBuilder::capacity): from
    /// [`build`](NetBuilder::build), [`BuildError::InvalidPlaceLimit`] for
    /// a minimum above the place's capacity or a subnet place,
    /// [`BuildError::PortOption`] for a port of a subnet place, and
    /// [`BuildError::InvalidCount`] or [`BuildError::InvalidAtLeast`] for a
    /// take or a reset arc that needs more than the capacity less the
    /// minimum. A minimum with no capacity is allowed.
    ///
    /// # Panics
    ///
    /// If `place` came from a different builder.
    pub fn minimum<H: PlaceHandle>(&mut self, place: H, minimum: H::Number) {
        if let Some(index) = self.limited_place(place, "minimum") {
            quantity_place::declare_minimum(&mut self.places[index], minimum);
        }
    }

    /// Declares the absolute tolerance of a
    /// [quantitative place](NetBuilder::quantitative_place) of reals, an amount
    /// in the place's own unit: 0 unless declared, and never below 0. A second
    /// call replaces the first.
    ///
    /// Two amounts there that differ by no more than it, plus the
    /// [relative tolerance](NetBuilder::relative_tolerance) times the largest
    /// number their comparison uses, are the same amount: the amount asked, what
    /// is present, what firings hold there and the limit compared with. That
    /// helps only an amount larger than the difference: any other is compared
    /// exactly. What a firing puts where it also takes is judged by what it adds
    /// beyond its take, and also fits where it is no more than the room that take
    /// leaves. What ends the same amount as the minimum or the capacity ends at
    /// it, where what moved the number towards it is larger than the difference.
    /// So a firing may be handed 0.1 where 0.09999999999999998 stood, and the
    /// quantity is conserved only to within that difference for each firing.
    ///
    /// An amount no more than the absolute tolerance is nothing there, and is
    /// refused where it is added, removed or declared on an arc: declare one well
    /// below the smallest amount that moves. One too small to change the number
    /// the place keeps is nothing there while that is so, but for a put that fits
    /// by the room its firing's take leaves. The numbers a place declares are
    /// compared with each other exactly.
    ///
    /// A tolerance is for what is measured. A place of whole numbers has none, so
    /// one does not compile there.
    ///
    /// ```
    /// use petritype::NetBuilder;
    ///
    /// let mut b = NetBuilder::new();
    /// let syrup = b.quantitative_place::<f64>("Syrup");
    /// b.seed_amount(syrup, 0.7);
    /// b.absolute_tolerance(syrup, 0.000_001);
    /// let net = b.build()?;
    /// assert_eq!(net.level(syrup).absolute_tolerance, Some(0.000_001));
    /// assert_eq!(net.level(syrup).relative_tolerance, Some(1e-9));
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`BuildError::QuantitativePlaceRefused`] from
    /// [`build`](NetBuilder::build) for one that is not finite or is below 0, and
    /// where the capacity is above the minimum and the difference the two
    /// tolerances allow at those two is not less than half of what lies between
    /// them, since one number could then be the same amount as both: such a place
    /// is counted from another origin. The call itself is infallible, as the
    /// other per-place options are.
    ///
    /// # Panics
    ///
    /// If `place` came from a different builder.
    pub fn absolute_tolerance(&mut self, place: QuantityRef<f64>, tolerance: f64) {
        if let Some(index) = self.limited_place(place, "absolute_tolerance") {
            quantity_place::declare_absolute_tolerance(&mut self.places[index], tolerance);
        }
    }

    /// Declares the relative tolerance of a
    /// [quantitative place](NetBuilder::quantitative_place) of reals, a share of
    /// the largest number a comparison uses: 1e-9, one part in a thousand
    /// million, unless declared, never declared smaller, and less than 1. What it
    /// does is told with the
    /// [absolute tolerance](NetBuilder::absolute_tolerance). A second call
    /// replaces the first.
    ///
    /// ```
    /// use petritype::NetBuilder;
    ///
    /// let mut b = NetBuilder::new();
    /// let syrup = b.quantitative_place::<f64>("Syrup");
    /// b.relative_tolerance(syrup, 1e-6);
    /// let net = b.build()?;
    /// assert_eq!(net.level(syrup).relative_tolerance, Some(1e-6));
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`BuildError::QuantitativePlaceRefused`] from
    /// [`build`](NetBuilder::build) for one that is not finite, less than 1e-9, or
    /// 1 or more, and as the absolute one is refused beside the limits.
    ///
    /// # Panics
    ///
    /// If `place` came from a different builder.
    pub fn relative_tolerance(&mut self, place: QuantityRef<f64>, tolerance: f64) {
        if let Some(index) = self.limited_place(place, "relative_tolerance") {
            quantity_place::declare_relative_tolerance(&mut self.places[index], tolerance);
        }
    }

    /// The index of the place a limit is declared on, or `None`, the
    /// problem kept for [`build`](NetBuilder::build), for one that cannot
    /// have one: a port of a subnet place, or a subnet place.
    fn limited_place(&mut self, place: impl PlaceHandle, method: &'static str) -> Option<usize> {
        let (place, net) = place.handle();
        let index = self.index_of_erased(place, net, method);
        if !self.own_place(index, method) {
            return None;
        }
        if self.places[index].meta.subnet {
            let problem = BuildError::InvalidPlaceLimit {
                place: self.places[index].meta.name.clone(),
                why: format!(
                    "is a subnet place, which holds its one net for good, and declares a \
                     {method}: declare limits on the subnet's own places"
                ),
                also: Box::default(),
            };
            let of = if method == "minimum" {
                OfPlace::Minimum
            } else {
                OfPlace::Capacity
            };
            self.faults.add(At::Place(index as u32, of), problem);
            return None;
        }
        Some(index)
    }

    /// Declares a key of a place's tokens: a named attribute, derived from
    /// each token's value by `f`, that a query filters on.
    ///
    /// The key's kind ([`KeyKind`](crate::KeyKind)) is read off the type `f` returns
    /// ([`KeyType`](crate::KeyType)): a `String` gives a string key, an
    /// `i64` a whole number, a `bool` true or false, and an `f64` a number
    /// with a fraction, which is compared by order only. An `Option` of one
    /// of these declares a key that may be absent, of that kind
    /// ([`KeyInfo::optional`](crate::KeyInfo::optional)): a token for which
    /// `f` gives `None` lacks the key. A place's keys are
    /// listed in the order of its `key` calls, and their names and kinds
    /// are known before any token exists, because a reader needs them
    /// first: a viewer building a filter bar, or the protocol's `keys`
    /// (PROTOCOL.md §13.1).
    ///
    /// ```
    /// use petritype::{Filter, KeyValue, NetBuilder, Query};
    ///
    /// #[derive(Debug, Clone)]
    /// struct Species { name: String, class: &'static str, population: u32 }
    ///
    /// let mut b = NetBuilder::new();
    /// let forest = b.place::<Species>("Forest");
    /// b.key(forest, "species", |s: &Species| s.name.clone());
    /// b.key(forest, "class", |s: &Species| s.class);
    /// b.key(forest, "population", |s: &Species| s.population);
    /// b.seed(forest, [Species { name: "Robin".into(), class: "Bird", population: 120 }]);
    /// let net = b.build()?;
    ///
    /// let (robin, _) = net.tokens(forest.id()).next().unwrap();
    /// let keys = net.keys(forest.id(), robin).expect("Forest declares keys");
    /// assert_eq!(keys.get("class"), Some(&KeyValue::from("Bird")));
    /// assert_eq!(keys.get("population"), Some(&KeyValue::Int(120)));
    /// assert_eq!(net.query(&Query::from(Filter::equal("species", "Robin")))?.len(), 1);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// A number with a fraction that is not finite is refused where the
    /// token would land: a firing that lands it fails,
    /// an inject or a command is refused with
    /// [`KeyRefused`](crate::KeyRefused), and a seed with
    /// [`BuildError::SeedKeyRefused`].
    ///
    /// The token type needs no trait for keys. A token's keys are worked out
    /// once, as it lands, and kept beside it while it rests in its place or
    /// a firing holds it, and every read of them, a filter, a query, a
    /// listing, the token leaving, asks `f` nothing. They are worked out
    /// again when a [`Net::replace`] gives the token a new value, and when a
    /// net the token carries changes, at any depth
    /// (`rules/nets-and-tokens.md` 9), and the net's index follows. So `f`
    /// should be a pure function of the token: a key that changed behind
    /// the net's back (by interior mutability, or by reading anything but
    /// the token, say) is one neither the kept keys nor the index see;
    /// changing a token that way here is bad practice and at the designer's
    /// own risk. A panic in it, or a number with a fraction that is not
    /// finite, as a token is put in fails the firing that lands the token,
    /// or refuses the put
    /// ([`NetError::KeyRefused`](crate::NetError::KeyRefused)); as a net
    /// the token carries changes, the change stands, the token rests without
    /// keys, asking `f` nothing, until a later change gives it lawful ones,
    /// and whoever made the change meets the [`KeyRefused`](crate::KeyRefused)
    /// (`rules/nets-and-tokens.md` 12).
    ///
    /// # Errors
    ///
    /// [`BuildError::ReservedKeyName`] from [`build`](NetBuilder::build) for a
    /// key named `quiescent` at a place that holds nets, whose tokens have the
    /// library's own key of that name ([`filter`](crate::filter));
    /// [`BuildError::DuplicateKeyName`] from [`build`](NetBuilder::build) if
    /// the place already has a key of this name; the first stands until
    /// then. [`BuildError::EmptyName`] if `name` is the empty string; such a
    /// key is not kept. [`BuildError::PortOption`] if `place` is a port of
    /// one of this net's subnet places ([`port_of`](NetBuilder::port_of)),
    /// whose subnet's definition says what it is. The call itself is
    /// infallible, as the other per-place options are.
    ///
    /// # Panics
    ///
    /// If `place` came from a different builder.
    pub fn key<T, K>(
        &mut self,
        place: PlaceRef<T>,
        name: &'static str,
        f: impl Fn(&T) -> K + Send + Sync + 'static,
    ) where
        T: 'static,
        K: crate::KeyType,
    {
        let index = self.index_of(place, "key");
        if !self.own_place(index, "key") {
            return;
        }
        let at = At::Place(index as u32, OfPlace::Keys);
        let meta = &mut self.places[index].meta;
        let place = meta.name.clone();
        if name.is_empty() {
            let what = Named::Key { place };
            self.faults.add(at, empty_name(what));
            return;
        }
        if meta.gives_quiescent(name) {
            let problem = BuildError::ReservedKeyName {
                place,
                name: name.to_owned(),
                also: Box::default(),
            };
            self.faults.add(at, problem);
            return;
        }
        let keys = meta.keys.get_or_insert_default();
        if keys.names.contains(&name) {
            let problem = BuildError::DuplicateKeyName {
                place,
                name: name.to_owned(),
                also: Box::default(),
            };
            self.faults.add(at, problem);
            return;
        }
        Arc::make_mut(keys).add(name, f);
    }

    /// Gives a place's tokens a [`Style`]: what each looks like, derived
    /// from its value by `f`, as its keys are by their functions (see the
    /// [`style`](crate::style) module). [`Net::style`] reads one token's.
    ///
    /// ```
    /// use petritype::NetBuilder;
    /// use petritype::style::{Rgb, Style};
    ///
    /// let mut b = NetBuilder::new();
    /// let load = b.place::<u32>("Load");
    /// b.style(load, |kg: &u32| {
    ///     Style::default().with_fill(if *kg > 10 { Rgb(0xd9, 0x4f, 0x4f) } else { Rgb(0, 0x80, 0) })
    /// });
    /// b.seed(load, [12]);
    /// let net = b.build()?;
    ///
    /// let (heavy, _) = net.tokens(load.id()).next().unwrap();
    /// assert_eq!(net.style(load.id(), heavy).unwrap().fill, Some(Rgb(0xd9, 0x4f, 0x4f)));
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    ///
    /// A style is derived whenever a reader asks, never stored, so a token
    /// that changes changes its look. Like a key function, `f` should be a
    /// pure function of the token that does not panic. A second call for
    /// the same place replaces the first.
    ///
    /// # Errors
    ///
    /// [`BuildError::PortOption`] from [`build`](NetBuilder::build) if
    /// `place` is a port of one of this net's subnet places
    /// ([`port_of`](NetBuilder::port_of)), whose subnet's definition says
    /// what it is. The call itself is infallible, as the other per-place
    /// options are.
    ///
    /// # Panics
    ///
    /// If `place` came from a different builder.
    pub fn style<T: 'static>(
        &mut self,
        place: PlaceRef<T>,
        f: impl Fn(&T) -> Style + Send + Sync + 'static,
    ) {
        self.style_as(place, f, "style");
    }

    /// [`style`](NetBuilder::style), `method` naming the call for a port's
    /// [`BuildError::PortOption`].
    fn style_as<T: 'static>(
        &mut self,
        place: PlaceRef<T>,
        f: impl Fn(&T) -> Style + Send + Sync + 'static,
        method: &'static str,
    ) {
        let index = self.index_of(place, method);
        if self.own_place(index, method) {
            self.places[index].meta.style = Some(style_fn(f));
        }
    }

    /// Styles a place's tokens with their own [`TokenStyle`]: the one line
    /// that opts a place in, `self.style(place, T::style)`.
    ///
    /// Places have no trait bound, and Rust no specialisation to find the
    /// implementation by itself, so a token type that implements the trait
    /// is styled only where its place says so.
    ///
    /// # Errors
    ///
    /// As [`style`](NetBuilder::style): [`BuildError::PortOption`] from
    /// [`build`](NetBuilder::build) for a port of one of this net's subnet
    /// places.
    ///
    /// # Panics
    ///
    /// If `place` came from a different builder.
    pub fn styled<T: TokenStyle + 'static>(&mut self, place: PlaceRef<T>) {
        self.style_as(place, <T as TokenStyle>::style, "styled");
    }

    /// Gives a place a [`PlaceStyle`]: a rule for drawing the place itself
    /// that the viewer evaluates, such as
    /// [`PlaceStyle::fill_token`]. It is shape, not state: on
    /// [`PlaceInfo::style`](crate::PlaceInfo::style) and in the
    /// [`Topology`](crate::Topology). A second call replaces the first.
    ///
    /// # Errors
    ///
    /// As [`style`](NetBuilder::style): [`BuildError::PortOption`] from
    /// [`build`](NetBuilder::build) for a port of one of this net's subnet
    /// places.
    ///
    /// # Panics
    ///
    /// If `place` came from a different builder.
    pub fn place_style<T: 'static>(&mut self, place: PlaceRef<T>, style: PlaceStyle) {
        let index = self.index_of(place, "place_style");
        if self.own_place(index, "place_style") {
            self.places[index].meta.place_style = Some(style);
        }
    }

    /// Declares a *group*: a named set of this net's places and
    /// transitions, which drawings read and the engine never does. A large
    /// flat net whose parts all read and change one shared place cannot be
    /// split into subnets, and is read by gathering its parts under names
    /// instead.
    ///
    /// A group has a name and its place in the order the groups are
    /// declared in, which is the order drawings place them in, and nothing
    /// else. [`in_group`](NetBuilder::in_group) puts a place in it and
    /// [`TransitionBuilder::group`] a transition. Declaring one changes no
    /// node's id and not the order the nodes are declared in, so firing,
    /// stepping, ids, saving and the events are those of the same net with
    /// no groups. A [subnet](NetBuilder::subnet_place) has groups of its
    /// own, from its own definition, and so does a net carried by a token.
    ///
    /// ```
    /// use petritype::{Lent, NetBuilder, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let energy = b.place::<u32>("Energy");             // shared, in no group
    /// let walk = b.group("Walk");                         // GroupRef
    /// let trail = b.place::<u32>("Trail");
    /// let paid = b.place::<u32>("Walk Paid");
    /// b.in_group(walk, trail);
    /// b.in_group(walk, paid);
    /// b.transition("Fund Walk", (TakeArc::new(trail).named("trail"), TakeArc::new(energy).named("energy")), (paid.named("paid").passing_on("trail"), energy.named("energy")), |leg: Lent<u32>, e: Lent<u32>| {
    ///     (leg.pass_on(), *e - 1)
    /// })
    /// .group(walk);
    /// let net = b.build()?;
    ///
    /// assert_eq!(net.groups().collect::<Vec<_>>(), ["Walk"]);
    /// let groups: Vec<_> = net.places().map(|(_, info)| info.group).collect();
    /// assert_eq!(groups, [None, Some("Walk"), Some("Walk")]);
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`BuildError::DuplicateGroupName`] from [`build`](NetBuilder::build)
    /// if two groups share a name, and [`BuildError::EmptyName`] for the
    /// empty string. Names may hold any characters, at least one, and none
    /// of them means anything. The call itself is infallible, as the other
    /// options are.
    pub fn group(&mut self, name: impl Into<String>) -> GroupRef {
        let group = GroupRef::new(self.net, self.groups.len() as u32);
        self.groups.push(name.into());
        group
    }

    /// Puts a place in a group, one that [`group`](NetBuilder::group)
    /// declared. Only drawings read it.
    ///
    /// `place` is a place of any kind, as a [`PlaceRef`] or a
    /// [`QuantityRef`], or a
    /// [subnet place](NetBuilder::subnet_place), as a [`SubnetRef`], which a
    /// drawing then draws inside the group's frame. A transition is put in a
    /// group where it is declared, with [`TransitionBuilder::group`]. A
    /// place is in one group or in none, and the same group again changes
    /// nothing. Being in a group changes nothing about the place's name,
    /// which stays unique among the net's places.
    ///
    /// # Errors
    ///
    /// From [`build`](NetBuilder::build):
    /// [`BuildError::PlaceInTwoGroups`] if the place is put in a second
    /// group, where it stays in the first until then, and
    /// [`BuildError::PortInGroup`] if it is a port of one of this net's
    /// subnet places ([`port_of`](NetBuilder::port_of)), which is drawn in
    /// its subnet place's box and goes where the box goes. The call itself
    /// is infallible, as the other per-place options are.
    ///
    /// # Panics
    ///
    /// If `place` or `group` came from a different builder.
    pub fn in_group(&mut self, group: GroupRef, place: impl PlaceHandle) {
        let (place, net) = place.handle();
        let index = self.index_of_erased(place, net, "in_group");
        let node = Node::Place(place.0);
        let group = self.group_index(group, "in_group", node);
        let meta = &self.places[index].meta;
        if let Some(window) = meta.window {
            let problem = BuildError::PortInGroup {
                place: meta.name.clone(),
                subnet: self.places[window.subnet.0 as usize].meta.name.clone(),
                group: self.groups[group as usize].clone(),
                also: Box::default(),
            };
            let at = At::Place(index as u32, OfPlace::Group);
            self.faults.add(at, problem);
            return;
        }
        self.put_in_group(node, group);
    }

    /// Gives a place its initial tokens. Repeated calls append.
    ///
    /// Seeded tokens get their ids at [`build`](NetBuilder::build) time, in
    /// place order, so they are the lowest ids in the net and every later
    /// token sorts after them.
    ///
    /// Seeding is setup, not change: it emits no events and leaves
    /// [`Net::state_counter`] at zero. A view attaching to a fresh net reads
    /// the initial marking with [`Net::places`] and [`Net::tokens`], and only
    /// then follows what happens next with [`Net::observe`] or
    /// [`Net::record_events`].
    ///
    /// # Panics
    ///
    /// If `place` came from a different builder.
    pub fn seed<T, I>(&mut self, place: PlaceRef<T>, tokens: I)
    where
        T: Send + Sync + 'static,
        I: IntoIterator<Item = T>,
    {
        let index = self.index_of(place, "seed");
        self.seeds[index].extend(
            tokens
                .into_iter()
                .map(|token| Arc::new(token) as ErasedToken),
        );
    }

    /// Records how to convert this place's tokens to and from JSON, for
    /// [`Net::json`], the JSON commands, and
    /// [`Net::export_marking`] and [`Net::import_marking`], which want every
    /// place marked.
    ///
    /// A save keeps each token as it is or is refused: a token is written, read
    /// back and compared with itself by what its `Serialize` tells. So one variant
    /// of an untagged enum whose JSON an earlier variant takes is not saved: put
    /// the variant that asks for more first. Two variants of the same fields are
    /// told apart where the enum is `T` itself, or where they hold types of two
    /// names, and the later is not saved; elsewhere inside a token it is, and
    /// comes back as the earlier.
    ///
    /// Serialisation is opt-in per place: most tokens are never inspected
    /// structurally, and requiring `Serialize` on every token type would tax
    /// every author for a feature few need.
    ///
    /// A [nested](NetBuilder::place_nested) place is marked the same way,
    /// after it is declared: a token type with a [`Net`] field derives both
    /// traits, and its nets travel in `Net`'s own saved form, rebuilt on the
    /// way in from the templates of [`templates`](NetBuilder::templates).
    ///
    /// # Errors
    ///
    /// As [`style`](NetBuilder::style): [`BuildError::PortOption`] from
    /// [`build`](NetBuilder::build) for a port of one of this net's subnet
    /// places, which its subnet's definition marks serializable or not.
    ///
    /// # Panics
    ///
    /// If `place` came from a different builder.
    #[cfg(feature = "serde")]
    pub fn serializable<T>(&mut self, place: PlaceRef<T>)
    where
        T: serde::Serialize + serde::de::DeserializeOwned + Send + Sync + 'static,
    {
        let index = self.index_of(place, "serializable");
        if !self.own_place(index, "serializable") {
            return;
        }
        let meta = &mut self.places[index].meta;
        meta.to_json = Some(crate::place::to_json_of::<T> as crate::place::ToJsonFn);
        meta.to_saved_json = Some(crate::place::to_saved_json_of::<T> as crate::place::ToJsonFn);
        meta.from_json = Some(crate::place::from_json_of::<T> as crate::place::FromJsonFn);
    }

    /// Gives the net a parameter: a value with a name, of any type that is
    /// `Clone`.
    ///
    /// A parameter is a run-varying value a transition needs but that is not
    /// a token: a tuning constant, the address of a service, the
    /// configuration of this run. A transition asks for it by name with
    /// [`Param::<T>::named(name)`](crate::Param), and its transition
    /// function is handed a clone; a [guard](crate::Guard) that names it is
    /// handed a reference, whether the transition function takes it or not;
    /// and, when its type is a [key type](crate::KeyType), a standard
    /// filter compares a key with it in place of a fixed value
    /// ([`Parameter`](crate::Parameter)). Giving one is setup, not change:
    /// it emits nothing and moves no counter, and
    /// [`Net::set_param`](crate::Net::set_param) is how it is replaced once
    /// the net runs.
    ///
    /// ```
    /// # use petritype::{Launch, Lent, NetBuilder, Param, TakeArc};
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<u32>("Inbox");
    /// let out = b.place::<u32>("Out");
    /// b.seed(inbox, [7]);
    /// b.param("scale", 3_u32);
    /// b.transition(
    ///     "Scale",
    ///     (TakeArc::new(inbox).named("inbox"), Param::<u32>::named("scale")),
    ///     (out.named("out"),),
    ///     |n: Lent<u32>, scale: u32| (*n * scale,),
    /// );
    /// let mut net = b.build()?;
    ///
    /// net.fire_with(None, Launch::WAIT)?;
    /// let token = net.tokens(out.id()).next().expect("one token").0;
    /// assert_eq!(net.token::<u32>(out.id(), token), Some(&21));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// A parameter is found by its name, so two of one type need no
    /// newtypes. Giving a parameter no transition asks for is allowed: it is
    /// a value the net carries, for a guard, a filter or a reader.
    ///
    /// # A parameter is data
    ///
    /// Its value is written into a save and read back as itself, which is
    /// checked as the net is built and at every set
    /// ([`NetError::ParamNotSerializable`](crate::NetError::ParamNotSerializable)),
    /// so that no save fails, or loses a value unseen, because of a
    /// parameter. A `NaN`, a map whose keys JSON has no text for, a
    /// `Some(None)`, a length finer than JSON keeps and an instant that is no
    /// whole millisecond, the step of a net's clock, are refused. A type is asked nothing beyond serde's traits, so what its
    /// `Serialize` leaves out, a field it skips, is not seen to be lost. A
    /// type that serde does not both write and read, a connection, a
    /// function or a `&'static str` among them, does not compile.
    ///
    /// ```compile_fail,E0277
    /// # use petritype::NetBuilder;
    /// let mut b = NetBuilder::new();
    /// b.param("double", (|n| 2 * n) as fn(u32) -> u32);
    /// ```
    ///
    /// A live thing, a connection say, is made by a transition function from
    /// details held in parameters. A secret is no parameter's value: a
    /// parameter is saved, and shown to readers of the wire.
    ///
    /// A `JsonCommand::SetParam` sets a parameter by its name. A length, a
    /// [`Duration`](std::time::Duration), is written as a number of seconds,
    /// and an instant, a [`SystemTime`](crate::SystemTime), as its text,
    /// `"2027-01-15T09:00:00.000Z"`, as the protocol writes them, and an
    /// `Option` of an instant so too, or as `null`; any other value in its
    /// serde form.
    ///
    /// ```
    /// # use petritype::{JsonCommand, NetBuilder};
    /// # use petritype::serde_json::json;
    /// let mut b = NetBuilder::new();
    /// b.param("season", "Autumn".to_owned());
    /// let mut net = b.build()?;
    ///
    /// net.apply_json(JsonCommand::SetParam { param: "season".into(), value: json!("Winter") })?;
    /// assert_eq!(net.param::<String>("season").map(String::as_str), Some("Winter"));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// Without the `serde` feature nothing is saved or sent, so nothing is
    /// checked, and the bound is `Clone + Send + Sync + 'static` alone. The
    /// cost: turning the feature on refuses, as the net is compiled, a
    /// parameter that is no data.
    ///
    /// # Errors
    ///
    /// From [`build`](NetBuilder::build):
    /// [`BuildError::DuplicateParamName`] for a name given twice,
    /// [`BuildError::EmptyName`] for the empty string, and
    /// [`BuildError::ParamNotSerializable`] for a value a save does not keep.
    #[cfg(feature = "serde")]
    pub fn param<T>(&mut self, name: impl Into<String>, value: T)
    where
        T: serde::Serialize + serde::de::DeserializeOwned + Clone + Send + Sync + 'static,
    {
        self.params.push(ParamSlot::new(
            name.into(),
            TypeId::of::<T>(),
            type_name::<T>(),
            Arc::new(value) as ErasedToken,
            clone_of::<T> as CloneFn,
            crate::param::ParamForm::of::<T>(),
        ));
    }

    /// Gives the net a parameter: a named value a transition needs that is
    /// no token, a tuning constant or the configuration of this run. A
    /// transition asks for it by name with
    /// [`Param::<T>::named(name)`](crate::Param), and its transition function
    /// is handed a clone, hence the bound; a [guard](crate::Guard) that names
    /// it is handed a reference; and, when its type is a [key
    /// type](crate::KeyType), a standard filter compares a key with it
    /// ([`Parameter`](crate::Parameter)). It is found by its name, so two of
    /// one type need no newtypes. [`Net::set_param`](crate::Net::set_param)
    /// replaces it once the net runs.
    ///
    /// A parameter is data. Without the `serde` feature, as here, nothing is
    /// saved or sent, so nothing is checked. With it the bound is serde's
    /// too, `Serialize + DeserializeOwned`, and a value a save does not keep
    /// is refused as the net is built and at every set. The cost: turning the
    /// feature on refuses, as the net is compiled, a parameter that is no
    /// data, a connection say, which a transition function makes from details
    /// held in parameters.
    ///
    /// # Errors
    ///
    /// [`BuildError::DuplicateParamName`] from [`build`](NetBuilder::build)
    /// for a name given twice, and [`BuildError::EmptyName`] for the empty
    /// string.
    #[cfg(not(feature = "serde"))]
    pub fn param<T: Clone + Send + Sync + 'static>(&mut self, name: impl Into<String>, value: T) {
        self.params.push(ParamSlot::new(
            name.into(),
            TypeId::of::<T>(),
            type_name::<T>(),
            Arc::new(value) as ErasedToken,
            clone_of::<T> as CloneFn,
        ));
    }

    /// Registers one template for the net's nested tokens: the function that
    /// builds an inner net, under the name a saved token gives it. The net
    /// decodes its tokens with [`Net::templates`] in
    /// [scope](crate::Templates::scope), so a vehicle
    /// read back from JSON gets its cabin rebuilt by the `"Cabin"` template
    /// registered here. Chainable; a second template of one name replaces
    /// the first.
    ///
    /// See [`Templates::register`](crate::Templates::register) for the
    /// factory's shape.
    #[cfg(feature = "serde")]
    pub fn template<F, E>(&mut self, name: impl Into<String>, factory: F) -> &mut Self
    where
        F: Fn(&crate::Params) -> Result<Net, E> + Send + Sync + 'static,
        E: Into<Box<dyn std::error::Error + Send + Sync>>,
    {
        self.templates.register(name, factory);
        self
    }

    /// Gives the net every template of a registry, as
    /// [`template`](NetBuilder::template) would one by one; a name already
    /// registered is replaced. Chainable.
    ///
    /// The usual order: build the registry, build the tokens' inner nets
    /// from it ([`Templates::build`](crate::Templates::build), which stamps
    /// them so they can be saved), then hand the outer net the same
    /// registry, so it can read them back.
    #[cfg(feature = "serde")]
    pub fn templates(&mut self, templates: &crate::Templates) -> &mut Self {
        self.templates.merge(templates);
        self
    }

    /// Declares a transition: what it reads, what it writes, and the
    /// ordinary Rust closure that turns the first into the second.
    ///
    /// ```
    /// # use petritype::{Lent, NetBuilder, ReadArc, ResetArc};
    /// # #[derive(Debug, Clone)] struct Parcel { weight: f32 }
    /// # #[derive(Debug, Clone)] struct Config { max_weight: f32 }
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<Parcel>("Inbox");
    /// let config = b.place::<Config>("Config");
    /// let heavy = b.place::<Parcel>("Heavy");
    /// let light = b.place::<Parcel>("Light");
    /// let count = b.place::<u32>("Count");
    ///
    /// let weigh = b.transition(
    ///     "Weigh",
    ///     (ResetArc::new(inbox).at_least(1).named("parcels"), ReadArc::new(config).named("config")),
    ///     (
    ///         heavy.named("heavy").passing_on("parcels").at_least(0),
    ///         light.named("light").passing_on("parcels").at_least(0),
    ///         count.named("count").at_most(1),
    ///     ),
    ///     |parcels: Vec<Lent<Parcel>>, config: &Config| {
    ///         let (h, l): (Vec<_>, Vec<_>) =
    ///             parcels.into_iter().partition(|p| p.weight > config.max_weight);
    ///         let n = (h.len() + l.len()) as u32;
    ///         let on = |all: Vec<Lent<Parcel>>| all.into_iter().map(Lent::pass_on).collect::<Vec<_>>();
    ///         (on(h), on(l), Some(n))
    ///     },
    /// )
    /// .id();
    /// # b.build().expect("the declarations fit the transition function");
    /// ```
    ///
    /// The three type-checked relationships are:
    ///
    /// - one transition function parameter per input, of the type that
    ///   input produces ([`InputArc`](crate::InputArc)), which for an arc
    ///   depends on how it reads its place, and for a
    ///   [`Param<T>`](crate::Param), which reads no place at all, is `T`;
    /// - one returned element per output arc, holding one token, zero or one,
    ///   or many ([`IntoTokens`](crate::IntoTokens)), unless the transition
    ///   function returns a value that is not a tuple, which is
    ///   [routed](crate::RoutedOutput) by type instead, in which case the
    ///   order of the outputs does not matter;
    /// - the return value as a whole is the outputs, or a `Result` of them
    ///   ([`IntoOutcome`](crate::IntoOutcome)).
    ///
    /// What each output arc declares, how many tokens and whose
    /// ([`OutputArc`](crate::OutputArc)), is checked against the type of its
    /// element when the net is built, where the type tells, and against
    /// what each firing returns when it lands: above, each parcel is passed
    /// on to heavy or to light, and the count may be none.
    ///
    /// The transition function may be a closure, a function by name, or
    /// either of those with a placement function composed after it by
    /// [`placement_function`](crate::PlacementFunction::placement_function),
    /// in which case the transition function may return any type, which the
    /// placement function is handed, and the
    /// [`Placement`](crate::Placement) it answers names its output arcs
    /// itself and is checked when its tokens land.
    ///
    /// Annotate the closure's parameter types. Inference through the arity
    /// traits is not reliable, and the annotation doubles as documentation of
    /// what flows along each arc.
    ///
    /// Declaring a transition is setup, not change: it emits no events and
    /// leaves every counter at zero.
    ///
    /// # Panics
    ///
    /// If any arc or output place came from another net.
    pub fn transition<Arcs, Outputs, F, Marker>(
        &mut self,
        name: impl Into<String>,
        inputs: Arcs,
        outputs: Outputs,
        function: F,
    ) -> TransitionBuilder<'_>
    where
        Arcs: InputArcs,
        Outputs: OutputPlaces,
        F: TransitionFn<Arcs, Outputs, Marker>,
    {
        let shapes = <F as TransitionFnSealed<Arcs, Outputs, Marker>>::shapes();
        let placement = TransitionFnSealed::placement_function(&function);
        // Wrapping the transition function also resolves its routing, if it
        // has any; the problems it may find are kept until `build`.
        let (function, problems) = TransitionFnSealed::into_erased(function);
        self.declare(
            name.into(),
            &inputs,
            &outputs,
            (shapes, placement),
            (Function::Called(function), problems),
        )
    }

    /// Declares a transition whose function is async: its call gives a
    /// future, which a task of the program's executor runs to its end,
    /// taking no thread of the library's. Otherwise it is declared as
    /// [`transition`](NetBuilder::transition) declares one, and its
    /// firings are launched, waited for and landed as any.
    ///
    /// The function is handed what a function on a thread is handed, owned,
    /// so that its future may hold it across its waits: a
    /// [`Loan`](crate::Loan) for each token it takes and a
    /// [`ReadLoan`](crate::ReadLoan) for each it reads, a list of them where
    /// a function on a thread is handed a list (a list arc, a batch
    /// firing), a parameter's clone, and its firing
    /// ([`AskFiring`](crate::AskFiring)). The closure keeps no state, and
    /// its future owns all it uses and is `Send`
    /// ([`AsyncTransitionFn`](crate::AsyncTransitionFn)). A
    /// [placement function](crate::PlacementFunction) after it is never
    /// async, and runs in the same task once the future's value is ready.
    ///
    /// Its firings launch through the [`Spawner`](crate::Spawner) of the
    /// outermost net of the tree ([`Net::set_spawner`]): a launch with
    /// none, or one its spawner refuses, is refused before anything is
    /// taken ([`NetError::NoSpawner`](crate::NetError::NoSpawner)). The
    /// function begins at its task's first step, and never begins if its
    /// firing has ended or run out of time by then. A firing that ends
    /// with its function unfinished, past its real-time limit or its
    /// deadline, or cancelled, stops it at the call that notices: the net
    /// drops its future, at once if it is waiting, else as soon as the step
    /// it is in returns, and it is abandoned only until then. Its firings
    /// count against nothing but its auto-concurrency, and use none of the
    /// thread limit.
    ///
    /// ```
    /// use petritype::{Loan, NetBuilder, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let urls = b.place::<String>("Urls");
    /// let pages = b.place::<String>("Pages");
    /// b.transition_async(
    ///     "Fetch",
    ///     (TakeArc::new(urls).named("url"),),
    ///     (pages.named("page"),),
    ///     |url: Loan<String>| async move { (format!("the page at {}", *url),) },
    /// )
    /// .auto_concurrency(8);
    /// let net = b.build()?;
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    ///
    /// Refused when the net is built
    /// ([`BuildError::AsyncRefused`](crate::BuildError::AsyncRefused)): one
    /// declared [inline](crate::TransitionBuilder::inline), one whose
    /// [`per_thread`](crate::TransitionBuilder::per_thread) is not 1, and
    /// one with an arc that reaches into the nets of the tokens it takes or
    /// cancels what is reserved there, which an async function does not do
    /// yet.
    ///
    /// # Panics
    ///
    /// If any arc or output place came from another net.
    ///
    /// [`Net::set_spawner`]: crate::Net::set_spawner
    pub fn transition_async<Arcs, Outputs, F, Marker>(
        &mut self,
        name: impl Into<String>,
        inputs: Arcs,
        outputs: Outputs,
        function: F,
    ) -> TransitionBuilder<'_>
    where
        Arcs: InputArcs,
        Outputs: OutputPlaces,
        F: AsyncTransitionFn<Arcs, Outputs, Marker>,
    {
        let shapes = <F as AsyncTransitionFnSealed<Arcs, Outputs, Marker>>::shapes();
        let placement = AsyncTransitionFnSealed::placement_function(&function);
        let (function, problems) = AsyncTransitionFnSealed::into_erased_async(function);
        self.declare(
            name.into(),
            &inputs,
            &outputs,
            (shapes, placement),
            (Function::Awaited(function), problems),
        )
    }

    /// Declares a transition with no transition function: one that only moves
    /// what its arcs declare. It takes from a quantitative place or puts into
    /// one ([`amount_arc`](TransitionBuilder::amount_arc)), produces no token,
    /// and leaves no amount to a function.
    ///
    /// Its firing takes no thread and lands within the call that launches it,
    /// in a step after the step's last launch, as an
    /// [inline](TransitionBuilder::inline) one's does. It cannot fail, so what
    /// goes with a function does not compile on it: a real-time limit, a
    /// deadline, tries and a wait between them, a switch-off when failed, a
    /// share of a thread, and inline. What the net sets of these says nothing
    /// of it. It may wait for its launch, which then hands no value.
    ///
    /// ```
    /// use petritype::NetBuilder;
    ///
    /// let mut b = NetBuilder::new();
    /// let well = b.quantitative_place::<f64>("Well");
    /// b.seed_amount(well, 10.0);
    /// let butt = b.quantitative_place::<f64>("Butt");
    /// b.capacity(butt, 7.0);
    /// let pump = b
    ///     .transition_no_function("Pump")
    ///     .amount_arc(well.take(2.0).named("out_of"))
    ///     .amount_arc(butt.put(2.0).named("into"))
    ///     .id();
    /// let mut net = b.build()?;
    /// net.fire(pump)?;
    /// assert_eq!((net.level(well).amount, net.level(butt).amount), (8.0, 2.0));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`BuildError::AmountArcsRefused`] from [`build`](NetBuilder::build) for
    /// one none of whose arcs takes or puts an amount, and for an arc that
    /// declares a [reach](crate::TakeArc::reaching), there being no function to
    /// change a net it takes.
    pub fn transition_no_function(
        &mut self,
        name: impl Into<String>,
    ) -> TransitionBuilder<'_, crate::transition::NoFunction> {
        let declared = self.declare(
            name.into(),
            &(),
            &(),
            (Vec::new(), None),
            (Function::None, Vec::new()),
        );
        declared.builder.transition_slot(declared.id).inline = true;
        declared
    }

    /// The declaration of a transition, written once for both forms of its
    /// function: its arcs, parameters and outputs read off `inputs` and
    /// `outputs`, beside its function, wrapped, what the type of its
    /// outcome tells of its outputs, and its placement function's name and
    /// type, if it has one.
    fn declare<Arcs: InputArcs, Outputs: OutputPlaces, F>(
        &mut self,
        name: String,
        inputs: &Arcs,
        outputs: &Outputs,
        (mut shapes, placement_function): (
            Vec<crate::transition_fn::Shape>,
            Option<(String, std::any::TypeId)>,
        ),
        (function, problems): (Function, Vec<RoutingProblem>),
    ) -> TransitionBuilder<'_, F> {
        let mut described = Vec::new();
        ArcTupleSealed::describe(inputs, &mut described);
        let mut arcs = Vec::with_capacity(described.len());
        let mut input_names = Vec::with_capacity(described.len());
        let mut filters = Vec::with_capacity(described.len());
        let mut reaches = Vec::with_capacity(described.len());
        let mut cancels_reserved = Vec::with_capacity(described.len());
        let mut at_least = Vec::with_capacity(described.len());
        let mut at_most = Vec::with_capacity(described.len());
        let mut params = Vec::new();
        let mut param_names = Vec::new();
        // The tuple is the transition function's parameter list, so its
        // order has to survive the split into arcs and parameters.
        let mut args = Vec::with_capacity(described.len());
        for spec in described {
            match spec {
                InputSpec::Arc {
                    name,
                    place,
                    kind,
                    net,
                    filter,
                    reaches: reach,
                    cancels_reserved: cancels,
                    at_least: least,
                    at_most: most,
                } => {
                    self.index_of_erased(place, net, "transition");
                    args.push(ArgSource::Arc(arcs.len()));
                    arcs.push((place, kind));
                    input_names.push(name);
                    filters.push(filter);
                    reaches.push(reach);
                    cancels_reserved.push(cancels);
                    at_least.push(least);
                    at_most.push(most);
                }
                InputSpec::Param {
                    name,
                    type_id,
                    type_name,
                } => {
                    param_names.push(name.clone());
                    params.push(type_name);
                    args.push(ArgSource::Param {
                        name,
                        type_id,
                        type_name,
                    });
                }
                InputSpec::Amount { name, kind } => args.push(ArgSource::Amount { name, kind }),
                InputSpec::AmountByName { name, kind } => {
                    args.push(ArgSource::AmountByName { name, kind });
                }
                InputSpec::Firing => args.push(ArgSource::Firing),
            }
        }

        let mut described = Vec::new();
        PlaceTupleSealed::describe(outputs, &mut described);
        let mut targets = Vec::with_capacity(described.len());
        let mut output_names = Vec::with_capacity(described.len());
        let mut declared = Vec::with_capacity(described.len());
        let mut positions = Vec::with_capacity(described.len());
        let mut given = Vec::new();
        for OutputSpec {
            place,
            net,
            name,
            declared: declares,
            left,
        } in described
        {
            self.index_of_erased(place, net, "transition");
            // One that leaves its amount to the function is no arc of tokens:
            // it stands among the transition's arcs of amounts.
            if let Some(left) = left {
                positions.push(Position::Amount(given.len()));
                given.push(crate::amount_given::declared(name, place, left));
                continue;
            }
            positions.push(Position::Tokens(targets.len()));
            targets.push(place);
            output_names.push(name);
            declared.push(declares);
        }
        let id = TransitionId::of(Family(self.net), self.transitions.len());
        self.routing.push(problems);
        self.declared.push(declared);
        // The shape of an amount says nothing of tokens.
        let mut of_tokens = positions
            .iter()
            .map(|position| matches!(position, Position::Tokens(_)));
        shapes.retain(|_| of_tokens.next().unwrap_or(true));
        self.shapes.push(shapes);
        let outputs = targets.len();
        self.transitions.push(TransitionSlot {
            shared_name: std::sync::Arc::from(name.as_str()),
            name,
            shared: crate::sharing::shared_arcs(&arcs),
            inputs: arcs,
            input_names,
            filters,
            repeats_a_filter: false,
            reaches: reaches.into(),
            reach_rules: std::sync::Arc::from([]),
            reach_room: false,
            reach_removes: false,
            cancels_reserved,
            at_least,
            at_most,
            capped: false,
            chosen_by_binding_function: Vec::new(),
            whole: Vec::new(),
            params,
            param_names,
            args,
            outputs: targets,
            output_names,
            output_counts: vec![crate::arc::OutputCount::ONE; outputs],
            passes_on: vec![None; outputs],
            output_rules: vec![crate::transition::OutputRule::ONE; outputs],
            amounts: (!given.is_empty()).then(|| Box::new(Amounts::of(given, positions))),
            limited: false,
            frees_room: false,
            frees_levels: false,
            // The one place where both the typed function and the erased
            // engine are in scope, so the one place the wrapper can be built.
            function,
            flights: Vec::new(),
            auto_concurrency: 1,
            batch: None,
            per_thread: 1,
            counts: crate::transition::Counts::default(),
            guard: None,
            placement_function,
            binding_function: None,
            binding: None,
            pins: Vec::new(),
            asked: Vec::new(),
            priority: crate::priority::PriorityInfo::default(),
            priority_asked: Vec::new(),
            switched_on: true,
            group: None,
            inline: false,
            waits_for_launch: false,
            real_time_limit: None,
            external: None,
            timing: None,
            net_time_deadline: None,
            tries: None,
            wait_between_tries: None,
            switched_off_when_failed: None,
        });
        TransitionBuilder {
            builder: self,
            id,
            function: std::marker::PhantomData,
        }
    }

    /// Declares a control: a widget a viewer shows, with the function a press
    /// of it asks for a command (see the [`control`](crate::control) module).
    /// The built net lists its controls in declaration order,
    /// [`Net::controls`], and applies one's command with [`Net::press`].
    ///
    /// # Errors
    ///
    /// [`BuildError::DuplicateControlName`] from [`build`](NetBuilder::build)
    /// if two controls share a name, and [`BuildError::EmptyName`] for one
    /// named by the empty string. The call itself is infallible, as the other
    /// options are: what a control is, beyond its name, was checked when it
    /// was made ([`ControlError`](crate::ControlError)).
    pub fn control(&mut self, control: Control) -> &mut Self {
        self.controls.push(control);
        self
    }

    /// Sets the maximum number of characters [`Net::label`] returns before
    /// truncating. The default is 100.
    pub fn label_limit(&mut self, limit: usize) {
        self.label_limit = limit;
    }

    /// Sets the real-time limit of every transition of the net that gives
    /// none of its own with
    /// [`TransitionBuilder::real_time_limit`](crate::TransitionBuilder::real_time_limit):
    /// the real time one of its firings may take, from its launch until its
    /// transition function returns. Without it,
    /// [`DEFAULT_REAL_TIME_LIMIT`](crate::DEFAULT_REAL_TIME_LIMIT). So a
    /// game sets half a millisecond once.
    ///
    /// ```
    /// use std::time::Duration;
    /// # use petritype::{Lent, NetBuilder, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<u32>("Inbox");
    /// let out = b.place::<u32>("Out");
    /// b.real_time_limit(Duration::from_micros(500));
    /// b.transition("Move", (TakeArc::new(inbox).named("inbox"),), (out.named("out").passing_on("inbox"),), |n: Lent<u32>| (n.pass_on(),));
    /// b.transition("Think", (TakeArc::new(out).named("out"),), (inbox.named("inbox").passing_on("out"),), |n: Lent<u32>| (n.pass_on(),))
    ///     .real_time_limit(Duration::from_millis(20));
    /// let net = b.build()?;
    /// let limits: Vec<Duration> = net.transitions().map(|(_, info)| info.real_time_limit).collect();
    /// assert_eq!(limits, [Duration::from_micros(500), Duration::from_millis(20)]);
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`BuildError::InvalidRealTimeLimit`] from [`build`](NetBuilder::build)
    /// for a limit of zero, or one the clock cannot count to.
    pub fn real_time_limit(&mut self, limit: std::time::Duration) -> &mut Self {
        self.real_time_limit = Some(limit);
        self
    }

    /// Sets the tries of every transition of the net that gives none of its
    /// own with [`TransitionBuilder::tries`](crate::TransitionBuilder::tries):
    /// how many times the function of one of its firings may be started.
    /// Without it, 1. A net inside this one takes nothing from it.
    ///
    /// ```
    /// # use petritype::{Lent, NetBuilder, TakeArc};
    /// let mut b = NetBuilder::new();
    /// let orders = b.place::<u32>("Orders");
    /// b.tries(3);
    /// b.transition("Charge", (TakeArc::new(orders).named("order"),), (), |_: Lent<u32>| {});
    /// b.transition("Refund", (TakeArc::new(orders).named("order"),), (), |_: Lent<u32>| {})
    ///     .tries(1);
    /// let net = b.build()?;
    /// let tries: Vec<u32> = net.transitions().map(|(_, info)| info.tries).collect();
    /// assert_eq!(tries, [3, 1]);
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`BuildError::InvalidTries`] from [`build`](NetBuilder::build) for 0.
    pub fn tries(&mut self, tries: u32) -> &mut Self {
        self.tries = Some(tries);
        self
    }

    /// Sets the wait between tries of every transition of the net of more
    /// than 1 try that gives none of its own with
    /// [`TransitionBuilder::wait_between_tries`](crate::TransitionBuilder::wait_between_tries).
    /// Without it, [doubling](crate::Timing::doubling) from 1 second.
    ///
    /// # Errors
    ///
    /// From [`build`](NetBuilder::build): [`BuildError::WaitWithoutTries`]
    /// when no transition of the net has more than 1 try, and
    /// [`BuildError::WaitRefused`] for a wait that cannot be one.
    pub fn wait_between_tries(&mut self, wait: impl Into<crate::timing::Timing>) -> &mut Self {
        self.wait_between_tries = Some(wait.into());
        self
    }

    /// Sets whether a failure switches off every transition of the net
    /// that says nothing of its own with
    /// [`TransitionBuilder::switched_off_when_failed`](crate::TransitionBuilder::switched_off_when_failed).
    /// Without it, false.
    pub fn switched_off_when_failed(&mut self, switched_off: bool) -> &mut Self {
        self.switched_off_when_failed = Some(switched_off);
        self
    }

    /// Sets how the built net breaks ties among the transitions it would
    /// offer a selector, the firable ones that can launch now, which share
    /// one priority, when it has no selector: batch order
    /// ([`TieBreak::FirstDeclared`], the default), flow order
    /// ([`TieBreak::LastDeclared`]) or turn order
    /// ([`TieBreak::RoundRobin`]). See [`TieBreak`] for why it is a choice.
    /// It is part of the definition, fixed once the net is built, sent on
    /// its topology and drawn.
    pub fn tie_break(&mut self, tie_break: TieBreak) -> &mut Self {
        self.tie_break = tie_break;
        self
    }

    /// Sets the clock the built net goes by, and every net inside it: the
    /// real clock unless this says otherwise ([`Clock`](crate::Clock)).
    /// What is handed in is a setting; the net makes its clock from it as
    /// it is built, so two nets built from one setting have two clocks. A
    /// net built to go inside another goes by the outermost net's clock
    /// once it is there, whatever this said.
    ///
    /// # Errors
    ///
    /// [`BuildError::InvalidClockRate`] from [`build`](NetBuilder::build)
    /// for a rate that is not a finite number 0 or more, or a rate given
    /// the real clock; [`BuildError::InvalidClockStart`] for a simulated
    /// clock to start before 1970-01-01T00:00:00Z or after
    /// 9999-12-31T23:59:59.999Z.
    pub fn clock(&mut self, clock: crate::Clock) -> &mut Self {
        self.clock = clock;
        self
    }

    /// Sets how far a run until an instant that is asked of a net inside the
    /// built net may move its clock, where that stands still: to any instant
    /// unless this says otherwise
    /// ([`HorizonForRunsInside`](crate::HorizonForRunsInside)). It can be set
    /// again while the net lives
    /// ([`Net::set_horizon_for_runs_inside`]). Of a net built to go inside
    /// another, the outermost net's counts once it is there, whatever this
    /// said.
    pub fn horizon_for_runs_inside(&mut self, horizon: crate::HorizonForRunsInside) -> &mut Self {
        self.horizon = horizon;
        self
    }

    /// Gives the net its [selector](crate::priority::Selector): the
    /// designer's function that picks which of the transitions offered
    /// launches. A net has one, its own, part of its definition; without one
    /// it takes the first offered by its [tie-break](NetBuilder::tie_break).
    /// A second call replaces the first.
    ///
    /// ```
    /// use petritype::priority::{Offered, Selector};
    /// # use petritype::{Lent, NetBuilder, TakeArc};
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<u32>("Inbox");
    /// let out = b.place::<u32>("Out");
    /// b.seed(inbox, [1]);
    /// b.transition("Apples", (TakeArc::new(inbox).named("inbox"),), (out.named("out").passing_on("inbox"),), |n: Lent<u32>| (n.pass_on(),));
    /// let pears = b.transition("Pears", (TakeArc::new(inbox).named("inbox"),), (out.named("out").passing_on("inbox"),), |n: Lent<u32>| (n.pass_on(),)).id();
    /// b.selector(Selector::function("by_name", (), |offered: &[Offered]| {
    ///     offered.iter().max_by_key(|o| o.name).map(|o| o.transition)
    /// }));
    /// let mut net = b.build()?;
    /// assert_eq!(net.fire(None)?.map(|firing| firing.transition()), Some(pears));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`BuildError::SelectorRefused`] from [`build`](NetBuilder::build)
    /// for a selector that asks for what is not a parameter of the net, or
    /// at another type.
    pub fn selector(&mut self, selector: crate::priority::Selector) -> &mut Self {
        self.selector = Some(selector);
        self
    }

    /// Declares the net **exposed**: anyone outside it may write to any of its
    /// places, ports or not. Chainable.
    ///
    /// Every net is encapsulated by default: from outside it, tokens are written
    /// only at its [ports](NetBuilder::port), and a net that marks none
    /// takes none. This is the override, for a net the program or a
    /// runner is expected to fill anywhere (a map that a game deals its
    /// starting units onto, say). It exposes this net's places alone, not
    /// those of the nets inside it, which stay under their own rule; but an
    /// encapsulated net shields the nets inside it, so the program writes a net
    /// inside this one only when every net around it is declared exposed. It
    /// exposes the places, not the controls: a transition function that
    /// holds the net is still refused its parameters, switches, tie-break,
    /// stepping rules, selector, controls and firing by name. It is part of
    /// the definition, read with [`Net::is_exposed`]: a duplicate or a
    /// restored net keeps it, a saved marking does not carry it, and a
    /// runner shows it on the net's topology as `exposed: true`.
    ///
    /// ```
    /// use petritype::NetBuilder;
    ///
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<String>("Inbox");
    /// let ledger = b.place::<String>("Ledger");
    /// b.port(inbox);
    /// b.exposed();
    /// let mut post = b.build()?;
    ///
    /// assert!(post.is_exposed() && !post.is_encapsulated());
    /// post.put(ledger, "IOU".to_owned());
    /// assert_eq!(post.count(ledger.id()), 1, "an exposed net takes it anywhere");
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    pub fn exposed(&mut self) -> &mut Self {
        self.exposed = true;
        self
    }

    /// Declares that rebuilding this net with the code that built it gives
    /// back an equivalent starting state, so a tool may offer to reset it.
    ///
    /// A [`Net`] cannot be cloned, so a reset can only be a rebuild, and
    /// only the author knows whether a rebuild is a true reset: transition
    /// functions that write files, call out over a network, draw random
    /// numbers or keep global state are not undone by building a new net.
    /// Tools that reset (the Bevy visualiser's Reset button) check
    /// [`Net::is_resettable`] and refuse a net that was not declared. Off
    /// by default.
    pub fn resettable(&mut self) -> &mut Self {
        self.resettable = true;
        self
    }

    /// Asks [`build`](NetBuilder::build) to refuse a net whose token flow
    /// has a cycle.
    ///
    /// The graph walked has both kinds of node, places and transitions, and
    /// two kinds of arc: a **consuming** input arc, from a place to a
    /// transition that takes from it (a [`TakeArc`](crate::TakeArc), or a
    /// [`ResetArc`](crate::ResetArc) [`at_least(1)`](crate::ResetArc::at_least)),
    /// and every output arc, from a transition to a place it writes.
    /// Non-consuming arcs are left out: the read and survey arcs move no
    /// tokens, so a loop
    /// through one cannot feed itself, and a configuration place every
    /// transition reads is not a cycle.
    ///
    /// A reset arc with no least is left out too, although it consumes: it
    /// may take nothing, so the proof below does not count it, as
    /// [`assert_no_source_transitions`](NetBuilder::assert_no_source_transitions)
    /// does not, and a loop closed only by one is not reported. The proof
    /// holds without it: every transition still has an arc that always
    /// takes a token, fed from upstream of it, and fires no more often than
    /// that place is fed, however many tokens a reset arc carries back
    /// meanwhile.
    ///
    /// A [subnet place](NetBuilder::subnet_place) is followed through: a
    /// token put at one of its ports goes on from every port that the
    /// subnet's own token flow, walked by these same rules, leads it to, at
    /// any depth. So a cycle that leaves this net at one port and comes
    /// back at another is found, and so is a way inside the subnet that
    /// comes back to the port it left. The path names a port by its subnet
    /// place and its own name, `Level 3/Lobby`, and the way through as
    /// `(inside subnet place "Level 3")` between the two ports. A cycle
    /// wholly inside a subnet, through none of its ports, is the subnet's
    /// own and is not reported here: the subnet's definition asks for the
    /// check on itself.
    ///
    /// ```
    /// # use petritype::{BuildError, Lent, NetBuilder, TakeArc};
    /// let mut pipe = NetBuilder::new();
    /// let (inbox, out) = (pipe.place::<u32>("In"), pipe.place::<u32>("Out"));
    /// pipe.port(inbox);
    /// pipe.port(out);
    /// pipe.transition("Pass", (TakeArc::new(inbox).named("inbox"),), (out.named("out").passing_on("inbox"),), |n: Lent<u32>| (n.pass_on(),));
    ///
    /// let mut b = NetBuilder::new();
    /// b.assert_acyclic();
    /// let s = b.subnet_place("S", pipe.build()?);
    /// let (s_in, s_out) = (b.port_of::<u32>(s, "In"), b.port_of::<u32>(s, "Out"));
    /// b.transition("Back", (TakeArc::new(s_out).named("s_out"),), (s_in.named("s_in").passing_on("s_out"),), |n: Lent<u32>| (n.pass_on(),));
    /// let error = b.build().expect_err("Back feeds the subnet that feeds it");
    /// assert_eq!(
    ///     error.to_string(),
    ///     "the net's token flow has a cycle: \
    ///      Back -> S/In -> (inside subnet place \"S\") -> S/Out -> Back",
    /// );
    /// # Ok::<(), BuildError>(())
    /// ```
    ///
    /// ```
    /// # use petritype::{BuildError, Lent, NetBuilder, TakeArc};
    /// let mut b = NetBuilder::new();
    /// b.assert_acyclic();
    /// let inbox = b.place::<u32>("Inbox");
    /// b.transition("Loop", (TakeArc::new(inbox).named("inbox"),), (inbox.named("inbox"),), |n: Lent<u32>| (*n + 1,));
    ///
    /// let error = b.build().expect_err("Loop feeds its own input place");
    /// assert_eq!(
    ///     error.to_string(),
    ///     "the net's token flow has a cycle: Loop -> Inbox -> Loop",
    /// );
    /// ```
    ///
    /// Passing proves that tokens only move forward along the arcs the walk
    /// follows, not that the net stops: a transition with no consuming input
    /// fires for ever in a perfectly acyclic net.
    ///
    /// # The pair
    ///
    /// With
    /// [`assert_no_source_transitions`](NetBuilder::assert_no_source_transitions)
    /// this is a static proof that the net stops. The marking is finite,
    /// every firing consumes at least one token, and tokens only move
    /// forward through a directed acyclic graph, so nothing a firing
    /// consumes can come back to it and the net runs out of things to do.
    /// The proof is about the net left to itself: tokens put in from outside
    /// after `build` ([`Net::put`](crate::Net::put),
    /// [`Net::extend`](crate::Net::extend)) are outside it, and a net that
    /// is fed while it runs is bounded while it runs instead.
    ///
    /// # Errors
    ///
    /// [`BuildError::Cycle`] from [`build`](NetBuilder::build), naming the
    /// nodes of one cycle from the node the walk closed on round to itself,
    /// so that the first and the last name are the same one. Transitions are
    /// walked in declaration order and their output places in declaration
    /// order, and the first cycle closed is the one reported; a net with
    /// several is built once more after each is broken.
    pub fn assert_acyclic(&mut self) -> &mut Self {
        self.assert_acyclic = true;
        self
    }

    /// Asks [`build`](NetBuilder::build) to refuse a net with a transition
    /// that consumes nothing.
    ///
    /// Every transition must have at least one input arc that always takes
    /// a token: a [`TakeArc`](crate::TakeArc), or a
    /// [`ResetArc`](crate::ResetArc) [`at_least(1)`](crate::ResetArc::at_least).
    /// A transition without one is a *source*: it takes no token out of any
    /// place, so firing it changes nothing about whether it can fire again,
    /// and it fires for ever. Read arcs do not count, and a transition whose
    /// every input is a read or survey arc is a source like
    /// one with no inputs at all: they leave their places as they found
    /// them.
    ///
    /// ```
    /// # use petritype::{BuildError, NetBuilder};
    /// let mut b = NetBuilder::new();
    /// b.assert_no_source_transitions();
    /// let out = b.place::<u32>("Out");
    /// b.transition("Spawn", (), (out.named("out"),), || (1_u32,));
    ///
    /// let error = b.build().expect_err("Spawn consumes nothing");
    /// assert!(matches!(error, BuildError::SourceTransition { ref transition, .. } if transition == "Spawn"));
    /// ```
    ///
    /// A reset arc with no least does not count either, although it
    /// consumes. The rule asks for an arc that is *guaranteed* to take a
    /// token, and such an arc takes every token there is, which may be none;
    /// it never holds its transition back, so a transition whose only input
    /// is one fires on an empty place, and again, for ever:
    ///
    /// ```
    /// # use petritype::{BuildError, Lent, NetBuilder, ResetArc};
    /// let mut b = NetBuilder::new();
    /// b.assert_no_source_transitions();
    /// let waiting = b.place::<String>("Waiting");
    /// let passed = b.place::<String>("Passed");
    /// b.transition("Wave Through", (ResetArc::new(waiting).named("waiting"),), (passed.named("passed").passing_on("waiting"),), |cars: Vec<Lent<String>>| (cars.into_iter().map(Lent::pass_on).collect::<Vec<_>>(),));
    ///
    /// let error = b.build().expect_err("Wave Through fires on an empty place");
    /// assert!(matches!(error, BuildError::SourceTransition { ref transition, .. } if transition == "Wave Through"));
    /// ```
    ///
    /// Beside a [`TakeArc`](crate::TakeArc) the transition is no source:
    /// the token taken is what each firing pays. The check reads arcs, not
    /// guards: a traffic light's `Go`, taking every car waiting and only
    /// reading the light, is a source to it, although its guard holds it
    /// until someone is waiting (`examples/traffic_light/net.rs`, which
    /// therefore does not ask for this check). A reset arc with a least
    /// would make it no source.
    ///
    /// The transitions checked are this net's own. A
    /// [subnet place](NetBuilder::subnet_place)'s subnet is not looked
    /// into: its transitions are the subnet's, which its own definition asks
    /// the check of, as a cycle wholly inside it is the subnet's own for
    /// [`assert_acyclic`](NetBuilder::assert_acyclic). A transition of this
    /// net that takes from a port of a subnet place consumes, as from any
    /// place.
    ///
    /// Passing proves that every firing shrinks the marking, not that the
    /// net stops: tokens can still go round a cycle for ever, since what one
    /// firing consumes the next one puts back. Only paired with
    /// [`assert_acyclic`](NetBuilder::assert_acyclic) is it a termination
    /// proof, as that method's docs set out. A generator, or a transition fed
    /// from outside the net, is a deliberate source. Leave this check off
    /// for such a net.
    ///
    /// # Errors
    ///
    /// [`BuildError::SourceTransition`] from [`build`](NetBuilder::build),
    /// naming the first such transition in declaration order.
    pub fn assert_no_source_transitions(&mut self) -> &mut Self {
        self.assert_no_source_transitions = true;
        self
    }

    // ----- internals ------------------------------------------------------

    /// The slot a [`TransitionBuilder`] writes its options into.
    ///
    /// The handle holds the builder rather than the slot so that the borrow
    /// is one `&mut NetBuilder`, which is what lets the chain in DESIGN §5
    /// read as it does; this is how it reaches back in.
    /// Adds the input arc `spec` describes to a transition already declared,
    /// after its other input arcs, for the builder's `method`:
    /// [`TransitionBuilder::inhibitor`], whose arc fills no argument of the
    /// transition function, so that `args` is left as it is, and
    /// [`TransitionBuilder::input_arc`], whose tokens a firing takes or reads
    /// as those of an argument.
    pub(crate) fn record_input(&mut self, id: TransitionId, spec: InputSpec, method: &str) {
        let InputSpec::Arc {
            name,
            place,
            kind,
            net,
            filter,
            reaches: reach,
            cancels_reserved,
            at_least,
            at_most,
        } = spec
        else {
            unreachable!("a named arc describes an arc")
        };
        self.index_of_erased(place, net, method);
        let slot = self.transition_slot(id);
        if !kind.inhibits() {
            slot.args.push(ArgSource::Arc(slot.inputs.len()));
        }
        slot.inputs.push((place, kind));
        slot.input_names.push(name);
        slot.filters.push(filter);
        slot.cancels_reserved.push(cancels_reserved);
        slot.at_least.push(at_least);
        slot.at_most.push(at_most);
        let mut reaches = slot.reaches.to_vec();
        reaches.push(reach);
        slot.reaches = reaches.into();
        slot.shared = crate::sharing::shared_arcs(&slot.inputs);
    }

    /// Adds an arc on a quantitative place of the net `net` to a transition
    /// already declared: [`TransitionBuilder::amount_arc`]. It fills no
    /// argument of the transition function.
    pub(crate) fn record_amount(
        &mut self,
        id: TransitionId,
        net: NetId,
        arc: crate::amount_arcs::DeclaredAmount,
    ) {
        self.index_of_erased(arc.place, net, "amount_arc");
        let amounts = &mut self.transition_slot(id).amounts;
        amounts.get_or_insert_default().arcs.push(arc);
    }

    pub(crate) fn transition_slot(&mut self, id: TransitionId) -> &mut TransitionSlot {
        &mut self.transitions[id.0 as usize]
    }

    /// What [`TransitionBuilder::group`] does: puts the transition in the
    /// group, or records why it cannot be.
    pub(crate) fn transition_in_group(&mut self, transition: TransitionId, group: GroupRef) {
        let node = Node::Transition(transition.0);
        let group = self.group_index(group, "group", node);
        self.put_in_group(node, group);
    }

    /// The position of a group handle in this builder, rejecting a handle
    /// from another builder with a panic that names the node being put in
    /// it, as a foreign place handle is rejected.
    fn group_index(&self, group: GroupRef, method: &str, node: Node) -> u32 {
        assert!(
            group.net == self.net,
            "{}",
            foreign_group(method, &self.node_label(node), group, self.net)
        );
        debug_assert!(
            (group.group as usize) < self.groups.len(),
            "{method}: no group #{}",
            group.group
        );
        group.group
    }

    /// Puts a node in a group: the first group it is given, again the same
    /// one, or a second, which is recorded for [`build`](NetBuilder::build)
    /// to refuse while the node stays in the first.
    fn put_in_group(&mut self, node: Node, group: u32) {
        let current = match node {
            Node::Place(id) => &mut self.places[id as usize].meta.group,
            Node::Transition(id) => &mut self.transitions[id as usize].group,
        };
        match *current {
            None => *current = Some(group),
            Some(first) if first == group => {}
            Some(first) => {
                let [first, second] =
                    [first, group].map(|group| self.groups[group as usize].clone());
                let (at, problem) = match node {
                    Node::Place(place) => (
                        At::Place(place, OfPlace::Group),
                        BuildError::PlaceInTwoGroups {
                            place: self.places[place as usize].meta.name.clone(),
                            first,
                            second,
                            also: Box::default(),
                        },
                    ),
                    Node::Transition(transition) => (
                        At::Transition(transition, OfTransition::Group),
                        BuildError::TransitionInTwoGroups {
                            transition: self.transitions[transition as usize].name.clone(),
                            first,
                            second,
                            also: Box::default(),
                        },
                    ),
                };
                self.faults.add(at, problem);
            }
        }
    }

    /// A node as a message names it: `place "Walk Paid"` or
    /// `transition "Fund Walk"`, since a place and a transition may share a
    /// name.
    fn node_label(&self, node: Node) -> String {
        match node {
            Node::Place(_) => format!("place {:?}", self.node_name(node)),
            Node::Transition(_) => format!("transition {:?}", self.node_name(node)),
        }
    }

    /// Appends a place with its vtable filled in for `T`.
    fn insert<T>(&mut self, name: String, clone: Option<CloneFn>) -> PlaceRef<T>
    where
        T: fmt::Debug + Send + Sync + 'static,
    {
        let id = PlaceId(self.places.len() as u32);
        let meta = PlaceMeta {
            // The generic function is instantiated for `T` here, where `T`
            // is known, and kept as an ordinary `fn` pointer afterwards.
            debug: debug_of::<T> as DebugFn,
            clone,
            ..PlaceMeta::new(name, type_name::<T>(), TypeId::of::<T>())
        };
        self.places.push(PlaceSlot::new(meta, None));
        self.seeds.push(Vec::new());
        PlaceRef::new(Family(self.net), id)
    }

    /// The index of a handle in this builder, rejecting a handle from
    /// another net.
    ///
    /// The stamp is the whole check: within one net an index and a type
    /// always agree, because the handle came from the call that created the
    /// place. The type assertion is kept as a debug assertion to catch a bug
    /// in that reasoning rather than a mistake by the author.
    fn index_of<T: 'static>(&self, place: PlaceRef<T>, method: &str) -> usize {
        assert!(
            place.net() == self.net,
            "{}",
            foreign_place(method, place.id(), place.net(), self.net)
        );
        let index = place.id().0 as usize;
        debug_assert!(
            self.places
                .get(index)
                .is_some_and(|slot| slot.meta.type_id == TypeId::of::<T>()),
            "{method}: place #{index} of this net does not hold {}",
            type_name::<T>()
        );
        index
    }

    /// Whether the place at `index` is one of this net's own rather than a
    /// port of one of its subnet places, for an option `method` would set:
    /// what a port is, beyond its tokens, is said by its subnet's
    /// definition, and an option set out here would describe a different
    /// place from the one the subnet keeps. A port is kept as the
    /// [`BuildError::PortOption`] that [`build`](NetBuilder::build)
    /// reports, and the option is not set.
    fn own_place(&mut self, index: usize, method: &'static str) -> bool {
        let Some(window) = self.places[index].meta.window else {
            return true;
        };
        let problem = BuildError::PortOption {
            method,
            place: self.places[index].meta.name.clone(),
            subnet: self.places[window.subnet.0 as usize].meta.name.clone(),
            also: Box::default(),
        };
        self.faults
            .add(At::Place(index as u32, OfPlace::Port), problem);
        false
    }

    /// The index of an erased output place or arc target, rejecting a
    /// handle from another net. The typed check above cannot be used here:
    /// the tuple traits have already forgotten `T`.
    fn index_of_erased(&self, place: PlaceId, net: NetId, method: &str) -> usize {
        assert!(
            net == self.net,
            "{}",
            foreign_place(method, place, net, self.net)
        );
        let index = place.0 as usize;
        debug_assert!(index < self.places.len(), "{method}: no place #{index}");
        index
    }
}

impl Default for NetBuilder {
    fn default() -> Self {
        NetBuilder::new()
    }
}

impl fmt::Debug for NetBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = f.debug_struct("NetBuilder");
        out.field("id", &self.net)
            .field("places", &self.places)
            .field("transitions", &self.transitions)
            .field("seeded", &self.seeds.iter().map(Vec::len).sum::<usize>())
            // Type names only: a parameter value is never printed, having no
            // `Debug` bound to print it with (DESIGN §10).
            .field("params", &self.params)
            .field(
                "routing problems",
                &self.routing.iter().filter(|p| !p.is_empty()).count(),
            )
            .field("label_limit", &self.label_limit)
            .field("assert_acyclic", &self.assert_acyclic)
            .field("tie_break", &self.tie_break)
            .field("selector", &self.selector)
            .field("resettable", &self.resettable)
            .field("exposed", &self.exposed)
            .field("faults", &self.faults)
            .field("stand_ins", &self.stand_ins)
            .field("groups", &self.groups)
            .field(
                "controls",
                &self
                    .controls
                    .iter()
                    .map(|control| control.name())
                    .collect::<Vec<_>>(),
            );
        #[cfg(feature = "serde")]
        out.field("templates", &self.templates);
        out.field(
            "assert_no_source_transitions",
            &self.assert_no_source_transitions,
        )
        .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Resetting is the author's promise, so nothing makes it but the
    /// builder call.
    #[test]
    fn a_net_is_resettable_only_when_declared() {
        let plain = NetBuilder::new().build().expect("an empty net builds");
        assert!(!plain.is_resettable(), "off by default");

        let mut b = NetBuilder::new();
        b.resettable();
        let declared = b.build().expect("an empty net builds");
        assert!(declared.is_resettable());
    }

    #[test]
    #[should_panic(expected = "but this is net")]
    fn seeding_with_a_foreign_handle_panics() {
        let mut other = NetBuilder::new();
        let foreign = other.place::<u32>("Elsewhere");

        let mut b = NetBuilder::new();
        let _ = b.place::<u32>("Here");
        b.seed(foreign, [1_u32]);
    }

    #[test]
    fn every_builder_has_its_own_id_and_passes_it_to_its_net() {
        let a = NetBuilder::new();
        let b = NetBuilder::new();
        assert_ne!(a.id(), b.id());

        let id = a.id();
        assert_eq!(a.build().unwrap().id(), id);
    }
}
