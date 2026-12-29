//! Where an async function runs: a task of the program's executor, which
//! the net hands it through the [`Spawner`] the program gave the outermost
//! net of its tree, as it hands a function on a thread to a thread.
//!
//! The launch spawns the task before it takes anything, a task that waits
//! for its job as a thread does; no spawner, or one that refuses the task,
//! refuses the launch. The job goes to the task once the firing is
//! launched. At its first step the task passes the gate a thread passes
//! (the firing has not ended or run out of time), calls the function with
//! owned loans, and polls the future it gives; each step polls it again,
//! under `catch_unwind`, so that a panic fails the firing as a panicking
//! function on a thread does. The task only hands its result to the net:
//! the next call that lands lands it, and the net's `wake_on_return` is
//! called as for a thread.
//!
//! The net stops a function whose firing ends first by dropping its
//! future: at once, in the call that notices, when the task is between
//! steps, and else as soon as the step it is in returns, the function
//! abandoned until then. A task its executor drops unfinished lets go of
//! the firing, which fails as cancelled at the net's next call, or by the
//! limit it had run out of by then.

use std::any::Any;
use std::fmt;
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};

use crate::encapsulated::Hold;
use crate::erased::{ErasedFuture, ErasedOutcome, Function, OwnedInputs};
use crate::error::Panicked;
use crate::place::ErasedToken;

use super::hand_over::{Done, Job, Returned, Work, hand_on};
use super::{FunctionWatch, Holding, owned_loans};

/// What hands the task of an async function to the program's executor, or
/// says why it cannot: the one thing a net needs to launch an async
/// function ([`NetBuilder::transition_async`](crate::NetBuilder::transition_async)).
///
/// Made by [`on_own_threads`](Spawner::on_own_threads) or
/// [`on_calling_thread`](Spawner::on_calling_thread), which say which kind
/// of executor it hands tasks to, and given to the outermost net of a tree
/// with [`Net::set_spawner`](crate::Net::set_spawner), where it serves every
/// net in the tree. The function it is made from is called within the
/// call that launches, before anything is taken: it must be quick and must
/// not call the net. A spawner keeps no state of the net's, and its clones
/// are the same spawner.
///
/// ```
/// use std::sync::{Arc, Mutex};
///
/// use petritype::{FiringTask, Spawner};
///
/// // A program's own executor, here a queue it polls by hand on its own
/// // thread between its calls on the net.
/// let queue: Arc<Mutex<Vec<FiringTask>>> = Arc::default();
/// let tasks = Arc::clone(&queue);
/// let spawner = Spawner::on_calling_thread(move |task| {
///     tasks.lock().unwrap().push(task);
///     Ok(())
/// });
/// # let _ = spawner;
/// ```
#[derive(Clone)]
pub struct Spawner {
    /// Whether its executor runs tasks only on the thread that calls the
    /// net, so that a wait there would block them.
    calling_thread: bool,
    /// Hands one task to the executor.
    spawn: Arc<SpawnFunction>,
}

/// What a [`Spawner`] is made from.
type SpawnFunction = dyn Fn(FiringTask) -> Result<(), SpawnRefused> + Send + Sync;

impl Spawner {
    /// A spawner whose executor runs its tasks on threads of its own, such
    /// as a thread pool or a multi-threaded runtime: a task runs while the
    /// program waits on the net, so a wait for an async function blocks
    /// until it returns.
    ///
    /// `spawn` hands the task over and returns, or returns why it cannot,
    /// and the launch is then refused, nothing taken.
    pub fn on_own_threads(
        spawn: impl Fn(FiringTask) -> Result<(), SpawnRefused> + Send + Sync + 'static,
    ) -> Spawner {
        Spawner {
            calling_thread: false,
            spawn: Arc::new(spawn),
        }
    }

    /// A spawner whose executor runs its tasks only on the thread that
    /// calls the net, such as one the program polls between its calls, or
    /// a browser's event loop: nothing runs a task while that thread
    /// waits, so a call that would wait for an async function is refused,
    /// nothing changed ([`NetError::WaitWouldBlock`](crate::NetError::WaitWouldBlock)).
    /// The program lands what has returned with
    /// [`catch_up`](crate::Net::catch_up), and may be woken by
    /// [`wake_on_return`](crate::Net::wake_on_return).
    pub fn on_calling_thread(
        spawn: impl Fn(FiringTask) -> Result<(), SpawnRefused> + Send + Sync + 'static,
    ) -> Spawner {
        Spawner {
            calling_thread: true,
            spawn: Arc::new(spawn),
        }
    }

