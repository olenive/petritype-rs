//! What a transition function is handed for a token it takes: a loan,
//! [`Lent`], which it may pass on along an output arc that declares it,
//! [`PassOn`], or into a place of a net it reaches
//! ([`CarriedNet::put_lent`]), or carry its nets on into a new token,
//! [`CarryOn`]; [`Out`] is a token new or passed on, for a result of one
//! type either way.
//!
//! A taken token stays with the engine until its firing lands: it is out
//! of its place as arcs, counts and queries see it, and if the firing fails
//! it is back where it was, with its id. The function is lent it to look
//! at, and says outright if it sends it on as it is:
//!
//! ```
//! use petritype::{Launch, Lent, NetBuilder, TakeArc};
//!
//! let mut b = NetBuilder::new();
//! let inbox = b.place::<String>("Inbox");
//! let long = b.place::<String>("Long");
//! let lengths = b.place::<usize>("Lengths");
//! b.seed(inbox, ["a parcel".to_owned()]);
//! b.transition(
//!     "Measure",
//!     (TakeArc::new(inbox).named("parcel"),),
//!     (long.named("long").passing_on("parcel"), lengths.named("length")),
//!     |parcel: Lent<String>| {
//!         let length = parcel.len();
//!         (parcel.pass_on(), length)
//!     },
//! );
//! let mut net = b.build()?;
//! net.fire_with(None, Launch::WAIT)?;
//! assert_eq!(net.count(long.id()), 1);
//! assert_eq!(net.count(lengths.id()), 1);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

use std::fmt;
use std::marker::PhantomData;
use std::ops::Deref;
use std::sync::Arc;

use crate::carried::CarriedNet;
use crate::ids::{FiringId, NetId};
use crate::nested::Nested;
use crate::net::Net;
use crate::place::ErasedToken;

/// Which taken token a loan is of: the net and the firing that took it, and
/// its position among the tokens that firing took, in arc order. What a
/// [`PassOn`] or a [`CarryOn`] carries to the landing, which checks it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Ticket {
    /// The net that launched the firing.
    pub(crate) net: NetId,
    /// The firing, by its id in that net.
    pub(crate) firing: FiringId,
    /// The token's position among those the firing took.
    pub(crate) token: usize,
}

/// A token a [`TakeArc`](crate::TakeArc) or a [`ResetArc`](crate::ResetArc)
/// took, lent to the transition function: what such an arc hands it, one
/// for a take arc and a list for one that declares a
/// [list](crate::TakeArc::list_of), a list of 1 included, or for all.
///
/// The engine keeps the token while the function runs, so a firing that
/// fails, by an `Err`, a panic or at landing, leaves it where it was, with
/// its id. The function reads it through `Deref`, and may not change it:
/// there is no `&mut T`. It compares as its token does, `colour == "red"`
/// and `count > 3` without `*`. To send it on as it is, the function passes
/// it on ([`pass_on`](Lent::pass_on)) in the result of an output arc, or
/// into a place of a net it reaches ([`CarriedNet::put_lent`]); to send a
/// changed token, it builds a new one, cloning what it keeps of the old. A
/// loan neither passed on nor in a failed firing is used up when the firing
/// lands.
///
/// A token type with interior mutability, a lock or an atomic, can still be
/// changed through `&T`. Doing so is bad practice and at the designer's own
/// risk: the change stays whether the firing lands or fails.
///
/// A token that carries nets ([`place_nested`](crate::NetBuilder::place_nested))
/// is lent with them, to read and to change at the places its arc
/// [reaches](crate::TakeArc::reaching): [`nets`](Lent::nets), each a
/// [`CarriedNet`]. Its own data changes by a new token that carries its nets
/// on: [`carry_on`](Lent::carry_on).
///
/// The lifetime is the function's call: a loan cannot be kept past it.
pub struct Lent<'a, T> {
    value: &'a T,
    ticket: Ticket,
    /// Whether the token was taken from a place declared with
    /// `place_nested`, whose nets the engine lends with it.
    carried: bool,
}

impl<'a, T> Lent<'a, T> {
    /// A share of a token the engine keeps, which carries nets the engine
    /// lends with it when `carried`.
    pub(crate) fn new(value: &'a T, ticket: Ticket, carried: bool) -> Self {
        Lent {
            value,
            ticket,
            carried,
        }
    }

    /// Passes the token on, as it is, to the output arc whose result this
    /// goes in, which declares [`passing_on`](crate::OutputArc::passing_on)
    /// with the name of the arc that took it: one token, an `Option`, a
    /// list or a [`Placement`](crate::Placement); a list of loans is
    /// passed on at once by [`PassOnAll`]. The engine moves the token it kept when
    /// the firing lands. Back to the place it was taken from, the token
    /// keeps the position it had there, since it never left; to another
    /// place of its net it arrives as the newest, and keeps its id while it
    /// stays in its net. Through a port into another net it takes an id of
    /// that net, since ids are per net.
    ///
    /// A loan is passed on once, which the compiler checks: `pass_on` takes
    /// it by value.
    pub fn pass_on(self) -> PassOn<T> {
        PassOn::of(self.ticket)
    }

