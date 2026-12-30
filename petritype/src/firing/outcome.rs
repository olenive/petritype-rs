//! What a program is handed for a firing it launched, and how the result of
//! a transition function that has returned waits with the net until a call
//! lands it.

use std::fmt;
use std::num::{NonZeroU64, NonZeroUsize};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

use crate::clock::{LandingBegan, SharedClock, SystemTime};
use crate::deep::{Level, Way};
use crate::error::{CarrierNames, FiringFailed, PathStep};
use crate::event::PlacedToken;
use crate::ids::{Family, FiringId, NetId, TransitionId};

use super::{Completed, FunctionWatch};

/// How a [`fire`](crate::Net::fire_with) or a [`step`](crate::Net::step_with)
/// launches: the thread limit it states, if any, and whether it waits for
/// what it launched.
///
/// `Launch::default()` is what [`Net::fire`](crate::Net::fire) and
/// [`Net::step`](crate::Net::step) use: no limit stated, so the one in
/// force in the net's tree, and no wait.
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
    /// The thread limit the launch is judged against, in force in the
    /// net's whole tree from then on ([`Net::threads`](crate::Net::threads)):
    /// the tree, the outermost net and every net inside it, never has more
    /// functions on threads than this many threads' worth, each transition
    /// function using `1 / per_thread` of one
    /// ([`TransitionBuilder::per_thread`](crate::TransitionBuilder::per_thread)).
    /// `None`, the default, states none: the launch is judged against the
    /// limit in force, 16 threads on every machine where no call in the
    /// tree has stated one. [`Net::set_thread_limit`](crate::Net::set_thread_limit)
    /// states one and launches nothing.
    pub threads: Option<NonZeroUsize>,
    /// Whether the call returns only once every firing it launched has
    /// landed or failed, each with its [`Outcome`], as
    /// [`Net::wait`](crate::Net::wait) would. Otherwise it returns at
    /// launch.
    pub wait: bool,
}

impl Launch {
    /// No thread limit stated, and the call waits for what it launched.
    pub const WAIT: Launch = Launch {
        threads: None,
        wait: true,
    };
}

/// Which reserved firing a [`launch`](crate::Net::launch) names: the
/// oldest reservation of a transition, or a firing by its id. A
/// [`TransitionId`] or a [`FiringId`] converts into it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Reservation {
    /// The oldest reserved firing of this transition: the first reserved.
    Oldest(TransitionId),
    /// This firing, which must be reserved.
    Firing(FiringId),
}

impl From<TransitionId> for Reservation {
    fn from(transition: TransitionId) -> Reservation {
        Reservation::Oldest(transition)
    }
}

impl From<FiringId> for Reservation {
    fn from(firing: FiringId) -> Reservation {
        Reservation::Firing(firing)
    }
}

/// A firing a program launched with [`Net::fire`](crate::Net::fire),
/// [`Net::step`](crate::Net::step) or a press, from its launch to its end.
///
/// It is a small value: the firing's id and transition, the way down to the
/// net it is in when that is a net inside the one asked, and its
/// [`Outcome`] once it has landed or failed. The net keeps nothing for a
/// firing that has ended, so a program that drops this leaves nothing
/// behind; the firing itself goes on and lands all the same. Clones are
/// the same firing.
///
/// Between its launch and its end the transition function runs on a thread
/// of its own, unless its transition is
/// [inline](crate::TransitionBuilder::inline), and its result waits with
/// the net once it has returned: the net changes only inside a call the
/// program makes on it or on a net of its tree, and the next call of that net,
/// or of a net around it, that launches, lands, waits or cancels lands it: a [`wait`](crate::Net::wait),
/// [`catch_up`](crate::Net::catch_up), [`fire`](crate::Net::fire),
/// [`step`](crate::Net::step), a launch of a reservation, a run, or a
/// cancel. The same call fails it once it is past its real-time limit or
/// its deadline on the net's clock. Any other call, a write, a load or a
/// setting, notices nothing: until such a call, the firing is in flight,
/// its tokens taken.
#[derive(Clone)]
pub struct Firing {
    pub(crate) net: NetId,
    pub(crate) id: FiringId,
    pub(crate) transition: TransitionId,
    pub(crate) path: Vec<PathStep>,
    pub(crate) nested_ids: Vec<NetId>,
    pub(crate) end: Arc<End>,
    /// For a firing of a net inside, handed back by a fire of a net around:
    /// its failure as that net tells it.
    from_around: Option<Arc<FromAround>>,
}

