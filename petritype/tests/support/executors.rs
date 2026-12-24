//! Two small executors for async functions, of the standard library alone:
//! a [`Pool`] with threads of its own, and [`ByHand`], which the test polls
//! on its own thread; and a [`Signal`] a function's future waits on until
//! the test gives it, with its arrivals counted. None of them sleeps or
//! polls on a timer.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, JoinHandle, ThreadId};

use petritype::{FiringTask, Spawner};

use super::gate::PATIENCE;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One task an executor keeps: the task, until it ends or the executor lets
/// go of it, and whether it is queued to be polled.
struct Entry {
    task: Mutex<Option<FiringTask>>,
    queued: AtomicBool,
    queue: Weak<Queue>,
}

/// The tasks queued to be polled, every task kept, and the condition the
/// pool's threads wait on.
#[derive(Default)]
struct Queue {
    ready: Mutex<VecDeque<Arc<Entry>>>,
    kept: Mutex<Vec<Arc<Entry>>>,
    closed: AtomicBool,
    changed: Condvar,
    /// How many polls each thread has made, by its id.
    polled_on: Mutex<Vec<ThreadId>>,
}

impl Queue {
    fn keep(self: &Arc<Queue>, task: FiringTask) {
        let entry = Arc::new(Entry {
            task: Mutex::new(Some(task)),
            queued: AtomicBool::new(false),
            queue: Arc::downgrade(self),
        });
        lock(&self.kept).push(Arc::clone(&entry));
        Arc::clone(&entry).wake();
    }

    /// Polls `entry`'s task once, if it has one, on this thread; forgets it
    /// once it ends.
    fn poll(&self, entry: &Arc<Entry>) {
        entry.queued.store(false, Ordering::SeqCst);
        let mut task = lock(&entry.task);
        let Some(running) = task.as_mut() else {
            return;
        };
        lock(&self.polled_on).push(thread::current().id());
        let waker = Waker::from(Arc::clone(entry));
        if Pin::new(running)
            .poll(&mut Context::from_waker(&waker))
            .is_ready()
        {
            *task = None;
            drop(task);
            lock(&self.kept).retain(|kept| !Arc::ptr_eq(kept, entry));
        }
    }

    /// Lets go of every task kept, unfinished: an executor shut down.
    fn let_go_of_all(&self) {
        let kept = std::mem::take(&mut *lock(&self.kept));
        lock(&self.ready).clear();
        for entry in kept {
            let task = lock(&entry.task).take();
            drop(task);
        }
    }
}

impl Wake for Entry {
    fn wake(self: Arc<Self>) {
        let Some(queue) = self.queue.upgrade() else {
            return;
        };
        if !self.queued.swap(true, Ordering::SeqCst) {
            lock(&queue.ready).push_back(Arc::clone(&self));
            queue.changed.notify_all();
        }
    }
}

/// An executor with threads of its own, which poll its tasks as they are
/// woken.
pub struct Pool {
    queue: Arc<Queue>,
    threads: Vec<JoinHandle<()>>,
}

impl Pool {
    /// A pool of `threads` threads.
    pub fn new(threads: usize) -> Pool {
        let queue = Arc::new(Queue::default());
        let threads = (0..threads)
            .map(|_| {
                let queue = Arc::clone(&queue);
                thread::spawn(move || {
                    loop {
                        let next = {
                            let mut ready = lock(&queue.ready);
                            loop {
                                if let Some(entry) = ready.pop_front() {
                                    break Some(entry);
                                }
                                if queue.closed.load(Ordering::SeqCst) {
                                    break None;
                                }
                                ready = queue
                                    .changed
                                    .wait(ready)
                                    .unwrap_or_else(PoisonError::into_inner);
                            }
                        };
                        let Some(entry) = next else {
                            return;
                        };
                        queue.poll(&entry);
                    }
                })
            })
            .collect();
        Pool { queue, threads }
    }

    /// The spawner that hands this pool its tasks.
    pub fn spawner(&self) -> Spawner {
        let queue = Arc::downgrade(&self.queue);
        Spawner::on_own_threads(move |task| {
            let queue = queue.upgrade().ok_or_else(|| petritype::SpawnRefused {
                reason: "the pool has shut down".to_owned(),
            })?;
            queue.keep(task);
            Ok(())
        })
    }

    /// The threads the pool's polls ran on, one entry per poll.
    pub fn polled_on(&self) -> Vec<ThreadId> {
        lock(&self.queue.polled_on).clone()
    }

    /// How many tasks the pool keeps: spawned and not ended.
    pub fn tasks(&self) -> usize {
        lock(&self.queue.kept).len()
    }