    /// The ticket that names the token, for a move into a port.
    pub(crate) fn ticket(&self) -> Ticket {
        self.ticket
    }
}

impl<T> Deref for Lent<'_, T> {
    type Target = T;

    fn deref(&self) -> &T {
        self.value
    }
}

/// Why a loan of a token that carries nets has none to lend: the place it
/// was taken from keeps them.
const NOT_CARRIED: &str = "this token's place was not declared with `place_nested`, so the \
                           engine does not lend its nets: declare the place with \
                           `place_nested` for a transition function to reach into them";

impl<T: Nested> Lent<'_, T> {
    /// The nets the token carries, under their names, as
    /// [`Nested::nets`] lists them: each to read, and to change at the places
    /// its arc [reaches](crate::TakeArc::reaching). What a transition
    /// function writes lands with its firing.
    ///
    /// # Panics
    ///
    /// For a token taken from a place not declared with
    /// [`place_nested`](crate::NetBuilder::place_nested), whose nets the
    /// engine does not lend: the function's panic, which fails its firing.
    pub fn nets(&self) -> Vec<(&str, CarriedNet<'_>)> {
        assert!(self.carried, "{NOT_CARRIED}");
        self.value
            .nets()
            .into_iter()
            .enumerate()
            .map(|(at, (name, net))| (name, CarriedNet::new(net, (self.ticket, at))))
            .collect()
    }

    /// Carries the token's nets on into `token`, a new token built round a
    /// stand-in ([`Net::stand_in`]) in the place of each net, to the output
    /// arc whose result this goes in, one that does not
    /// [pass on](crate::OutputArc::passing_on), since the token is new. What
    /// a transition function does to change the data of a token that
    /// carries nets, which it may not change through the loan.
    ///
    /// The engine puts the real nets in as the firing lands, once every
    /// output and write of the firing has been checked, and the new token
    /// lands under a new id, its nets keeping theirs. A token whose nets are
    /// listed otherwise than this one's, or that holds a real net where a
    /// stand-in belongs, fails the firing ([`PassOnFault`](crate::PassOnFault)),
    /// as any failure does, and the token is back as it was.
    ///
    /// ```
    /// use petritype::{Launch, Lent, Nested, Net, NetBuilder, TakeArc};
    ///
    /// #[derive(Debug)]
    /// struct Van {
    ///     loads: u32,
    ///     round: Net,
    /// }
    ///
    /// impl Nested for Van {
    ///     fn nets(&self) -> Vec<(&str, &Net)> {
    ///         vec![("round", &self.round)]
    ///     }
    ///     fn nets_mut(&mut self) -> Vec<(&str, &mut Net)> {
    ///         vec![("round", &mut self.round)]
    ///     }
    /// }
    ///
    /// let mut b = NetBuilder::new();
    /// let vans = b.place_nested::<Van>("Vans");
    /// let loaded = b.place_nested::<Van>("Loaded");
    /// b.seed(vans, [Van { loads: 0, round: NetBuilder::new().build()? }]);
    /// b.transition(
    ///     "Load",
    ///     (TakeArc::new(vans).named("van"),),
    ///     (loaded.named("van"),),
    ///     |van: Lent<Van>| {
    ///         let loads = van.loads + 1;
    ///         (van.carry_on(Van { loads, round: Net::stand_in() }),)
    ///     },
    /// );
    /// let mut net = b.build()?;
    /// net.fire_with(None, Launch::WAIT)?;
    /// assert_eq!(net.count(loaded.id()), 1);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Panics
    ///
    /// As [`nets`](Lent::nets): for a token taken from a place not
    /// declared with [`place_nested`](crate::NetBuilder::place_nested),
    /// whose data the transition function changes by building a new token
    /// from a copy.
    pub fn carry_on(self, token: T) -> CarryOn<T> {
        assert!(self.carried, "{NOT_CARRIED}");
        CarryOn {
            ticket: self.ticket,
            token,
        }
    }
}

impl Lent<'_, Net> {
    /// The net, for a token that is one: [`nets`](Lent::nets)'s one net, to
    /// read and to change at the places its arc reaches.
    ///
    /// # Panics
    ///
    /// As [`nets`](Lent::nets).
    pub fn net(&self) -> CarriedNet<'_> {
        assert!(self.carried, "{NOT_CARRIED}");
        CarriedNet::new(self.value, (self.ticket, 0))
    }
}

