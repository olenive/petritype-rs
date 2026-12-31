//! Erased token storage and the per-place vtable of monomorphised functions.

use std::any::{Any, TypeId, type_name};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt;
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use crate::clock::SystemTime;
use crate::ids::{NetId, PlaceId, TokenId, TransitionId};
use crate::index::KeyValues;
use crate::keys::KeysVtable;
use crate::nested::NestedVtable;
use crate::net::Net;
use crate::quantity_place::{AnyQuantity, QuantityKind};
#[cfg(feature = "serde")]
use crate::read_back::ReadBack;
use crate::runs_inside::Ahead;
use crate::style::{PlaceStyle, StyleFn};

/// A token as the net stores it: type-erased, behind a pointer that can be
/// shared between threads, and safe to move to another thread with the net.
///
/// Shared so that a transition function on another thread can hold a share
/// of a token while the engine keeps it: a firing holds a share of each
/// token it took, beside the one its place keeps ([`Taken`]), and of each
/// token it reads, which stays in its place's queue, until it lands. So a
/// token in a queue that anything else holds a share of is being read
/// ([`is_read`]). Every path that changes a token where it lies takes
/// exclusive access through [`exclusive`], which a token being read is
/// refused, and each such path passes the token over or refuses the act.
pub(crate) type ErasedToken = Arc<dyn Any + Send + Sync>;

/// Whether a token in a place's queue is being read: a firing in flight
/// holds a share of it. Only the engine's thread makes a share, at a
/// launch, so a token found free stays free until the engine reads it
/// again. Beside every share a transition function's thread holds, the net
/// keeps one of its own until it lands the firing, or finds that thread
/// done with a firing that failed, so a token comes free on the engine's
/// thread alone, at a call on the net, and never as another thread lets go.
pub(crate) fn is_read(token: &ErasedToken) -> bool {
    Arc::strong_count(token) > 1
}

/// Exclusive access to a stored token, to change it where it lies: the
/// nets inside a token stepped, marked or drained in place, and a caller's
/// replace. `None` while a firing reads it, which every caller passes over
/// or refuses.
pub(crate) fn exclusive(token: &mut ErasedToken) -> Option<&mut (dyn Any + Send + Sync)> {
    Arc::get_mut(token)
}

/// A value moved out of its pointer: a parameter's clone, which no one else
/// holds.
///
/// # Panics
///
/// If the token is not a `T`, which the typed handle that chose it rules
/// out, or if anything else holds a share of it, which nothing does: a
/// parameter's clone is made for one firing and handed to its transition
/// function alone.
pub(crate) fn into_value<T: Send + Sync + 'static>(token: ErasedToken) -> T {
    let token = token
        .downcast::<T>()
        .unwrap_or_else(|_| panic!("a token has the type of its place"));
    Arc::into_inner(token).expect("a parameter's clone is its firing's alone")
}

/// A token on its way into a net, owned outright: what a
/// [`Command`](crate::Command) carries and what a JSON decoder makes. It
/// becomes an [`ErasedToken`] where it is stored.
pub(crate) type BoxedToken = Box<dyn Any + Send + Sync>;

/// Erases a batch of typed tokens for storing, keeping their order: what the
/// typed methods on [`Net`](crate::Net) erase on the way in.
pub(crate) fn erase_all<T: Send + Sync + 'static>(
    tokens: impl IntoIterator<Item = T>,
) -> Vec<ErasedToken> {
    tokens
        .into_iter()
        .map(|token| Arc::new(token) as ErasedToken)
        .collect()
}

/// Erases a batch of typed tokens for a [`Command`](crate::Command), keeping
/// their order: what its typed constructors erase on the way to a channel.
pub(crate) fn box_all<T: Send + Sync + 'static>(
    tokens: impl IntoIterator<Item = T>,
) -> Vec<BoxedToken> {
    tokens
        .into_iter()
        .map(|token| Box::new(token) as BoxedToken)
        .collect()
}

/// Tokens on their way in, as the net stores them.
pub(crate) fn store_all(tokens: Vec<BoxedToken>) -> Vec<ErasedToken> {
    tokens.into_iter().map(ErasedToken::from).collect()
}

/// Renders a token for a label. See [`debug_of`].
pub(crate) type DebugFn = fn(&dyn Any) -> String;

/// Deep-copies a token. See [`clone_of`].
pub(crate) type CloneFn = fn(&dyn Any) -> ErasedToken;

/// Serialises a token. See [`to_json_of`].
#[cfg(feature = "serde")]
pub(crate) type ToJsonFn = fn(&dyn Any) -> Result<serde_json::Value, serde_json::Error>;

/// Deserialises a token. See [`from_json_of`].
#[cfg(feature = "serde")]
pub(crate) type FromJsonFn = fn(serde_json::Value) -> Result<BoxedToken, serde_json::Error>;

