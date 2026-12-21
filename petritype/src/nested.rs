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

use crate::capacity::Capacity;
use crate::clock::{DueKind, SystemTime};
use crate::deep::Level;
use crate::encapsulated::{self, REACH_INTO, STEP_THE_NETS_IN};
use crate::error::{NetError, PathStep, StepError};
use crate::event::Event;
use crate::firing::{Choice, End, Firing, Launched, NoSeat, Outcome, Seat};
use crate::ids::{NetId, PlaceId, TokenId, TransitionId};
use crate::index::KeyIndex;
use crate::net::{Net, slot_of};
use crate::observe::{Above, Lifted, resume};
use crate::place::{ErasedToken, PlaceSlot, exclusive, is_read};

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
/// cloned, each inner net through `Net::duplicate`, which rebuilds it from
/// the template that built it. It is what [`Net::snapshot`] copies the
/// tokens of a nested place with. The default refuses
/// (`NetError::NotDuplicable`), so a type that never needs a snapshot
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

    /// A copy of this token, its inner nets rebuilt from their templates
    /// with [`Net::duplicate`]: what [`Net::snapshot`] copies a nested place's
    /// tokens with.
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
    /// fallible because a duplicate rebuilds nets from templates.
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
/// [`PlaceInfo::stepping`](crate::PlaceInfo::stepping). A duplicate copies it and
/// a saved net does not carry it. [`Net::is_quiescent_deep`] depends only on
/// which places are passive. The sequential driver
/// ([`drivers`](crate::drivers)) and the protocol runner step in the same
/// order. The concurrent driver keeps each rule's meaning and lets the nets
/// a band lets go launch together, at any depth: every inner-first net, until
/// each is at rest; then the net's own sweep and every take-turns net, each in
/// every pass; then, once those are at rest and nothing of the net's own is in
/// flight, every outer-first net. With the `serde` feature it is written as the
/// protocol names it: `"inner_first"`, `"take_turns"`, `"outer_first"` or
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
    /// The nets in this place fire until they are at rest before the net
    /// around them fires: every deep step goes to them first. The default.
    /// A net here that never comes to rest keeps the net around it from
    /// firing at all; a place for such a net takes turns, or is passive and
    /// stepped by the program.
    #[default]
    InnerFirst,
    /// The net around them and each net in this place fire in turn, one
    /// firing each, round the ring, so no live member waits longer than one
    /// round however busy the others are.
    TakeTurns,
    /// The nets in this place fire only when the net around them and its
    /// turn-takers have nothing to fire, and nothing of the net around them
    /// is in flight. An outer net that can always fire starves them, so a
    /// net meant to run this way gives its transitions guards that wait on
    /// what is inside the token their arc hands them, as the `transit`
    /// example's city waits on where each vehicle's doors are.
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
/// comes out; the capacity in threads every launch of it is judged
/// against; whether the choice of the net stepped is seated here; and,
/// once the step has launched a firing down there, that firing, which the
/// step runs and lands back at the top.
struct Watch {
    path: Vec<PathStep>,
    nested_ids: Vec<NetId>,
    /// The nets the nets on the way down hold still, at any depth.
    above: Vec<NetId>,
    capacity: Capacity,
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
}

/// What an unnamed `fire` calls once a firing inside has launched, before
/// its transition function runs ([`Net::fire_choice_with`]).
type AtInnerLaunch<'a> = &'a mut dyn FnMut(&Firing, &Net);

/// An inner firing a watched deep step launched, its transition function
/// not yet run: the firing, and the way down to its net.
struct LaunchedInside {
    firing: Launched,
    path: Vec<PathStep>,
    nested_ids: Vec<NetId>,
}

