//! A transition function that asks for its firing: [`AskFiring`] among a
//! transition's inputs hands the function a [`FiringInfo`].

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use crate::arc::{InputArc, InputSpec, Reads, owned_token};
use crate::clock::SystemTime;
use crate::control::Value;
use crate::erased::ErasedCursor;
use crate::firing::FunctionWatch;
use crate::ids::FiringId;
use crate::sealed::ArcSealed;
use crate::wiring::Extract;

/// One input position of a transition that is not a place: the transition
/// function is handed its own firing, as a [`FiringInfo`].
///
/// Written `AskFiring` in an input tuple, beside the arcs and parameters,
/// or as the input of a field of type `FiringInfo` in a struct of inputs.
/// A function that does not ask is written without it.
///
/// ```
/// use std::time::Duration;
///
/// use petritype::{AskFiring, FiringInfo, Launch, Lent, NetBuilder, TakeArc};
///
/// let mut b = NetBuilder::new();
/// let inbox = b.place::<u32>("Inbox");
/// let out = b.place::<(u32, u64)>("Out");
/// b.seed(inbox, [7]);
/// b.transition(
///     "Stamp",
///     (TakeArc::new(inbox).named("inbox"), AskFiring),
///     (out.named("out"),),
///     |n: Lent<u32>, firing: FiringInfo| {
///         assert!(!firing.abandoned());
///         assert!(firing.real_time_left() > Duration::ZERO);
///         ((*n, firing.id().get()),)
///     },
/// );
/// let mut net = b.build()?;
/// net.fire_with(None, Launch::WAIT)?;
/// let (stamped, _) = net.tokens(out.id()).next().unwrap();
/// assert_eq!(net.token::<(u32, u64)>(out.id(), stamped), Some(&(7, 1)));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AskFiring;

/// A transition function's own firing: its id, when it was launched, the
/// real time it has left, whether the engine has abandoned it and the value
/// its launch handed it, to read; and its [note](FiringInfo::note), to set.
///
/// So a function can give its own calls a shorter timeout than the time it
/// has left, end itself once abandoned, mark what it does outside the net
/// with the firing's id, and say what its firing meant. Read live:
/// [`real_time_left`](FiringInfo::real_time_left) and
/// [`abandoned`](FiringInfo::abandoned) answer as of the call.
#[derive(Clone)]
pub struct FiringInfo {
    pub(crate) watch: Arc<FunctionWatch>,
}

impl FiringInfo {
    /// The firing's id in its net, the one its
    /// [`Launched`](crate::Event::Launched) carries.
    pub fn id(&self) -> FiringId {
        self.watch.firing
    }

    /// When the firing was launched, on its net's clock: the instant its
    /// [`Launched`](crate::Event::Launched) tells. On a clock that stands
    /// still, many firings share one.
    pub fn launched_at(&self) -> SystemTime {
        self.watch
            .launched_at()
            .expect("a function is handed its firing once the firing is launched")
    }

    /// For a firing of a [timed](crate::timing) transition, the due
    /// instant it was chosen for, on its net's clock: before
    /// [`launched_at`](FiringInfo::launched_at) by as much as the firing was
    /// late, so that a transition function that must make up missed work
    /// can. `None` for a firing of an untimed transition.
    pub fn due_at(&self) -> Option<SystemTime> {
        self.watch.due_at()
    }

    /// For a firing of a transition with a
    /// [net-time deadline](crate::TransitionBuilder::net_time_deadline),
    /// its deadline on its net's clock, worked out at its launch: the first
    /// instant at which it is late. `None` for a transition that declares
    /// none.
    pub fn deadline_at(&self) -> Option<SystemTime> {
        self.watch.deadline_at()
    }

    /// The real time the firing has left before its transition's
    /// [real-time limit](crate::TransitionBuilder::real_time_limit), counted
    /// from its launch, is reached: zero once it is.
    pub fn real_time_left(&self) -> Duration {
        self.watch.time_left()
    }