/// How a net around a firing's own tells the firing's failure: its path the
/// way down from there.
struct FromAround {
    /// The places and nets on the way by name, as the launch left them.
    names: Option<Box<CarrierNames>>,
    failed: OnceLock<Outcome>,
}

impl Firing {
    /// Its id in the net it is in, the one its
    /// [`Launched`](crate::Event::Launched) carries.
    pub fn id(&self) -> FiringId {
        self.id
    }

    /// Its transition, by its id in the net it is in, which it records.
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

    /// How it ended, once it has: `None` while it is reserved or in
    /// flight, its result not yet landed.
    ///
    /// The failure of a firing that an unnamed [`fire`](crate::Net::fire)
    /// launched in a net inside says where that is from the net asked, by its
    /// [`path`](FiringFailed::path).
    pub fn outcome(&self) -> Option<&Outcome> {
        let outcome = self.end.outcome.get()?;
        let (Some(around), Outcome::Failed(failed)) = (&self.from_around, outcome) else {
            return Some(outcome);
        };
        Some(around.failed.get_or_init(|| {
            let mut failed = failed.clone().along(&self.way());
            failed.names.clone_from(&around.names);
            Outcome::Failed(failed)
        }))
    }

    /// This firing, of a net inside, as a net around hands it back: a failure
    /// of it says where it is from there, `names` naming the way.
    pub(crate) fn seen_from_around(mut self, names: Option<Box<CarrierNames>>) -> Firing {
        self.from_around = Some(Arc::new(FromAround {
            names,
            failed: OnceLock::new(),
        }));
        self
    }

    /// When it was reserved, on the net's clock, for a firing of a
    /// transition that
    /// [waits for its launch](crate::TransitionBuilder::waits_for_launch);
    /// `None` for any other.
    pub fn reserved_at(&self) -> Option<SystemTime> {
        self.end.reserved_at.get().copied()
    }

    /// When it was launched, on the net's clock: `None` while it is
    /// reserved, and for a reservation that ended without a launch.
    pub fn launched_at(&self) -> Option<SystemTime> {
        self.end.launched_at.get().copied()
    }

    /// For a firing of a [timed](crate::timing) transition, the due
    /// instant it was chosen for, on the net's clock: never after it was
    /// chosen, and before it by as much as the firing was late. `None` for
    /// a firing of an untimed transition.
    pub fn due_at(&self) -> Option<SystemTime> {
        self.end.due_at.get().copied()
    }

    /// For a firing of a transition with a
    /// [net-time deadline](crate::TransitionBuilder::net_time_deadline),
    /// its deadline on the net's clock, worked out at its launch: the
    /// first instant at which it is late. `None` while it is reserved, for
    /// a transition that declares none, and where the deadline failed.
    pub fn deadline_at(&self) -> Option<SystemTime> {
        self.end.deadline_at.get().copied()
    }

    /// Whether it is reserved, waiting for its launch
    /// ([`Net::launch`](crate::Net::launch)): reserved, and neither
    /// launched nor ended.
    pub fn is_reserved(&self) -> bool {
        self.reserved_at().is_some() && self.launched_at().is_none() && self.outcome().is_none()
    }

    /// Whether it is between tries: a try of its function failed and the
    /// next is to come ([`TransitionBuilder::tries`](crate::TransitionBuilder::tries)).
    /// It holds its tokens, runs nothing and holds no thread meanwhile.
    pub fn is_between_tries(&self) -> bool {
        self.end.is_between_tries()
    }