/// Everything the net knows about a place other than its tokens.
///
/// `PlaceMeta` is a hand-rolled vtable. Instead of requiring the token type to
/// implement some `Token` trait and storing `Box<dyn Token>` per token, the
/// builder, which is the one place where the concrete `T` is still known,
/// instantiates the generic functions below and coerces them to plain `fn`
/// pointers. The cost is one pointer per place, not per token, and the token
/// itself needs no bound beyond what the builder method asked for.
#[derive(Clone)]
pub(crate) struct PlaceMeta {
    /// The name given in the builder; unique within a net.
    pub(crate) name: String,
    /// The name again, for the ways that name the place ([`Stand`](crate::thread_limit::Stand)).
    pub(crate) shared_name: Arc<str>,
    /// `std::any::type_name::<T>()`, for diagnostics and visualisers.
    pub(crate) type_name: &'static str,
    /// `TypeId::of::<T>()`, for the one runtime type check on the erased
    /// insertion path.
    pub(crate) type_id: TypeId,
    /// `debug_of::<T>`.
    pub(crate) debug: DebugFn,
    /// `clone_of::<T>`, or `None` for a place created with
    /// [`NetBuilder::place_no_clone`](crate::NetBuilder::place_no_clone).
    ///
    /// It is called by [`Net::snapshot`](crate::Net::snapshot), which is
    /// refused outright
    /// when any place lacks it
    /// ([`NetError::NoClonePlace`](crate::NetError::NoClonePlace)), except a
    /// nested place under the `serde` feature, whose tokens it duplicates.
    pub(crate) clone: Option<CloneFn>,
    /// `to_json_of::<T>`, `Some` only for a place marked
    /// [`serializable`](crate::NetBuilder::serializable).
    #[cfg(feature = "serde")]
    pub(crate) to_json: Option<ToJsonFn>,
    /// `to_saved_json_of::<T>`, beside `to_json`: what a save writes, which
    /// reads back as the token.
    #[cfg(feature = "serde")]
    pub(crate) to_saved_json: Option<ToJsonFn>,
    /// `from_json_of::<T>`, `Some` only for a place marked
    /// [`serializable`](crate::NetBuilder::serializable). It is what
    /// [`Command::from_json`](crate::Command::from_json) decodes a wire
    /// token with.
    #[cfg(feature = "serde")]
    pub(crate) from_json: Option<FromJsonFn>,
    /// `T::nets` and `T::nets_mut`, `Some` only for a place declared with
    /// [`place_nested`](crate::NetBuilder::place_nested): what lets the
    /// engine find, step and drain the inner nets of a token whose type it
    /// has forgotten (DESIGN §6.6). Such a place is also a no-clone place,
    /// so `clone` is `None` beside it; with the `serde` feature the vtable
    /// carries `T::duplicate` instead, which is what
    /// [`Net::snapshot`](crate::Net::snapshot) copies its tokens with.
    pub(crate) nested: Option<NestedVtable>,
    /// Whether the nets this place holds are autonomous, true until
    /// [`NetBuilder::autonomous`](crate::NetBuilder::autonomous) or
    /// [`Net::set_autonomous`](crate::Net::set_autonomous) says otherwise.
    /// Read only for a place that [holds nets](PlaceMeta::holds_nets).
    pub(crate) autonomous: bool,
    /// The keys declared with [`NetBuilder::key`](crate::NetBuilder::key),
    /// or `None` for a place whose tokens have no keys (DESIGN §8.3).
    /// Unlike the entries above it holds closures, in an `Arc`, so cloning
    /// the metadata shares it.
    pub(crate) keys: Option<std::sync::Arc<KeysVtable>>,
    /// The keys a state of the net lists for the place where the filter of an arc
    /// of the net on the place reads one of the library's; `None` for any other
    /// place, whose state lists those it declares.
    pub(crate) shows_net_keys: Option<Arc<crate::keys::ShowsNetKeys>>,
    /// The function declared with
    /// [`NetBuilder::style`](crate::NetBuilder::style) (or
    /// [`styled`](crate::NetBuilder::styled)) that gives each token its
    /// [`Style`](crate::style::Style), or `None` for a place whose tokens
    /// have none. A closure in an `Arc`, as `keys` is.
    pub(crate) style: Option<StyleFn>,
    /// The rule declared with
    /// [`NetBuilder::place_style`](crate::NetBuilder::place_style) for
    /// drawing the place itself, or `None`.
    pub(crate) place_style: Option<PlaceStyle>,
    /// Whether the place is a subnet place
    /// ([`NetBuilder::subnet_place`](crate::NetBuilder::subnet_place)): it
    /// holds a subnet in its slot and no tokens of its own.
    pub(crate) subnet: bool,
    /// For the place that stands in this net for a port of one of its
    /// subnet places, where the port is. `None` for every other place. See
    /// [`Window`].
    pub(crate) window: Option<Window>,
    /// Whether the place was marked a port of this net with
    /// [`NetBuilder::port`](crate::NetBuilder::port), for a net around it to
    /// reach it through.
    pub(crate) port: bool,
    /// The position, in the net's declared order of groups, of the group
    /// [`NetBuilder::in_group`](crate::NetBuilder::in_group) put the place
    /// in, or `None` for a place in no group. Only drawings read it. A
    /// window is in none, whatever group its port is in inside the subnet.
    pub(crate) group: Option<u32>,
    /// The most tokens the place may hold, counted over every outcome of
    /// the firings in flight ([`NetBuilder::capacity`](crate::NetBuilder::capacity)),
    /// or `None` for a place with no limit. A window has its port's.
    pub(crate) capacity: Option<u32>,
    /// The fewest tokens a token may leave behind in the place
    /// ([`NetBuilder::minimum`](crate::NetBuilder::minimum)): 0 unless
    /// declared. A window has its port's.
    pub(crate) minimum: u32,
    /// Which number the place holds in place of tokens, for a quantitative
    /// place ([`NetBuilder::quantitative_place`](crate::NetBuilder::quantitative_place));
    /// `None` for every other. Its limits are kept with its number, in its
    /// slot, and not in the two fields above. A window has its port's.
    pub(crate) quantity: Option<QuantityKind>,
}

impl PlaceMeta {
    /// The metadata of a place that declares nothing beyond its name and
    /// holds no tokens: `type_name` and `type_id` are stand-ins.
    pub(crate) fn new(name: String, type_name: &'static str, type_id: TypeId) -> PlaceMeta {
        PlaceMeta {
            shared_name: Arc::from(name.as_str()),
            name,
            type_name,
            type_id,
            debug: |_| String::new(),
            clone: None,
            #[cfg(feature = "serde")]
            to_json: None,
            #[cfg(feature = "serde")]
            to_saved_json: None,
            #[cfg(feature = "serde")]
            from_json: None,
            nested: None,
            autonomous: true,
            keys: None,
            shows_net_keys: None,
            style: None,
            place_style: None,
            subnet: false,
            window: None,
            port: false,
            group: None,
            capacity: None,
            minimum: 0,
            quantity: None,
        }
    }

    /// Whether the place holds nets of this net's own, which are autonomous
    /// or driven: a place declared with
    /// [`place_nested`](crate::NetBuilder::place_nested), whose tokens carry
    /// nets of their own, or a subnet place. A window is neither: the nets
    /// in its port's tokens have their turns in its subnet, as the port says.
    pub(crate) fn holds_nets(&self) -> bool {
        (self.nested.is_some() || self.subnet) && self.window.is_none()
    }
}

/// Where the tokens of a *window* live: the place a net has for each port of
/// each of its subnet places.
///
/// A window is a real place of the net around the subnet, with its own
/// [`PlaceId`] there, the port's name and a copy of the port's metadata, so
/// that arcs, guards, the read API and external input name it as any other
/// place. Its own queue stays empty: every function that touches a place's
/// tokens finds the port's queue in the subnet through this, along with the
/// subnet's key index and token counter, so that the port has one queue and
/// one set of ids whichever net looks at it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Window {
    /// The subnet place, in the net around the subnet.
    pub(crate) subnet: PlaceId,
    /// The port, as a place of the subnet.
    pub(crate) port: PlaceId,
}

/// What a subnet place holds: the subnet, and which of the outer net's
/// transitions reach it through its ports.
pub(crate) struct Subnet {
    /// The subnet itself, for the outer net's whole life, as the one token of a place
    /// of nets: what a read arc that names the whole subnet finds
    /// (`rules/nets-inside-nets.md` 5), so that it is searched for, filtered, lent and
    /// held as a token that carries a net is. It is among no net's places, and nothing
    /// but such an arc finds it there.
    seat: PlaceSlot,
    /// Every transition of the outer net with an arc on one of this
    /// subnet's windows, or that reads the whole subnet, in declaration order:
    /// while one of them is in flight the subnet takes no turn and cannot be
    /// entered.
    pub(crate) through: Vec<TransitionId>,
    /// Those that read the whole subnet, in declaration order.
    pub(crate) whole: Vec<TransitionId>,
    /// Where there is one of these, those that take from a port of the subnet or put
    /// into one, in declaration order.
    pub(crate) changed_by: Vec<TransitionId>,
    /// Each token that a firing which has ended took from a port of the subnet, and that
    /// goes back there once nothing reads the subnet whole any more, by the place the outer
    /// net has for the port ([`Net::put_back_what_waits`]).
    pub(crate) goes_back: Vec<(PlaceId, TokenId)>,
}

/// The id of the subnet of the subnet place `place` as the token of its seat
/// ([`Subnet`]). A net mints its ids from the lowest up, so no token of it has this
/// one.
pub(crate) fn whole_subnet(place: PlaceId) -> TokenId {
    TokenId(u64::MAX - u64::from(place.0))
}

/// Whether `token` is the id of a subnet that a read arc reads whole
/// ([`whole_subnet`]), which no event and no list of a firing's tokens names.
pub(crate) fn is_whole_subnet(token: TokenId) -> bool {
    token.0 >= u64::MAX - u64::from(u32::MAX)
}

const SEATED: &str = "a subnet place holds its subnet";