    /// Spawns a task waiting for its job: the seat of a firing about to
    /// launch.
    ///
    /// # Errors
    ///
    /// What the spawner says when it refuses the task.
    pub(crate) fn seat(&self) -> Result<TaskSeat, SpawnRefused> {
        let cell = Arc::new(TaskCell {
            state: Mutex::new(TaskState::Waiting { waker: None }),
            calling_thread: self.calling_thread,
        });
        // A seat the launch never uses ends the task.
        let seat = TaskSeat(Arc::clone(&cell));
        (self.spawn)(FiringTask { cell })?;
        Ok(seat)
    }

    /// Whether its executor runs tasks only on the calling thread.
    pub(crate) fn on_the_calling_thread(&self) -> bool {
        self.calling_thread
    }
}

impl fmt::Debug for Spawner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Spawner")
            .field(
                "runs",
                &if self.calling_thread {
                    "on the calling thread"
                } else {
                    "on threads of its own"
                },
            )
            .finish_non_exhaustive()
    }
}

/// Why a [`Spawner`] could not take a task: what its function returns to
/// refuse one, its executor shut down, say. The launch is then refused
/// before it takes anything
/// ([`NoSpawner::refused`](crate::NoSpawner::refused)).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{reason}")]
pub struct SpawnRefused {
    /// Why, in words.
    pub reason: String,
}

/// One async function's run, as the library wraps it: what a [`Spawner`]
/// hands its executor. A `Future` of no value, `Send` on every target,
/// which the executor polls to its end.
///
/// Its first step calls the function, unless its firing has ended or run
/// out of time by then, and each step polls the function's future; the
/// task hands the function's result to the net and ends. Dropping it
/// unfinished stops the function: the executor has let go of it, and its
/// firing fails as [cancelled](crate::FailureKind::Cancelled) at the net's
/// next call, whatever tries remain, which ends a run. Dropped once its
/// firing's real-time limit or deadline has passed, the firing fails by
/// that, whatever tries remain, the letting go told after it
/// ([`FiringFailed::later`](crate::FiringFailed::later)).
/// [`Net::set_spawner`](crate::Net::set_spawner) shows tasks polled by hand.
pub struct FiringTask {
    cell: Arc<TaskCell>,
}

impl fmt::Debug for FiringTask {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FiringTask").finish_non_exhaustive()
    }
}

/// What a task, its seat and the firing's watch share: where the task is
/// in the function's run, under one lock that decides each race between a
/// step, the net that stops the function and the executor that drops the
/// task.
pub(crate) struct TaskCell {
    state: Mutex<TaskState>,
    /// Whether its executor runs tasks only on the calling thread.
    calling_thread: bool,
}

/// Where a task is.
enum TaskState {
    /// Spawned, its job not yet handed: what a launch has before it takes
    /// anything. The waker is the last step's.
    Waiting { waker: Option<Waker> },
    /// Its job handed: its next step begins the function.
    Handed { job: Job, waker: Option<Waker> },
    /// The function's future, between steps.
    Idle {
        running: Box<Running>,
        waker: Option<Waker>,
    },
    /// Inside a step, which holds the job or the future: `stop` once the
    /// net has stopped the function meanwhile, which the step's end drops.
    Stepping { stop: bool },
    /// Nothing more runs: the function returned, was stopped, never
    /// began, or the task was let go of.
    Over,
}

/// A function begun: its future, and what its job held beside it.
struct Running {
    future: ErasedFuture,
    /// Declared before the tokens, as in [`Launched`](super::Launched).
    hold: Option<Arc<Hold>>,
    taken: Vec<Holding>,
    reads: Vec<ErasedToken>,
    then: Box<dyn FnOnce(Returned) + Send>,
    watch: Arc<FunctionWatch>,
}

impl Running {
    /// Lets go of a function stopped between steps, by the engine or by its
    /// executor: its future dropped first, a panic of it kept as what the
    /// function came to ([`FunctionWatch::keep_came_to`]) before the firing's
    /// mark lapses with what its job held, which is dropped after it, a
    /// panic of that let go.
    fn let_go(self) {
        let Running {
            future,
            hold,
            taken,
            reads,
            then,
            watch,
        } = self;
        if let Some(payload) = let_go_of(Some(Box::new(future))) {
            watch.keep_stopped_failure(Arc::new(Panicked::from_payload(payload)));
        }
        let _ = let_go_of(Some(Box::new((hold, taken, reads, then))));
    }
}

