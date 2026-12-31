//! Where a firing's transition function runs, and how the net knows what
//! became of it: on the caller's thread for an inline transition, on
//! another thread for any other, and in either case watched against its
//! transition's real-time limit, which counts from the launch, and its
//! net-time deadline, if it has one.

use std::any::Any;
use std::num::NonZeroU64;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
#[cfg(test)]
use std::sync::mpsc::RecvTimeoutError;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};
use std::thread;
use std::time::Duration;

use crate::clock::{LandingBegan, RealTime, SharedClock, SystemTime};
use crate::control::Value;
use crate::encapsulated::{Hold, RefusedNets};
use crate::erased::{ErasedOutcome, Function};
use crate::error::{
    DeadlineFailed, DeadlinePassed, HeldLate, LaterFailure, NetError, Panicked, TimedOut,
    failure_text, function_after_its_time,
};
use crate::event::FailureKind;
use crate::ids::{FiringId, NetId, TransitionId};
use crate::place::ErasedToken;
use crate::said::{Quotable, Said};

use super::task::{Stopped, TaskCell, TaskSeat};
use super::{Arg, Holding, LetGo, call_function, loans};

/// The name of a thread started for one firing's transition function, which
/// a panic message and a debugger show.
const FUNCTION_THREAD: &str = "petritype call";

/// How many of the writes refused to one firing's functions are kept for an
/// error that quotes them: a function that goes on past refusal after
/// refusal, a token of its own named in each, keeps no more.
const REFUSED_KEPT: usize = 32;

/// A failure's error, erased.
pub(crate) type BoxedError = Box<dyn std::error::Error + Send + Sync>;

/// A failure's error, erased and shared.
pub(crate) type SharedError = Arc<dyn std::error::Error + Send + Sync>;

/// What a firing's transition function has done, shared by the firing, the
/// net, the thread the function runs on and the function itself, should it
/// [ask for its firing](crate::AskFiring): whether it started and returned,
/// whether in time, and whether the engine abandoned it.
///
/// One lock decides each race between them: a function that starts or
/// returns, and an engine that abandons it, take the lock in turn, so a
/// function never starts once abandoned, and a function the engine abandons
/// is running, or has returned, as the lock found it. A function on a
/// thread has begun once it is handed to its thread, at its firing's
/// launch: abandoned before its thread calls it, it is never called, and
/// its thread lets go of it as it reaches it, which counts as its return
/// ([`release`](FunctionWatch::release)). So whether a firing's end
/// abandons it never depends on how soon its thread ran.
pub(crate) struct FunctionWatch {
    /// The firing's id in its net.
    pub(crate) firing: FiringId,
    /// The number of the try it watches: 1 for a firing's first, the next
    /// for each try after it ([`for_try`](FunctionWatch::for_try)).
    pub(crate) try_number: u32,
    /// The launch, and the transition's real-time limit after it, as the
    /// real time `source` has passed: when the firing's real time is up.
    /// Unset while the firing is reserved, which has no limit; set once,
    /// at its launch ([`launch`](FunctionWatch::launch)).
    up_at: OnceLock<Duration>,
    /// The source of real time of the clock the firing's net went by at
    /// its start, which its limit is counted on.
    source: RealTime,
    /// The clock the firing's net went by at its start, which its
    /// deadline is on.
    clock: Arc<SharedClock>,
    /// The real time `source` had passed at the launch, set once with
    /// `up_at`, and as the function returned: how long it took
    /// ([`took`](FunctionWatch::took)).
    began: OnceLock<Duration>,
    ended: OnceLock<Duration>,
    /// When it was launched, on its net's clock: set once, with `up_at`.
    launched_at: OnceLock<SystemTime>,
    /// The clock's reading as the transition function returned, or as the
    /// executor of an async one let go of its task: set once, just before
    /// it is marked so.
    returned_at: OnceLock<SystemTime>,
    /// For a timed transition, the due instant the firing was chosen for:
    /// set once, as it is chosen.
    due_at: OnceLock<SystemTime>,
    /// For a batch firing, its times: set once, at its first moment.
    times: OnceLock<u64>,
    /// Its net-time deadline, worked out at its launch, for a transition
    /// that declares one: the instant, or why it failed.
    deadline: OnceLock<Deadline>,
    /// The transition's real-time limit, for the failure's message.
    pub(crate) limit: Duration,
    /// The value its launch handed the transition function, set once with
    /// `up_at`.
    launch_value: OnceLock<Value>,
    phase: Mutex<Phase>,
    /// The note the transition function set
    /// ([`FiringInfo::note`](crate::FiringInfo::note)), told with the
    /// firing's landing. Set only under the lock of `phase`, while the
    /// function runs.
    note: Mutex<Option<String>>,
    /// What to call on the transition function's thread once the function
    /// has returned and its result is with the net, besides what the
    /// outermost net of its tree was given
    /// ([`Net::wake_on_return`](crate::Net::wake_on_return)).
    wakes: Mutex<Wakes>,
    /// Who to tell once the transition function's thread is done with the
    /// firing: a run or a wait that waits for a function the engine
    /// abandoned ([`arm_return`](FunctionWatch::arm_return)).
    waiter: Mutex<Option<std::sync::mpsc::Sender<super::Ping>>>,
    /// For an async function, the task its job was handed to: what the
    /// engine stops it through. Set once, as the job is handed.
    task: OnceLock<Arc<TaskCell>>,
    /// What every loan an async function is handed holds a share of: the
    /// loans still out are its shares but this one.
    loans: Arc<()>,
    /// What first went wrong as the function ended once the engine had
    /// abandoned it, for its
    /// [`FunctionReturned`](crate::Event::FunctionReturned)
    /// ([`keep_late_outcome`](FunctionWatch::keep_late_outcome),
    /// [`keep_late_panic`](FunctionWatch::keep_late_panic)). Set before its
    /// thread or task is done with the firing, so that a net that finds it
    /// returned finds this too; with what it says, for a caller that names
    /// nets its own way, where it is an error of the library's or quotes a
    /// write refused to the function.
    late_error: OnceLock<(String, Option<Box<Said>>)>,
    /// The writes refused to the firing's function, in this try and those
    /// before it, each once, its nets as the hold recorded them: what an
    /// error of the function's own may quote. The first
    /// [`REFUSED_KEPT`] of them.
    refused: Mutex<Vec<Quotable>>,
    /// The function's own failure, or its placement function's, as it
    /// returned late, or a panic of an async function's future as the
    /// engine stopped it: what the limit's words say, and the limit
    /// error's [`source`](std::error::Error::source). Set under the lock of
    /// the phase as it returned, or as the engine stopped it.
    failed_late: OnceLock<SharedError>,
    /// The firing that held its net as it was between tries with its
    /// deadline passed, and has let go of it, the last that did
    /// ([`note_held_late`](FunctionWatch::note_held_late)).
    held_late: Mutex<Option<HeldLate>>,
    /// What the function came to that a firing its limit or a cancel ends
    /// tells after that, as its later failure
    /// ([`FiringFailed::later`](crate::FiringFailed::later)): a write
    /// refused to it that it went on from, taken off its hold where the
    /// engine abandoned it or it returned late; else its own failure as it
    /// returned late ([`finish`](FunctionWatch::finish)), or a panic of its
    /// future as the engine's stop, or its executor, drops it. The first
    /// kept stays.
    came_to: Mutex<Option<CameTo>>,
    /// What the function failed with as it returned in time, or after a
    /// write refused to it, kept as it was marked returned, under the lock
    /// of the phase, sharing its errors with its result: what a cancel or a
    /// drop that finds its result not yet with the net tells after itself
    /// ([`take_in_time`](FunctionWatch::take_in_time)), so that a
    /// function a cancel finds returned is told as one whose result had
    /// come.
    in_time: Mutex<Option<InTime>>,
    /// The letting go of an async function's task by its executor, where it
    /// is told after a limit or a cancel: a panic of its future, dropped
    /// then, is kept as its source.
    let_go_as: OnceLock<Arc<LetGo>>,
    /// The firing's hold, once it lends its function a token's net: where
    /// a refused write is kept until the function returns or the engine
    /// abandons it, whichever comes first, under the lock of the phase.
    hold: OnceLock<Weak<Hold>>,
}