impl Subnet {
    /// `net` as the subnet of the subnet place `place`, called `name`, with no
    /// transition that reaches it yet.
    pub(crate) fn new(place: PlaceId, name: &str, net: Net) -> Subnet {
        let meta = PlaceMeta {
            nested: Some(NestedVtable::of::<Net>()),
            ..PlaceMeta::new(name.to_owned(), type_name::<Net>(), TypeId::of::<Net>())
        };
        let mut seat = PlaceSlot::new(meta, None);
        seat.tokens
            .push_back(whole_subnet(place), Arc::new(net), None);
        Subnet {
            seat,
            through: Vec::new(),
            whole: Vec::new(),
            changed_by: Vec::new(),
            goes_back: Vec::new(),
        }
    }

    /// This subnet place's as a copy of its net has it, with `net` in it.
    #[cfg(feature = "serde")]
    pub(crate) fn of_a_copy(&self, net: Net) -> Subnet {
        let (token, _) = self.seat.tokens[0];
        let mut seat = PlaceSlot::new(self.seat.meta.clone(), None);
        seat.tokens.push_back(token, Arc::new(net), None);
        Subnet {
            seat,
            through: self.through.clone(),
            whole: self.whole.clone(),
            changed_by: self.changed_by.clone(),
            goes_back: Vec::new(),
        }
    }

    /// Whether a firing that reads the whole subnet, or a function or a loan of one that
    /// has ended, holds a share of it.
    pub(crate) fn is_shared(&self) -> bool {
        is_read(&self.seat.tokens[0].1)
    }

    /// The subnet, to read.
    pub(crate) fn net(&self) -> &Net {
        let (_, net) = &self.seat.tokens[0];
        (**net).downcast_ref().expect(SEATED)
    }

    /// The subnet, to change: `None` while a firing that reads it whole, or a function
    /// or a loan of one that has ended, holds a share of it.
    pub(crate) fn net_mut(&mut self) -> Option<&mut Net> {
        let net = exclusive(self.seat.tokens.value_mut(0))?;
        Some(net.downcast_mut().expect(SEATED))
    }
}

impl fmt::Debug for PlaceMeta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlaceMeta")
            .field("name", &self.name)
            .field("type_name", &self.type_name)
            .field(
                "keys",
                &self
                    .keys
                    .as_ref()
                    .map(|keys| &keys.names[..])
                    .unwrap_or(&[]),
            )
            .field("styled", &self.style.is_some())
            .field("place_style", &self.place_style)
            .field("subnet", &self.subnet)
            .field("window", &self.window)
            .field("port", &self.port)
            .field("group", &self.group)
            .field("capacity", &self.capacity)
            .field("minimum", &self.minimum)
            .field("quantity", &self.quantity)
            .finish_non_exhaustive()
    }
}

/// One place: its metadata and its tokens, oldest first.
pub(crate) struct PlaceSlot {
    pub(crate) meta: PlaceMeta,
    /// The tokens free to arcs, counts and queries, in order of arrival,
    /// oldest first. Always empty for a subnet place and for a window.
    pub(crate) tokens: Queue,
    /// The tokens firings in flight took from this place, in id order, to
    /// be found by id: out of the queue, so that no arc, count or query sees
    /// them, and kept here until their firing lands, or fails and puts them
    /// back.
    pub(crate) taken: Vec<Taken>,
    /// The room the firings reserved or in flight hold here for the tokens
    /// they may produce, beyond the tokens each of them has out of this
    /// place: kept only in a place with a capacity, 0 in every other.
    /// Behind an atomic, since a firing that reads a whole subnet gives back the room it
    /// holds at a port of it before the subnet may change ([`Subnet`]).
    pub(crate) coming: AtomicU32,
    /// The subnet of a subnet place, boxed so that every other place pays
    /// one pointer for it; `None` for every other place.
    pub(crate) subnet: Option<Box<Subnet>>,
    /// What a quantitative place declares and holds, boxed as `subnet` is;
    /// `None` for every other place, a window among them.
    pub(crate) quantity: Option<Box<AnyQuantity>>,
}

/// A token a firing in flight took, as its place keeps it.
pub(crate) struct Taken {
    /// Its id.
    pub(crate) token: TokenId,
    /// When it arrived in the place, which is where it goes back to.
    pub(crate) arrival: Arrival,
    /// The place's share of it.
    pub(crate) value: ErasedToken,
    /// Its key values, kept beside it in its place and taken with it, which
    /// it is indexed by again if it comes back.
    pub(crate) keys: KeptKeys,
}

/// What a place keeps of a token's keys beside it.
pub(crate) enum KeptKeys {
    /// Its key values, as they were last worked out: `None` for a place that
    /// declares no keys, and for a token whose keys could not be worked out
    /// again after a net it carries changed, which rests without keys until
    /// a later change gives it lawful ones (`rules/nets-and-tokens.md` 12).
    Known(Option<KeyValues>),
    /// A net the token carries changed in the call under way, and its keys
    /// are to be worked out again (rule 9): by the first read of them, or
    /// else as the call ends ([`Net::one_call`]).
    Stale(Box<StaleKeys>),
}

/// Keys to be worked out again, asked for once, whoever reads them first:
/// a reading takes a net by a shared borrow.
pub(crate) struct StaleKeys {
    /// The net that holds the place, and the place there, which a key that
    /// fails names.
    net: NetId,
    place: PlaceId,
    worked: OnceLock<Result<Option<KeyValues>, Box<crate::KeyRefused>>>,
    /// Whether the failure of one that failed was handed on, to be told.
    told: AtomicBool,
}

impl KeptKeys {
    /// Keys to be worked out again, of a token of `place`, a place of `net`.
    pub(crate) fn stale(net: NetId, place: PlaceId) -> KeptKeys {
        KeptKeys::Stale(Box::new(StaleKeys {
            net,
            place,
            worked: OnceLock::new(),
            told: AtomicBool::new(false),
        }))
    }

    pub(crate) fn is_stale(&self) -> bool {
        matches!(self, KeptKeys::Stale(_))
    }

    /// Whether they are to be worked out again and nothing has read them
    /// since.
    pub(crate) fn is_unread(&self) -> bool {
        matches!(self, KeptKeys::Stale(stale) if stale.worked.get().is_none())
    }

    /// The key values the index holds the token by: `None` too for keys to
    /// be worked out again, which are in no posting.
    pub(crate) fn indexed(&self) -> Option<&KeyValues> {
        match self {
            KeptKeys::Known(values) => values.as_ref(),
            KeptKeys::Stale(_) => None,
        }
    }

    /// The key values of the token `token`, `value`, of the place `meta`
    /// describes, worked out now where they are to be: `None` for a place
    /// that declares none, and for a token without lawful ones.
    pub(crate) fn read(
        &self,
        meta: &PlaceMeta,
        token: TokenId,
        value: &ErasedToken,
    ) -> Option<&KeyValues> {
        match self {
            KeptKeys::Known(values) => values.as_ref(),
            KeptKeys::Stale(stale) => stale
                .worked
                .get_or_init(|| {
                    crate::net::checked_keys(stale.net, stale.place, meta, &**value).map_err(
                        |mut refused| {
                            refused.token = Some(token);
                            refused
                        },
                    )
                })
                .as_ref()
                .ok()?
                .as_ref(),
        }
    }

    /// The key values, where they are known or a read worked them out;
    /// nothing is asked.
    pub(crate) fn worked_out(&self) -> Option<&KeyValues> {
        match self {
            KeptKeys::Known(values) => values.as_ref(),
            KeptKeys::Stale(stale) => stale.worked.get()?.as_ref().ok()?.as_ref(),
        }
    }