/// What the net found as it stopped a function ([`TaskCell::stop`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stopped {
    /// Inside a step: its code runs until the step returns.
    InStep,
    /// Between steps, or not yet begun: its future, or its job, dropped
    /// now, and the task done with the firing.
    Dropped,
    /// Its task had ended already, or was ending.
    Over,
}

impl TaskCell {
    fn lock(&self) -> MutexGuard<'_, TaskState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether its executor runs tasks only on the calling thread.
    pub(crate) fn on_the_calling_thread(&self) -> bool {
        self.calling_thread
    }

    /// Stops the function: drops its future, or its job, at once when the
    /// task is between steps, and wakes the task to end; marks it to drop
    /// once the step it is in returns otherwise. The future's `Drop` runs
    /// here: should it panic, the panic is the function's failure
    /// ([`Running::let_go`]). A job's, which no function began, is let go.
    pub(crate) fn stop(&self) -> Stopped {
        let (job, running, waker) = {
            let mut state = self.lock();
            match std::mem::replace(&mut *state, TaskState::Over) {
                TaskState::Stepping { .. } => {
                    *state = TaskState::Stepping { stop: true };
                    return Stopped::InStep;
                }
                TaskState::Over => return Stopped::Over,
                TaskState::Waiting { waker } => (None, None, waker),
                TaskState::Handed { job, waker } => (Some(Box::new(job)), None, waker),
                TaskState::Idle { running, waker } => (None, Some(running), waker),
            }
        };
        // Stopped between steps or before it began, the function is not
        // abandoned, and no return of it is told.
        let _ = let_go_of(job);
        if let Some(running) = running {
            (*running).let_go();
        }
        if let Some(waker) = waker {
            waker.wake();
        }
        Stopped::Dropped
    }
}

/// The seat of a firing whose function is async: its task, spawned and
/// waiting for its job. A seat never used ends the task.
pub(crate) struct TaskSeat(Arc<TaskCell>);

impl TaskSeat {
    /// Hands the task its job, which holds the firing's shares from here
    /// until the task is done with the firing. A task its executor let go
    /// of already lets go of the job at once: the firing fails as
    /// cancelled at the net's next call.
    pub(crate) fn hand(self, job: Job) {
        let watch = Arc::clone(&job.work.watch);
        watch.handed_to(Arc::clone(&self.0));
        let mut state = self.0.lock();
        match std::mem::replace(&mut *state, TaskState::Over) {
            TaskState::Waiting { waker } => {
                *state = TaskState::Handed { job, waker: None };
                drop(state);
                if let Some(waker) = waker {
                    waker.wake();
                }
            }
            _ => {
                drop(state);
                let_go_by_executor(&watch, Box::new(job));
            }
        }
    }
}

