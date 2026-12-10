//! What a program is handed for a firing it launched, and how the result of
//! a body that has returned waits with the net until a call lands it (since
//! 2026-12-07).

use std::fmt;
use std::num::NonZeroUsize;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use crate::error::{FiringFailed, PathStep};
use crate::event::PlacedToken;
use crate::ids::{FiringId, NetId, TransitionId};

use super::Completed;

/// How a [`fire`](crate::Net::fire_with) or a [`step`](crate::Net::step_with)
/// launches (since 2026-12-07): the capacity in threads it is judged
/// against, and whether it waits for what it launched.
///
/// `Launch::default()` is what [`Net::fire`](crate::Net::fire) and
/// [`Net::step`](crate::Net::step) use: the default capacity, and no wait.
///
/// ```
/// use std::num::NonZeroUsize;
///
/// use petritype::{Launch, Lent, NetBuilder, Outcome, TakeArc};
///
/// let mut b = NetBuilder::new();
/// let inbox = b.place::<u32>("Inbox");
/// let out = b.place::<u32>("Out");
/// b.seed(inbox, [21]);
/// let double = b.transition("Double", (TakeArc::new(inbox).named("inbox"),), (out.named("out"),), |n: Lent<u32>| (*n * 2,)).id();
/// let mut net = b.build()?;
///
/// let two = Launch { threads: NonZeroUsize::new(2), wait: true };
/// let firing = net.fire_with(double, two)?.expect("named, so launched or refused");
/// assert!(matches!(firing.outcome(), Some(Outcome::Landed { .. })), "it waited");
/// assert_eq!(net.count(out.id()), 1);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Launch {
    /// The capacity in threads the launch is judged against: the net and
    /// every net inside it never have more bodies on threads than this
    /// many threads' worth, each body using `1 / per_thread` of one
    /// ([`TransitionBuilder::per_thread`](crate::TransitionBuilder::per_thread)).
    /// `None` is the default: the threads
    /// [`available_parallelism`](std::thread::available_parallelism) says
    /// can run in parallel, one where that is unknown.
    pub threads: Option<NonZeroUsize>,
    /// Whether the call returns only once every firing it launched has
    /// landed or failed, each with its [`Outcome`], as
    /// [`Net::wait`](crate::Net::wait) would. Otherwise it returns at
    /// launch.
    pub wait: bool,
}

impl Launch {
    /// The default capacity, and the call waits for what it launched.
    pub const WAIT: Launch = Launch {
        threads: None,
        wait: true,
    };
}

/// A firing a program launched with [`Net::fire`](crate::Net::fire),
/// [`Net::step`](crate::Net::step) or a press, from its launch to its end
/// (since 2026-12-07; until then `Firing` was the launched firing with its
/// body in hand, which the program ran and landed itself).
///
/// It is a small value: the firing's id and transition, the way down to the
/// net it is in when that is a net inside the one asked, and its
/// [`Outcome`] once it has landed or failed. The net keeps nothing for a
/// firing that has ended, so a program that drops this leaves nothing
/// behind; the firing itself goes on and lands all the same. Clones are
/// the same firing.
///
/// Between its launch and its end the body runs on a thread of its own,
/// unless its transition is [inline](crate::TransitionBuilder::inline), and
/// its result waits with the net once it has returned: the net changes only
/// inside a call the program makes on it, and the next
/// [`wait`](crate::Net::wait), [`catch_up`](crate::Net::catch_up),
/// [`fire`](crate::Net::fire), [`step`](crate::Net::step) or run of that net
/// lands it.
#[derive(Clone)]
pub struct Firing {
    pub(crate) net: NetId,
    pub(crate) id: FiringId,
    pub(crate) transition: TransitionId,
    pub(crate) path: Vec<PathStep>,
    pub(crate) nested_ids: Vec<NetId>,
    pub(crate) end: Arc<End>,
}

impl Firing {
    /// Its id in the net it is in, the one its
    /// [`Launched`](crate::Event::Launched) carries.
    pub fn id(&self) -> FiringId {
        self.id
    }

    /// Its transition, by its id in the net it is in.
    pub fn transition(&self) -> TransitionId {
        self.transition
    }

    /// The id of the net it is in.
    pub fn net(&self) -> NetId {
        self.net
    }

    /// The way down to the net it is in from the net that was asked, outer
    /// to inner, as [`FiringFailed::path`] names it: empty for a firing of
    /// that net's own, and one level or more for a firing an unnamed
    /// [`fire`](crate::Net::fire) made inside.
    pub fn path(&self) -> &[PathStep] {
        &self.path
    }

    /// The nested id of the net each step of [`path`](Firing::path) leads
    /// to, in the same order.
    pub fn nested_ids(&self) -> &[NetId] {
        &self.nested_ids
    }

    /// How it ended, once it has: `None` while it is in flight, its result
    /// not yet landed.
    pub fn outcome(&self) -> Option<&Outcome> {
        self.end.outcome.get()
    }

    /// The handle of firing `id` of `transition` in the net `net`, whose
    /// end is `end`, of the net's own.
    pub(crate) fn own(net: NetId, id: FiringId, transition: TransitionId, end: Arc<End>) -> Firing {
        Firing {
            net,
            id,
            transition,
            path: Vec::new(),
            nested_ids: Vec::new(),
            end,
        }
    }
}

