//! Nets as tokens: a token that owns Petri nets of its own (DESIGN §6.6).
//!
//! A vehicle moving between the stations of a city has a life of its own
//! inside (passengers sit down, stand, go to the door), and that life is a
//! net too. Here the vehicle is a token of the *outer* net, and the net it
//! carries is an *inner* net. The outer net moves the token like any other;
//! what is new is that the engine knows the inner net is there:
//!
//! - **Declared.** A token type says which nets it owns by implementing
//!   [`Nested`], and a place declared with
//!   [`NetBuilder::place_nested`](crate::NetBuilder::place_nested) holds such
//!   tokens. [`Net::nested`] reads a token's inner nets back.
//! - **Run.** An unnamed [`Net::fire`] fires one transition, here or in an
//!   inner net, in the order each nested place's [`Stepping`] rule gives: the
//!   inner nets of an inner-first place (the default) before the outer net,
//!   those of a take-turns place in turn with it, those of an outer-first
//!   place once the outer net has nothing to fire, and those of a passive
//!   place never, since only the program steps them.
//!   [`drivers::run`](crate::drivers::run) steps that way, so running a net
//!   to quiescence runs its inner nets too; its concurrent mode lets the
//!   inner nets a rule lets go launch together, beside the outer net.
//! - **Watched.** An inner firing runs its transition function within the
//!   unnamed `fire`. [`Net::fire_choice_with`] calls a function with the
//!   firing and the net as its launch left it, just before the transition
//!   function runs, until stage 6 makes an inner firing one in flight like
//!   any other.
//! - **Reached.** A transition function is lent the token of a
//!   [`TakeArc`](crate::TakeArc) and its inner nets as
//!   [`CarriedNet`](crate::CarriedNet)s, to read and to change at the
//!   places the arc reaches, and the token of a
//!   [`ReadArc`](crate::ReadArc) to look at; a [guard](crate::Guard) is
//!   handed the token of an arc it names; a viewer reads inner markings
//!   with [`Net::nested`]; a caller that is not a transition function uses
//!   [`Net::nested_scope`].
//! - **Observed.** An observer of the outer net with
//!   [`Inside::Yes`](crate::Inside) is told of each inner event as it
//!   happens, with the way down; the outer net's record keeps it wrapped in
//!   [`Event::Nested`] with the place and token it happened in, at a moment
//!   fixed by the rules on [`Event::Nested`]: *lifted*, in this crate's
//!   word. Nothing is left behind for a driver to collect.
//!
//! The coupling goes one way. An inner net never sees the outer one: its
//! guards and transition functions are its own, and the outer net reaches
//! in only through the token it holds. A net carried by a token shares no
//! places with the net around it.
//!
//! A *subnet place*
//! ([`NetBuilder::subnet_place`](crate::NetBuilder::subnet_place)) is the
//! other way to nest: a place that holds one net, a subnet, for its net's
//! whole life. The subnet is just as isolated, except at its *ports*, the
//! places its definition marks with [`NetBuilder::port`](crate::NetBuilder::port),
//! which the net around it uses as its own places. To an unnamed `fire` a
//! subnet is one net at its place's position, under its place's [`Stepping`] rule,
//! and what it logs is lifted as [`Event::Subnet`]. [`Net::subnet`] reads
//! one and [`Net::subnet_scope`] reaches into it.

use std::any::Any;
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use std::sync::Arc;

use crate::deep::Level;
use crate::encapsulated::{self, REACH_INTO};
use crate::error::{NetError, PathStep, StepError};
use crate::event::Event;
use crate::firing::{Choice, End, Firing, Launched, NoSeat, Outcome, Seat};
use crate::ids::{FiringId, NetId, PlaceId, TokenId, TransitionId};
use crate::net::{Net, slot_of};
use crate::observe::{Above, Lifted, ObserverId, Observing, resume};
use crate::outside::Found;
use crate::place::{ErasedToken, Look, PlaceSlot, exclusive, is_read};
use crate::runs_inside::LentNets;
use crate::summary::Summary;
use crate::thread_limit::{Stand, Stands, ThreadLimit};
use crate::transition::UnderWay;