/// What a function came to that its firing, ended by its limit or a
/// cancel, tells after that ([`FunctionWatch::take_came_to`]): the later
/// failure, and the nets a refused write names, as its hold recorded them.
#[derive(Debug)]
pub(crate) struct CameTo {
    pub(crate) later: LaterFailure,
    pub(crate) nets: Option<RefusedNets>,
}

/// What a function that returned in time failed with, or a write refused
/// to it before it returned, as it was marked returned
/// ([`FunctionWatch::take_in_time`]): its own failure or its placement
/// function's, the refusal, and the nets the refusal names.
#[derive(Debug)]
pub(crate) struct InTime {
    failing: Option<ErasedOutcome>,
    refusal: Option<Arc<NetError>>,
    nets: Option<RefusedNets>,
}

impl InTime {
    /// What the function's result carries of this, its failure told with
    /// the refusal as [`with_refusal`](super::with_refusal) tells it, which
    /// asks of the failure's words whether it passes the refusal on; with
    /// the nets the refusal names.
    pub(crate) fn outcome(self) -> (ErasedOutcome, Option<RefusedNets>) {
        let InTime {
            failing,
            refusal,
            nets,
        } = self;
        let failing = failing.unwrap_or(ErasedOutcome::Ok(Vec::new()));
        (super::with_refusal(failing, refusal), nets)
    }
}

/// What a net calls on a transition function's thread when the function of
/// a firing it launched returns
/// ([`Net::wake_on_return`](crate::Net::wake_on_return)).
pub(crate) type Wake = Arc<dyn Fn() + Send + Sync>;

/// What a net was given, known elsewhere while the net has it: gone as the net
/// replaces it, takes it off or is dropped, whatever function in flight calls
/// it still.
pub(crate) type WakeLent = Weak<Wake>;

/// What a transition function's return calls
/// ([`FunctionWatch::wake`]): with the outermost net of the tree it was
/// launched in, which that tree's clock keeps what it was given for.
#[derive(Default)]
struct Wakes {
    /// What the nearest net that has a function was given, its own net first
    /// and then each net around it.
    nearest: Option<Wake>,
    /// The tree its net has entered, or has come to be the outermost net of,
    /// since the launch, whose outermost net is told too.
    entered: Option<Arc<SharedClock>>,
    /// Another net has taken the function on
    /// ([`Net::continue_abandoned`](crate::Net::continue_abandoned)) and was
    /// given something to call: the tree it was launched in is told no more.
    taken_on: bool,
}

/// A firing's net-time deadline, worked out at its launch.
#[derive(Debug, Clone)]
pub(crate) enum Deadline {
    /// The instant by which it must have landed: the first at which it is
    /// late.
    At(SystemTime),
    /// The deadline function failed, which fails the firing at its launch.
    Failed(DeadlineFailed),
}

/// Which of a firing's two limits it ran out of first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Limit {
    /// Its transition's real-time limit.
    RealTime,
    /// Its net-time deadline.
    Deadline,
}

impl std::fmt::Debug for FunctionWatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FunctionWatch")
            .field("firing", &self.firing)
            .field("try_number", &self.try_number)
            .field("up_at", &self.up_at.get())
            .field("launched_at", &self.launched_at.get())
            .field("returned_at", &self.returned_at.get())
            .field("deadline", &self.deadline.get())
            .field("limit", &self.limit)
            .field("launch_value", &self.launch_value.get())
            .field("phase", &self.phase)
            .field("note", &self.note)
            .field("wakes", &self.wakes().nearest.is_some())
            .field("late_error", &self.late_error.get())
            .field("came_to", &self.came_to)
            .field("in_time", &self.in_time)
            .finish()
    }
}

/// See [`FunctionWatch`].
#[derive(Debug, Default, Clone, Copy)]
struct Phase {
    /// The transition function was called.
    started: bool,
    /// The transition function returned: `Some(None)` in time,
    /// `Some(Some(limit))` once it had run out of `limit`, or never
    /// started, its deadline having failed at its launch, `Some(None)` too.
    returned: Option<Option<Limit>>,
    /// The engine abandoned the firing: it failed as out of time, and the
    /// transition function, if it runs, runs on with its result and writes
    /// refused.
    abandoned: bool,
    /// The limit the firing ran out of first, once one is found reached.
    ran_out: Option<Limit>,
    /// The transition function was handed to a thread or a task, which
    /// holds the firing's shares of its tokens until it is done with the
    /// firing.
    handed: bool,
    /// The transition function was handed to a thread ([`Job::send`]): it
    /// has begun, and the engine abandons it, until it returns, whether or
    /// not the thread has called it.
    on_thread: bool,
    /// The transition function's thread is done with the firing
    /// ([`release`](FunctionWatch::release)): the number it was as, among
    /// the returns of its tree.
    released: Option<NonZeroU64>,
    /// The engine stopped its async function between two of its steps as it
    /// abandoned the firing ([`FunctionWatch::abandon`]): nothing runs on.
    stopped: bool,
    /// The executor of an async function let go of its task unfinished:
    /// the firing fails, whatever tries remain, as cancelled, or by the
    /// limit it had run out of by then, which marks the function returned.
    let_go: bool,
    /// A cancel of the firing was asked, or the engine abandoned it first
    /// as it was dropped, not at a limit: what a write it refuses says.
    cancelled: bool,
    /// When the engine first abandoned the firing, its function had begun
    /// and not returned: it is abandoned, listed until it returns and told
    /// returned then, whenever after that it returns, also before the call
    /// that abandoned it ends the firing.
    abandoned_running: bool,
}

impl Phase {
    /// Whether the transition function has begun: called, or handed to a
    /// thread, which counts as begun whether or not the thread has called
    /// it.
    fn begun(&self) -> bool {
        self.started || self.on_thread
    }

    /// Whether the executor of its async function let go of its task before
    /// a limit was reached, a cancel asked or the engine gave it up: no
    /// limit ends the firing from then, however late a call looks.
    fn let_go_in_time(&self) -> bool {
        self.let_go && self.returned.is_none() && !self.abandoned
    }
}

/// What the net makes of a firing whose result it has not been handed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Overdue {
    /// Its time is not up, or its transition function returned in time and
    /// the result waits to be landed.
    No,
    /// It ran out of a limit: it fails, of the kind that limit gives.
    /// `running` says that its function has begun and not returned, and is
    /// abandoned.
    Yes { running: bool },
}

impl FunctionWatch {
    /// The watch of firing `firing`, whose transition's limit is `limit`,
    /// counted on the source of real time of `clock`, the clock of its
    /// net's tree: its time does not count until its
    /// [`launch`](FunctionWatch::launch).
    pub(crate) fn new(firing: FiringId, limit: Duration, clock: Arc<SharedClock>) -> FunctionWatch {
        FunctionWatch {
            firing,
            try_number: 1,
            up_at: OnceLock::new(),
            began: OnceLock::new(),
            ended: OnceLock::new(),
            source: clock.real_time(),
            clock,
            launched_at: OnceLock::new(),
            returned_at: OnceLock::new(),
            due_at: OnceLock::new(),
            times: OnceLock::new(),
            deadline: OnceLock::new(),
            limit,
            launch_value: OnceLock::new(),
            phase: Mutex::default(),
            note: Mutex::default(),
            wakes: Mutex::default(),
            waiter: Mutex::default(),
            task: OnceLock::new(),
            loans: Arc::new(()),
            late_error: OnceLock::new(),
            refused: Mutex::new(Vec::new()),
            failed_late: OnceLock::new(),
            held_late: Mutex::new(None),
            came_to: Mutex::default(),
            in_time: Mutex::default(),
            let_go_as: OnceLock::new(),
            hold: OnceLock::new(),
        }
    }

