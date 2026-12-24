//! The executor the conformance hosts hand the runner, of the standard
//! library alone: a [`Pool`] with threads of its own, which polls each task
//! of an async function as it is woken, and [`Steps`], with which a
//! function has something done once the step it is in has returned.
//!
//! `Steps` is what makes the workshop's lost pot certain: its function asks
//! for real time to move on only once its first step has returned and its
//! task waits, so that the call that notices its limit passed always finds
//! it waiting, whatever the machine's speed.

use std::collections::{HashMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::task::{Context, Wake, Waker};
use std::thread::{self, JoinHandle, ThreadId};

use petritype::{FiringTask, SpawnRefused, Spawner};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What is to be done once a step returns, by the thread that polls it.
type AfterStep = Box<dyn FnOnce() + Send>;

/// The pool's tasks, those woken and every one kept, what is to be done
/// after each worker's step, and the condition the workers wait on.
#[derive(Default)]
struct Queue {
    ready: Mutex<VecDeque<Arc<Entry>>>,
    kept: Mutex<Vec<Arc<Entry>>>,
    closed: AtomicBool,
    changed: Condvar,
    after: Arc<Mutex<HashMap<ThreadId, Vec<AfterStep>>>>,
}

/// One task the pool keeps, until it ends.
struct Entry {
    task: Mutex<Option<FiringTask>>,
    queued: AtomicBool,
    queue: Weak<Queue>,
}

impl Wake for Entry {
    fn wake(self: Arc<Self>) {
        let Some(queue) = self.queue.upgrade() else {
            return;
        };
        if !self.queued.swap(true, Ordering::SeqCst) {
            lock(&queue.ready).push_back(Arc::clone(&self));
            queue.changed.notify_one();
        }
    }
}

impl Queue {
    /// Polls `entry`'s task once on this thread, forgets it once it ends,
    /// then does what the step asked to be done once it returned.
    fn poll(&self, entry: &Arc<Entry>) {
        entry.queued.store(false, Ordering::SeqCst);
        {
            let mut task = lock(&entry.task);
            if let Some(running) = task.as_mut() {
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
        }
        let after = lock(&self.after).remove(&thread::current().id());
        for then in after.into_iter().flatten() {
            then();
        }
    }
}

/// An executor with threads of its own: a task runs while the runner
/// waits.
pub struct Pool {
    queue: Arc<Queue>,
    threads: Vec<JoinHandle<()>>,
}

impl Pool {
    /// A pool of `threads` threads, at least one.
    pub fn new(threads: usize) -> Pool {
        let queue = Arc::new(Queue::default());
        let threads = (0..threads.max(1))
            .map(|_| {
                let queue = Arc::clone(&queue);
                thread::spawn(move || {
                    while let Some(entry) = next(&queue) {
                        queue.poll(&entry);
                    }
                })
            })
            .collect();
        Pool { queue, threads }
    }

    /// The spawner that hands the pool its tasks, of the kind that runs
    /// them on threads of its own.
    pub fn spawner(&self) -> Spawner {
        let queue = Arc::downgrade(&self.queue);
        Spawner::on_own_threads(move |task| {
            let queue = queue.upgrade().ok_or_else(|| SpawnRefused {
                reason: "the pool has shut down".to_owned(),
            })?;
            let entry = Arc::new(Entry {
                task: Mutex::new(Some(task)),
                queued: AtomicBool::new(false),
                queue: Arc::downgrade(&queue),
            });
            lock(&queue.kept).push(Arc::clone(&entry));
            entry.wake();
            Ok(())
        })
    }

    /// What a function of a task this pool polls has done once the step it
    /// is in has returned.
    pub fn steps(&self) -> Steps {
        Steps(Arc::clone(&self.queue.after))
    }
}

/// The next task woken, waiting for one; `None` once the pool shuts down.
fn next(queue: &Queue) -> Option<Arc<Entry>> {
    let mut ready = lock(&queue.ready);
    loop {
        if let Some(entry) = ready.pop_front() {
            return Some(entry);
        }
        if queue.closed.load(Ordering::SeqCst) {
            return None;
        }
        ready = queue
            .changed
            .wait(ready)
            .unwrap_or_else(PoisonError::into_inner);
    }
}

impl Drop for Pool {
    /// Its workers go home, and it lets go of every task it keeps.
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
        let kept = std::mem::take(&mut *lock(&self.queue.kept));
        for entry in kept {
            let task = lock(&entry.task).take();
            drop(task);
        }
    }
}

/// What a function of a task a [`Pool`] polls has done once the step it is
/// in has returned, by the worker that polls it: then its task waits, and
/// the function's code runs no more until the task is woken. Its clones are
/// the same. One made by `default` belongs to no pool, and does nothing:
/// for a registry no function of which runs.
#[derive(Clone, Default)]
pub struct Steps(Arc<Mutex<HashMap<ThreadId, Vec<AfterStep>>>>);

impl Steps {
    /// Has `then` done once the step this thread is in returns: called
    /// from a function polled by one of the pool's workers. From any other
    /// thread it is never done.
    pub fn after_this_step(&self, then: impl FnOnce() + Send + 'static) {
        lock(&self.0)
            .entry(thread::current().id())
            .or_default()
            .push(Box::new(then));
    }
}