impl Watch {
    /// A watch at the top of a deep step judged against `capacity`, which
    /// seats the choice of the net stepped when `seat_own` says so, and
    /// waits for it when `wait` does.
    fn new(net: &Net, capacity: Capacity, seat_own: bool, wait: bool) -> Watch {
        Watch {
            path: Vec::new(),
            nested_ids: Vec::new(),
            above: net.held_from_around(),
            capacity,
            seat_own,
            wait,
            launched: None,
            reserved: None,
            wake: net.wake_in_force(),
        }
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
/// `capacity`: an inline or an async one always, one on a thread when its
/// share fits.
fn fits(net: &Net, transition: TransitionId, capacity: &Capacity) -> bool {
    let slot = &net.transitions[transition.0 as usize];
    !slot.needs_thread() || slot.waits_for_launch || capacity.fits(slot.share())
}

/// One of the two parts of a net's round on either side of its own turn
/// ([`Stepping`]): what the deep steps, the drivers and the fuse take in
/// turn around the net's own choice.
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
    /// lands it. A net this net holds still is lent all the same, and
    /// refuses a `fire` or a `step` inside `f` ([`NetError::NetHeld`]). A
    /// launch `f` makes on a net it lends, a try due included, is judged by
    /// the tree's thread limit ([`threads`](Net::threads)) against every call
    /// on a thread in the tree, those of the nets around it included, and
    /// its function's return calls the tree's
    /// [`wake_on_return`](Net::wake_on_return) where the net has none. Of
    /// the token's other nets, each net lent counts what they had in use as
    /// the scope began: a launch `f` makes on one is not counted by a later
    /// call of `f` on another.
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
    /// A panic of `f` goes on to the caller after the scope has done what
    /// it does when `f` returns: the token is indexed again and its nets'
    /// events are lifted, so what `f` did before it panicked is in the key
    /// index and in this net's record. The events are lifted first: a key
    /// function that panics as the token is indexed leaves the token's old
    /// index entries where they were, and its panic goes on once the events
    /// are in this net's record. An `f` that panicked after putting another
    /// net in place panics with the message above instead.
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
        if let Some(slot) = slot_of(&self.places, place) {
            let Some(index) = slot.position(token) else {
                return Err(NetError::NoSuchToken {
                    place,
                    name: self.place_name(place),
                    token,
                });
            };
            if is_read(&slot.tokens[index].1) {
                return Err(self.being_read(place, token, REACH_INTO));
            }
        }
        // What the closure does to the nets is told to the observers of
        // this net, and through a window to those of the subnet that holds
        // the token, as it happens.
        let mut lent = self.lend_token(place, token, window);
        // An encapsulated net shields the nets it lends, for the closure's
        // time (DESIGN §6.9).
        let lending = self.lending(window);
        let (result, lifted, indexed) = {
            let (holder, at) = self.holder_mut(place);
            let slot = &mut holder.places[at.0 as usize];
            let nested = slot.meta.nested.expect("a nested place, as just found");
            let index = slot.position(token).expect("its token, as just found");
            // A key may read the inner nets: the token's keys as they are
            // before `f`, for the index to follow what it changed (DESIGN
            // §8.3).
            let before = KeyIndex::before(&slot.meta, &*slot.tokens[index].1);
            let value = slot.tokens.value_mut(index);
            let found = lending.lend_all(nested, value);
            let value = exclusive(value).expect("a token no firing reads, as just found");
            let handed: Vec<(String, NetId)> = (nested.nets)(&*value)
                .into_iter()
                .map(|(name, inner)| (name.to_owned(), inner.id()))
                .collect();
            let result = catch_unwind(AssertUnwindSafe(|| {
                let mut nets = (nested.nets_mut)(value);
                for (_, inner) in &mut nets {
                    let id = inner.id();
                    inner.set_lent(
                        lent.iter_mut()
                            .find(|(at, _)| *at == id)
                            .and_then(|(_, above)| above.take()),
                    );
                }
                f(&mut nets)
            }));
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
            assert!(
                swapped.is_none() && kept.len() == handed.len(),
                "nested_scope: the closure put another net in the place of the net {:?} of token \
                 {token:?} in {place:?}, which leaves its tree only with its token, taken out",
                swapped.unwrap_or_default(),
            );
            // What `f` did before a panic is done all the same, so its nets'
            // events are lifted and the token indexed again on that path
            // too, and the panic goes on after them. The events are lifted
            // first and told even when a key function panics as the token
            // is indexed, so that no inner net holds anything once this
            // returns.
            let lifted = lift_from(nested, slot.tokens.value_mut(index));
            let indexed = catch_unwind(AssertUnwindSafe(|| {
                holder.index.changed(
                    &slot.meta,
                    at,
                    slot.tokens.arrival_at(index),
                    before,
                    &*slot.tokens[index].1,
                );
            }));
            (result, lifted, indexed)
        };
        drop(lending);
        // A guard, a filter or a key may read the token's nets.
        if lifted.iter().any(|(_, _, lifted)| lifted.changed()) {
            self.touch(place);
        }
        self.lift_all(place, token, lifted);
        if let Err(payload) = indexed {
            resume_unwind(payload);
        }
        Ok(result.unwrap_or_else(|payload| resume_unwind(payload)))
    }

    /// What this net lends each of the nets of the token `token` in `place`
    /// while a scope reaches into them, by the net's id: its own, and,
    /// through a window, the observers with [`Inside`](crate::Inside) of
    /// the subnet that holds the token; and the runs that listen for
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