    /// Whether its cancel was asked and it has not ended yet: it ends as
    /// cancelled, whichever call lands it, and launches no further try. One
    /// reserved or between tries in a net a firing or an abandoned function
    /// holds waits so until the first call that lands once the net is let go
    /// ([`Net::cancel_in_flight`](crate::Net::cancel_in_flight)).
    pub fn cancel_asked(&self) -> bool {
        self.end.cancel_asked()
    }

    /// The way down that [`path`](Firing::path) and
    /// [`nested_ids`](Firing::nested_ids) tell.
    pub(crate) fn way(&self) -> Way {
        let steps = self.path.iter().cloned().zip(&self.nested_ids);
        steps.map(|(step, &id)| Level { step, id }).collect()
    }

    /// The handle of firing `id` of `transition` in the net `net`, one of
    /// `family`, whose end is `end`, of the net's own.
    pub(crate) fn own(
        (net, family): (NetId, Family),
        id: FiringId,
        transition: TransitionId,
        end: Arc<End>,
    ) -> Firing {
        Firing {
            net,
            id,
            transition: TransitionId::of(family, transition.0 as usize),
            path: Vec::new(),
            nested_ids: Vec::new(),
            end,
            from_around: None,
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
            .field("reserved", &self.is_reserved())
            .field("outcome", &self.outcome())
            .finish()
    }
}

/// How a [`Firing`] ended.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Outcome {
    /// It landed: what it produced, each token with the output arc it went
    /// by, its place and its id, as its [`Landed`](crate::Event::Landed)
    /// lists them.
    Landed {
        /// The tokens it produced.
        produced: Vec<PlacedToken>,
        /// The note its transition function set
        /// ([`FiringInfo::note`](crate::FiringInfo::note)), as its
        /// [`Landed`](crate::Event::Landed) carries it: `None` when it set
        /// none.
        note: Option<String>,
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
            Outcome::Landed { produced, .. } => Ok(produced),
            Outcome::Failed(failed) => Err(failed),
        }
    }
}

/// What a [`wait`](crate::Net::wait) hands back for one firing it was
/// handed, in that firing's place: how it ended, or, for one that is
/// reserved and waits for its launch, which nothing in a wait could make,
/// the firing as it is.
///
/// ```
/// use petritype::control::Value;
/// use petritype::{Launch, Lent, NetBuilder, TakeArc, Waited};
///
/// let mut b = NetBuilder::new();
/// let inbox = b.place::<u32>("Inbox");
/// b.seed(inbox, [1, 2]);
/// let copy = b.transition("Copy", (TakeArc::new(inbox).named("n"),), (), |_: Lent<u32>| ()).id();
/// let approve = b
///     .transition("Approve", (TakeArc::new(inbox).named("n"),), (), |_: Lent<u32>| ())
///     .waits_for_launch()
///     .id();
/// let mut net = b.build()?;
///
/// let copied = net.fire(copy)?.expect("named");
/// let reserved = net.fire(approve)?.expect("named");
/// let waited = net.wait(&[reserved.clone(), copied])?;
/// assert!(matches!(&waited[..], [Waited::Reserved(firing), Waited::Ended(ended)]
///     if *firing == reserved && firing.is_reserved() && ended.landed()));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Waited {
    /// It ended: how.
    Ended(Outcome),
    /// It is reserved, waiting for its launch, and was not waited for:
    /// handed back as it is.
    Reserved(Firing),
    /// It is between tries, and nothing in the wait could launch its next
    /// try: its clock stands still, or its transition is switched off.
    /// Handed back as it is.
    BetweenTries(Firing),
}

impl Waited {
    /// How it ended; `None` for a firing still reserved.
    pub fn outcome(&self) -> Option<&Outcome> {
        match self {
            Waited::Ended(outcome) => Some(outcome),
            Waited::Reserved(_) | Waited::BetweenTries(_) => None,
        }
    }

    /// How it ended, taken; `None` for a firing still reserved.
    pub fn into_outcome(self) -> Option<Outcome> {
        match self {
            Waited::Ended(outcome) => Some(outcome),
            Waited::Reserved(_) | Waited::BetweenTries(_) => None,
        }
    }

