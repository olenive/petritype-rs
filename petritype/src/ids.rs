//! Identifiers: erased ids used by events and the read API, and the typed
//! place handle the builder hands back.

use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::sync::atomic::{AtomicU64, Ordering};

/// Identifies one net within this process run.
///
/// Every [`NetBuilder`](crate::NetBuilder) mints one, and every
/// [`PlaceRef`] it hands out carries it. The net compares the stamp before it
/// uses the index, so a handle from another net is caught instead of silently
/// addressing whatever place happens to sit at that index. This matters as
/// soon as two nets are in scope at once, as in composition, where one net is
/// the transition function of a transition in another. A duplicate of a net
/// has an id of its own and the places of its original, so it takes the
/// original's handles, each as a place of its own, and hands out such ones.
///
/// The id is unique within one process run only. It is not stable across
/// runs and means nothing outside the process that minted it.
///
/// It is also the id of an inner net, in a net whose tokens carry nets of
/// their own: [`Event::Nested`](crate::Event::Nested) names the inner net it
/// lifted an event from by its `NetId`, which stays the same while the token
/// moves and its [`TokenId`] does not. So it prints as its bare number and,
/// with the `serde` feature, serialises as one (never deserialises), as an
/// opaque, process-local id to follow a token by, not as something to keep.
///
/// The number is a `u64`, so a process that builds a net a million times a
/// second runs for over half a million years before the counter could wrap and
/// two live nets share an id. A JSON reader that holds numbers as doubles,
/// JavaScript's among them, reads an id exactly up to 2^53, a count no process
/// reaches in practice; above it, two ids that differ in their low bits could
/// read as one. The protocol runner (`petritype-runner`) spells an inner net's
/// id as a decimal string, which every reader keeps exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(transparent))]
pub struct NetId(pub(crate) u64);

/// The source of [`NetId`]s. `Relaxed` is enough: the only requirement is
/// that no two builders get the same number, which `fetch_add` guarantees on
/// its own: nothing else is published through this counter.
static NEXT_NET_ID: AtomicU64 = AtomicU64::new(0);

impl NetId {
    /// Mints the next id. Called once per [`NetBuilder`](crate::NetBuilder).
    pub(crate) fn mint() -> NetId {
        NetId(NEXT_NET_ID.fetch_add(1, Ordering::Relaxed))
    }

    /// A net id from its number. One that this process never minted is of no
    /// net.
    ///
    /// Hidden: for the runner crate, which reads an id off a request.
    #[doc(hidden)]
    pub const fn new(number: u64) -> NetId {
        NetId(number)
    }

    /// The number this id is: what `Display` prints and the `serde` feature
    /// writes.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// The net in which a shape was first declared, by its id: what a handle
/// records, and what a net and every duplicate of it have in
/// common.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Family(pub(crate) NetId);

/// The handles one net takes, each as its own place, transition or arc: those
/// that record a net of its family.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Takes {
    /// The net itself.
    own: NetId,
    /// What the handles it hands out record.
    pub(crate) family: Family,
    /// The net whose builder handed out the handles that its functions
    /// hold: of a net that a template built again, another than its family.
    built: NetId,
}

impl Takes {
    /// Of the net `own`, which its builder made: a family of its own.
    pub(crate) fn of_built(own: NetId) -> Takes {
        Takes {
            own,
            family: Family(own),
            built: own,
        }
    }

    /// Of a copy of the net whose this is, which has its functions, under an id
    /// of its own.
    #[cfg(feature = "serde")]
    pub(crate) fn of_a_copy(self) -> Takes {
        Takes {
            own: NetId::mint(),
            ..self
        }
    }

    /// The net itself.
    #[cfg(feature = "serde")]
    pub(crate) fn own(&self) -> NetId {
        self.own
    }

    /// Takes the handles of `family` too, and hands out such ones: of a net
    /// that declares the same as the nets of that family do.
    #[cfg(feature = "serde")]
    pub(crate) fn join(&mut self, family: Family) {
        self.family = family;
    }

    fn nets(&self) -> impl Iterator<Item = NetId> {
        [self.own, self.family.0, self.built].into_iter()
    }