    /// Whether the engine has abandoned the firing: it has run out of its
    /// real-time limit or its net's clock reads its deadline, whether or
    /// not the net has noticed yet, or a cancel of it was asked. An abandoned
    /// transition function runs on, but its result and every write it tries
    /// into a net are refused, so it may as well end.
    pub fn abandoned(&self) -> bool {
        self.watch.abandoned()
    }

    /// The value the firing's launch handed its transition function
    /// ([`Net::launch`](crate::Net::launch)), for a transition that
    /// [waits for its launch](crate::TransitionBuilder::waits_for_launch):
    /// none, a boolean, a number or a text. [`Value::None`] for a launch
    /// that handed none, and for every other firing.
    pub fn launch_value(&self) -> &Value {
        self.watch.launch_value()
    }

    /// For a firing of a transition that
    /// [fires in batches](crate::TransitionBuilder::batch), how many times
    /// it does the transition, fixed at its first moment: each arc that
    /// takes hands its number of tokens, or its amount, that many times over.
    /// `None` for any other firing.
    pub fn times(&self) -> Option<u64> {
        self.watch.times()
    }

    /// Sets the firing's note: what the firing meant, such as `"a casualty
    /// at hub 2"`, told with its landing
    /// ([`Event::Landed`](crate::Event::Landed) and
    /// [`Outcome::Landed`](crate::Outcome::Landed)). One note for a firing:
    /// a later call replaces the text, and an empty text clears it.
    ///
    /// It is data, not control: nothing in a net or the engine reads it,
    /// and it is no part of the marking. A firing that fails, times out or
    /// is cancelled tells no note, and a note set once the transition
    /// function has returned, or once the firing is
    /// [abandoned](FiringInfo::abandoned), is dropped.
    ///
    /// ```
    /// use petritype::{AskFiring, FiringInfo, Launch, Lent, NetBuilder, Outcome, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<u32>("Inbox");
    /// let out = b.place::<u32>("Out");
    /// b.seed(inbox, [2]);
    /// b.transition(
    ///     "Sort",
    ///     (TakeArc::new(inbox).named("parcel"), AskFiring),
    ///     (out.named("out").passing_on("parcel"),),
    ///     |n: Lent<u32>, firing: FiringInfo| {
    ///         firing.note(&format!("sorted at hub {}", *n));
    ///         (n.pass_on(),)
    ///     },
    /// );
    /// let mut net = b.build()?;
    /// let firing = net.fire_with(None, Launch::WAIT)?.expect("Sort is enabled");
    /// assert!(matches!(firing.outcome(), Some(Outcome::Landed { note: Some(note), .. })
    ///     if note == "sorted at hub 2"));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn note(&self, text: &str) {
        self.watch.set_note(text);
    }
}

impl fmt::Debug for FiringInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FiringInfo")
            .field("id", &self.id())
            .field("real_time_left", &self.real_time_left())
            .field("abandoned", &self.abandoned())
            .field("launch_value", self.launch_value())
            .field("times", &self.times())
            .finish()
    }
}

/// The firing is handed over as one owned value, as a parameter's clone is.
impl ArcSealed for AskFiring {
    type Arg<'a> = FiringInfo;

    fn extract(inputs: &mut ErasedCursor<'_, '_>) -> FiringInfo {
        owned_token::<FiringInfo>(inputs.next())
    }

    fn describe(&self, out: &mut Vec<InputSpec>) {
        out.push(InputSpec::Firing);
    }
}

impl InputArc for AskFiring {}

/// An async function is handed its firing as a function on a thread is.
impl crate::sealed::AsyncArcSealed for AskFiring {
    type Owned = FiringInfo;

    fn extract_owned(inputs: &mut crate::erased::OwnedCursor<'_>) -> FiringInfo {
        crate::arc::owned_value::<FiringInfo>(inputs.take())
    }
}

/// `AskFiring` fills a field of type [`FiringInfo`] in a struct of inputs.
impl Reads<FiringInfo> for AskFiring {}

impl<'a> Extract<'a, FiringInfo> for AskFiring {
    fn extract(inputs: &mut ErasedCursor<'a, '_>) -> FiringInfo {
        <AskFiring as ArcSealed>::extract(inputs)
    }
}