impl Drop for TaskSeat {
    fn drop(&mut self) {
        let waker = {
            let mut state = self.0.lock();
            match &mut *state {
                TaskState::Waiting { waker } => {
                    let waker = waker.take();
                    *state = TaskState::Over;
                    waker
                }
                _ => None,
            }
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

/// What one step of a task comes to.
enum Progress {
    /// The future is pending: it waits.
    Pending(Box<Running>),
    /// The function's run is over: its result, `None` for a function that
    /// never began, with what its job held.
    Done(Finished),
}

/// A function's run over, to hand back.
struct Finished {
    hold: Option<Arc<Hold>>,
    taken: Vec<Holding>,
    reads: Vec<ErasedToken>,
    outcome: Option<ErasedOutcome>,
    then: Box<dyn FnOnce(Returned) + Send>,
    watch: Arc<FunctionWatch>,
}

impl Future for FiringTask {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let cell = Arc::clone(&self.cell);
        let progress = {
            let mut state = cell.lock();
            match std::mem::replace(&mut *state, TaskState::Stepping { stop: false }) {
                TaskState::Waiting { .. } => {
                    *state = TaskState::Waiting {
                        waker: Some(cx.waker().clone()),
                    };
                    return Poll::Pending;
                }
                TaskState::Over => {
                    *state = TaskState::Over;
                    return Poll::Ready(());
                }
                // One step at a time: a task is polled through `&mut`.
                TaskState::Stepping { stop } => {
                    *state = TaskState::Stepping { stop };
                    return Poll::Pending;
                }
                TaskState::Handed { job, .. } => {
                    drop(state);
                    begin(job, cx)
                }
                TaskState::Idle { running, .. } => {
                    drop(state);
                    step(running, cx)
                }
            }
        };
        match progress {
            Progress::Pending(running) => {
                let mut state = cell.lock();
                if let TaskState::Stepping { stop: true } = *state {
                    // Stopped while in the step, and abandoned until it
                    // returned: dropped now. A panic of its `Drop` is kept
                    // for its return.
                    *state = TaskState::Over;
                    drop(state);
                    let watch = Arc::clone(&running.watch);
                    let _done = Done(Arc::clone(&watch));
                    if let Some(payload) = let_go_of(Some(running)) {
                        let _ = watch.keep_late_panic(payload);
                    }
                    return Poll::Ready(());
                }
                *state = TaskState::Idle {
                    running,
                    waker: Some(cx.waker().clone()),
                };
                Poll::Pending
            }
            Progress::Done(finished) => {
                *cell.lock() = TaskState::Over;
                deliver(finished);
                Poll::Ready(())
            }
        }
    }
}

impl Drop for FiringTask {
    /// Dropped unfinished by its executor: the task lets go of the firing,
    /// which fails at the net's next call, as cancelled, or by the limit it
    /// had run out of by now.
    fn drop(&mut self) {
        let left = std::mem::replace(&mut *self.cell.lock(), TaskState::Over);
        match left {
            TaskState::Handed { job, .. } => {
                let watch = Arc::clone(&job.work.watch);
                let_go_by_executor(&watch, Box::new(job));
            }
            TaskState::Idle { running, .. } => {
                let watch = Arc::clone(&running.watch);
                watch.let_go_by_executor();
                let _done = Done(Arc::clone(&watch));
                // A task its executor lets go of holds no abandoned
                // function: a panic of its future is what it came to.
                (*running).let_go();
            }
            // A step that unwound took what it held with it.
            TaskState::Waiting { .. } | TaskState::Stepping { .. } | TaskState::Over => {}
        }
    }
}

/// The task's first step: the gate, the call, and the first poll.
fn begin(job: Job, cx: &mut Context<'_>) -> Progress {
    let Job { work, then } = job;
    let Work {
        net,
        id,
        hold,
        taken,
        reads,
        function,
        args,
        watch,
    } = work;
    let finished = |hold, taken, reads, outcome, then, watch| Finished {
        hold,
        taken,
        reads,
        outcome,
        then,
        watch,
    };
    let Function::Awaited(function) = function else {
        unreachable!("a task runs an async function")
    };
    if let Some(failed) = watch.deadline_failed() {
        watch.refuse_start();
        let outcome = Some(ErasedOutcome::Err(Arc::new(failed)));
        return Progress::Done(finished(hold, taken, reads, outcome, then, watch));
    }
    if !watch.begin() {
        return Progress::Done(finished(hold, taken, reads, None, then, watch));
    }
    let inputs = owned_loans(args, &taken, &reads, net, id, &watch);
    let called = catch_unwind(AssertUnwindSafe(|| function(OwnedInputs::new(inputs))));
    match called {
        Ok(future) => step(
            Box::new(Running {
                future,
                hold,
                taken,
                reads,
                then,
                watch,
            }),
            cx,
        ),
        Err(payload) => {
            let outcome = watch.finish(
                ErasedOutcome::Err(Arc::new(Panicked::from_payload(payload))),
                hold.as_deref(),
            );
            Progress::Done(finished(hold, taken, reads, Some(outcome), then, watch))
        }
    }
}

/// One poll of the function's future, a panic caught as a failure.
fn step(mut running: Box<Running>, cx: &mut Context<'_>) -> Progress {
    let polled = catch_unwind(AssertUnwindSafe(|| running.future.as_mut().poll(cx)));
    let outcome = match polled {
        Ok(Poll::Pending) => return Progress::Pending(running),
        Ok(Poll::Ready(outcome)) => outcome,
        Err(payload) => ErasedOutcome::Err(Arc::new(Panicked::from_payload(payload))),
    };
    let outcome = running.watch.finish(outcome, running.hold.as_deref());
    let Running {
        future,
        hold,
        taken,
        reads,
        then,
        watch,
    } = *running;
    // The library's own wrapper, done: the function's own future was
    // dropped within the poll that returned, where a panic of its `Drop`
    // is the function's.
    let _ = let_go_of(Some(Box::new(future)));
    Progress::Done(Finished {
        hold,
        taken,
        reads,
        outcome: Some(outcome),
        then,
        watch,
    })
}

/// Hands a function's result to the net, and marks the task done with the
/// firing, calling what the net's `wake_on_return` gave. Once its task is
/// over, so that
/// the net can no longer stop it inside a step: what went wrong as an
/// abandoned function ended is kept for its return, its outcome first,
/// then a panic as its late result is let go of ([`hand_on`]).
fn deliver(finished: Finished) {
    let Finished {
        hold,
        taken,
        reads,
        outcome,
        then,
        watch,
    } = finished;
    let _done = Done(Arc::clone(&watch));
    if let Some(outcome) = &outcome {
        watch.keep_late_outcome(outcome);
    }
    let returned = Returned {
        hold,
        taken,
        reads,
        outcome,
    };
    hand_on(&watch, then, returned);
}

/// What a task its executor let go of does with what it held: marks the
/// firing let go of, before its mark lapses with the job, drops it, and is
/// done with the firing.
fn let_go_by_executor(watch: &Arc<FunctionWatch>, held: Box<dyn Send>) {
    watch.let_go_by_executor();
    let _done = Done(Arc::clone(watch));
    // A task its executor lets go of holds no abandoned function: let go.
    let _ = let_go_of(Some(held));
}

/// Drops what a task held, a future whose `Drop` is the program's code
/// among it; a panic of it is caught, so that what stops the function goes
/// on, and handed back, for the return of a function the engine abandoned
/// to tell. The panic message still reaches stderr through the panic hook.
fn let_go_of<T: ?Sized>(held: Option<Box<T>>) -> Option<Box<dyn Any + Send>> {
    catch_unwind(AssertUnwindSafe(move || drop(held))).err()
}

/// Hands `work` to the task of `seat` and waits for the function until it
/// runs out of a limit: what came back, or `None` once it has with the
/// function not returned, the engine having given it up, or once the
/// executor let go of the task.
pub(crate) fn run_task(seat: TaskSeat, work: Work) -> Option<Returned> {
    let watch = Arc::clone(&work.watch);
    let (back, came) = mpsc::channel();
    seat.hand(Job {
        work,
        then: Box::new(move |returned| {
            // The caller may have stopped waiting: the result goes nowhere.
            let _ = back.send(returned);
        }),
    });
    loop {
        match came.recv_timeout(watch.ends_in()) {
            Ok(returned) => return Some(returned),
            // Let go of by its executor: nothing comes back.
            Err(RecvTimeoutError::Disconnected) => return None,
            // Woken before either limit is reached: waits on.
            Err(RecvTimeoutError::Timeout) if watch.ran_out().is_none() => {}
            // The function returned as the time ran out: its result is on
            // its way.
            Err(RecvTimeoutError::Timeout) if watch.give_up() => return came.recv().ok(),
            Err(RecvTimeoutError::Timeout) => return None,
        }
    }
}

/// Why no seat could be had for a firing's function as its launch asked:
/// no thread for a function on a thread, or no executor for an async one.
#[derive(Debug, Clone)]
pub(crate) enum Unseated {
    Thread(crate::error::ThreadUnavailable),
    Spawner(crate::error::NoSpawner),
}

impl Unseated {
    /// The refusal of the next try of firing `firing`, which stays between
    /// tries, its try due.
    pub(crate) fn staying(self, stays: crate::error::Stays) -> Unseated {
        match self {
            Unseated::Thread(refused) => Unseated::Thread(refused.staying(stays)),
            Unseated::Spawner(refused) => Unseated::Spawner(refused.staying(stays)),
        }
    }

    /// The refusal, with `path` the way down to the transition's net.
    pub(crate) fn at(mut self, path: Vec<crate::PathStep>) -> crate::error::StepError {
        match &mut self {
            Unseated::Thread(refused) => refused.path = path,
            Unseated::Spawner(refused) => refused.path = path,
        }
        self.into()
    }
}

impl From<Unseated> for crate::error::StepError {
    fn from(unseated: Unseated) -> Self {
        match unseated {
            Unseated::Thread(refused) => refused.into(),
            Unseated::Spawner(refused) => refused.into(),
        }
    }
}

impl From<Unseated> for crate::error::NetError {
    fn from(unseated: Unseated) -> Self {
        match unseated {
            Unseated::Thread(refused) => refused.into(),
            Unseated::Spawner(refused) => refused.into(),
        }
    }
}

impl crate::net::Net {
    /// Gives this net, the outermost of its tree, the spawner every launch
    /// of an async function in the tree hands its task to
    /// ([`NetBuilder::transition_async`](crate::NetBuilder::transition_async)),
    /// in place of any it had: the firings launched from now on, and each
    /// try launched from now on, go to it, and those in flight stay on the
    /// executor they went to.
    ///
    /// In memory only, as [`wake_on_return`](crate::Net::wake_on_return)
    /// is: a net rebuilt, restored or duplicated has none, and so does a
    /// net taken out of its tree, until given one. A net entering a tree
    /// goes by the tree's.
    ///
    /// ```
    /// use std::future::Future;
    /// use std::pin::Pin;
    /// use std::sync::{Arc, Mutex};
    /// use std::task::{Context, Waker};
    ///
    /// use petritype::{FiringTask, Loan, NetBuilder, Spawner, TakeArc};
    ///
    /// let mut b = NetBuilder::new();
    /// let inbox = b.place::<u32>("Inbox");
    /// let out = b.place::<u32>("Out");
    /// b.seed(inbox, [21]);
    /// b.transition_async(
    ///     "Double",
    ///     (TakeArc::new(inbox).named("n"),),
    ///     (out.named("out"),),
    ///     |n: Loan<u32>| async move { (*n * 2,) },
    /// );
    /// let mut net = b.build()?;
    ///
    /// // The program's executor: tasks it polls by hand between its calls.
    /// let queue: Arc<Mutex<Vec<FiringTask>>> = Arc::default();
    /// let tasks = Arc::clone(&queue);
    /// net.set_spawner(Spawner::on_calling_thread(move |task| {
    ///     tasks.lock().unwrap().push(task);
    ///     Ok(())
    /// }))?;
    ///
    /// let firing = net.fire(None)?.expect("Double launches");
    /// assert_eq!(net.catch_up()?, [], "nothing has run its task yet");
    /// for mut task in queue.lock().unwrap().drain(..) {
    ///     let _ = Pin::new(&mut task).poll(&mut Context::from_waker(Waker::noop()));
    /// }
    /// assert_eq!(net.catch_up()?, [firing]);
    /// assert_eq!(net.count(out.id()), 1);
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    ///
    /// # Errors
    ///
    /// [`NetError::NotOutermost`](crate::NetError::NotOutermost) for a net
    /// inside another, which goes by the outermost net's. Nothing changed.
    pub fn set_spawner(&mut self, spawner: Spawner) -> Result<(), crate::error::NetError> {
        self.may_set_spawner()?;
        self.clock.shared().set_spawner(Some(spawner));
        Ok(())
    }

    /// Takes off the spawner [`set_spawner`](crate::Net::set_spawner) gave:
    /// a launch of an async function in the tree is refused from now on
    /// ([`NetError::NoSpawner`](crate::NetError::NoSpawner)), and the
    /// firings in flight stay on the executor they went to.
    ///
    /// # Errors
    ///
    /// [`NetError::NotOutermost`](crate::NetError::NotOutermost) for a net
    /// inside another. Nothing changed.
    pub fn clear_spawner(&mut self) -> Result<(), crate::error::NetError> {
        self.may_set_spawner()?;
        self.clock.shared().set_spawner(None);
        Ok(())
    }

    /// Whether a launch of an async function in this net would find a
    /// spawner: whether its tree has one, given to its outermost net with
    /// [`set_spawner`](crate::Net::set_spawner). A net inside another
    /// answers for the tree.
    ///
    /// ```
    /// use std::sync::{Arc, Mutex};
    ///
    /// use petritype::{FiringTask, Net, NetBuilder, NetError, Spawner};
    ///
    /// // The program gives a net its executor only where it has none.
    /// fn ready(net: &mut Net, queue: &Arc<Mutex<Vec<FiringTask>>>) -> Result<(), NetError> {
    ///     if !net.has_spawner() {
    ///         let tasks = Arc::clone(queue);
    ///         net.set_spawner(Spawner::on_calling_thread(move |task| {
    ///             tasks.lock().unwrap().push(task);
    ///             Ok(())
    ///         }))?;
    ///     }
    ///     Ok(())
    /// }
    ///
    /// let mut net = NetBuilder::new().build()?;
    /// assert!(!net.has_spawner());
    /// ready(&mut net, &Arc::default())?;
    /// assert!(net.has_spawner());
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn has_spawner(&self) -> bool {
        self.spawner().is_some()
    }

    /// Refuses to set the spawner of a net inside another.
    fn may_set_spawner(&self) -> Result<(), crate::error::NetError> {
        if self.clock.is_outermost() {
            Ok(())
        } else {
            Err(crate::error::NetError::NotOutermost { net: self.id })
        }
    }

    /// The spawner of this net's tree, if its outermost net was given one.
    pub(crate) fn spawner(&self) -> Option<Spawner> {
        self.clock.shared().spawner()
    }

    /// The seat of a firing of `transition`, whose function is async: a
    /// task spawned now on the tree's spawner, waiting for its job. Asked
    /// before anything moves.
    ///
    /// # Errors
    ///
    /// [`NoSpawner`](crate::NoSpawner) when the tree has none, or its
    /// spawner refuses the task.
    pub(crate) fn task_seat(
        &self,
        transition: crate::ids::TransitionId,
    ) -> Result<super::Seat, crate::error::NoSpawner> {
        let refused = |refused| crate::error::NoSpawner {
            transition,
            name: self.transitions[transition.0 as usize].name.clone(),
            refused,
            path: Vec::new(),
            names: None,
            stays: None,
        };
        let spawner = self.spawner().ok_or_else(|| refused(None))?;
        spawner
            .seat()
            .map(super::Seat::Task)
            .map_err(|why| refused(Some(why)))
    }
}

impl crate::net::Net {
    /// Whether a wait for a firing of `transition` launched now, or for its
    /// next try, would block the only thread able to run it: its function is
    /// async, and the tree's spawner runs tasks only on the calling thread.
    pub(crate) fn waits_on_calling_thread(&self, transition: crate::ids::TransitionId) -> bool {
        self.transitions[transition.0 as usize].function.is_async()
            && self
                .spawner()
                .is_some_and(|spawner| spawner.on_the_calling_thread())
    }

    /// The refusal of a wait for `firing` of `transition`, or for a firing
    /// of it not yet launched.
    pub(crate) fn wait_would_block(
        &self,
        transition: crate::ids::TransitionId,
        firing: Option<crate::ids::FiringId>,
    ) -> crate::error::WaitWouldBlock {
        crate::error::WaitWouldBlock {
            firing,
            transition: crate::ids::TransitionId::of(self.family(), transition.0 as usize),
            name: self.transition_name(transition),
            path: Vec::new(),
            names: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use super::{TaskCell, TaskState};
    use crate::erased::ErasedOutcome;
    use crate::firing::FunctionWatch;
    use crate::{FiringId, NetBuilder};

    /// An async function the engine abandons while its task is in a step:
    /// one that has begun and not returned runs on, abandoned, until the
    /// step returns; one marked returned in that step, which only hands its
    /// result on now, is not abandoned, and what it failed with is kept for
    /// the cancel to tell. Either way the step lets go of what it holds as
    /// it ends.
    #[test]
    fn a_function_returned_in_the_step_its_task_is_in_is_not_abandoned() {
        let net = NetBuilder::new().build().unwrap();
        for returned in [false, true] {
            let watch =
                FunctionWatch::new(FiringId::new(1), Duration::from_secs(5), net.clock.shared());
            let cell = Arc::new(TaskCell {
                state: Mutex::new(TaskState::Stepping { stop: false }),
                calling_thread: false,
            });
            watch.handed_to(Arc::clone(&cell));
            assert!(watch.begin(), "returned {returned}: it starts");
            if returned {
                let failed = ErasedOutcome::Err(Arc::new(std::fmt::Error));
                assert!(matches!(watch.finish(failed, None), ErasedOutcome::Err(_)));
            }
            assert_eq!(watch.abandon(true), !returned, "returned {returned}");
            assert!(
                matches!(*cell.lock(), TaskState::Stepping { stop: true }),
                "returned {returned}: the step's end drops what it holds"
            );
            assert_eq!(
                watch.take_in_time().is_some(),
                returned,
                "returned {returned}"
            );
        }
    }
}