    /// Whether a handle that records the net `of` is one of them.
    pub(crate) fn has(&self, of: NetId) -> bool {
        self.nets().any(|net| net == of)
    }
}

/// Identifies a place within one [`Net`](crate::Net).
///
/// The id is an index into the net's place list. Ids are never reused, so an
/// id remains valid (or, once topology editing exists, a tombstone) for the
/// life of the net.
///
/// A `PlaceId` carries no [`NetId`]: it is the cheap read-API handle, used by
/// events, guards and inspectors that already know which net they are looking
/// at. The stamped handle is [`PlaceRef`].
///
/// With the `serde` feature it is a bare JSON number, so that a
/// `JsonCommand` and an event log read as data rather than as wrappers.
/// [`NetId`] serialises too, but only one way: it means nothing outside the
/// process that minted it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(transparent))]
pub struct PlaceId(pub(crate) u32);

/// Identifies a transition within one [`Net`](crate::Net).
///
/// Handed out in declaration order by
/// [`NetBuilder::transition`](crate::NetBuilder::transition) and never
/// reused. An id the builder hands out, and one a net gives in its reads
/// and its events, records the net it is of, as a [`PlaceRef`] does: a
/// fire, a launch, a cancel, a switch or a command given a transition of
/// another net, one that is no duplicate of this one nor it of that, is
/// refused with [`NetError::UnknownTransition`](crate::NetError::UnknownTransition), as a
/// place of another net is with
/// [`NetError::NoSuchPlace`](crate::NetError::NoSuchPlace), rather than act
/// on this net's transition of the same index. One made by
/// [`new`](TransitionId::new) or read back from JSON records none, and is
/// judged by its index alone. The record is not part of the id: two ids
/// of one index are equal, hash alike and print alike, `TransitionId(3)`,
/// and with the `serde` feature it is a bare JSON number.
///
/// The record is the low 32 bits of the net's [`NetId`], so that an id is
/// two `u32`s and every error that carries one stays small: two nets whose
/// ids are a multiple of 2^32 apart, which as many nets built in between
/// would take, are not told apart by it, and such an id is judged by its
/// index, as one that records no net is.
#[derive(Clone, Copy)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(transparent))]
pub struct TransitionId(
    pub(crate) u32,
    /// The net it is of: the low 32 bits of its [`NetId`], plus one.
    #[cfg_attr(feature = "serde", serde(skip))]
    pub(crate) Option<std::num::NonZeroU32>,
);

/// By the index alone: the net an id records is no part of it.
impl PartialEq for TransitionId {
    fn eq(&self, other: &TransitionId) -> bool {
        self.0 == other.0
    }
}

impl Eq for TransitionId {}

impl Hash for TransitionId {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

impl PartialOrd for TransitionId {
    fn partial_cmp(&self, other: &TransitionId) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for TransitionId {
    fn cmp(&self, other: &TransitionId) -> std::cmp::Ordering {
        self.0.cmp(&other.0)
    }
}

impl fmt::Debug for TransitionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("TransitionId").field(&self.0).finish()
    }
}

/// Identifies one token within one [`Net`](crate::Net).
///
/// Token ids are handed out in increasing order and never handed out again:
/// a token passed on keeps its id while it stays in its net, and a token
/// removed or used up retires its id for good, so a visualiser can key its
/// own state by `TokenId` without fear of collision. Ids do not give a
/// place's order: a token passed on arrives as the newest, under its id.
///
/// It is the one id a `JsonCommand` speaks in: places and transitions
/// travel by name there, but a token has no name, and its id is what the
/// event log already gave the sender. A bare JSON number with the `serde`
/// feature.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(transparent))]
pub struct TokenId(pub(crate) u64);

/// Identifies one firing within one [`Net`](crate::Net): given when the
/// firing's tokens are taken, carried by its
/// [`Launched`](crate::Event::Launched) and by the
/// [`Landed`](crate::Event::Landed) or [`Failed`](crate::Event::Failed)
/// that ends it, which is how a reader pairs the two.
///
/// Never used twice in one net. A net counts its own firings, and each net
/// inside it has its own count, so the id says which firing only beside the
/// net it belongs to. A net built starts its count at 1. A restored net and a
/// duplicate go on from the highest number the saved or the original net had
/// given: a firing under way as the save was made is not in them, and its
/// number is not given again. A program that replaces a net by a rebuilt one,
/// as a runner does at a reset, carries the count over with
/// [`Net::continue_firing_ids`](crate::Net::continue_firing_ids).
///
/// Opaque: compare ids for equality, never by order or arithmetic, and do
/// not read a count of firings from one. It prints as its bare number and,
/// with the `serde` feature, is one, which is how a wire protocol carries it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(transparent))]
pub struct FiringId(pub(crate) FiringNumber);