    /// The watch of try `try_number` of the firing `before` watched an
    /// earlier try of: the same limit, clock, due instant and deadline,
    /// worked out at the firing's first launch, which it keeps to between
    /// tries too; its time does not count until the try's
    /// [`launch`](FunctionWatch::launch).
    pub(crate) fn for_try(before: &FunctionWatch, try_number: u32) -> FunctionWatch {
        let watch = FunctionWatch {
            try_number,
            refused: Mutex::new(before.refused()),
            ..FunctionWatch::new(before.firing, before.limit, Arc::clone(&before.clock))
        };
        if let Some(due_at) = before.due_at() {
            watch.set_due_at(due_at);
        }
        if let Some(times) = before.times() {
            watch.set_times(times);
        }
        if let Some(deadline) = before.deadline.get() {
            let _ = watch.deadline.set(deadline.clone());
        }
        watch
    }

    /// Whether the function returned, or its executor let go of its task,
    /// once the net's clock read later than `instant`.
    pub(crate) fn returned_past(&self, instant: SystemTime) -> bool {
        self.returned_at.get().is_some_and(|at| *at > instant)
    }

    /// The firing's launch at `at`, on its net's clock, with its deadline,
    /// if its transition declares one: its time counts from now, and its
    /// transition function is handed `value`. Once; a second call changes
    /// nothing.
    pub(crate) fn launch(&self, value: Value, at: SystemTime, deadline: Option<Deadline>) {
        let began = self.source.elapsed();
        let _ = self.began.set(began);
        let _ = self.up_at.set(began.saturating_add(self.limit));
        let _ = self.launched_at.set(at);
        let _ = self.launch_value.set(value);
        if let Some(deadline) = deadline {
            let _ = self.deadline.set(deadline);
        }
    }

    /// The real time from the launch of the try to its function's return, on
    /// the source its limit is counted on; `None` before then.
    pub(crate) fn took(&self) -> Option<Duration> {
        let ended = *self.ended.get()?;
        Some(ended.saturating_sub(*self.began.get()?))
    }

    /// The real time its source had passed as the try was launched; `None`
    /// before then.
    pub(crate) fn began(&self) -> Option<Duration> {
        self.began.get().copied()
    }

    /// How much real time its source has passed since it had passed `began`.
    pub(crate) fn since(&self, began: Duration) -> Duration {
        self.source.elapsed().saturating_sub(began)
    }

    /// Notes that `held`, letting go of its net now, held it as its deadline
    /// or its real-time limit had passed: what it says as it then fails.
    pub(crate) fn note_held_late(&self, held: HeldLate) {
        *self
            .held_late
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(held);
    }