    /// What keys to be worked out again came to, once they were: their
    /// values, `None` for a token whose keys failed, which rests without
    /// keys. `None` while nothing has worked them out, and for keys known.
    pub(crate) fn settled(&self) -> Option<Option<KeyValues>> {
        let KeptKeys::Stale(stale) = self else {
            return None;
        };
        Some(stale.worked.get()?.as_ref().ok().cloned().flatten())
    }

    /// What a key failed with as a read worked the keys out, handed on once.
    pub(crate) fn untold_failure(&self) -> Option<crate::KeyRefused> {
        let KeptKeys::Stale(stale) = self else {
            return None;
        };
        let refused = stale.worked.get()?.as_ref().err()?;
        (!stale.told.swap(true, Ordering::Relaxed)).then(|| (**refused).clone())
    }

    /// Whether [`untold_failure`](KeptKeys::untold_failure) would hand one
    /// on: a look, after which it is still to be told.
    pub(crate) fn has_untold_failure(&self) -> bool {
        matches!(self, KeptKeys::Stale(stale)
            if stale.worked.get().is_some_and(Result::is_err)
                && !stale.told.load(Ordering::Relaxed))
    }
}

impl Taken {
    /// Its key values, for the place `meta` describes, as
    /// [`KeptKeys::read`] reads them.
    pub(crate) fn read_keys(&self, meta: &PlaceMeta) -> Option<&KeyValues> {
        self.keys.read(meta, self.token, &self.value)
    }
}

impl PlaceSlot {
    /// An empty place with this metadata.
    pub(crate) fn new(meta: PlaceMeta, subnet: Option<Box<Subnet>>) -> PlaceSlot {
        PlaceSlot {
            meta,
            tokens: Queue::default(),
            taken: Vec::new(),
            coming: AtomicU32::new(0),
            subnet,
            quantity: None,
        }
    }

    /// The subnet of a subnet place, to change; `None` for any other place, and while a
    /// firing reads it whole ([`Subnet::net_mut`]).
    pub(crate) fn subnet_net_mut(&mut self) -> Option<&mut Net> {
        self.subnet.as_deref_mut()?.net_mut()
    }

    /// This place as an arc on it finds it: itself, or for a subnet place, whose whole
    /// subnet a read arc reads, the seat of the subnet ([`Subnet`]).
    pub(crate) fn as_read(&self) -> &PlaceSlot {
        self.subnet.as_deref().map_or(self, |subnet| &subnet.seat)
    }

    /// Says whether the nets the place holds are autonomous.
    pub(crate) fn set_autonomous(&mut self, autonomous: bool) {
        self.meta.autonomous = autonomous;
        if let Some(subnet) = self.subnet.as_deref_mut() {
            subnet.seat.meta.autonomous = autonomous;
        }
    }

    /// What the place holds against its capacity: the tokens present, out
    /// with a firing, and coming.
    pub(crate) fn holding(&self) -> crate::limits::Holding {
        let present = count_u32(self.tokens.len());
        let out = count_u32(self.taken.len());
        let coming = self.coming();
        let held = present.saturating_add(out).saturating_add(coming);
        crate::limits::Holding {
            present,
            out,
            coming,
            held,
            room: self
                .meta
                .capacity
                .map(|capacity| capacity.saturating_sub(held)),
        }
    }

    /// The room that is [`coming`](PlaceSlot::coming).
    pub(crate) fn coming(&self) -> u32 {
        self.coming.load(Ordering::Relaxed)
    }

    /// The room left under its capacity, `None` for a place with none.
    pub(crate) fn room(&self) -> Option<u32> {
        self.holding().room
    }

    /// The key values of the token at `at`, as they are kept beside it, worked
    /// out now only where a net it carries changed in the call under way and
    /// nothing read them since: `None` for a place that declares no keys, for
    /// a token that rests without them, and for no such position.
    pub(crate) fn keys_at(&self, at: usize) -> Option<&KeyValues> {
        let (token, value) = self.tokens.get(at)?;
        self.tokens.kept_at(at)?.read(&self.meta, *token, value)
    }

    /// The index of `token` in this place, or `None` if it holds no such
    /// token.
    pub(crate) fn position(&self, token: TokenId) -> Option<usize> {
        self.tokens.position(token)
    }

    /// Keeps a token a firing took, out of the queue.
    pub(crate) fn keep_taken(&mut self, taken: Taken) {
        let at = self.taken.partition_point(|each| each.token < taken.token);
        self.taken.insert(at, taken);
    }

    /// The entry of a token a firing took, out of the place's keeping.
    ///
    /// # Panics
    ///
    /// If the place keeps no such token: a firing finds what it took where
    /// it left it, since nothing else moves a taken token.
    pub(crate) fn release_taken(&mut self, token: TokenId) -> Taken {
        let at = self
            .taken
            .binary_search_by_key(&token, |each| each.token)
            .expect("a place keeps the tokens a firing in flight took");
        self.taken.remove(at)
    }

    /// Puts a token a firing took back where it stood among the tokens
    /// here, with its key values: a failed firing's, or one passed on back.
    pub(crate) fn put_back(&mut self, taken: Taken) {
        self.tokens
            .put_back(taken.token, taken.value, taken.arrival, taken.keys);
    }

    /// A deep copy of this place (the same tokens under the same ids), or
    /// `None` for a place declared with
    /// [`place_no_clone`](crate::NetBuilder::place_no_clone), which recorded
    /// no cloner.
    ///
    /// This is what [`Net::snapshot`](crate::Net::snapshot) is built from,
    /// and the `None` is the whole of
    /// [`NetError::NoClonePlace`](crate::NetError::NoClonePlace), but for a
    /// nested place under the `serde` feature, which the snapshot duplicates token
    /// by token instead. The [`PlaceMeta`] comes along, so a copied place
    /// answers the read API (labels, JSON, counts) exactly as the original
    /// does.
    pub(crate) fn try_clone(&self) -> Option<PlaceSlot> {
        let clone = self.meta.clone?;
        Some(PlaceSlot {
            // Spelled out: `meta.clone` is the cloner *of a token*, and
            // `meta.clone()` would be the metadata's own `Clone`, which is
            // what is wanted here but reads like a typo.
            meta: Clone::clone(&self.meta),
            tokens: self.tokens.copied(&self.meta, clone),
            // A copy reads the marking as it stands, without the tokens
            // firings in flight took or the room they hold.
            taken: Vec::new(),
            coming: AtomicU32::new(0),
            // A subnet place records no cloner, so it never gets this far.
            subnet: None,
            // Nor does a quantitative place.
            quantity: None,
        })
    }
}