/// The number of a firing, kept one higher, so that an `Option<FiringId>`
/// takes no more room than an id: an error that names a firing, or none,
/// stays small. It orders, prints and serialises as the number.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct FiringNumber(std::num::NonZeroU64);

impl FiringNumber {
    const fn of(number: u64) -> FiringNumber {
        match std::num::NonZeroU64::new(number.saturating_add(1)) {
            Some(kept) => FiringNumber(kept),
            None => unreachable!(),
        }
    }

    const fn get(self) -> u64 {
        self.0.get() - 1
    }
}

impl fmt::Debug for FiringNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.get(), f)
    }
}

impl fmt::Display for FiringNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.get(), f)
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for FiringNumber {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_u64(self.get())
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for FiringNumber {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        u64::deserialize(deserializer).map(FiringNumber::of)
    }
}

impl FiringId {
    /// The id a net gives its first firing.
    pub(crate) const FIRST: FiringId = FiringId::new(1);

    /// A firing id from its number: what `Display` prints and a wire
    /// protocol carries. For a mirror of a net in another process.
    ///
    /// A net counts its firings from 1 and reaches neither of the two
    /// greatest numbers, which are one id: `u64::MAX` reads as the number
    /// before it.
    pub const fn new(number: u64) -> FiringId {
        FiringId(FiringNumber::of(number))
    }

    /// The number this id is.
    pub const fn get(self) -> u64 {
        self.0.get()
    }

    /// The id a net gives the firing after this one.
    pub(crate) const fn next(self) -> FiringId {
        FiringId::new(self.get() + 1)
    }
}

/// The ids print as their bare number, the spelling the `serde` feature
/// uses, so a visualiser or a log can say `#7` without going through
/// `Debug`.
macro_rules! display_as_number {
    ($($id:ident),*) => {$(
        impl fmt::Display for $id {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(&self.0, f)
            }
        }
    )*};
}
display_as_number!(NetId, PlaceId, TransitionId, TokenId, FiringId);

/// The ids parse from their bare number, the inverse of `Display` and the
/// spelling a wire protocol uses for a token id (`"17"`).
macro_rules! parse_as_number {
    ($($id:ident : $int:ty),*) => {$(
        impl std::str::FromStr for $id {
            type Err = std::num::ParseIntError;
            fn from_str(s: &str) -> Result<Self, Self::Err> {
                s.parse::<$int>().map($id)
            }
        }
    )*};
}
parse_as_number!(PlaceId: u32, TokenId: u64);

impl std::str::FromStr for TransitionId {
    type Err = std::num::ParseIntError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        s.parse::<u32>().map(TransitionId::new)
    }
}

impl PlaceId {
    /// A place id from its index in the net's place list: the number
    /// `Display` prints and a [`Topology`](crate::Topology) entry carries.
    ///
    /// For a mirror of a net in another process, built from what the net
    /// protocol sends, which numbers the places in topology order. An id
    /// the net never issued is harmless: the read API answers `None`,
    /// `false` or nothing for it, and no typed [`PlaceRef`] can be made from
    /// one.
    pub const fn new(index: u32) -> PlaceId {
        PlaceId(index)
    }

    /// The index this id is.
    pub const fn index(self) -> u32 {
        self.0
    }
}

impl TransitionId {
    /// A transition id from its index in the net's transition list, as
    /// [`PlaceId::new`]. It records no net, so any net judges it by its
    /// index alone.
    pub const fn new(index: u32) -> TransitionId {
        TransitionId(index, None)
    }

    /// The index this id is.
    pub const fn index(self) -> u32 {
        self.0
    }