    /// What [`note_held_late`](FunctionWatch::note_held_late) noted last.
    fn held_late(&self) -> Option<HeldLate> {
        self.held_late
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Sets the due instant the firing was chosen for.
    pub(crate) fn set_due_at(&self, due_at: SystemTime) {
        let _ = self.due_at.set(due_at);
    }

    /// The due instant the firing was chosen for, for a timed transition.
    pub(crate) fn due_at(&self) -> Option<SystemTime> {
        self.due_at.get().copied()
    }

    /// Sets a batch firing's times, at its first moment.
    pub(crate) fn set_times(&self, times: u64) {
        let _ = self.times.set(times);
    }

    /// A batch firing's times; `None` for any other firing.
    pub(crate) fn times(&self) -> Option<u64> {
        self.times.get().copied()
    }

    /// The firing's net-time deadline, on its net's clock: `None` before
    /// its launch, for a transition that declares none, and for one whose
    /// deadline failed.
    pub(crate) fn deadline_at(&self) -> Option<SystemTime> {
        match self.deadline.get() {
            Some(Deadline::At(at)) => Some(*at),
            _ => None,
        }
    }

    /// Whether the firing's transition function never starts, as its launch
    /// decides: its deadline failed, or is the launch instant, which the
    /// clock reads already. Such a firing ends in the call that launched
    /// it, on whatever seat.
    pub(crate) fn refused_at_launch(&self) -> bool {
        match self.deadline.get() {
            Some(Deadline::Failed(_)) => true,
            Some(Deadline::At(deadline)) => self.launched_at().is_some_and(|at| *deadline <= at),
            None => false,
        }
    }

    /// Why the firing's deadline failed at its launch, if it did: what the
    /// firing fails with, its transition function never called.
    pub(super) fn deadline_failed(&self) -> Option<DeadlineFailed> {
        match self.deadline.get() {
            Some(Deadline::Failed(failed)) => Some(failed.clone()),
            _ => None,
        }
    }

    /// Whether the firing was launched.
    pub(crate) fn is_launched(&self) -> bool {
        self.up_at.get().is_some()
    }

    /// When the firing was launched, on its net's clock: `None` before its
    /// launch.
    pub(crate) fn launched_at(&self) -> Option<SystemTime> {
        self.launched_at.get().copied()
    }

    /// The value its launch handed the transition function: [`Value::None`]
    /// for a launch that handed none, and before the launch.
    pub(crate) fn launch_value(&self) -> &Value {
        self.launch_value.get().unwrap_or(&Value::None)
    }

    /// Sets the firing's note to `text`, in place of any before it, and
    /// clears it for an empty text, until the transition function returns:
    /// a note set after that, by a copy of its firing it kept, is dropped.
    /// Under the lock of the phase, so that the function's return decides
    /// the race. The note of a firing that fails, an abandoned one among
    /// them, is never taken.
    pub(crate) fn set_note(&self, text: &str) {
        let phase = self.phase();
        if phase.returned.is_some() {
            return;
        }
        let note = (!text.is_empty()).then(|| text.to_owned());
        *self.note.lock().unwrap_or_else(PoisonError::into_inner) = note;
    }

    /// The note the transition function set, taken for the firing's
    /// landing.
    pub(crate) fn take_note(&self) -> Option<String> {
        self.note
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    fn wakes(&self) -> std::sync::MutexGuard<'_, Wakes> {
        self.wakes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Has the transition function's return call `wake` from now on, what
    /// the nearest net that has a function was given, or nothing of that
    /// kind. What it called before is let go of outside the lock, being the
    /// program's.
    pub(crate) fn set_wake(&self, wake: Option<Wake>) {
        let before = std::mem::replace(&mut self.wakes().nearest, wake);
        drop(before);
    }

    /// Notes that the function's net is in the tree of `tree` from now: its
    /// outermost net is told of the return, with that of the tree it was
    /// launched in.
    pub(crate) fn enter(&self, tree: &Arc<SharedClock>) {
        self.wakes().entered = Some(Arc::clone(tree));
    }

    /// Notes that a net that has taken the function on was given something to
    /// call: the tree it was launched in is told no more.
    pub(crate) fn take_on(&self) {
        self.wakes().taken_on = true;
    }

    /// Calls what the transition function's return calls: what the nearest
    /// net was given, what the outermost net of the tree it was launched in
    /// was, and, where its net is in another tree since, what the outermost
    /// net there was, each once. On the function's thread, once its result
    /// is with the net, and with no lock held. A panic of one stops here, as an
    /// observer's does, and is logged at error level: the others are still
    /// called, the firing lands, and a run's worker, which may have been handed
    /// its next function already, goes on.
    pub(crate) fn wake(&self) {
        let (nearest, entered, taken_on) = {
            let wakes = self.wakes();
            (wakes.nearest.clone(), wakes.entered.clone(), wakes.taken_on)
        };
        let launched_in = if taken_on { None } else { self.clock.wake() };
        let entered = entered.and_then(|tree| tree.wake());
        let calls = [nearest, launched_in, entered];
        for (at, wake) in calls.iter().enumerate() {
            let Some(wake) = wake else { continue };
            let called = |earlier: &Wake| Arc::ptr_eq(earlier, wake);
            if calls[..at].iter().flatten().any(called) {
                continue;
            }
            if let Err(panic) = catch_unwind(AssertUnwindSafe(|| wake())) {
                log::error!(
                    "the function given to wake_on_return failed when told that the function of \
                     firing {} returned: it {}; the net carried on, and what that function was \
                     to wake may not know of the return",
                    self.firing,
                    Panicked::from_payload(panic)
                );
            }
        }
    }

    fn phase(&self) -> std::sync::MutexGuard<'_, Phase> {
        self.phase.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The real time left before the firing's real-time limit is reached,
    /// by its source: zero once it is, and the whole limit before its
    /// launch.
    pub(crate) fn time_left(&self) -> Duration {
        self.up_at.get().map_or(self.limit, |up_at| {
            up_at.saturating_sub(self.source.elapsed())
        })
    }

    /// The real time until the firing runs out of either limit, as a wait
    /// for it wakes: the real time left before its real-time limit, or
    /// until its net's clock reads its deadline, whichever is sooner; a
    /// clock that stands still never reaches its deadline by waiting. The
    /// longest length there is for one whose executor let go of its task in
    /// time, which no limit ends: the task tells the wait once it is done.
    pub(crate) fn ends_in(&self) -> Duration {
        if self.phase().let_go_in_time() {
            return Duration::MAX;
        }
        let left = self.time_left();
        match self.deadline_at() {
            Some(deadline) => self
                .clock
                .real_time_until(deadline)
                .map_or(left, |until| until.min(left)),
            None => left,
        }
    }

    /// The limit the firing has run out of, if it has run out of one by
    /// now: the one found passed first, kept once found so that the answer
    /// never changes. Found by the net as it looks at the firing, by the
    /// transition function's start, by a write refused to it and by its
    /// return. Never before its launch, nor for one whose executor let go of
    /// its task before then.
    pub(crate) fn ran_out(&self) -> Option<Limit> {
        if let Some(limit) = self.phase().ran_out {
            return Some(limit);
        }
        let passed = self.passed()?;
        let mut phase = self.phase();
        if phase.let_go_in_time() {
            return phase.ran_out;
        }
        Some(*phase.ran_out.get_or_insert(passed))
    }

    /// The limit the firing has passed by now, found afresh and kept
    /// nowhere: its real-time limit, counted on its source from its
    /// launch, or its deadline, once its net's clock reads it. Where both
    /// are passed, the real-time limit: nothing says which was reached
    /// first.
    fn passed(&self) -> Option<Limit> {
        // Worked out outside the lock of the phase, which is never held
        // while the clock's lock is taken.
        if self
            .up_at
            .get()
            .is_some_and(|&up_at| self.source.elapsed() >= up_at)
        {
            return Some(Limit::RealTime);
        }
        self.deadline_at()
            .is_some_and(|deadline| self.clock.now() >= deadline)
            .then_some(Limit::Deadline)
    }

    /// The limit the firing ran out of, which the engine failed it for:
    /// the one found first, and its real-time limit where none was, as for
    /// a firing given up at its limit before the deadline was looked at.
    pub(crate) fn limit_reached(&self) -> Limit {
        self.ran_out().unwrap_or(Limit::RealTime)
    }

    /// The kind of failure of a firing that ran out of a limit, as
    /// [`ran_out_failure`](FunctionWatch::ran_out_failure) gives it.
    pub(crate) fn ran_out_kind(&self) -> FailureKind {
        match self.limit_reached() {
            Limit::RealTime => FailureKind::TimedOut,
            Limit::Deadline => FailureKind::DeadlinePassed,
        }
    }

    /// The kind of failure of a firing that ran out of a limit, and its
    /// error: a [`TimedOut`] for its real-time limit, a
    /// [`DeadlinePassed`] for its deadline. `abandoned` says that the
    /// engine abandoned its function, begun and not returned, and
    /// `between` that the firing was between tries; otherwise whether its
    /// function had begun is read here, the engine having given the firing
    /// up ([`given_up`](FunctionWatch::given_up)) or its function having
    /// returned, so that the answer is final.
    pub(crate) fn ran_out_failure(
        &self,
        transition: TransitionId,
        name: String,
        (abandoned, between): (bool, bool),
    ) -> (FailureKind, BoxedError) {
        let (begun, stopped, failure) = {
            let phase = self.phase();
            let begun = abandoned || phase.started;
            // An async function the engine stopped before it returned, its
            // code not running on.
            let stopped =
                !abandoned && phase.started && phase.returned.is_none() && self.is_async();
            // What one that failed as it returned late, or was stopped,
            // failed with, whichever call looks.
            let failure = if abandoned {
                None
            } else {
                self.failed_late.get().cloned()
            };
            (begun, stopped, failure)
        };
        match self.limit_reached() {
            // A try's real-time limit counts only while it runs, so a
            // firing between tries never runs out of it.
            Limit::RealTime => (
                FailureKind::TimedOut,
                Box::new(TimedOut {
                    firing: self.firing,
                    transition,
                    name,
                    limit: self.limit,
                    begun,
                    abandoned,
                    held_by: self.held_late(),
                    stopped,
                    failure,
                }),
            ),
            Limit::Deadline => (
                FailureKind::DeadlinePassed,
                Box::new(DeadlinePassed {
                    firing: self.firing,
                    transition,
                    name,
                    deadline_at: self
                        .deadline_at()
                        .expect("a firing past its deadline has one"),
                    begun,
                    abandoned,
                    between,
                    held_by: self.held_late(),
                    // Its transition function never started, on whatever
                    // seat: the launch ended the firing.
                    at_launch: !begun && self.refused_at_launch(),
                    stopped,
                    failure,
                }),
            ),
        }
    }

    /// Whether the engine has abandoned the firing, a cancel of it is
    /// asked, or it has run out of a limit, which the clocks say before the
    /// engine notices: what a transition function that asked for its firing
    /// reads. Asking finds no
    /// limit for the engine: the net's own look decides which ended the
    /// firing.
    pub(crate) fn abandoned(&self) -> bool {
        // The lock let go of before `passed` is worked out.
        let phase = *self.phase();
        phase.abandoned || phase.cancelled || phase.ran_out.is_some() || self.passed().is_some()
    }

    /// A cancel of the firing is asked: from now every write of its
    /// function is refused as cancelled, and the firing reads abandoned.
    /// Asked of a firing in flight that no limit has ended, which the
    /// cancel then ends, and of one that waits in a net held by its token,
    /// which a later call ends ([`Flight::is_left`](crate::transition::Flight::is_left)).
    pub(crate) fn ask_cancel(&self) {
        self.phase().cancelled = true;
    }

    /// Why the firing is [`abandoned`](FunctionWatch::abandoned), as its
    /// function's refused write says it: cancelled, where a cancel was asked
    /// or a drop abandoned it first, else by the limit it ran out of, found and
    /// kept here if the engine has not noticed it yet, so that the firing
    /// ends by the same one. `None` while it is not.
    pub(crate) fn abandoned_as(&self) -> Option<FailureKind> {
        let phase = *self.phase();
        if phase.cancelled {
            return Some(FailureKind::Cancelled);
        }
        if !phase.abandoned && phase.ran_out.is_none() && self.passed().is_none() {
            return None;
        }
        Some(match self.ran_out() {
            Some(Limit::RealTime) => FailureKind::TimedOut,
            Some(Limit::Deadline) => FailureKind::DeadlinePassed,
            None => FailureKind::Cancelled,
        })
    }

    /// Marks the transition function started, and says whether it may
    /// start: not once the engine has abandoned the firing, nor once it has
    /// run out of a limit, when it could only be late and the engine
    /// abandons it here. A thread that may not start it lets go of it, as
    /// it does of one that returned.
    pub(super) fn begin(&self) -> bool {
        let ran_out = self.ran_out().is_some();
        let mut phase = self.phase();
        if phase.abandoned || ran_out {
            // Abandoned here first, a function its thread has begun is
            // abandoned as it runs, and told returned as its thread lets
            // go of it.
            if !std::mem::replace(&mut phase.abandoned, true) {
                phase.abandoned_running = phase.begun() && phase.returned.is_none();
            }
            return false;
        }
        phase.started = true;
        true
    }

    /// Marks the function returned with `outcome`, late if it has run out
    /// of a limit, and hands back what goes on with its result, told with
    /// a write a net of `hold`, its firing's, refused it
    /// ([`with_refusal`](super::with_refusal)).
    ///
    /// Under the lock that marks it returned, so that whichever call ends
    /// the firing finds it so: the refusal is taken off the hold, unless
    /// the engine has abandoned the function, and took it then. A function
    /// that returned late, and that the engine has not abandoned, fails its
    /// firing by the limit whatever it came to: the refusal, else its own
    /// failure or its placement function's, is kept here
    /// ([`take_came_to`](FunctionWatch::take_came_to)), and what goes on holds
    /// no failure. One that returned in time with a failure, or after a
    /// refusal, keeps that here too, sharing its errors with what goes on,
    /// for a cancel or a drop of its firing that finds its result not yet
    /// with the net ([`take_in_time`](FunctionWatch::take_in_time)).
    /// A token it made is let go of with its result, outside the lock.
    pub(super) fn finish(&self, outcome: ErasedOutcome, hold: Option<&Hold>) -> ErasedOutcome {
        let late = self.ran_out();
        let _ = self.ended.set(self.source.elapsed());
        let _ = self.returned_at.set(self.clock.now());
        let (outcome, refusal) = {
            let mut phase = self.phase();
            phase.returned = Some(late);
            let refusal = || hold.and_then(Hold::take_refusal).map(Arc::new);
            if phase.abandoned {
                drop(phase);
                // What it wrote once abandoned was refused, and is told, if
                // at all, with its return.
                return super::with_refusal(outcome, refusal());
            }
            let refusal = refusal();
            let nets = refusal.as_ref().and(hold.and_then(Hold::refused_nets));
            if late.is_none() {
                let failing = outcome.failing();
                if refusal.is_some() || failing.is_some() {
                    *self.in_time.lock().unwrap_or_else(PoisonError::into_inner) = Some(InTime {
                        failing,
                        refusal: refusal.clone(),
                        nets,
                    });
                }
                (outcome, refusal)
            } else {
                let outcome = match refusal {
                    Some(refusal) => ErasedOutcome::Refused(Box::new((refusal, outcome))),
                    None => outcome,
                };
                let (told, mut rest) = told_after(outcome);
                if let Some((later, refused)) = told {
                    // Its own failure, or its placement function's, as it
                    // returned late, which its limit says and keeps as its
                    // source: the one told after it, or, after a refusal,
                    // the one that follows the refusal, which is told no
                    // more.
                    let own = if refused {
                        own_failure(&mut rest)
                    } else {
                        Some(Arc::clone(&later.error))
                    };
                    if let Some(own) = own {
                        let _ = self.failed_late.set(own);
                    }
                    let nets = if refused { nets } else { None };
                    self.keep_came_to(CameTo { later, nets });
                }
                return rest;
            }
        };
        super::with_refusal(outcome, refusal)
    }

    /// What the function failed with of its own as it returned late, or as
    /// the engine stopped it ([`failed_late`](FunctionWatch#structfield.failed_late)).
    pub(crate) fn failed_late(&self) -> Option<SharedError> {
        self.failed_late.get().cloned()
    }

    /// Keeps `failure`, a panic of an async function's future as the
    /// engine or its executor stopped it, as what it came to, of its
    /// transition function, told after what ended its firing and the
    /// source of a limit that did. Where the letting go itself is told so
    /// ([`let_go_by_executor`](FunctionWatch::let_go_by_executor)), the
    /// source of that.
    pub(crate) fn keep_stopped_failure(&self, failure: SharedError) {
        if let Some(let_go) = self.let_go_as.get() {
            let _ = let_go.panicked.set(failure);
            return;
        }
        let _ = self.failed_late.set(Arc::clone(&failure));
        self.keep_came_to(CameTo {
            later: LaterFailure::shared(FailureKind::TransitionFunction, failure),
            nets: None,
        });
    }

    /// Keeps `came_to` as what the function came to, unless something is
    /// kept already ([`came_to`](FunctionWatch#structfield.came_to)).
    pub(crate) fn keep_came_to(&self, came_to: CameTo) {
        self.came_to
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get_or_insert(came_to);
    }

    /// What the function came to that a firing its limit or a cancel
    /// ended tells after that, taken out: `None` when it came to nothing
    /// such, or has not returned.
    pub(crate) fn take_came_to(&self) -> Option<CameTo> {
        self.came_to
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// What the function failed with as it returned in time, or a write
    /// refused to it before then, taken out: for a cancel or a drop of its
    /// firing that finds the function returned and its result not yet with
    /// the net, which tells it after itself as it would tell that result
    /// ([`InTime::outcome`]), and let go of by one that finds the result.
    /// `None` for a function that returned a result alone, late or not at
    /// all.
    pub(crate) fn take_in_time(&self) -> Option<InTime> {
        self.in_time
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }

    /// The firing's `hold`, which its function's refused writes are kept
    /// on. Once.
    pub(crate) fn hold_by(&self, hold: &Arc<Hold>) {
        let _ = self.hold.set(Arc::downgrade(hold));
    }

    /// Marks the firing abandoned, under the lock of `phase`, the first
    /// time: a function that runs on then, begun and not returned, has a
    /// write refused to it that it went on from taken off its hold here,
    /// before it can find itself abandoned as it returns, and kept as what
    /// it came to. The hold, to be let go of once the lock is.
    fn abandon_in(&self, phase: &mut Phase) -> Option<Arc<Hold>> {
        if std::mem::replace(&mut phase.abandoned, true)
            || !phase.begun()
            || phase.returned.is_some()
        {
            return None;
        }
        phase.abandoned_running = true;
        let hold = self.hold.get().and_then(Weak::upgrade)?;
        if let Some(refusal) = hold.take_refusal() {
            let nets = hold.refused_nets();
            let (told, _) = told_after(ErasedOutcome::Refused(Box::new((
                Arc::new(refusal),
                ErasedOutcome::Ok(Vec::new()),
            ))));
            if let Some((later, _)) = told {
                self.keep_came_to(CameTo { later, nets });
            }
        }
        Some(hold)
    }

    /// Keeps `refusal`, a write refused to the function, which names
    /// `nets`, for an error of the function's own that quotes it.
    pub(crate) fn keep_refused(&self, refusal: &NetError, nets: RefusedNets) {
        let mut kept = self.refused.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.len() < REFUSED_KEPT {
            let refusal = Quotable::of(refusal, Some(nets));
            if !kept.contains(&refusal) {
                kept.push(refusal);
            }
        }
    }

    /// The writes refused to the firing's function, in this try and those
    /// before it ([`keep_refused`](FunctionWatch::keep_refused)).
    pub(crate) fn refused(&self) -> Vec<Quotable> {
        self.refused
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Calls `keep` under the lock of the phase, unless the engine has
    /// abandoned the function: how a refusal the function met is kept on
    /// its firing's hold, judged against the abandonment, which takes what
    /// the hold keeps under the same lock
    /// ([`abandon_in`](FunctionWatch::abandon_in)). `keep` takes no lock but
    /// the hold's own.
    pub(crate) fn unless_abandoned(&self, keep: impl FnOnce()) {
        let phase = self.phase();
        if !phase.abandoned {
            keep();
        }
    }

    /// Marks a firing whose deadline failed at its launch as returned in
    /// time, its transition function never called: it fails as it lands, of
    /// kind [`NetFunction`](crate::FailureKind::NetFunction).
    pub(super) fn refuse_start(&self) {
        self.phase().returned = Some(None);
    }

    /// For a caller that waited for the transition function until it ran
    /// out of a limit and got no result: true if the function has returned
    /// meanwhile, its result on its way; otherwise the engine abandons the
    /// firing here, and its function, called or not, is abandoned.
    #[cfg(test)]
    pub(super) fn give_up(&self) -> bool {
        let mut phase = self.phase();
        if phase.returned.is_some() {
            return true;
        }
        let hold = self.abandon_in(&mut phase);
        drop(phase);
        drop(hold);
        false
    }

    /// Whether the engine has given the firing up: abandoned it at a
    /// limit, or refused to start its transition function once it had run
    /// out of one. The flag alone, not the clocks.
    pub(crate) fn given_up(&self) -> bool {
        self.phase().abandoned
    }

    /// Keeps how `outcome`, what the function came to, went wrong, for its
    /// return to tell, when the engine has given the firing up: called as
    /// the function ends, before its thread or task is done with the
    /// firing. Asked once the function has returned, and for an async one
    /// once its task can no longer be stopped inside a step, so that a
    /// function the engine abandons is found given up here; one found given
    /// up that the engine does not abandon, as it returned first, keeps
    /// what nothing reads.
    pub(crate) fn keep_late_outcome(&self, outcome: &ErasedOutcome) {
        if self.given_up()
            && let Some(error) = went_wrong(outcome)
        {
            self.keep_late_error(error);
        }
    }

    /// Keeps `error` as what first went wrong as the function ended once
    /// abandoned, with what it says ([`late_said`](FunctionWatch::late_said)):
    /// as a [`Failed`](crate::Event::Failed)'s error, what the library's own
    /// says, and one that quotes a write refused to the function, what that
    /// refusal does.
    fn keep_late_error(&self, error: &(dyn std::error::Error + 'static)) {
        let text = failure_text(error, None);
        let said = Said::told(error, None, &self.refused()).map(Box::new);
        let _ = self.late_error.set((text, said));
    }

    /// Keeps the panic `payload`, caught as what the function came to was
    /// let go of, for its return to tell, when the engine has given the
    /// firing up, as [`keep_late_outcome`](FunctionWatch::keep_late_outcome)
    /// does: a late result's token whose `Drop` panics, or an abandoned
    /// async function's future whose `Drop` panics as the engine stops it.
    /// Handed back for any other firing, whose panic is no late error.
    pub(crate) fn keep_late_panic(
        &self,
        payload: Box<dyn Any + Send>,
    ) -> Result<(), Box<dyn Any + Send>> {
        if !self.given_up() {
            return Err(payload);
        }
        let panicked = Panicked::from_payload(payload);
        self.keep_late_error(&panicked);
        Ok(())
    }

    /// What first went wrong as the function ended once the engine had
    /// abandoned it, if anything did: what its
    /// [`FunctionReturned`](crate::Event::FunctionReturned) tells.
    pub(crate) fn late_error(&self) -> Option<String> {
        self.late_error.get().map(|(text, _)| text.clone())
    }

    /// What [`late_error`](FunctionWatch::late_error) says, for a caller that
    /// names nets its own way, where it is the library's or quotes a write
    /// refused to the function: `None` otherwise.
    pub(crate) fn late_said(&self) -> Option<Box<Said>> {
        self.late_error.get().and_then(|(_, said)| said.clone())
    }

    /// Whether the transition function returned after it had run out of a
    /// limit. False for one that has not returned.
    pub(crate) fn returned_late(&self) -> bool {
        matches!(self.phase().returned, Some(Some(_)))
    }

    /// Whether the firing is out of a limit now: for one whose function has
    /// returned, whether it was as it returned. Abandons nothing.
    pub(crate) fn is_late(&self) -> bool {
        let returned = self.phase().returned;
        returned.map_or_else(|| self.ran_out().is_some(), |late| late.is_some())
    }

    /// Whether the function has returned, the firing out of no limit then.
    pub(crate) fn returned_in_time(&self) -> bool {
        matches!(self.phase().returned, Some(None))
    }

    /// Whether the function has returned.
    pub(crate) fn returned(&self) -> bool {
        self.phase().returned.is_some()
    }

    /// Marks the transition function's thread done with the firing: the
    /// function has returned, and every share of a token it held is let go
    /// of or handed on.
    pub(crate) fn release(&self) {
        {
            let mut phase = self.phase();
            phase.released.get_or_insert_with(|| self.clock.returned());
        }
        let waiter = self
            .waiter
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(waiter) = waiter {
            // A waiter that has stopped listening has gone.
            let _ = waiter.send(super::Ping::Home);
        }
    }

    /// Tells `tell` once the transition function's thread is done with the
    /// firing, in place of whoever was told before: true when it is done
    /// already, and nothing is sent.
    pub(crate) fn arm_return(&self, tell: &std::sync::mpsc::Sender<super::Ping>) -> bool {
        let mut waiter = self.waiter.lock().unwrap_or_else(PoisonError::into_inner);
        if self.released() {
            return true;
        }
        *waiter = Some(tell.clone());
        false
    }

    /// Whether the transition function's thread is done with the firing
    /// ([`release`](FunctionWatch::release)): what lets a net count an
    /// abandoned function returned and the tokens it held free.
    pub(crate) fn released(&self) -> bool {
        self.phase().released.is_some()
    }

    /// [`released`](FunctionWatch::released), as the landing `began` judges
    /// it.
    pub(crate) fn released_by(&self, began: &LandingBegan) -> bool {
        let released = self.phase().released;
        released.is_some_and(|number| began.after(&self.clock, number))
    }

    /// The clock of the tree the firing was launched in.
    pub(crate) fn clock(&self) -> &Arc<SharedClock> {
        &self.clock
    }

    /// Whether a thread the transition function was handed to may still
    /// hold a share of a token the firing held: handed one, and not yet
    /// done with the firing.
    pub(crate) fn held_by_thread(&self) -> bool {
        let phase = self.phase();
        phase.handed && phase.released.is_none()
    }

    /// The net's verdict on a firing in flight whose result it has not
    /// been handed: a transition function that returned late, or one that
    /// has run out of a limit, fails, and the engine abandons it here.
    pub(crate) fn overdue(&self) -> Overdue {
        let ran_out = self.ran_out().is_some();
        let mut phase = self.phase();
        match phase.returned {
            Some(None) => Overdue::No,
            Some(Some(_)) => Overdue::Yes { running: false },
            None if phase.abandoned || ran_out => {
                let hold = self.abandon_in(&mut phase);
                let running = phase.begun();
                drop(phase);
                drop(hold);
                Overdue::Yes { running }
            }
            None => Overdue::No,
        }
    }

    /// The net abandons a firing whose result it was handed without one:
    /// whether its function, begun, had not returned when the engine first
    /// abandoned it, here or at a look before ([`overdue`](FunctionWatch::overdue),
    /// [`give_up`](FunctionWatch::give_up)), and is abandoned, though it may
    /// have returned since: it is told returned. A
    /// function on a thread has begun once handed to it, called or not; an
    /// async function is stopped here ([`TaskCell::stop`]): its future
    /// dropped at once when its task is between steps, the task done with
    /// the firing, a panic of it kept as what it came to, and it runs on,
    /// abandoned, only while the step it is in has not returned; one that
    /// had returned when the engine first abandoned it, its task not yet
    /// done with the step, is not. `cancel` says it is cancelled or
    /// dropped, which, where nothing abandoned it before, its refused
    /// writes say.
    pub(crate) fn abandon(&self, cancel: bool) -> bool {
        let (running, returned, hold) = {
            let mut phase = self.phase();
            if cancel && !phase.abandoned {
                phase.cancelled = true;
            }
            let hold = self.abandon_in(&mut phase);
            // As the engine first abandoned it: a function that has
            // returned since, before the call that abandoned it ends its
            // firing, is abandoned all the same, and told returned.
            (phase.abandoned_running, phase.returned.is_some(), hold)
        };
        drop(hold);
        let Some(task) = self.task.get() else {
            return running;
        };
        match task.stop() {
            // Past the function's return its step only hands its result
            // on: the function runs no more.
            Stopped::InStep => running || !returned,
            Stopped::Dropped => {
                self.phase().stopped = true;
                self.release();
                false
            }
            // Ended since it was abandoned, it runs no more but is told
            // returned; a task its executor let go of runs nothing on, nor
            // does one stopped here before, by a cancel that left the firing
            // in a net an abandoned function kept.
            Stopped::Over => running && !self.let_go() && !self.phase().stopped,
        }
    }

    /// What became of the async function a cancel of the firing stopped, once
    /// [`abandon`](FunctionWatch::abandon) has said that it does not run
    /// on, in a limit's words: stopped, or never begun. `None` where the
    /// cancel stopped none: a function on a thread or inline, one that had
    /// returned, and one whose executor had let go of its task.
    pub(crate) fn stopped_by_cancel(&self) -> Option<&'static str> {
        if !self.is_async() {
            return None;
        }
        let phase = *self.phase();
        if phase.returned.is_some() || phase.let_go {
            return None;
        }
        let begun = phase.started;
        Some(function_after_its_time(begun, false, false, begun, false))
    }

    /// What a loan an async function is handed holds, so that the net can
    /// tell when every one of them is dropped.
    pub(crate) fn loan_guard(&self) -> Arc<()> {
        Arc::clone(&self.loans)
    }

    /// How many loans an async function was handed are still out: held by
    /// its future, or moved out of it.
    pub(crate) fn loans_out(&self) -> usize {
        Arc::strong_count(&self.loans) - 1
    }

    /// Whether the firing's function is async and its job was handed to
    /// its task.
    pub(crate) fn is_async(&self) -> bool {
        self.task.get().is_some()
    }

    /// The job of an async function was handed to `task`, which holds the
    /// firing's shares from here until it is done with the firing.
    pub(crate) fn handed_to(&self, task: Arc<TaskCell>) {
        let _ = self.task.set(task);
        self.phase().handed = true;
    }

    /// The executor of an async function let go of its task unfinished.
    ///
    /// Let go of past a limit of its firing, or once a cancel of it is
    /// asked, the function ended then, failing with that ([`LetGo`]): what
    /// is told after the limit or the cancel, and its source. Judged now,
    /// so that it never depends on when a call looks. One the engine had
    /// given up by now was stopped by the engine, which nothing here
    /// changes.
    pub(crate) fn let_go_by_executor(&self) {
        // Finds a limit passed by now, outside the lock taken next.
        self.ran_out();
        let _ = self.returned_at.set(self.clock.now());
        let mut phase = self.phase();
        phase.let_go = true;
        if phase.abandoned || (phase.ran_out.is_none() && !phase.cancelled) {
            return;
        }
        phase.returned = Some(phase.ran_out);
        let let_go = Arc::new(LetGo::default());
        let _ = self.let_go_as.set(Arc::clone(&let_go));
        let _ = self.failed_late.set(Arc::clone(&let_go) as SharedError);
        self.keep_came_to(CameTo {
            later: LaterFailure::shared(FailureKind::TransitionFunction, let_go),
            nets: None,
        });
    }

    /// Whether the executor of an async function let go of its task
    /// unfinished, whenever it did.
    pub(crate) fn let_go(&self) -> bool {
        self.phase().let_go
    }

    /// Whether the executor of an async function let go of its task
    /// unfinished, before its firing ran out of a limit: the firing fails
    /// as cancelled, whatever tries remain.
    pub(crate) fn let_go_in_time(&self) -> bool {
        self.phase().let_go_in_time()
    }

    /// Where the executor of an async function let go of its task before
    /// its firing ran out of a limit or a cancel of it was asked: that, as
    /// what a cancel that then ends the firing tells after itself, a panic
    /// of its future as it was dropped its source.
    pub(crate) fn let_go_failure(&self) -> Option<SharedError> {
        if !self.let_go_in_time() {
            return None;
        }
        let let_go = LetGo::default();
        if let Some(panicked) = self.failed_late() {
            let _ = let_go.panicked.set(panicked);
        }
        Some(Arc::new(let_go))
    }

    /// Whether the executor of an async function let go of its task
    /// unfinished, its firing out of a limit by then: the firing fails by
    /// that limit, whatever tries remain.
    pub(crate) fn let_go_late(&self) -> bool {
        let phase = self.phase();
        phase.let_go && matches!(phase.returned, Some(Some(_)))
    }

    /// Whether a wait for this function would block the only thread that
    /// can run it: it is async, its executor runs tasks only on the calling
    /// thread, and its task is not done with the firing.
    pub(crate) fn would_block(&self) -> bool {
        self.task
            .get()
            .is_some_and(|task| task.on_the_calling_thread())
            && !self.released()
    }
}

/// Whether a clock can count `limit`: what the build asks of every
/// real-time limit and every interval to ask again after. Half of the
/// longest length there is, so that the real time a source has passed,
/// however long it runs, never takes a limit counted from it past what a
/// length can hold.
pub(crate) fn countable(limit: Duration) -> bool {
    limit <= Duration::MAX / 2
}

/// Where a firing's transition function runs.
pub(crate) enum Seat {
    /// On the thread that runs or starts the firing: an inline transition.
    Inline,
    /// On a thread waiting for its job: one started for this firing at its
    /// launch, or a driver's worker.
    Thread(Sender<Job>),
    /// For an async function, in a task of the program's executor, spawned
    /// at its launch and waiting for its job.
    Task(TaskSeat),
}

/// What starts the thread a launch hands a transition function to: it runs
/// the work it is handed on a new thread and returns, or says why no thread
/// could be had. A net is built with [`start_thread`]; the library's own
/// tests set another with `Net::set_thread_starter`.
pub(crate) type ThreadStarter = fn(Box<dyn FnOnce() + Send>) -> std::io::Result<()>;

/// The library's own [`ThreadStarter`]: a thread named `petritype call`.
///
/// # Errors
///
/// The system's refusal to start a thread, and in a browser, which has no
/// threads, always.
pub(crate) fn start_thread(work: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    thread::Builder::new()
        .name(String::from(FUNCTION_THREAD))
        .spawn(work)
        .map(drop)
}

impl Seat {
    /// A thread of its own for one firing's transition function, started
    /// now by `start` and waiting for its job, which ends once that job is
    /// done or once the firing is dropped unstarted.
    ///
    /// # Errors
    ///
    /// What `start` says when it cannot start one.
    pub(crate) fn own_thread(start: ThreadStarter) -> std::io::Result<Seat> {
        let (jobs, queue) = mpsc::channel::<Job>();
        start(Box::new(move || {
            for job in queue {
                job.run();
            }
        }))?;
        Ok(Seat::Thread(jobs))
    }
}

/// A transition function handed to a thread, with everything it is lent and
/// what to do with what comes back.
pub(crate) struct Job {
    pub(crate) work: Work,
    /// Called with what came back, on the thread that ran the transition
    /// function.
    pub(crate) then: Box<dyn FnOnce(Returned) + Send>,
}

impl Job {
    /// Hands this job to the thread waiting on `jobs`, which holds the
    /// firing's shares from here until it is done with the firing. Its
    /// transition function has begun from here.
    pub(crate) fn send(self, jobs: &Sender<Job>) {
        {
            let mut phase = self.work.watch.phase();
            phase.handed = true;
            phase.on_thread = true;
        }
        jobs.send(self).expect(WAITING);
    }

    /// Runs the transition function, unless the engine has abandoned the
    /// firing or its time is up, when the thread lets go of it uncalled,
    /// hands on what came back, and then calls what the function's return
    /// calls ([`FunctionWatch::wake`]).
    pub(crate) fn run(self) {
        let Job { work, then } = self;
        let watch = Arc::clone(&work.watch);
        // Done with the firing however `then` ends, a panic of a token's
        // `Drop` included: a function the engine abandoned keeps its net
        // from launching until its thread is done with it.
        let _done = Done(Arc::clone(&watch));
        hand_on(&watch, then, work.run());
    }
}

/// Hands on what came back, `returned`, by `then`, on the thread or the
/// task that ran the function. A panic there is a late result let go of,
/// a token's `Drop` panicking in it: kept for the return of a function the
/// engine abandoned ([`FunctionWatch::keep_late_panic`]), and the thread or
/// task goes on; any other goes on unwinding, as it did uncaught.
pub(crate) fn hand_on(
    watch: &FunctionWatch,
    then: Box<dyn FnOnce(Returned) + Send>,
    returned: Returned,
) {
    if let Err(payload) = catch_unwind(AssertUnwindSafe(|| then(returned)))
        && let Err(payload) = watch.keep_late_panic(payload)
    {
        resume_unwind(payload);
    }
}

/// How the function's `outcome` went wrong: its own `Err` or panic, or its
/// placement function's panic, after any refused write it went on from,
/// which is left out, as every write of an abandoned function is refused.
/// `None` for a result.
fn went_wrong(outcome: &ErasedOutcome) -> Option<&(dyn std::error::Error + 'static)> {
    match outcome {
        ErasedOutcome::Ok(_) => None,
        ErasedOutcome::Err(error) => Some(&**error),
        ErasedOutcome::PlacementPanicked(panicked) => Some(panicked),
        ErasedOutcome::Refused(refused) => went_wrong(&refused.1),
    }
}

/// What a firing its limit or a cancel ended tells after that of
/// `outcome`, what its function came to, and what is left of `outcome`
/// without it: a write refused to the function that it went on from, else
/// its own `Err` or panic, or its placement function's panic; and whether
/// it is the refusal. A write refused because the engine had abandoned
/// the function follows from what ended the firing, and is not told; the
/// function's own failure is told in its place. `None` for a result, and
/// for a deadline that failed at the launch, which no function came to.
pub(crate) fn told_after(outcome: ErasedOutcome) -> (Option<(LaterFailure, bool)>, ErasedOutcome) {
    match outcome {
        ErasedOutcome::Refused(refused) => {
            let (refusal, then) = *refused;
            if matches!(*refusal, NetError::FiringAbandoned { .. }) {
                return told_after(then);
            }
            let later = LaterFailure::shared(FailureKind::TransitionFunction, refusal);
            (Some((later, true)), then)
        }
        ErasedOutcome::Err(error) if !error.is::<DeadlineFailed>() => (
            Some((
                LaterFailure::shared(FailureKind::TransitionFunction, error),
                false,
            )),
            ErasedOutcome::Ok(Vec::new()),
        ),
        ErasedOutcome::PlacementPanicked(panicked) => (
            Some((
                LaterFailure::of(FailureKind::PlacementFunction, Box::new(panicked)),
                false,
            )),
            ErasedOutcome::Ok(Vec::new()),
        ),
        outcome @ (ErasedOutcome::Ok(_) | ErasedOutcome::Err(_)) => (None, outcome),
    }
}

/// The function's own failure, or its placement function's, taken out of
/// `rest`, what is left of its outcome once a refused write is told
/// ([`told_after`]): `None` for a result, which stays.
pub(crate) fn own_failure(rest: &mut ErasedOutcome) -> Option<SharedError> {
    match std::mem::replace(rest, ErasedOutcome::Ok(Vec::new())) {
        ErasedOutcome::Err(error) if !error.is::<DeadlineFailed>() => Some(error),
        ErasedOutcome::PlacementPanicked(panicked) => Some(Arc::new(panicked)),
        other => {
            *rest = other;
            None
        }
    }
}

/// Marks a transition function's thread, a driver's worker among them, or
/// an async function's task, done with its firing as it goes, and calls
/// what the function's return calls.
pub(crate) struct Done(pub(crate) Arc<FunctionWatch>);

impl Drop for Done {
    fn drop(&mut self) {
        self.0.release();
        // The program's code is not called while a panic unwinds.
        if !std::thread::panicking() {
            self.0.wake();
        }
    }
}

/// A firing's transition function and what it is lent: what
/// [`Launched::run`](super::Launched::run) runs here or hands to a thread.
pub(crate) struct Work {
    pub(crate) net: NetId,
    pub(crate) id: FiringId,
    /// Declared before the tokens, as in [`Launched`](super::Launched).
    pub(crate) hold: Option<Arc<Hold>>,
    pub(crate) taken: Vec<Holding>,
    pub(crate) reads: Vec<ErasedToken>,
    pub(crate) function: Function,
    pub(crate) args: Vec<Arg>,
    pub(crate) watch: Arc<FunctionWatch>,
}

/// What a transition function's run gives back: the firing's shares, which
/// go back to it, and the outcome, `None` for a function that was never
/// called.
pub(crate) struct Returned {
    /// Declared before the tokens, as in [`Launched`](super::Launched).
    pub(crate) hold: Option<Arc<Hold>>,
    pub(crate) taken: Vec<Holding>,
    pub(crate) reads: Vec<ErasedToken>,
    pub(crate) outcome: Option<ErasedOutcome>,
}

impl Work {
    /// Calls the transition function here, unless the engine has abandoned
    /// the firing or it has run out of a limit, and marks when it returned.
    /// A firing whose deadline failed at its launch fails with that
    /// failure, of kind [`NetFunction`](crate::FailureKind::NetFunction),
    /// and its transition function is never called.
    pub(crate) fn run(self) -> Returned {
        let Work {
            net,
            id,
            hold,
            taken,
            reads,
            function,
            args,
            watch,
        } = self;
        let outcome = if let Some(failed) = watch.deadline_failed() {
            watch.refuse_start();
            Some(ErasedOutcome::Err(Arc::new(failed)))
        } else {
            watch.begin().then(|| {
                let returned = match &function {
                    Function::Called(function) => {
                        let args = loans(args, &taken, &reads, net, id, &watch);
                        call_function(function, args)
                    }
                    Function::None => ErasedOutcome::Ok(Vec::new()),
                    Function::Awaited(_) => unreachable!(
                        "an async function runs in a task, and its firing ends without it \
                         where it starts in place"
                    ),
                };
                let outcome = watch.finish(returned, hold.as_deref());
                watch.keep_late_outcome(&outcome);
                outcome
            })
        };
        Returned {
            hold,
            taken,
            reads,
            outcome,
        }
    }
}

/// Hands `work` to `jobs` and waits for the transition function until it
/// runs out of a limit: what came back, or `None` once it has with the
/// function not returned, the engine having abandoned it.
#[cfg(test)]
pub(crate) fn run_on(jobs: &Sender<Job>, work: Work) -> Option<Returned> {
    let watch = Arc::clone(&work.watch);
    let (back, came) = mpsc::channel();
    let job = Job {
        work,
        then: Box::new(move |returned| {
            // The caller may have stopped waiting: the result goes nowhere.
            let _ = back.send(returned);
        }),
    };
    job.send(jobs);
    loop {
        match came.recv_timeout(watch.ends_in()) {
            Ok(returned) => return Some(returned),
            // Woken before either limit is reached: waits on.
            Err(RecvTimeoutError::Timeout) if watch.ran_out().is_none() => {}
            // The transition function returned as the time ran out: its
            // result is on its way.
            Err(_) if watch.give_up() => return came.recv().ok(),
            Err(_) => return None,
        }
    }
}

/// Why a job can always be handed to its thread: a transition function's
/// thread, and a driver's worker given to the firing, take jobs for as long
/// as the sender lives, which the firing holds.
pub(crate) const WAITING: &str = "a function's thread waits for its job while the firing holds it";