/// A token type that owns Petri nets of its own, each under a name.
///
/// Implement it for a token that carries an inner net (a vehicle with a
/// cabin, a character with a transition function), and declare the place
/// that holds such tokens with
/// [`NetBuilder::place_nested`](crate::NetBuilder::place_nested). The
/// engine then runs the inner nets (an unnamed [`Net::fire`], and the
/// [runs](crate::drivers)), lets the outer net read them ([`Net::nested`])
/// and reports what happens inside them in the outer log
/// ([`Event::Nested`]).
///
/// ```
/// use petritype::{Nested, Net};
///
/// #[derive(Debug)]
/// struct Vehicle {
///     name: String,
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
/// ```
///
/// The two methods must agree: the same nets, under the same names, in the
/// same order. The order is the order the engine steps them in, and the
/// name is what [`Event::Nested::net`](Event::Nested) and
/// [`FiringFailed::path`](crate::FiringFailed::path) call each one, so each
/// of a token's nets has a name of its own: a token whose `nets` gives one
/// name twice is refused wherever it enters a place, at a put, a command, a
/// firing's output, a transition function's write, a load and the initial
/// marking ([`NetError::NetsShareName`](crate::NetError::NetsShareName)),
/// each time asked of what `nets` says then. The drivers find the net a
/// firing failed in, or lands in, by
/// [`FiringFailed::nested_ids`](crate::FiringFailed::nested_ids) and by the
/// id at each level of the way down.
///
/// A net kept behind a lock or other interior mutability is not one of the
/// token's nets: the engine cannot see a change made through it, and a
/// transition function lent such a token could change that net unseen. The
/// engine takes the implementation's word on both rules.
///
/// [`Net`] implements it as one unnamed inner net, `("", net)`, so a place of
/// bare nets is a place of nested tokens with no wrapper type at all.
///
/// # Copies
///
/// A `Net` cannot be cloned (its transition functions are closures), so
/// neither can a token that owns one. With the `serde` feature the trait
/// has a third method, `duplicate`, a fallible copy: the plain fields
/// cloned, each inner net through `Net::duplicate`. It is what
/// [`Net::snapshot`] copies the tokens of a nested place with, and
/// `Net::duplicate` too where no template built a net of theirs or the net
/// itself. The default refuses
/// (`NetError::NotDuplicable`), so a type that never needs either
/// writes nothing; one that does writes three lines:
///
/// ```
/// # #[cfg(feature = "serde")] {
/// # use petritype::{Nested, Net, NetError};
/// # #[derive(Debug)] struct Vehicle { name: String, inner: Net }
/// impl Nested for Vehicle {
/// #   fn nets(&self) -> Vec<(&str, &Net)> { vec![("cabin", &self.inner)] }
/// #   fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> { vec![("cabin", &mut self.inner)] }
///     // nets and nets_mut as above, and:
///     fn duplicate(&self) -> Result<Self, NetError> {
///         Ok(Vehicle { name: self.name.clone(), inner: self.inner.duplicate()? })
///     }
/// }
/// # }
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` does not say which nets it owns, so it cannot be the token of a nested place",
    label = "not `Nested`",
    note = "implement `petritype::Nested` for `{Self}`: `nets` and `nets_mut` list the inner nets \
            a token owns, each under a name",
    note = "a token that owns no net goes in an ordinary `place`"
)]
pub trait Nested: Send + Sync + 'static {
    /// The inner nets this token owns, each with a name, in a fixed order.
    fn nets(&self) -> Vec<(&str, &Net)>;

    /// The same nets, mutably, under the same names and in the same order as
    /// [`nets`](Nested::nets).
    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)>;

    /// A copy of this token, its inner nets copied with [`Net::duplicate`]:
    /// what [`Net::snapshot`] copies a nested place's tokens with, and a
    /// duplicate of the net around where a template is missing.
    ///
    /// # Errors
    ///
    /// By default [`NetError::NotDuplicable`] naming the type: a token type
    /// says how to copy itself or it is not copied. An implementation
    /// passes on whatever its nets' `duplicate` returns.
    #[cfg(feature = "serde")]
    fn duplicate(&self) -> Result<Self, NetError>
    where
        Self: Sized,
    {
        Err(NetError::NotDuplicable {
            type_name: std::any::type_name::<Self>(),
        })
    }
}

/// A net is a token that owns one inner net, itself, with no name: `""`.
impl Nested for Net {
    fn nets(&self) -> Vec<(&str, &Net)> {
        vec![("", self)]
    }

    fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
        vec![("", self)]
    }

    /// [`Net::duplicate`].
    #[cfg(feature = "serde")]
    fn duplicate(&self) -> Result<Self, NetError> {
        Net::duplicate(self)
    }
}

/// Lists the inner nets of an erased token. See [`nets_of`].
pub(crate) type NetsFn = fn(&dyn Any) -> Vec<(&str, &Net)>;

/// Lists the inner nets of an erased token, mutably. See [`nets_mut_of`].
pub(crate) type NetsMutFn = fn(&mut dyn Any) -> Vec<(&str, &mut Net)>;

/// Copies an erased token through its type's [`Nested::duplicate`]. See
/// [`duplicate_of`].
#[cfg(feature = "serde")]
pub(crate) type DuplicateFn = fn(&dyn Any) -> Result<ErasedToken, NetError>;

/// The [`Nested`] half of a place's vtable: `T::nets` and `T::nets_mut`,
/// monomorphised by
/// [`place_nested`](crate::NetBuilder::place_nested) where `T` is known and
/// kept as plain `fn` pointers, as `debug` and `clone` are (DESIGN §4.2).
#[derive(Clone, Copy)]
pub(crate) struct NestedVtable {
    /// `nets_of::<T>`.
    pub(crate) nets: NetsFn,
    /// `nets_mut_of::<T>`.
    pub(crate) nets_mut: NetsMutFn,
    /// `duplicate_of::<T>`: the cloner a nested place has instead of `clone`,
    /// fallible because a type may say nothing of how it is copied.
    #[cfg(feature = "serde")]
    pub(crate) duplicate: DuplicateFn,
}

impl NestedVtable {
    /// The vtable for tokens of type `T`.
    pub(crate) fn of<T: Nested>() -> NestedVtable {
        NestedVtable {
            nets: nets_of::<T> as NetsFn,
            nets_mut: nets_mut_of::<T> as NetsMutFn,
            #[cfg(feature = "serde")]
            duplicate: duplicate_of::<T> as DuplicateFn,
        }
    }
}

impl fmt::Debug for NestedVtable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NestedVtable")
    }
}

/// `nets_of::<T>` lists an erased token's inner nets with `T`'s [`Nested`].
fn nets_of<T: Nested>(value: &dyn Any) -> Vec<(&str, &Net)> {
    value
        .downcast_ref::<T>()
        .expect("token in a place is always of the place's type")
        .nets()
}

/// `nets_mut_of::<T>` is [`nets_of`], mutably.
fn nets_mut_of<T: Nested>(value: &mut dyn Any) -> Vec<(&str, &mut Net)> {
    value
        .downcast_mut::<T>()
        .expect("token in a place is always of the place's type")
        .nets_mut()
}

/// `duplicate_of::<T>` copies an erased token with `T`'s [`Nested::duplicate`],
/// erasing the copy again.
#[cfg(feature = "serde")]
fn duplicate_of<T: Nested>(value: &dyn Any) -> Result<ErasedToken, NetError> {
    value
        .downcast_ref::<T>()
        .expect("token in a place is always of the place's type")
        .duplicate()
        .map(|copy| std::sync::Arc::new(copy) as ErasedToken)
}

/// The inner nets of one token of a nested place, read through the place's
/// vtable: [`Net::nested`] and [`Snapshot::nested`](crate::Snapshot::nested)
/// both ask this.
pub(crate) fn nested_in(
    places: &[impl std::borrow::Borrow<PlaceSlot>],
    place: PlaceId,
    token: TokenId,
) -> Option<Vec<(&str, &Net)>> {
    let slot = crate::net::slot_of(places, place)?;
    let nested = slot.meta.nested?;
    let index = slot.position(token)?;
    Some((nested.nets)(&*slot.tokens[index].1))
}

/// Takes what one token's inner nets have to tell the net around, each with
/// its name and id, and takes back what the net around lent them.
///
/// The one place a token's inner nets are *lifted* from. Every rule on
/// [`Event::Nested`] is a choice of when to call this; the wrapping, by
/// [`wrap_token`], is always the same. A token a firing reads lifts nothing:
/// its nets have not run while it is held, and what they had to tell waits
/// until it is free.
pub(crate) fn lift_from(
    nested: NestedVtable,
    value: &mut ErasedToken,
) -> Vec<(String, NetId, Lifted)> {
    let Some(value) = exclusive(value) else {
        return Vec::new();
    };
    (nested.nets_mut)(value)
        .into_iter()
        .map(|(name, inner)| {
            inner.set_lent(None);
            (name.to_owned(), inner.id(), inner.take_lifted())
        })
        .collect()
}

/// The summary and the readiness a net keeps, `None` where it keeps none.
type KeptParts = [Option<Arc<Summary>>; 2];

/// The [`KeptParts`] of each net of one token.
fn kept_of(nested: NestedVtable, value: &dyn Any) -> Vec<KeptParts> {
    (nested.nets)(value)
        .into_iter()
        .map(|(_, inner)| inner.kept_parts())
        .collect()
}

/// Whether each net kept `before` the summary it keeps `after`, and whether
/// the readiness: then nothing a net around sums up of them changed in
/// between. One forgotten since, or that was never worked out, may have
/// changed.
fn same_kept(before: &[KeptParts], after: &[KeptParts]) -> (bool, bool) {
    let same = |part: usize| {
        before.len() == after.len()
            && before.iter().zip(after).all(|(before, after)| {
                matches!((&before[part], &after[part]),
                    (Some(before), Some(after)) if Arc::ptr_eq(before, after))
            })
    };
    (same(0), same(1))
}

/// An event of one of a token's nets, wrapped as the net around tells it:
/// under the place and the id the token has there.
pub(crate) fn wrap_token(
    place: PlaceId,
    token: TokenId,
    name: &str,
    nested_id: NetId,
) -> impl Fn(Event) -> Event + '_ {
    move |event| Event::Nested {
        place,
        token,
        net: name.to_owned(),
        nested_id,
        event: Box::new(event),
    }
}

/// A subnet lent for its observers alone ([`Net::subnet_observers`]). Hidden: its
/// name is not settled.
#[doc(hidden)]
#[derive(Debug)]
pub struct SubnetObservers<'n> {
    net: &'n mut Net,
}

impl SubnetObservers<'_> {
    /// [`Net::observe`] of the subnet.
    pub fn observe<F>(&mut self, observer: F) -> ObserverId
    where
        F: FnMut(&Event, &[PathStep], &Net) + Send + 'static,
    {
        self.net.observe(observer)
    }

    /// [`Net::observe_with`] of the subnet.
    pub fn observe_with<F>(&mut self, observer: F, how: impl Into<Observing>) -> ObserverId
    where
        F: FnMut(&Event, &[PathStep], &Net) + Send + 'static,
    {
        self.net.observe_with(observer, how)
    }

    /// [`Net::unobserve`] of the subnet.
    pub fn unobserve(&mut self, id: ObserverId) -> bool {
        self.net.unobserve(id)
    }

    /// [`Net::subnet_observers`] of the subnet: those of a subnet inside it.
    pub fn subnet(&mut self, place: PlaceId) -> Result<SubnetObservers<'_>, NetError> {
        self.net.subnet_observers(place)
    }
}

/// Empties the logs of one token's inner nets and throws the events away.
///
/// For the seeds of a nested place: seeding is setup, not change (DESIGN
/// §4.1), and an inner net set up before it was seeded starts where its
/// owner starts, with nothing to report.
pub(crate) fn forget_inner_events(nested: NestedVtable, value: &mut ErasedToken) {
    // A seed or a token loaded is new, so no firing reads it yet.
    let Some(value) = exclusive(value) else {
        return;
    };
    for (_, inner) in (nested.nets_mut)(value) {
        inner.forget_events();
    }
}

/// What one deep step fired, and where.
///
/// [`Here`](DeepStep::Here) is a transition of the net that was stepped;
/// [`Inside`](DeepStep::Inside) is a firing inside one of its tokens, with
/// the place and token it happened in and, recursively, what fired in there,
/// and [`Subnet`](DeepStep::Subnet) one inside the subnet of a subnet place.
/// The outer net's log says the same thing as an [`Event::Nested`] or an
/// [`Event::Subnet`], with the same place, token, name and id.
///
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum DeepStep {
    /// A transition of this net fired.
    Here {
        /// The transition that fired.
        transition: TransitionId,
    },
    /// Something fired inside an inner net of one of this net's tokens.
    Inside {
        /// The nested place the token is in.
        place: PlaceId,
        /// The token, by the id it has in that place.
        token: TokenId,
        /// The inner net's name, as [`Nested::nets`] gave it.
        net: String,
        /// The inner net's own [`NetId`]: the id that stays the same when
        /// the token moves and its [`TokenId`] does not.
        nested_id: NetId,
        /// What fired in there.
        step: Box<DeepStep>,
    },
    /// Something fired inside the subnet of one of this net's subnet
    /// places ([`NetBuilder::subnet_place`](crate::NetBuilder::subnet_place)).
    Subnet {
        /// The subnet place.
        place: PlaceId,
        /// The subnet's own [`NetId`].
        nested_id: NetId,
        /// What fired in there.
        step: Box<DeepStep>,
    },
}

/// How the nets in a place take their turns beside the net around them: one
/// rule per place that holds nets, set when the net is built and changed
/// with [`Net::set_stepping`].
///
/// An unnamed [`fire`](Net::fire) of a net fires at most one transition, in
/// that net or anywhere below it: a *deep step*. It tries three bands in
/// this order and stops at the first firing, or failure, it comes to:
///
/// 1. every net in a place whose rule is
///    [`InnerFirst`](Stepping::InnerFirst), in walk order: a deep step of
///    that net;
/// 2. the *ring*: the net itself and every net in a place whose rule is
///    [`TakeTurns`](Stepping::TakeTurns), in walk order, starting after the
///    member that fired last and going round once. The net's own turn is one
///    firing chosen by its own [selector](crate::NetBuilder::selector); any other
///    member's turn is a deep step of that net;
/// 3. every net in a place whose rule is
///    [`OuterFirst`](Stepping::OuterFirst), in walk order: a deep step of
///    that net.
///
/// A [`Passive`](Stepping::Passive) place is in no band. *Walk order* is
/// places in declaration order, a place's tokens oldest first, a token's
/// nets in [`Nested::nets`] order; a
/// [subnet place](crate::NetBuilder::subnet_place) counts as one net at its
/// place's position. A member's turn is a deep step of its
/// own, so every level follows the rules of its own places, all the way
/// down, and one deep step still fires at most one transition in the whole
/// tree, whatever the rules. The [`Firing`](crate::Firing) it hands back
/// says where by its [`path`](crate::Firing::path).
///
/// The ring's *cursor* is the member that fired last: the net's own
/// [`NetId`], or a take-turns net's nested id. A turn in the ring moves it,
/// a failed firing as well as one that landed; a firing in the other two
/// bands leaves it where it is. Each net keeps its own, in memory only, so
/// the round starts at the net itself in a fresh net, one restored from JSON
/// or duplicated (`Net::duplicate`, with the `serde` feature), and when the member it
/// names has gone, its token consumed or moved to a place with another rule.
///
/// The rule is part of the net's definition: set with
/// [`NetBuilder::stepping`](crate::NetBuilder::stepping), changed with
/// [`Net::set_stepping`], read with [`Net::stepping`] and
/// [`PlaceInfo::stepping`](crate::PlaceInfo::stepping). A save keeps it, a load
/// sets it and a duplicate copies it. [`Net::is_quiescent_deep`] depends only on
/// which places are passive. The sequential driver
/// ([`drivers`](crate::drivers)) and the protocol runner step in the same
/// order. In a round of the concurrent driver the nets of a band launch
/// together, at any depth, a net's own turn being a whole maximal step, and
/// a later band launches only where the earlier ones have launched nothing
/// in that round ([`drivers`](crate::drivers#nets-inside-the-net)). In none
/// does a rule make a net wait for a function that is running.
/// With the `serde` feature the rule is written as the protocol names it: `"inner_first"`, `"take_turns"`, `"outer_first"` or
/// `"passive"`.
///
/// ```
/// use petritype::{Launch, Lent, NetBuilder, PathStep, Stepping, TakeArc};
///
/// // An inner net with one thing to do.
/// let mut inner = NetBuilder::new();
/// let todo = inner.place::<u32>("Todo");
/// let done = inner.place::<u32>("Done");
/// inner.seed(todo, [1]);
/// inner.transition("Work", (TakeArc::new(todo).named("todo"),), (done.named("done").passing_on("todo"),), |n: Lent<u32>| (n.pass_on(),));
/// let inner = inner.build()?;
///
/// // An outer net that can always fire: `Spin` puts back what it takes.
/// let mut b = NetBuilder::new();
/// let wheel = b.place::<u32>("Wheel");
/// let desk = b.place_nested::<petritype::Net>("Desk");
/// b.seed(wheel, [0]);
/// b.seed(desk, [inner]);
/// b.transition("Spin", (TakeArc::new(wheel).named("wheel"),), (wheel.named("wheel"),), |n: Lent<u32>| (*n + 1,));
/// b.stepping(desk, Stepping::TakeTurns);
/// let mut net = b.build()?;
///
/// // Each turn fired and waited for, so that `Spin` has put its token back.
/// let turn = net.fire_with(None, Launch::WAIT)?.expect("Spin can fire");
/// assert!(turn.path().is_empty(), "the outer net's turn");
/// let turn = net.fire_with(None, Launch::WAIT)?.expect("Work can fire");
/// assert!(matches!(turn.path(), [PathStep::Token { .. }]), "the inner net's");
/// let turn = net.fire_with(None, Launch::WAIT)?.expect("Spin can fire");
/// assert!(turn.path().is_empty(), "and round again");
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize),
    serde(rename_all = "snake_case")
)]
#[non_exhaustive]
pub enum Stepping {
    /// The nets in this place fire until they have nothing to launch before
    /// the net around them fires: every deep step goes to them first. The default. A net here
    /// that always has something to launch keeps the net around it from
    /// firing at all; a place for such a net takes turns, or is passive and
    /// stepped by the program.
    #[default]
    InnerFirst,
    /// The net around them and each net in this place fire in turn, one
    /// firing each, round the ring, so no live member waits longer than one
    /// round however busy the others are.
    TakeTurns,
    /// The nets in this place fire only when the net around them and its
    /// turn-takers have nothing to fire. An outer net that can always fire
    /// starves them, so a net meant to run this way gives its transitions
    /// guards that wait on what is inside the token their arc hands them, as
    /// the `transit` example's city waits on where each vehicle's doors are.
    OuterFirst,
    /// A deep step and a run never enter this place, and its nets do not
    /// count against [`Net::is_quiescent_deep`]: only the program fires
    /// them, through [`Net::nested_scope`]. What they do is reported in the
    /// outer log as for any reach inside.
    Passive,
}

/// What one deep step comes to: this net's own choice, with the priority
/// its firing keeps and the seat of its transition function when the step
/// seated it, none for a transition that waits for its launch, or a firing
/// inside.
enum Staged {
    Chosen(Choice, Option<Seat>),
    Inside(DeepStep),
}

/// What a deep step carries down the levels: the way down to the net whose
/// turn it is, a level added as a member's turn goes in and taken off as it
/// comes out; the thread limit every launch of it is judged against;
/// whether the choice of the net stepped is seated here; a run's spent
/// limit on launches, its fuse, which blows at the choice of a firing that
/// would launch; and, once the step has launched a firing down there, that
/// firing, which the step runs and lands back at the top.
struct Watch {
    path: Vec<PathStep>,
    nested_ids: Vec<NetId>,
    /// The nets the nets on the way down hold still, at any depth.
    above: Vec<NetId>,
    thread_limit: ThreadLimit,
    seat_own: bool,
    /// Whether the call waits for the firing of the net stepped, as one
    /// inside is always run within the call.
    wait: bool,
    launched: Option<LaunchedInside>,
    /// A firing the step reserved down there, its handle with the way down
    /// to its net: nothing runs it at the top.
    reserved: Option<Firing>,
    /// What the net stepped calls when a transition function returns, for a
    /// firing it launches inside.
    wake: Option<crate::firing::Wake>,
    /// Whether the run's fuse is spent: a choice of a firing that would
    /// launch, rather than be reserved, blows it, and the step ends there.
    fuse: bool,
    /// The choice that blew the fuse, if one did.
    blown: Option<Blown>,
    /// Whether the net that chose last, the one that launches, has holds to
    /// look at as the fire ends ([`Net::update_holds`]).
    looks_at_holds: bool,
}

/// The choice that blew a run's spent fuse ([`Net::fire_choice`]): the
/// transition about to launch, its name, and the way down to its net from
/// the net stepped, empty for that net.
#[derive(Debug, Clone)]
pub(crate) struct Blown {
    pub(crate) transition: TransitionId,
    pub(crate) name: String,
    pub(crate) path: Vec<PathStep>,
}

/// What an unnamed `fire` calls once a firing inside has launched, before
/// its transition function runs ([`Net::fire_choice_with`]).
pub(crate) type AtInnerLaunch<'a> = &'a mut dyn FnMut(&Firing, &Net);

/// An inner firing a watched deep step launched, its transition function
/// not yet run: the firing, and the way down to its net.
struct LaunchedInside {
    firing: Launched,
    path: Vec<PathStep>,
    nested_ids: Vec<NetId>,
}