    /// The id of the transition at `index` of a net of `family`, recording
    /// it.
    pub(crate) const fn of(family: Family, index: usize) -> TransitionId {
        TransitionId(index as u32, std::num::NonZeroU32::new(stamp(family.0)))
    }

    /// Whether this id may name a transition of the net that `takes` says
    /// which handles of: it records one of them, or none.
    pub(crate) fn is_of(self, takes: &Takes) -> bool {
        self.1
            .is_none_or(|of| takes.nets().any(|net| of.get() == stamp(net)))
    }
}

/// What a [`TransitionId`] records of the net `net`: the low 32 bits of its
/// id, plus one, 0 (no record) for the one id in 2^32 that wraps.
const fn stamp(net: NetId) -> u32 {
    (net.0 as u32).wrapping_add(1)
}

impl TokenId {
    /// A token id from its number: what `Display` prints, what the event log
    /// and a wire protocol carry.
    ///
    /// For a mirror of a net in another process, which reads the ids off the
    /// wire of the net protocol. A number the net never issued, or has
    /// retired, is harmless: the read API answers `None` for it.
    pub const fn new(number: u64) -> TokenId {
        TokenId(number)
    }

    /// The number this id is.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// A typed handle to a place, returned by
/// [`NetBuilder::place`](crate::NetBuilder::place).
///
/// `PlaceRef<T>` is what makes wiring mistakes compile errors: the token type
/// travels with the handle, while the net stores tokens erased. It also
/// carries the [`NetId`] of the net whose builder handed it out, so using it
/// on another net is caught rather than misread. A duplicate of that net takes
/// it too, as its own place: a handle means the place of whichever net it is
/// given to.
///
/// The phantom is `fn() -> T` rather than `T` on purpose. `PhantomData<T>`
/// would make the handle behave, for auto traits and drop checking, as if it
/// owned a `T`: a `PlaceRef<Rc<Job>>` would not be `Send`, and deriving
/// `Copy`/`Clone`/`Eq`/`Hash` would add a `T: Copy`/`T: Eq`/... bound. A
/// function-pointer type is `Copy + Send + Sync` whatever its return type is,
/// and it is covariant in `T`, which is the right variance for a handle that
/// only ever *produces* `T`s. For the same reason the trait impls below are
/// written out by hand: `#[derive]` would add `T:` bounds that the handle does
/// not need.
pub struct PlaceRef<T> {
    pub(crate) place: PlaceId,
    pub(crate) net: NetId,
    /// See the type-level comment: never `PhantomData<T>`.
    marker: PhantomData<fn() -> T>,
}

impl<T> PlaceRef<T> {
    /// Wraps a raw id. Only the builder knows that `place` really is a place
    /// of type `T` in the nets of `family`.
    pub(crate) fn new(family: Family, place: PlaceId) -> Self {
        PlaceRef {
            place,
            net: family.0,
            marker: PhantomData,
        }
    }

    /// The erased id of this place, for the read API, events and
    /// [`Net::remove`](crate::Net::remove).
    pub fn id(self) -> PlaceId {
        self.place
    }

    /// The net whose builder handed the handle out, as in
    /// [`Net::id`](crate::Net::id); of a handle that a duplicate gives, the net
    /// first built with that shape.
    pub fn net(self) -> NetId {
        self.net
    }
}

/// A handle to a quantitative place, returned by
/// [`NetBuilder::quantitative_place`](crate::NetBuilder::quantitative_place):
/// a place that holds one number, an `i64` or an `f64` as `Q` says.
///
/// The place holds no tokens, so this is not a [`PlaceRef`]: no arc of
/// tokens and no call that puts, takes or reads tokens can name it, and that
/// is a compile error. [`take`](QuantityRef::take),
/// [`read`](QuantityRef::read), [`survey`](QuantityRef::survey),
/// [`inhibit_from`](QuantityRef::inhibit_from) and [`put`](QuantityRef::put)
/// make the arcs on it, and [`Net::level`](crate::Net::level) reads the place.
/// Like a `PlaceRef` it carries the [`NetId`] of the net that handed it out.
pub struct QuantityRef<Q> {
    pub(crate) place: PlaceId,
    pub(crate) net: NetId,
    marker: PhantomData<fn() -> Q>,
}

impl<Q> QuantityRef<Q> {
    /// Wraps a raw id. Only the builder knows that `place` really is a
    /// quantitative place of `Q` in the net `net`.
    pub(crate) fn new(net: NetId, place: PlaceId) -> Self {
        QuantityRef {
            place,
            net,
            marker: PhantomData,
        }
    }