    /// Whether it landed: false for a firing that failed or is still
    /// reserved.
    pub fn landed(&self) -> bool {
        self.outcome().is_some_and(Outcome::landed)
    }

    /// The failure, when it failed.
    pub fn failure(&self) -> Option<&FiringFailed> {
        self.outcome().and_then(Outcome::failure)
    }

    /// The firing still reserved, handed back as it is; `None` for one
    /// that ended.
    pub fn reserved(&self) -> Option<&Firing> {
        match self {
            Waited::Reserved(firing) => Some(firing),
            Waited::Ended(_) | Waited::BetweenTries(_) => None,
        }
    }

    /// The firing between tries, handed back as it is; `None` for one that
    /// ended or is reserved.
    pub fn between_tries(&self) -> Option<&Firing> {
        match self {
            Waited::BetweenTries(firing) => Some(firing),
            Waited::Ended(_) | Waited::Reserved(_) => None,
        }
    }
}

/// What a run or a [`wait`](crate::Net::wait) hears on its channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ping {
    /// A transition function has returned.
    Home,
    /// The program woke the run: input has been sent.
    Wake,
    /// The program stopped the run.
    Stop,
    /// The source of real time the wait counts its time on was moved by
    /// hand ([`ManualTime`](crate::ManualTime)): what it waits for may be
    /// due.
    Time,
}

/// What a firing in flight shares between the net, the thread its
/// transition function runs on and the [`Firing`]s a program holds: the
/// function's result once it has returned, until the net lands it, and the
/// outcome once it has ended.
///
/// The one lock decides the race between a function that returns and a call
/// that is about to wait: the call arms its channel and finds the result
/// there, or the function finds the channel armed and tells it.
pub(crate) struct End {
    came: Mutex<Came>,
    outcome: OnceLock<Outcome>,
    /// The name of the firing's transition: what a net that cannot reach the
    /// firing's own names it by.
    name: Arc<str>,
    /// The clock of the tree the firing began in, by which a net of that tree
    /// knows it.
    tree: Weak<SharedClock>,
    /// Set once its cancel is asked.
    cancel_asked: OnceLock<()>,
    /// When the firing was reserved, for a transition that waits for its
    /// launch.
    pub(crate) reserved_at: OnceLock<SystemTime>,
    /// When it was launched.
    pub(crate) launched_at: OnceLock<SystemTime>,
    /// For a timed transition, the due instant it was chosen for.
    pub(crate) due_at: OnceLock<SystemTime>,
    /// For a transition with a net-time deadline, its deadline, set at
    /// its launch.
    pub(crate) deadline_at: OnceLock<SystemTime>,
}

struct Came {
    /// The net started the transition function, and its result comes here:
    /// false for a firing this crate's tests run themselves, whose result
    /// they hand to the net.
    minded: bool,
    /// The number of the try whose result comes here: a result of an
    /// earlier try, which the engine abandoned, is let go of as it comes.
    try_number: u32,
    /// The firing is between tries.
    between: bool,
    /// The transition function has returned: the number it did so as, among
    /// the returns of its tree.
    returned: Option<NonZeroU64>,
    /// What it handed back, until the net takes it to land.
    completed: Option<Completed>,
    /// Who to tell when it returns.
    tell: Option<Sender<Ping>>,
}

impl Default for Came {
    fn default() -> Came {
        Came {
            minded: false,
            try_number: 1,
            between: false,
            returned: None,
            completed: None,
            tell: None,
        }
    }
}

impl End {
    /// What a firing of the transition `name` shares, begun in the tree that
    /// goes by `tree`.
    pub(crate) fn of(name: &Arc<str>, tree: &Arc<SharedClock>) -> End {
        End {
            came: Mutex::default(),
            outcome: OnceLock::new(),
            name: Arc::clone(name),
            tree: Arc::downgrade(tree),
            cancel_asked: OnceLock::new(),
            reserved_at: OnceLock::new(),
            launched_at: OnceLock::new(),
            due_at: OnceLock::new(),
            deadline_at: OnceLock::new(),
        }
    }