/// A count of tokens as a `u32`, the most a place's limits speak of.
pub(crate) fn count_u32(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

/// When a token arrived in its place, counted per place: the order a place
/// keeps its tokens in, oldest first. A token passed on keeps its id and
/// arrives as the newest in its new place, so ids do not give this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Arrival(pub(crate) u64);

/// A place's free tokens as `(id, token)`, in order of arrival, oldest
/// first, each with when it arrived and its key values.
///
/// It reads as the queue it keeps (`Deref`), and is changed only through
/// its own methods, which keep each token's arrival and key values beside
/// it: a token joins at the back as the newest, and one a failed firing
/// took goes back where its arrival puts it. A token is found by id through
/// its arrival, by binary search.
#[derive(Default)]
pub(crate) struct Queue {
    tokens: VecDeque<(TokenId, ErasedToken)>,
    /// Beside each token in `tokens`, at the same position, when it arrived:
    /// in order, so that a token is found by its arrival with no look at the
    /// others' ids.
    order: VecDeque<Arrival>,
    /// Beside each token in `tokens`, at the same position, the values of
    /// its place's keys: worked out as it landed, and again when a net it
    /// carries changed (`rules/nets-and-tokens.md` 9), so that every reader
    /// reads them here.
    keys: VecDeque<KeptKeys>,
    /// The arrivals of the tokens whose keys are to be worked out again
    /// ([`KeptKeys::Stale`]), which are in no posting of the index: a search
    /// of the index reads them beside it.
    stale: BTreeSet<Arrival>,
    /// When each token in `tokens` arrived, by id.
    arrivals: HashMap<TokenId, Arrival>,
    /// The arrival the next token to join is given. Never wound back, so a
    /// token a firing in flight took, which keeps its arrival, goes back
    /// before every token that joined since.
    next: u64,
    /// Which tokens' nets may have changed, in a place that holds nets
    /// ([`Awake`]); `None` in any other, and in a copy, where every token
    /// is looked at.
    awake: Option<Box<Mutex<Awake>>>,
}

/// What a look at the nets of a place's tokens is for: each notes for
/// itself which it need not come to again ([`Awake`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Look {
    /// The firings under way and the functions abandoned there
    /// ([`Net::summary`]).
    Summary,
    /// What is enabled or can launch there, and when that is asked again
    /// ([`Net::readiness`]).
    Readiness,
}

/// The tokens of a place whose nets a look must come to, by arrival: each
/// that arrived, or whose value was open to change, since a look last found
/// that its nets have nothing to tell. The rest are at *rest*, and are
/// passed over without being looked at.
///
/// A net in a token in a queue changes only through exclusive access to the
/// token, which the queue alone gives out ([`Queue::value_mut`],
/// [`Queue::get_mut`]), so waking the token there misses no change, whoever
/// makes it and whatever it tells of it. A token a firing took is not in
/// the queue and is always looked at.
#[derive(Debug, Default)]
struct Awake {
    summary: BTreeSet<Arrival>,
    readiness: BTreeSet<Arrival>,
    /// Each token that came, left or was open to change since
    /// [`Net::carriers_reached`] last asked; `None` until it first does, so
    /// that a net nobody asks it of keeps nothing, and once so many are kept
    /// that a look at every token costs no more.
    reached: Option<HashSet<TokenId>>,
    /// What is first due in the nets of each token; `None` until first asked
    /// ([`Queue::ahead`]), so that a place nobody asks it of keeps
    /// nothing.
    due: Option<FirstDue>,
}

/// What a place keeps of the first instant at which something is due in the
/// nets of each of its tokens, those that arrived so.
#[derive(Debug, Default)]
struct FirstDue {
    /// Those to be looked at again: each that arrived, or was open to change,
    /// since a look, and each of which the last look says that what is due may
    /// be another with no change of it.
    awake: BTreeSet<Arrival>,
    /// The others with something due, by its first instant.
    by_instant: BTreeSet<(SystemTime, Arrival)>,
    /// The same instants, by token.
    at: BTreeMap<Arrival, SystemTime>,
}

impl FirstDue {
    /// Forgets what is due in the nets of the token that arrived so.
    fn forget(&mut self, arrival: Arrival) {
        if let Some(at) = self.at.remove(&arrival) {
            self.by_instant.remove(&(at, arrival));
        }
    }

    /// Keeps that `due` is first due in them, until they change.
    fn keep(&mut self, arrival: Arrival, due: Option<SystemTime>) {
        self.forget(arrival);
        self.awake.remove(&arrival);
        if let Some(due) = due {
            self.at.insert(arrival, due);
            self.by_instant.insert((due, arrival));
        }
    }
}

impl Awake {
    fn of(&mut self, look: Look) -> &mut BTreeSet<Arrival> {
        match look {
            Look::Summary => &mut self.summary,
            Look::Readiness => &mut self.readiness,
        }
    }

    fn each(&mut self) -> [&mut BTreeSet<Arrival>; 2] {
        [&mut self.summary, &mut self.readiness]
    }
}

/// Why a token in a queue always has an arrival.
const ARRIVED: &str = "every token in a queue has its arrival";

/// A token taken out of its queue.
pub(crate) struct Removed {
    /// Its id.
    pub(crate) token: TokenId,
    /// Its value.
    pub(crate) value: ErasedToken,
    /// When it arrived in the place.
    pub(crate) arrival: Arrival,
    /// The keys kept beside it ([`Queue::kept_at`]).
    pub(crate) keys: KeptKeys,
}

impl Queue {
    /// Has this empty queue, of a place whose tokens carry nets, know which
    /// of them a look must come to ([`Awake`]).
    pub(crate) fn carries_nets(&mut self) {
        debug_assert!(
            self.tokens.is_empty(),
            "a place holds no token as it is declared"
        );
        self.awake = Some(Box::default());
    }