    /// The erased id of this place, for the read API.
    pub fn id(self) -> PlaceId {
        self.place
    }

    /// The net whose builder handed the handle out, as in
    /// [`Net::id`](crate::Net::id); of a handle that a duplicate gives, the net
    /// first built with that shape.
    pub fn net(self) -> NetId {
        self.net
    }
}

/// What a handle that names its place's type implements whatever that type
/// is.
macro_rules! typed_handle {
    ($handle:ident) => {
        impl<T> Clone for $handle<T> {
            fn clone(&self) -> Self {
                *self
            }
        }

        impl<T> Copy for $handle<T> {}

        impl<T> fmt::Debug for $handle<T> {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_tuple(stringify!($handle))
                    .field(&self.place)
                    .field(&self.net)
                    .field(&std::any::type_name::<T>())
                    .finish()
            }
        }

        /// Two handles are the same handle only if they point at the same
        /// place *of the same net*: the index alone is not an identity,
        /// because every net numbers its places from zero.
        impl<T> PartialEq for $handle<T> {
            fn eq(&self, other: &Self) -> bool {
                self.place == other.place && self.net == other.net
            }
        }

        impl<T> Eq for $handle<T> {}

        impl<T> Hash for $handle<T> {
            fn hash<H: Hasher>(&self, state: &mut H) {
                self.place.hash(state);
                self.net.hash(state);
            }
        }
    };
}
typed_handle!(PlaceRef);
typed_handle!(QuantityRef);

/// A handle to a subnet place, returned by
/// [`NetBuilder::subnet_place`](crate::NetBuilder::subnet_place).
///
/// A subnet place holds a net of its own, a *subnet*, and no tokens, so it
/// is not a [`PlaceRef`]: a [`ReadArc`](crate::ReadArc) made from it reads the whole
/// subnet, and any other arc that names it is a compile error.
/// The net around it reaches the subnet's ports, one typed handle each,
/// through [`NetBuilder::port_of`](crate::NetBuilder::port_of), and says
/// whether the subnet is autonomous with
/// [`NetBuilder::autonomous`](crate::NetBuilder::autonomous), which takes this
/// handle as it takes a `PlaceRef`. Like a `PlaceRef` it carries the
/// [`NetId`] of the net that handed it out.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct SubnetRef {
    pub(crate) place: PlaceId,
    pub(crate) net: NetId,
}

impl SubnetRef {
    /// Wraps a raw id. Only the builder knows that `place` really is a
    /// subnet place of the net `net`.
    pub(crate) fn new(net: NetId, place: PlaceId) -> Self {
        SubnetRef { place, net }
    }

    /// The erased id of the subnet place, for the read API
    /// ([`Net::subnet`](crate::Net::subnet)), events and
    /// [`Net::set_autonomous`](crate::Net::set_autonomous).
    pub fn id(self) -> PlaceId {
        self.place
    }

    /// The net this handle belongs to, as in [`Net::id`](crate::Net::id).
    pub fn net(self) -> NetId {
        self.net
    }
}

impl fmt::Debug for SubnetRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("SubnetRef")
            .field(&self.place)
            .field(&self.net)
            .finish()
    }
}

/// A handle to a group of a net being built, returned by
/// [`NetBuilder::group`](crate::NetBuilder::group).
///
/// A group is a named set of places and transitions of one net that only
/// drawings read. The handle is what puts a node in it:
/// [`NetBuilder::in_group`](crate::NetBuilder::in_group) for a place or a
/// subnet place, and
/// [`TransitionBuilder::group`](crate::TransitionBuilder::group) for a
/// transition. Like a [`PlaceRef`] it is `Copy` and carries the [`NetId`] of
/// the net whose builder handed it out, so a handle from another builder is
/// caught rather than misread.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct GroupRef {
    /// The group's position in the order the groups were declared in.
    pub(crate) group: u32,
    pub(crate) net: NetId,
}

