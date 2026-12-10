//! Where a firing's body runs, and how the net knows what became of it: on
//! the caller's thread for an inline transition, on another thread for any
//! other, and in either case watched against its transition's real-time
//! limit, which counts from the launch (since 2026-12-06).

use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use crate::clock::Instant;
use crate::encapsulated::Hold;
use crate::erased::{ErasedBody, ErasedOutcome};
use crate::ids::{FiringId, NetId};
use crate::place::ErasedToken;

use super::{Arg, Holding, call_body, loans};

/// The name of a thread started for one firing's body, which a panic
/// message and a debugger show.
const BODY_THREAD: &str = "petritype body";

/// What a firing's body has done, shared by the firing, the net, the
/// thread the body runs on and the body itself, should it
/// [ask for its firing](crate::AskFiring): whether it started and
/// returned, whether in time, and whether the engine abandoned it.
///
/// One lock decides each race between them: a body that starts or returns,
/// and an engine that abandons it, take the lock in turn, so a body never
/// starts once abandoned, and a function the engine abandons is running,
/// or has returned, as the lock found it.
pub(crate) struct BodyWatch {
    /// The firing's id in its net.
    pub(crate) firing: FiringId,
    /// The launch, and the transition's real-time limit after it: when the
    /// firing's time is up.
    pub(crate) deadline: Instant,
    /// The transition's real-time limit, for the failure's message.
    pub(crate) limit: Duration,
    phase: Mutex<Phase>,
    /// What to call on the body's thread once the body has returned and
    /// its result is with the net ([`Net::wake_on_return`](crate::Net::wake_on_return)).
    wake: Mutex<Option<Wake>>,
}

/// What a net calls on a body's thread when the body of a firing it
/// launched returns ([`Net::wake_on_return`](crate::Net::wake_on_return)).
pub(crate) type Wake = Arc<dyn Fn() + Send + Sync>;

impl std::fmt::Debug for BodyWatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BodyWatch")
            .field("firing", &self.firing)
            .field("deadline", &self.deadline)
            .field("limit", &self.limit)
            .field("phase", &self.phase)
            .field("wakes", &self.has_wake())
            .finish()
    }
}

/// See [`BodyWatch`].
#[derive(Debug, Default, Clone, Copy)]
struct Phase {
    /// The body was called.
    started: bool,
    /// The body returned: `Some(true)` after its time was up.
    returned: Option<bool>,
    /// The engine abandoned the firing: it failed as timed out, and the
    /// body, if it runs, runs on with its result and writes refused.
    abandoned: bool,
    /// The body's thread is done with the firing
    /// ([`release`](BodyWatch::release)).
    released: bool,
}

/// What the net makes of a firing whose result it has not been handed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Overdue {
    /// Its time is not up, or its body returned in time and the result
    /// waits to be landed.
    No,
    /// Its time is up: it fails as timed out. `running` says that its
    /// function still runs, abandoned.
    Yes { running: bool },
}

impl BodyWatch {
    /// The watch of firing `firing`, launched now, whose transition's limit
    /// is `limit`.
    pub(crate) fn new(firing: FiringId, limit: Duration) -> BodyWatch {
        BodyWatch {
            firing,
            deadline: deadline_after(limit),
            limit,
            phase: Mutex::default(),
            wake: Mutex::default(),
        }
    }

    /// What the body's return calls from now on: `wake`, or nothing.
    pub(crate) fn set_wake(&self, wake: Option<Wake>) {
        *self.wake.lock().unwrap_or_else(PoisonError::into_inner) = wake;
    }

    /// Whether the body's return calls anything yet.
    pub(crate) fn has_wake(&self) -> bool {
        self.wake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }

    /// Calls what the body's return calls, if anything: on the body's
    /// thread, once its result is with the net. Taken out of the lock
    /// first, so that the call holds nothing.
    pub(crate) fn wake(&self) {
        let wake = self
            .wake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(wake) = wake {
            wake();
        }
    }