    /// Lifts what the nets of the token `token` in `place` had to tell, as
    /// [`lift_from`] took it, under the place and that id.
    fn lift_all(&mut self, place: PlaceId, token: TokenId, lifted: Vec<(String, NetId, Lifted)>) {
        for (name, nested_id, lifted) in lifted {
            self.lift_in(lifted, wrap_token(place, token, &name, nested_id));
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
    /// flight or reserved, naming the first ([`subnet_held_by`](Net::subnet_held_by)):
    /// the subnet is held still until that firing ends, as it is in an
    /// unnamed [`fire`](Net::fire), so that one firing happens at a time
    /// across the levels.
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
        if let Some(transition) = self.subnet_held_by(place) {
            return Err(self.held_at_port(place, transition));
        }
        let lent = self.observation.lend(|| PathStep::Subnet { place });
        // An encapsulated net shields its subnet, for the closure's time
        // (DESIGN §6.9).
        let lending = self.lending(None);
        let subnet = &mut self.places[place.0 as usize]
            .subnet
            .as_deref_mut()
            .expect("the place was just found to hold a subnet")
            .net;
        let nested_id = subnet.id();
        let found = lending.lend(subnet);
        subnet.set_lent(lent);
        let result = catch_unwind(AssertUnwindSafe(|| f(&mut *subnet)));
        subnet.set_lent(None);
        encapsulated::Lending::restore(subnet, found);
        drop(lending);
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
        Ok(result.unwrap_or_else(|payload| resume_unwind(payload)))
    }

    /// An unnamed [`fire`](Net::fire): one firing, here or in a net inside,
    /// in the order the [`Stepping`] rules of this net's nested places give,
    /// judged against `capacity`, the net caught up already. The inner nets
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
    pub(crate) fn fire_choice(
        &mut self,
        capacity: Capacity,
        wait: bool,
        at_inner_launch: Option<AtInnerLaunch<'_>>,
    ) -> Result<Option<Firing>, NetError> {
        self.refuse_while_abandoned()?;
        self.refuse_while_held()?;
        let mut watch = Watch::new(self, capacity, true, wait);
        let stepped = catch_unwind(AssertUnwindSafe(|| self.step_deep_or_choose(&mut watch)));
        if let Some(launched) = watch.launched.take() {
            return Ok(Some(self.run_inside(launched, stepped, at_inner_launch)?));
        }
        // A firing reserved inside is handed back as it stands.
        if let Some(reserved) = watch.reserved.take() {
            stepped.unwrap_or_else(|panic| resume_unwind(panic))?;
            return Ok(Some(reserved));
        }
        match stepped.unwrap_or_else(|panic| resume_unwind(panic))? {
            None => Ok(None),
            Some(Staged::Chosen(chosen, Some(seat))) => {
                let transition = chosen.transition;
                // An observer that panics at the launch does so once the
                // firing is in flight, and an inline one has landed.
                let (firing, told) = self.keeping_panics(|net| {
                    let firing = net.launch_started(transition, seat, chosen.priority);
                    if net.lands_at_launch(transition, firing.id) {
                        net.land_firing(firing.id);
                    }
                    firing
                });
                resume(told);
                Ok(Some(firing))
            }
            Some(Staged::Chosen(chosen, None)) => {
                debug_assert!(
                    self.needs_no_seat(chosen.transition),
                    "an unnamed fire seats its own choice"
                );
                let (firing, told) =
                    self.keeping_panics(|net| net.reserve_now(chosen.transition, chosen.priority));
                resume(told);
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
                Some(DeepStep::Here {
                    transition: chosen.transition,
                })
            }
            Some(Staged::Chosen(chosen, Some(seat))) => {
                watch.launch(self, chosen, seat);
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
            net: launched.nested_ids.last().copied().unwrap_or(self.id),
            id: launched.firing.id(),
            transition: launched.firing.transition(),
            path: launched.path.clone(),
            nested_ids: launched.nested_ids.clone(),
            end: Arc::default(),
        };
        // The hook reads the net as the launch left it; should it panic,
        // the firing still runs and lands, and the panic goes on after.
        let hooked = match (&stepped, at_inner_launch) {
            (Ok(_), Some(hook)) => catch_unwind(AssertUnwindSafe(|| hook(&handle, self))),
            _ => Ok(()),
        };
        // A panic after the launch, a key function's as the launch was
        // lifted, or an observer's, still runs and lands the firing first.
        let landed = self.land_inside(launched);
        stepped.unwrap_or_else(|panic| resume_unwind(panic))?;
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
        // The handle tells the firing's instants as the net kept them.
        let end = End::default();
        for (to, from) in [
            (&end.reserved_at, &flight_end.reserved_at),
            (&end.launched_at, &flight_end.launched_at),
            (&end.due_at, &flight_end.due_at),
            (&end.deadline_at, &flight_end.deadline_at),
        ] {
            if let Some(at) = from.get() {
                let _ = to.set(*at);
            }
        }
        end.ended(outcome);
        handle.end = Arc::new(end);
        Ok(handle)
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
        let land = |net: &mut Net, way: &[Level]| match net.land_handed(completed) {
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
        // A return the sweep tells frees its share of the step's capacity,
        // and at the net asked, so does each return of a function abandoned
        // in a net inside, at any depth, whether or not the step enters it.
        let before = self.in_use_deep();
        self.sweep_firings();
        if watch.path.is_empty() {
            self.tell_returned_within();
        }
        let after = self.in_use_deep();
        if before != after {
            watch.capacity.recount(&before, &after);
        }
        self.refuse_while_abandoned()?;
        // One walk for both parts: a turn that fires nothing changes
        // nothing, and neither does a choice of none, so the members found
        // for the turns ahead are where they were for the turns behind.
        let members = self.members();
        if let Some(step) = self.take_turn_among(&members, Part::Ahead, watch)? {
            return Ok(Some(Staged::Inside(step)));
        }
        if let Some((chosen, seat)) = self.own_choice(watch)? {
            return Ok(Some(Staged::Chosen(chosen, seat)));
        }
        Ok(self
            .take_turn_among(&members, Part::Behind, watch)?
            .map(Staged::Inside))
    }

    /// This net's own choice at its turn in a deep step, judged against the
    /// watch's capacity, and the seat of its transition function, unless it
    /// is the choice of the net the runner stepped, which it seats itself.
    /// The choice moves the round robin's cursor and the ring's, and sets
    /// what this net holds still.
    ///
    /// A transition whose function does not fit is not offered. Where the
    /// system refuses a thread for the choice, both cursors are put back,
    /// so that the refused choice is the next one offered: while a function
    /// is in flight on a thread, the capacity is reached, and the choice is
    /// made again among what needs no thread; with none, the step is
    /// refused.
    fn own_choice(
        &mut self,
        watch: &mut Watch,
    ) -> Result<Option<(Choice, Option<Seat>)>, StepError> {
        let mut offered_now = vec![false; self.transitions.len()];
        let seated = !watch.path.is_empty() || watch.seat_own;
        let chosen = loop {
            let before = (self.last_pick, self.ring_cursor);
            let capacity = &watch.capacity;
            let (chosen, offered) =
                self.choose_within(&|net: &Net, transition| fits(net, transition, capacity))?;
            for transition in offered {
                offered_now[transition.0 as usize] = true;
            }
            let Some(chosen) = chosen else {
                break None;
            };
            self.took_own_turn();
            // A transition that waits for its launch is reserved, with no
            // seat.
            if !seated || self.needs_no_seat(chosen.transition) {
                break Some((chosen, None));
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
            match self.seat_within(chosen.transition, &mut watch.capacity) {
                Ok(seat) => break Some((chosen, Some(seat))),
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
        };
        let capacity = &watch.capacity;
        self.set_holds(&offered_now, &|net: &Net, transition| {
            fits(net, transition, capacity)
        });
        Ok(chosen)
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
        self.begin_need();
        !self.readiness().busy
    }

    /// Why this net is not quiescent though nothing in it can launch, in
    /// words, or `None`: what a run that went as far as it could says in
    /// [`RunSummary::waiting`](crate::drivers::RunSummary::waiting), and how a
    /// caller tells an unnamed [`fire`](Net::fire) that returned `Ok(None)`
    /// because nothing is enabled from one that returned it because what is
    /// enabled cannot launch now.
    ///
    /// `Some` when nothing here or in a net a deep step enters can launch,
    /// and of what holds, the first in this order. A firing here or in a
    /// net inside is reserved, waiting for its [launch](Net::launch): the
    /// words `waits for a launch`
    /// ([`WAITS_FOR_LAUNCH`](crate::WAITS_FOR_LAUNCH)), though such a net
    /// is quiescent; [`waiting_for_clock`](Net::waiting_for_clock) then says
    /// whether a run sleeps for the clock all the same. The clock: nothing
    /// is in flight and something a run
    /// wakes for is due later, a [timed](crate::timing) transition here or
    /// in a net a deep step enters, enabled and not yet due, or the next try
    /// or the net-time deadline of a firing between tries here or in any net
    /// at rest inside that no firing holds still, a passive place's
    /// included: `waits for the clock: `
    /// ([`WAITS_FOR_CLOCK`](crate::WAITS_FOR_CLOCK)), then the one thing a
    /// run wakes for first, and when, in the words of a
    /// [`DueFirst`](crate::DueFirst), said where: `transition "Ping" is due
    /// to fire at 2027-01-15T08:00:10.000Z`, `the next try of firing 1 of
    /// transition "Charge" is due at ...`, `firing 1 of transition "Charge"
    /// reaches its net_time_deadline at ...`, which for a firing whose
    /// transition is switched off says that first, `firing 1 of transition
    /// "Charge" waits between tries for its transition to be switched on,
    /// and reaches its net_time_deadline at ...`, or, where it comes sooner
    /// than any of those, the recheck of a transition that reads external
    /// state, here or in a net a step enters, `transition "Look" is due to
    /// be asked again at ...`. Of things due at the same instant, the one a
    /// run comes to first: its round fails the firings past their deadline,
    /// then launches the tries due, net by net, this net first and then
    /// each net inside in walk order, each net's firings by id; then its
    /// choice fires a timed transition, the nets in the order a deep step
    /// comes to them ([`Stepping`]), and of one net's own, of the highest
    /// priority, the one its [tie-break](crate::TieBreak) takes (a selector
    /// is not asked). On a clock that moves a run sleeps until that
    /// instant; [`next_due`](Net::next_due) says when, unless something no
    /// run wakes for is due sooner. A switch: a firing between tries
    /// whose transition is switched off, here or in such a net inside, the
    /// first by id in walk order: `firing 1 of transition "Charge" waits
    /// between tries for its transition to be switched on`, said where.
    /// Tokens in use: a transition is enabled whose every binding fits only
    /// tokens firings in flight hold, the reason a named `fire` of it is
    /// refused with, naming the transition and the firing that reads a
    /// token it would take ([`NetError::TokensBeingRead`]) or that is in
    /// flight, or reserved, in a net a token carries
    /// ([`NetError::CarrierBusy`]), in this net or else in one inside it,
    /// said where. Held still: a net in a token a firing reads, which takes
    /// no turn while it is read, has something enabled. Words about a net
    /// inside end with where it is: ` (in the net of token TokenId(3) of
    /// place "Tills")`, or ` (in the net of the subnet place "Desk")`, once
    /// for each net on the way down. `None` when something can launch, or
    /// nothing waits: a net with nothing enabled and nothing reserved.
    ///
    /// ```
    /// use std::sync::{Arc, Barrier};
    ///
    /// use petritype::{Lent, NetBuilder, ReadArc, TakeArc};
    ///
    /// // Look's transition function waits at a gate, so that its firing stays
    /// // in flight.
    /// let gate = Arc::new(Barrier::new(2));
    /// let held = Arc::clone(&gate);
    /// let mut b = NetBuilder::new();
    /// let light = b.place::<u32>("Light");
    /// let looks = b.place::<()>("Looks");
    /// b.seed(light, [1]);
    /// b.seed(looks, [()]);
    /// let look = b
    ///     .transition("Look", (TakeArc::new(looks).named("look"), ReadArc::new(light).named("light")), (), move |_: Lent<()>, _: &u32| {
    ///         held.wait();
    ///     })
    ///     .id();
    /// let change = b.transition("Change", (TakeArc::new(light).named("light"),), (), |_: Lent<u32>| {}).id();
    /// let mut net = b.build()?;
    ///
    /// let reading = net.fire(look)?.expect("named");
    /// assert_eq!(net.enabled(), [change], "the light is in its place");
    /// assert_eq!(net.fire(None)?, None, "and Change cannot launch");
    /// let why = net.waiting().expect("Change waits for Look");
    /// assert!(why.contains("\"Change\"") && why.contains("\"Look\""), "{why}");
    ///
    /// gate.wait();
    /// net.wait(&[reading])?;
    /// assert_eq!(net.waiting(), None, "Change can launch");
    /// assert_eq!(net.fire(None)?.map(|firing| firing.transition()), Some(change));
    /// assert_eq!(net.waiting(), None, "nothing is enabled");
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn waiting(&self) -> Option<String> {
        self.begin_need();
        if self.can_launch_deep() {
            return None;
        }
        if self.summary().reserved > 0 {
            return Some(crate::WAITS_FOR_LAUNCH.to_owned());
        }
        if let Some(clock) = self.clock_words() {
            return Some(clock);
        }
        // A firing between tries whose transition is switched off waits for
        // its switch, which no clock brings.
        if let Some(waits) = self.switched_off_within() {
            return Some(waits);
        }
        self.first_in_use().or_else(|| self.first_held())
    }

    /// Whether a run of this net at rest sleeps for the clock on one that
    /// moves, in words: what [`waiting`](Net::waiting) says of the clock,
    /// `waits for the clock: ` and what is first due, and when, said where,
    /// whatever is reserved. A firing reserved, which no run launches, does
    /// not keep a run from sleeping for what is due later and doing it there,
    /// though `waiting` tells the reservation first. `None` where something
    /// here or in a net a deep step enters can launch, something is in
    /// flight, or nothing a run wakes for is due later.
    ///
    /// What a program that runs the net itself asks to sleep where the
    /// library's run would, as the protocol runner does.
    ///
    /// ```
    /// use std::time::Duration;
    ///
    /// use petritype::{Clock, Lent, NetBuilder, SystemTime, TakeArc, Timing};
    ///
    /// let nine = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
    /// let mut b = NetBuilder::new();
    /// b.clock(Clock::simulated(nine));
    /// let desk = b.place::<u32>("Desk");
    /// let bell = b.place::<u32>("Bell");
    /// b.seed(desk, [1]);
    /// b.seed(bell, [1]);
    /// let hold = b
    ///     .transition("Hold", (TakeArc::new(desk).named("desk"),), (), |_: Lent<u32>| {})
    ///     .waits_for_launch()
    ///     .id();
    /// b.transition("Ring", (TakeArc::new(bell).named("bell"),), (), |_: Lent<u32>| {})
    ///     .timing(Timing::after(Duration::from_secs(10)));
    /// let mut net = b.build()?;
    ///
    /// let _reserved = net.fire(hold)?.expect("reserved");
    /// assert_eq!(net.waiting().as_deref(), Some(petritype::WAITS_FOR_LAUNCH));
    /// assert_eq!(
    ///     net.waiting_for_clock().as_deref(),
    ///     Some("waits for the clock: transition \"Ring\" is due to fire at 2027-01-15T08:00:10.000Z"),
    /// );
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn waiting_for_clock(&self) -> Option<String> {
        self.begin_need();
        if self.can_launch_deep() {
            return None;
        }
        self.clock_words()
    }

    /// What [`waiting`](Net::waiting) and
    /// [`waiting_for_clock`](Net::waiting_for_clock) say of the clock,
    /// nothing here or in a net a deep step enters able to launch. Where
    /// nothing is in flight and
    /// something a run at rest wakes for is due later
    /// ([`due_later`](Net::due_later)), the one it wakes for first: a
    /// recheck in this net or a net a step enters, held still by nothing,
    /// where one comes sooner, the first in the order a step comes to the
    /// nets ([`first_in_turns`](Net::first_in_turns)); else what is due
    /// first, and of things due together the one the run comes to first.
    /// Its round fails what is past its deadline and launches the tries due
    /// before anything is chosen, net by net down the tree
    /// ([`between_said_at`](Net::between_said_at)); then its choice fires a
    /// timed transition, in a net in the order a step comes to the nets,
    /// and of a net's own the one its choice takes
    /// ([`timed_first_at`](Net::timed_first_at)).
    fn clock_words(&self) -> Option<String> {
        if self.summary().flights > 0 {
            return None;
        }
        let due = self.due_later()?;
        let now = self.now();
        let mut recheck: Option<SystemTime> = None;
        self.first_in_turns(&mut |net| {
            if let Some((until, _)) = net.earliest_recheck().filter(|&(until, _)| until > now) {
                recheck = Some(recheck.map_or(until, |earliest| earliest.min(until)));
            }
            None
        });
        let words = match recheck.filter(|&recheck| recheck < due) {
            Some(at) => self.first_in_turns(&mut |net| {
                let (_, index) = net.earliest_recheck().filter(|&(until, _)| until == at)?;
                Some(net.own_due_words(index, at, DueKind::Recheck))
            }),
            None => self.between_said_at(due).or_else(|| {
                self.first_in_turns(&mut |net| {
                    let index = net.timed_first_at(due)?;
                    Some(net.own_due_words(index, due, DueKind::Fires))
                })
            }),
        };
        // What a run wakes for at `due` is found where the kept readiness
        // found it.
        #[cfg(feature = "check-kept-answers")]
        assert!(words.is_some(), "what a run wakes for at {due:?} is found");
        Some(match words {
            Some(words) => format!("{}: {words}", crate::WAITS_FOR_CLOCK),
            None => crate::WAITS_FOR_CLOCK.to_owned(),
        })
    }

    /// The first words `find` gives of this net, or of a net at rest in a
    /// place a deep step enters, held still by no firing here, at any depth,
    /// in the order a deep step comes to them: the turns ahead of this net's
    /// own, its own, the turns behind ([`Stepping`]), each net with every
    /// net inside it before the next; then, in walk order, a net those turns
    /// pass over for now, one held for a transition that waits for its token
    /// or in an outer-first place while something here is in flight. Said
    /// where.
    fn first_in_turns(&self, find: &mut dyn FnMut(&Net) -> Option<String>) -> Option<String> {
        let ahead = self.turns(Part::Ahead);
        let behind = self.turns(Part::Behind);
        let passed_over: Vec<Member> = self
            .members()
            .into_iter()
            .filter(|member| {
                !self.held(member) && !ahead.iter().chain(&behind).any(|turn| turn.id == member.id)
            })
            .collect();
        let inside = |member: &Member, find: &mut dyn FnMut(&Net) -> Option<String>| {
            let words = self.member(*member)?.first_in_turns(find)?;
            let step = match member.at {
                At::Token { token, .. } => PathStep::Token {
                    place: PlaceId(member.place as u32),
                    token,
                    net: String::new(),
                },
                At::Subnet => PathStep::Subnet {
                    place: PlaceId(member.place as u32),
                },
            };
            Some(words + &self.where_words(&step))
        };
        for member in &ahead {
            if let Some(words) = inside(member, find) {
                return Some(words);
            }
        }
        if let Some(words) = find(self) {
            return Some(words);
        }
        for member in behind.iter().chain(&passed_over) {
            if let Some(words) = inside(member, find) {
                return Some(words);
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

    /// [`waiting`](Net::waiting)'s words for tokens in use, once nothing can
    /// launch: the first transition of this net that is enabled and cannot
    /// launch, else the first such in a net inside it, in walk order.
    fn first_in_use(&self) -> Option<String> {
        for index in 0..self.transitions.len() {
            if self.kept_enabled(index) && !self.kept_can_launch(index) {
                return Some(
                    self.cannot_launch(TransitionId::of(self.id, index))
                        .to_string(),
                );
            }
        }
        self.first_within(Net::first_in_use, false)
    }

    /// [`waiting`](Net::waiting)'s words for a net held still, once nothing
    /// can launch: the first net a reader holds with something enabled, in
    /// walk order.
    fn first_held(&self) -> Option<String> {
        self.first_within(Net::first_held, true)
    }

    /// The first words `find` gives of a net inside this one that is not
    /// held, in walk order, said where; with `held`, a net a reader holds
    /// with something enabled is said where the walk meets it.
    fn first_within(&self, find: fn(&Net) -> Option<String>, held: bool) -> Option<String> {
        for member in self.members() {
            let Some(inner) = self.member(member) else {
                continue;
            };
            // Nothing enabled in there, at any depth: nothing waits.
            if !inner.readiness().busy {
                continue;
            }
            let place = PlaceId(member.place as u32);
            let words = match member.at {
                At::Token { token, .. } if self.held(&member) => {
                    if !held || inner.is_quiescent_deep() {
                        continue;
                    }
                    return Some(self.being_read(place, token, STEP_THE_NETS_IN).to_string());
                }
                _ if self.held(&member) => continue,
                _ => match find(inner) {
                    Some(words) => words,
                    None => continue,
                },
            };
            let token = match member.at {
                At::Token { token, .. } => Some(token),
                At::Subnet => None,
            };
            return Some(self.said_where(place, token, &words));
        }
        None
    }

    /// `words` of a net inside this one, said where: in the net of `token`
    /// of `place`, or of the subnet place `place` where `token` is `None`.
    pub(crate) fn said_where(&self, place: PlaceId, token: Option<TokenId>, words: &str) -> String {
        let step = match token {
            Some(token) => PathStep::Token {
                place,
                token,
                net: String::new(),
            },
            None => PathStep::Subnet { place },
        };
        format!("{words}{}", self.where_words(&step))
    }

    /// Where the net `step` leads to from this one is, as
    /// [`waiting`](Net::waiting) says it after words about that net: ` (in
    /// the net of token TokenId(3) of place "Tills")`, or ` (in the net of
    /// the subnet place "Desk")`.
    pub(crate) fn where_words(&self, step: &PathStep) -> String {
        match step {
            PathStep::Token { place, token, .. } => format!(
                " (in the net of token {token:?} of place {:?})",
                self.place_name(*place)
            ),
            PathStep::Subnet { place } => format!(
                " (in the net of the subnet place {:?})",
                self.place_name(*place)
            ),
        }
    }

    // ----- internals ------------------------------------------------------

    /// Records that this net took its own turn in the ring, so that the
    /// next round starts after it. A deep step calls it for a choice of
    /// this net's own, and the concurrent driver for a launch sweep
    /// that launched something, which is that driver's way of taking this
    /// net's turn.
    pub(crate) fn took_own_turn(&mut self) {
        self.ring_cursor = Some(self.id);
    }

    /// One firing among the turns of one part of this net's round, among
    /// `members`, this net's [`members`](Net::members) as they stand, tried
    /// in order: the first member whose deep step fires, or fails, is the
    /// step, and a member of the ring that does becomes the cursor. A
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
            let Some(result) = self.member_turn(member, watch) else {
                continue;
            };
            let fired = !matches!(result, Err(StepError::SelectionFailed(_)));
            if fired && member.stepping == Stepping::TakeTurns {
                self.ring_cursor = Some(member.id);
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
    /// it. The outer-first members follow, while nothing of this net is in
    /// flight: until a transition function out here lands, this net may
    /// still have something to fire.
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
            Part::Behind => {
                let settled = self.in_flight().is_empty();
                ring[..start]
                    .iter()
                    .copied()
                    .chain(band(Stepping::OuterFirst).filter(|_| settled))
                    .filter(free)
                    .collect()
            }
        }
    }

    /// Where the round enters the ring, the take-turns members in walk
    /// order: at 0 after this net, after the member the cursor names, and
    /// past the end, so that every member comes after this net's own turn,
    /// with no cursor or one that names no member.
    pub(crate) fn ring_start(&self, ring: &[Member]) -> usize {
        match self.ring_cursor {
            Some(cursor) if cursor == self.id => 0,
            Some(cursor) => ring
                .iter()
                .position(|member| member.id == cursor)
                .map_or(ring.len(), |at| at + 1),
            None => ring.len(),
        }
    }

    /// Every net in a place of this net that holds nets and is not passive,
    /// in walk order (places in declaration order, a place's tokens oldest
    /// first, a token's nets in [`Nested::nets`] order, a subnet place's
    /// subnet at its place), each with where it is and its place's rule. The
    /// one walk every part of deep stepping goes through.
    pub(crate) fn members(&self) -> Vec<Member> {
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
            for (position, (token, value)) in slot.tokens.iter().enumerate() {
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
    /// other than an inhibitor arc, and a firing reserved or in flight
    /// ([`is_in_flight`](Net::is_in_flight) tells which). While one does,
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
            .map(|transition| TransitionId::of(self.id, transition.0 as usize))
    }

    /// [`NetError::SubnetHeld`] for the subnet of `place`, held still by
    /// `transition` of this net, as [`subnet_scope`](Net::subnet_scope) and a
    /// write at one of its ports are refused.
    pub(crate) fn held_at_port(&self, place: PlaceId, transition: TransitionId) -> NetError {
        NetError::SubnetHeld {
            place: self.place_name(place),
            transition,
            name: self.transition_name(transition),
            reserved: !self.transitions[transition.0 as usize].in_flight(),
        }
    }

    /// Whether the net `member` names would do nothing in a turn: its
    /// summary says nothing there can launch, is in flight or waits to be
    /// found returned, and it holds nothing still. Such a net is not
    /// entered.
    pub(crate) fn idle_member(&self, member: Member) -> bool {
        self.member(member).is_some_and(|inner| {
            // A function of the net's own that fails is met in its turn,
            // as it was before anything was kept.
            inner.holds.is_empty()
                && catch_unwind(AssertUnwindSafe(|| {
                    inner.summary().idle(&inner.readiness())
                }))
                .unwrap_or(false)
        })
    }

    /// The net a member names, to read.
    fn member(&self, member: Member) -> Option<&Net> {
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
                    inner.step_deep_inside(watch)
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
        // token the token sits in; before the token is indexed again, so
        // that a key function that panics there loses none of it. An observer
        // that panics as they are told does so once the token is indexed.
        if lifted.changed() {
            self.touch(place);
        }
        let ((), told) = self.keeping_panics(|net| {
            net.lift_in(lifted, wrap_token(place, token, &name, nested_id));
        });
        // An inner net fired, and a key may read it: the token is indexed
        // again as it is now (DESIGN §8.3). Its keys are not read before
        // the turn: most turns tried fire nothing, and reading each tried
        // member's keys costs more than finding the old entries of the one
        // that fired in the index (`KeyIndex::forget`).
        let slot = &self.places[member.place];
        if slot.meta.keys.is_some() {
            self.index.forget(
                &slot.meta,
                place,
                slot.tokens.arrival_at(position),
                &*slot.tokens[position].1,
            );
        }
        let result = result.unwrap_or_else(|panic| resume_unwind(panic));
        if let Some(panic) = told {
            resume_unwind(panic);
        }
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
                subnet.step_deep_inside(watch)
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
        let result = result.unwrap_or_else(|panic| resume_unwind(panic));
        Some(match result {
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

    /// The first transition anywhere in the nesting that is enabled and
    /// would launch, with its name, in the order the next unnamed
    /// [`fire`](Net::fire) would try the nets: the turns ahead of this
    /// net's own, each member's own first in the same order one level down,
    /// then this net's, then the turns behind it. Selectors are not
    /// consulted, and a transition that waits for its launch is passed
    /// over: its firing would be reserved, which is no launch.
    ///
    /// What the drivers' fuse blames when it trips: the transition that
    /// would have been attempted next.
    pub(crate) fn first_enabled_deep(&self) -> Option<(TransitionId, String)> {
        self.first_enabled_in(Part::Ahead)
            .or_else(|| {
                // Firable: a timed transition waiting out its delay is not
                // runaway.
                self.firable()
                    .unwrap_or_else(|_| self.enabled())
                    .into_iter()
                    .find(|&transition| !self.needs_no_seat(transition))
                    .map(|transition| (transition, self.transition_name(transition)))
            })
            .or_else(|| self.first_enabled_in(Part::Behind))
    }

    /// [`first_enabled_deep`](Net::first_enabled_deep) of the members
    /// whose turn is in one part of this net's round, in the order they are
    /// tried, this net's own transitions left out: the parts on either side
    /// of this net's own in what the sequential driver's fuse blames.
    fn first_enabled_in(&self, part: Part) -> Option<(TransitionId, String)> {
        self.turns(part)
            .into_iter()
            .find_map(|member| self.member(member)?.first_enabled_deep())
    }

    /// Lifts whatever the inner nets of one token had to tell into this net,
    /// under the place and the token id it has now. A place that is not
    /// nested, or a token that is not there, lifts nothing.
    ///
    /// What waits to be told, the writes a transition function made into a
    /// net its firing carries, is told here to the observers of this net,
    /// and, through a window, to those with [`Inside`](crate::Inside) of
    /// the subnet that holds the token.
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