impl<T: fmt::Debug> fmt::Debug for Lent<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

impl<T: fmt::Display> fmt::Display for Lent<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&**self, f)
    }
}

// A loan compares as its token does, with another loan of its type, with a
// token of its type, and a loan of a `String` with a `&str` and a `str`:
// `colour == "red"`, `count > 3`, `a == b`, without `*`. A generic
// comparison with any `U` the token compares with is not given: it would
// overlap the one between two loans, which coherence refuses. A token on
// the left, `3 == count`, is given for the standard library's numbers,
// `bool`, `char` and the string types alone, since Rust lets a crate write
// `impl PartialEq<Lent<T>> for U` only for named `U`. There is no `Ord`:
// its `max`, `min` and `clamp` take the loan by value and would hide the
// token's own, as `n.max(5)` on a `Lent<u32>`.

impl<'b, T: PartialEq> PartialEq<Lent<'b, T>> for Lent<'_, T> {
    fn eq(&self, other: &Lent<'b, T>) -> bool {
        **self == **other
    }
}

impl<T: Eq> Eq for Lent<'_, T> {}

impl<T: PartialEq> PartialEq<T> for Lent<'_, T> {
    fn eq(&self, other: &T) -> bool {
        **self == *other
    }
}

impl<'b, T: PartialOrd> PartialOrd<Lent<'b, T>> for Lent<'_, T> {
    fn partial_cmp(&self, other: &Lent<'b, T>) -> Option<std::cmp::Ordering> {
        (**self).partial_cmp(&**other)
    }
}

impl<T: PartialOrd> PartialOrd<T> for Lent<'_, T> {
    fn partial_cmp(&self, other: &T) -> Option<std::cmp::Ordering> {
        (**self).partial_cmp(other)
    }
}

impl PartialEq<str> for Lent<'_, String> {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl<'b> PartialEq<&'b str> for Lent<'_, String> {
    fn eq(&self, other: &&'b str) -> bool {
        self.as_str() == *other
    }
}

impl PartialOrd<str> for Lent<'_, String> {
    fn partial_cmp(&self, other: &str) -> Option<std::cmp::Ordering> {
        self.as_str().partial_cmp(other)
    }
}

impl<'b> PartialOrd<&'b str> for Lent<'_, String> {
    fn partial_cmp(&self, other: &&'b str) -> Option<std::cmp::Ordering> {
        self.as_str().partial_cmp(*other)
    }
}

/// A token on the left of a comparison with a loan of its type: for the
/// types named.
macro_rules! token_compares_with_loan {
    ($($token:ty),* $(,)?) => {$(
        impl PartialEq<Lent<'_, $token>> for $token {
            fn eq(&self, other: &Lent<'_, $token>) -> bool {
                *self == **other
            }
        }

        impl PartialOrd<Lent<'_, $token>> for $token {
            fn partial_cmp(&self, other: &Lent<'_, $token>) -> Option<std::cmp::Ordering> {
                self.partial_cmp(&**other)
            }
        }
    )*};
}

token_compares_with_loan!(
    u8, u16, u32, u64, u128, usize, i8, i16, i32, i64, i128, isize, f32, f64, bool, char, String,
);

impl PartialEq<Lent<'_, String>> for str {
    fn eq(&self, other: &Lent<'_, String>) -> bool {
        self == other.as_str()
    }
}

impl PartialEq<Lent<'_, String>> for &str {
    fn eq(&self, other: &Lent<'_, String>) -> bool {
        *self == other.as_str()
    }
}

/// Passes on every loan of a list at once, for an output arc that sends on
/// all a take of several or a reset arc took: `cars.pass_on()` for
/// `cars.into_iter().map(Lent::pass_on).collect::<Vec<_>>()`.
///
/// ```
/// use petritype::{Launch, Lent, NetBuilder, PassOnAll, ResetArc};
///
/// let mut b = NetBuilder::new();
/// let waiting = b.place::<String>("Waiting");
/// let ferry = b.place::<String>("Ferry");
/// b.seed(waiting, ["red".to_owned(), "blue".to_owned()]);
/// b.transition(
///     "Board",
///     (ResetArc::new(waiting).at_least(1).named("cars"),),
///     (ferry.named("ferry").passing_on("cars"),),
///     |cars: Vec<Lent<String>>| (cars.pass_on(),),
/// );
/// let mut net = b.build()?;
/// net.fire_with(None, Launch::WAIT)?;
/// assert_eq!(net.count(ferry.id()), 2);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub trait PassOnAll<T> {
    /// Every loan of the list, passed on, in its order.
    fn pass_on(self) -> Vec<PassOn<T>>;
}