    fn awake(&self) -> Option<MutexGuard<'_, Awake>> {
        let awake = self.awake.as_deref()?;
        Some(awake.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn awake_mut(&mut self) -> Option<&mut Awake> {
        let awake = self.awake.as_deref_mut()?;
        Some(awake.get_mut().unwrap_or_else(PoisonError::into_inner))
    }

    /// Notes that the nets of the token that arrived at `arrival` may
    /// change: every look comes to it again.
    fn wake(&mut self, token: TokenId, arrival: Arrival) {
        self.reach(token);
        if let Some(awake) = self.awake_mut() {
            for tokens in awake.each() {
                tokens.insert(arrival);
            }
            if let Some(due) = &mut awake.due {
                due.forget(arrival);
                due.awake.insert(arrival);
            }
        }
    }

    /// Notes `token` for [`reached`](Queue::reached), if it notes any.
    fn reach(&mut self, token: TokenId) {
        let most = 2 * self.tokens.len() + 64;
        if let Some(awake) = self.awake_mut()
            && let Some(reached) = &mut awake.reached
        {
            reached.insert(token);
            if reached.len() > most {
                awake.reached = None;
            }
        }
    }

    /// Each token that came, left or was open to change since the last call,
    /// in no order; `None` where that is not known, at the first call say.
    pub(crate) fn reached(&self) -> Option<HashSet<TokenId>> {
        self.awake()?.reached.replace(HashSet::new())
    }

    /// Whether [`reached`](Queue::reached) would name `token`, or cannot
    /// say.
    pub(crate) fn is_reached(&self, token: TokenId) -> bool {
        self.awake().is_none_or(|awake| {
            awake
                .reached
                .as_ref()
                .is_none_or(|reached| reached.contains(&token))
        })
    }

    /// Forgets that `token` was reached: it was open to change and nothing
    /// in it changed.
    pub(crate) fn left_as_it_was(&self, token: TokenId) {
        if let Some(reached) = self
            .awake()
            .as_mut()
            .and_then(|awake| awake.reached.as_mut())
        {
            reached.remove(&token);
        }
    }

    /// When each token arrived that `look` must come to, oldest first;
    /// `None` where none is known to be at rest and it comes to every one.
    pub(crate) fn to_look_at(&self, look: Look) -> Option<Vec<Arrival>> {
        Some(self.awake()?.of(look).iter().copied().collect())
    }

    /// [`to_look_at`](Queue::to_look_at), for a caller with every look: each
    /// token one of them must come to, once.
    pub(crate) fn to_look_at_for_any(&self) -> Option<Vec<Arrival>> {
        let awake = self.awake()?;
        Some(awake.summary.union(&awake.readiness).copied().collect())
    }

    /// Whether `look` need not come to the token that arrived at `arrival`.
    pub(crate) fn at_rest(&self, look: Look, arrival: Arrival) -> bool {
        self.awake()
            .is_some_and(|mut awake| !awake.of(look).contains(&arrival))
    }

    /// Notes that `look` found that the nets of the token that arrived at
    /// `arrival` have nothing to tell, and will have nothing until one of
    /// them changes: it need not come to it again before then.
    pub(crate) fn rests(&self, look: Look, arrival: Arrival) {
        if let Some(mut awake) = self.awake() {
            awake.of(look).remove(&arrival);
        }
    }

    /// What is ahead in the nets of the tokens here, but of the one that
    /// arrived at `but`, and whether that stays so until one of them changes,
    /// which it never does where a firing is in flight. `look` says both of one
    /// token, and is asked only of those that may have changed since it last
    /// was.
    pub(crate) fn ahead(
        &self,
        but: Option<Arrival>,
        look: &dyn Fn(&ErasedToken) -> (Ahead, bool),
    ) -> (Ahead, bool) {
        // Not held while `look` goes down into the nets.
        let to_look_at: Vec<Arrival> = match self.awake() {
            Some(mut awake) => {
                let due = awake.due.get_or_insert_with(|| FirstDue {
                    awake: self.order.iter().copied().collect(),
                    ..FirstDue::default()
                });
                due.awake.iter().copied().collect()
            }
            None => self.order.iter().copied().collect(),
        };
        let mut all = Ahead::default();
        let mut stay = true;
        let mut kept = Vec::new();
        for arrival in to_look_at {
            if Some(arrival) == but {
                continue;
            }
            let Some(at) = self.find(arrival) else {
                continue;
            };
            let (ahead, stays) = look(&self.tokens[at].1);
            if stays {
                kept.push((arrival, ahead.due));
            }
            all = all.and(ahead);
            stay &= stays;
        }
        if let Some(mut awake) = self.awake()
            && let Some(known) = &mut awake.due
        {
            for (arrival, due) in kept {
                known.keep(arrival, due);
            }
            let soonest = known.by_instant.iter().find(|(_, each)| Some(*each) != but);
            all = all.and(Ahead {
                in_flight: false,
                due: soonest.map(|(at, _)| *at),
            });
        }
        (all, stay)
    }

    /// What is kept as first due in the nets of the token that arrived so,
    /// which nothing has changed since: `None` where nothing is kept of it.
    pub(crate) fn first_due_kept(&self, arrival: Arrival) -> Option<Option<SystemTime>> {
        let awake = self.awake()?;
        let due = awake.due.as_ref()?;
        (!due.awake.contains(&arrival)).then(|| due.at.get(&arrival).copied())
    }

    /// Keeps that `due` is what is first due in the nets of the token that
    /// arrived so: it was open to change, and nothing in it changed.
    pub(crate) fn keep_first_due(&self, arrival: Arrival, due: Option<SystemTime>) {
        if let Some(mut awake) = self.awake()
            && let Some(known) = &mut awake.due
        {
            known.keep(arrival, due);
        }
    }

    /// Forgets what is due in the nets of every token, which start their waits
    /// over.
    pub(crate) fn forget_first_due(&self) {
        if let Some(mut awake) = self.awake() {
            awake.due = None;
        }
    }

    /// Adds a token at the back, as the newest, with its key values, and
    /// gives when it arrived.
    pub(crate) fn push_back(
        &mut self,
        token: TokenId,
        value: ErasedToken,
        keys: Option<KeyValues>,
    ) -> Arrival {
        let arrival = Arrival(self.next);
        self.next += 1;
        self.arrivals.insert(token, arrival);
        self.tokens.push_back((token, value));
        self.order.push_back(arrival);
        self.keys.push_back(KeptKeys::Known(keys));
        self.wake(token, arrival);
        arrival
    }

    /// Puts a token back, with its key values, where `arrival` puts it,
    /// before every token that arrived after it.
    pub(crate) fn put_back(
        &mut self,
        token: TokenId,
        value: ErasedToken,
        arrival: Arrival,
        keys: KeptKeys,
    ) {
        if keys.is_stale() {
            self.stale.insert(arrival);
        }
        let at = self.order.partition_point(|&each| each < arrival);
        self.arrivals.insert(token, arrival);
        self.tokens.insert(at, (token, value));
        self.order.insert(at, arrival);
        self.keys.insert(at, keys);
        self.wake(token, arrival);
    }

    /// Takes the token at `at` out, with when it arrived and its key values.
    pub(crate) fn remove(&mut self, at: usize) -> Option<Removed> {
        let (token, value) = self.tokens.remove(at)?;
        let keys = self
            .keys
            .remove(at)
            .expect("a token has its keys beside it");
        self.order.remove(at);
        let arrival = self.arrivals.remove(&token).expect(ARRIVED);
        self.stale.remove(&arrival);
        self.reach(token);
        if let Some(awake) = self.awake_mut() {
            for tokens in awake.each() {
                tokens.remove(&arrival);
            }
            if let Some(due) = &mut awake.due {
                due.forget(arrival);
                due.awake.remove(&arrival);
            }
        }
        Some(Removed {
            token,
            value,
            arrival,
            keys,
        })
    }

    /// Empties the queue, as a load does, and hands out the tokens that were
    /// there. Arrivals go on from where they were.
    #[cfg(feature = "serde")]
    pub(crate) fn take_all(&mut self) -> impl Iterator<Item = ErasedToken> + use<> {
        self.keys.clear();
        self.order.clear();
        self.stale.clear();
        self.arrivals.clear();
        if let Some(awake) = self.awake_mut() {
            *awake = Awake::default();
        }
        let tokens = std::mem::take(&mut self.tokens);
        tokens.into_iter().map(|(_, value)| value)
    }

    /// What is kept beside the token at `at` of its keys; `None` for no such
    /// position.
    pub(crate) fn kept_at(&self, at: usize) -> Option<&KeptKeys> {
        self.keys.get(at)
    }

    /// Keeps `keys` beside the token at `at`, and hands back what it had.
    ///
    /// # Panics
    ///
    /// If `at` is past the end, as indexing is.
    pub(crate) fn set_keys(&mut self, at: usize, keys: KeptKeys) -> KeptKeys {
        let arrival = self.arrival_at(at);
        if keys.is_stale() {
            self.stale.insert(arrival);
        } else {
            self.stale.remove(&arrival);
        }
        std::mem::replace(&mut self.keys[at], keys)
    }

    /// The arrivals of the tokens whose keys are to be worked out again, in
    /// order.
    pub(crate) fn stale(&self) -> &BTreeSet<Arrival> {
        &self.stale
    }

    /// The token at `at`, its value open to change where it lies.
    pub(crate) fn get_mut(&mut self, at: usize) -> Option<(&TokenId, &mut ErasedToken)> {
        if self.awake.is_some() && at < self.tokens.len() {
            self.wake(self.tokens[at].0, self.arrival_at(at));
        }
        self.tokens
            .get_mut(at)
            .map(|(token, value)| (&*token, value))
    }

    /// The value of the token at `at`, open to change where it lies.
    ///
    /// # Panics
    ///
    /// If `at` is past the end, as indexing is.
    pub(crate) fn value_mut(&mut self, at: usize) -> &mut ErasedToken {
        if self.awake.is_some() {
            self.wake(self.tokens[at].0, self.arrival_at(at));
        }
        &mut self.tokens[at].1
    }

    /// The value of the token at `at`, which [`value_mut`](Queue::value_mut) has
    /// opened to change already and nothing has read since: for the scope that
    /// did, which takes it out for its closure and puts it back.
    ///
    /// # Panics
    ///
    /// If `at` is past the end, as indexing is.
    pub(crate) fn value_open(&mut self, at: usize) -> &mut ErasedToken {
        &mut self.tokens[at].1
    }

    /// Takes that value out, which leaves in the queue one that nothing reads,
    /// until it is put back.
    pub(crate) fn take_open(&mut self, at: usize) -> ErasedToken {
        static NOTHING: OnceLock<ErasedToken> = OnceLock::new();
        let nothing = Arc::clone(NOTHING.get_or_init(|| Arc::new(())));
        std::mem::replace(self.value_open(at), nothing)
    }

    /// Where `token` stands, or `None` if the queue holds no such token.
    pub(crate) fn position(&self, token: TokenId) -> Option<usize> {
        self.find(*self.arrivals.get(&token)?)
    }

    /// Where the token that arrived at `arrival` stands, or `None` if the
    /// queue holds no such token.
    pub(crate) fn find(&self, arrival: Arrival) -> Option<usize> {
        self.order.binary_search(&arrival).ok()
    }

    /// When the token at `at` arrived.
    ///
    /// # Panics
    ///
    /// If `at` is past the end, as indexing is.
    pub(crate) fn arrival_at(&self, at: usize) -> Arrival {
        self.order[at]
    }

    /// A copy: the same tokens, each copied with `clone`, under the same ids
    /// and arrivals, with the same key values, the keys of the place `meta`
    /// describes.
    pub(crate) fn copied(&self, meta: &PlaceMeta, clone: CloneFn) -> Queue {
        Queue {
            tokens: self
                .tokens
                .iter()
                .map(|(id, value)| (*id, clone(&**value)))
                .collect(),
            keys: self
                .tokens
                .iter()
                .zip(&self.keys)
                .map(|((id, value), keys)| KeptKeys::Known(keys.read(meta, *id, value).cloned()))
                .collect(),
            stale: BTreeSet::new(),
            order: self.order.clone(),
            arrivals: self.arrivals.clone(),
            next: self.next,
            awake: None,
        }
    }

    /// Whether every token's arrival and key values are kept and the
    /// tokens are in order of arrival: what the key index's check asks of
    /// each place.
    #[cfg(test)]
    pub(crate) fn in_order(&self) -> bool {
        self.arrivals.len() == self.tokens.len()
            && self.keys.len() == self.tokens.len()
            && self.order.len() == self.tokens.len()
            && self
                .tokens
                .iter()
                .zip(&self.order)
                .all(|((id, _), arrival)| self.arrivals.get(id) == Some(arrival))
            && self.order.iter().is_sorted()
    }
}

impl Deref for Queue {
    type Target = VecDeque<(TokenId, ErasedToken)>;

