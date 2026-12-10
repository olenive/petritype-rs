//! A body that asks for its firing: [`AskFiring`] among a transition's
//! inputs hands the body a [`FiringInfo`] (since 2026-12-06).

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use crate::arc::{InputArc, InputSpec, Reads, owned_token};
use crate::erased::ErasedCursor;
use crate::firing::BodyWatch;
use crate::ids::FiringId;
use crate::sealed::ArcSealed;
use crate::wiring::Extract;

/// One input position of a transition that is not a place: the body is
/// handed its own firing, as a [`FiringInfo`].
///
/// Written `AskFiring` in an input tuple, beside the arcs and parameters,
/// or as the input of a field of type `FiringInfo` in a struct of inputs.
/// A body that does not ask is written as before.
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

/// A body's own firing, read-only: its id, the real time it has left, and
/// whether the engine has abandoned it.
///
/// So a body can give its own calls a shorter timeout than the time it has
/// left, end itself once abandoned, and mark what it does outside the net
/// with the firing's id. Read live: [`real_time_left`](FiringInfo::real_time_left)
/// and [`abandoned`](FiringInfo::abandoned) answer as of the call.
#[derive(Clone)]
pub struct FiringInfo {
    pub(crate) watch: Arc<BodyWatch>,
}

impl FiringInfo {
    /// The firing's id in its net, the one its
    /// [`Launched`](crate::Event::Launched) carries.
    pub fn id(&self) -> FiringId {
        self.watch.firing
    }

    /// The real time the firing has left before its transition's
    /// [real-time limit](crate::TransitionBuilder::real_time_limit), counted
    /// from its launch, is reached: zero once it is.
    pub fn real_time_left(&self) -> Duration {
        self.watch.time_left()
    }

    /// Whether the engine has abandoned the firing: its time is up, by the
    /// clock, whether or not the net has noticed yet. An abandoned body
    /// runs on, but its result and every write it tries into a net are
    /// refused, so it may as well end.
    pub fn abandoned(&self) -> bool {
        self.watch.abandoned()
    }
}

impl fmt::Debug for FiringInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FiringInfo")
            .field("id", &self.id())
            .field("real_time_left", &self.real_time_left())
            .field("abandoned", &self.abandoned())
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

/// `AskFiring` fills a field of type [`FiringInfo`] in a struct of inputs.
impl Reads<FiringInfo> for AskFiring {}

impl<'a> Extract<'a, FiringInfo> for AskFiring {
    fn extract(inputs: &mut ErasedCursor<'a, '_>) -> FiringInfo {
        <AskFiring as ArcSealed>::extract(inputs)
    }
}