impl<T> PassOnAll<T> for Vec<Lent<'_, T>> {
    fn pass_on(self) -> Vec<PassOn<T>> {
        self.into_iter().map(Lent::pass_on).collect()
    }
}

/// A lent token passed on: what [`Lent::pass_on`] gives, to be returned in
/// the result of an output arc that [passes on](crate::OutputArc::passing_on)
/// what the input arc that took it took.
///
/// It names the token and holds nothing of it, so it outlives the loan.
/// When the firing lands, the engine moves the token it kept to the
/// output's place. A `PassOn` of another firing's token, or one returned
/// twice, fails the firing.
pub struct PassOn<T> {
    ticket: Ticket,
    token: PhantomData<fn() -> T>,
}

impl<T> PassOn<T> {
    /// The token `ticket` names, passed on: what an async function's
    /// [`Loan`](crate::Loan) gives.
    pub(crate) fn of(ticket: Ticket) -> PassOn<T> {
        PassOn {
            ticket,
            token: PhantomData,
        }
    }

    /// The token it names.
    pub(crate) fn ticket(&self) -> Ticket {
        self.ticket
    }
}

impl<T> fmt::Debug for PassOn<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PassOn")
            .field("token", &self.ticket.token)
            .finish_non_exhaustive()
    }
}

/// A new token that carries on the nets of a lent token: what
/// [`Lent::carry_on`] gives, to be returned in the result of an output arc
/// that does not [pass on](crate::OutputArc::passing_on), since the token
/// is new.
///
/// It holds the new token, built round stand-ins, and names the lent one,
/// so it outlives the loan. When the firing lands, the engine puts the
/// lent token's nets into the new token, which lands under a new id. A
/// `CarryOn` of another firing's token fails the firing.
pub struct CarryOn<T> {
    ticket: Ticket,
    token: T,
}

impl<T: Send + Sync + 'static> CarryOn<T> {
    /// The lent token it names, and the new token, its type erased.
    pub(crate) fn into_parts(self) -> (Ticket, ErasedToken) {
        (self.ticket, Arc::new(self.token))
    }
}

impl<T> fmt::Debug for CarryOn<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CarryOn")
            .field("from", &self.ticket.token)
            .finish_non_exhaustive()
    }
}

/// One token for an output: a new one, one passed on, or one carried on,
/// for a result of one type either way, such as a helper's that serves arcs
/// of both kinds. Its type does not say which, so the landing checks it:
/// along an arc that [passes on](crate::OutputArc::passing_on) every token
/// is passed on, and along any other every token is new.
///
/// ```
/// use petritype::{Launch, Lent, NetBuilder, Out, TakeArc};
///
/// fn echo(n: Lent<u32>, again: bool) -> Out<u32> {
///     if again { Out::from(*n + 1) } else { n.pass_on().into() }
/// }
///
/// let mut b = NetBuilder::new();
/// let inbox = b.place::<u32>("Inbox");
/// let kept = b.place::<u32>("Kept");
/// let echoes = b.place::<u32>("Echoes");
/// b.seed(inbox, [7, 8]);
/// let keep = b
///     .transition(
///         "Keep",
///         (TakeArc::new(inbox).named("n"),),
///         (kept.named("kept").passing_on("n"),),
///         |n: Lent<u32>| (echo(n, false),),
///     )
///     .id();
/// let again = b
///     .transition(
///         "Echo",
///         (TakeArc::new(inbox).named("n"),),
///         (echoes.named("echo"),),
///         |n: Lent<u32>| (echo(n, true),),
///     )
///     .id();
/// let mut net = b.build()?;
/// net.fire_with(keep, Launch::WAIT)?;
/// net.fire_with(again, Launch::WAIT)?;
/// assert_eq!((net.count(kept.id()), net.count(echoes.id())), (1, 1));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub enum Out<T> {
    /// A token the transition function made.
    New(T),
    /// A token the transition function was lent, passed on.
    PassedOn(PassOn<T>),
    /// A new token that carries on the nets of a token the transition
    /// function was lent.
    CarriedOn(CarryOn<T>),
}

impl<T> From<T> for Out<T> {
    fn from(token: T) -> Self {
        Out::New(token)
    }
}

impl<T> From<PassOn<T>> for Out<T> {
    fn from(token: PassOn<T>) -> Self {
        Out::PassedOn(token)
    }
}

impl<T> From<CarryOn<T>> for Out<T> {
    fn from(token: CarryOn<T>) -> Self {
        Out::CarriedOn(token)
    }
}

impl<T: fmt::Debug> fmt::Debug for Out<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Out::New(token) => f.debug_tuple("New").field(token).finish(),
            Out::PassedOn(token) => f.debug_tuple("PassedOn").field(token).finish(),
            Out::CarriedOn(token) => f.debug_tuple("CarriedOn").field(token).finish(),
        }
    }
}