/// The end of a firing of a net inside, `outcome` its outcome as the net
/// asked tells it, with the firing's instants as its own net kept them,
/// `kept`.
fn ended_as(kept: &End, outcome: Outcome) -> Arc<End> {
    let end = kept.unended();
    for (to, from) in [
        (&end.reserved_at, &kept.reserved_at),
        (&end.launched_at, &kept.launched_at),
        (&end.due_at, &kept.due_at),
        (&end.deadline_at, &kept.deadline_at),
    ] {
        if let Some(at) = from.get() {
            let _ = to.set(*at);
        }
    }
    end.ended(outcome);
    Arc::new(end)
}

impl LaunchedInside {
    /// The firing as the net it was launched in keeps it, with its way down
    /// from `asked`, the net the step was asked of.
    fn handle(&self, asked: NetId) -> Firing {
        Firing {
            net: self.nested_ids.last().copied().unwrap_or(asked),
            id: self.firing.id(),
            transition: self.firing.transition(),
            path: self.path.clone(),
            nested_ids: self.nested_ids.clone(),
            end: self.firing.end(),
        }
    }
}

impl Watch {
    /// A watch at the top of a deep step judged against `thread_limit`,
    /// which seats the choice of the net stepped when `seat_own` says so,
    /// and waits for it when `wait` does.
    fn new(net: &Net, thread_limit: ThreadLimit, seat_own: bool, wait: bool) -> Watch {
        Watch {
            path: Vec::new(),
            nested_ids: Vec::new(),
            above: net.held_from_around(),
            thread_limit,
            seat_own,
            wait,
            launched: None,
            reserved: None,
            wake: net.wake_in_force(),
            fuse: false,
            blown: None,
            looks_at_holds: false,
        }
    }

    /// Whether the step has launched or reserved a firing down there.
    fn has_fired(&self) -> bool {
        self.launched.is_some() || self.reserved.is_some()
    }

    /// Launches `chosen` of `net`, the net this watch is down at, its
    /// transition function on `seat`, and keeps the firing for the step to
    /// run and land at the top.
    fn launch(&mut self, net: &mut Net, chosen: Choice, seat: Seat) {
        let transition = chosen.transition;
        debug_assert!(
            !self.path.is_empty(),
            "only an inner firing is launched so, and it is at least one level down"
        );
        debug_assert!(self.launched.is_none(), "a deep step launches one firing");
        // An observer that panics at the launch does so once the firing is
        // kept here, for the step to run and land it first.
        let (firing, told) =
            net.keeping_panics(|net| net.launch_seated(transition, seat, chosen.priority));
        firing.wake_if_none(self.wake.as_ref());
        self.launched = Some(LaunchedInside {
            firing,
            path: self.path.clone(),
            nested_ids: self.nested_ids.clone(),
        });
        resume(told);
    }

    /// Reserves `chosen` of `net`, the net this watch is down at, a
    /// transition that waits for its launch, and keeps its handle, with the
    /// way down, for the step to hand back at the top.
    fn reserve(&mut self, net: &mut Net, chosen: Choice) {
        debug_assert!(
            self.launched.is_none() && self.reserved.is_none(),
            "a deep step begins one firing"
        );
        let transition = chosen.transition;
        let (mut firing, told) =
            net.keeping_panics(|net| net.reserve_now(transition, chosen.priority));
        firing.path = self.path.clone();
        firing.nested_ids = self.nested_ids.clone();
        self.reserved = Some(firing);
        resume(told);
    }

    /// The turn of the net one level down, through `step` to the net
    /// `nested_id`, the nets `held` holds still added to those held from
    /// above: `turn` with that level on the way down for as long as it
    /// runs.
    fn down<R>(
        &mut self,
        step: PathStep,
        nested_id: NetId,
        held: &[(TransitionId, NetId)],
        turn: impl FnOnce(&mut Self) -> R,
    ) -> R {
        self.path.push(step);
        self.nested_ids.push(nested_id);
        let above = self.above.len();
        self.above.extend(held.iter().map(|&(_, held)| held));
        let result = turn(self);
        self.path.pop();
        self.nested_ids.pop();
        self.above.truncate(above);
        result
    }
}

/// Whether a transition function of `transition` of `net` can start within
/// `thread_limit`: an inline or an async one always, one on a thread when
/// its share fits.
fn fits(net: &Net, transition: TransitionId, thread_limit: &ThreadLimit) -> bool {
    let slot = &net.transitions[transition.0 as usize];
    !slot.needs_thread() || slot.waits_for_launch || thread_limit.fits(slot.share())
}

/// One of the two parts of a net's round on either side of its own turn
/// ([`Stepping`]): what the deep steps and the drivers take in turn around
/// the net's own choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    /// The turns before the net's own: its inner-first places, then the
    /// ring's members after the cursor.
    Ahead,
    /// The turns after it: the rest of the ring, then the outer-first
    /// places.
    Behind,
}

/// One net in a place of a net, as a deep step of that net comes to it: a
/// *member* of its round.
///
/// Where it is, by position, holds for the deep step it was found in:
/// nothing out here moves until something fires, and the step ends there.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Member {
    /// Its place's index.
    pub(crate) place: usize,
    /// Where in the place it is.
    pub(crate) at: At,
    /// Its own id, the nested id: what the ring's cursor records.
    pub(crate) id: NetId,
    /// Its place's rule.
    pub(crate) stepping: Stepping,
}

impl Member {
    /// Where it stands in walk order: its place, where its token stands
    /// there, and which of the token's nets it is.
    fn stands(&self) -> (usize, usize, usize) {
        match self.at {
            At::Token { position, net, .. } => (self.place, position, net),
            At::Subnet => (self.place, 0, 0),
        }
    }
}

/// The member of a net's ring that took the last turn in it ([`Stepping`]):
/// the net itself, or a net in a take-turns place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RingCursor {
    /// Its own id, which names it wherever it stands now.
    pub(crate) id: NetId,
    /// Its place's index and its token, as it took its turn: where it is
    /// looked for first. `None` for the net itself and for a subnet.
    pub(crate) at: Option<(usize, TokenId)>,
}

impl RingCursor {
    pub(crate) fn of(member: &Member) -> RingCursor {
        let at = match member.at {
            At::Token { token, .. } => Some((member.place, token)),
            At::Subnet => None,
        };
        RingCursor { id: member.id, at }
    }
}

/// Where a [`Member`] is in its place.
#[derive(Debug, Clone, Copy)]
pub(crate) enum At {
    /// One of the nets of a token.
    Token {
        /// Where the token stands in the place, oldest first.
        position: usize,
        /// The token's id, which a concurrent pass finds it by once the
        /// place around it has moved.
        token: TokenId,
        /// Which of the token's nets it is, in [`Nested::nets`] order.
        net: usize,
    },
    /// The place's subnet.
    Subnet,
}

impl Net {
    /// The inner nets of one token of a nested place, each with its name, in
    /// the order [`Nested::nets`] lists them.
    ///
    /// `None` if the place is not nested
    /// ([`place_nested`](crate::NetBuilder::place_nested)), or does not
    /// exist, or holds no such token. The front one is what a
    /// [`TakeArc`](crate::TakeArc) would be lent, and
    /// [`first_match`](Net::first_match) names the one it would with a
    /// filter. A [guard](crate::Guard) reads inside the token of the arc
    /// it names:
    ///
    /// ```
    /// use petritype::{Guard, Lent, NetBuilder, TakeArc};
    ///
    /// // An inner net with one token in it.
    /// let mut inner = NetBuilder::new();
    /// let cargo = inner.place::<u32>("Cargo");
    /// inner.seed(cargo, [7]);
    /// let inner = inner.build()?;
    ///
    /// let mut b = NetBuilder::new();
    /// let yard = b.place_nested::<petritype::Net>("Yard");
    /// let gone = b.place_nested::<petritype::Net>("Gone");
    /// b.seed(yard, [inner]);
    /// b.transition("Ship", (TakeArc::new(yard).named("yard"),), (gone.named("gone").passing_on("yard"),), |net: Lent<petritype::Net>| (net.pass_on(),))
    ///     .guard(Guard::function("loaded", ("yard",), move |inner: &petritype::Net| {
    ///         inner.count(cargo.id()) > 0
    ///     }));
    /// let net = b.build()?;
    ///
    /// let (token, _) = net.tokens(yard.id()).next().unwrap();
    /// let nets = net.nested(yard.id(), token).expect("a nested place");
    /// assert_eq!(nets.len(), 1);
    /// assert_eq!(nets[0].0, "", "a bare net is its own unnamed inner net");
    /// assert_eq!(nets[0].1.count(cargo.id()), 1);
    /// assert!(!net.enabled().is_empty(), "the guard read the cargo");
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    pub fn nested(&self, place: PlaceId, token: TokenId) -> Option<Vec<(&str, &Net)>> {
        nested_in(&self.places, place, token)
    }

    /// Each token of this net's own nested places that came, left or was
    /// open to change since the last call, with its place, in no order: any
    /// other token carries the nets it carried then, and so does each net
    /// inside them, at any depth. `None` where that is not known, as at the
    /// first call, which has the net keep it from then on: then each token
    /// is to be looked at. A token a firing took is one that left, and one it
    /// put back, one that came. The nets of subnets answer for themselves.
    ///
    /// It has one asker, whose last call the next is counted from.
    ///
    /// Hidden: for the runner crate, which keeps something of each net
    /// inside the one it serves.
    #[doc(hidden)]
    pub fn carriers_reached(&self) -> Option<Vec<(PlaceId, TokenId)>> {
        let mut each = Some(Vec::new());
        for (index, slot) in self.places.iter().enumerate() {
            if slot.meta.nested.is_none() || slot.meta.window.is_some() {
                continue;
            }
            // Asked of every place, so that the next call counts from now.
            each = slot.tokens.reached().zip(each).map(|(reached, mut each)| {
                let place = PlaceId(index as u32);
                each.extend(reached.into_iter().map(|token| (place, token)));
                each
            });
        }
        each
    }