    fn deref(&self) -> &Self::Target {
        &self.tokens
    }
}

impl<'a> IntoIterator for &'a Queue {
    type Item = &'a (TokenId, ErasedToken);
    type IntoIter = std::collections::vec_deque::Iter<'a, (TokenId, ErasedToken)>;

    fn into_iter(self) -> Self::IntoIter {
        self.tokens.iter()
    }
}

/// A queue of these tokens, oldest first, as they arrive, each with its
/// key values: what a snapshot copies a place into.
impl FromIterator<(TokenId, ErasedToken, Option<KeyValues>)> for Queue {
    fn from_iter<I: IntoIterator<Item = (TokenId, ErasedToken, Option<KeyValues>)>>(
        tokens: I,
    ) -> Queue {
        let mut queue = Queue::default();
        for (token, value, keys) in tokens {
            queue.push_back(token, value, keys);
        }
        queue
    }
}

impl fmt::Debug for PlaceSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut out = f.debug_struct("PlaceSlot");
        out.field("meta", &self.meta)
            .field("count", &self.tokens.len());
        if let Some(subnet) = &self.subnet {
            out.field("subnet", &subnet.net().id());
        }
        if let Some(quantity) = &self.quantity {
            out.field("quantity", quantity);
        }
        out.finish()
    }
}

/// The type id of a subnet place: a type no value outside this crate can
/// have, so that the one type check on the insertion path refuses every
/// token offered to a subnet place.
#[derive(Debug)]
pub(crate) struct SubnetMarker;

/// The type name a subnet place reports, a stand-in in the style of
/// `"<erased>"`: it holds no tokens, so it has no token type to name.
pub(crate) const SUBNET_TYPE_NAME: &str = "<subnet>";

/// `debug_of::<T>` formats an erased token with `T`'s `Debug`.
///
/// The `&dyn Any` argument is always a token of this place's type, so the
/// downcast always succeeds; the fallback string exists so that a bug here
/// shows up in a label rather than as a panic inside a visualiser.
pub(crate) fn debug_of<T: fmt::Debug + 'static>(value: &dyn Any) -> String {
    match value.downcast_ref::<T>() {
        Some(value) => format!("{value:?}"),
        None => format!("<not a {}>", type_name::<T>()),
    }
}

/// `clone_of::<T>` deep-copies an erased token.
///
/// Recorded by [`NetBuilder::place`](crate::NetBuilder::place) and never
/// called unless the author asks for a snapshot.
pub(crate) fn clone_of<T: Clone + Send + Sync + 'static>(value: &dyn Any) -> ErasedToken {
    Arc::new(
        value
            .downcast_ref::<T>()
            .expect("token in a place is always of the place's type")
            .clone(),
    )
}

/// `to_json_of::<T>` renders an erased token as JSON.
///
/// Fallible, because a token may have no JSON form: its `Serialize` may
/// refuse, and a token has none that would be read back as another, one variant
/// of an untagged enum as an earlier one or the text of a `NaN`
/// ([`json_form`](crate::json_form)) as a text. A command takes the error; a
/// reader takes it as [`NoJsonForm`] through [`json_of`]. What reads back as
/// nothing is given: no reader takes it for another token.
#[cfg(feature = "serde")]
pub(crate) fn to_json_of<T>(value: &dyn Any) -> Result<serde_json::Value, serde_json::Error>
where
    T: serde::Serialize + serde::de::DeserializeOwned + 'static,
{
    let Some(value) = value.downcast_ref::<T>() else {
        return Ok(serde_json::Value::Null);
    };
    let (json, texts) = crate::json_form::with_texts(value)?;
    match crate::read_back::token_read_back(value, &json, texts) {
        ReadBack::Another(refused) => Err(refused),
        read_back if texts => read_back.refused().map_or(Ok(json), Err),
        _ => Ok(json),
    }
}

/// `to_saved_json_of::<T>` renders an erased token as a save writes it: as
/// [`to_json_of`] does, where that reads back, and as the token.
///
/// An untagged enum is read as its first variant that takes the JSON, which may
/// be another than the one written (`rules/from-outside.md` 10).
#[cfg(feature = "serde")]
pub(crate) fn to_saved_json_of<T>(value: &dyn Any) -> Result<serde_json::Value, serde_json::Error>
where
    T: serde::Serialize + serde::de::DeserializeOwned + 'static,
{
    let Some(value) = value.downcast_ref::<T>() else {
        return Ok(serde_json::Value::Null);
    };
    let (json, texts) = crate::json_form::with_texts(value)?;
    let read_back = crate::read_back::token_read_back(value, &json, texts);
    read_back.refused().map_or(Ok(json), Err)
}

/// `to_finite_json_of::<T>` renders an erased parameter as JSON, which is
/// finite.
#[cfg(feature = "serde")]
pub(crate) fn to_finite_json_of<T: serde::Serialize + 'static>(
    value: &dyn Any,
) -> Result<serde_json::Value, serde_json::Error> {
    match value.downcast_ref::<T>() {
        Some(value) => crate::json_form::to_finite_json(value),
        None => Ok(serde_json::Value::Null),
    }
}

