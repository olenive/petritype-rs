//! What holds a transition function and what hears it return: a [`Gate`] a
//! function waits at until the test opens it, which keeps its firing in
//! flight across the calls that would land it, gates taken [`InTurn`], and
//! [`Returns`], which hears each function of a net return through
//! `Net::wake_on_return`; a [`Deadline`] for a run that would otherwise
//! wait for good; and [`within_patience`], for a call that waits to be told
//! by another thread, with [`patiently`] for one on a net and [`meet`] at a
//! barrier. None of them sleeps or polls; each gives up after [`PATIENCE`],
//! so that a test that fails does so rather than hang.

use std::panic::resume_unwind;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Barrier, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use petritype::drivers::RunSignal;
use petritype::{Net, NetBuilder};

/// How long a transition function waits at a gate, or a test for a
/// function, before it gives up: far longer than any of them takes.
pub const PATIENCE: Duration = Duration::from_secs(20);

/// A gate functions wait at until the test opens it, for good. Its clones
/// are the same gate, one for each transition function that waits there.
#[derive(Clone, Default)]
pub struct Gate(Arc<Shared>);

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}

#[derive(Default)]
struct State {
    open: bool,
    /// How many functions have come to the gate, whether or not they
    /// passed.
    arrived: usize,
}

impl Gate {
    pub fn new() -> Gate {
        Gate::default()
    }

    /// A gate open from the start: for a transition function that need not
    /// be held.
    pub fn opened() -> Gate {
        let gate = Gate::new();
        gate.open();
        gate
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What a transition function calls: waits until the gate is open.
    ///
    /// # Panics
    ///
    /// When it is still shut after [`PATIENCE`]: a panicking function fails
    /// its firing.
    pub fn pass(&self) {
        let mut state = self.state();
        state.arrived += 1;
        self.0.changed.notify_all();
        let (state, waited) = self
            .0
            .changed
            .wait_timeout_while(state, PATIENCE, |state| !state.open)
            .unwrap_or_else(PoisonError::into_inner);
        drop(state);
        assert!(!waited.timed_out(), "the test never opened the gate");
    }

    /// Opens the gate for good: every transition function waiting there
    /// goes on, and every one that comes later passes at once.
    pub fn open(&self) {
        self.state().open = true;
        self.0.changed.notify_all();
    }

    /// Waits until `calls` calls in all have come to the gate: for
    /// a test that must know a transition function has started.
    ///
    /// # Panics
    ///
    /// When fewer have come after [`PATIENCE`].
    pub fn arrivals(&self, calls: usize) {
        let state = self.state();
        let (state, waited) = self
            .0
            .changed
            .wait_timeout_while(state, PATIENCE, |state| state.arrived < calls)
            .unwrap_or_else(PoisonError::into_inner);
        let arrived = state.arrived;
        drop(state);
        assert!(
            !waited.timed_out(),
            "{arrived} of {calls} calls came to the gate"
        );
    }
}

/// Gates the functions that call it come to in turn, the first transition
/// function at the first gate and so on: for functions of one transition
/// the test lets through one at a time. Its clones share the turn.
#[derive(Clone)]
pub struct InTurn(Arc<(Vec<Gate>, AtomicUsize)>);

impl InTurn {
    pub fn new(gates: &[Gate]) -> InTurn {
        InTurn(Arc::new((gates.to_vec(), AtomicUsize::new(0))))
    }

    /// What a transition function calls: waits at the next gate.
    ///
    /// # Panics
    ///
    /// For a function past the last gate, or as [`Gate::pass`] does.
    pub fn pass(&self) {
        let (gates, next) = &*self.0;
        gates[next.fetch_add(1, Ordering::SeqCst)].pass();
    }
}

/// The returns of the functions of a net's firings, heard through
/// `Net::wake_on_return`: one for each transition function that returned, a
/// function the engine abandoned included, once its result is with the net.
pub struct Returns(Receiver<()>);

impl Returns {
    /// Has `net` tell this of each transition function's return, in place
    /// of what it told before.
    pub fn of(net: &mut Net) -> Returns {
        let (tell, heard) = mpsc::channel();
        net.wake_on_return(move || {
            // A test that has stopped listening has gone: nothing to tell.
            let _ = tell.send(());
        });
        Returns(heard)
    }

    /// Waits for the next return not waited for yet.
    ///
    /// # Panics
    ///
    /// When none comes within [`PATIENCE`].
    pub fn next(&self) {
        self.0
            .recv_timeout(PATIENCE)
            .expect("a function returns, and the net says so");
    }

    /// Waits for the next `calls` returns.
    pub fn take(&self, calls: usize) {
        for _ in 0..calls {
            self.next();
        }
    }
}

/// Stops a run's signal once [`PATIENCE`] has passed, for a test whose run
/// would wait for good should what stops it never come; dropped first, it
/// stops nothing, and its thread ends at once.
pub struct Deadline {
    /// Dropped to tell the thread the test has done.
    done: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Deadline {
    pub fn on(signal: &RunSignal) -> Deadline {
        let (done, ended) = mpsc::channel::<()>();
        let signal = signal.clone();
        let thread = thread::spawn(move || {
            if ended.recv_timeout(PATIENCE) == Err(RecvTimeoutError::Timeout) {
                signal.stop();
            }
        });
        Deadline {
            done: Some(done),
            thread: Some(thread),
        }
    }
}

impl Drop for Deadline {
    fn drop(&mut self) {
        drop(self.done.take());
        if let Some(thread) = self.thread.take() {
            // The thread only waits and stops a signal: it does not panic.
            let _ = thread.join();
        }
    }
}

/// Runs `work` on a thread of its own and hands back what it returns: for
/// a call that waits until another thread tells it something, a run or a
/// wait, which nothing else can end should it never be told. Should `work`
/// not return within [`PATIENCE`], the test fails, saying that `what`
/// stalled, and the thread is left where it stands; should it panic, the
/// panic goes on here.
pub fn within_patience<T: Send + 'static>(
    what: &str,
    work: impl FnOnce() -> T + Send + 'static,
) -> T {
    let (answer, answered) = mpsc::channel();
    let thread = thread::spawn(move || {
        let _ = answer.send(work());
    });
    match answered.recv_timeout(PATIENCE) {
        Ok(returned) => returned,
        Err(RecvTimeoutError::Timeout) => {
            panic!("{what} stalled: it had not returned after {PATIENCE:?}")
        }
        Err(RecvTimeoutError::Disconnected) => match thread.join() {
            Err(panic) => resume_unwind(panic),
            Ok(()) => unreachable!("a thread that returns sends what it returned"),
        },
    }
}

/// What `act` gives back, done to `net` [`within_patience`]: for a wait, a
/// fire or step that waits, or a run, that only something another thread
/// does or tells ends, a move of a source of real time moved by hand among
/// them. The net goes there and back, an empty net in its place meanwhile.
pub fn patiently<T: Send + 'static>(
    what: &str,
    net: &mut Net,
    act: impl FnOnce(&mut Net) -> T + Send + 'static,
) -> T {
    let mut away = std::mem::replace(net, NetBuilder::new().build().unwrap());
    let (done, back) = within_patience(what, move || {
        let done = act(&mut away);
        (done, away)
    });
    *net = back;
    done
}

/// Waits at `barrier` [`within_patience`], as the test's side of it: should
/// the other side never come, the test fails, saying that `what` stalled.
pub fn meet(what: &str, barrier: &Arc<Barrier>) {
    let barrier = Arc::clone(barrier);
    within_patience(what, move || {
        barrier.wait();
    });
}