    /// Calls `f` with the inner nets of one token of a nested place, mutably,
    /// and lifts whatever they logged into this net's record when it returns.
    ///
    /// The reach for a caller that is not a transition function (a driver
    /// that injects into an inner net, a test that sets one up, an
    /// inspector applying an edit), with the same reporting a transition
    /// function gets: each event `f` caused inside comes out here as an
    /// [`Event::Nested`], under this place and token, and an `f` that
    /// changes nothing emits nothing. Deeper levels are reached by calling
    /// `nested_scope` on an inner net inside `f`; each level lifts into the
    /// one above it as its call returns. The lend notices nothing of this
    /// net's firings: one out of time is in flight, its tokens taken and
    /// its reads held, until a call of this net that launches, lands, waits
    /// or cancels; what `f` calls on an inner net notices that net's own,
    /// and those of the nets inside it, as that call does, but nothing of
    /// the nets around it, which the scope holds: a result that has come
    /// back there holds its thread until the scope ends and a call around
    /// lands it. A run given an instant moves the clock of the tree, where that
    /// stands still, no further than what is due there allows
    /// ([`Limits::until`](crate::drivers::Limits::until)). A net this net holds still is lent all the same, and
    /// refuses a `fire` or a `step` inside `f` ([`NetError::NetHeld`]). A
    /// launch `f` makes on a net it lends, a try due included, is judged by
    /// the tree's thread limit ([`threads`](Net::threads)) against every call
    /// on a thread in the tree ([`threads_in_use`](Net::threads_in_use)),
    /// those of the nets around it and of the token's other nets included,
    /// a launch `f` made on one of those a moment before among them, and
    /// its function's return calls the tree's
    /// [`wake_on_return`](Net::wake_on_return) where the net has none.
    ///
    /// # Errors
    ///
    /// With `f` not called: [`NetError::NoSuchPlace`] for a place this net does
    /// not have, [`NetError::NotNested`] for one that holds no nets,
    /// [`NetError::NoSuchToken`] for a token it does not hold, a token a
    /// firing in flight took included, and [`NetError::BeingRead`] for a
    /// token a firing in flight reads: its nets are held still, read and
    /// never written, until every reader has landed.
    ///
    /// Each net it lends is under its own rule: unless it is declared exposed
    /// it is [encapsulated](Net::is_encapsulated), and `f`, being outside it, writes
    /// tokens only at its ports. Called on an encapsulated net, or on one lent
    /// from inside an encapsulated net, it lends them *shielded*: they take no
    /// token and no import from `f` at all, ports included, since from
    /// outside an encapsulated net nothing inside it is written
    /// ([`EncapsulatedRefusal::Around`](crate::EncapsulatedRefusal::Around)); called
    /// on a window, the subnet behind it shields them when it is encapsulated.
    /// Whatever `f` does, panics included, the shield is gone when the call
    /// ends.
    ///
    /// # Panics
    ///
    /// If `f` puts another net in the place of one it was handed: a net
    /// leaves its tree only with its token, taken out
    /// ([`take`](Net::take)).
    ///
    /// A key that cannot be worked out again as the token is indexed, its
    /// function panicking or giving a number that is not finite, leaves the
    /// change standing and the token resting without keys, out of the
    /// index, and the scope panics with the [`KeyRefused`](crate::KeyRefused)
    /// as its payload once the events are in this net's record
    /// (`rules/nets-and-tokens.md` 12). One that a call in `f` panicked with,
    /// from a token deeper in, goes on instead, its way down from this net,
    /// with this token's beside it.
    ///
    /// A panic of `f` goes on to the caller after the scope has done what
    /// it does when `f` returns: the token is indexed again and its nets'
    /// events are lifted, so what `f` did before it panicked is in the key
    /// index and in this net's record; a key's failure beside it is logged.
    /// An `f` that panicked after putting another net in place panics with
    /// the message above instead.
    ///
    /// ```
    /// use petritype::{Event, NetBuilder};
    ///
    /// let mut inner = NetBuilder::new();
    /// let cargo = inner.place::<u32>("Cargo");
    /// inner.port(cargo);
    /// let inner = inner.build()?;
    ///
    /// let mut b = NetBuilder::new();
    /// let yard = b.place_nested::<petritype::Net>("Yard");
    /// b.seed(yard, [inner]);
    /// b.exposed(); // an encapsulated yard would shield the nets inside it
    /// let mut net = b.build()?;
    /// net.record_events(true);
    /// let (token, _) = net.tokens(yard.id()).next().unwrap();
    ///
    /// let added = net.nested_scope(yard.id(), token, |nets| nets[0].1.put(cargo, 7))?;
    /// let events: Vec<Event> = net.drain_events().collect();
    /// assert!(matches!(
    ///     &events[..],
    ///     [Event::Nested { place, event, .. }]
    ///         if *place == yard.id() && **event == Event::Added { place: cargo.id(), token: added, firing: None }
    /// ));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn nested_scope<R>(
        &mut self,
        place: PlaceId,
        token: TokenId,
        f: impl FnOnce(&mut [(&str, &mut Net)]) -> R,
    ) -> Result<R, NetError> {
        let Some(slot) = self.places.get(place.0 as usize) else {
            return Err(NetError::NoSuchPlace { place });
        };
        let window = slot.meta.window;
        if slot.meta.nested.is_none() {
            return Err(NetError::NotNested {
                place,
                name: slot.meta.name.clone(),
            });
        }
        self.let_go_loaned();
        let no_such_token = |net: &Net| NetError::NoSuchToken {
            place,
            name: net.place_name(place),
            token,
            also: Box::default(),
        };
        let Some(slot) = slot_of(&self.places, place) else {
            return Err(no_such_token(self));
        };
        let Some(index) = slot.position(token) else {
            return Err(no_such_token(self));
        };
        if is_read(&slot.tokens[index].1) {
            return Err(self.being_read(place, token, REACH_INTO));
        }
        let lent_nets = LentNets::OfToken {
            place: window.map_or(place, |window| window.port),
            arrival: slot.tokens.arrival_at(index),
            through: window.map(|window| window.subnet),
        };
        // What the closure does to the nets is told to the observers of
        // this net, and through a window to those of the subnet that holds
        // the token, as it happens.
        let mut lent = self.lend_token(place, token, window);
        // An encapsulated net shields the nets it lends, for the closure's
        // time (DESIGN §6.9).
        let mut lending = self.lending(window);
        let around = self.stands_through(window);
        let open = self.in_one_call();
        let held = {
            let (holder, at) = self.holder_mut(place);
            let holder_id = holder.id;
            let slot = &mut holder.places[at.0 as usize];
            let nested = slot.meta.nested.expect("a nested place, as just found");
            let index = slot.position(token).expect("its token, as just found");
            let arrival = slot.tokens.arrival_at(index);
            let rested = [Look::Summary, Look::Readiness]
                .map(|look| (look, slot.tokens.at_rest(look, arrival)));
            let reached = slot.tokens.is_reached(token);
            let first_due = slot.tokens.first_due_kept(arrival);
            let place_name = Arc::clone(&slot.meta.shared_name);
            let value = slot.tokens.value_mut(index);
            for (which, (name, inner)) in (nested.nets)(&**value).into_iter().enumerate() {
                let stand = Stand::token((at, &place_name), (token, arrival), (which, name));
                inner.clock.stands_in(&around, stand);
            }
            let found = lending.lend_all(nested, value);
            let value = exclusive(value).expect("a token no firing reads, as just found");
            let handed: Vec<(String, NetId)> = (nested.nets)(&*value)
                .into_iter()
                .map(|(name, inner)| (name.to_owned(), inner.id()))
                .collect();
            let kept_before = kept_of(nested, &*value);
            (
                (holder_id, at, handed),
                (nested, index, arrival, rested, reached, first_due),
                (found, kept_before),
            )
        };
        let ((holder_id, at, handed), of_token, (found, kept_before)) = held;
        let (nested, index, arrival, rested, reached, first_due) = of_token;
        let closure = |value: &mut ErasedToken| {
            let value = exclusive(value).expect("a token no firing reads, as just found");
            catch_unwind(AssertUnwindSafe(|| {
                let mut nets = (nested.nets_mut)(value);
                for (_, inner) in &mut nets {
                    let id = inner.id();
                    inner.set_lent(
                        lent.iter_mut()
                            .find(|(at, _)| *at == id)
                            .and_then(|(_, above)| above.take()),
                    );
                    inner.join_one_call(open);
                }
                f(&mut nets)
            }))
        };
        let result = match lending.opening() {
            None => {
                let (holder, at) = self.holder_mut(place);
                closure(holder.places[at.0 as usize].tokens.value_open(index))
            }
            // Until the closure is done, the token's value is the closure's,
            // and the net the scope is opened on is without it.
            Some(opening) => {
                let (holder, at) = self.holder_mut(place);
                let slot = &mut holder.places[at.0 as usize];
                let mut value = slot.tokens.take_open(index);
                let result = opening.while_open(self, lent_nets, || closure(&mut value));
                let (holder, at) = self.holder_mut(place);
                *holder.places[at.0 as usize].tokens.value_open(index) = value;
                result
            }
        };
        let (lifted, summed, swapped) = {
            let (holder, at) = self.holder_mut(place);
            let slot = &mut holder.places[at.0 as usize];
            if open && let Some(value) = exclusive(slot.tokens.value_mut(index)) {
                for (_, inner) in (nested.nets_mut)(value) {
                    inner.join_one_call(false);
                }
            }
            encapsulated::Lending::restore_all(nested, slot.tokens.value_mut(index), found);
            let kept: Vec<NetId> = (nested.nets)(&*slot.tokens[index].1)
                .into_iter()
                .map(|(_, inner)| inner.id())
                .collect();
            let swapped = handed
                .iter()
                .zip(&kept)
                .find(|((_, was), now)| was != *now)
                .map(|((name, _), _)| name.as_str());
            let swapped = (swapped.is_some() || kept.len() != handed.len())
                .then(|| swapped.unwrap_or_default().to_owned());
            // What `f` did before a panic is done all the same, so its nets'
            // events are lifted and the token's keys worked out again on
            // that path too, and the panic goes on after them. The events
            // are told even when a key fails, so that no inner net holds
            // anything once this returns.
            let lifted = match swapped {
                Some(_) => Vec::new(),
                None => lift_from(nested, slot.tokens.value_mut(index)),
            };
            let (summed, ready) = same_kept(&kept_before, &kept_of(nested, &*slot.tokens[index].1));
            // Reaching the token woke it: with nothing changed, its nets
            // have as little to tell as before.
            for (look, rested) in rested {
                let same = match look {
                    Look::Summary => summed,
                    Look::Readiness => ready,
                };
                if rested && same {
                    slot.tokens.rests(look, arrival);
                }
            }
            if !reached && summed {
                slot.tokens.left_as_it_was(token);
            }
            if summed && let Some(first_due) = first_due {
                slot.tokens.keep_first_due(arrival, first_due);
            }
            (lifted, summed, swapped)
        };
        drop(lending);
        // What the closure had a net take on that is no change of it to
        // tell, a function abandoned in a net it replaced
        // ([`continue_abandoned`](Net::continue_abandoned)), is told by its
        // summary, which is then not the one it kept.
        if !summed {
            self.forget_summaries_through(window);
        }
        if let Some(name) = swapped {
            panic!(
                "nested_scope: the closure put another net in the place of the net {name:?} of \
                 token {token:?} in {place:?}, which leaves its tree only with its token, taken \
                 out"
            );
        }
        // A guard, a filter or a key may read the token's nets: its keys are
        // worked out again as the scope ends (DESIGN §8.3).
        if lifted.iter().any(|(_, _, lifted)| lifted.changed()) {
            self.touch(place);
            self.keys_changed(place, token);
        }
        self.record_through(window, token, &lifted);
        self.lift_all(place, token, lifted);
        // Through a window, the token is in its subnet's port.
        let through = window.map(|window| Level {
            step: PathStep::Subnet {
                place: window.subnet,
            },
            id: holder_id,
        });
        let into = |root: NetId| {
            let (name, id) = handed.iter().find(|(_, id)| *id == root)?;
            let into = Level {
                step: PathStep::Token {
                    place: at,
                    token,
                    net: name.clone(),
                },
                id: *id,
            };
            Some(through.iter().cloned().chain([into]).collect())
        };
        Ok(self.leave_scope(result, into))
    }

    fn kept_parts(&self) -> KeptParts {
        [self.kept.summary(), self.kept.readiness()]
    }

    /// Forgets this net's summary and, through `window`, the subnet's behind
    /// it, which holds the token a scope reached.
    fn forget_summaries_through(&mut self, window: Option<crate::place::Window>) {
        self.kept.forget_summary();
        if let Some(window) = window
            && let Some(subnet) = self.places[window.subnet.0 as usize].subnet.as_deref_mut()
        {
            subnet.net.kept.forget_summary();
        }
    }

    /// What this net lends each of the nets of the token `token` in `place`
    /// while a scope reaches into them, by the net's id: its own, and,
    /// through a window, the observers with [`Inside`](crate::Inside) and the
    /// record of the subnet that holds the token; and the runs that listen for
    /// failures. Nothing when nothing observes and no run listens.
    fn lend_token(
        &self,
        place: PlaceId,
        token: TokenId,
        window: Option<crate::place::Window>,
    ) -> Vec<(NetId, Option<Box<Above>>)> {
        let holder = window.and_then(|window| {
            let subnet = &self.places[window.subnet.0 as usize].subnet.as_deref()?.net;
            Some((subnet, window.port))
        });
        if !self.observation.lends()
            && !self.observation.listened()
            && holder.is_none_or(|(subnet, _)| !subnet.observation.lends())
        {
            return Vec::new();
        }
        let Some(nets) = self.nested(place, token) else {
            return Vec::new();
        };
        nets.into_iter()
            .map(|(name, inner)| {
                let step = |place| PathStep::Token {
                    place,
                    token,
                    net: name.to_owned(),
                };
                let mut lent = self.observation.lend(|| step(place));
                if let Some((subnet, port)) = holder {
                    subnet.observation.lend_also(&mut lent, || step(port));
                }
                (inner.id(), lent)
            })
            .collect()
    }

    /// Where the net that holds a token of a place of this net stands in the
    /// walk down its tree: this one, or, through `window`, the subnet.
    fn stands_through(&self, window: Option<crate::place::Window>) -> Stands {
        let mut stands = self.clock.stands();
        stands.extend(window.map(|window| {
            let name = &self.places[window.subnet.0 as usize].meta.shared_name;
            Stand::subnet(window.subnet, name)
        }));
        stands
    }

    /// Keeps what the nets of the token `token` had to tell, `lifted`, in the
    /// record of the subnet that `window`, the place the token is reached at,
    /// looks into, while that subnet keeps one: they are inside it, whoever
    /// reaches them, and it hears of them under its port and the token's id.
    pub(crate) fn record_through(
        &mut self,
        window: Option<crate::place::Window>,
        token: TokenId,
        lifted: &[(String, NetId, Lifted)],
    ) {
        let Some(window) = window else {
            return;
        };
        let Some(subnet) = self.places[window.subnet.0 as usize].subnet.as_deref_mut() else {
            return;
        };
        for (name, nested_id, lifted) in lifted {
            let level = Level::of_token(window.port, token, name.clone(), *nested_id);
            subnet.net.observation.record_lifted(lifted, &level);
        }
    }

    /// Lifts what the nets of the token `token` in `place` had to tell, as
    /// [`lift_from`] took it, under the place and that id.
    fn lift_all(&mut self, place: PlaceId, token: TokenId, lifted: Vec<(String, NetId, Lifted)>) {
        for (name, nested_id, lifted) in lifted {
            self.lift_in(lifted, &Level::of_token(place, token, name, nested_id));
        }
    }

    /// The subnet of a subnet place
    /// ([`subnet_place`](crate::NetBuilder::subnet_place)), to read: its
    /// places, its marking, and its ports as the subnet sees them, which is
    /// as this net sees them through
    /// [`port_of`](crate::NetBuilder::port_of)'s handles.
    ///
    /// `None` for a place that holds no subnet, or that this net does not
    /// have.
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
    ///
    /// let ada = world.put(door, "Ada".to_owned());
    /// let inside = world.subnet(level_3.id()).expect("a subnet place");
    /// assert_eq!(inside.tokens(lobby.id()).next().map(|(id, _)| id), Some(ada), "one queue, one id");
    /// # Ok::<(), petritype::BuildError>(())
    /// ```
    pub fn subnet(&self, place: PlaceId) -> Option<&Net> {
        self.places
            .get(place.0 as usize)?
            .subnet
            .as_deref()
            .map(|subnet| &subnet.net)
    }

    /// The subnet of a subnet place, lent to attach observers to it and take them
    /// off, and for nothing else: so also while a firing of this net holds it still
    /// at a port, where [`subnet_scope`](Net::subnet_scope) refuses, since an
    /// observer changes nothing (`rules/from-outside.md` 8).
    ///
    /// Hidden: its name is not settled.
    ///
    /// # Errors
    ///
    /// [`NetError::NoSuchPlace`] for a place this net does not have;
    /// [`NetError::NotSubnet`] for one that holds no subnet.
    #[doc(hidden)]
    pub fn subnet_observers(&mut self, place: PlaceId) -> Result<SubnetObservers<'_>, NetError> {
        let slot = self.places.get_mut(place.0 as usize);
        let slot = slot.ok_or(NetError::NoSuchPlace { place })?;
        match slot.subnet.as_deref_mut() {
            Some(subnet) => Ok(SubnetObservers {
                net: &mut subnet.net,
            }),
            None => Err(NetError::NotSubnet {
                place,
                name: slot.meta.name.clone(),
            }),
        }
    }

    /// Calls `f` with the subnet of a subnet place, mutably, and lifts
    /// whatever it logged into this net's record when it returns, each event
    /// wrapped in an [`Event::Subnet`].
    ///
    /// The reach for the program into a subnet, to step it or change it, as
    /// [`nested_scope`](Net::nested_scope) is into a token's nets. The
    /// subnet's own handles work inside `f`, its ports included, and deeper
    /// levels are reached by calling `subnet_scope` or `nested_scope` on the
    /// subnet; each level lifts into the one above it as its call returns.
    /// The lend notices nothing of this net's firings: one out of time on a
    /// port is in flight, and holds the subnet, until a call of this net that
    /// launches, lands, waits or cancels; what `f` calls on the subnet
    /// notices the subnet's own, and those of the nets inside it, as that
    /// call does, and nothing of the nets around it. A launch there is judged
    /// by the tree's thread limit and count, and wakes the tree's
    /// [`wake_on_return`](Net::wake_on_return), as in a
    /// [`nested_scope`](Net::nested_scope).
    ///
    /// The subnet is under its own rule: it is [encapsulated](Net::is_encapsulated)
    /// unless it declares itself exposed, and `f`, being outside it, writes
    /// tokens only at its ports. Called on an encapsulated net, or on one lent
    /// from inside an encapsulated net, it lends the subnet shielded, as
    /// [`nested_scope`](Net::nested_scope) does: it takes no token and no
    /// import from `f`, ports included. Its parameters, switches and other
    /// knobs stay the program's.
    ///
    /// ```
    /// use petritype::{Event, NetBuilder};
    ///
    /// let mut b = NetBuilder::new();
    /// let lobby = b.place::<String>("Lobby");
    /// b.port(lobby);
    /// let level = b.build()?;
    ///
    /// let mut b = NetBuilder::new();
    /// let level_3 = b.subnet_place("Level 3", level);
    /// let door = b.port_of::<String>(level_3, "Lobby");
    /// b.exposed(); // an encapsulated world would shield its levels from the program
    /// let mut world = b.build()?;
    /// world.record_events(true);
    ///
    /// let ada = world.subnet_scope(level_3.id(), |level| level.put(lobby, "Ada".to_owned()))?;
    /// assert_eq!(world.count(door.id()), 1, "the same queue, seen from out here");
    /// assert!(matches!(
    ///     &world.drain_events().collect::<Vec<_>>()[..],
    ///     [Event::Subnet { place, event, .. }]
    ///         if *place == level_3.id() && **event == Event::Added { place: lobby.id(), token: ada, firing: None }
    /// ));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// With `f` not called: [`NetError::NoSuchPlace`] for a place this net
    /// does not have; [`NetError::NotSubnet`] for one that holds no subnet;
    /// and [`NetError::SubnetHeld`] while a transition of this net with an
    /// arc on one of the subnet's ports, other than an inhibitor arc, is in
    /// flight, reserved or between tries, naming each such firing, the first
    /// to begin first, those after it in the error's `also`:
    /// the subnet is held still until that firing ends, as it is in an
    /// unnamed [`fire`](Net::fire), so that one firing happens at a time
    /// across the levels. An observer, which changes nothing, is attached to it
    /// meanwhile by `Net::subnet_observers`.
    ///
    /// # Panics
    ///
    /// If `f` puts another net in the subnet's place: a subnet place holds
    /// the one subnet it was built with for its net's whole life, and this
    /// net's handles to its ports name that subnet's places.
    ///
    /// A panic of `f` goes on to the caller after the scope has done what
    /// it does when `f` returns: the shield is gone, the subnet is checked,
    /// and its events are lifted, so what `f` did before it panicked is in
    /// this net's record. An `f` that panicked after putting another net in
    /// place panics with the message above instead.
    pub fn subnet_scope<R>(
        &mut self,
        place: PlaceId,
        f: impl FnOnce(&mut Net) -> R,
    ) -> Result<R, NetError> {
        let slot = self
            .places
            .get(place.0 as usize)
            .ok_or(NetError::NoSuchPlace { place })?;
        if slot.subnet.is_none() {
            return Err(NetError::NotSubnet {
                place,
                name: slot.meta.name.clone(),
            });
        }
        if self.subnet_held_by(place).is_some() {
            return Err(NetError::naming_each(self.holding_subnet(place)));
        }
        self.let_go_loaned();
        let lent = self.observation.lend(|| PathStep::Subnet { place });
        let open = self.in_one_call();
        // An encapsulated net shields its subnet, for the closure's time
        // (DESIGN §6.9).
        let mut lending = self.lending(None);
        let slot = &mut self.places[place.0 as usize];
        let stand = Stand::subnet(place, &slot.meta.shared_name);
        let subnet = &mut slot
            .subnet
            .as_deref_mut()
            .expect("the place was just found to hold a subnet")
            .net;
        let nested_id = subnet.id();
        subnet.clock.stands_under(&self.clock, stand);
        let found = lending.lend(subnet);
        let kept_before = [subnet.kept_parts()];
        subnet.set_lent(lent);
        subnet.join_one_call(open);
        let closure = |subnet: &mut Net| catch_unwind(AssertUnwindSafe(|| f(subnet)));
        let result = match lending.opening() {
            None => closure(subnet),
            // Until the closure is done, the subnet is the closure's, and the
            // net the scope is opened on is without it.
            Some(opening) => {
                let taken = self.places[place.0 as usize].subnet.take();
                let mut subnet = taken.expect("the subnet, as just found");
                let result =
                    opening.while_open(self, LentNets::Subnet, || closure(&mut subnet.net));
                self.places[place.0 as usize].subnet = Some(subnet);
                result
            }
        };
        let subnet = &mut self.places[place.0 as usize]
            .subnet
            .as_deref_mut()
            .expect("the place was just found to hold a subnet")
            .net;
        subnet.join_one_call(false);
        subnet.set_lent(None);
        encapsulated::Lending::restore(subnet, found);
        drop(lending);
        // As for the nets of a token ([`nested_scope`](Net::nested_scope)).
        if !same_kept(&kept_before, &[subnet.kept_parts()]).0 {
            self.kept.forget_summary();
        }
        // What `f` did before a panic is done all the same: the subnet is
        // checked and its events lifted on that path too, and the panic
        // goes on after them.
        assert_eq!(
            subnet.id(),
            nested_id,
            "subnet_scope: the closure put another net in the place of the subnet of {place:?}, \
             which holds its subnet for its net's whole life",
        );
        let lifted = subnet.take_lifted();
        self.lift_subnet(place, nested_id, lifted);
        let into = Level {
            step: PathStep::Subnet { place },
            id: nested_id,
        };
        Ok(self.leave_scope(result, into.way_to()))
    }

    /// An unnamed [`fire`](Net::fire): one firing, here or in a net inside,
    /// in the order the [`Stepping`] rules of this net's nested places give,
    /// judged against `thread_limit`, the net caught up already. The inner nets
    /// of inner-first places (the default), then this net and the inner nets
    /// of take-turns places in turn, then the inner nets of outer-first
    /// places; passive places are left alone, and so is a net held still. An
    /// inner net's turn is a deep step of that net, so each level follows the
    /// rules of its own places, and the first firing found is the one: at
    /// most one transition fires, in the whole tree.
    ///
    /// This net's own firing returns at launch, an inline one landed. An
    /// inner firing is launched, run and landed within the call, its events
    /// lifted into this net, and comes back ended, with the way down to its
    /// net.
    ///
    /// `at_inner_launch`, if given, is called with the inner firing once it
    /// has launched, before its transition function runs, and this net as
    /// the launch left it ([`fire_choice_with`](Net::fire_choice_with)).
    /// With `wait`, a choice of this net's own whose async function's
    /// executor runs on the calling thread is refused before it launches,
    /// as one inside always is.
    ///
    /// Given `blown`, a run's spent fuse: the first choice, in whichever net
    /// of the step, of a transition whose firing would launch rather than
    /// be reserved blows it, once the selector has chosen it and before it
    /// launches. The step ends there, `Ok(None)`, nothing launched and no
    /// cursor moved by that choice, and `blown` says which.
    ///
    /// The firing, here or inside, launched or reserved, is added to
    /// `launched` before an observer's panic goes on.
    pub(crate) fn fire_choice(
        &mut self,
        thread_limit: ThreadLimit,
        wait: bool,
        at_inner_launch: Option<AtInnerLaunch<'_>>,
        blown: Option<&mut Option<Blown>>,
        launched: &mut Vec<Firing>,
    ) -> Result<Option<Firing>, NetError> {
        self.one_call(Result::is_err, |net| {
            net.choose_and_fire(thread_limit, wait, at_inner_launch, blown, launched)
        })
    }

    /// [`fire_choice`](Net::fire_choice), within its call.
    fn choose_and_fire(
        &mut self,
        thread_limit: ThreadLimit,
        wait: bool,
        at_inner_launch: Option<AtInnerLaunch<'_>>,
        blown: Option<&mut Option<Blown>>,
        called: &mut Vec<Firing>,
    ) -> Result<Option<Firing>, NetError> {
        self.refuse_while_abandoned()?;
        self.refuse_while_held()?;
        // A run given an instant that passed as the call began, an inline
        // try taking its time say, chooses nothing (`time.md` 21).
        if !self.clock.shared().run_launches() {
            return Ok(None);
        }
        let mut watch = Watch::new(self, thread_limit, true, wait);
        watch.fuse = blown.is_some();
        let stepped = catch_unwind(AssertUnwindSafe(|| self.step_deep_or_choose(&mut watch)));
        if let Some(blown) = blown {
            *blown = watch.blown.take();
        }
        if let Some(launched) = watch.launched.take() {
            called.push(launched.handle(self.id));
            let firing = self.run_inside(launched, stepped, at_inner_launch)?;
            return Ok(Some(self.try_inside_again(firing, called)?));
        }
        // A firing reserved inside is handed back as it stands.
        if let Some(reserved) = watch.reserved.take() {
            called.push(reserved.clone());
            stepped.unwrap_or_else(|panic| resume_unwind(panic))?;
            return Ok(Some(reserved));
        }
        match stepped.unwrap_or_else(|panic| resume_unwind(panic))? {
            None => Ok(None),
            Some(Staged::Chosen(chosen, Some(seat))) => {
                let transition = chosen.transition;
                // An observer that panics at the launch does so once the
                // firing is in flight, and an inline one has landed.
                let (firing, told) = self
                    .keeping_panics(|net| net.launch_started(transition, seat, chosen.priority));
                called.push(firing.clone());
                // One that fails as it works the holds out leaves the firing
                // for the call to land.
                if told.is_none() {
                    self.holds_after_fire(&watch)?;
                }
                let ((), told_landing) = self.keeping_panics(|net| {
                    if net.lands_at_launch(transition, firing.id) {
                        net.land_alone(firing.id);
                    }
                });
                resume(told);
                resume(told_landing);
                self.try_own_again(&firing, called)?;
                Ok(Some(firing))
            }
            Some(Staged::Chosen(chosen, None)) => {
                debug_assert!(
                    self.needs_no_seat(chosen.transition),
                    "an unnamed fire seats its own choice"
                );
                let (firing, told) =
                    self.keeping_panics(|net| net.reserve_now(chosen.transition, chosen.priority));
                called.push(firing.clone());
                resume(told);
                self.holds_after_fire(&watch)?;
                Ok(Some(firing))
            }
            Some(Staged::Inside(_)) => {
                unreachable!("an unnamed fire runs an inner firing")
            }
        }
    }

    /// A member's turn in a deep step, this net one level down or more: a
    /// deep step of it, a firing of its own launched and kept in `watch`,
    /// for the step to run and land at the top.
    fn step_deep_inside(&mut self, watch: &mut Watch) -> Result<Option<DeepStep>, StepError> {
        Ok(match self.step_deep_or_choose(watch)? {
            None => None,
            Some(Staged::Inside(step)) => Some(step),
            Some(Staged::Chosen(chosen, None)) => {
                debug_assert!(
                    self.needs_no_seat(chosen.transition),
                    "the choice of a net inside is seated"
                );
                watch.reserve(self, chosen);
                self.holds_after_fire(watch)?;
                Some(DeepStep::Here {
                    transition: chosen.transition,
                })
            }
            Some(Staged::Chosen(chosen, Some(seat))) => {
                watch.launch(self, chosen, seat);
                self.holds_after_fire(watch)?;
                Some(DeepStep::Here {
                    transition: chosen.transition,
                })
            }
        })
    }

    /// The inner firing an unnamed fire launched, its transition function
    /// run and landed where it was launched, as the step that launched it
    /// ended: its handle, ended, a failure's path saying where from this
    /// net.
    fn run_inside(
        &mut self,
        launched: LaunchedInside,
        stepped: std::thread::Result<Result<Option<Staged>, StepError>>,
        at_inner_launch: Option<AtInnerLaunch<'_>>,
    ) -> Result<Firing, NetError> {
        let flight_end = launched.firing.end();
        let mut handle = Firing {
            end: Arc::new(flight_end.unended()),
            ..launched.handle(self.id)
        };
        // The hook reads the net as the launch left it; should it panic,
        // the firing still runs and lands, and the panic goes on after.
        let hooked = match (&stepped, at_inner_launch) {
            (Ok(_), Some(hook)) => catch_unwind(AssertUnwindSafe(|| hook(&handle, self))),
            _ => Ok(()),
        };
        // A panic after the launch, an observer's, still runs and lands the
        // firing first, and goes on before one at its landing.
        let landed = catch_unwind(AssertUnwindSafe(|| self.land_inside(launched)));
        stepped.unwrap_or_else(|panic| resume_unwind(panic))?;
        let landed = landed.unwrap_or_else(|panic| resume_unwind(panic));
        hooked.unwrap_or_else(|panic| resume_unwind(panic));
        let outcome = match landed {
            Ok(()) => match flight_end.outcome().cloned() {
                Some(outcome) => outcome,
                // Between tries: the handle follows the firing on.
                None => {
                    handle.end = flight_end;
                    return Ok(handle);
                }
            },
            Err(StepError::FiringFailed(failed)) => Outcome::Failed(failed),
            Err(other) => return Err(other.into()),
        };
        handle.end = ended_as(&flight_end, outcome);
        Ok(handle)
    }

    /// `firing`, which an unnamed fire launched, ran and landed in a net
    /// inside, its next tries run there where each is due at once
    /// ([`try_again`](Net::try_again)), each added to `called`: its handle,
    /// ended where one of them ended it, a failure's path saying where from
    /// this net.
    fn try_inside_again(
        &mut self,
        mut firing: Firing,
        called: &mut Vec<Firing>,
    ) -> Result<Firing, NetError> {
        if !firing.is_between_tries() {
            return Ok(firing);
        }
        let way: Vec<Level> = firing
            .path
            .iter()
            .cloned()
            .zip(&firing.nested_ids)
            .map(|(step, &id)| Level { step, id })
            .collect();
        self.within_way(&way, |inner: &mut Net, _: &[_]| {
            inner.try_again_inside(firing.id, firing.transition, called, &way)
        })
        .unwrap_or(Ok(()))
        .map_err(|refused| refused.at(firing.path.clone()).named_from(self))?;
        if let Some(outcome) = firing.end.outcome().cloned() {
            let outcome = match outcome {
                Outcome::Failed(failed) => {
                    let mut failed = failed.along(&way);
                    failed.names = self.way_names(&failed.path);
                    Outcome::Failed(failed)
                }
                landed @ Outcome::Landed { .. } => landed,
            };
            firing.end = ended_as(&firing.end, outcome);
        }
        Ok(firing)
    }

    /// Runs the transition function of an inner firing a deep step
    /// launched, here, and lands it in the net that launched it, what each
    /// net on the way logged lifted into the net around it on the way back
    /// up ([`within_way`](Net::within_way)), as the step lifts it.
    ///
    /// # Errors
    ///
    /// The firing's failure, its path the way down to its net.
    fn land_inside(&mut self, launched: LaunchedInside) -> Result<(), StepError> {
        let LaunchedInside {
            firing,
            path,
            nested_ids,
            ..
        } = launched;
        let completed = firing.run();
        let way: Vec<Level> = path
            .into_iter()
            .zip(nested_ids)
            .map(|(step, id)| Level { step, id })
            .collect();
        let land = |net: &mut Net, way: &[Level]| match net.land_handed_alone(completed) {
            Ok(()) => Ok(()),
            Err(refused) => match refused.into_parts() {
                (NetError::FiringFailed(failed), _) => {
                    Err(StepError::FiringFailed(failed.along(way)))
                }
                // The firing was launched in that very net, and nothing has
                // landed it since.
                (misuse, _) => {
                    unreachable!("an inner firing lands where it was launched: {misuse}")
                }
            },
        };
        // Nothing has moved since the launch, and no firing reads a token
        // on the way, or the net in it would have taken no turn.
        self.within_way(&way, land)
            .unwrap_or_else(|_| {
                unreachable!("the way to an inner firing's net holds until it lands")
            })
            .map_err(|failed| failed.named_from(self))
    }

    /// The three parts of a deep step, carried into every member's turn by
    /// `watch`: the turns ahead of this net's own (its inner-first places,
    /// then the ring's members before it), its own choice, handed back with
    /// its seat, and the turns behind it (the ring's members after it, then
    /// its outer-first places). A firing inside is launched there and kept
    /// in `watch`.
    fn step_deep_or_choose(&mut self, watch: &mut Watch) -> Result<Option<Staged>, StepError> {
        // Before the walk, so that the tokens a dropped firing took are
        // back and its transition free for every part; and nothing
        // launches while a function the engine abandoned has not returned.
        // A return the sweep tells frees its share of the tree's count, and
        // at the net asked, so does each return of a function abandoned in a
        // net inside, at any depth, whether or not the step enters it.
        self.sweep_firings();
        if watch.path.is_empty() {
            self.tell_returned_within();
        }
        self.refuse_while_abandoned()?;
        // One walk for both parts: a turn that fires nothing changes
        // nothing, and neither does a choice of none, so the members found
        // for the turns ahead are where they were for the turns behind.
        let members = self.members_to_ask();
        if let Some(step) = self.take_turn_among(&members, Part::Ahead, watch)? {
            return Ok(Some(Staged::Inside(step)));
        }
        if watch.blown.is_some() {
            return Ok(None);
        }
        if let Some((chosen, seat)) = self.own_choice(watch)? {
            return Ok(Some(Staged::Chosen(chosen, seat)));
        }
        if watch.blown.is_some() {
            return Ok(None);
        }
        Ok(self
            .take_turn_among(&members, Part::Behind, watch)?
            .map(Staged::Inside))
    }

    /// This net's own choice at its turn in a deep step, judged against the
    /// watch's thread limit, and the seat of its transition function,
    /// unless it is the choice of the net the runner stepped, which it
    /// seats itself.
    /// The choice moves the round robin's cursor and the ring's. Once its
    /// first offer is known this net works out what it holds still, whatever
    /// the choice comes to ([`update_holds`](Net::update_holds)); it does so
    /// again once the choice has launched
    /// ([`holds_after_fire`](Net::holds_after_fire)).
    ///
    /// A transition whose function does not fit is not offered. Where the
    /// system refuses a thread for the choice, both cursors are put back,
    /// so that the refused choice is the next one offered: while a function
    /// is in flight on a thread, the limit is reached, and the choice is
    /// made again among what needs no thread; with none, the step is
    /// refused.
    fn own_choice(
        &mut self,
        watch: &mut Watch,
    ) -> Result<Option<(Choice, Option<Seat>)>, StepError> {
        let mut first = true;
        let seated = !watch.path.is_empty() || watch.seat_own;
        loop {
            let before = (self.last_pick, self.ring_cursor);
            let thread_limit = &watch.thread_limit;
            let can_start =
                |net: &Net, transition: TransitionId| fits(net, transition, thread_limit);
            let (offered, priority) = self.offered(&can_start)?;
            if std::mem::take(&mut first) {
                watch.looks_at_holds = self.update_holds(&can_start);
            }
            let Some(chosen) = self.choose_among(&offered, priority)? else {
                return Ok(None);
            };
            // A run's spent fuse blows at a choice that would launch: the
            // choice is undone and nothing is launched.
            if watch.fuse && !self.needs_no_seat(chosen.transition) {
                (self.last_pick, self.ring_cursor) = before;
                watch.blown = Some(Blown {
                    transition: TransitionId::of(self.family(), chosen.transition.0 as usize),
                    name: self.transition_name(chosen.transition),
                    path: watch.path.clone(),
                });
                return Ok(None);
            }
            self.took_own_turn();
            // A transition that waits for its launch is reserved, with no
            // seat.
            if !seated || self.needs_no_seat(chosen.transition) {
                return Ok(Some((chosen, None)));
            }
            // A firing inside is run within the call, and the net stepped's
            // waited for when the call waits: an async one whose executor
            // runs on the calling thread would block it.
            if (!watch.path.is_empty() || watch.wait)
                && self.waits_on_calling_thread(chosen.transition)
            {
                (self.last_pick, self.ring_cursor) = before;
                return Err(StepError::WaitWouldBlock(
                    self.wait_would_block(chosen.transition, None),
                ));
            }
            match self.seat_within(chosen.transition, &watch.thread_limit) {
                Ok(seat) => return Ok(Some((chosen, Some(seat)))),
                Err(NoSeat::Waiting(_)) => (self.last_pick, self.ring_cursor) = before,
                // Its path is filled in one level at a time on the way back
                // up.
                Err(NoSeat::Unavailable(refused)) => {
                    (self.last_pick, self.ring_cursor) = before;
                    return Err(StepError::ThreadUnavailable(refused));
                }
                Err(NoSeat::NoSpawner(refused)) => {
                    (self.last_pick, self.ring_cursor) = before;
                    return Err(StepError::NoSpawner(refused));
                }
            }
        }
    }

    /// Works out what this net holds still as a fire with no transition named
    /// ends, its own choice launched or reserved: after the launch, and
    /// before an inline firing lands, as a step does.
    ///
    /// # Errors
    ///
    /// As [`update_holds_at_end`](Net::update_holds_at_end)'s, which end the
    /// fire.
    fn holds_after_fire(&mut self, watch: &Watch) -> Result<(), crate::SelectionFailed> {
        self.update_holds_at_end(watch.looks_at_holds, &[], &|net: &Net, transition| {
            fits(net, transition, &watch.thread_limit)
        })
    }

    /// Changes the [`Stepping`] rule of a place that holds nets. Takes effect
    /// from the next deep step, and leaves the ring's cursor where it is.
    ///
    /// ```
    /// use petritype::{NetBuilder, Stepping};
    ///
    /// let mut b = NetBuilder::new();
    /// let desk = b.place_nested::<petritype::Net>("Desk");
    /// let inbox = b.place::<u32>("Inbox");
    /// let mut net = b.build()?;
    ///
    /// assert_eq!(net.stepping(desk.id()), Some(Stepping::InnerFirst), "the default");
    /// net.set_stepping(desk.id(), Stepping::Passive)?;
    /// assert_eq!(net.stepping(desk.id()), Some(Stepping::Passive));
    /// assert!(net.set_stepping(inbox.id(), Stepping::Passive).is_err(), "Inbox holds no nets");
    /// assert_eq!(net.stepping(inbox.id()), None);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`NetError::NoSuchPlace`] for a place this net does not have, and
    /// [`NetError::NotNested`] for one that holds no nets, which has no rule
    /// to change.
    pub fn set_stepping(&mut self, place: PlaceId, stepping: Stepping) -> Result<(), NetError> {
        let slot = self
            .places
            .get_mut(place.0 as usize)
            .ok_or(NetError::NoSuchPlace { place })?;
        if !slot.meta.holds_nets() {
            return Err(NetError::NotNested {
                place,
                name: slot.meta.name.clone(),
            });
        }
        slot.meta.stepping = stepping;
        self.kept.forget_summary();
        Ok(())
    }

    /// The [`Stepping`] rule of a place that holds nets, as built or as last
    /// set with [`set_stepping`](Net::set_stepping); `None` for a place that
    /// holds none, or that this net does not have.
    pub fn stepping(&self, place: PlaceId) -> Option<Stepping> {
        let meta = &self.places.get(place.0 as usize)?.meta;
        meta.holds_nets().then_some(meta.stepping)
    }

    /// Whether nothing can happen here or below: nothing enabled and nothing
    /// in flight in this net, and every inner net of every token in a
    /// nested place, and the subnet of every subnet place, that is not
    /// [passive](Stepping::Passive) quiescent in the same deep sense.
    ///
    /// [`enabled`](Net::enabled) stays about this net alone. A passive
    /// place's inner nets are left out because nothing but the program
    /// will ever step them. The other three rules decide only the order of
    /// the firings, so they count alike here.
    pub fn is_quiescent_deep(&self) -> bool {
        let _work = self.begin_need();
        !self.readiness().busy
    }

    /// The first value `find` gives of this net, or of a net at rest in a
    /// place a deep step enters, held still by no firing here, at any depth,
    /// in the order a deep step comes to them: the turns ahead of this net's
    /// own, its own, the turns behind ([`Stepping`]), each net with every
    /// net inside it before the next; then, in walk order, a net those turns
    /// pass over for now, one held for a transition that waits for its token.
    /// With the way down to the net that gave it, empty for this one.
    pub(crate) fn first_in_turns<T>(
        &self,
        find: &mut dyn FnMut(&Net) -> Option<T>,
    ) -> Option<(Vec<PathStep>, T)> {
        let ahead = self.turns(Part::Ahead);
        let behind = self.turns(Part::Behind);
        let passed_over: Vec<Member> = self
            .members()
            .into_iter()
            .filter(|member| {
                !self.held(member) && !ahead.iter().chain(&behind).any(|turn| turn.id == member.id)
            })
            .collect();
        let inside = |member: &Member, find: &mut dyn FnMut(&Net) -> Option<T>| {
            let (mut path, found) = self.member(*member)?.first_in_turns(find)?;
            path.insert(0, self.member_step(member));
            Some((path, found))
        };
        for member in &ahead {
            if let Some(found) = inside(member, find) {
                return Some(found);
            }
        }
        if let Some(found) = find(self) {
            return Some((Vec::new(), found));
        }
        for member in behind.iter().chain(&passed_over) {
            if let Some(found) = inside(member, find) {
                return Some(found);
            }
        }
        None
    }

    /// Whether something firable here, or in a net a deep step enters, can
    /// launch now. A net whose choice cannot be made counts: a step meets
    /// the error rather than waits.
    pub(crate) fn can_launch_deep(&self) -> bool {
        self.readiness().can_launch
    }

    /// The step a path takes from this net to the net `member` names: its
    /// subnet place, or its place, its token and the net's name in it.
    pub(crate) fn member_step(&self, member: &Member) -> PathStep {
        let place = PlaceId(member.place as u32);
        let At::Token {
            position,
            token,
            net,
        } = member.at
        else {
            return PathStep::Subnet { place };
        };
        let slot = &self.places[member.place];
        let name = slot
            .meta
            .nested
            .and_then(|nested| {
                let (_, value) = slot.tokens.get(position)?;
                let value: &dyn Any = &**value;
                (nested.nets)(value)
                    .into_iter()
                    .nth(net)
                    .map(|(name, _)| name.to_owned())
            })
            .unwrap_or_default();
        PathStep::Token {
            place,
            token,
            net: name,
        }
    }

    // ----- internals ------------------------------------------------------

    /// Records that this net took its own turn in the ring, so that the
    /// next round starts after it. A deep step calls it for a choice of
    /// this net's own, and the concurrent driver for a launch sweep
    /// that launched something, which is that driver's way of taking this
    /// net's turn.
    pub(crate) fn took_own_turn(&mut self) {
        self.ring_cursor = Some(RingCursor {
            id: self.id,
            at: None,
        });
    }

    /// One firing among the turns of one part of this net's round, among
    /// `members`, this net's [`members`](Net::members) as they stand, tried
    /// in order: the first member whose deep step fires, or fails, is the
    /// step, and a member of the ring that does becomes the cursor, an
    /// observer's panic as it is told of the launch notwithstanding. A
    /// member that could not choose is the step too, its
    /// [`StepError::SelectionFailed`] the result, and the cursor stays: it
    /// fired nothing. `None` when none of them has anything to fire. The
    /// watch goes down with the member's turn.
    fn take_turn_among(
        &mut self,
        members: &[Member],
        part: Part,
        watch: &mut Watch,
    ) -> Result<Option<DeepStep>, StepError> {
        for member in self.turns_among(members, part, &watch.above) {
            if self.idle_member(member) {
                continue;
            }
            let turned = catch_unwind(AssertUnwindSafe(|| self.member_turn(member, watch)));
            let Some(result) = turned.unwrap_or_else(|panic| {
                // An observer's, told of the firing the turn launched, or a
                // function's, asked after it: it was the member's turn all the
                // same.
                if member.stepping == Stepping::TakeTurns && watch.has_fired() {
                    self.ring_cursor = Some(RingCursor::of(&member));
                }
                resume_unwind(panic)
            }) else {
                // A fuse a choice down there blew ends the step.
                if watch.blown.is_some() {
                    return Ok(None);
                }
                continue;
            };
            // A choice that failed fired nothing, unless what failed is the
            // look at what to hold still, after its launch.
            let fired = watch.has_fired() || !matches!(result, Err(StepError::SelectionFailed(_)));
            if fired && member.stepping == Stepping::TakeTurns {
                self.ring_cursor = Some(RingCursor::of(&member));
            }
            return result.map(Some);
        }
        Ok(None)
    }

    /// The members whose turn is in `part` of this net's round, in the order
    /// they are tried ([`Stepping`]).
    ///
    /// The ring is this net and its take-turns members, in walk order, and
    /// the round enters it after the cursor: after this net, every
    /// take-turns member comes before this net's own turn; after the member
    /// at `k`, those after `k` come before it and those up to `k` after it;
    /// with no cursor, or one that names no member, all of them come after
    /// it. The outer-first members follow.
    fn turns(&self, part: Part) -> Vec<Member> {
        self.turns_among(&self.members(), part, &[])
    }

    /// [`turns`](Net::turns), among `members`, this net's
    /// [`members`](Net::members) as they stand, and passing over the nets
    /// `above` names, which the nets around hold still.
    fn turns_among(&self, members: &[Member], part: Part, above: &[NetId]) -> Vec<Member> {
        let band = |stepping: Stepping| {
            members
                .iter()
                .copied()
                .filter(move |member| member.stepping == stepping)
        };
        let ring: Vec<Member> = band(Stepping::TakeTurns).collect();
        let start = self.ring_start(&ring);
        // A subnet held still by a firing in flight, or a net held still
        // for a firable transition that waits for its token, keeps its
        // place in the ring, so the cursor finds it, but takes no turn.
        let free = |member: &Member| {
            !self.held(member) && !self.holds_member(member.id) && !above.contains(&member.id)
        };
        match part {
            Part::Ahead => band(Stepping::InnerFirst)
                .chain(ring[start..].iter().copied())
                .filter(free)
                .collect(),
            Part::Behind => ring[..start]
                .iter()
                .copied()
                .chain(band(Stepping::OuterFirst))
                .filter(free)
                .collect(),
        }
    }

    /// Where the round enters `ring`, take-turns members in walk order, all
    /// of them or those a step has to ask
    /// ([`members_to_ask`](Net::members_to_ask)): at 0 after this net, after
    /// the member the cursor names, and past the end, so that every member
    /// comes after this net's own turn, with no cursor or one that names no
    /// member.
    pub(crate) fn ring_start(&self, ring: &[Member]) -> usize {
        match self.ring_cursor {
            Some(cursor) if cursor.id == self.id => 0,
            Some(cursor) => match ring.iter().position(|member| member.id == cursor.id) {
                Some(at) => at + 1,
                // It may be one that has nothing to do and is not asked.
                None => self.cursor_stands(cursor).map_or(ring.len(), |cursor| {
                    ring.partition_point(|member| member.stands() <= cursor)
                }),
            },
            None => ring.len(),
        }
    }

    /// Where the member the ring's cursor names stands in walk order, if it
    /// is in the ring: where it stood as it took its turn, or found by a
    /// walk where it is there no more.
    fn cursor_stands(&self, cursor: RingCursor) -> Option<(usize, usize, usize)> {
        let there = cursor.at.and_then(|(place, token)| {
            let slot = self.places.get(place)?;
            let position = slot.position(token)?;
            let value: &dyn Any = &*slot.tokens[position].1;
            let net = (slot.meta.nested?.nets)(value)
                .iter()
                .position(|(_, inner)| inner.id == cursor.id)?;
            (slot.meta.stepping == Stepping::TakeTurns).then_some((place, position, net))
        });
        there.or_else(|| {
            self.members()
                .iter()
                .find(|member| member.id == cursor.id && member.stepping == Stepping::TakeTurns)
                .map(Member::stands)
        })
    }

    /// Every net in a place of this net that holds nets and is not passive,
    /// in walk order (places in declaration order, a place's tokens oldest
    /// first, a token's nets in [`Nested::nets`] order, a subnet place's
    /// subnet at its place), each with where it is and its place's rule. The
    /// one walk every part of deep stepping goes through.
    pub(crate) fn members(&self) -> Vec<Member> {
        self.members_among(false)
    }

    /// The [`members`](Net::members) but those known to have nothing to do
    /// in a turn until they change ([`Look`]), which
    /// [`idle_member`](Net::idle_member) would say are idle: those a deep
    /// step has to ask.
    fn members_to_ask(&self) -> Vec<Member> {
        self.members_among(true)
    }

    fn members_among(&self, to_ask: bool) -> Vec<Member> {
        let mut members = Vec::new();
        if !self.holds_nets {
            return members;
        }
        for (place, slot) in self.places.iter().enumerate() {
            let meta = &slot.meta;
            if meta.nested.is_none() && !meta.subnet {
                continue;
            }
            // A window's tokens are its subnet's to step, so only a place
            // that holds nets of this net's own counts.
            let stepping = meta.stepping;
            if meta.window.is_some() || stepping == Stepping::Passive {
                continue;
            }
            // A subnet place: one net, at its place's position.
            if let Some(subnet) = &slot.subnet {
                members.push(Member {
                    place,
                    at: At::Subnet,
                    id: subnet.net.id,
                    stepping,
                });
                continue;
            }
            let Some(nested) = slot.meta.nested else {
                continue;
            };
            let positions: Vec<usize> = match slot.tokens.to_look_at_for_any() {
                Some(arrivals) if to_ask => arrivals
                    .into_iter()
                    .filter_map(|arrival| slot.tokens.find(arrival))
                    .collect(),
                _ => (0..slot.tokens.len()).collect(),
            };
            for position in positions {
                let (token, value) = &slot.tokens[position];
                let value: &dyn Any = &**value;
                for (net, (_, inner)) in (nested.nets)(value).into_iter().enumerate() {
                    members.push(Member {
                        place,
                        at: At::Token {
                            position,
                            token: *token,
                            net,
                        },
                        id: inner.id,
                        stepping,
                    });
                }
            }
        }
        members
    }

    /// Whether a member is held still: a subnet that one of this net's
    /// transitions in flight reaches through a port, which takes no turn
    /// until that firing lands, so that one firing happens at a time across
    /// the levels; or a net in a token a firing in flight reads, which takes
    /// no turn while it is read, so that what the reader sees stays true.
    pub(crate) fn held(&self, member: &Member) -> bool {
        let At::Token { token, .. } = member.at else {
            return self.places[member.place]
                .subnet
                .as_deref()
                .is_some_and(|subnet| self.reached_in_flight(subnet).is_some());
        };
        // By its id, wherever it stands now: a sweep may have taken a token
        // ahead of it since the member was found.
        let slot = &self.places[member.place];
        slot.position(token)
            .is_some_and(|at| is_read(&slot.tokens[at].1))
    }

    /// The first transition with a firing in flight or reserved that has an
    /// arc on one of this subnet's ports, if any: a reserved firing holds
    /// the subnet as a launched one does.
    fn reached_in_flight(&self, subnet: &crate::place::Subnet) -> Option<TransitionId> {
        subnet
            .through
            .iter()
            .copied()
            .find(|transition| !self.transitions[transition.0 as usize].flights.is_empty())
    }

    /// The transition of this net that holds the subnet of `place` still:
    /// the first, in declaration order, with an arc on one of its ports,
    /// other than an inhibitor arc, and a firing in flight, reserved or
    /// between tries ([`is_in_flight`](Net::is_in_flight) tells the first
    /// from the others). While one does,
    /// nothing from outside reaches the subnet or a net inside it:
    /// [`subnet_scope`](Net::subnet_scope) and a write at a port through the
    /// subnet place are refused with [`NetError::SubnetHeld`]. `None` for a
    /// place that holds no subnet, and while nothing holds it.
    ///
    /// ```
    /// use petritype::{Lent, NetBuilder, TakeArc};
    ///
    /// let mut level = NetBuilder::new();
    /// let lobby = level.place::<u32>("Lobby");
    /// level.port(lobby);
    /// let mut b = NetBuilder::new();
    /// let door = b.place::<u32>("Door");
    /// b.seed(door, [1]);
    /// let level_1 = b.subnet_place("Level 1", level.build()?);
    /// let port = b.port_of::<u32>(level_1, "Lobby");
    /// let enter = b
    ///     .transition("Enter", (TakeArc::new(door).named("n"),), (port.named("n").passing_on("n"),), |n: Lent<u32>| (n.pass_on(),))
    ///     .waits_for_launch()
    ///     .id();
    /// let mut net = b.build()?;
    ///
    /// assert_eq!(net.subnet_held_by(level_1.id()), None);
    /// let _reserved = net.fire(enter)?.expect("reserved");
    /// assert_eq!(net.subnet_held_by(level_1.id()), Some(enter));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn subnet_held_by(&self, place: PlaceId) -> Option<TransitionId> {
        let subnet = self.places.get(place.0 as usize)?.subnet.as_deref()?;
        self.reached_in_flight(subnet)
            .map(|transition| TransitionId::of(self.family(), transition.0 as usize))
    }

    /// [`NetError::SubnetHeld`] for the subnet of `place`, held still by
    /// `firing` of `transition`, which is `under_way` so.
    fn subnet_held(
        &self,
        place: PlaceId,
        transition: TransitionId,
        (firing, under_way): (FiringId, UnderWay),
    ) -> NetError {
        NetError::SubnetHeld {
            place: self.place_name(place),
            transition,
            name: self.transition_name(transition),
            firing,
            reserved: under_way == UnderWay::Reserved,
            between_tries: under_way == UnderWay::BetweenTries,
            names_each: false,
            also: Box::default(),
        }
    }

    /// A [`NetError::SubnetHeld`] for each firing of this net that holds the
    /// subnet of `place` still ([`subnet_held_by`](Net::subnet_held_by) names
    /// the transition of one), in the order of
    /// [`holding_subnets`](Net::holding_subnets).
    pub(crate) fn holding_subnet(&self, place: PlaceId) -> Vec<NetError> {
        let held = Net::holding_subnets(&[(self, place)]);
        held.into_iter().map(|(_, held)| held).collect()
    }

    /// A [`NetError::SubnetHeld`] for each firing that holds one of the
    /// subnets `at` still, each a net and its subnet place, the net nearest
    /// the outermost first, with which of `at` it holds. In the order holders
    /// are listed ([`net_held_by`](Net::net_held_by)): the first to begin
    /// first; at one instant, by the order of `at`; then by firing id.
    ///
    /// Hidden: for the runner crate, which refuses a request made of a
    /// subnet or of a net inside it.
    #[doc(hidden)]
    pub fn holding_subnets(at: &[(&Net, PlaceId)]) -> Vec<(usize, NetError)> {
        Net::holding_at_ports(at)
            .into_iter()
            .map(|(which, each)| {
                let (net, place) = at[which];
                let held = net.subnet_held(place, each.transition, (each.firing, each.state));
                (which, held)
            })
            .collect()
    }

    /// Each firing [`holding_subnets`](Net::holding_subnets) tells of, in its
    /// order, with which of `at` it holds.
    pub(crate) fn holding_at_ports<'n>(at: &[(&'n Net, PlaceId)]) -> Vec<(usize, Found<'n>)> {
        let mut found = Vec::new();
        for (which, &(net, place)) in at.iter().enumerate() {
            let slot = net.places.get(place.0 as usize);
            let Some(subnet) = slot.and_then(|slot| slot.subnet.as_deref()) else {
                continue;
            };
            let holding = net.under_way_of(|transition| subnet.through.contains(&transition));
            found.extend(holding.into_iter().map(|each| (which, each)));
        }
        found.sort_by_key(|(which, each)| (each.reserved_at, *which, each.firing.0));
        found
    }

    /// Whether the net `member` names would do nothing in a turn: its
    /// summary says nothing there can launch, is in flight or waits to be
    /// found returned, and it holds nothing still. Such a net is not
    /// entered.
    pub(crate) fn idle_member(&self, member: Member) -> bool {
        let idle = self.member(member).is_some_and(|inner| {
            // A function of the net's own that fails is met in its turn,
            // as it was before anything was kept.
            inner.holds.is_empty()
                && catch_unwind(AssertUnwindSafe(|| {
                    inner.summary().idle(&inner.readiness())
                }))
                .unwrap_or(false)
        });
        if idle && let At::Token { position, .. } = member.at {
            self.lay_to_rest(member.place, position);
        }
        idle
    }

    /// The net a member names, to read.
    pub(crate) fn member(&self, member: Member) -> Option<&Net> {
        let slot = &self.places[member.place];
        let At::Token { position, net, .. } = member.at else {
            return slot.subnet.as_deref().map(|subnet| &subnet.net);
        };
        let nested = slot.meta.nested?;
        let (_, value) = slot.tokens.get(position)?;
        let value: &dyn Any = &**value;
        (nested.nets)(value)
            .into_iter()
            .nth(net)
            .map(|(_, inner)| inner)
    }

    /// A member's turn: a deep step of its net. If that fired or failed,
    /// what the net logged is lifted under the place and token it sits in
    /// (rule 1), and the step is wrapped, or the error's
    /// [`path`](StepError::path) filled in, one level. `None` if it fired
    /// nothing. A watch goes down with the turn, one level further.
    fn member_turn(
        &mut self,
        member: Member,
        watch: &mut Watch,
    ) -> Option<Result<DeepStep, StepError>> {
        let place = PlaceId(member.place as u32);
        let At::Token { position, net, .. } = member.at else {
            return self.subnet_turn(place, watch);
        };
        let holds = self.holds.clone();
        let slot = &mut self.places[member.place];
        let nested = slot.meta.nested?;
        let (token, value) = slot.tokens.get_mut(position)?;
        let token = *token;
        // The member's deep step, with what it logged; the borrow of the
        // token ends with this block, so that the events can then be written
        // to this net's own log. A token a firing reads takes no turn
        // ([`held`](Net::held)), and none is taken here either.
        let (name, nested_id, lifted, result) = {
            let (name, inner) = (nested.nets_mut)(exclusive(value)?).into_iter().nth(net)?;
            debug_assert_eq!(
                inner.id(),
                member.id,
                "a member stays put within a deep step"
            );
            inner.set_lent(self.observation.lend(|| PathStep::Token {
                place,
                token,
                net: name.to_owned(),
            }));
            // A panic of the inner net's own code (a guard, a selector, a
            // key function) is caught here and goes on once what the net
            // logged before it is lifted.
            let stepped = catch_unwind(AssertUnwindSafe(|| {
                let step = PathStep::Token {
                    place,
                    token,
                    net: name.to_owned(),
                };
                watch.down(step, member.id, &holds, |watch| {
                    inner.joined(|net| net.step_deep_inside(watch))
                })
            }));
            inner.set_lent(None);
            let result = match stepped {
                Ok(Ok(None)) => return None,
                Ok(Ok(Some(step))) => Ok(Ok(step)),
                Ok(Err(failed)) => Ok(Err(failed)),
                Err(panic) => Err(panic),
            };
            (name.to_owned(), inner.id(), inner.take_lifted(), result)
        };
        // Rule 1: lifted right after the inner firing, under the place and
        // token the token sits in. The token's keys, which may read the net
        // inside, are noted to be worked out again (DESIGN §8.3).
        let told = self.lift_token(place, token, name.clone(), nested_id, lifted);
        let result = result.unwrap_or_else(|panic| resume_unwind(panic));
        resume(told);
        Some(match result {
            Ok(step) => Ok(DeepStep::Inside {
                place,
                token,
                net: name,
                nested_id,
                step: Box::new(step),
            }),
            Err(failed) => Err(failed
                .one_level_out(
                    PathStep::Token {
                        place,
                        token,
                        net: name,
                    },
                    nested_id,
                )
                .named_from(self)),
        })
    }

    /// A subnet's turn: a deep step of the subnet of the subnet place at
    /// `place`, what it logged lifted into this net's record as [`Event::Subnet`]
    /// right after, and the step wrapped, or the error's
    /// [`path`](StepError::path) filled in, one level. `None` if it fired
    /// nothing.
    ///
    /// The subnet's ports are indexed by the subnet itself, so nothing of
    /// this net's index follows what fired in there. A watch goes down with
    /// the turn, one level further.
    fn subnet_turn(
        &mut self,
        place: PlaceId,
        watch: &mut Watch,
    ) -> Option<Result<DeepStep, StepError>> {
        let holds = self.holds.clone();
        let lent = self.observation.lend(|| PathStep::Subnet { place });
        let subnet = &mut self.places[place.0 as usize].subnet.as_deref_mut()?.net;
        subnet.set_lent(lent);
        // A panic in there goes on once what the subnet logged is lifted, as
        // for a token's net.
        let stepped = catch_unwind(AssertUnwindSafe(|| {
            let id = subnet.id();
            watch.down(PathStep::Subnet { place }, id, &holds, |watch| {
                subnet.joined(|net| net.step_deep_inside(watch))
            })
        }));
        subnet.set_lent(None);
        let result = match stepped {
            Ok(Ok(None)) => return None,
            Ok(Ok(Some(step))) => Ok(Ok(step)),
            Ok(Err(failed)) => Ok(Err(failed)),
            Err(panic) => Err(panic),
        };
        let nested_id = subnet.id();
        let lifted = subnet.take_lifted();
        self.lift_subnet(place, nested_id, lifted);
        Some(match result.unwrap_or_else(|panic| resume_unwind(panic)) {
            Ok(step) => Ok(DeepStep::Subnet {
                place,
                nested_id,
                step: Box::new(step),
            }),
            Err(failed) => Err(failed
                .one_level_out(PathStep::Subnet { place }, nested_id)
                .named_from(self)),
        })
    }

    /// Lifts whatever the inner nets of one token had to tell into this net,
    /// under the place and the token id it has now. A place that is not
    /// nested, or a token that is not there, lifts nothing.
    ///
    /// What waits to be told, the writes a transition function made into a
    /// net its firing carries, is told here to the observers of this net,
    /// and, through a window, to those with [`Inside`](crate::Inside) of
    /// the subnet that holds the token, whose record keeps it all.
    pub(crate) fn lift(&mut self, place: PlaceId, token: TokenId) {
        // A window carries its port's vtable, so this is asked here before
        // the token is looked for where it is.
        let Some(slot) = self.places.get(place.0 as usize) else {
            return;
        };
        let (Some(nested), window) = (slot.meta.nested, slot.meta.window) else {
            return;
        };
        // A net that comes to be inside this one goes by its clock from now
        // on, whatever clock it was made with.
        let shared = self.clock.shared();
        {
            let (holder, at) = self.holder_mut(place);
            let slot = &holder.places[at.0 as usize];
            let Some(index) = slot.position(token) else {
                return;
            };
            for (_, inner) in (nested.nets)(&*slot.tokens[index].1) {
                inner.enter_clock(&shared);
            }
        }
        // A net that comes to be inside this one, observed, holding changes
        // the nets around were never told, is told as it is now first: a
        // net that nothing observed built no events.
        let mut lent = self.lend_token(place, token, window);
        // An observer that panics as it is told does so once all is lifted.
        let mut opening = None;
        let lifted = {
            let (holder, at) = self.holder_mut(place);
            let slot = &mut holder.places[at.0 as usize];
            let Some(index) = slot.position(token) else {
                return;
            };
            if !lent.is_empty()
                && let Some(value) = exclusive(slot.tokens.value_mut(index))
            {
                for (_, inner) in (nested.nets_mut)(value) {
                    let id = inner.id();
                    let above = lent
                        .iter_mut()
                        .find(|(at, _)| *at == id)
                        .and_then(|(_, above)| above.take());
                    // Told only to what observes it: a run that listens
                    // for failures hears of none here.
                    if above.as_deref().is_some_and(Above::observes) {
                        inner.set_lent(above);
                        let ((), kept) = inner.keeping_panics(Net::tell_as_it_is);
                        opening = opening.or(kept);
                    }
                }
            }
            lift_from(nested, slot.tokens.value_mut(index))
        };
        self.record_through(window, token, &lifted);
        // Through a window, the untold events for the subnet's observers,
        // under the port and the token as the subnet has them.
        let for_subnet: Vec<Event> = match window {
            Some(window)
                if self.places[window.subnet.0 as usize]
                    .subnet
                    .as_deref()
                    .is_some_and(|subnet| subnet.net.observation.has_inside()) =>
            {
                lifted
                    .iter()
                    .flat_map(|(name, nested_id, lifted)| {
                        lifted
                            .untold()
                            .map(wrap_token(window.port, token, name, *nested_id))
                    })
                    .collect()
            }
            _ => Vec::new(),
        };
        let ((), told) = self.keeping_panics(|net| net.lift_all(place, token, lifted));
        let mut first = opening.or(told);
        if let Some(window) = window
            && let Some(subnet) = self.places[window.subnet.0 as usize].subnet.as_deref()
        {
            for event in &for_subnet {
                if let Some(panic) = subnet.net.tell_lifted(event) {
                    first.get_or_insert(panic);
                }
            }
        }
        if let Some(panic) = first {
            resume_unwind(panic);
        }
    }
}