    fn phase(&self) -> std::sync::MutexGuard<'_, Phase> {
        self.phase.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The real time left before the firing's time is up: zero once it is.
    pub(crate) fn time_left(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }

    /// Whether the firing's time is up.
    fn time_is_up(&self) -> bool {
        Instant::now() >= self.deadline
    }

    /// Whether the engine has abandoned the firing, or its time is up,
    /// which the clock says before the engine notices: what a body that
    /// asked for its firing reads.
    pub(crate) fn abandoned(&self) -> bool {
        self.phase().abandoned || self.time_is_up()
    }

    /// Marks the body started, and says whether it may start: not once the
    /// engine has abandoned the firing, nor once its time is up, when it
    /// could only be late and the engine abandons it here.
    fn begin(&self) -> bool {
        let mut phase = self.phase();
        if phase.abandoned || self.time_is_up() {
            phase.abandoned = true;
            return false;
        }
        phase.started = true;
        true
    }

    /// Marks the body returned, late if its time is up.
    fn finish(&self) {
        let late = self.time_is_up();
        self.phase().returned = Some(late);
    }

    /// For a caller that waited for the body until its time was up and got
    /// no result: true if the body has returned meanwhile, its result on
    /// its way; otherwise the engine abandons the firing here, and its
    /// function, if it started, runs on.
    fn give_up(&self) -> bool {
        let mut phase = self.phase();
        if phase.returned.is_some() {
            return true;
        }
        phase.abandoned = true;
        false
    }

    /// Whether the engine has given the firing up: abandoned it at its
    /// limit, or refused to start its body once its time was up. The flag
    /// alone, not the clock.
    pub(crate) fn given_up(&self) -> bool {
        self.phase().abandoned
    }

    /// Whether the body returned after its time was up. False for one that
    /// has not returned.
    pub(crate) fn returned_late(&self) -> bool {
        self.phase().returned == Some(true)
    }

    /// Whether the function has returned.
    pub(crate) fn returned(&self) -> bool {
        self.phase().returned.is_some()
    }

    /// Marks the body's thread done with the firing: the function has
    /// returned, and every share of a token it held is let go of or handed
    /// on.
    fn release(&self) {
        self.phase().released = true;
    }

    /// Whether the body's thread is done with the firing
    /// ([`release`](BodyWatch::release)): what lets a net count an abandoned
    /// function returned and the tokens it held free.
    pub(crate) fn released(&self) -> bool {
        self.phase().released
    }

    /// The net's verdict on a firing in flight whose result it has not
    /// been handed: a body that returned late, or one whose time is up,
    /// fails as timed out, and the engine abandons it here.
    pub(crate) fn overdue(&self) -> Overdue {
        let mut phase = self.phase();
        match phase.returned {
            Some(false) => Overdue::No,
            Some(true) => Overdue::Yes { running: false },
            None if phase.abandoned || self.time_is_up() => {
                phase.abandoned = true;
                Overdue::Yes {
                    running: phase.started,
                }
            }
            None => Overdue::No,
        }
    }

    /// The net abandons a firing whose result it was handed without one:
    /// whether its function still runs.
    pub(crate) fn abandon(&self) -> bool {
        let mut phase = self.phase();
        phase.abandoned = true;
        phase.started && phase.returned.is_none()
    }
}

/// When a firing launched now with real-time limit `limit` runs out of
/// time. The build refuses a limit the clock cannot count to.
fn deadline_after(limit: Duration) -> Instant {
    let now = Instant::now();
    now.checked_add(limit)
        .expect("a net refuses at build a real-time limit the clock cannot count to")
}

/// Whether the clock can count `limit` from now: what the build asks of
/// every real-time limit.
pub(crate) fn countable(limit: Duration) -> bool {
    Instant::now().checked_add(limit).is_some()
}

/// Where a firing's body runs.
pub(crate) enum Seat {
    /// On the thread that runs or starts the firing: an inline transition.
    Inline,
    /// On a thread waiting for its job: one started for this firing at its
    /// launch, or a driver's worker.
    Thread(Sender<Job>),
}