impl GroupRef {
    /// Wraps a position. Only the builder knows that `group` really is a
    /// group of the net `net`.
    pub(crate) fn new(net: NetId, group: u32) -> Self {
        GroupRef { group, net }
    }

    /// The group's position in the order the groups were declared in: the
    /// position of its name in [`Net::groups`](crate::Net::groups).
    pub fn index(self) -> u32 {
        self.group
    }

    /// The net this handle belongs to, as in [`Net::id`](crate::Net::id).
    pub fn net(self) -> NetId {
        self.net
    }
}

impl fmt::Debug for GroupRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("GroupRef")
            .field(&self.group)
            .field(&self.net)
            .finish()
    }
}

/// A handle to a place of a net being built, whatever it holds: a
/// [`PlaceRef`], a [`SubnetRef`] or a [`QuantityRef`]. It is what
/// [`NetBuilder::autonomous`](crate::NetBuilder::autonomous) and
/// [`NetBuilder::in_group`](crate::NetBuilder::in_group) take, since both a
/// place whose tokens carry nets and a subnet place hold nets, and any
/// place may be in a group; and
/// [`NetBuilder::capacity`](crate::NetBuilder::capacity) and
/// [`NetBuilder::minimum`](crate::NetBuilder::minimum), each a
/// [`Number`](PlaceHandle::Number).
///
/// Sealed: the three handles are the only implementations.
pub trait PlaceHandle: crate::sealed::PlaceHandleSealed {
    /// What the place's limits are declared in: a `u32`, a number of tokens,
    /// or at a [quantitative place](crate::NetBuilder::quantitative_place)
    /// the type of its number, `i64` or `f64`.
    type Number: crate::quantity_place::LimitNumber;
}

/// A handle that a [`ReadArc`](crate::ReadArc) is made from: a [`PlaceRef`], of whose
/// place it reads a token, or a [`SubnetRef`], whose whole subnet it reads.
///
/// Sealed: the two handles are the only implementations.
#[diagnostic::on_unimplemented(
    message = "a read arc reads a token of a place or a whole subnet, not `{Self}`",
    label = "names neither a place of tokens nor a subnet place",
    note = "an arc that reads an amount is made from the quantitative place's handle, \
            `vat.read(0.5).named(\"syrup\")`, and added on the transition with `.amount_arc(..)`"
)]
pub trait Readable: crate::sealed::PlaceHandleSealed + Copy + fmt::Debug {
    /// What the arc lends the transition function: the token, or the subnet.
    type Read: Send + Sync + 'static;
}

impl<T> crate::sealed::PlaceHandleSealed for PlaceRef<T> {
    fn handle(&self) -> (PlaceId, NetId) {
        (self.place, self.net)
    }
}

impl<T> PlaceHandle for PlaceRef<T> {
    type Number = u32;
}

impl<T> crate::sealed::PortHandleSealed for PlaceRef<T> {}

impl<T: Send + Sync + 'static> Readable for PlaceRef<T> {
    type Read = T;
}

impl Readable for SubnetRef {
    type Read = crate::Net;
}

impl crate::sealed::PlaceHandleSealed for SubnetRef {
    fn handle(&self) -> (PlaceId, NetId) {
        (self.place, self.net)
    }
}

impl PlaceHandle for SubnetRef {
    type Number = u32;
}

impl<Q: crate::quantity::Quantity> crate::sealed::PlaceHandleSealed for QuantityRef<Q> {
    fn handle(&self) -> (PlaceId, NetId) {
        (self.place, self.net)
    }
}

impl<Q: crate::quantity::Quantity> PlaceHandle for QuantityRef<Q> {
    type Number = Q;
}

impl<Q: crate::quantity::Quantity> crate::sealed::PortHandleSealed for QuantityRef<Q> {}

/// What a method says when it is handed a place from another net.
///
/// Written once because both the builder and the net say it, and because the
/// interesting part is the pair of net ids: an author who sees them knows at
/// once that two nets are in play, which is the actual mistake.
pub(crate) fn foreign_place(method: &str, place: PlaceId, from: NetId, here: NetId) -> String {
    format!(
        "{method}: this handle points at place #{} of net #{}, but this is net #{} \
         (a PlaceRef only works with the net whose builder handed it out, and with its \
         duplicates)",
        place.0, from.0, here.0
    )
}