impl PartialEq for Firing {
    /// The same firing: of the same net, with the same id.
    fn eq(&self, other: &Firing) -> bool {
        self.net == other.net && self.id == other.id
    }
}

impl Eq for Firing {}

impl fmt::Debug for Firing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Firing")
            .field("id", &self.id)
            .field("transition", &self.transition)
            .field("net", &self.net)
            .field("path", &self.path)
            .field("outcome", &self.outcome())
            .finish()
    }
}

/// How a [`Firing`] ended (since 2026-12-07).
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Outcome {
    /// It landed: what it produced, each token with the output arc it went
    /// by, its place and its id, as its [`Landed`](crate::Event::Landed)
    /// lists them.
    Landed {
        /// The tokens it produced.
        produced: Vec<PlacedToken>,
    },
    /// It failed, its tokens back in their places: of what
    /// [kind](FiringFailed::kind), and with what error.
    Failed(FiringFailed),
}

impl Outcome {
    /// Whether it landed.
    pub fn landed(&self) -> bool {
        matches!(self, Outcome::Landed { .. })
    }

    /// The failure, when it failed.
    pub fn failure(&self) -> Option<&FiringFailed> {
        match self {
            Outcome::Failed(failed) => Some(failed),
            Outcome::Landed { .. } => None,
        }
    }

    /// What it produced when it landed, and its failure otherwise.
    ///
    /// # Errors
    ///
    /// The [`FiringFailed`] of a firing that failed.
    pub fn into_result(self) -> Result<Vec<PlacedToken>, FiringFailed> {
        match self {
            Outcome::Landed { produced } => Ok(produced),
            Outcome::Failed(failed) => Err(failed),
        }
    }
}

/// What a run or a [`wait`](crate::Net::wait) hears on its channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ping {
    /// A body has returned.
    Home,
    /// The program woke the run: input has been sent.
    Wake,
    /// The program stopped the run.
    Stop,
}

/// What a firing in flight shares between the net, the thread its body
/// runs on and the [`Firing`]s a program holds: the body's result once it
/// has returned, until the net lands it, and the outcome once it has ended.
///
/// The one lock decides the race between a body that returns and a call
/// that is about to wait: the call arms its channel and finds the result
/// there, or the body finds the channel armed and tells it.
#[derive(Default)]
pub(crate) struct End {
    came: Mutex<Came>,
    outcome: OnceLock<Outcome>,
}

#[derive(Default)]
struct Came {
    /// The net started the body, and its result comes here: false for a
    /// firing this crate's tests run themselves, whose result they hand to
    /// the net.
    minded: bool,
    /// The body has returned.
    returned: bool,
    /// What it handed back, until the net takes it to land.
    completed: Option<Completed>,
    /// Who to tell when it returns.
    tell: Option<Sender<Ping>>,
}

impl End {
    fn came(&self) -> std::sync::MutexGuard<'_, Came> {
        self.came.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The body has returned with `completed`: it waits here to be landed,
    /// and whoever armed this is told. A firing that has ended already, out
    /// of time or cancelled, keeps nothing of a late result: it is let go
    /// of, and the shares of the tokens it holds with it, so that a
    /// [`Firing`] kept by the program holds no token.
    pub(crate) fn home(&self, completed: Completed) {
        let (tell, late) = {
            let mut came = self.came();
            came.returned = true;
            let late = if self.outcome.get().is_some() {
                Some(completed)
            } else {
                came.completed = Some(completed);
                None
            };
            (came.tell.clone(), late)
        };
        // Let go of outside the lock: a token's `Drop` is the program's code.
        drop(late);
        if let Some(tell) = tell {
            // A caller that has stopped listening has gone: nothing to tell.
            let _ = tell.send(Ping::Home);
        }
    }

    /// Tells `tell` when the body returns, in place of whoever was told
    /// before: true when it has returned already, and nothing is sent.
    pub(crate) fn arm(&self, tell: &Sender<Ping>) -> bool {
        let mut came = self.came();
        if came.returned {
            return true;
        }
        came.tell = Some(tell.clone());
        false
    }

    /// The net started the body: its result comes here.
    pub(crate) fn mind(&self) {
        self.came().minded = true;
    }

    /// Whether the net started the body, so that its result comes here.
    pub(crate) fn is_minded(&self) -> bool {
        self.came().minded
    }

    /// Whether the body has returned.
    pub(crate) fn has_returned(&self) -> bool {
        self.came().returned
    }

    /// What the body handed back, taken to be landed.
    pub(crate) fn take(&self) -> Option<Completed> {
        self.came().completed.take()
    }

    /// The firing has ended so: kept for every [`Firing`] that holds this.
    pub(crate) fn ended(&self, outcome: Outcome) {
        // Ended once: a second ending is never made.
        let _ = self.outcome.set(outcome);
    }

    /// How the firing ended, once it has.
    pub(crate) fn outcome(&self) -> Option<&Outcome> {
        self.outcome.get()
    }
}