/// A token as JSON for a reader rather than a save, or why it has
/// none, for [`Net::json`](crate::Net::json) and
/// [`Match::json`](crate::Match::json).
#[cfg(feature = "serde")]
pub(crate) fn json_of(
    to_json: ToJsonFn,
    value: &dyn Any,
) -> Result<serde_json::Value, crate::NoJsonForm> {
    to_json(value).map_err(|error| crate::NoJsonForm {
        message: error.to_string(),
    })
}

/// `from_json_of::<T>` parses a token from JSON, strictly, erasing it again. One
/// of an enum in the form of none of its variants is refused in words that name
/// them ([`enum_form`](crate::enum_form)).
#[cfg(feature = "serde")]
pub(crate) fn from_json_of<T>(value: serde_json::Value) -> Result<BoxedToken, serde_json::Error>
where
    T: serde::Serialize + serde::de::DeserializeOwned + Send + Sync + 'static,
{
    use serde::de::Error as _;
    let kept = crate::enum_form::may_be_in_no_form::<T>(&value);
    match crate::strict::token_from_value::<T>(value) {
        Ok(token) => Ok(Box::new(token)),
        Err(refused) => {
            let words = kept.and_then(|given| crate::enum_form::in_no_form::<T>(&given));
            Err(words.map_or(refused, serde_json::Error::custom))
        }
    }
}

/// `from_finite_json_of::<T>` parses a parameter, which is finite, so.
#[cfg(feature = "serde")]
pub(crate) fn from_finite_json_of<T>(
    value: serde_json::Value,
) -> Result<BoxedToken, serde_json::Error>
where
    T: serde::de::DeserializeOwned + Send + Sync + 'static,
{
    crate::strict::strictly_from_value::<T>(value).map(|value| Box::new(value) as BoxedToken)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_of_uses_the_concrete_type() {
        let token: ErasedToken = Arc::new(vec![1_u8, 2]);
        let debug: DebugFn = debug_of::<Vec<u8>>;
        assert_eq!(debug(&*token), "[1, 2]");
    }

    #[test]
    fn debug_of_does_not_panic_on_the_wrong_type() {
        let token: ErasedToken = Arc::new(7_u32);
        let debug: DebugFn = debug_of::<String>;
        assert!(debug(&*token).starts_with("<not a "));
    }

    /// Exclusive access to a stored token changes it where it lies.
    #[test]
    fn exclusive_access_changes_a_token_no_one_shares() {
        let mut token: ErasedToken = Arc::new(1_u32);
        assert!(!is_read(&token));
        *exclusive(&mut token)
            .expect("no one else holds it")
            .downcast_mut::<u32>()
            .unwrap() += 1;
        assert_eq!(token.downcast_ref::<u32>(), Some(&2));
    }

    /// A token a firing holds a share of is being read, and is refused
    /// exclusive access until the share goes back.
    #[test]
    fn a_shared_token_is_read_and_refused_exclusive_access() {
        let mut token: ErasedToken = Arc::new(1_u32);
        let reader = Arc::clone(&token);
        assert!(is_read(&token));
        assert!(exclusive(&mut token).is_none(), "a share is out");
        drop(reader);
        assert!(!is_read(&token));
        assert!(exclusive(&mut token).is_some(), "the share went back");
    }

    /// A take moves the value out of its pointer, not a copy of it.
    #[test]
    fn into_value_moves_the_value_out() {
        let token: ErasedToken = Arc::new(vec![1_u8, 2, 3]);
        let buffer = token.downcast_ref::<Vec<u8>>().unwrap().as_ptr();
        let value: Vec<u8> = into_value(token);
        assert_eq!(value, [1, 2, 3]);
        assert_eq!(value.as_ptr(), buffer, "the same buffer, moved");
    }

    #[test]
    fn clone_of_round_trips() {
        let token: ErasedToken = Arc::new(String::from("x"));
        let clone: CloneFn = clone_of::<String>;
        let copy = clone(&*token);
        assert_eq!(copy.downcast_ref::<String>().unwrap(), "x");
    }

    /// Every way a token comes into a queue, or is open to change there, has
    /// each look come to it again; one that leaves is come to no more.
    #[test]
    fn a_token_that_comes_or_is_open_to_change_wakes_for_every_look() {
        let mut queue = Queue::default();
        queue.carries_nets();
        let (one, other) = (TokenId(1), TokenId(2));
        let value = || Arc::new(1_u32) as ErasedToken;
        let first = queue.push_back(one, value(), None);
        let second = queue.push_back(other, value(), None);
        let looks = [Look::Summary];
        let awake = |queue: &Queue, expected: &[Arrival], what: &str| {
            for look in looks {
                let found = queue.to_look_at(look).expect("it carries nets");
                assert_eq!(found, expected, "{look:?}: {what}");
                for arrival in found {
                    queue.rests(look, arrival);
                    assert!(queue.at_rest(look, arrival));
                }
                assert_eq!(queue.to_look_at(look).as_deref(), Some(&[][..]));
            }
        };
        awake(&queue, &[first, second], "as they arrive");
        queue.value_mut(1);
        awake(&queue, &[second], "open to change");
        assert!(queue.get_mut(0).is_some());
        awake(&queue, &[first], "open to change with its id");
        let taken = queue.remove(0).expect("the first");
        awake(&queue, &[], "gone at rest");
        queue.put_back(taken.token, taken.value, taken.arrival, taken.keys);
        awake(&queue, &[first], "put back");
        queue.value_mut(0);
        queue.remove(0);
        awake(&queue, &[], "gone awake");

        let mut plain = Queue::default();
        plain.push_back(one, value(), None);
        assert_eq!(plain.to_look_at(Look::Summary), None, "it carries none");
    }

    /// Once asked, a queue names each token that came, left or was open to
    /// change since it was last asked, but those left as they were; past
    /// many times what it holds, it says it does not know, and starts again.
    #[test]
    fn a_queue_names_the_tokens_reached_since_it_was_last_asked() {
        let mut queue = Queue::default();
        queue.carries_nets();
        let value = || Arc::new(1_u32) as ErasedToken;
        let named = |each: &[u64]| Some(each.iter().map(|&id| TokenId(id)).collect());
        queue.push_back(TokenId(1), value(), None);
        assert!(queue.is_reached(TokenId(1)), "it cannot say");
        assert_eq!(queue.reached(), None, "never asked before");
        assert_eq!(queue.reached(), named(&[]));
        queue.push_back(TokenId(2), value(), None);
        queue.push_back(TokenId(3), value(), None);
        assert_eq!(queue.reached(), named(&[2, 3]));
        queue.value_mut(0);
        assert!(queue.is_reached(TokenId(1)) && !queue.is_reached(TokenId(2)));
        let taken = queue.remove(1).expect("the second");
        queue.value_mut(1);
        queue.left_as_it_was(TokenId(3));
        assert_eq!(queue.reached(), named(&[1, 2]));
        queue.put_back(taken.token, taken.value, taken.arrival, taken.keys);
        assert_eq!(queue.reached(), named(&[2]));
        for id in 10..200 {
            queue.push_back(TokenId(id), value(), None);
            queue.remove(3);
        }
        assert_eq!(queue.reached(), None, "too many to be worth naming");
        assert_eq!(queue.reached(), named(&[]));
        assert_eq!(Queue::default().reached(), None, "it carries none");
    }
}