/// What the builder says when a place or a transition is put in a group
/// from another builder. `node` names it, as `place "Walk Paid"` or
/// `transition "Fund Walk"`: the group's own name is the other builder's to
/// know.
pub(crate) fn foreign_group(method: &str, node: &str, group: GroupRef, here: NetId) -> String {
    format!(
        "{method}: {node} is put in group #{} of net #{}, but this is net #{} \
         (a GroupRef only works with the builder that handed it out)",
        group.group, group.net.0, here.0
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::hash_map::DefaultHasher;
    use std::rc::Rc;

    fn assert_copy_send_sync_debug_eq_hash<T: Copy + Send + Sync + std::fmt::Debug + Eq + Hash>() {}

    fn hash_of<T: Hash>(value: &T) -> u64 {
        let mut hasher = DefaultHasher::new();
        value.hash(&mut hasher);
        hasher.finish()
    }

    #[test]
    fn place_ref_traits_do_not_depend_on_t() {
        // `Rc<u32>` is neither `Send`, `Sync`, `Copy` nor `Eq`; the handle is
        // all of those anyway.
        assert_copy_send_sync_debug_eq_hash::<PlaceRef<Rc<u32>>>();
    }

    #[test]
    fn place_ref_is_copy_in_use() {
        let net = NetId(7);
        let a = PlaceRef::<String>::new(Family(net), PlaceId(3));
        let b = a;
        assert_eq!(a, b);
        assert_eq!(a.id(), PlaceId(3));
        assert_eq!(a.net(), net);
    }

    #[test]
    fn the_same_index_in_two_nets_is_two_handles() {
        let here = PlaceRef::<String>::new(Family(NetId(1)), PlaceId(3));
        let there = PlaceRef::<String>::new(Family(NetId(2)), PlaceId(3));
        assert_ne!(here, there);
        assert_ne!(hash_of(&here), hash_of(&there));
    }

    #[test]
    fn net_ids_are_unique() {
        let a = NetId::mint();
        let b = NetId::mint();
        assert_ne!(a, b);
    }

    #[test]
    fn ids_display_as_their_bare_number() {
        assert_eq!(PlaceId(3).to_string(), "3");
        assert_eq!(TransitionId::new(4).to_string(), "4");
        assert_eq!(format!("#{}", TokenId(7)), "#7");
        assert_eq!(NetId(5).to_string(), "5");
        assert_eq!(NetId(5).get(), 5);
    }

    /// The id is as wide as a `u64`: one past `u32::MAX`
    /// prints and reads back as itself, where a `u32` counter would have
    /// wrapped to an id an earlier net already had.
    #[test]
    fn a_net_id_is_as_wide_as_a_u64() {
        let past_u32 = NetId(u64::from(u32::MAX) + 1);
        assert_eq!(past_u32.get(), 4_294_967_296_u64);
        assert_eq!(past_u32.to_string(), "4294967296");
        assert_ne!(past_u32, NetId(0));
        assert_eq!(NetId(u64::MAX).to_string(), u64::MAX.to_string());
    }
}

#[cfg(test)]
mod firing_id_tests {
    use super::FiringId;

    /// An id for a firing, or none, takes no more room than the id, which
    /// keeps the errors that name one small, and it is still its number.
    #[test]
    fn a_firing_s_id_is_its_number_and_leaves_room_for_none() {
        assert_eq!(size_of::<Option<FiringId>>(), 8);
        for number in [0, 1, 7, u64::MAX - 1] {
            let id = FiringId::new(number);
            assert_eq!(id.get(), number);
            assert_eq!(id.to_string(), number.to_string());
            assert_eq!(format!("{id:?}"), format!("FiringId({number})"));
            #[cfg(feature = "serde")]
            {
                assert_eq!(serde_json::to_value(id).unwrap(), number);
                assert_eq!(
                    serde_json::from_value::<FiringId>(number.into()).unwrap(),
                    id
                );
            }
        }
        assert_eq!(FiringId::new(u64::MAX), FiringId::new(u64::MAX - 1));
        assert_eq!(FiringId::new(8), FiringId::new(7).next());
    }
}