    /// The name of the firing's transition.
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// Whether the firing began in the tree that goes by `tree`.
    pub(crate) fn began_in(&self, tree: &Arc<SharedClock>) -> bool {
        std::ptr::eq(self.tree.as_ptr(), Arc::as_ptr(tree))
    }

    fn came(&self) -> std::sync::MutexGuard<'_, Came> {
        self.came.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The transition function has returned with `completed`: it waits here
    /// to be landed, and whoever armed this is told. A firing that has
    /// ended already, out of time or cancelled, keeps nothing of a late
    /// result: it is let go of, and the shares of the tokens it holds with
    /// it, so that a [`Firing`] kept by the program holds no token. The
    /// result of an earlier try of a firing that tries again, whose
    /// function the engine abandoned, is let go of too, and nobody is told.
    pub(crate) fn home(&self, completed: Completed) {
        let (tell, late) = {
            let mut came = self.came();
            if completed.try_number() != came.try_number {
                // Let go of outside the lock.
                drop(came);
                drop(completed);
                return;
            }
            came.returned = Some(completed.watch.clock().returned());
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

    /// Tells `tell` when the transition function returns, in place of
    /// whoever was told before: true when it has returned already, and
    /// nothing is sent.
    pub(crate) fn arm(&self, tell: &Sender<Ping>) -> bool {
        let mut came = self.came();
        if came.returned.is_some() {
            return true;
        }
        came.tell = Some(tell.clone());
        false
    }

    /// Tells whoever armed this that something became of the firing though
    /// no result came: its async function's task was let go of, unfinished,
    /// which the net's next call finds.
    pub(crate) fn nudge(&self) {
        let tell = {
            let came = self.came();
            if came.returned.is_some() {
                return;
            }
            came.tell.clone()
        };
        if let Some(tell) = tell {
            // A caller that has stopped listening has gone.
            let _ = tell.send(Ping::Home);
        }
    }

    /// The net started the transition function: its result comes here.
    pub(crate) fn mind(&self) {
        self.came().minded = true;
    }

    /// Whether the net started the transition function, so that its result
    /// comes here.
    pub(crate) fn is_minded(&self) -> bool {
        self.came().minded
    }

    /// Whether the transition function has returned.
    pub(crate) fn has_returned(&self) -> bool {
        self.came().returned.is_some()
    }

    /// Whether the transition function `watch` watches had returned as the
    /// landing `began`.
    pub(crate) fn returned_by(&self, began: &LandingBegan, watch: &FunctionWatch) -> bool {
        let returned = self.came().returned;
        returned.is_some_and(|number| began.after(watch.clock(), number))
    }

    /// What the transition function handed back, taken to be landed.
    pub(crate) fn take(&self) -> Option<Completed> {
        self.came().completed.take()
    }

    /// The firing is between tries, its next try numbered `try_number`: a
    /// result of an earlier try is let go of as it comes, and the next
    /// try's is awaited.
    pub(crate) fn between_tries(&self, try_number: u32) {
        let earlier = {
            let mut came = self.came();
            came.try_number = try_number;
            came.between = true;
            came.returned = None;
            came.completed.take()
        };
        drop(earlier);
    }

    /// The firing's next try is launched.
    pub(crate) fn tried(&self) {
        self.came().between = false;
    }

    /// The number of the try whose result comes here.
    pub(crate) fn try_number(&self) -> u32 {
        self.came().try_number
    }

    /// Whether the firing is between tries.
    pub(crate) fn is_between_tries(&self) -> bool {
        self.came().between && self.outcome.get().is_none()
    }

    /// A cancel of the firing is asked.
    pub(crate) fn ask_cancel(&self) {
        let _ = self.cancel_asked.set(());
    }

    /// Whether its cancel was asked and it has not ended.
    pub(crate) fn cancel_asked(&self) -> bool {
        self.cancel_asked.get().is_some() && self.outcome.get().is_none()
    }

    /// The firing has ended so: kept for every [`Firing`] that holds this.
    pub(crate) fn ended(&self, outcome: Outcome) {
        // Ended once: a second ending is never made.
        let _ = self.outcome.set(outcome);
    }
}