/// What starts the thread a launch hands a body to: it runs the work it is
/// handed on a new thread and returns, or says why no thread could be had.
/// A net is built with [`start_thread`]; the library's own tests set
/// another with `Net::set_thread_starter`.
pub(crate) type ThreadStarter = fn(Box<dyn FnOnce() + Send>) -> std::io::Result<()>;

/// The library's own [`ThreadStarter`]: a thread named `petritype body`.
///
/// # Errors
///
/// The system's refusal to start a thread, and in a browser, which has no
/// threads, always.
pub(crate) fn start_thread(work: Box<dyn FnOnce() + Send>) -> std::io::Result<()> {
    thread::Builder::new()
        .name(String::from(BODY_THREAD))
        .spawn(work)
        .map(drop)
}

impl Seat {
    /// A thread of its own for one firing's body, started now by `start`
    /// and waiting for its job, which ends once that job is done or once
    /// the firing is dropped unstarted.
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

/// A body handed to a thread, with everything it is lent and what to do
/// with what comes back.
pub(crate) struct Job {
    pub(crate) work: Work,
    /// Called with what came back, on the thread that ran the body.
    pub(crate) then: Box<dyn FnOnce(Returned) + Send>,
}

impl Job {
    /// Runs the body, unless the engine has abandoned the firing or its
    /// time is up, hands on what came back, and then calls what the body's
    /// return calls ([`BodyWatch::wake`]).
    pub(crate) fn run(self) {
        let Job { work, then } = self;
        let watch = Arc::clone(&work.watch);
        then(work.run());
        watch.release();
        watch.wake();
    }
}

/// A firing's body and what it is lent: what [`Launched::run`](super::Launched::run)
/// runs here or hands to a thread.
pub(crate) struct Work {
    pub(crate) net: NetId,
    pub(crate) id: FiringId,
    /// Declared before the tokens, as in [`Launched`](super::Launched).
    pub(crate) hold: Option<Arc<Hold>>,
    pub(crate) taken: Vec<Holding>,
    pub(crate) reads: Vec<ErasedToken>,
    pub(crate) body: ErasedBody,
    pub(crate) args: Vec<Arg>,
    pub(crate) watch: Arc<BodyWatch>,
}

/// What a body's run gives back: the firing's shares, which go back to it,
/// and the outcome, `None` for a body that never started.
pub(crate) struct Returned {
    /// Declared before the tokens, as in [`Launched`](super::Launched).
    pub(crate) hold: Option<Arc<Hold>>,
    pub(crate) taken: Vec<Holding>,
    pub(crate) reads: Vec<ErasedToken>,
    pub(crate) outcome: Option<ErasedOutcome>,
}

impl Work {
    /// Calls the body here, unless the engine has abandoned the firing or
    /// its time is up, and marks when it returned.
    pub(crate) fn run(self) -> Returned {
        let Work {
            net,
            id,
            hold,
            taken,
            reads,
            body,
            args,
            watch,
        } = self;
        let outcome = watch.begin().then(|| {
            let args = loans(args, &taken, &reads, net, id, &watch);
            let outcome = call_body(&body, args, hold.as_deref());
            watch.finish();
            outcome
        });
        Returned {
            hold,
            taken,
            reads,
            outcome,
        }
    }
}

/// Hands `work` to `jobs` and waits for the body until its time is up:
/// what came back, or `None` once the time is up with the body not
/// returned, the engine having abandoned it.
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
    jobs.send(job).expect(WAITING);
    match came.recv_timeout(watch.time_left()) {
        Ok(returned) => Some(returned),
        // The body returned as the time ran out: its result is on its way.
        Err(_) if watch.give_up() => came.recv().ok(),
        Err(_) => None,
    }
}

/// Why a job can always be handed to its thread: a body's thread, and a
/// driver's worker given to the firing, take jobs for as long as the
/// sender lives, which the firing holds.
pub(crate) const WAITING: &str = "a body's thread waits for its job while the firing holds it";