    /// Waits, blocking the test, until the step each task it keeps is in has
    /// ended. A function whose arrival a [`Signal`] told is still inside the
    /// step that told it.
    pub fn steps_end(&self) {
        let kept = lock(&self.queue.kept).clone();
        for entry in kept {
            // A poll holds its task's lock from its start to its end.
            drop(lock(&entry.task));
        }
    }

    /// Lets go of every task it keeps, unfinished, as a runtime that shuts
    /// down does.
    pub fn let_go_of_all(&self) {
        self.queue.let_go_of_all();
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        // Closed under the lock a worker reads it under: a worker that had
        // read it open and not yet gone to sleep would miss the wake and
        // never come home.
        {
            let _ready = lock(&self.queue.ready);
            self.queue.closed.store(true, Ordering::SeqCst);
        }
        self.queue.changed.notify_all();
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
        self.queue.let_go_of_all();
    }
}

/// An executor that runs its tasks only when the test polls it, on the
/// test's own thread.
#[derive(Clone)]
pub struct ByHand {
    queue: Arc<Queue>,
}

impl Default for ByHand {
    fn default() -> ByHand {
        ByHand::new()
    }
}

impl ByHand {
    pub fn new() -> ByHand {
        ByHand {
            queue: Arc::new(Queue::default()),
        }
    }

    /// The spawner that hands this executor its tasks, of the kind that
    /// runs them on the calling thread.
    pub fn spawner(&self) -> Spawner {
        let queue = Arc::downgrade(&self.queue);
        Spawner::on_calling_thread(move |task| {
            let queue = queue.upgrade().ok_or_else(|| petritype::SpawnRefused {
                reason: "the executor has gone".to_owned(),
            })?;
            queue.keep(task);
            Ok(())
        })
    }

    /// Polls each task woken, here, until none is: how many polls it made.
    pub fn run_until_stalled(&self) -> usize {
        let mut polls = 0;
        loop {
            let next = lock(&self.queue.ready).pop_front();
            let Some(entry) = next else {
                return polls;
            };
            self.queue.poll(&entry);
            polls += 1;
        }
    }

    /// How many tasks it keeps: spawned and not ended.
    pub fn tasks(&self) -> usize {
        lock(&self.queue.kept).len()
    }

    /// Lets go of every task it keeps, unfinished.
    pub fn let_go_of_all(&self) {
        self.queue.let_go_of_all();
    }
}

/// What a function's future waits on until the test gives it: each wait
/// counts an arrival, and is pending until the signal is given. Its clones
/// are the same signal.
#[derive(Clone, Default)]
pub struct Signal(Arc<SignalShared>);

#[derive(Default)]
struct SignalShared {
    state: Mutex<SignalState>,
    changed: Condvar,
}

#[derive(Default)]
struct SignalState {
    given: bool,
    arrived: usize,
    wakers: Vec<Waker>,
}

impl Signal {
    pub fn new() -> Signal {
        Signal::default()
    }

    /// What a future awaits: ready once the signal is given.
    pub fn wait(&self) -> SignalWait {
        SignalWait {
            signal: self.clone(),
            counted: false,
        }
    }

    /// Gives the signal for good: every future waiting goes on.
    pub fn give(&self) {
        let wakers = {
            let mut state = lock(&self.0.state);
            state.given = true;
            std::mem::take(&mut state.wakers)
        };
        self.0.changed.notify_all();
        for waker in wakers {
            waker.wake();
        }
    }

    /// How many waits have come to the signal.
    pub fn arrived(&self) -> usize {
        lock(&self.0.state).arrived
    }

    /// Waits, blocking the test, until `count` waits in all have come to
    /// the signal: for a function on a pool's thread.
    ///
    /// # Panics
    ///
    /// When fewer have come after [`PATIENCE`].
    pub fn arrivals(&self, count: usize) {
        let state = lock(&self.0.state);
        let (state, waited) = self
            .0
            .changed
            .wait_timeout_while(state, PATIENCE, |state| state.arrived < count)
            .unwrap_or_else(PoisonError::into_inner);
        let arrived = state.arrived;
        drop(state);
        assert!(
            !waited.timed_out(),
            "{arrived} of {count} came to the signal"
        );
    }
}

/// A wait for a [`Signal`].
pub struct SignalWait {
    signal: Signal,
    counted: bool,
}

impl Future for SignalWait {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let counted = std::mem::replace(&mut self.counted, true);
        let mut state = lock(&self.signal.0.state);
        if !counted {
            state.arrived += 1;
            self.signal.0.changed.notify_all();
        }
        if state.given {
            return Poll::Ready(());
        }
        state.wakers.push(cx.waker().clone());
        Poll::Pending
    }
}

/// Tells when it is dropped: what a function's future holds to show that
/// its `Drop` ran.
pub struct Dropped(pub Arc<AtomicBool>);

impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}
